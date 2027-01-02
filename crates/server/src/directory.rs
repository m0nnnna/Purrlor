//! What a server has for everyone: the emotes its people share and the badges its admins give, with a copy of those of
//! the servers it knows. And what the admins do with them, and with bug reports. `docs/protocol.md`, "For everyone".
use std::time::Duration;

use axum::{Json, extract::{Path, Query as Asked, State}, http::StatusCode};
use purrlor_protocol::{Answer, Badge, Code, Directory, Emote, FromServer, Id, MAX_ALL_SHARED, MAX_BADGES, MAX_GIVEN, PeerAsk, Shared, encode, hash_of, is_emote_name, is_hash};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{FromRow, PgConnection, types::Uuid};

use crate::{App, admin, auth::sessions::{Admin, Keeper, Overseer, Who}, error::Result, log::now, peers::{self, Peer}, read::{used_as, used_of}};

/// How often another server is asked at most.
const AGAIN: (f64, f64) = (1.0 / 600.0, 1.0);
/// People with badges that are believed of one server.
const MOST_WORN: usize = 2000;
const PAGE: i64 = 50;
const PATIENCE: Duration = Duration::from_secs(10);

/// Which answer this is.
fn mark(directory: &Directory) -> String {
    data_encoding::HEXLOWER.encode(&Sha256::digest(encode(directory))[..12])
}

/// Of this server alone, or with what is here of others.
async fn read(app: &App, db: &mut PgConnection, all: bool) -> Result<Directory> {
    let badges: Vec<(Uuid, String, String)> = sqlx::query_as("select id, text, color from badges where $1 or server is null order by server is not null, text, id").bind(all).fetch_all(&mut *db).await?;
    let worn: Vec<(String, Vec<Uuid>)> = sqlx::query_as("select a.name, array_agg(g.badge order by g.place, g.badge) from badge_given g join accounts a on a.id = g.account where g.place is not null and a.gone is null group by a.name order by a.name").fetch_all(&mut *db).await?;
    let mut worn: Vec<(String, Vec<Uuid>)> = worn.into_iter().map(|(name, badges)| (app.full_name(&name), badges)).collect();
    if all {
        worn.extend(sqlx::query_as::<_, (String, Vec<Uuid>)>("select name, badges from badge_there order by name").fetch_all(&mut *db).await?);
    }
    let emotes: Vec<(Uuid, String, String, String, String)> = sqlx::query_as("select id, name, media, used, by from server_emotes where not hidden and ($1 or server is null) order by server is not null, server, name").bind(all).fetch_all(&mut *db).await?;
    Ok(Directory {
        badges: badges.into_iter().map(|(id, text, color)| Badge { id: Id(id), text, color }).collect(),
        worn: worn.into_iter().map(|(name, badges)| (name, badges.into_iter().map(Id).collect())).collect(),
        emotes: emotes.into_iter().map(|(id, name, hash, used, by)| Shared { emote: Emote { id: Id(id), name, media: app.media_name(&hash), used: used_of(&used) }, by }).collect(),
        projects: app.settings.now().bug_projects.clone(),
    })
}

fn new_to(known: &str, directory: Directory) -> (String, Option<Directory>) {
    let mark = mark(&directory);
    let directory = (mark != known).then_some(directory);
    (mark, directory)
}

/// For someone here.
pub async fn answer(app: &App, db: &mut PgConnection, who: &Who, known: &str) -> Result<Answer> {
    for peer in app.peers.list().into_iter().filter(|peer| peer.is_up()) {
        if app.buckets.take(format!("directory {}", peer.domain), AGAIN).is_ok() {
            let app = app.clone();
            // What they have is for the next one who asks.
            tokio::spawn(async move {
                if let Err(error) = ask(&app, &peer).await {
                    tracing::debug!("the emotes and badges of {}: {:?}", peer.domain, error.0.code);
                }
            });
        }
    }
    let (mark, directory) = new_to(known, read(app, db, true).await?);
    let given: Vec<(Uuid, String, String)> = sqlx::query_as("select b.id, b.text, b.color from badge_given g join badges b on b.id = g.badge where g.account = $1 order by g.place nulls last, b.text").bind(who.account.0).fetch_all(&mut *db).await?;
    let (share, keeps): (bool, bool) = sqlx::query_as("select may_share, keeps_emotes from accounts where id = $1").bind(who.account.0).fetch_one(db).await?;
    Ok(Answer::Directory { mark, directory, given: given.into_iter().map(|(id, text, color)| Badge { id: Id(id), text, color }).collect(), share, keeps })
}

