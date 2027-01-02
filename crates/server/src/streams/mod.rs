//! Live streams. MediaMTX takes them from OBS or a browser, passes them on and records them. `docs/protocol.md`,
//! "Live streams".
//!
//! MediaMTX asks us whether a key may stream (`door`). Everything else goes by looking: one task asks it which
//! streams it has, and writes down which began, broke off, came back or ended. So news that is lost does no
//! harm, and nor does a restart of either side. Viewers get the stream through here (`watch`), which is how it
//! is known how many there are, and that there aren't more than the server can send to.
mod whole;

use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError, atomic::{AtomicBool, Ordering}},
    time::{Duration, Instant},
};

use axum::{
    Json,
    body::{Body, Bytes},
    extract::{Path, Query, Request, State},
    http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use purrlor_protocol::{Addresses, Answer, Code, File, FromServer, Id, LINES, Line, Muted, REPLAYS, Replay, Stream, StreamNow, StreamPage, StreamProblem, StreamSetup, decode};
use reqwest::Client;
use serde::Deserialize;
use sqlx::{FromRow, PgConnection, types::Uuid};
use subtle::ConstantTimeEq;
use tokio::{fs, sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel}};
use tower::ServiceExt;
use tower_http::services::ServeFile;

use crate::{App, auth::sessions::Who, config::Mediamtx, error::{Error, Result}, log::now, media::{disposition, sign, signed}, posts::{Opens, Someone}};

/// How often MediaMTX is asked when nobody is live, for what the door didn't hear of.
const IDLE: Duration = Duration::from_secs(30);
/// And while it doesn't answer.
const GONE: Duration = Duration::from_secs(5);
/// How long after someone was let in they are expected to go live. MediaMTX first looks what they send.
const COMING: Duration = Duration::from_secs(20);
/// How long an answer about streams may take, and how long a piece of one, which is waited for until it is there.
const PATIENCE: Duration = Duration::from_secs(5);
const PIECE: Duration = Duration::from_secs(20);
/// A viewer who has asked for nothing for this long is gone.
const SILENT: Duration = Duration::from_secs(30);
/// Players one person can have on one stream. One that has been silent a little is given up for another.
const PLAYERS: usize = 3;
const PAUSED: Duration = Duration::from_secs(4);
/// What a stream is taken to need until it has been measured, in bits a second.
const GUESS: f64 = 2_500_000.0;
/// How long a stream's rate is measured over, and how far above what is allowed ends it. Encoders vary.
const MEASURED: Duration = Duration::from_secs(20);
const LEEWAY: f64 = 1.25;
/// How long a key rests after its stream was ended from an app: OBS tries again by itself for a while.
pub const REST: i64 = 60 * 60 * 1000;
/// How long after a stream the next one of the same person can begin, so that what was recorded of the two is
/// told apart for certain.
pub const REST_BETWEEN: i64 = 10_000;
/// How long a recording must have been left alone before it is touched.
const STILL: Duration = Duration::from_secs(1);
/// How long someone is told why their stream didn't start.
const TOLD: Duration = Duration::from_secs(10 * 60);
/// How long an address to watch or play from works, in seconds.
const DAY: i64 = 24 * 60 * 60;
/// Lines sent at once to someone who was away. With more there is a hole.
const MISSED: i64 = 200;

pub enum Job {
    /// Something in this stream's chat changed.
    Said(Id),
    /// How this stream stands changed. MediaMTX may have to be told.
    Changed(Id),
    /// Cut off whatever this account sends.
    Cut(Id),
    /// Someone was let in.
    Coming,
}

/// Whoever watches: someone with an account, or a guest, who isn't signed in and has an ID for this one visit.
#[derive(Clone, Copy, PartialEq)]
struct Watcher {
    id: Id,
    guest: bool,
}

impl Watcher {
    fn account(id: Id) -> Self {
        Self { id, guest: false }
    }

    /// What the address of a live stream is signed for. A guest's opens nothing as anyone else's.
    fn watches(self) -> &'static str {
        if self.guest { "stream-watch-guest" } else { "stream-watch" }
    }

    fn replays(self) -> &'static str {
        if self.guest { "stream-replay-guest" } else { "stream-replay" }
    }
}

struct Viewer {
    who: Watcher,
    seen: Instant,
}

/// Which streams `s` anyone on the web may see: of everyone whom no admin has hidden.
macro_rules! shown_to_all {
    () => {
        "not exists (select from accounts h where h.id = s.account and (h.public_hidden or h.gone is not null))"
    };
}

/// A stream that is live, as far as it needn't outlast a restart.
struct Live {
    account: Id,
    source: String,
    /// How many bytes had come, and when.
    came: VecDeque<(Instant, u64)>,
    /// By the ticket they watch with.
    viewers: HashMap<String, Viewer>,
    /// How many were told last.
    told: i64,
    /// An admin has hidden the streamer from people who aren't signed in.
    hidden: bool,
}

impl Live {
    /// In bits a second, over the time that is remembered.
    fn rate(&self) -> f64 {
        let (Some(first), Some(last)) = (self.came.front(), self.came.back()) else { return GUESS };
        let seconds = (last.0 - first.0).as_secs_f64();
        if seconds < 1.0 { GUESS } else { (last.1 - first.1) as f64 * 8.0 / seconds }
    }

    /// People, not players, and not the streamer looking at their own.
    fn count(&self) -> i64 {
        let mut people: Vec<Id> = self.viewers.values().map(|viewer| viewer.who.id).filter(|account| *account != self.account).collect();
        people.sort_unstable();
        people.dedup();
        people.len() as i64
    }

    fn measure(&mut self, bytes: u64) {
        if self.came.back().is_some_and(|(_, before)| *before > bytes) {
            self.came.clear();
        }
        self.came.push_back((Instant::now(), bytes));
        // One from before is kept, so that what is left covers the whole time.
        while self.came.get(1).is_some_and(|(then, _)| then.elapsed() >= MEASURED) {
            self.came.pop_front();
        }
    }

    fn too_fast(&self, kilobits: u32) -> bool {
        self.came.front().is_some_and(|(then, _)| then.elapsed() >= MEASURED) && self.rate() > f64::from(kilobits) * 1000.0 * LEEWAY
    }
}

pub struct Streams {
    /// For questions, and for the streams themselves.
    http: Client,
    pieces: Client,
    jobs: UnboundedSender<Job>,
    live: Mutex<HashMap<Id, Live>>,
    problems: Mutex<HashMap<Id, (StreamProblem, Instant)>>,
    /// MediaMTX answered when it was last asked.
    there: AtomicBool,
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Streams {
    pub fn new(set: Option<&Mediamtx>) -> std::result::Result<(Self, UnboundedReceiver<Job>), String> {
        let (jobs, todo) = unbounded_channel();
        let client = || Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).connect_timeout(PATIENCE);
        let made = |builder: reqwest::ClientBuilder| builder.build().map_err(|error| format!("streams: {error}"));
        if let Some(set) = set {
            for folder in ["new", "kept"] {
                let folder = set.folder.join(folder);
                std::fs::create_dir_all(&folder).map_err(|error| format!("{}: {error}", folder.display()))?;
            }
        }
        let (http, pieces) = (made(client().timeout(PATIENCE))?, made(client().read_timeout(PIECE))?);
        Ok((Self { http, pieces, jobs, live: Mutex::default(), problems: Mutex::default(), there: AtomicBool::new(true) }, todo))
    }

