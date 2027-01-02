//! Who a request is from.
use std::net::{IpAddr, SocketAddr};

use axum::{
    Json,
    extract::{ConnectInfo, FromRequestParts, Request, State},
    http::{HeaderMap, HeaderValue, header, request::Parts},
    middleware::Next,
    response::{IntoResponse, Response},
};
use purrlor_protocol::{Code, Id};
use serde_json::json;
use sqlx::PgPool;

use super::{codes::sha256, new_token};
use crate::{App, error::Result};

/// A session ends this long after it was last used.
pub const DAYS: i32 = 90;
/// Changing how you sign in needs a sign-in step this recent.
const FRESH_MINUTES: i32 = 10;

#[derive(Clone, Debug)]
pub struct Who {
    pub account: Id,
    /// `@mochi:purr.example`
    pub name: String,
    pub admin: bool,
    pub session: Id,
    /// They proved it was them in the last ten minutes.
    pub confirmed: bool,
    pub has_second: bool,
    /// The admin wants a second step from them and they have none, so all they may do is set one up.
    pub needs_second: bool,
}

impl Who {
    pub fn must_be_confirmed(&self) -> Result<()> {
        if self.confirmed { Ok(()) } else { Err(Code::StepUp.into()) }
    }
}

/// Who a token belongs to.
pub async fn find(app: &App, token: &str) -> Result<Who> {
    type Row = (sqlx::types::Uuid, String, bool, sqlx::types::Uuid, bool, bool, String, bool);
    let row: Option<Row> = sqlx::query_as(
        "select a.id, a.name, a.admin, s.id, s.confirmed_at > now() - make_interval(mins => $2),
            exists (select from passkeys where account = a.id) or exists (select from authenticators where account = a.id),
            (select second_step_for from settings), s.used_at < now() - interval '1 hour'
         from sessions s join accounts a on a.id = s.account
         where s.token = $1 and a.gone is null and s.used_at > now() - make_interval(days => $3)",
    ).bind(&sha256(token.as_bytes())[..]).bind(FRESH_MINUTES).bind(DAYS).fetch_optional(&app.db).await?;
    let (account, name, admin, session, confirmed, has_second, second_step_for, stale) = row.ok_or(Code::SignedOut)?;
    if stale {
        sqlx::query("update sessions set used_at = now() where id = $1").bind(session).execute(&app.db).await?;
    }
    let required = match second_step_for.as_str() {
        "everyone" => true,
        "admins" => admin,
        _ => false,
    };
    let name = app.full_name(&name);
    Ok(Who { account: Id(account), name, admin, session: Id(session), confirmed, has_second, needs_second: required && !has_second })
}

fn cookie_name(app: &App) -> &'static str {
    // Browsers keep a `__Host-` cookie from being set by, or sent to, any other host. It needs HTTPS.
    if app.config.secure() { "__Host-purrlor" } else { "purrlor" }
}

/// The token in a request's `Authorization` or cookie.
pub fn token(app: &App, headers: &HeaderMap) -> Option<String> {
    let text = |name| headers.get(name).and_then(|value: &HeaderValue| value.to_str().ok());
    if let Some(token) = text(header::AUTHORIZATION).and_then(|value| value.strip_prefix("Bearer ")) {
        return Some(token.into());
    }
    let mut cookies = text(header::COOKIE)?.split(';').filter_map(|pair| pair.trim().split_once('='));
    cookies.find(|(name, _)| *name == cookie_name(app)).map(|(_, value)| value.into())
}

/// Someone signed in, who may still have to set up a second step.
pub struct AnySession(pub Who);

impl FromRequestParts<App> for AnySession {
    type Rejection = crate::Error;
    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self> {
        find(app, &token(app, &parts.headers).ok_or(Code::SignedOut)?).await.map(Self)
    }
}

/// Someone signed in who may do things.
pub struct SignedIn(pub Who);

impl FromRequestParts<App> for SignedIn {
    type Rejection = crate::Error;
    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self> {
        let AnySession(who) = AnySession::from_request_parts(parts, app).await?;
        if who.needs_second { Err(Code::NeedsSecond.into()) } else { Ok(Self(who)) }
    }
}

/// An admin who proved it was them just now.
pub struct Admin(pub Who);

impl FromRequestParts<App> for Admin {
    type Rejection = crate::Error;
    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self> {
        let SignedIn(who) = SignedIn::from_request_parts(parts, app).await?;
        if !who.admin {
            return Err(Code::Forbidden.into());
        }
        who.must_be_confirmed()?;
        Ok(Self(who))
    }
}

/// An admin who only looks. What changes anything takes `Admin`.
pub struct Overseer;

impl FromRequestParts<App> for Overseer {
    type Rejection = crate::Error;
    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self> {
        let SignedIn(who) = SignedIn::from_request_parts(parts, app).await?;
        if who.admin { Ok(Self) } else { Err(Code::Forbidden.into()) }
    }
}

