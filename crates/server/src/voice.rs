//! Calls. LiveKit carries them: this makes the tokens that let people in, and keeps the database's list of who
//! is where the same as LiveKit's.
//!
//! LiveKit's webhook only says where to look. One task then asks LiveKit who is there and writes down what
//! changed, so news that is late, lost or told twice does no harm. The same look puts out whoever may no
//! longer be there, whatever took their permission away.
use std::{collections::{BTreeMap, BTreeSet}, time::Duration};

use axum::{Json, body::Bytes, extract::State, http::{HeaderMap, StatusCode, header}};
use data_encoding::{BASE64, BASE64URL_NOPAD};
use hmac::{Hmac, KeyInit, Mac};
use purrlor_protocol::{Answer, Change, Channel, Code, Event, Id, InCall, Kind, LogId, Member, Permission, Told};
use reqwest::Client;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::types::Uuid;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::{App, auth::sessions::SignedIn, config::Livekit, error::{Error, Result}, log::{Write, now}, peers, read::{self, Here}};

/// How long a token lets someone in. LiveKit gives those inside newer ones.
const GOOD: i64 = 10 * 60;
/// How long an answer from LiveKit may take.
const PATIENCE: Duration = Duration::from_secs(5);
/// How often everything is looked at, for news that never came.
const AGAIN: Duration = Duration::from_secs(60);

pub enum Job {
    /// Look at one call. `gone` is someone LiveKit said has just left it, who it may still list.
    Room { channel: Id, gone: Option<String> },
    /// Look at all of a Space's calls: who may be there may have changed.
    Space(Id),
    /// Look at every call there is.
    Everywhere,
    /// Put someone out.
    Out { channel: Id, account: Id },
    /// Tell someone's apps to go to another channel.
    Go { space: Id, channel: Id, account: Id },
}

impl Job {
    /// What an event means for calls, if anything.
    pub fn after(log: LogId, event: &Event) -> Option<Self> {
        let LogId::Space(space) = log else { return None };
        match event.kind.as_str() {
            "channel.deleted" => match event.change()? {
                Change::ChannelDeleted { channel } => Some(Self::Room { channel, gone: None }),
                _ => None,
            },
            "member.changed" | "member.left" | "space.changed" | "role.changed" | "role.deleted" | "channel.changed" => Some(Self::Space(space)),
            _ => None,
        }
    }
}

pub struct Voice {
    livekit: Option<Livekit>,
    http: Client,
    jobs: UnboundedSender<Job>,
}

impl Voice {
    pub fn new(livekit: Option<Livekit>) -> std::result::Result<(Self, UnboundedReceiver<Job>), String> {
        let (jobs, todo) = unbounded_channel();
        let http = Client::builder().timeout(PATIENCE).no_proxy().build().map_err(|error| format!("calls: {error}"))?;
        Ok((Self { livekit, http, jobs }, todo))
    }

    pub fn tell(&self, job: Job) {
        if self.livekit.is_some() {
            let _ = self.jobs.send(job);
        }
    }
}

impl App {
    /// Whether there are calls now. An admin can switch them off.
    pub(crate) fn has_calls(&self) -> bool {
        self.settings.now().calls
    }
}

/// Puts everyone out, since calls were switched off. `settle` lets nobody back in.
pub fn stop_all(app: &App) {
    app.voice.tell(Job::Everywhere);
}

/// Whether LiveKit answers now, for whoever looks after the server. None if there is none.
pub async fn answers(app: &App) -> Option<bool> {
    let livekit = app.voice.livekit.as_ref()?;
    Some(ask(app, livekit, "ListRooms", json!({ "roomList": true }), json!({})).await.is_ok())
}

type Hash = Hmac<Sha256>;

fn keyed(secret: &str, text: &str) -> Hash {
    let mut hash = <Hash as KeyInit>::new_from_slice(secret.as_bytes()).expect("a key of any length will do");
    hash.update(text.as_bytes());
    hash
}

