//! What a server's admins see and change in the app. The command line does the same with `admin.rs` and
//! `peers/relay.rs`. Looking takes an admin; changing anything takes one who proved it was them just now, and is
//! written to the audit log.
use axum::{Json, Router, extract::{Path, Query, State}, http::StatusCode, routing::{get, patch, post, put}};
use purrlor_protocol::{Code, Id};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sqlx::{FromRow, types::Uuid};

use crate::{App, admin, directory, auth::sessions::{Admin, Overseer}, error::{Error, Result}, errors, hub::Stop, mail, metrics, takedown, peers::{self, relay}, settings, streams, voice};

/// So many people or lines of the log at once.
const PAGE: i64 = 50;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/overview", get(overview))
        .route("/settings", patch(set))
        .route("/mail", post(try_mail))
        .route("/people", get(people).post(make))
        .route("/people/{name}/{what}", post(person))
        .route("/servers", get(servers).post(approve))
        .route("/servers/ask", post(ask))
        .route("/servers/{domain}", put(share).delete(part))
        .route("/relays", post(use_relay))
        .route("/relays/{domain}", axum::routing::delete(leave_relay))
        .route("/relay", put(be_relay))
        .route("/relay/{domain}", put(let_in))
        .route("/audit", get(audit))
        .route("/health", get(health))
        .route("/errors", axum::routing::delete(forget_errors))
        .route("/files", get(takedown::list).post(takedown::add).delete(takedown::drop_all))
        .route("/files/{hash}", axum::routing::delete(takedown::back))
        .route("/emotes", get(directory::emotes))
        .route("/emotes/{emote}", put(directory::hide))
        .route("/emotes/of/{name}", axum::routing::delete(directory::drop_all))
        .route("/emotes/keepers/{name}", put(directory::let_keep))
        .route("/sharing/{name}", put(directory::let_share))
        .route("/badges", get(directory::badges).post(directory::make_badge))
        .route("/badges/{badge}", axum::routing::delete(directory::drop_badge))
        .route("/badges/{badge}/{name}", put(directory::give_badge))
        .route("/bugs", get(directory::bugs))
        .route("/bugs/{bug}", put(directory::close_bug))
}

async fn overview(State(app): State<App>, _: Overseer) -> Result<Json<Value>> {
    let second: String = sqlx::query_scalar("select second_step_for from settings").fetch_one(&app.db).await?;
    let (counts, calls, streams) = tokio::join!(admin::counts(&app.db), voice::answers(&app), streams::answers(&app));
    Ok(Json(json!({
        "domain": app.config.domain,
        "version": env!("CARGO_PKG_VERSION"),
        "connected": app.connected(),
        "counts": counts?,
        "settings": settings::shown(&app),
        "second_step_for": second,
        // Null where there is no LiveKit or MediaMTX beside the server: then they can't be switched on.
        "calls_answer": calls,
        "streams_answer": streams,
    })))
}

async fn set(State(app): State<App>, Admin(who): Admin, Json(new): Json<Map<String, Value>>) -> Result<Json<settings::Shown>> {
    settings::change(&app, new, who.account).await?;
    Ok(Json(settings::shown(&app)))
}

#[derive(Deserialize)]
struct Try {
    to: String,
}

/// Sends a mail to see whether that works. What went wrong is in words.
async fn try_mail(State(app): State<App>, Admin(who): Admin, Json(Try { to }): Json<Try>) -> Result<Json<Value>> {
    app.buckets.take(format!("mail tried by {}", who.account), (10.0 / 3600.0, 10.0))?;
    let to = mail::address(&to).ok_or(Code::BadRequest)?;
    let way = app.settings.now().mail.clone().ok_or(Code::NotFound)?;
    let domain = &app.config.domain;
    let trouble = way.send(&to, &format!("Mail from {domain} works"), &format!("This is a test that an admin of {domain} sent.\n")).await.err();
    Ok(Json(json!({ "trouble": trouble })))
}

// People.

#[derive(Deserialize)]
struct Which {
    #[serde(default)]
    find: String,
    /// The last name of the page before.
    #[serde(default)]
    after: String,
}