/// An admin, or someone who looks after the shared emotes. `who.confirmed` says whether they proved it was them just now.
pub struct Keeper(pub Who);

impl FromRequestParts<App> for Keeper {
    type Rejection = crate::Error;
    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self> {
        let SignedIn(who) = SignedIn::from_request_parts(parts, app).await?;
        let keeps = who.admin || sqlx::query_scalar("select keeps_emotes from accounts where id = $1").bind(who.account.0).fetch_one(&app.db).await?;
        if keeps { Ok(Self(who)) } else { Err(Code::Forbidden.into()) }
    }
}

/// Where a request comes from, for limits. One home has a whole /64 of IPv6 addresses, so those count as one.
pub struct Address(pub String);

impl FromRequestParts<App> for Address {
    type Rejection = crate::Error;
    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self> {
        let direct = parts.extensions.get::<ConnectInfo<SocketAddr>>().map(|info| info.0.ip());
        // The last one is the proxy's own word. Any before it are the visitor's, and could say anything.
        let told = parts.headers.get_all("x-forwarded-for").iter().next_back().and_then(|value| value.to_str().ok()?.rsplit(',').next()?.trim().parse().ok());
        let address = if app.config.behind_proxy { told.or(direct) } else { direct };
        Ok(Self(match address.ok_or(Code::BadRequest)?.to_canonical() {
            IpAddr::V4(address) => address.to_string(),
            IpAddr::V6(address) => address.segments()[..4].iter().map(|part| format!("{part:x}:")).collect(),
        }))
    }
}

/// Browsers say which site a request comes from. Only ours may change anything or open the live connection.
pub async fn only_our_site(State(app): State<App>, request: Request, next: Next) -> Response {
    let from = request.headers().get(header::ORIGIN);
    // An upload with a ticket in its address comes from the desktop app's page, which is another site. It goes by
    // the ticket and not by any cookie.
    let ticket = request.uri().path() == "/api/v1/media" && request.uri().query().is_some_and(|query| query.split('&').any(|part| part.starts_with("sig=")));
    // Nor does what OBS or an app streams, which has its key with it.
    let ticket = ticket || request.uri().path().starts_with("/api/v1/streams/whip/");
    let harmless = ticket || (request.method().is_safe() && !request.headers().contains_key(header::UPGRADE));
    let ours = app.config.origin.origin().ascii_serialization();
    if from.is_some_and(|from| from.as_bytes() != ours.as_bytes()) && !harmless {
        return crate::Error::from(Code::Forbidden).into_response();
    }
    next.run(request).await
}

/// When a session's person last proved it was them. An app signed in through a browser starts from the
/// browser's, not from now.
#[derive(Clone, Copy)]
pub enum Confirmed {
    Now,
    Like(Id),
    /// They didn't: they have to before anything that asks for it.
    Not,
}

/// Starts a session. A browser gets a cookie its scripts can't read, and an app gets the token.
pub async fn start(app: &App, headers: &HeaderMap, account: Id, label: &str, confirmed: Confirmed) -> Result<Response> {
    start_as(app, headers, account, label, confirmed, Id::new()).await
}

/// The same, where the caller needs to know which session it is.
pub async fn start_as(app: &App, headers: &HeaderMap, account: Id, label: &str, confirmed: Confirmed, session: Id) -> Result<Response> {
    let token = new_token();
    let label: String = label.chars().take(100).collect();
    let like = match confirmed {
        Confirmed::Now | Confirmed::Not => None,
        Confirmed::Like(session) => Some(session.0),
    };
    let made = sqlx::query(
        "insert into sessions (id, account, token, app, confirmed_at)
         select $1, $2, $3, $4, case when $6 then 'epoch' when $5::uuid is null then now() else (select confirmed_at from sessions where id = $5) end
         where $5::uuid is null or exists (select from sessions where id = $5)",
    ).bind(session.0).bind(account.0).bind(&sha256(token.as_bytes())[..]).bind(label).bind(like).bind(matches!(confirmed, Confirmed::Not)).execute(&app.db).await?;
    if made.rows_affected() == 0 {
        return Err(Code::SignedOut.into());
    }
    let who = find(app, &token).await?;
    let mut answer = json!({ "account": who.account, "name": who.name, "id": session, "needs_second": who.needs_second });
    if headers.contains_key(header::ORIGIN) {
        return Ok(([(header::SET_COOKIE, cookie(app, &token, DAYS * 24 * 60 * 60))], Json(answer)).into_response());
    }
    answer["session"] = token.into();
    Ok(Json(answer).into_response())
}

pub fn cookie(app: &App, token: &str, seconds: i32) -> String {
    let secure = if app.config.secure() { "; Secure" } else { "" };
    format!("{}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={seconds}{secure}", cookie_name(app))
}

pub async fn drop_old(pool: &PgPool) -> sqlx::Result<u64> {
    let dropped = sqlx::query("delete from sessions where used_at < now() - make_interval(days => $1)").bind(DAYS).execute(pool).await?;
    Ok(dropped.rows_affected())
}