/// A token for LiveKit: a JWT signed with the secret the two share.
fn token(livekit: &Livekit, about: Value) -> String {
    let seconds = now() / 1000;
    let mut claims = json!({ "iss": livekit.key, "nbf": seconds - 10, "exp": seconds + GOOD });
    if let (Value::Object(claims), Value::Object(about)) = (&mut claims, about) {
        claims.extend(about);
    }
    let part = |value: &Value| BASE64URL_NOPAD.encode(value.to_string().as_bytes());
    let text = format!("{}.{}", part(&json!({ "alg": "HS256", "typ": "JWT" })), part(&claims));
    let sign = BASE64URL_NOPAD.encode(&keyed(&livekit.secret, &text).finalize().into_bytes());
    format!("{text}.{sign}")
}

/// What a member may send in a voice channel, in LiveKit's words.
fn sources(may: impl Fn(Permission) -> bool, muted: bool) -> Vec<&'static str> {
    let all = [
        (Permission::VoiceSpeak, "microphone"), (Permission::VoiceVideo, "camera"),
        (Permission::VoiceScreen, "screen_share"), (Permission::VoiceScreen, "screen_share_audio"),
    ];
    all.into_iter().filter(|(permission, source)| may(*permission) && !(muted && *source == "microphone")).map(|(_, source)| source).collect()
}

/// Answers `get voice`.
pub fn way_in(app: &App, here: &Here, channel: &Channel) -> Result<Answer> {
    let livekit = app.voice.livekit.as_ref().filter(|_| app.has_calls()).ok_or(Code::NotFound)?;
    if channel.kind != Kind::Voice {
        return Err(Code::BadRequest.into());
    }
    here.need(Permission::VoiceJoin, Some(channel))?;
    let sources = sources(|permission| here.can(permission, Some(channel)), here.me.muted);
    // Who may speak may also say what is played together. An empty list of sources would mean all of them.
    let says = sources.contains(&"microphone");
    let grant = json!({ "roomJoin": true, "room": channel.id.to_string(), "canSubscribe": true, "canPublish": !sources.is_empty(), "canPublishSources": sources, "canPublishData": says });
    let token = token(livekit, json!({ "sub": here.me.account.to_string(), "name": here.me.name, "video": grant }));
    Ok(Answer::Voice { address: livekit.address.as_str().trim_end_matches('/').into(), token })
}

#[derive(Deserialize)]
struct Claims {
    iss: String,
    exp: i64,
    sha256: String,
}

/// Whether this is really from LiveKit: signed with our secret, and about this body.
fn signed(livekit: &Livekit, token: &str, body: &[u8]) -> bool {
    let read = || {
        let (text, sign) = token.rsplit_once('.')?;
        keyed(&livekit.secret, text).verify_slice(&BASE64URL_NOPAD.decode(sign.as_bytes()).ok()?).ok()?;
        serde_json::from_slice::<Claims>(&BASE64URL_NOPAD.decode(text.split_once('.')?.1.as_bytes()).ok()?).ok()
    };
    read().is_some_and(|claims| claims.iss == livekit.key && claims.exp >= now() / 1000 && claims.sha256 == BASE64.encode(&Sha256::digest(body)))
}

#[derive(Deserialize)]
struct News {
    event: String,
    room: Option<Room>,
    participant: Option<Person>,
}

#[derive(Deserialize)]
struct Room {
    name: String,
}

/// Someone in a call, as LiveKit has them. Its numbers come as text, and its names in two ways of writing.
#[derive(Deserialize)]
struct Person {
    sid: String,
    identity: String,
    #[serde(default)]
    state: Value,
    #[serde(default, alias = "joinedAt")]
    joined_at: Value,
    #[serde(default, alias = "joinedAtMs")]
    joined_at_ms: Value,
    #[serde(default)]
    permission: Option<Allowed>,
}

#[derive(Deserialize, Default)]
struct Allowed {
    #[serde(default, alias = "canPublish")]
    can_publish: bool,
    #[serde(default, alias = "canPublishSources")]
    can_publish_sources: Vec<Value>,
}

fn number(value: &Value) -> i64 {
    value.as_i64().or_else(|| value.as_str()?.parse().ok()).unwrap_or(0)
}

impl Person {
    fn since(&self) -> i64 {
        number(&self.joined_at_ms).max(number(&self.joined_at) * 1000)
    }

    fn gone(&self) -> bool {
        self.state == "DISCONNECTED" || self.state == 3
    }

