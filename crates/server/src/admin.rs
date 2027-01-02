//! What a server's admin does from its command line: passwords, second steps, deactivating, hiding a public page,
//! and seeing how things are. `docs/server.md`.
//!
//! The running server has the connections and knows who is listening to which log, so what takes access away or
//! writes events is left for it in `orders`, which it looks at every second. With no server running, the command
//! does it itself.
use std::time::Duration;

use data_encoding::BASE32_NOPAD;
use purrlor_protocol::{Action, Code, Id, LogId, Page};
use sqlx::{PgPool, types::Uuid};

use crate::{
    App, Config, RUNNING,
    actions,
    auth::{self, sessions::Who},
    error::{Error, Result},
    hub::Stop,
    log::{Write, now},
    metrics, streams, takedown,
};

/// How long the command waits for the running server.
const PATIENCE: Duration = Duration::from_secs(30);

type Told<T> = std::result::Result<T, String>;

fn broken(error: sqlx::Error) -> String {
    format!("the database: {error}")
}

/// Someone as they are stored. A name with the name of this server or without.
async fn account(config: &Config, db: &PgPool, name: &str) -> Told<(Id, String)> {
    let name = name.trim().trim_start_matches('@').to_lowercase();
    let name = name.strip_suffix(&format!(":{}", config.domain)).unwrap_or(&name).to_owned();
    let found: Option<Uuid> = sqlx::query_scalar("select id from accounts where name = $1").bind(&name).fetch_optional(db).await.map_err(broken)?;
    Ok((Id(found.ok_or(format!("nobody here is called {name}"))?), name))
}

/// The same, of an account of this server that can still be signed in to.
async fn own(config: &Config, db: &PgPool, name: &str) -> Told<(Id, String)> {
    let (id, name) = account(config, db, name).await?;
    let fine: bool = sqlx::query_scalar("select server is null and gone is null from accounts where id = $1").bind(id.0).fetch_one(db).await.map_err(broken)?;
    if fine { Ok((id, name)) } else { Err(format!("{name} is of another server, or deactivated")) }
}

pub async fn running(db: &PgPool) -> sqlx::Result<bool> {
    sqlx::query_scalar("select exists (select from pg_stat_activity where datname = current_database() and application_name = $1)").bind(RUNNING).fetch_one(db).await
}