    fn trouble(&self, account: Id, problem: StreamProblem) {
        let mut problems = lock(&self.problems);
        problems.retain(|_, (_, at)| at.elapsed() < TOLD);
        problems.insert(account, (problem, Instant::now()));
    }

    fn trouble_of(&self, account: Id) -> Option<StreamProblem> {
        if !self.there.load(Ordering::Relaxed) {
            return Some(StreamProblem::Offline);
        }
        lock(&self.problems).get(&account).filter(|(_, at)| at.elapsed() < TOLD).map(|(problem, _)| *problem)
    }

    fn viewers(&self, stream: Id) -> i64 {
        lock(&self.live).get(&stream).map_or(0, Live::count)
    }

    /// Whether another player of this person can be let in, and if `ticket` is given, lets it in.
    fn admit(&self, set: &Mediamtx, stream: Id, who: Watcher, ticket: Option<&str>) -> Result<()> {
        let mut all = lock(&self.live);
        let taken = |guests: bool| -> f64 {
            all.values().map(|live| live.rate() * live.viewers.values().filter(|viewer| viewer.seen.elapsed() < SILENT && (viewer.who.guest || !guests)).count() as f64).sum()
        };
        let (taken, by_guests) = (taken(false), taken(true));
        let live = all.get_mut(&stream).filter(|live| !(who.guest && live.hidden)).ok_or(Code::NotFound)?;
        if let Some(viewer) = ticket.and_then(|ticket| live.viewers.get_mut(ticket)) {
            // Whoever is watching is never put out for someone else.
            viewer.seen = Instant::now();
            return Ok(());
        }
        let theirs: Vec<(String, Instant)> = live.viewers.iter().filter(|(_, viewer)| viewer.who == who).map(|(ticket, viewer)| (ticket.clone(), viewer.seen)).collect();
        // The streamer sees their own stream in any case.
        let room = f64::from(set.uplink) * 1_000_000.0 * 0.7;
        // Guests get half of the room at most, so that they don't keep out the people of this server.
        let fits = who.id == live.account || taken + live.rate() <= room && (!who.guest || by_guests + live.rate() <= room / 2.0);
        // Someone who opens the page again takes their own place, once the player before has stopped.
        let instead = theirs.iter().min_by_key(|(_, seen)| *seen).filter(|(_, seen)| (theirs.len() >= PLAYERS || !fits) && seen.elapsed() >= PAUSED);
        if instead.is_none() && theirs.len() >= PLAYERS {
            return Err(Code::SlowDown.into());
        }
        if instead.is_none() && !fits && (ticket.is_some() || theirs.is_empty()) {
            return Err(Code::TooLarge.into());
        }
        if let Some(ticket) = ticket {
            if let Some((old, _)) = instead {
                live.viewers.remove(old);
            }
            live.viewers.insert(ticket.into(), Viewer { who, seen: Instant::now() });
        }
        Ok(())
    }
}

/// An ID as it is in addresses and MediaMTX's paths.
fn short(id: Id) -> String {
    id.0.simple().to_string()
}

fn long(text: &str) -> Option<Id> {
    (text.len() == 32).then(|| Uuid::try_parse(text).ok().map(Id)).flatten()
}

/// Since when an ended stream counts as gone, with its replay and chat.
fn gone_before(set: &Mediamtx) -> i64 {
    now() - set.keep.max(Duration::from_secs(60 * 60)).as_millis() as i64
}

/// Someone's stream key. It is made from the server's secret, so it isn't stored anywhere.
fn secret_of(app: &App, account: Id, key: Id) -> String {
    sign(app, "stream-key", &[&account.to_string(), &key.to_string()])
}

impl App {
    /// Whether there are live streams now. An admin can switch them off.
    pub(crate) fn has_streams(&self) -> bool {
        self.settings.now().streams
    }

    /// The MediaMTX there is, also while streams are off: what is left of them is still looked after.
    fn mediamtx(&self) -> Option<Arc<Mediamtx>> {
        self.settings.now().mediamtx.clone()
    }

    fn streaming(&self) -> Result<Arc<Mediamtx>> {
        self.mediamtx().filter(|_| self.has_streams()).ok_or_else(|| Code::NotFound.into())
    }
}

/// Whether MediaMTX answers now, for whoever looks after the server. None if there is none.
pub async fn answers(app: &App) -> Option<bool> {
    app.mediamtx()?;
    Some(there(app).await.is_ok())
}

/// Ends everything that is live, since streams were switched off.
pub async fn stop_all(app: &App) -> Result<()> {
    let live: Vec<(Uuid, Uuid)> = sqlx::query_as("select id, account from streams where ended is null").fetch_all(&app.db).await?;
    for (id, account) in live {
        end(app, Id(id), now()).await?;
        tell(app, Job::Cut(Id(account)));
    }
    Ok(())
}

/// After something about streams was stored.
pub fn tell(app: &App, job: Job) {
    if app.mediamtx().is_none() {
        return;
    }
    match job {
        Job::Said(stream) => say(app, stream, false),
        Job::Changed(stream) => {
            say(app, stream, true);
            let _ = app.streams.jobs.send(job);
        }
        Job::Cut(_) | Job::Coming => drop(app.streams.jobs.send(job)),
    }
}

/// Tells everyone who has a stream on the screen.
fn say(app: &App, stream: Id, stands: bool) {
    app.hub.wires().iter().for_each(|wire| wire.streamed(stream, stands));
}

// What MediaMTX is asked.

#[derive(Deserialize)]
struct Paths {
    items: Vec<There>,
}

/// A stream MediaMTX has.
#[derive(Deserialize)]
struct There {
    name: String,
    #[serde(default)]
    online: bool,
    source: Option<Source>,
    #[serde(default, rename = "tracks2")]
    tracks: Vec<Track>,
    #[serde(default, rename = "inboundBytes")]
    bytes: u64,
    /// When it came, in words.
    #[serde(default, rename = "availableTime")]
    since: Option<String>,
}

#[derive(Deserialize, Clone)]
struct Source {
    #[serde(rename = "type")]
    kind: String,
    id: String,
}

#[derive(Deserialize)]
struct Track {
    codec: String,
}

impl There {
    /// Whether apps can be given it. Pictures in a format HLS doesn't have would just be missing.
    fn fits(&self) -> bool {
        let known = ["H264", "H265", "AV1", "VP9", "MPEG-4 Audio", "Opus"];
        let pictures = ["VP8", "MPEG-4 Video", "MPEG-1/2 Video", "M-JPEG"];
        self.tracks.iter().any(|track| known.contains(&track.codec.as_str())) && !self.tracks.iter().any(|track| pictures.contains(&track.codec.as_str()))
    }
}

async fn ask(app: &App, method: Method, what: &str) -> std::result::Result<Bytes, String> {
    let set = app.mediamtx().ok_or("there is no MediaMTX")?;
    let url = format!("{}/v3/{what}", set.api.as_str().trim_end_matches('/'));
    let answer = app.streams.http.request(method, url).basic_auth("purrlor", Some(&set.secret)).send().await.map_err(|error| error.without_url().to_string())?;
    if !answer.status().is_success() && answer.status() != StatusCode::NOT_FOUND {
        return Err(format!("{what}: {}", answer.status()));
    }
    answer.bytes().await.map_err(|error| error.without_url().to_string())
}

async fn there(app: &App) -> std::result::Result<HashMap<Id, There>, String> {
    let bytes = ask(app, Method::GET, "paths/list?itemsPerPage=1000").await?;
    let paths: Paths = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
    let of = |path: There| Some((long(path.name.strip_prefix("live/")?)?, path));
    Ok(paths.items.into_iter().filter(|path| path.online && path.source.is_some()).filter_map(of).collect())
}