/// The badges that these people wear, by full name, in the order they chose.
pub async fn worn(app: &App, db: &mut PgConnection, accounts: &[Uuid]) -> Result<Vec<(String, Vec<Badge>)>> {
    let rows: Vec<(String, Uuid, String, String)> = sqlx::query_as(
        "select name, id, text, color from (
             select a.name, g.place, b.id, b.text, b.color from badge_given g join badges b on b.id = g.badge join accounts a on a.id = g.account
             where g.account = any($1) and g.place is not null and a.gone is null
             union all
             select a.name, w.place, b.id, b.text, b.color from accounts a join badge_there t on t.server = a.server and t.name = '@' || a.name
             cross join unnest(t.badges) with ordinality w(badge, place) join badges b on b.id = w.badge and b.server = t.server where a.id = any($1) and a.gone is null
         ) worn order by name, place, id",
    ).bind(accounts).fetch_all(db).await?;
    let mut worn: Vec<(String, Vec<Badge>)> = Vec::new();
    for (name, id, text, color) in rows {
        let (name, badge) = (app.full_name(&name), Badge { id: Id(id), text, color });
        match worn.last_mut().filter(|(last, _)| *last == name) {
            Some((_, badges)) => badges.push(badge),
            None => worn.push((name, vec![badge])),
        }
    }
    Ok(worn)
}

/// For another server.
pub async fn answer_for(app: &App, known: &str) -> Result<Answer> {
    let (mark, directory) = new_to(known, read(app, &mut *app.db.acquire().await?, false).await?);
    Ok(Answer::Directory { mark, directory, given: Vec::new(), share: false, keeps: false })
}

/// Takes in what another server has for everyone, if it is something new.
async fn ask(app: &App, peer: &Peer) -> Result<()> {
    let known: Option<String> = sqlx::query_scalar("select mark from directories where server = $1").bind(&peer.domain).fetch_optional(&app.db).await?;
    let asked = PeerAsk::Directory { known: known.unwrap_or_default() };
    let FromServer::Got { answer: Answer::Directory { mark, directory: Some(theirs), .. }, .. } = peers::ask(app, peer, &asked, PATIENCE).await? else { return Ok(()) };
    take(app, peer, &mark, theirs).await
}

async fn take(app: &App, peer: &Peer, mark: &str, theirs: Directory) -> Result<()> {
    let _keeping = app.files.keeping.read().await;
    let mut tx = app.db.begin().await?;
    // What an admin hid here stays hidden.
    let hidden: Vec<String> = sqlx::query_scalar("select media from server_emotes where server = $1 and hidden").bind(&peer.domain).fetch_all(&mut *tx).await?;
    forget(&mut tx, &peer.domain).await?;
    for badge in theirs.badges.iter().filter(|badge| badge.is_fine()).take(MAX_BADGES as usize) {
        sqlx::query("insert into badges (id, server, text, color, at) values ($1, $2, $3, $4, $5) on conflict do nothing").bind(badge.id.0).bind(&peer.domain).bind(&badge.text).bind(&badge.color).bind(now()).execute(&mut *tx).await?;
    }
    // Only its own people, and only its own badges.
    for (name, badges) in theirs.worn.iter().filter(|(name, _)| peer.owns(name) && name.len() <= 320).take(MOST_WORN) {
        let badges: Vec<Uuid> = badges.iter().take(MAX_GIVEN as usize).map(|id| id.0).collect();
        sqlx::query("insert into badge_there (server, name, badges) select $1, $2, array_agg(b.id order by v.place) from unnest($3::uuid[]) with ordinality v(id, place) join badges b on b.id = v.id and b.server = $1 having count(*) > 0 on conflict do nothing")
            .bind(&peer.domain).bind(name).bind(badges).execute(&mut *tx).await?;
    }
    for Shared { emote, by } in theirs.emotes.iter().filter(|shared| peer.owns(&shared.by) && shared.by.len() <= 320 && is_emote_name(&shared.emote.name)).take(MAX_ALL_SHARED as usize) {
        let hash = hash_of(&emote.media);
        let file = purrlor_protocol::File { media: emote.media.clone(), kind: "image/png".into(), ..Default::default() };
        if is_hash(hash) && peers::note_file(app, &mut tx, &peer.domain, &file).await? {
            sqlx::query("insert into server_emotes (id, server, by, name, media, used, at, hidden) values ($1, $2, $3, $4, $5, $6, $7, $5 = any($8)) on conflict do nothing")
                .bind(emote.id.0).bind(&peer.domain).bind(by).bind(&emote.name).bind(hash).bind(used_as(emote.used)).bind(now()).bind(&hidden).execute(&mut *tx).await?;
        }
    }
    sqlx::query("insert into directories (server, mark, at) values ($1, $2, $3) on conflict (server) do update set mark = $2, at = $3").bind(&peer.domain).bind(mark).bind(now()).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}