/// Has something done, and waits until it is. What it says is what couldn't be done with it.
async fn order(config: &Config, db: &PgPool, what: &str, account: impl Into<Option<Id>>, secret: &str, reason: &str) -> Told<String> {
    let id: i64 = sqlx::query_scalar("insert into orders (what, account, secret, reason) values ($1, $2, $3, $4) returning id")
        .bind(what).bind(account.into().map(|account| account.0)).bind(secret).bind(reason).fetch_one(db).await.map_err(broken)?;
    if !running(db).await.map_err(broken)? {
        let app = App::idle(config.clone(), db.clone()).await?;
        carry_out(&app).await.map_err(|error| format!("{error:?}"))?;
    }
    let from = tokio::time::Instant::now();
    loop {
        let (done, failed, said): (bool, Option<String>, String) = sqlx::query_as("select done, failed, said from orders where id = $1").bind(id).fetch_one(db).await.map_err(broken)?;
        if done {
            return match failed {
                Some(why) => Err(format!("it didn't work: {why}")),
                None => Ok(said),
            };
        }
        if from.elapsed() > PATIENCE {
            // So that it doesn't happen later, when nobody expects it.
            let dropped = sqlx::query("delete from orders where id = $1 and not taken").bind(id).execute(db).await.map_err(broken)?.rows_affected() > 0;
            return Err(if dropped { "the server didn't get to it, so nothing was changed. Is it running properly?" } else { "the server is still at it. Look at its log." }.into());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

pub(crate) fn new_password() -> String {
    BASE32_NOPAD.encode(&rand::random::<[u8; 10]>()).to_lowercase()
}

/// Gives someone a new password, which this returns, and signs them out everywhere.
pub async fn password(config: &Config, db: &PgPool, name: &str, reason: &str) -> Told<String> {
    let (id, _) = own(config, db, name).await?;
    let password = new_password();
    let hash = auth::hash(password.clone()).await.map_err(|error| format!("{error:?}"))?;
    order(config, db, "password", id, &hash, reason).await?;
    Ok(password)
}

pub async fn second(config: &Config, db: &PgPool, name: &str, reason: &str) -> Told<()> {
    let (id, _) = own(config, db, name).await?;
    order(config, db, "second", id, "", reason).await.map(drop)
}

/// Returns what they couldn't be taken out of, in words, or nothing.
pub async fn deactivate(config: &Config, db: &PgPool, name: &str, reason: &str) -> Told<String> {
    let (id, _) = own(config, db, name).await?;
    order(config, db, "deactivate", id, "", reason).await
}

/// Makes someone an admin, or no longer one. Whoever stops being one is connected again, as who they are now.
pub async fn mark_admin(config: &Config, db: &PgPool, name: &str, on: bool) -> Told<()> {
    let (id, name) = own(config, db, name).await?;
    auth::make_admin(db, &name, on).await.map_err(broken)?;
    note(db, None, if on { "made admin" } else { "no longer admin" }, Some(id), "").await.map_err(broken)?;
    if !on && running(db).await.map_err(broken)? {
        order(config, db, "reconnect", id, "", "").await?;
    }
    Ok(())
}

/// Creates an account, for the first admin of a new server.
pub async fn create(config: &Config, db: &PgPool, name: &str, password: String, admin: bool) -> Told<String> {
    let app = App::idle(config.clone(), db.clone()).await?;
    let name = app.stored_name(name);
    match make(&app, None, &name, password, admin).await {
        Ok(()) => Ok(name),
        Err(error) => Err(match error.0.code {
            Code::BadRequest => "a name is 2 to 32 of a-z, 0-9, dot, dash and underscore, and starts with a letter or number. A password has at least 8 characters".into(),
            Code::Conflict => format!("there is an account called {name} already"),
            _ => format!("{error:?}"),
        }),
    }
}

/// The same, with the server running. The name is as it is stored.
pub(crate) async fn make(app: &App, by: Option<Id>, name: &str, password: String, admin: bool) -> Result<()> {
    let fine = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(c);
    if !(2..=32).contains(&name.len()) || !name.chars().all(fine) || !name.starts_with(|c: char| c.is_ascii_alphanumeric()) {
        return Err(Code::BadRequest.into());
    }
    let (id, password) = (Id::new(), auth::hash(password).await?);
    let mut write = Write::begin(&app.db).await?;
    let made = sqlx::query("insert into accounts (id, name, password, admin) values ($1, $2, $3, $4) on conflict (name) do nothing")
        .bind(id.0).bind(name).bind(password).bind(admin).execute(write.db()).await?.rows_affected() > 0;
    if !made {
        return Err(Code::Conflict.into());
    }
    write.create(LogId::Account(id)).await?;
    sqlx::query("insert into server_audit (by, action, about) values ($1, $2, $3)").bind(by.map(|by| by.0)).bind(if admin { "admin account created" } else { "account created" }).bind(id.0).execute(write.db()).await?;
    write.commit(app).await
}

/// Hides someone from the public pages, their posts too (`hide`, `unhide`), or keeps only their page from people who
/// aren't signed in (`off`, `on`). It acts at once.
pub async fn page(config: &Config, db: &PgPool, name: &str, what: &str, reason: &str) -> Told<()> {
    let (id, _) = account(config, db, name).await?;
    turn_page(db, None, id, what, reason).await.map_err(broken)
}

pub(crate) async fn turn_page(db: &PgPool, by: Option<Id>, account: Id, what: &str, reason: &str) -> sqlx::Result<()> {
    let (set, said) = match what {
        "hide" => ("public_hidden = true", "public page hidden"),
        "unhide" => ("public_hidden = false", "public page shown again"),
        "off" => ("page_shut = true", "page kept from people who aren't signed in"),
        _ => ("page_shut = false", "whether people who aren't signed in see the page is up to its owner again"),
    };
    sqlx::query(sqlx::AssertSqlSafe(format!("update accounts set {set} where id = $1"))).bind(account.0).execute(db).await?;
    note(db, by, said, Some(account), reason).await
}

/// Without `by` it was done on the command line.
pub(crate) async fn note(db: &PgPool, by: Option<Id>, action: &str, about: Option<Id>, reason: &str) -> sqlx::Result<()> {
    sqlx::query("insert into server_audit (by, action, about, reason) values ($1, $2, $3, $4)").bind(by.map(|by| by.0)).bind(action).bind(about.map(|about| about.0)).bind(reason).execute(db).await?;
    Ok(())
}

/// Whether people can make an account themselves. The running server sees it within a second.
pub async fn sign_ups(db: &PgPool, on: bool) -> sqlx::Result<()> {
    sqlx::query("update settings set sign_up = $1").bind(on).execute(db).await?;
    note(db, None, if on { "signing up turned on" } else { "signing up turned off" }, None, "").await
}

/// The code to sign up with, if there is one.
pub async fn code(db: &PgPool) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("select nullif(sign_up_code, '') from settings").fetch_one(db).await
}

/// From now on people need a new one, and the one before opens nothing.
pub async fn new_code(db: &PgPool) -> sqlx::Result<String> {
    let code = new_password();
    sqlx::query("update settings set sign_up_code = $1").bind(&code).execute(db).await?;
    note(db, None, "new code to sign up with", None, "").await?;
    Ok(code)
}

pub async fn no_code(db: &PgPool) -> sqlx::Result<()> {
    sqlx::query("update settings set sign_up_code = ''").execute(db).await?;
    note(db, None, "signing up needs no code any more", None, "").await
}

pub async fn sign_up_email(db: &PgPool, on: bool) -> Told<()> {
    let done = sqlx::query("update settings set sign_up_email = $1 where not $1 or coalesce(mail_server, '') <> ''").bind(on).execute(db).await.map_err(broken)?;
    if done.rows_affected() == 0 {
        return Err("there is no mail server to send from. Set it in the app first, under Server admin, Features".into());
    }
    note(db, None, if on { "confirming an address to sign up turned on" } else { "confirming an address to sign up turned off" }, None, "").await.map_err(broken)
}

/// Gives someone another email address, or none.
pub async fn email(config: &Config, db: &PgPool, name: &str, new: &str) -> Told<()> {
    let (id, _) = own(config, db, name).await?;
    let app = App::idle(config.clone(), db.clone()).await?;
    auth::set_email(&app, id, new).await.map_err(|error| match error.0.code {
        Code::BadRequest => "that isn't an email address".into(),
        Code::Conflict => "another account has that address. `people` shows whose it is".into(),
        _ => format!("{error:?}"),
    })?;
    note(db, None, if new.is_empty() { "email address taken out" } else { "email address changed" }, Some(id), "").await.map_err(broken)
}

/// Everyone whose page is on, hidden or kept from visitors: name, and those three.
pub async fn pages(db: &PgPool) -> sqlx::Result<Vec<(String, bool, bool, bool)>> {
    sqlx::query_as("select name, public_page, public_hidden, page_shut from accounts where (public_page or public_hidden or page_shut) and gone is null order by name").fetch_all(db).await
}

/// Everyone of this server: name, admin, deactivated, when made, email address.
pub async fn people(db: &PgPool) -> sqlx::Result<Vec<(String, bool, bool, String, String)>> {
    sqlx::query_as("select name, admin, gone is not null, to_char(created_at at time zone 'utc', 'YYYY-MM-DD'), coalesce(email, '') from accounts where server is null order by name").fetch_all(db).await
}

/// What the admins did, newest first: when, who, what, about whom, why.
pub async fn audit(db: &PgPool, most: i64) -> sqlx::Result<Vec<(String, String, String, String, String)>> {
    sqlx::query_as(
        "select to_char(s.at at time zone 'utc', 'YYYY-MM-DD HH24:MI'), coalesce(b.name, 'command line'), s.action, coalesce(a.name, ''), s.reason
         from server_audit s left join accounts b on b.id = s.by left join accounts a on a.id = s.about order by s.id desc limit $1",
    ).bind(most).fetch_all(db).await
}

/// How much the running server does, in words.
pub async fn numbers(config: &Config, db: &PgPool) -> Told<String> {
    if !running(db).await.map_err(broken)? {
        return Err("the server isn't running, and it counts only while it does".into());
    }
    let said = order(config, db, "metrics", None, "", "").await?;
    sqlx::query("delete from orders where what = 'metrics' and done").execute(db).await.map_err(broken)?;
    Ok(said)
}

/// What opens the numbers for Prometheus, or a new one, after which the one before opens nothing.
pub async fn numbers_token(config: &Config, db: &PgPool, new: bool) -> Told<String> {
    let app = App::idle(config.clone(), db.clone()).await?;
    if new { metrics::new_token(&app).await } else { metrics::token(&app).await }.map_err(broken)
}

/// A live stream or one that is over, as the command line lists them.
#[derive(sqlx::FromRow)]
pub struct Streamed {
    pub id: Uuid,
    pub name: String,
    pub title: String,
    pub began: String,
    pub live: bool,
    pub ready: bool,
    pub minutes: i64,
    pub lines: i64,
    pub size: i64,
    /// The replay's files, in the folder PURRLOR_RECORDINGS says.
    pub files: Vec<String>,
}

pub async fn streamed(db: &PgPool, one: Option<Id>) -> sqlx::Result<Vec<Streamed>> {
    sqlx::query_as(
        "select s.id, a.name, s.title, to_char(to_timestamp(s.at / 1000.0) at time zone 'utc', 'YYYY-MM-DD HH24:MI') as began, s.ended is null as live, s.ready,
            (coalesce(s.ended, (extract(epoch from now()) * 1000)::bigint) - s.at) / 60000 as minutes, (select count(*) from stream_lines where stream = s.id and not deleted) as lines,
            (select coalesce(sum(size), 0)::bigint from stream_parts where stream = s.id) as size, array(select 'kept/' || replace(s.id::text, '-', '') || '/' || file from stream_parts where stream = s.id order by part) as files
         from streams s join accounts a on a.id = s.account where $1::uuid is null or s.id = $1 order by s.ended is not null, s.n desc",
    ).bind(one.map(|one| one.0)).fetch_all(db).await
}

/// Its chat, one line of JSON for each thing someone said.
pub async fn stream_chat(config: &Config, db: &PgPool, id: Id) -> sqlx::Result<Vec<String>> {
    let lines: Vec<(i64, String, String)> = sqlx::query_as("select l.at, a.name, l.text from stream_lines l join accounts a on a.id = l.account where l.stream = $1 and not l.deleted order by l.n").bind(id.0).fetch_all(db).await?;
    Ok(lines.into_iter().map(|(at, name, text)| serde_json::json!({ "at": at, "by": if name.contains(':') { name } else { format!("{name}:{}", config.domain) }, "text": text }).to_string()).collect())
}

pub async fn stop_stream(config: &Config, db: &PgPool, id: Id, delete: bool, reason: &str) -> Told<()> {
    let found = streamed(db, Some(id)).await.map_err(broken)?;
    let stream = found.first().ok_or("there is no such stream. `streams` lists them")?;
    match (delete, stream.live, stream.ready) {
        (false, false, _) => return Err("it is over already".into()),
        (true, true, _) => return Err("it is live. End it first".into()),
        (true, _, false) => return Err("its replay is still being put away. Try again in a minute".into()),
        _ => {}
    }
    order(config, db, if delete { "stream.delete" } else { "stream.end" }, None, &id.to_string(), reason).await.map(drop)
}

/// Whose files, or those of one album, to take down. And who that is.
pub async fn files_of(config: &Config, db: &PgPool, name: &str, album: Option<&str>) -> Told<(Id, Vec<String>)> {
    let (id, name) = account(config, db, name).await?;
    let all = match album {
        Some(album) => takedown::album(db, id, album).await.map_err(|error| format!("{error:?}"))?,
        None => takedown::of(db, id).await.map_err(broken)?,
    };
    if all.is_empty() {
        return Err(match album { Some(album) => format!("{name} has no album called {album} with pictures in it"), None => format!("{name} shows no files to everyone") });
    }
    Ok((id, all))
}

pub async fn delete_files(config: &Config, db: &PgPool, reason: &str) -> Told<usize> {
    let app = App::idle(config.clone(), db.clone()).await?;
    takedown::delete(&app, None, reason).await.map_err(|error| format!("{error:?}"))
}

/// How much there is. Sizes are in bytes.
#[derive(sqlx::FromRow, serde::Serialize)]
pub struct Counts {
    pub people: i64,
    pub admins: i64,
    pub spaces: i64,
    pub messages: i64,
    pub files: i64,
    pub size: i64,
    pub database: i64,
}

pub async fn counts(db: &PgPool) -> sqlx::Result<Counts> {
    sqlx::query_as(
        "select (select count(*) from accounts where server is null and gone is null) as people,
                (select count(*) from accounts where server is null and gone is null and admin) as admins,
                (select count(*) from spaces where home is null and dm is null) as spaces,
                (select count(*) from messages) as messages,
                (select count(*) from media where here) as files,
                (select coalesce(sum(size), 0)::bigint from media where here) as size,
                pg_database_size(current_database()) as database",
    ).fetch_one(db).await
}

/// How things are, in lines.
pub async fn status(db: &PgPool) -> sqlx::Result<String> {
    let Counts { people, admins, spaces, messages, files, size, database } = counts(db).await?;
    let connected = if running(db).await? {
        let connected: i32 = sqlx::query_scalar("select connected from settings").fetch_one(db).await?;
        connected.to_string()
    } else {
        "the server isn't running".into()
    };
    let megabytes = |bytes: i64| format!("{:.1} MB", bytes as f64 / 1_000_000.0);
    Ok(format!(
        "people     {people}\nadmins     {admins}\nconnected  {connected}\nspaces     {spaces}\nmessages   {messages}\nfiles      {files}, {}\ndatabase   {}",
        megabytes(size), megabytes(database),
    ))
}

/// The running server's side: looks for orders every second.
pub(crate) fn start(app: App) {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(Duration::from_secs(1));
        loop {
            every.tick().await;
            if let Err(error) = carry_out(&app).await {
                tracing::warn!("orders: {:?}", error.0);
            }
        }
    });
}