/// Cuts a connection. The streamer's program may try again, which the door then decides about.
async fn cut(app: &App, path: &There) {
    let Some(source) = &path.source else { return };
    let kind = match source.kind.as_str() {
        "rtmpConn" => "rtmp/conns",
        "rtmpsConn" => "rtmps/conns",
        "webRTCSession" => "webrtc/sessions",
        other => return tracing::warn!("a stream comes from a {other}, which can't be cut"),
    };
    if let Err(why) = ask(app, Method::POST, &format!("{kind}/kick/{}", source.id)).await {
        tracing::warn!("MediaMTX, cutting a stream: {why}");
    }
}

// The loop.

pub fn start(app: App, mut todo: UnboundedReceiver<Job>) {
    if app.mediamtx().is_none() {
        return;
    }
    tokio::spawn(async move {
        let mut coming = None::<Instant>;
        // An admin may change what is set at any time.
        while let Some(set) = app.mediamtx() {
            let busy = match look(&app, &set).await {
                Ok(busy) => busy,
                Err(error) => {
                    tracing::warn!("streams: {:?}", error.0);
                    false
                }
            };
            let soon = busy || coming.is_some_and(|since| since.elapsed() < COMING);
            let again = tokio::time::sleep(if soon { set.look } else if app.streams.there.load(Ordering::Relaxed) { IDLE } else { GONE });
            tokio::pin!(again);
            tokio::select! {
                () = &mut again => {}
                job = todo.recv() => match job {
                    // It goes live in a moment, and is looked for from now on.
                    Some(Job::Coming) => coming = Some(Instant::now()),
                    Some(Job::Cut(account)) => if let Some(path) = there(&app).await.ok().and_then(|mut all| all.remove(&account)) {
                        cut(&app, &path).await;
                    },
                    // It may have been deleted.
                    Some(Job::Changed(_)) => if let Err(error) = sweep(&app).await {
                        tracing::warn!("streams: {:?}", error.0);
                    },
                    Some(Job::Said(_)) => {}
                    None => return,
                }
            }
        }
    });
}

#[derive(FromRow)]
struct Going {
    id: Uuid,
    account: Uuid,
    at: i64,
    source: String,
    away: Option<i64>,
    ended: Option<i64>,
    hidden: bool,
}

/// Compares what MediaMTX has with what we think is live. Whether it should be done again soon.
async fn look(app: &App, set: &Mediamtx) -> Result<bool> {
    let found = there(app).await;
    let was = app.streams.there.swap(found.is_ok(), Ordering::Relaxed);
    let mut paths = found.unwrap_or_else(|why| {
        if was {
            tracing::warn!("MediaMTX doesn't answer at {}: {why}", set.api);
        }
        // It carries nothing then.
        HashMap::new()
    });
    let ours: Vec<Going> = sqlx::query_as(concat!("select id, account, at, source, away, ended, not ", shown_to_all!(), " as hidden from streams s where ended is null or not ready order by n")).fetch_all(&app.db).await?;
    let mut busy = false;
    lock(&app.streams.live).retain(|id, _| ours.iter().any(|row| row.id == id.0 && row.ended.is_none()));
    for row in ours {
        let (id, account) = (Id(row.id), Id(row.account));
        match (row.ended, paths.get(&account)) {
            // It was ended here, and still comes.
            (Some(_), Some(path)) if path.source.as_ref().is_some_and(|source| source.id == row.source) => {
                cut(app, path).await;
                paths.remove(&account);
                busy = true;
            }
            (Some(ended), _) => match collect(app, set, id, account, row.at, ended).await {
                Ok(done) => busy |= !done,
                // The others shouldn't wait for it.
                Err(error) => tracing::warn!("what was recorded of stream {id}: {:?}", error.0),
            },
            (None, Some(path)) => {
                busy = true;
                if !goes_on(app, set, &row, path).await? {
                    // Once it is gone, what was recorded is put away.
                    cut(app, path).await;
                }
                paths.remove(&account);
            }
            (None, None) => {
                busy = true;
                match row.away {
                    None => {
                        sqlx::query("update streams set away = $2 where id = $1 and ended is null").bind(row.id).bind(now()).execute(&app.db).await?;
                        say(app, id, true);
                    }
                    Some(away) if now() - away >= set.patience.as_millis() as i64 => end(app, id, away).await?,
                    Some(_) => {}
                }
            }
        }
    }
    for (account, path) in paths {
        busy = true;
        if !app.has_streams() {
            cut(app, &path).await;
        } else if let Err(problem) = begin(app, set, account, &path).await? {
            app.streams.trouble(account, problem);
            cut(app, &path).await;
        }
    }
    // Who has stopped watching.
    let changed: Vec<Id> = lock(&app.streams.live).iter_mut().filter_map(|(id, live)| {
        live.viewers.retain(|_, viewer| viewer.seen.elapsed() < SILENT);
        let count = live.count();
        (std::mem::replace(&mut live.told, count) != count).then_some(*id)
    }).collect();
    changed.into_iter().for_each(|id| say(app, id, true));
    Ok(busy)
}

/// Notes that a stream is still there. False if it has to stop, and has.
async fn goes_on(app: &App, set: &Mediamtx, row: &Going, path: &There) -> Result<bool> {
    let (id, account) = (Id(row.id), Id(row.account));
    let source = path.source.as_ref().map_or("", |source| source.id.as_str());
    if row.away.is_some() || row.source != source {
        sqlx::query("update streams set away = null, source = $2 where id = $1 and ended is null").bind(row.id).bind(source).execute(&app.db).await?;
        if row.away.is_some() {
            say(app, id, true);
        }
    }
    let too_fast = {
        let mut all = lock(&app.streams.live);
        // After a restart it isn't there yet.
        let live = all.entry(id).or_insert_with(|| Live { account, source: source.into(), came: VecDeque::new(), viewers: HashMap::new(), told: 0, hidden: false });
        if live.source != source {
            live.source = source.into();
            live.came.clear();
        }
        live.hidden = row.hidden;
        live.measure(path.bytes);
        live.too_fast(set.bitrate)
    };
    let problem = if too_fast { Some(StreamProblem::TooFast) } else if !path.fits() { Some(StreamProblem::Format) } else { None };
    if let Some(problem) = problem {
        app.streams.trouble(account, problem);
        // Or it would begin again and again.
        rest(app, account, now() + REST).await?;
    }
    if problem.is_some() || now() - row.at >= set.longest.as_millis() as i64 {
        end(app, id, now()).await?;
        return Ok(false);
    }
    Ok(true)
}

async fn rest(app: &App, account: Id, until: i64) -> Result<()> {
    sqlx::query("insert into stream_setups (account, key, rest) values ($1, $1, $2) on conflict (account) do update set rest = $2, rest_by_admin = false").bind(account.0).bind(until).execute(&app.db).await?;
    Ok(())
}

async fn end(app: &App, id: Id, at: i64) -> Result<()> {
    sqlx::query("update streams set ended = $2 where id = $1 and ended is null").bind(id.0).bind(at).execute(&app.db).await?;
    lock(&app.streams.live).remove(&id);
    say(app, id, true);
    Ok(())
}