#[derive(FromRow, Serialize)]
struct Person {
    name: String,
    display: String,
    email: Option<String>,
    admin: bool,
    /// Deactivated.
    gone: bool,
    has_second: bool,
    /// Whether people who aren't signed in may see their page, and whether an admin said no to that.
    page: bool,
    hidden: bool,
    made: i64,
    /// When one of their devices was last there, to the hour.
    seen: Option<i64>,
}

async fn people(State(app): State<App>, _: Overseer, Query(which): Query<Which>) -> Result<Json<Value>> {
    let find = app.stored_name(&which.find);
    let mut people: Vec<Person> = sqlx::query_as(
        "select a.name, coalesce(p.display, '') as display, a.email, a.admin, a.gone is not null as gone, a.public_page as page, a.public_hidden as hidden,
            exists (select from passkeys where account = a.id) or exists (select from authenticators where account = a.id) as has_second,
            (extract(epoch from a.created_at) * 1000)::bigint as made,
            (select (extract(epoch from max(used_at)) * 1000)::bigint from sessions where account = a.id) as seen
         from accounts a left join profiles p on p.account = a.id where a.server is null and a.name > $1 and (position($2 in a.name) > 0 or position($2 in lower(coalesce(p.display, ''))) > 0 or position($2 in lower(coalesce(a.email, ''))) > 0)
         order by a.name limit $3",
    ).bind(&which.after).bind(&find).bind(PAGE + 1).fetch_all(&app.db).await?;
    let more = people.len() as i64 > PAGE;
    people.truncate(PAGE as usize);
    Ok(Json(json!({ "people": people, "more": more })))
}

#[derive(Deserialize)]
struct New {
    name: String,
    #[serde(default)]
    admin: bool,
}

/// Makes an account with a password of ours, which the admin hands on.
async fn make(State(app): State<App>, Admin(who): Admin, Json(new): Json<New>) -> Result<Json<Value>> {
    let (name, password) = (app.stored_name(&new.name), admin::new_password());
    admin::make(&app, Some(who.account), &name, password.clone(), new.admin).await?;
    Ok(Json(json!({ "name": name, "password": password })))
}

#[derive(Deserialize, Default)]
struct Why {
    #[serde(default)]
    reason: String,
}

impl Why {
    fn words(self) -> String {
        self.reason.chars().filter(|letter| !letter.is_control()).take(500).collect()
    }
}

/// Does one thing to someone's account.
async fn person(State(app): State<App>, Admin(who): Admin, Path((name, what)): Path<(String, String)>, Json(why): Json<Why>) -> Result<Json<Value>> {
    let why = why.words();
    // Someone of another server can be hidden from the pages here, and nothing else.
    let hides = matches!(what.as_str(), "hide" | "unhide");
    let found: Option<(Uuid, bool)> = sqlx::query_as("select id, server is null and gone is null from accounts where name = $1").bind(app.stored_name(&name)).fetch_optional(&app.db).await?;
    let (account, own) = found.map(|(id, own)| (Id(id), own)).ok_or(Code::NotFound)?;
    if !own && !hides {
        return Err(Code::NotFound.into());
    }
    // So that there is always an admin left, and nobody locks themselves out by a slip.
    if account == who.account && !hides {
        return Err(Code::Forbidden.into());
    }
    let by = Some(who.account);
    let answer = match what.as_str() {
        "password" => {
            let password = admin::new_password();
            let hash = crate::auth::hash(password.clone()).await?;
            admin::one(&app, by, "password", account, &hash, &why).await?;
            json!({ "password": password })
        }
        "second" => {
            admin::one(&app, by, "second", account, "", &why).await?;
            json!({})
        }
        "deactivate" => {
            // It goes on to the end, whether the admin waits for it or not.
            let work = tokio::spawn({
                let app = app.clone();
                async move { admin::one(&app, by, "deactivate", account, "", &why).await }
            });
            json!({ "left": work.await.map_err(Error::ours)?? })
        }
        "admin" | "not-admin" => {
            let on = what == "admin";
            sqlx::query("update accounts set admin = $2 where id = $1 and gone is null").bind(account.0).bind(on).execute(&app.db).await?;
            admin::note(&app.db, by, if on { "made admin" } else { "no longer admin" }, Some(account), &why).await?;
            // As who they are now.
            app.hub.stop(Stop::Going, |whose, _| whose == account);
            json!({})
        }
        "email" => {
            crate::auth::set_email(&app, account, &why).await?;
            admin::note(&app.db, by, if why.trim().is_empty() { "email address taken out" } else { "email address changed" }, Some(account), "").await?;
            json!({})
        }
        "hide" | "unhide" => {
            let hidden = what == "hide";
            sqlx::query("update accounts set public_hidden = $2 where id = $1").bind(account.0).bind(hidden).execute(&app.db).await?;
            admin::note(&app.db, by, if hidden { "public page hidden" } else { "public page shown again" }, Some(account), &why).await?;
            json!({})
        }
        _ => return Err(Code::NotFound.into()),
    };
    Ok(Json(answer))
}