async fn carry_out(app: &App) -> Result<()> {
    let due: Vec<(i64, String, Option<Uuid>, String, String)> = sqlx::query_as(
        "update orders set taken = true where id in (select id from orders where not taken order by id for update skip locked) returning id, what, account, secret, reason",
    ).fetch_all(&app.db).await?;
    for (id, what, account, secret, reason) in due {
        let done = match account {
            Some(account) => one(app, None, &what, Id(account), &secret, &reason).await,
            None => about_nobody(app, &what, &secret, &reason).await,
        };
        let (said, failed) = match done {
            Ok(said) => (said, None),
            Err(error) => (String::new(), Some(error.0.reference.map_or_else(|| format!("{:?}", error.0.code), |reference| format!("see the server's log, {reference}")))),
        };
        sqlx::query("update orders set done = true, secret = '', said = $2, failed = $3 where id = $1").bind(id).bind(said).bind(failed).execute(&app.db).await?;
    }
    // The command line sets some of them too.
    crate::settings::look(app).await?;
    let connected = app.connected() as i32;
    sqlx::query("update settings set connected = $1 where connected <> $1").bind(connected).execute(&app.db).await?;
    Ok(())
}

async fn about_nobody(app: &App, what: &str, secret: &str, reason: &str) -> Result<String> {
    match what {
        "metrics" => return Ok(metrics::words(app)),
        "stream.end" | "stream.delete" => actions::stream_by_order(app, secret.parse().map_err(|_| Code::BadRequest)?, what == "stream.delete", reason).await?,
        other => return Err(Error::ours(format!("an order to {other}"))),
    }
    Ok(String::new())
}