    /// What they may send now. LiveKit writes sources as it does in its own code: `SCREEN_SHARE`.
    fn sources(&self) -> BTreeSet<String> {
        let Some(allowed) = self.permission.as_ref().filter(|allowed| allowed.can_publish) else { return BTreeSet::new() };
        let numbered = ["unknown", "camera", "microphone", "screen_share", "screen_share_audio"];
        allowed.can_publish_sources.iter().filter_map(|source| match source.as_u64() {
            Some(number) => numbered.get(number as usize).map(|name| (*name).into()),
            None => source.as_str().map(str::to_lowercase),
        }).collect()
    }
}

/// `POST /api/v1/voice/news`: LiveKit's webhook.
pub async fn news(State(app): State<App>, headers: HeaderMap, body: Bytes) -> Result<StatusCode> {
    let livekit = app.voice.livekit.as_ref().ok_or(Code::NotFound)?;
    let token = headers.get(header::AUTHORIZATION).and_then(|value| value.to_str().ok()).unwrap_or_default();
    if !signed(livekit, token.trim_start_matches("Bearer "), &body) {
        return Err(Code::Forbidden.into());
    }
    let news: News = serde_json::from_slice(&body).map_err(|_| Code::BadRequest)?;
    let channel = news.room.and_then(|room| room.name.parse().ok());
    if let (Some(channel), "participant_joined" | "participant_left" | "participant_connection_aborted" | "room_finished") = (channel, news.event.as_str()) {
        let gone = news.participant.filter(|_| news.event != "participant_joined").map(|person| person.sid);
        app.voice.tell(Job::Room { channel, gone });
    }
    Ok(StatusCode::OK)
}

#[derive(Deserialize)]
pub struct Gone {
    channel: Id,
}

/// `POST /api/v1/voice/leave`: an app that is being closed says so. It has no time left to tell LiveKit, which
/// would wait for it to come back.
pub async fn gone(State(app): State<App>, SignedIn(who): SignedIn, Json(Gone { channel }): Json<Gone>) -> StatusCode {
    app.voice.tell(Job::Out { channel, account: who.account });
    StatusCode::NO_CONTENT
}

/// Why LiveKit didn't do something.
enum Not {
    /// Nothing of that name.
    There,
    /// It isn't running, and so carries no calls.
    Up,
    Other(String),
}

async fn ask(app: &App, livekit: &Livekit, what: &str, grant: Value, body: Value) -> std::result::Result<Value, Not> {
    let url = format!("{}/twirp/livekit.RoomService/{what}", livekit.inside.as_str().trim_end_matches('/'));
    let token = token(livekit, json!({ "video": grant }));
    let other = |error: reqwest::Error| if error.is_connect() { Not::Up } else { Not::Other(error.without_url().to_string()) };
    let answer = app.voice.http.post(url).bearer_auth(token).header(header::CONTENT_TYPE, "application/json").body(body.to_string()).send().await.map_err(other)?;
    let status = answer.status();
    let bytes = answer.bytes().await.map_err(other)?;
    match status {
        StatusCode::NOT_FOUND => Err(Not::There),
        status if status.is_success() => serde_json::from_slice(&bytes).map_err(|error| Not::Other(error.to_string())),
        status => Err(Not::Other(format!("{status} {}", String::from_utf8_lossy(&bytes[..bytes.len().min(300)])))),
    }
}

/// Says what went wrong, if it was something else than there being nothing to do it to.
fn heed(what: &str, done: std::result::Result<Value, Not>) {
    if let Err(Not::Other(why)) = done {
        tracing::warn!("LiveKit, {what}: {why}");
    }
}

pub fn start(app: App, mut todo: UnboundedReceiver<Job>) {
    if app.voice.livekit.is_none() {
        return;
    }
    tokio::spawn(async move {
        let mut again = tokio::time::interval(AGAIN);
        again.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            let done = tokio::select! {
                job = todo.recv() => match job {
                    Some(job) => work(&app, job).await,
                    None => return,
                },
                _ = again.tick() => everywhere(&app).await,
            };
            if let Err(error) = done {
                tracing::warn!("calls: {:?}", error.0);
            }
        }
    });
}