/// Everything that came from a server.
pub async fn forget(db: &mut PgConnection, server: &str) -> sqlx::Result<()> {
    for table in ["badge_there", "badges", "server_emotes", "directories"] {
        sqlx::query(sqlx::AssertSqlSafe(format!("delete from {table} where server = $1"))).bind(server).execute(&mut *db).await?;
    }
    Ok(())
}

// What admins do, in the app.

#[derive(FromRow, Serialize)]
struct Kept {
    id: Uuid,
    name: String,
    media: String,
    by: String,
    server: Option<String>,
    used: String,
    hidden: bool,
    may_share: bool,
}

/// Everyone's emotes, those that were hidden first.
pub async fn emotes(State(app): State<App>, Keeper(who): Keeper) -> Result<Json<Value>> {
    let mut all: Vec<Kept> = sqlx::query_as("select e.id, e.name, e.media, e.by, e.server, e.used, e.hidden, coalesce(a.may_share, true) as may_share from server_emotes e left join accounts a on a.id = e.account order by not e.hidden, e.server is not null, e.server, e.name").fetch_all(&app.db).await?;
    all.iter_mut().for_each(|one| one.media = app.media_name(&one.media));
    let stopped: Vec<String> = sqlx::query_scalar("select name from accounts where not may_share order by name").fetch_all(&app.db).await?;
    let keepers: Vec<String> = sqlx::query_scalar("select name from accounts where keeps_emotes order by name").fetch_all(&app.db).await?;
    Ok(Json(json!({ "emotes": all, "stopped": stopped, "keepers": keepers, "admin": who.admin })))
}

#[derive(Deserialize)]
pub struct Hidden {
    hidden: bool,
}