/// Without `by` it comes from the command line.
pub(crate) async fn one(app: &App, by: Option<Id>, what: &str, account: Id, secret: &str, reason: &str) -> Result<String> {
    let name = app.who_is(&app.db, account).await?;
    match what {
        "password" => {
            let mut write = Write::begin(&app.db).await?;
            sqlx::query("update accounts set password = $2 where id = $1 and gone is null").bind(account.0).bind(secret).execute(write.db()).await?;
            sqlx::query("insert into server_audit (by, action, about, reason) values ($1, 'password reset', $2, $3)").bind(by.map(|by| by.0)).bind(account.0).bind(reason).execute(write.db()).await?;
            // Before the sessions go, so that their devices are told too.
            auth::tell(&mut write, account, &name, None, "password").await?;
            sqlx::query("delete from sessions where account = $1").bind(account.0).execute(write.db()).await?;
            write.commit(app).await?;
            app.hub.stop(Stop::SignedOut, |whose, _| whose == account);
        }
        "second" => auth::drop_second(app, account, by, &name, reason).await?,
        "deactivate" => return deactivated(app, by, account, name, reason).await,
        "reconnect" => app.hub.stop(Stop::Going, |whose, _| whose == account),
        other => return Err(Error::ours(format!("an order to {other}"))),
    }
    Ok(String::new())
}