// Other servers and relays.

async fn servers(State(app): State<App>, _: Overseer) -> Result<Json<Value>> {
    let (own, all, relays) = (peers::own(&app.config), peers::known(&app.db).await?, relay::overview(&app.db).await?);
    let all: Vec<Value> = all.into_iter().map(|peer| json!({
        "domain": peer.domain, "origin": peer.origin, "fingerprint": peer.fingerprint, "everyone": peer.everyone, "theirs": peer.theirs,
        "relay": peer.relay, "quiet": peer.quiet, "up": app.follows(&peer.domain),
    })).collect();
    let used: Vec<Value> = relays.used.into_iter().map(|(domain, minutes, trouble)| json!({ "domain": domain, "minutes": minutes, "trouble": trouble })).collect();
    let nodes: Vec<Value> = relays.nodes.into_iter().map(|(domain, state, hours)| json!({ "domain": domain, "state": state, "hours": hours })).collect();
    Ok(Json(json!({ "own": { "domain": own.domain, "origin": own.origin, "fingerprint": own.fingerprint }, "servers": all, "relays": used, "open": relays.open, "nodes": nodes })))
}

#[derive(Deserialize)]
struct There {
    address: String,
    #[serde(default)]
    fingerprint: String,
}

/// What went wrong with another server, in words: the admin can do something about it.
fn trouble(why: impl Into<String>) -> Json<Value> {
    Json(json!({ "trouble": why.into() }))
}

/// Asks a server who it is, for the admin to compare with what its admin says.
async fn ask(State(app): State<App>, Admin(_): Admin, Json(there): Json<There>) -> Json<Value> {
    match peers::ask_about(&app.config, there.address.trim()).await {
        Ok(about) => Json(json!({ "domain": about.server, "origin": about.origin, "fingerprint": peers::fingerprint_of(&about) })),
        Err(why) => trouble(why),
    }
}

