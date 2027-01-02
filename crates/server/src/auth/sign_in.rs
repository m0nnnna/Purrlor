//! Passwords, the second step, and what someone can see and end of their own sessions.
use std::sync::LazyLock;

use argon2::{Argon2, PasswordHasher, PasswordVerifier, password_hash::phc::PasswordHash};
use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use data_encoding::BASE64URL_NOPAD;
use purrlor_protocol::{Code, Id};
use serde::Deserialize;
use serde_json::json;
use sqlx::types::Uuid;
use subtle::ConstantTimeEq;
use tokio::sync::Semaphore;
use webauthn_rs::prelude::PublicKeyCredential;

use super::{codes::sha256, passkeys, second, sessions::{self, Address, AnySession, Confirmed, SignedIn}, tell, tickets::Ticket};
use crate::{App, error::{Error, Result}, hub::Stop, log::Write};

/// Hashing a password takes 19 MB and a core for a moment, on purpose. This many at a time.
static HASHING: LazyLock<Semaphore> = LazyLock::new(|| Semaphore::new(std::thread::available_parallelism().map_or(2, |cores| cores.get().min(8))));

async fn hashing<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    let _turn = HASHING.acquire().await.map_err(Error::ours)?;
    tokio::task::spawn_blocking(work).await.map_err(Error::ours)
}

pub(crate) async fn hash(password: String) -> Result<String> {
    if password.chars().count() < 8 {
        return Err(Code::BadRequest.into());
    }
    hash_any(password).await
}

async fn hash_any(password: String) -> Result<String> {
    if password.len() > 1000 {
        return Err(Code::BadRequest.into());
    }
    let hashed = hashing(move || Argon2::default().hash_password(password.as_bytes()).map(|hash: PasswordHash| hash.to_string())).await?;
    hashed.map_err(Error::ours)
}

async fn matches(password: String, hash: String) -> Result<bool> {
    if password.len() > 1000 {
        return Ok(false);
    }
    hashing(move || PasswordHash::new(&hash).is_ok_and(|hash| Argon2::default().verify_password(password.as_bytes(), &hash).is_ok())).await
}

/// `Mochi` or `@mochi:here` as it is stored.
pub fn plain_name(app: &App, name: &str) -> String {
    let name = name.trim().to_lowercase();
    let name = name.strip_prefix('@').unwrap_or(&name);
    name.strip_suffix(&format!(":{}", app.config.domain)).unwrap_or(name).into()
}

#[derive(Deserialize)]
pub struct Login {
    name: String,
    password: String,
    app: String,
}

pub async fn login(State(app): State<App>, Address(address): Address, headers: HeaderMap, Json(asked): Json<Login>) -> Result<Response> {
    let name = plain_name(&app, &asked.name);
    // Someone from the server before this one can also use the name they had there, if it had to change.
    let row: Option<(Uuid, String, Option<String>)> = sqlx::query_as(
        "select a.id, a.password, o.name from accounts a left join old_people o on o.account = a.id where a.server is null and a.gone is null and (a.name = $1 or o.name = $2 or split_part(o.name, ':', 1) = '@' || $1) order by a.name = $1 desc limit 1",
    ).bind(&name).bind(format!("@{name}")).fetch_optional(&app.db).await?;
    // Someone who isn't here is checked against a password nobody has, so the answer takes as long.
    let (account, kept) = match row {
        Some((id, hash, there)) => (Some(Id(id)), Kept::of(hash, there)),
        None => (None, Kept::Here(app.nobody.clone())),
    };
    let first = matches!(kept, Kept::There(_));
    check_password(&app, &address, &name, asked.password.clone(), kept).await?;
    let account = account.ok_or(Code::SignedOut)?;
    if first {
        keep_password(&app, account, asked.password).await?;
    }
    let steps = second::steps(&app, account).await?;
    if steps.is_empty() {
        return sessions::start(&app, &headers, account, &asked.app, Confirmed::Now).await;
    }
    Ok(Json(json!({ "second": steps, "ticket": app.tickets.issue(Ticket::Second(account)) })).into_response())
}

#[derive(Deserialize)]
pub struct Moved {
    /// Their session on the server before this one, which the old app kept in the browser.
    token: String,
    app: String,
}