/// Whether someone may go live now. Asked at the door, and again when they do.
async fn may(set: &Mediamtx, db: &mut PgConnection, account: Id) -> Result<std::result::Result<(), StreamProblem>> {
    let rest: Option<i64> = sqlx::query_scalar("select rest from stream_setups where account = $1").bind(account.0).fetch_optional(&mut *db).await?.flatten();
    let last: Option<i64> = sqlx::query_scalar("select max(ended) from streams where account = $1").bind(account.0).fetch_one(&mut *db).await?;
    if rest.max(last.map(|last| last + REST_BETWEEN)).is_some_and(|until| until > now()) {
        return Ok(Err(StreamProblem::Resting));
    }
    // Someone who is coming back doesn't count twice.
    let others: i64 = sqlx::query_scalar("select count(*) from streams where ended is null and account <> $1").bind(account.0).fetch_one(&mut *db).await?;
    Ok(if others >= set.most as i64 { Err(StreamProblem::Full) } else { Ok(()) })
}

async fn begin(app: &App, set: &Mediamtx, account: Id, path: &There) -> Result<std::result::Result<(), StreamProblem>> {
    let source = path.source.as_ref().map_or("", |source| source.id.as_str());
    let mut tx = app.db.begin().await?;
    if let Err(problem) = may(set, &mut tx, account).await? {
        return Ok(Err(problem));
    }
    if !path.fits() {
        return Ok(Err(StreamProblem::Format));
    }
    let id = Id::new();
    // Nobody is there for an account that isn't.
    let made = sqlx::query(
        "insert into streams (id, account, title, cover, cover_hash, at, source)
         select $1, a.id, coalesce(s.title, ''), s.cover, s.cover_hash, coalesce(least(extract(epoch from $5::text::timestamptz) * 1000, $3), $3)::bigint, $4 from accounts a left join stream_setups s on s.account = a.id where a.id = $2 and a.server is null
         on conflict (account) where ended is null do nothing",
    ).bind(id.0).bind(account.0).bind(now()).bind(source).bind(&path.since).execute(&mut *tx).await?;
    tx.commit().await?;
    if made.rows_affected() > 0 {
        let mut live = Live { account, source: source.into(), came: VecDeque::new(), viewers: HashMap::new(), told: 0, hidden: false };
        live.measure(path.bytes);
        lock(&app.streams.live).insert(id, live);
        lock(&app.streams.problems).remove(&account);
        tracing::info!("stream {id} is live");
    }
    Ok(Ok(()))
}

// Replays.

/// When a recording began, by its name: seconds and millionths.
fn began(name: &str) -> Option<i64> {
    let (seconds, rest) = name.strip_suffix(".mp4")?.split_once('-')?;
    Some(seconds.parse::<i64>().ok()? * 1000 + rest.parse::<i64>().ok()? / 1000)
}

fn recorded(set: &Mediamtx, account: Id) -> PathBuf {
    set.folder.join("new").join("live").join(short(account))
}

fn kept(set: &Mediamtx, stream: Id) -> PathBuf {
    set.folder.join("kept").join(short(stream))
}