pub async fn hide(State(app): State<App>, Keeper(who): Keeper, Path(emote): Path<Id>, Json(new): Json<Hidden>) -> Result<StatusCode> {
    who.must_be_confirmed()?;
    let named: Option<String> = sqlx::query_scalar("update server_emotes set hidden = $2 where id = $1 returning name").bind(emote.0).bind(new.hidden).fetch_optional(&app.db).await
        .map_err(|error| if error.as_database_error().is_some_and(|error| error.is_unique_violation()) { Code::Conflict.into() } else { crate::Error::from(error) })?;
    admin::note(&app.db, Some(who.account), &format!("{} the emote {}", if new.hidden { "hid" } else { "showed" }, named.ok_or(Code::NotFound)?), None, "").await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Takes out everything that one person shares, by full name. They can share again, but nothing that was hidden. What is on
/// another server would come back, so that is hidden.
pub async fn drop_all(State(app): State<App>, Keeper(who): Keeper, Path(name): Path<String>) -> Result<StatusCode> {
    who.must_be_confirmed()?;
    let own: Option<Uuid> = sqlx::query_scalar("select id from accounts where name = $1 and server is null").bind(app.stored_name(&name)).fetch_optional(&app.db).await?;
    let done = match own {
        Some(account) => sqlx::query("delete from server_emotes where account = $1 and not hidden").bind(account).execute(&app.db).await?,
        None => sqlx::query("update server_emotes set hidden = true where by = $1 and server is not null and not hidden").bind(&name).execute(&app.db).await?,
    };
    if done.rows_affected() == 0 {
        return Err(Code::NotFound.into());
    }
    admin::note(&app.db, Some(who.account), &match own { Some(_) => "removed all their shared emotes".into(), None => format!("hid all shared emotes of {name}") }, own.map(Id), "").await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct Keeps {
    keeps: bool,
}

/// Lets someone look after the shared emotes, or no more.
pub async fn let_keep(State(app): State<App>, Admin(who): Admin, Path(name): Path<String>, Json(new): Json<Keeps>) -> Result<StatusCode> {
    let account: Option<Uuid> = sqlx::query_scalar("update accounts set keeps_emotes = $2 where name = $1 and server is null and gone is null returning id").bind(app.stored_name(&name)).bind(new.keeps).fetch_optional(&app.db).await?;
    admin::note(&app.db, Some(who.account), if new.keeps { "looks after shared emotes" } else { "looks after shared emotes no more" }, Some(Id(account.ok_or(Code::NotFound)?)), "").await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct May {
    share: bool,
}

/// Who looks after the emotes does this too, but not to an admin or another like them.
pub async fn let_share(State(app): State<App>, Keeper(who): Keeper, Path(name): Path<String>, Json(new): Json<May>) -> Result<StatusCode> {
    who.must_be_confirmed()?;
    let above: bool = sqlx::query_scalar("select exists (select from accounts where name = $1 and server is null and (admin or keeps_emotes))").bind(app.stored_name(&name)).fetch_one(&app.db).await?;
    if above && !who.admin {
        return Err(Code::Forbidden.into());
    }
    let account: Option<Uuid> = sqlx::query_scalar("update accounts set may_share = $2 where name = $1 and server is null returning id").bind(app.stored_name(&name)).bind(new.share).fetch_optional(&app.db).await?;
    admin::note(&app.db, Some(who.account), if new.share { "may share emotes again" } else { "may not share emotes" }, Some(Id(account.ok_or(Code::NotFound)?)), "").await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The badges of this server and who has them.
pub async fn badges(State(app): State<App>, _: Overseer) -> Result<Json<Value>> {
    let all: Vec<(Uuid, String, String, Vec<String>)> = sqlx::query_as("select b.id, b.text, b.color, array(select a.name from badge_given g join accounts a on a.id = g.account where g.badge = b.id order by a.name) from badges b where b.server is null order by b.text, b.id").fetch_all(&app.db).await?;
    Ok(Json(json!({ "badges": all.into_iter().map(|(id, text, color, people)| json!({ "id": id, "text": text, "color": color, "people": people })).collect::<Vec<_>>() })))
}

#[derive(Deserialize)]
pub struct New {
    text: String,
    color: String,
}

pub async fn make_badge(State(app): State<App>, Admin(who): Admin, Json(new): Json<New>) -> Result<Json<Value>> {
    let badge = Badge { id: Id::new(), text: new.text.trim().into(), color: new.color.to_lowercase() };
    if !badge.is_fine() {
        return Err(Code::BadRequest.into());
    }
    let made = sqlx::query("insert into badges (id, text, color, at) select $1, $2, $3, $4 where (select count(*) from badges where server is null) < $5").bind(badge.id.0).bind(&badge.text).bind(&badge.color).bind(now()).bind(MAX_BADGES).execute(&app.db).await?;
    if made.rows_affected() == 0 {
        return Err(Code::TooLarge.into());
    }
    admin::note(&app.db, Some(who.account), &format!("made the badge {}", badge.text), None, "").await?;
    Ok(Json(json!({ "id": badge.id })))
}

pub async fn drop_badge(State(app): State<App>, Admin(who): Admin, Path(badge): Path<Id>) -> Result<StatusCode> {
    let text: Option<String> = sqlx::query_scalar("delete from badges where id = $1 and server is null returning text").bind(badge.0).fetch_optional(&app.db).await?;
    admin::note(&app.db, Some(who.account), &format!("deleted the badge {}", text.ok_or(Code::NotFound)?), None, "").await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct Has {
    has: bool,
}

/// Gives someone here a badge, which they wear behind the others, or takes it back.
pub async fn give_badge(State(app): State<App>, Admin(who): Admin, Path((badge, name)): Path<(Id, String)>, Json(new): Json<Has>) -> Result<StatusCode> {
    let mut tx = app.db.begin().await?;
    let text: Option<String> = sqlx::query_scalar("select text from badges where id = $1 and server is null for update").bind(badge.0).fetch_optional(&mut *tx).await?;
    let account: Option<Uuid> = sqlx::query_scalar("select id from accounts where name = $1 and server is null and gone is null for update").bind(app.stored_name(&name)).fetch_optional(&mut *tx).await?;
    let (Some(text), Some(account)) = (text, account) else { return Err(Code::NotFound.into()) };
    let changed = if new.has {
        let (count, last, there): (i64, i32, bool) = sqlx::query_as("select count(*), coalesce(max(place), 0), coalesce(bool_or(badge = $2), false) from badge_given where account = $1").bind(account).bind(badge.0).fetch_one(&mut *tx).await?;
        if !there && count >= MAX_GIVEN {
            return Err(Code::TooLarge.into());
        }
        sqlx::query("insert into badge_given (badge, account, place) values ($1, $2, $3) on conflict do nothing").bind(badge.0).bind(account).bind(last + 1).execute(&mut *tx).await?
    } else {
        sqlx::query("delete from badge_given where badge = $1 and account = $2").bind(badge.0).bind(account).execute(&mut *tx).await?
    };
    tx.commit().await?;
    if changed.rows_affected() == 1 {
        admin::note(&app.db, Some(who.account), &format!("badge {text} {}", if new.has { "given" } else { "taken back" }), Some(Id(account)), "").await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(FromRow, Serialize)]
struct Bug {
    id: Uuid,
    at: i64,
    by: String,
    project: String,
    text: String,
    app: String,
    space: String,
    done_at: Option<i64>,
    done_by: Option<String>,
    reason: String,
}

#[derive(Deserialize)]
pub struct Which {
    #[serde(default)]
    project: String,
    #[serde(default)]
    open: bool,
    /// The time of the last one of the page before.
    before: Option<i64>,
}

pub async fn bugs(State(app): State<App>, _: Overseer, Asked(which): Asked<Which>) -> Result<Json<Value>> {
    let mut all: Vec<Bug> = sqlx::query_as("select id, at, by, project, text, app, space, done_at, done_by, reason from bug_reports where at < $1 and ($2 = '' or project = $2) and (not $3 or done_at is null) order by at desc limit $4")
        .bind(which.before.unwrap_or(i64::MAX)).bind(&which.project).bind(which.open).bind(PAGE + 1).fetch_all(&app.db).await?;
    let more = all.len() as i64 > PAGE;
    all.truncate(PAGE as usize);
    let projects: Vec<String> = sqlx::query_scalar("select distinct project from bug_reports order by project").fetch_all(&app.db).await?;
    Ok(Json(json!({ "bugs": all, "more": more, "projects": projects })))
}

#[derive(Deserialize)]
pub struct Outcome {
    open: bool,
    #[serde(default)]
    reason: String,
}

pub async fn close_bug(State(app): State<App>, Admin(who): Admin, Path(bug): Path<Id>, Json(new): Json<Outcome>) -> Result<StatusCode> {
    let reason: String = new.reason.chars().filter(|letter| !letter.is_control()).take(500).collect();
    let changed = sqlx::query("update bug_reports set done_at = case when $2 then null else $3 end, done_by = $4, reason = $5 where id = $1 and (done_at is null) <> $2")
        .bind(bug.0).bind(new.open).bind(now()).bind(&who.name).bind(reason.trim()).execute(&app.db).await?;
    if changed.rows_affected() == 0 { Err(Code::NotFound.into()) } else { Ok(StatusCode::NO_CONTENT) }
}