async fn work(app: &App, job: Job) -> Result<()> {
    match job {
        Job::Room { channel, gone } => settle(app, channel, gone.as_deref()).await,
        Job::Space(space) => {
            let channels: Vec<Uuid> = sqlx::query_scalar("select distinct c.channel from calls c join spaces s on s.id = c.space where c.space = $1 and s.home is null").bind(space.0).fetch_all(&app.db).await?;
            for channel in channels {
                settle(app, Id(channel), None).await?;
            }
            Ok(())
        }
        Job::Everywhere => everywhere(app).await,
        Job::Out { channel, account } => {
            put_out(app, channel, account).await;
            settle(app, channel, None).await
        }
        Job::Go { space, channel, account } => {
            let server: Option<Option<String>> = sqlx::query_scalar("select server from accounts where id = $1").bind(account.0).fetch_optional(&app.db).await?;
            if let Some(server) = server.flatten() {
                return peers::tell(app, &mut *app.db.acquire().await?, &server, &Told::Move { account, space, channel }).await;
            }
            for wire in app.hub.wires().iter().filter(|wire| wire.account == account) {
                wire.go(space, channel);
            }
            Ok(())
        }
    }
}

/// Every call LiveKit has or we think it has.
async fn everywhere(app: &App) -> Result<()> {
    let Some(livekit) = &app.voice.livekit else { return Ok(()) };
    let rooms = match ask(app, livekit, "ListRooms", json!({ "roomList": true }), json!({})).await {
        Ok(answer) => answer["rooms"].as_array().cloned().unwrap_or_default(),
        Err(Not::Up | Not::There) => {
            tracing::warn!("LiveKit doesn't answer at {}", livekit.inside);
            Vec::new()
        }
        Err(Not::Other(why)) => {
            tracing::warn!("LiveKit, listing calls: {why}");
            return Ok(());
        }
    };
    let ours: Vec<Uuid> = sqlx::query_scalar("select distinct c.channel from calls c join spaces s on s.id = c.space where s.home is null").fetch_all(&app.db).await?;
    let theirs = rooms.iter().filter_map(|room| room["name"].as_str()?.parse::<Id>().ok());
    for channel in theirs.chain(ours.into_iter().map(Id)).collect::<BTreeSet<_>>() {
        settle(app, channel, None).await?;
    }
    Ok(())
}

async fn put_out(app: &App, channel: Id, account: Id) {
    if let Some(livekit) = &app.voice.livekit {
        let room = channel.to_string();
        let done = ask(app, livekit, "RemoveParticipant", json!({ "roomAdmin": true, "room": room }), json!({ "room": room, "identity": account.to_string() })).await;
        heed("putting someone out", done);
    }
}