/// Puts away what was recorded of a stream that is over. Broken off, it is done again from where it was. False
/// if MediaMTX may still be writing.
async fn collect(app: &App, set: &Mediamtx, id: Id, account: Id, at: i64, ended: i64) -> Result<bool> {
    let (from, to, keep) = (recorded(set, account), kept(set, id), !set.keep.is_zero());
    let work = move || -> std::io::Result<Option<Vec<(String, i32, i64)>>> {
        std::fs::create_dir_all(&to)?;
        let names = |folder: &PathBuf| -> std::io::Result<Vec<String>> {
            match std::fs::read_dir(folder) {
                Ok(all) => Ok(all.filter_map(|entry| entry.ok()?.file_name().into_string().ok()).filter(|name| began(name).is_some()).collect()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
                Err(error) => Err(error),
            }
        };
        // What began later is of the stream after this one, and what began before of a try that never went live.
        let ours: Vec<String> = names(&from)?.into_iter().filter(|name| began(name).is_some_and(|began| began >= at - 1000 && began <= ended)).collect();
        for name in &ours {
            if std::fs::metadata(from.join(name))?.modified()?.elapsed().is_ok_and(|since| since < STILL) {
                return Ok(None);
            }
        }
        for name in ours {
            std::fs::rename(from.join(&name), to.join(&name))?;
        }
        let mut parts = Vec::new();
        let mut all = names(&to)?;
        all.sort_by_key(|name| began(name));
        for name in all {
            let path = to.join(&name);
            let done = if keep { std::fs::File::options().read(true).write(true).open(&path).and_then(|mut file| Ok((whole::finish(&mut file)?, file.metadata()?.len()))).map(Some) } else { Ok(None) };
            match done {
                Ok(Some((seconds, size))) if seconds >= 1.0 => parts.push((name, seconds.round() as i32, size as i64)),
                // Nothing to look at.
                Ok(_) => std::fs::remove_file(&path)?,
                Err(error) if error.kind() == std::io::ErrorKind::InvalidData => {
                    tracing::warn!("{}: {error}", path.display());
                    std::fs::remove_file(&path)?;
                }
                Err(error) => return Err(error),
            }
        }
        Ok(Some(parts))
    };
    let parts = tokio::task::spawn_blocking(work).await.map_err(Error::ours)?;
    let Some(parts) = parts.map_err(|error| Error::ours(format!("a replay: {error}")))? else { return Ok(false) };
    let mut tx = app.db.begin().await?;
    for (number, (file, seconds, size)) in parts.iter().enumerate() {
        sqlx::query("insert into stream_parts (stream, part, file, seconds, size) select id, $2, $3, $4, $5 from streams where id = $1 on conflict do nothing")
            .bind(id.0).bind(number as i32).bind(file).bind(seconds).bind(size).execute(&mut *tx).await?;
    }
    sqlx::query("update streams set ready = true where id = $1").bind(id.0).execute(&mut *tx).await?;
    // Room for all of them. This one stays, however large it is.
    sqlx::query(
        "with sizes as (select s.id, s.n, sum(p.size) as size from streams s join stream_parts p on p.stream = s.id group by s.id),
            sums as (select id, sum(size) over (order by n desc) as together from sizes)
         delete from streams using sums where sums.id = streams.id and sums.together > $1 and streams.id <> $2",
    ).bind(set.room as i64).bind(id.0).execute(&mut *tx).await?;
    tx.commit().await?;
    say(app, id, true);
    sweep(app).await?;
    Ok(true)
}

/// Deletes the folders of streams there aren't any more, and recordings that belong to none.
pub async fn sweep(app: &App) -> Result<()> {
    let Some(set) = app.mediamtx() else { return Ok(()) };
    let mut all = fs::read_dir(set.folder.join("kept")).await.map_err(Error::ours)?;
    while let Some(entry) = all.next_entry().await.map_err(Error::ours)? {
        let Some(id) = entry.file_name().to_str().and_then(long) else { continue };
        let there: bool = sqlx::query_scalar("select exists (select from streams where id = $1)").bind(id.0).fetch_one(&app.db).await?;
        if !there {
            let _ = fs::remove_dir_all(entry.path()).await;
        }
    }
    let Ok(mut all) = fs::read_dir(set.folder.join("new").join("live")).await else { return Ok(()) };
    while let Some(entry) = all.next_entry().await.map_err(Error::ours)? {
        let Some(account) = entry.file_name().to_str().and_then(long) else { continue };
        let there: bool = sqlx::query_scalar("select exists (select from streams where account = $1 and (ended is null or not ready))").bind(account.0).fetch_one(&app.db).await?;
        let Ok(mut files) = fs::read_dir(entry.path()).await else { continue };
        while let Ok(Some(file)) = files.next_entry().await {
            // One of a stream that is only about to be noticed is newer.
            let old = file.file_name().to_str().and_then(began).is_some_and(|began| began < now() - DAY * 1000);
            if !there && old {
                let _ = fs::remove_file(file.path()).await;
            }
        }
    }
    Ok(())
}

/// Every hour: streams that are over go, with their replays and chats.
pub async fn tidy(app: &App) -> Result<()> {
    let Some(set) = app.mediamtx() else { return Ok(()) };
    sqlx::query("delete from streams where ended < $1 and ready").bind(gone_before(&set)).execute(&app.db).await?;
    sqlx::query("delete from stream_mutes where until < $1").bind(now()).execute(&app.db).await?;
    sweep(app).await
}

// The door.

#[derive(Deserialize)]
pub struct Known {
    #[serde(default)]
    secret: String,
}

#[derive(Deserialize)]
pub struct Asks {
    action: String,
    #[serde(default)]
    path: String,
    #[serde(default)]
    protocol: String,
    #[serde(default)]
    password: String,
    #[serde(default)]
    token: String,
    #[serde(default)]
    query: String,
}

fn same(one: &str, other: &str) -> bool {
    bool::from(one.as_bytes().ct_eq(other.as_bytes()))
}

/// `POST /api/v1/streams/door`: MediaMTX asks whether someone may do something.
pub async fn door(State(app): State<App>, Query(known): Query<Known>, Json(asks): Json<Asks>) -> Result<StatusCode> {
    let set = app.mediamtx().ok_or(Code::NotFound)?;
    if !same(&known.secret, &set.secret) {
        return Err(Code::Forbidden.into());
    }
    match asks.action.as_str() {
        // That is us.
        "api" if same(&asks.password, &set.secret) => Ok(StatusCode::OK),
        "publish" if app.has_streams() && matches!(asks.protocol.as_str(), "rtmp" | "webrtc") => {
            let account = asks.path.strip_prefix("live/").and_then(long).ok_or(Code::Forbidden)?;
            let given = asks.query.split('&').find_map(|part| part.strip_prefix("key=")).unwrap_or(&asks.token);
            let mut db = app.db.acquire().await?;
            let key: Option<Uuid> = sqlx::query_scalar("select coalesce(s.key, a.id) from accounts a left join stream_setups s on s.account = a.id where a.id = $1 and a.server is null and a.gone is null").bind(account.0).fetch_optional(&mut *db).await?;
            if !key.is_some_and(|key| same(given, &secret_of(&app, account, Id(key)))) {
                return Err(Code::Forbidden.into());
            }
            if let Err(problem) = may(&set, &mut db, account).await? {
                app.streams.trouble(account, problem);
                return Err(Code::Forbidden.into());
            }
            tell(&app, Job::Coming);
            Ok(StatusCode::OK)
        }
        // Viewers come through here, and never to MediaMTX.
        _ => Err(Code::Forbidden.into()),
    }
}

// Watching.

/// Something in an address that stands for a person and one stream: `<stream>.<account>.<which>.<until>.<sig>`.
fn ticket(app: &App, what: &str, stream: Id, account: Id) -> String {
    let (which, until) = (format!("{:016x}", rand::random::<u64>()), now() / 1000 + DAY);
    let said = format!("{}.{}.{which}.{until}", short(stream), short(account));
    let sig = sign(app, what, &[&said]);
    format!("{said}.{sig}")
}

fn read_ticket(app: &App, what: &str, ticket: &str) -> Option<(Id, Id)> {
    let (said, sig) = ticket.rsplit_once('.')?;
    let mut parts = said.split('.');
    let (stream, account) = (long(parts.next()?)?, long(parts.next()?)?);
    let until: i64 = parts.nth(1)?.parse().ok()?;
    (until > now() / 1000 && signed(app, what, &[said], sig)).then_some((stream, account))
}

/// Which stream a ticket is for and whose it is, someone's or a guest's.
fn reads(app: &App, what: fn(Watcher) -> &'static str, ticket: &str) -> Result<(Id, Watcher)> {
    let found = [false, true].into_iter().find_map(|guest| {
        let (stream, id) = read_ticket(app, what(Watcher { id: Id::default(), guest }), ticket)?;
        Some((stream, Watcher { id, guest }))
    });
    Ok(found.ok_or(Code::NotFound)?)
}

/// For the desktop app's page, which is another site, and players that read what they play. The address is all
/// these go by.
fn anywhere(mut answer: Response) -> Response {
    answer.headers_mut().insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    answer.headers_mut().insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    answer
}

/// `GET /api/v1/streams/watch/<ticket>/<file>`: a stream's HLS.
pub async fn watch(State(app): State<App>, Path((ticket, file)): Path<(String, String)>, request: Request) -> Response {
    let answer = piece(&app, &ticket, &file, request.uri().query().unwrap_or("")).await;
    anywhere(answer.unwrap_or_else(|error| {
        // Not that something is too large, but that nobody else fits in. Players try again.
        let full = error.0.code == Code::TooLarge;
        let mut answer = error.into_response();
        if full {
            *answer.status_mut() = StatusCode::SERVICE_UNAVAILABLE;
        }
        answer
    }))
}

async fn piece(app: &App, ticket: &str, file: &str, query: &str) -> Result<Response> {
    let set = app.streaming()?;
    let (stream, who) = reads(app, Watcher::watches, ticket)?;
    let plain = file.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"_-.".contains(&byte)) && !file.starts_with('.');
    if !plain || !(file.ends_with(".m3u8") || file.ends_with(".mp4")) {
        return Err(Code::NotFound.into());
    }
    app.streams.admit(&set, stream, who, Some(ticket))?;
    let streamer = lock(&app.streams.live).get(&stream).map(|live| live.account).ok_or(Code::NotFound)?;
    // What a player asks to wait for: a number, a part of it, and whether it needs the whole list.
    let asked: Vec<&str> = query.split('&').filter(|part| {
        part.split_once('=').is_some_and(|(name, value)| ["_HLS_msn", "_HLS_part", "_HLS_skip"].contains(&name) && value.len() <= 20 && value.bytes().all(|byte| byte.is_ascii_alphanumeric()))
    }).collect();
    let url = format!("{}/live/{}/{file}?{}", set.hls.as_str().trim_end_matches('/'), short(streamer), asked.join("&"));
    let answer = app.streams.pieces.get(url).bearer_auth(&set.secret).send().await.map_err(|error| {
        tracing::debug!("a piece of a stream: {}", error.without_url());
        Code::HomeOffline
    })?;
    let (status, headers) = (answer.status(), answer.headers().clone());
    if !status.is_success() {
        // Not there yet or not there any more, or the streamer is away for a moment.
        return Err(Code::NotFound.into());
    }
    let mut out = Response::builder().status(status);
    if let Some(kind) = headers.get(header::CONTENT_TYPE) {
        out = out.header(header::CONTENT_TYPE, kind);
    }
    if file.ends_with(".m3u8") {
        let list = answer.text().await.map_err(|_| Code::HomeOffline)?;
        return out.header(header::CACHE_CONTROL, "no-store").body(Body::from(steady(&list))).map_err(Error::ours);
    }
    if let Some(length) = headers.get(header::CONTENT_LENGTH) {
        out = out.header(header::CONTENT_LENGTH, length);
    }
    // Pieces never change.
    out.header(header::CACHE_CONTROL, "private, max-age=60").body(Body::new(reqwest::Body::from(answer))).map_err(Error::ours)
}