/// Signs in whoever was signed in to the server before this one. Only until they have signed in here with their
/// password: from then on that is what counts, and a session left over there opens nothing.
pub async fn moved(State(app): State<App>, Address(address): Address, headers: HeaderMap, Json(asked): Json<Moved>) -> Result<Response> {
    let old = app.config.old.as_ref().ok_or(Code::NotFound)?;
    if asked.token.is_empty() || asked.token.len() > 1000 {
        return Err(Code::BadRequest.into());
    }
    app.buckets.take(format!("moved {address}"), (20.0 / 900.0, 20.0))?;
    let name = crate::import::whose(old, &asked.token).await.ok_or(Code::HomeOffline)?.ok_or(Code::SignedOut)?;
    let account: Uuid = sqlx::query_scalar("select a.id from accounts a join old_people o on o.account = a.id where lower(o.name) = lower($1) and a.server is null and a.gone is null and a.password = ''")
        .bind(name).fetch_optional(&app.db).await?.ok_or(Code::SignedOut)?;
    let account = Id(account);
    let steps = second::steps(&app, account).await?;
    if steps.is_empty() {
        return sessions::start(&app, &headers, account, &asked.app, Confirmed::Not).await;
    }
    Ok(Json(json!({ "second": steps, "ticket": app.tickets.issue(Ticket::Second(account)) })).into_response())
}

#[derive(Deserialize)]
pub struct Brought {
    things: Vec<String>,
}

/// What rooms of the old server, and categories in them (`<room> category <its ID there>`), are called here. Nothing is
/// looked up: it says nothing of whether they are here.
pub async fn brought(SignedIn(_): SignedIn, Json(asked): Json<Brought>) -> Result<Response> {
    if asked.things.len() > 500 || asked.things.iter().any(|thing| thing.len() > 600) {
        return Err(Code::TooLarge.into());
    }
    Ok(Json(asked.things.iter().map(|thing| crate::import::id(thing)).collect::<Vec<Id>>()).into_response())
}

/// Where someone's password is known.
enum Kept {
    Here(String),
    /// Still on the server before this one, for whoever had this name there.
    There(String),
}

impl Kept {
    fn of(hash: String, there: Option<String>) -> Self {
        match there {
            Some(there) if hash.is_empty() => Self::There(there),
            _ => Self::Here(hash),
        }
    }
}

/// From now on the password from there is known here. It may be shorter than new ones have to be.
async fn keep_password(app: &App, account: Id, password: String) -> Result<()> {
    sqlx::query("update accounts set password = $2 where id = $1 and password = ''").bind(account.0).bind(hash_any(password).await?).execute(&app.db).await?;
    Ok(())
}

/// Checks a password, slowing down whoever keeps getting it wrong. The slowing is per address: if it were
/// per account, anyone could keep anyone out.
async fn check_password(app: &App, address: &str, name: &str, password: String, kept: Kept) -> Result<()> {
    let (visitor, guesser) = (format!("wrong {address}"), format!("{name} {address}"));
    app.buckets.take(visitor.clone(), (20.0 / 900.0, 20.0))?;
    app.guesses.guess(&guesser).inspect_err(|_| app.buckets.give_back(&visitor))?;
    let right = match kept {
        Kept::Here(hash) => matches(password, hash).await?,
        Kept::There(there) => {
            let asked = match &app.config.old {
                Some(old) if password.len() <= 1000 => crate::import::knows(old, &there, &password).await,
                _ => None,
            };
            match asked {
                Some(Ok(right)) => right,
                Some(Err(wait)) => return Err(Error::wait(wait)),
                None => {
                    app.buckets.give_back(&visitor);
                    return Err(Code::HomeOffline.into());
                }
            }
        }
    };
    if !right {
        return Err(Code::SignedOut.into());
    }
    app.buckets.give_back(&visitor);
    app.guesses.right(&guesser);
    Ok(())
}

/// The hash of a password nobody knows.
pub async fn nobody() -> Result<String> {
    hash(super::new_token()).await
}

#[derive(Deserialize)]
pub struct Second {
    ticket: String,
    code: String,
    app: String,
}