/// Makes our list of who is in one call the same as LiveKit's, and puts out those who may not be there.
///
/// Only one task does this, so an older answer can't be written over a newer one.
async fn settle(app: &App, channel: Id, gone: Option<&str>) -> Result<()> {
    let Some(livekit) = &app.voice.livekit else { return Ok(()) };
    let room = channel.to_string();
    let admin = json!({ "roomAdmin": true, "room": room });
    let space: Option<(Uuid, bool)> = sqlx::query_as("select c.space, s.home is null from channels c join spaces s on s.id = c.space where c.id = $1").bind(channel.0).fetch_optional(&app.db).await?;
    if let Some((_, false)) = space {
        // Its own server looks after those.
        return Ok(());
    }
    let Some(space) = space.map(|(space, _)| Id(space)) else {
        heed("ending a call", ask(app, livekit, "DeleteRoom", json!({ "roomCreate": true, "roomAdmin": true, "room": room }), json!({ "room": room })).await);
        return Ok(());
    };
    let people: Vec<Person> = match ask(app, livekit, "ListParticipants", admin.clone(), json!({ "room": room })).await {
        Ok(mut answer) => match answer["participants"].take() {
            Value::Null => Vec::new(),
            people => serde_json::from_value(people).map_err(Error::ours)?,
        },
        Err(Not::There | Not::Up) => Vec::new(),
        Err(Not::Other(why)) => {
            tracing::warn!("LiveKit, asking who is in a call: {why}");
            return Ok(());
        }
    };
    let mut there = BTreeMap::new();
    for person in people.into_iter().filter(|person| !person.gone() && Some(person.sid.as_str()) != gone) {
        if let Ok(account) = person.identity.parse::<Id>() {
            there.insert(account, person);
        }
    }

    // One account is in one call. Where they went last is where they are.
    let (mut out, mut elsewhere) = (Vec::new(), Vec::new());
    let accounts: Vec<Uuid> = there.keys().map(|account| account.0).collect();
    let others: Vec<(Uuid, Uuid, Uuid, i64)> = sqlx::query_as("select account, space, channel, since from calls where account = any($1) and channel <> $2 and space in (select id from spaces where home is null)").bind(accounts).bind(channel.0).fetch_all(&app.db).await?;
    for (account, space, other, since) in others {
        let account = Id(account);
        if there.get(&account).is_some_and(|person| person.since() >= since) {
            elsewhere.push((Id(space), Id(other), account));
        } else {
            there.remove(&account);
            out.push(account);
        }
    }
    for (space, other, account) in elsewhere {
        left(app, space, other, account).await?;
        put_out(app, other, account).await;
    }

    let mut write = Write::begin(&app.db).await?;
    let log = LogId::Space(space);
    match write.lock(log).await {
        Err(error) if error.0.code == Code::NotFound => return Ok(()),
        locked => locked?,
    };
    let at = write.at;
    let Some(found) = read::channels(&app.config.domain, write.db(), space, Some(channel)).await?.pop() else { return Ok(()) };
    let (Some(whole), roles) = (read::space(app, write.db(), space).await?, read::roles(write.db(), space).await?) else { return Ok(()) };
    let before: BTreeSet<Id> = sqlx::query_scalar("select account from calls where channel = $1").bind(channel.0).fetch_all(write.db()).await?.into_iter().map(Id).collect();
    let (mut allowed, mut now_there) = (Vec::new(), BTreeSet::new());
    for (account, person) in &there {
        let member = read::member(app, write.db(), space, *account).await?.map(|(member, _)| member);
        let may = |permission, member: &Member| whole.standing(&roles, member).can(permission, Some(&found.rules), at);
        let Some(member) = member.filter(|member| app.has_calls() && found.kind == Kind::Voice && may(Permission::VoiceJoin, member)) else {
            out.push(*account);
            continue;
        };
        let wanted: BTreeSet<String> = sources(|permission| may(permission, &member), member.muted).into_iter().map(str::to_owned).collect();
        if wanted != person.sources() {
            allowed.push((*account, wanted));
        }
        now_there.insert(*account);
        if !before.contains(account) {
            sqlx::query("insert into calls (account, space, channel, since) values ($1, $2, $3, $4) on conflict (account) do update set space = $2, channel = $3, since = $4, muted = false, deaf = false, screen = false").bind(account.0).bind(space.0).bind(channel.0).bind(person.since()).execute(write.db()).await?;
            let by = member.name.clone();
            write.add(log, &by, None, |_| Change::VoiceJoined(InCall { channel, account: *account, name: member.name, muted: false, deaf: false, screen: false })).await?;
        }
    }
    for account in before.difference(&now_there) {
        note_left(app, &mut write, space, channel, *account).await?;
    }
    write.commit(app).await?;

    for account in out {
        put_out(app, channel, account).await;
    }
    for (account, wanted) in allowed {
        let sources: Vec<String> = wanted.iter().map(|source| source.to_uppercase()).collect();
        let permission = json!({ "can_subscribe": true, "can_publish": !sources.is_empty(), "can_publish_data": wanted.contains("microphone"), "can_publish_sources": sources });
        heed("changing what someone may send", ask(app, livekit, "UpdateParticipant", admin.clone(), json!({ "room": room, "identity": account.to_string(), "permission": permission })).await);
    }
    Ok(())
}

async fn note_left(app: &App, write: &mut Write, space: Id, channel: Id, account: Id) -> Result<()> {
    let gone = sqlx::query("delete from calls where account = $1 and channel = $2").bind(account.0).bind(channel.0).execute(write.db()).await?;
    if gone.rows_affected() == 1 {
        let by = app.who_is(write.db(), account).await?;
        write.add(LogId::Space(space), &by, None, |_| Change::VoiceLeft { channel, account }).await?;
    }
    Ok(())
}

/// Someone turned up in another call.
async fn left(app: &App, space: Id, channel: Id, account: Id) -> Result<()> {
    let mut write = Write::begin(&app.db).await?;
    match write.lock(LogId::Space(space)).await {
        Err(error) if error.0.code == Code::NotFound => return Ok(()),
        locked => locked?,
    };
    note_left(app, &mut write, space, channel, account).await?;
    write.commit(app).await
}