/// The longest piece of a stream, in seconds, when they are to be half a second long. A piece ends with a whole
/// picture, and this fits 20 of them a second and more.
const LONGEST_PIECE: f64 = 0.55;

/// A list of pieces that promises the same longest piece all along. MediaMTX promises what it has seen so far,
/// and says more once there is a longer one, which its own warning says iPhones don't accept.
fn steady(list: &str) -> String {
    const PROMISE: &str = "#EXT-X-PART-INF:PART-TARGET=";
    let said: Option<f64> = list.lines().find_map(|line| line.strip_prefix(PROMISE)?.parse().ok());
    if said.is_none_or(|said| said >= LONGEST_PIECE) {
        return list.into();
    }
    list.lines().flat_map(|line| {
        let line = if line.starts_with(PROMISE) {
            format!("{PROMISE}{LONGEST_PIECE:.5}")
        } else if line.starts_with("#EXT-X-SERVER-CONTROL:") {
            // How far players stay behind goes by it: three pieces.
            line.split(',').map(|part| if part.starts_with("PART-HOLD-BACK=") { format!("PART-HOLD-BACK={:.5}", LONGEST_PIECE * 3.0) } else { part.into() }).collect::<Vec<_>>().join(",")
        } else {
            line.into()
        };
        [line, "\n".into()]
    }).collect()
}

/// `GET /api/v1/streams/replay/<ticket>/<part>`: an MP4, with ranges. With `name` it is saved under that.
pub async fn replay(State(app): State<App>, Path((ticket, part)): Path<(String, String)>, Query(get): Query<Named>, request: Request) -> Response {
    anywhere(play(&app, &ticket, &part, &get.name, request).await.unwrap_or_else(IntoResponse::into_response))
}

#[derive(Deserialize)]
pub struct Named {
    #[serde(default)]
    name: String,
}

async fn play(app: &App, ticket: &str, part: &str, name: &str, request: Request) -> Result<Response> {
    let set = app.streaming()?;
    let (stream, who) = reads(app, Watcher::replays, ticket)?;
    let part: i32 = part.strip_suffix(".mp4").and_then(|part| part.parse().ok()).ok_or(Code::NotFound)?;
    let file: Option<String> = sqlx::query_scalar(concat!("select p.file from stream_parts p join streams s on s.id = p.stream where s.id = $1 and p.part = $2 and s.ended >= $3 and (not $4 or ", shown_to_all!(), ")"))
        .bind(stream.0).bind(part).bind(gone_before(&set)).bind(who.guest).fetch_optional(&app.db).await?;
    let path = kept(&set, stream).join(file.ok_or(Code::NotFound)?);
    let mime = "video/mp4".parse().map_err(Error::ours)?;
    let mut answer = ServeFile::new_with_mime(path, &mime).oneshot(request).await.map_err(Error::ours)?.map(Body::new);
    if let Ok(value) = HeaderValue::from_str(&disposition(if name.is_empty() { "inline" } else { "attachment" }, name)) {
        answer.headers_mut().insert(header::CONTENT_DISPOSITION, value);
    }
    answer.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=3600"));
    Ok(answer)
}

/// `/api/v1/streams/whip/<account>`: WebRTC from OBS or an app, passed on to MediaMTX, which asks the door. The
/// key is in the request, so no cookie counts for anything here.
pub async fn whip(State(app): State<App>, Path(account): Path<String>, method: Method, headers: HeaderMap, body: Bytes) -> Response {
    anywhere(pass(&app, &account, None, method, &headers, body).await.unwrap_or_else(IntoResponse::into_response))
}

/// `/api/v1/streams/whip/<account>/<session>`: more about it, or its end.
pub async fn whip_on(State(app): State<App>, Path((account, session)): Path<(String, String)>, method: Method, headers: HeaderMap, body: Bytes) -> Response {
    anywhere(pass(&app, &account, Some(&session), method, &headers, body).await.unwrap_or_else(IntoResponse::into_response))
}