async fn approve(State(app): State<App>, Admin(who): Admin, Json(there): Json<There>) -> Result<Json<Value>> {
    let about = match peers::ask_about(&app.config, there.address.trim()).await {
        Ok(about) => about,
        Err(why) => return Ok(trouble(why)),
    };
    // What the admin looked at, and not what it says by now.
    if there.fingerprint.replace(' ', "") != peers::fingerprint_of(&about).replace(' ', "") {
        return Ok(trouble(format!("{} has another key than the one you looked at. Somebody may be in between.", about.server)));
    }
    if let Err(why) = peers::add(&app.config, &app.db, &about).await {
        return Ok(trouble(why));
    }
    admin::note(&app.db, Some(who.account), &format!("approved the server {}", about.server), None, "").await?;
    peers::look(&app).await?;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
struct Shares {
    everyone: bool,
}

async fn share(State(app): State<App>, Admin(who): Admin, Path(domain): Path<String>, Json(wants): Json<Shares>) -> Result<StatusCode> {
    if !peers::share(&app.db, &domain, wants.everyone).await? {
        return Err(Code::NotFound.into());
    }
    admin::note(&app.db, Some(who.account), &format!("everyone's public posts {} with {domain}", if wants.everyone { "shared" } else { "no longer shared" }), None, "").await?;
    peers::look(&app).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn part(State(app): State<App>, Admin(who): Admin, Path(domain): Path<String>) -> Result<StatusCode> {
    // Or anything could be blocked by a slip, and the log would say it was a server.
    if !peers::remove(&app.db, &domain).await? {
        return Err(Code::NotFound.into());
    }
    admin::note(&app.db, Some(who.account), &format!("removed the server {domain}"), None, "").await?;
    // The running server parts with it by itself, which can take a while.
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Relay {
    domain: String,
}

async fn use_relay(State(app): State<App>, Admin(who): Admin, Json(new): Json<Relay>) -> Result<Json<Value>> {
    let name = match relay::name(&new.domain) {
        Ok(name) if name == app.config.domain => return Ok(trouble("That is this server itself.")),
        Ok(name) => name,
        Err(why) => return Ok(trouble(why)),
    };
    let wrong = relay::add(&app.config, &app.db, &name).await.map_err(Error::ours)?;
    admin::note(&app.db, Some(who.account), &format!("uses the relay {name}"), None, "").await?;
    // It is used from now on, and asked again by itself if something was wrong.
    Ok(Json(json!({ "wrong": wrong })))
}

async fn leave_relay(State(app): State<App>, Admin(who): Admin, Path(domain): Path<String>) -> Result<StatusCode> {
    if relay::leave(&app.db, Some(&domain)).await? == 0 {
        return Err(Code::NotFound.into());
    }
    admin::note(&app.db, Some(who.account), &format!("no longer uses the relay {domain}"), None, "").await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Open {
    open: String,
}

async fn be_relay(State(app): State<App>, Admin(who): Admin, Json(new): Json<Open>) -> Result<StatusCode> {
    let action = match new.open.as_str() {
        "on" => "is a relay for anyone",
        "ask" => "is a relay for those let in",
        "off" => "is no relay",
        _ => return Err(Code::BadRequest.into()),
    };
    relay::open(&app.db, &new.open).await?;
    admin::note(&app.db, Some(who.account), action, None, "").await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Node {
    state: String,
}

/// Lets a server in that waits, or bans one, or ends its ban.
async fn let_in(State(app): State<App>, Admin(who): Admin, Path(domain): Path<String>, Json(new): Json<Node>) -> Result<StatusCode> {
    let action = match new.state.as_str() {
        "listed" => "let into the relay",
        "blocked" => "banned from the relay",
        "free" => "no longer banned from the relay",
        _ => return Err(Code::BadRequest.into()),
    };
    let domain = relay::name(&domain).map_err(|_| Code::BadRequest)?;
    if !relay::set(&app.db, &domain, &new.state).await? {
        return Err(Code::Conflict.into());
    }
    admin::note(&app.db, Some(who.account), &format!("{action}: {domain}"), None, "").await?;
    Ok(StatusCode::NO_CONTENT)
}

// How it runs.

async fn health(State(app): State<App>, _: Overseer) -> Result<Json<Value>> {
    Ok(Json(json!({ "numbers": metrics::words(&app), "errors": errors::all(&app.db, None).await? })))
}

async fn forget_errors(State(app): State<App>, Admin(_): Admin) -> Result<StatusCode> {
    errors::clear(&app.db).await?;
    Ok(StatusCode::NO_CONTENT)
}

// The log.

#[derive(Deserialize)]
struct Before {
    before: Option<i64>,
}

#[derive(FromRow, Serialize)]
struct Line {
    id: i64,
    at: i64,
    /// None for the command line.
    by: Option<String>,
    action: String,
    about: Option<String>,
    reason: String,
}

async fn audit(State(app): State<App>, _: Overseer, Query(asked): Query<Before>) -> Result<Json<Value>> {
    let mut lines: Vec<Line> = sqlx::query_as(
        "select s.id, (extract(epoch from s.at) * 1000)::bigint as at, b.name as by, s.action, a.name as about, s.reason
         from server_audit s left join accounts b on b.id = s.by left join accounts a on a.id = s.about
         where s.id < $1 order by s.id desc limit $2",
    ).bind(asked.before.unwrap_or(i64::MAX)).bind(PAGE + 1).fetch_all(&app.db).await?;
    let more = lines.len() as i64 > PAGE;
    lines.truncate(PAGE as usize);
    Ok(Json(json!({ "lines": lines, "more": more })))
}