/// As the server before this one did it: they can't sign in, their sessions end, the name stays taken, they leave
/// every Space and their name and picture are cleared. Their messages and posts stay, but nothing of theirs is
/// shown to people who aren't signed in.
async fn deactivated(app: &App, by: Option<Id>, account: Id, name: String, reason: &str) -> Result<String> {
    // First, so that nothing lets them back in while the rest is done.
    let mut tx = app.db.begin().await?;
    sqlx::query("update accounts set gone = $2, password = '', email = null, admin = false, keeps_emotes = false, public_page = false where id = $1").bind(account.0).bind(now()).execute(&mut *tx).await?;
    for kind in ["sessions", "passkeys", "authenticators", "recovery_codes", "push_subscriptions"] {
        sqlx::query(sqlx::AssertSqlSafe(format!("delete from {kind} where account = $1"))).bind(account.0).execute(&mut *tx).await?;
    }
    sqlx::query("insert into server_audit (by, action, about, reason) values ($1, 'deactivated', $2, $3)").bind(by.map(|by| by.0)).bind(account.0).bind(reason).execute(&mut *tx).await?;
    tx.commit().await?;
    app.hub.stop(Stop::SignedOut, |whose, _| whose == account);
    streams::tell(app, streams::Job::Cut(account));

    // What only they could see.
    for kind in ["old_messages", "old_data", "nsfw_mine", "saved", "reminders", "follows", "hearing", "feed_pictures", "post_mutes", "commission_waits", "badge_given", "server_emotes", "page_drafts", "draft_media"] {
        sqlx::query(sqlx::AssertSqlSafe(format!("delete from {kind} where account = $1"))).bind(account.0).execute(&app.db).await?;
    }

    // The rest is what they could have done themselves, done in their name.
    let who = Who { account, name, admin: false, session: Id::new(), confirmed: true, has_second: false, needs_second: false };
    let spaces: Vec<Uuid> = sqlx::query_scalar("select space from members where account = $1").bind(account.0).fetch_all(&app.db).await?;
    let mut kept = 0;
    for space in spaces {
        if act(app, &who, Action::SpaceLeave { space: Id(space) }).await.is_err() {
            kept += 1;
        }
    }
    let empty = || Some(String::new());
    act(app, &who, Action::ProfileChange { display: empty(), bio: empty(), color: None, avatar: empty(), banner: empty(), page: Some(Page::default()), style: None, plain: true }).await?;
    Ok(if kept == 0 { String::new() } else { format!("{kept} Spaces or DMs they own couldn't be left. They are still in them, but can't sign in.") })
}

/// As `actions::act`, waiting where someone doing it all at once would be told to.
async fn act(app: &App, who: &Who, action: Action) -> Result<()> {
    loop {
        match actions::act(app, who, action.clone()).await {
            Err(error) if error.0.wait.is_some() => tokio::time::sleep(Duration::from_millis(error.0.wait.unwrap_or_default())).await,
            done => return done.map(drop),
        }
    }
}