/// What a browser asks before sending from another site.
pub async fn preflight() -> impl IntoResponse {
    (StatusCode::NO_CONTENT, [(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"), (header::ACCESS_CONTROL_ALLOW_METHODS, "POST, PATCH, DELETE"), (header::ACCESS_CONTROL_ALLOW_HEADERS, "authorization, content-type, if-match"), (header::ACCESS_CONTROL_MAX_AGE, "86400")])
}

async fn pass(app: &App, account: &str, session: Option<&str>, method: Method, headers: &HeaderMap, body: Bytes) -> Result<Response> {
    let set = app.streaming()?;
    let account = short(long(account).ok_or(Code::NotFound)?);
    let mut url = format!("{}/live/{account}/whip", set.webrtc.as_str().trim_end_matches('/'));
    if let Some(session) = session {
        let session = Uuid::try_parse(session).map_err(|_| Code::NotFound)?;
        url = format!("{url}/{session}");
    }
    let mut request = app.streams.http.request(method, url).body(body);
    for name in [header::AUTHORIZATION, header::CONTENT_TYPE, header::IF_MATCH] {
        if let Some(value) = headers.get(&name) {
            request = request.header(name, value);
        }
    }
    let answer = request.send().await.map_err(|error| {
        tracing::warn!("MediaMTX, WebRTC: {}", error.without_url());
        Code::HomeOffline
    })?;
    let mut out = Response::builder().status(answer.status()).header(header::ACCESS_CONTROL_EXPOSE_HEADERS, "location, etag, link");
    for name in [header::CONTENT_TYPE, header::ETAG, header::LINK, HeaderName::from_static("accept-patch")] {
        for value in answer.headers().get_all(&name) {
            out = out.header(name.clone(), value);
        }
    }
    let there = answer.headers().get(header::LOCATION).and_then(|there| there.to_str().ok()).and_then(|there| there.rsplit('/').next()).filter(|session| Uuid::try_parse(session).is_ok());
    if let Some(session) = there {
        out = out.header(header::LOCATION, format!("/api/v1/streams/whip/{account}/{session}"));
    }
    let bytes = answer.bytes().await.map_err(|_| Code::HomeOffline)?;
    out.body(Body::from(bytes)).map_err(Error::ours)
}

// What people look up.

#[derive(FromRow)]
struct Row {
    id: Uuid,
    n: i64,
    at: i64,
    #[sqlx(flatten)]
    by: Someone,
    title: String,
    cover: Option<Vec<u8>>,
    away: Option<i64>,
    ended: Option<i64>,
    seconds: Option<i64>,
    last: i64,
}

/// Streams as [`Row`] reads them, with more to say about which. An ended one without a replay has no `seconds`.
macro_rules! rows {
    ($which:literal) => {
        concat!("select s.id, s.n, s.at, s.account, a.name, o.display, o.avatar, s.title, s.cover, s.away, s.ended, s.last,
            (select sum(p.seconds) from stream_parts p where p.stream = s.id) as seconds
         from streams s join accounts a on a.id = s.account left join profiles o on o.account = s.account where ", $which)
    };
}

impl Row {
    fn stream(self, app: &App, set: &Mediamtx) -> Stream {
        let by = self.by.person(app);
        let cover: Option<File> = self.cover.and_then(|bytes| decode(&bytes).ok());
        let live = self.ended.is_none();
        let now = StreamNow { live, away: live && self.away.is_some(), viewers: if live { app.streams.viewers(Id(self.id)) } else { 0 } };
        let seconds = self.ended.map(|ended| ((ended - gone_before(set)) / 1000).max(0) as u64);
        Stream { id: Id(self.id), n: self.n, at: self.at, by, title: self.title, cover, now, replay: self.seconds.filter(|_| !live).map(|seconds| seconds as u32), seconds }
    }
}

#[derive(FromRow)]
struct Said {
    id: Uuid,
    n: i64,
    changed: i64,
    at: i64,
    #[sqlx(flatten)]
    by: Someone,
    text: String,
    deleted: bool,
}

/// Lines as [`Said`] reads them, with more to say about which of stream `$1`.
macro_rules! lines {
    ($which:literal) => {
        concat!("select l.id, l.n, l.changed, l.at, l.account, a.name, o.display, o.avatar, l.text, l.deleted
         from stream_lines l join accounts a on a.id = l.account left join profiles o on o.account = l.account where l.stream = $1 and ", $which)
    };
}

/// Newest first in, oldest first out.
fn plain(app: &App, rows: Vec<Said>) -> Vec<Line> {
    rows.into_iter().rev().map(|row| Line { id: Id(row.id), n: row.n, changed: row.changed, at: row.at, by: row.by.person(app), text: row.text, deleted: row.deleted }).collect()
}

fn lines(app: &App, rows: Vec<Said>, opens: &mut Opens) -> Vec<Line> {
    let lines = plain(app, rows);
    lines.iter().for_each(|line| opens.person(&line.by));
    lines
}

fn opened(stream: Stream, opens: &mut Opens) -> Stream {
    opens.person(&stream.by);
    opens.files(&stream.cover);
    stream
}

pub async fn list(app: &App, db: &mut PgConnection, who: &Who, by: Option<Id>, before: Option<i64>) -> Result<Answer> {
    let set = app.streaming()?;
    let mut opens = Opens::new(app, who.account);
    let by = by.map(|by| by.0);
    let live: Vec<Row> = match before {
        Some(_) => Vec::new(),
        None => sqlx::query_as(rows!("s.ended is null and ($1::uuid is null or s.account = $1) and not exists (select from blocks b where b.account = $2 and b.blocked = s.account and $1 is null) order by s.n desc limit 100")).bind(by).bind(who.account.0).fetch_all(&mut *db).await?,
    };
    let mut ended: Vec<Row> = sqlx::query_as(rows!("s.ended >= $3 and ($1::uuid is null or s.account = $1) and s.n < $2 and not exists (select from blocks b where b.account = $5 and b.blocked = s.account and $1 is null) and exists (select from stream_parts p where p.stream = s.id) order by s.n desc limit $4"))
        .bind(by).bind(before.unwrap_or(i64::MAX)).bind(gone_before(&set)).bind(REPLAYS as i64 + 1).bind(who.account.0).fetch_all(&mut *db).await?;
    let more = ended.len() > REPLAYS;
    ended.truncate(REPLAYS);
    let mut made = |rows: Vec<Row>| rows.into_iter().map(|row| opened(row.stream(app, &set), &mut opens)).collect();
    Ok(Answer::Streams { live: made(live), ended: made(ended), more, files: opens.done() })
}

/// One that is live, or hasn't been over for too long.
async fn find(set: &Mediamtx, db: &mut PgConnection, stream: Id) -> Result<Row> {
    let row: Option<Row> = sqlx::query_as(rows!("s.id = $1 and (s.ended is null or s.ended >= $2)")).bind(stream.0).bind(gone_before(set)).fetch_optional(db).await?;
    row.ok_or_else(|| Code::NotFound.into())
}

/// Where someone gets the picture: the address while it is live and whether there is no room, or its replay.
async fn ways(app: &App, set: &Mediamtx, db: &mut PgConnection, stream: &Stream, who: Watcher) -> Result<(Option<String>, bool, Vec<Replay>)> {
    if stream.now.live {
        let watch = format!("/api/v1/streams/watch/{}/index.m3u8", ticket(app, who.watches(), stream.id, who.id));
        let full = app.streams.admit(set, stream.id, who, None).is_err_and(|error| error.0.code == Code::TooLarge);
        return Ok((Some(watch), full, Vec::new()));
    }
    let parts: Vec<(i32, i32, i64)> = sqlx::query_as("select part, seconds, size from stream_parts where stream = $1 order by part").bind(stream.id.0).fetch_all(db).await?;
    if parts.is_empty() {
        return Ok((None, false, Vec::new()));
    }
    let ticket = ticket(app, who.replays(), stream.id, who.id);
    let parts = parts.into_iter().map(|(part, seconds, size)| Replay { seconds: seconds as u32, size: size as u64, path: format!("/api/v1/streams/replay/{ticket}/{part}.mp4") });
    Ok((None, false, parts.collect()))
}

/// Who is live, for anyone on the web: everyone, or one person.
pub async fn public_list(app: &App, db: &mut PgConnection, by: Option<Uuid>) -> Result<Vec<Stream>> {
    let Ok(set) = app.streaming() else { return Ok(Vec::new()) };
    let rows: Vec<Row> = sqlx::query_as(rows!("s.ended is null and ($1::uuid is null or s.account = $1) order by s.n desc limit 100")).bind(by).fetch_all(&mut *db).await?;
    let ids: Vec<Uuid> = rows.iter().map(|row| row.id).collect();
    let shown: Vec<Uuid> = sqlx::query_scalar(concat!("select s.id from streams s where s.id = any($1) and ", shown_to_all!())).bind(ids).fetch_all(db).await?;
    Ok(rows.into_iter().filter(|row| shown.contains(&row.id)).map(|row| row.stream(app, &set)).collect())
}

/// The one rule about which stream there is to see for anyone on the web.
async fn public_row(app: &App, db: &mut PgConnection, id: Id) -> Result<(Arc<Mediamtx>, Row)> {
    let set = app.streaming()?;
    let shown: bool = sqlx::query_scalar(concat!("select exists (select from streams s where s.id = $1 and ", shown_to_all!(), ")")).bind(id.0).fetch_one(&mut *db).await?;
    if !shown {
        return Err(Code::NotFound.into());
    }
    let row = find(&set, db, id).await?;
    Ok((set, row))
}

pub async fn public_one(app: &App, db: &mut PgConnection, id: Id) -> Result<Stream> {
    let (set, row) = public_row(app, db, id).await?;
    Ok(row.stream(app, &set))
}

/// A stream's page for someone who isn't signed in: the newest of its chat, and nothing of what one can do there.
/// What people wrote whom an admin has hidden isn't in it.
pub async fn public_page(app: &App, db: &mut PgConnection, id: Id) -> Result<StreamPage> {
    let (set, row) = public_row(app, db, id).await?;
    let at = row.last;
    let stream = row.stream(app, &set);
    let said: Vec<Said> = sqlx::query_as(lines!("not l.deleted and not a.public_hidden and a.gone is null order by l.n desc limit $2")).bind(id.0).bind(LINES as i64).fetch_all(&mut *db).await?;
    let (watch, full, replay) = ways(app, &set, db, &stream, Watcher { id: Id::new(), guest: true }).await?;
    Ok(StreamPage { stream, watch, full, replay, lines: plain(app, said), more: false, at, moderator: false, muted: None, worn: Vec::new(), files: Addresses::default() })
}

pub async fn page(app: &App, db: &mut PgConnection, who: &Who, id: Id) -> Result<Answer> {
    let set = app.streaming()?;
    let mut opens = Opens::new(app, who.account);
    let row = find(&set, db, id).await?;
    let (at, streamer) = (row.last, Id(row.by.account));
    let stream = opened(row.stream(app, &set), &mut opens);
    let (mut said, more) = before(db, id, i64::MAX).await?;
    let moderator = streamer == who.account || who.admin;
    let muted: Option<Option<i64>> = sqlx::query_scalar("select until from stream_mutes where streamer = $1 and account = $2 and coalesce(until > $3, true)").bind(streamer.0).bind(who.account.0).bind(now()).fetch_optional(&mut *db).await?;
    let muted = muted.filter(|_| !moderator).map(|until| until.map_or(0, |until| ((until - now()) / 1000).max(1) as u64));
    let (watch, full, replay) = ways(app, &set, db, &stream, Watcher::account(who.account)).await?;
    let lines = lines(app, std::mem::take(&mut said), &mut opens);
    Ok(Answer::Stream(Box::new(StreamPage { stream, watch, full, replay, lines, more, at, moderator, muted, worn: Vec::new(), files: opens.done() })))
}

/// The newest lines before a number, newest first, and whether there are more.
async fn before(db: &mut PgConnection, stream: Id, before: i64) -> Result<(Vec<Said>, bool)> {
    let mut rows: Vec<Said> = sqlx::query_as(lines!("l.n < $2 order by l.n desc limit $3")).bind(stream.0).bind(before).bind(LINES as i64 + 1).fetch_all(db).await?;
    let more = rows.len() > LINES;
    rows.truncate(LINES);
    Ok((rows, more))
}

pub async fn older(app: &App, db: &mut PgConnection, who: &Who, id: Id, n: i64) -> Result<Answer> {
    find(&*app.streaming()?, db, id).await?;
    let mut opens = Opens::new(app, who.account);
    let (rows, more) = before(db, id, n).await?;
    Ok(Answer::StreamLines { lines: lines(app, rows, &mut opens), more, files: opens.done() })
}

/// What someone who has a stream on the screen is told next, and up to which number of its chat.
pub async fn news(app: &App, viewer: Id, id: Id, after: i64, stands: bool) -> Result<(i64, Option<FromServer>)> {
    let set = app.streaming()?;
    let mut db = crate::read::still(&app.db).await?;
    let row = match find(&set, &mut db, id).await {
        Ok(row) => row,
        Err(error) if error.0.code == Code::NotFound => {
            return Ok((after, Some(FromServer::Stream { stream: id, at: after, hole: false, lines: Vec::new(), now: None, title: None, gone: true, files: Addresses::default() })));
        }
        Err(error) => return Err(error),
    };
    // Someone who counts from further on has the chat of another time.
    let (at, after) = (row.last, if after > row.last { 0 } else { after });
    let mut rows: Vec<Said> = sqlx::query_as(lines!("l.changed > $2 order by l.n desc limit $3")).bind(id.0).bind(after).bind(MISSED + 1).fetch_all(&mut *db).await?;
    drop(db);
    let hole = rows.len() as i64 > MISSED;
    if hole {
        rows.truncate(LINES);
    }
    if rows.is_empty() && !stands {
        return Ok((at, None));
    }
    let mut opens = Opens::new(app, viewer);
    let lines = lines(app, rows, &mut opens);
    let files = opens.done();
    let title = stands.then(|| row.title.clone());
    let live = row.ended.is_none();
    let now = stands.then(|| StreamNow { live, away: live && row.away.is_some(), viewers: if live { app.streams.viewers(id) } else { 0 } });
    Ok((at, Some(FromServer::Stream { stream: id, at, hole, lines, now, title, gone: false, files })))
}

#[derive(FromRow)]
struct Set {
    title: String,
    cover: Option<Vec<u8>>,
    key: Uuid,
    rest: Option<i64>,
    rest_by_admin: bool,
}

pub async fn setup(app: &App, db: &mut PgConnection, who: &Who) -> Result<Answer> {
    let set = app.streaming()?;
    let row: Option<Set> = sqlx::query_as("select title, cover, key, rest, rest_by_admin from stream_setups where account = $1").bind(who.account.0).fetch_optional(&mut *db).await?;
    let row = row.unwrap_or(Set { title: String::new(), cover: None, key: who.account.0, rest: None, rest_by_admin: false });
    let live: Option<Uuid> = sqlx::query_scalar("select id from streams where account = $1 and ended is null").bind(who.account.0).fetch_optional(&mut *db).await?;
    let mut opens = Opens::new(app, who.account);
    let cover: Option<File> = row.cover.and_then(|bytes| decode(&bytes).ok());
    opens.files(&cover);
    let (bearer, me) = (secret_of(app, who.account, Id(row.key)), short(who.account));
    let resting = row.rest.map(|rest| (rest - now()) / 1000).filter(|left| *left > 0).map(|left| left as u64);
    Ok(Answer::StreamSetup(Box::new(StreamSetup {
        title: row.title, cover, address: set.address.clone(), key: format!("{me}?key={bearer}"), whip: format!("/api/v1/streams/whip/{me}"), bearer, bitrate: set.bitrate,
        live: live.map(Id), by_admin: resting.is_some() && row.rest_by_admin, resting, problem: app.streams.trouble_of(who.account), files: opens.done(),
    })))
}

pub async fn muted(app: &App, db: &mut PgConnection, who: &Who) -> Result<Answer> {
    app.streaming()?;
    #[derive(FromRow)]
    struct Quiet {
        #[sqlx(flatten)]
        by: Someone,
        until: Option<i64>,
    }
    let rows: Vec<Quiet> = sqlx::query_as(
        "select m.account, a.name, o.display, o.avatar, m.until from stream_mutes m join accounts a on a.id = m.account left join profiles o on o.account = m.account
         where m.streamer = $1 and coalesce(m.until > $2, true) order by a.name limit 500",
    ).bind(who.account.0).bind(now()).fetch_all(db).await?;
    let mut opens = Opens::new(app, who.account);
    let people = rows.into_iter().map(|row| {
        let person = row.by.person(app);
        opens.person(&person);
        Muted { person, seconds: row.until.map(|until| ((until - now()) / 1000).max(1) as u64) }
    }).collect();
    Ok(Answer::StreamMuted { people, files: opens.done() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_promise_the_same_all_along() {
        let list = |hold: &str, longest: &str| format!("#EXTM3U\n#EXT-X-SERVER-CONTROL:CAN-BLOCK-RELOAD=YES,PART-HOLD-BACK={hold},CAN-SKIP-UNTIL=12.00000\n#EXT-X-PART-INF:PART-TARGET={longest}\n#EXT-X-PART:DURATION=0.50000,URI=\"a.mp4\"\n");
        assert_eq!(steady(&list("1.25000", "0.50000")), list("1.65000", "0.55000"));
        assert_eq!(steady(&list("1.33500", "0.53400")), list("1.65000", "0.55000"));
        // Few pictures a second make longer ones, and then it says so.
        assert_eq!(steady(&list("1.50000", "0.60000")), list("1.50000", "0.60000"));
        assert_eq!(steady("#EXTM3U\nvideo1_stream.m3u8\n"), "#EXTM3U\nvideo1_stream.m3u8\n");
    }

    #[test]
    fn recordings_say_when_they_began() {
        assert_eq!(began("1798605134-695291.mp4"), Some(1_798_605_134_695));
        for other in ["1798605134.mp4", "a-b.mp4", "1798605134-695291.mp4.part", ""] {
            assert_eq!(began(other), None, "{other}");
        }
    }
}