/// The second step with an authenticator or recovery code. A passkey goes through `passkey/start`.
pub async fn second(State(app): State<App>, headers: HeaderMap, Json(asked): Json<Second>) -> Result<Response> {
    let Ticket::Second(account) = app.tickets.see(&asked.ticket)? else { return Err(Code::BadRequest.into()) };
    let recovery = second::check(&app, account, &asked.code).await?;
    app.tickets.take(&asked.ticket)?;
    let session = Id::new();
    let started = sessions::start_as(&app, &headers, account, &asked.app, Confirmed::Now, session).await?;
    if recovery {
        second::recovery_used(&app, account, session).await?;
    }
    Ok(started)
}

#[derive(Deserialize)]
#[serde(untagged)]
pub enum StepUp {
    Password { password: String },
    Code { code: String },
    Passkey { ticket: String, credential: Box<PublicKeyCredential> },
}

/// Confirms it's you. Someone with a second step has to use it here: a password alone won't do.
pub async fn step_up(State(app): State<App>, AnySession(who): AnySession, Address(address): Address, Json(asked): Json<StepUp>) -> Result<StatusCode> {
    match asked {
        StepUp::Password { password } => {
            if who.has_second {
                return Err(Code::Forbidden.into());
            }
            // Who came along from the server before this one with their session there has no password here yet.
            let (name, hash, there): (String, String, Option<String>) = sqlx::query_as("select a.name, a.password, o.name from accounts a left join old_people o on o.account = a.id where a.id = $1")
                .bind(who.account.0).fetch_one(&app.db).await?;
            let kept = Kept::of(hash, there);
            let first = matches!(kept, Kept::There(_));
            check_password(&app, &address, &name, password.clone(), kept).await?;
            if first {
                keep_password(&app, who.account, password).await?;
            }
        }
        StepUp::Code { code } => {
            if second::check(&app, who.account, &code).await? {
                second::recovery_used(&app, who.account, who.session).await?;
            }
        }
        StepUp::Passkey { ticket, credential } => {
            let Ticket::StepUp(account, state) = app.tickets.take(&ticket)? else { return Err(Code::BadRequest.into()) };
            if account != who.account {
                return Err(Code::Forbidden.into());
            }
            passkeys::check(&app, account, &credential, &state).await?;
        }
    }
    sqlx::query("update sessions set confirmed_at = now() where id = $1").bind(who.session.0).execute(&app.db).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct AppCode {
    /// SHA-256 of the app's secret, in base64url: PKCE's S256.
    challenge: String,
}

/// The browser half of signing in to a desktop or phone app: a code to hand to the app, good once. Only
/// the app that made the challenge can use it.
pub async fn app_code(State(app): State<App>, SignedIn(who): SignedIn, Json(asked): Json<AppCode>) -> Result<Response> {
    let challenge = BASE64URL_NOPAD.decode(asked.challenge.as_bytes()).ok().and_then(|bytes| bytes.try_into().ok()).ok_or(Code::BadRequest)?;
    let code = app.tickets.issue(Ticket::App(who.account, Confirmed::Like(who.session), challenge));
    Ok(Json(json!({ "code": code })).into_response())
}

#[derive(Deserialize)]
pub struct AppToken {
    code: String,
    verifier: String,
    app: String,
}

pub async fn app_token(State(app): State<App>, headers: HeaderMap, Json(asked): Json<AppToken>) -> Result<Response> {
    let Ticket::App(account, confirmed, challenge) = app.tickets.take(&asked.code)? else { return Err(Code::BadRequest.into()) };
    if !bool::from(sha256(asked.verifier.as_bytes()).ct_eq(&challenge)) {
        return Err(Code::Forbidden.into());
    }
    sessions::start(&app, &headers, account, &asked.app, confirmed).await
}

pub async fn logout(State(app): State<App>, AnySession(who): AnySession) -> Result<Response> {
    end(&app, &who, who.session).await?;
    Ok(([(header::SET_COOKIE, sessions::cookie(&app, "", 0))], StatusCode::NO_CONTENT).into_response())
}

pub async fn me(State(app): State<App>, AnySession(who): AnySession) -> Result<Response> {
    let passkeys: Vec<(Uuid, String, i64, Option<i64>)> = sqlx::query_as(
        "select id, name, (extract(epoch from created_at) * 1000)::bigint, (extract(epoch from used_at) * 1000)::bigint from passkeys where account = $1 order by created_at",
    ).bind(who.account.0).fetch_all(&app.db).await?;
    let passkeys: Vec<_> = passkeys.into_iter().map(|(id, name, made, used)| json!({ "id": Id(id), "name": name, "made": made, "used": used })).collect();
    let codes: i64 = sqlx::query_scalar("select count(*) from recovery_codes where account = $1 and used_at is null").bind(who.account.0).fetch_one(&app.db).await?;
    // What they were called on the server before this one.
    let was: Option<String> = sqlx::query_scalar("select name from old_people where account = $1").bind(who.account.0).fetch_optional(&app.db).await?;
    let (email, welcomed): (Option<String>, bool) = sqlx::query_as("select email, welcomed from accounts where id = $1").bind(who.account.0).fetch_one(&app.db).await?;
    Ok(Json(json!({
        "account": who.account, "name": who.name, "was": was, "email": email, "welcomed": welcomed, "admin": who.admin, "session": who.session,
        "confirmed": who.confirmed, "needs_second": who.needs_second,
        "second": second::steps(&app, who.account).await?, "passkeys": passkeys, "recovery_codes_left": codes,
    })).into_response())
}

/// They have seen the welcome guide, and aren't shown it again on any device.
pub async fn welcomed(State(app): State<App>, SignedIn(who): SignedIn) -> Result<StatusCode> {
    sqlx::query("update accounts set welcomed = true where id = $1").bind(who.account.0).execute(&app.db).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct NewPassword {
    password: String,
}

/// Changes the password and signs every other device out.
pub async fn password(State(app): State<App>, AnySession(who): AnySession, Json(asked): Json<NewPassword>) -> Result<StatusCode> {
    who.must_be_confirmed()?;
    let hash = hash(asked.password).await?;
    let mut write = Write::begin(&app.db).await?;
    sqlx::query("update accounts set password = $2 where id = $1").bind(who.account.0).bind(hash).execute(write.db()).await?;
    tell(&mut write, who.account, &who.name, Some(who.session), "password").await?;
    sqlx::query("delete from sessions where account = $1 and id <> $2").bind(who.account.0).bind(who.session.0).execute(write.db()).await?;
    write.commit(&app).await?;
    app.hub.stop(Stop::SignedOut, |account, session| account == who.account && session != who.session);
    Ok(StatusCode::NO_CONTENT)
}

pub async fn sessions(State(app): State<App>, AnySession(who): AnySession) -> Result<Response> {
    let rows: Vec<(Uuid, String, String, i64, i64)> = sqlx::query_as(
        "select id, app, name, (extract(epoch from created_at) * 1000)::bigint, (extract(epoch from used_at) * 1000)::bigint from sessions where account = $1 order by used_at desc",
    ).bind(who.account.0).fetch_all(&app.db).await?;
    let rows: Vec<_> = rows.into_iter().map(|(id, by, name, made, used)| json!({ "id": Id(id), "app": by, "name": name, "made": made, "used": used, "this": Id(id) == who.session })).collect();
    Ok(Json(rows).into_response())
}

/// Characters in what someone calls one of their devices.
const MAX_DEVICE: usize = 60;

#[derive(Deserialize)]
pub struct Called {
    name: String,
}

/// What they call it is for them alone. Empty for what its app says it is.
pub async fn name_session(State(app): State<App>, AnySession(who): AnySession, Path(id): Path<Id>, Json(asked): Json<Called>) -> Result<StatusCode> {
    if asked.name.chars().count() > MAX_DEVICE {
        return Err(Code::TooLarge.into());
    }
    let named = sqlx::query("update sessions set name = $3 where id = $1 and account = $2").bind(id.0).bind(who.account.0).bind(crate::embed::html::line(&asked.name, MAX_DEVICE)).execute(&app.db).await?;
    if named.rows_affected() == 0 { Err(Code::NotFound.into()) } else { Ok(StatusCode::NO_CONTENT) }
}

pub async fn end_session(State(app): State<App>, AnySession(who): AnySession, Path(id): Path<Id>) -> Result<StatusCode> {
    end(&app, &who, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn end(app: &App, who: &sessions::Who, id: Id) -> Result<()> {
    let ended = sqlx::query("delete from sessions where id = $1 and account = $2").bind(id.0).bind(who.account.0).execute(&app.db).await?;
    if ended.rows_affected() == 0 {
        return Err(Code::NotFound.into());
    }
    app.hub.stop(Stop::SignedOut, |_, session| session == id);
    Ok(())
}

