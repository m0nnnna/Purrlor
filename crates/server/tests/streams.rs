//! Live streams, with a made-up MediaMTX that does what the real one is asked for here. `dev/streams.mjs` uses the
//! real one.
#![allow(clippy::unwrap_used)]
mod common;

use std::{collections::BTreeMap, sync::{Arc, Mutex}, time::{Duration, Instant}};

use axum::{Json, Router, body::Bytes, extract::{Path, RawQuery, State}, http::{HeaderMap, StatusCode}, response::IntoResponse, routing::{any, get, post}};
use common::{Live, Server, png, server_with, upload};
use purrlor_protocol::*;
use purrlor_server::Mediamtx;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::{net::TcpListener, time::{sleep, timeout}};

const SECRET: &str = "0123456789abcdefghijklmnopqrstuvwxyz";
const RECORDED: &[u8] = include_bytes!("data/recording.mp4");

struct Path_ {
    source: String,
    kind: &'static str,
    codec: &'static str,
    began: Instant,
    since: String,
}

/// What it carries, by account, and what it was asked for.
#[derive(Default)]
struct Fake {
    paths: BTreeMap<String, Path_>,
    kicked: Vec<String>,
    asked: Vec<String>,
    broken: bool,
    /// Bytes each stream sends in a second.
    speed: u64,
}

type Shared = Arc<Mutex<Fake>>;

fn basic(headers: &HeaderMap) -> bool {
    headers["authorization"] == format!("Basic {}", data_encoding::BASE64.encode(format!("purrlor:{SECRET}").as_bytes()))
}

async fn paths(State(fake): State<Shared>, headers: HeaderMap) -> Result<Json<Value>, StatusCode> {
    assert!(basic(&headers));
    let mut fake = fake.lock().unwrap();
    if fake.broken {
        return Err(StatusCode::INTERNAL_SERVER_ERROR);
    }
    let speed = fake.speed;
    let items: Vec<Value> = fake.paths.iter_mut().map(|(account, path)| {
        let bytes = (path.began.elapsed().as_secs_f64() * speed as f64) as u64;
        json!({ "name": format!("live/{account}"), "online": true, "availableTime": path.since, "source": { "type": path.kind, "id": path.source }, "tracks2": [{ "codec": path.codec }, { "codec": "MPEG-4 Audio" }], "inboundBytes": bytes })
    }).chain([json!({ "name": "other", "online": true, "source": { "type": "rtmpConn", "id": "x" } }), json!({ "name": "live/nobody", "online": false, "source": null })]).collect();
    Ok(Json(json!({ "itemCount": items.len(), "pageCount": 1, "items": items })))
}

async fn kick(State(fake): State<Shared>, Path((kind, what, id)): Path<(String, String, String)>, headers: HeaderMap) -> StatusCode {
    assert!(basic(&headers));
    let mut fake = fake.lock().unwrap();
    let kind = match (kind.as_str(), what.as_str()) { ("rtmp", "conns") => "rtmpConn", ("webrtc", "sessions") => "webRTCSession", other => panic!("{other:?}") };
    let before = fake.paths.len();
    fake.paths.retain(|_, path| path.source != id || path.kind != kind);
    if fake.paths.len() == before {
        return StatusCode::NOT_FOUND;
    }
    fake.kicked.push(id);
    StatusCode::OK
}

async fn piece(State(fake): State<Shared>, Path((account, file)): Path<(String, String)>, RawQuery(query): RawQuery, headers: HeaderMap) -> axum::response::Response {
    if headers["authorization"] != format!("Bearer {SECRET}") {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let mut fake = fake.lock().unwrap();
    if !fake.paths.contains_key(&account) {
        return StatusCode::NOT_FOUND.into_response();
    }
    fake.asked.push(format!("{account}/{file}?{}", query.unwrap_or_default()));
    ([("content-type", "application/vnd.apple.mpegurl"), ("set-cookie", "a=b"), ("server", "mediamtx")], format!("#EXTM3U {file}")).into_response()
}

async fn whip(State(fake): State<Shared>, request: axum::extract::Request) -> axum::response::Response {
    let said = format!("{} {} {:?}", request.method(), request.uri(), request.headers().get("authorization").map(|value| value.to_str().unwrap()));
    fake.lock().unwrap().asked.push(said);
    let body = axum::body::to_bytes(request.into_body(), 1 << 20).await.unwrap();
    let account = "x";
    (StatusCode::CREATED, [("location", format!("/live/{account}/whip/0b51d8a9-1fd6-4a01-a0c4-8d8e4a6de3a1").as_str()), ("etag", "*"), ("content-type", "application/sdp")], Bytes::from([b"answer to ", &body[..]].concat())).into_response()
}

struct Cat {
    id: Id,
    token: String,
    live: Live,
}

struct Den {
    server: Server,
    fake: Shared,
    folder: tempfile::TempDir,
    mochi: Cat,
    luna: Cat,
}

async fn cat(server: &Server, name: &str) -> Cat {
    let token = server.sign_up(name).await;
    let (live, frames) = server.hello(&token, &[], 0).await;
    let FromServer::Snapshot { state: Snapshot::Account { account, .. }, .. } = &frames[0] else { panic!("{frames:?}") };
    Cat { id: account.id, token, live }
}

impl Cat {
    async fn ok(&mut self, action: Action) {
        let what = format!("{action:?}");
        self.live.act(action).await.unwrap_or_else(|code| panic!("{what}: {code:?}"));
    }

    async fn no(&mut self, action: Action) -> Code {
        let what = format!("{action:?}");
        self.live.act(action).await.err().unwrap_or_else(|| panic!("{what} worked"))
    }

    async fn setup(&mut self) -> StreamSetup {
        match self.live.get(Query::StreamSetup {}).await.unwrap() {
            Answer::StreamSetup(setup) => *setup,
            other => panic!("{other:?}"),
        }
    }

    async fn page(&mut self, stream: Id) -> Result<StreamPage, Code> {
        self.live.get(Query::Stream { stream }).await.map(|answer| match answer {
            Answer::Stream(page) => *page,
            other => panic!("{other:?}"),
        })
    }

    async fn streams(&mut self) -> (Vec<Stream>, Vec<Stream>) {
        match self.live.get(Query::Streams { by: None, before: None }).await.unwrap() {
            Answer::Streams { live, ended, .. } => (live, ended),
            other => panic!("{other:?}"),
        }
    }

    /// Waits until this many are live and gives them.
    async fn live(&mut self, count: usize) -> Vec<Stream> {
        for _ in 0..300 {
            let (live, _) = self.streams().await;
            if live.len() == count {
                return live;
            }
            sleep(Duration::from_millis(10)).await;
        }
        panic!("never {count} live");
    }

    async fn say(&mut self, stream: Id, text: &str) -> Result<Id, Code> {
        let line = Id::new();
        self.live.act(Action::StreamSay { stream, line, text: text.into() }).await.map(|_| line)
    }

    /// The next news about a stream.
    async fn news(&mut self) -> (i64, bool, Vec<Line>, Option<StreamNow>, bool) {
        loop {
            if let FromServer::Stream { at, hole, lines, now, gone, .. } = self.live.next().await {
                return (at, hole, lines, now, gone);
            }
        }
    }
}

fn short(id: Id) -> String {
    id.to_string().replace('-', "")
}

fn iso(at: i64) -> String {
    // Seconds are all a test needs.
    let days = at / 86_400_000;
    let (z, rest) = (days + 719_468, (at / 1000) % 86_400);
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (day, month) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}000000Z", rest / 3600, rest / 60 % 60, rest % 60, at % 1000)
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64
}

impl Den {
    async fn new(db: PgPool, change: impl FnOnce(&mut Mediamtx)) -> Self {
        let fake = Shared::default();
        fake.lock().unwrap().speed = 300_000;
        let folder = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api: String = format!("http://{}", listener.local_addr().unwrap());
        let router = Router::new().route("/v3/paths/list", get(paths)).route("/v3/{kind}/{what}/kick/{id}", post(kick)).route("/live/{account}/{file}", get(piece).post(whip)).route("/live/{account}/whip/{session}", any(whip)).with_state(fake.clone());
        tokio::spawn(async move { axum::serve(listener, router).await });
        let mut set = Mediamtx::new("rtmp://purr.example/live".into(), api.parse().unwrap(), SECRET.into(), folder.path().into());
        (set.hls, set.webrtc, set.look, set.patience) = (set.api.clone(), set.api.clone(), Duration::from_millis(20), Duration::from_millis(400));
        change(&mut set);
        let server = server_with(db, |config| config.streams = Some(set)).await;
        let (mochi, luna) = (cat(&server, "mochi").await, cat(&server, "luna").await);
        Self { server, fake, folder, mochi, luna }
    }

    async fn door(&self, secret: &str, body: Value) -> StatusCode {
        let status = self.server.http.post(format!("http://{}/api/v1/streams/door?secret={secret}", self.server.address)).json(&body).send().await.unwrap().status();
        StatusCode::from_u16(status.as_u16()).unwrap()
    }

    async fn knock(&self, account: Id, key: &str) -> StatusCode {
        let (path, query) = key.split_once('?').unwrap_or((key, ""));
        assert_eq!(path, short(account));
        self.door(SECRET, json!({ "user": "", "password": "", "token": "", "ip": "1.2.3.4", "action": "publish", "path": format!("live/{path}"), "protocol": "rtmp", "id": null, "query": query, "userAgent": "obs" })).await
    }

    /// OBS starts, if it may.
    async fn start(&self, account: Id, key: &str, source: &str) -> StatusCode {
        let may = self.knock(account, key).await;
        if may == StatusCode::OK {
            self.comes(account, source, "H264");
        }
        may
    }

    fn comes(&self, account: Id, source: &str, codec: &'static str) {
        self.fake.lock().unwrap().paths.insert(short(account), Path_ { source: source.into(), kind: "rtmpConn", codec, began: Instant::now(), since: iso(now()) });
    }

    fn stops(&self, account: Id) {
        self.fake.lock().unwrap().paths.remove(&short(account));
    }

    async fn fetch(&self, path: &str) -> reqwest::Response {
        self.server.http.get(format!("http://{}{path}", self.server.address)).send().await.unwrap()
    }

    /// As MediaMTX records it, `ago` milliseconds back.
    fn record(&self, account: Id, ago: i64) -> std::path::PathBuf {
        let folder = self.folder.path().join("new/live").join(short(account));
        std::fs::create_dir_all(&folder).unwrap();
        let at = now() - ago;
        let path = folder.join(format!("{}-{:06}.mp4", at / 1000, at % 1000 * 1000));
        std::fs::write(&path, RECORDED).unwrap();
        // It was written a while ago.
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(5)).unwrap();
        path
    }

    fn kicked(&self) -> Vec<String> {
        self.fake.lock().unwrap().kicked.clone()
    }

    async fn sql(&self, text: &'static str) {
        sqlx::raw_sql(text).execute(&self.server.db).await.unwrap();
    }
}

async fn until(what: &str, mut look: impl AsyncFnMut() -> bool) {
    timeout(Duration::from_secs(5), async { while !look().await { sleep(Duration::from_millis(10)).await } }).await.unwrap_or_else(|_| panic!("never: {what}"));
}

#[sqlx::test]
async fn only_the_right_key_opens_the_door(db: PgPool) {
    let mut den = Den::new(db, |_| {}).await;
    let (setup, other) = (den.mochi.setup().await, den.luna.setup().await);
    assert_eq!((setup.address.as_str(), setup.bitrate, setup.live, setup.problem), ("rtmp://purr.example/live", 6000, None, None));
    assert_eq!(setup.key, format!("{}?key={}", short(den.mochi.id), setup.bearer));
    assert_ne!(setup.bearer, other.bearer);
    let ask = |action: &str, protocol: &str, query: &str, token: &str| json!({ "action": action, "path": format!("live/{}", short(den.mochi.id)), "protocol": protocol, "query": query, "token": token, "password": "" });
    let key = format!("key={}", setup.bearer);
    assert_eq!(den.door(SECRET, ask("publish", "rtmp", &key, "")).await, 200);
    assert_eq!(den.door(SECRET, ask("publish", "webrtc", "", &setup.bearer)).await, 200);
    let long = format!("{key}x");
    for (what, asks) in [
        ("no key", ask("publish", "rtmp", "", "")),
        ("another's key", ask("publish", "rtmp", &format!("key={}", other.bearer), "")),
        ("a longer key", ask("publish", "rtmp", &long, "")),
        ("the account's ID as the key", ask("publish", "rtmp", &format!("key={}", den.mochi.id), "")),
        ("another way in", ask("publish", "rtsp", &key, "")),
        ("watching past the server", ask("read", "hls", &key, "")),
        ("recordings", ask("playback", "", &key, "")),
        ("the API without its password", ask("api", "", &key, "")),
        ("another path", json!({ "action": "publish", "path": "else", "protocol": "rtmp", "query": key })),
        ("an account that isn't", json!({ "action": "publish", "path": format!("live/{}", short(Id::new())), "protocol": "rtmp", "query": key })),
    ] {
        assert_eq!(den.door(SECRET, asks).await, 403, "{what}");
    }
    assert_eq!(den.door("wrong", ask("publish", "rtmp", &key, "")).await, 403, "someone who isn't MediaMTX");
    assert_eq!(den.door("", ask("publish", "rtmp", &key, "")).await, 403);
    assert_eq!(den.door(SECRET, json!({ "action": "api", "path": "", "protocol": "", "password": SECRET })).await, 200);

    // A new key, and the old one does nothing. Whoever streams with it is cut off.
    assert_eq!(den.start(den.mochi.id, &setup.key, "one").await, 200);
    den.luna.live(1).await;
    let key = Id::new();
    den.mochi.ok(Action::StreamKey { key }).await;
    let new = den.mochi.setup().await;
    assert_ne!(new.key, setup.key);
    until("the old one is cut", async || den.kicked() == ["one"]).await;
    assert_eq!(den.knock(den.mochi.id, &setup.key).await, 403);
    assert_eq!(den.start(den.mochi.id, &new.key, "two").await, 200);
    den.mochi.ok(Action::StreamKey { key }).await;
    assert_eq!(den.mochi.setup().await.key, new.key, "asked again, it is the same");
    let first = den.mochi.id;
    assert_eq!(den.mochi.no(Action::StreamKey { key: first }).await, Code::BadRequest, "the first key never comes back");
    sleep(Duration::from_millis(100)).await;
    assert_eq!(den.kicked(), ["one"]);
}

#[sqlx::test]
async fn a_stream_from_beginning_to_end(db: PgPool) {
    let mut den = Den::new(db, |_| {}).await;
    let picture = upload(&den.server, &den.mochi.token, &png(64, 36, 1)).await;
    let mochi = den.mochi.id;
    den.mochi.ok(Action::StreamSet { stream: None, title: Some("  Naps\nlive ".into()), cover: Some(picture.media.clone()) }).await;
    let key = den.mochi.setup().await.key;
    assert_eq!(den.luna.streams().await, (vec![], vec![]));
    let at = now();
    assert_eq!(den.start(mochi, &key, "one").await, 200);
    let stream = den.luna.live(1).await.remove(0);
    assert_eq!((stream.title.as_str(), stream.by.account, stream.now.clone()), ("Naps live", mochi, StreamNow { live: true, away: false, viewers: 0 }));
    assert_eq!(stream.cover.as_ref().unwrap().media, picture.media);
    assert!((at - 5..=now()).contains(&stream.at), "{} {}", at, stream.at);
    assert_eq!(den.mochi.setup().await.live, Some(stream.id));
    // Everyone can open its picture.
    let query = den.luna.live.address(&picture.media).await.expect("an address");
    assert_eq!(den.server.fetch(&picture.media, &query).await.status(), 200);

    // Luna watches: she is told how it goes on.
    let page = den.luna.page(stream.id).await.unwrap();
    den.luna.live.send(FromApp::WatchStream { stream: Some(stream.id), after: page.at }).await;
    assert_eq!(den.luna.news().await.3.unwrap(), StreamNow { live: true, away: false, viewers: 0 });
    den.mochi.ok(Action::StreamSet { stream: None, title: Some("Still napping".into()), cover: None }).await;
    let FromServer::Stream { title: Some(title), .. } = den.luna.live.next().await else { panic!() };
    assert_eq!(title, "Still napping");

    // OBS loses its connection and comes back: it is the same stream.
    den.stops(mochi);
    assert!(den.luna.news().await.3.unwrap().away);
    assert_eq!(den.start(mochi, &key, "two").await, 200);
    assert_eq!(den.luna.news().await.3.unwrap(), StreamNow { live: true, away: false, viewers: 0 });
    assert_eq!(den.luna.live(1).await[0].id, stream.id);

    // And it stops for good. What was recorded of both times becomes the replay.
    den.record(mochi, 100);
    den.record(mochi, 50);
    let early = den.record(mochi, 60_000);
    den.stops(mochi);
    assert!(den.luna.news().await.3.unwrap().away);
    assert_eq!(den.luna.news().await.3.unwrap(), StreamNow::default());
    until("a replay", async || den.luna.page(stream.id).await.unwrap().replay.len() == 2).await;
    let page = den.luna.page(stream.id).await.unwrap();
    assert_eq!((page.stream.replay, page.watch.clone(), page.replay[0].seconds), (Some(10), None, 5));
    assert!((71 * 3600..=72 * 3600).contains(&page.stream.seconds.unwrap()));
    assert_eq!(den.luna.streams().await.1[0].id, stream.id);
    assert!(early.exists(), "what was recorded before it isn't of it");
    let whole = den.fetch(&page.replay[0].path).await;
    assert_eq!((whole.status().as_u16(), whole.headers()["content-type"].to_str().unwrap(), whole.headers()["access-control-allow-origin"].to_str().unwrap()), (200, "video/mp4", "*"));
    let whole = whole.bytes().await.unwrap();
    assert_eq!(whole.len() as u64, page.replay[0].size);
    let part = den.server.http.get(format!("http://{}{}?name=Naps.mp4", den.server.address, page.replay[1].path)).header("range", "bytes=10-19").send().await.unwrap();
    assert_eq!((part.status().as_u16(), part.headers()["content-disposition"].to_str().unwrap()), (206, "attachment; filename*=UTF-8''Naps.mp4"));
    assert_eq!(part.bytes().await.unwrap(), whole[10..20]);
    let path = &page.replay[0].path;
    let changed = path.replacen(&short(stream.id), &short(Id::new()), 1);
    for wrong in [changed, path.replace("0.mp4", "7.mp4"), path.replace("0.mp4", "0"), path.replace("0.mp4", "..%2f0.mp4"), path.replace("/replay/", "/watch/").replace("0.mp4", "index.m3u8")] {
        assert_eq!(den.fetch(&wrong).await.status(), 404, "{wrong}");
    }

    // Its picture is its own, whatever the next stream has.
    den.mochi.ok(Action::StreamSet { stream: None, title: None, cover: Some(String::new()) }).await;
    assert_eq!(den.mochi.setup().await.cover, None);
    let query = den.luna.live.address(&picture.media).await.expect("still there");
    assert_eq!(den.server.fetch(&picture.media, &query).await.status(), 200);

    // An ended one has its own title, and goes with everything that belongs to it.
    den.mochi.ok(Action::StreamSet { stream: Some(stream.id), title: Some("The nap".into()), cover: Some(String::new()) }).await;
    let page = den.luna.page(stream.id).await.unwrap();
    assert_eq!((page.stream.title.as_str(), page.stream.cover), ("The nap", None));
    assert_eq!(den.mochi.setup().await.title, "Still napping");
    assert_eq!(den.luna.no(Action::StreamSet { stream: Some(stream.id), title: Some("Mine".into()), cover: None }).await, Code::Forbidden);
    assert_eq!(den.luna.no(Action::StreamDelete { stream: stream.id }).await, Code::Forbidden);
    let kept = den.folder.path().join("kept").join(short(stream.id));
    assert_eq!(std::fs::read_dir(&kept).unwrap().count(), 2);
    den.mochi.ok(Action::StreamDelete { stream: stream.id }).await;
    den.mochi.ok(Action::StreamDelete { stream: stream.id }).await;
    let gone = async { while !den.luna.news().await.4 {} };
    timeout(Duration::from_secs(5), gone).await.expect("she is told that it is gone");
    assert_eq!(den.luna.page(stream.id).await.unwrap_err(), Code::NotFound);
    assert_eq!(den.fetch(path).await.status(), 404);
    until("the files go", async || !kept.exists()).await;
}

#[sqlx::test]
async fn ending_it_keeps_obs_from_starting_again(db: PgPool) {
    let mut den = Den::new(db, |_| {}).await;
    let (mochi, luna) = (den.mochi.id, den.luna.id);
    let key = den.mochi.setup().await.key;
    den.start(mochi, &key, "one").await;
    let stream = den.luna.live(1).await[0].id;
    assert_eq!(den.luna.no(Action::StreamEnd { stream }).await, Code::Forbidden);
    assert_eq!(den.mochi.no(Action::StreamDelete { stream }).await, Code::Conflict, "it is live");
    den.mochi.ok(Action::StreamEnd { stream }).await;
    den.mochi.ok(Action::StreamEnd { stream }).await;
    until("it is cut", async || den.kicked() == ["one"]).await;
    assert_eq!(den.knock(mochi, &key).await, 403);
    let setup = den.mochi.setup().await;
    assert_eq!((setup.live, setup.by_admin, setup.problem), (None, false, Some(StreamProblem::Resting)));
    assert!(setup.resting.unwrap() > 3500);
    // Even one that got past the door.
    den.comes(mochi, "sneaky", "H264");
    until("it is cut too", async || den.kicked().len() == 2).await;
    assert!(den.luna.streams().await.0.is_empty());
    den.sql("update streams set ended = ended - 11000").await;
    assert_eq!(den.knock(mochi, &key).await, 403, "it rests for an hour");
    den.sql("update streams set ended = ended + 11000").await;
    // Ready again, but not in the first moments, or two recordings could be taken for one.
    den.mochi.ok(Action::StreamReady {}).await;
    assert!(den.mochi.setup().await.resting.unwrap() <= 10);
    assert_eq!(den.knock(mochi, &key).await, 403);
    den.sql("update streams set ended = ended - 11000; update stream_setups set rest = rest - 11000").await;
    assert_eq!(den.start(mochi, &key, "two").await, 200);
    let stream = den.luna.live(1).await[0].id;
    assert_eq!(den.mochi.setup().await.problem, None);

    // An admin ends it, and then the streamer can't lift that.
    sqlx::query("update accounts set admin = true where id = $1").bind(luna.0).execute(&den.server.db).await.unwrap();
    let (live, _) = den.server.hello(&den.luna.token.clone(), &[], 0).await;
    den.luna.live = live;
    assert_eq!(den.mochi.no(Action::StreamMute { stream, account: luna, minutes: None }).await, Code::Forbidden, "she moderates here");
    den.luna.ok(Action::StreamEnd { stream }).await;
    let setup = den.mochi.setup().await;
    assert!(setup.by_admin && setup.resting.unwrap() > 3500);
    assert_eq!(den.mochi.no(Action::StreamReady {}).await, Code::Forbidden);
    assert_eq!(den.knock(mochi, &key).await, 403);
    let noted: i64 = sqlx::query_scalar("select count(*) from server_audit where action = 'stream.end' and about = $1").bind(mochi.0).fetch_one(&den.server.db).await.unwrap();
    assert_eq!(noted, 1);
}

#[sqlx::test]
async fn there_are_limits(db: PgPool) {
    let mut den = Den::new(db, |set| (set.most, set.longest) = (1, Duration::from_secs(1000))).await;
    let (mochi, luna) = (den.mochi.id, den.luna.id);
    let (ours, theirs) = (den.mochi.setup().await.key, den.luna.setup().await.key);
    den.start(mochi, &ours, "one").await;
    den.luna.live(1).await;
    // One at a time here. Someone who comes back doesn't count twice.
    assert_eq!(den.knock(luna, &theirs).await, 403);
    assert_eq!(den.luna.setup().await.problem, Some(StreamProblem::Full));
    assert_eq!(den.knock(mochi, &ours).await, 200);
    den.comes(luna, "sneaky", "H264");
    until("one too many is cut", async || den.kicked() == ["sneaky"]).await;
    // It has gone on for long enough.
    den.sql("update streams set at = at - 1000000").await;
    until("the end", async || den.luna.streams().await.0.is_empty()).await;
    until("it is cut", async || den.kicked() == ["sneaky", "one"]).await;
    // A picture that nothing could show.
    assert_eq!(den.knock(luna, &theirs).await, 200);
    den.comes(luna, "vp8", "VP8");
    until("it is cut", async || den.kicked().len() == 3).await;
    assert_eq!(den.luna.setup().await.problem, Some(StreamProblem::Format));
    // MediaMTX is gone, and so is what it carried, after a while.
    assert_eq!(den.start(luna, &theirs, "two").await, 200);
    den.mochi.live(1).await;
    den.fake.lock().unwrap().broken = true;
    until("away", async || den.mochi.streams().await.0.first().is_some_and(|stream| stream.now.away)).await;
    assert_eq!(den.luna.setup().await.problem, Some(StreamProblem::Offline));
    until("ended", async || den.mochi.streams().await.0.is_empty()).await;
}

#[sqlx::test]
async fn viewers_come_through_here(db: PgPool) {
    // Room for two viewers.
    let mut den = Den::new(db, |set| set.uplink = 8).await;
    let mochi = den.mochi.id;
    let key = den.mochi.setup().await.key;
    den.start(mochi, &key, "one").await;
    let stream = den.luna.live(1).await[0].id;
    let mut first = den.luna.page(stream).await.unwrap();
    let watch = first.watch.take().unwrap();
    assert!(!first.full && !first.moderator);
    let list = den.fetch(&watch).await;
    assert_eq!((list.status().as_u16(), list.headers()["cache-control"].to_str().unwrap(), list.headers()["access-control-allow-origin"].to_str().unwrap()), (200, "no-store", "*"));
    assert!(!list.headers().contains_key("set-cookie"), "nothing of MediaMTX's own");
    assert_eq!(list.text().await.unwrap(), "#EXTM3U index.m3u8");
    let folder = watch.strip_suffix("index.m3u8").unwrap();
    let piece = den.fetch(&format!("{folder}video1_seg5.mp4")).await;
    assert_eq!((piece.status().as_u16(), piece.headers()["cache-control"].to_str().unwrap()), (200, "private, max-age=60"));
    den.fetch(&format!("{watch}?_HLS_msn=5&_HLS_part=1&_HLS_skip=YES&key=x&_HLS_msn=../..")).await;
    assert_eq!(den.fake.lock().unwrap().asked.last().unwrap(), &format!("{}/index.m3u8?_HLS_msn=5&_HLS_part=1&_HLS_skip=YES", short(mochi)));
    let asked = den.fake.lock().unwrap().asked.len();
    for wrong in [folder.to_owned(), format!("{folder}hls.min.js"), format!("{folder}..%2f..%2fv3"), format!("{folder}..mp4%2f.mp4"), format!("{folder}.mp4"), watch.replacen(&short(den.luna.id), &short(mochi), 1)] {
        assert_eq!(den.fetch(&wrong).await.status(), 404, "{wrong}");
    }
    assert_eq!(den.fake.lock().unwrap().asked.len(), asked, "MediaMTX heard of none of these");
    // She counts once, however many players she has, and the streamer not at all.
    let second = den.luna.page(stream).await.unwrap().watch.unwrap();
    assert_eq!(den.fetch(&second).await.status(), 200);
    let own = den.mochi.page(stream).await.unwrap();
    assert!(own.moderator && !own.full);
    assert_eq!(den.luna.streams().await.0[0].now.viewers, 1);
    // There is no room for one more, except for the streamer. Who is watching stays.
    let mut third = cat(&den.server, "miso").await;
    let page = third.page(stream).await.unwrap();
    assert!(page.full);
    assert_eq!(den.fetch(&page.watch.unwrap()).await.status(), 503);
    assert_eq!(den.fetch(&own.watch.unwrap()).await.status(), 200);
    assert_eq!(den.fetch(&watch).await.status(), 200);
    assert!(!den.luna.page(stream).await.unwrap().full, "she is in it");
    assert_eq!(den.luna.streams().await.0[0].now.viewers, 1);
    // Someone who opens the page again gets in, in place of the player that has stopped.
    sleep(Duration::from_millis(4200)).await;
    let reopened = den.luna.page(stream).await.unwrap().watch.unwrap();
    assert_eq!(den.fetch(&reopened).await.status(), 200);
    assert_eq!(den.fetch(&third.page(stream).await.unwrap().watch.unwrap()).await.status(), 503);
    // Once it is over, there is nothing to see.
    den.mochi.ok(Action::StreamEnd { stream }).await;
    until("nothing more", async || den.fetch(&watch).await.status() == 404).await;
}

#[sqlx::test]
async fn anyone_can_watch_without_signing_in(db: PgPool) {
    // Room for four viewers, of which two can be guests.
    let mut den = Den::new(db, |set| set.uplink = 15).await;
    let picture = upload(&den.server, &den.mochi.token, &png(64, 36, 1)).await;
    let other = upload(&den.server, &den.mochi.token, &png(64, 36, 2)).await;
    let mochi = den.mochi.id;
    den.mochi.ok(Action::StreamSet { stream: None, title: Some("Naps <live>".into()), cover: Some(picture.media.clone()) }).await;
    let key = den.mochi.setup().await.key;
    let all = async |den: &Den| den.fetch("/api/v1/public/streams").await.json::<PublicStreams>().await.unwrap().live;
    assert!(all(&den).await.is_empty());
    den.start(mochi, &key, "one").await;
    let stream = den.luna.live(1).await[0].id;
    assert_eq!(all(&den).await[0].id, stream);
    let (kept, gone) = (den.luna.say(stream, "hello").await.unwrap(), den.luna.say(stream, "oops").await.unwrap());
    den.luna.ok(Action::StreamUnsay { stream, line: gone }).await;

    let path = format!("/api/v1/public/streams/{stream}");
    let see = async |den: &Den| den.fetch(&path).await.json::<StreamPage>().await.unwrap();
    let page = see(&den).await;
    assert_eq!((page.stream.title.as_str(), page.lines.len(), page.lines[0].id, page.moderator, page.full), ("Naps <live>", 1, kept, false, false));
    // Its picture opens with the address that came along, and another file doesn't.
    let query = &page.files.addresses.iter().find(|file| file.media == picture.media).unwrap().query;
    assert_eq!(den.server.fetch(&picture.media, query).await.status(), 200);
    assert_eq!(den.server.fetch(&other.media, query).await.status(), 404);
    // What others see of a link to it, as words.
    let watches = [page.watch.unwrap(), see(&den).await.watch.unwrap(), see(&den).await.watch.unwrap()];
    assert_eq!(den.fetch(&watches[0]).await.status(), 200);
    assert_eq!(den.fetch(&watches[1]).await.status(), 200);
    // Guests have half of the room, and two of them are two people. Someone with an account still gets in.
    assert!(see(&den).await.full);
    assert_eq!(den.fetch(&watches[2]).await.status(), 503);
    assert_eq!(den.fetch(&watches[0]).await.status(), 200, "whoever watches stays");
    let hers = den.luna.page(stream).await.unwrap();
    assert!(!hers.full);
    assert_eq!(den.fetch(&hers.watch.unwrap()).await.status(), 200);
    assert_eq!(all(&den).await[0].now.viewers, 3);
    // How many are online, never who.
    assert_eq!(den.fetch("/api/v1/public/online").await.text().await.unwrap(), r#"{"online":2}"#);

    // An admin hides the streamer from the web: it is as if there were nothing, also for those who watch.
    let nothing = den.fetch(&format!("/api/v1/public/streams/{}", Id::new())).await.text().await.unwrap();
    den.sql("update accounts set public_hidden = true where name = 'mochi'").await;
    assert!(all(&den).await.is_empty());
    let hidden = den.fetch(&path).await;
    assert_eq!((hidden.status().as_u16(), hidden.text().await.unwrap()), (404, nothing));
    assert_eq!(den.server.fetch(&picture.media, query).await.status(), 404);
    until("the guests are put out", async || den.fetch(&watches[0]).await.status() == 404).await;
    den.sql("update accounts set public_hidden = name = 'luna'").await;
    assert!(see(&den).await.lines.is_empty(), "nor what someone hidden wrote");

    // The replay is there too, until they are hidden.
    den.record(mochi, 50);
    den.stops(mochi);
    until("a replay", async || see(&den).await.replay.len() == 1).await;
    let replay = see(&den).await.replay.remove(0).path;
    assert_eq!(den.fetch(&replay).await.status(), 200);
    assert!(all(&den).await.is_empty(), "it is over");
    den.sql("update accounts set public_hidden = true").await;
    assert_eq!(den.fetch(&replay).await.status(), 404);
}

#[sqlx::test]
async fn too_much_ends_it(db: PgPool) {
    // 500 kilobits a second at most. It sends 100 times that.
    let mut den = Den::new(db, |set| (set.bitrate, set.look) = (500, Duration::from_millis(200))).await;
    den.fake.lock().unwrap().speed = 6_250_000;
    let mochi = den.mochi.id;
    let key = den.mochi.setup().await.key;
    den.start(mochi, &key, "one").await;
    den.luna.live(1).await;
    sleep(Duration::from_secs(10)).await;
    assert_eq!(den.luna.streams().await.0.len(), 1, "not for a moment's worth");
    timeout(Duration::from_secs(20), async { while !den.luna.streams().await.0.is_empty() { sleep(Duration::from_millis(100)).await } }).await.unwrap();
    let setup = den.mochi.setup().await;
    assert_eq!((setup.problem, setup.by_admin), (Some(StreamProblem::TooFast), false));
    assert!(setup.resting.is_some());
}

#[sqlx::test]
async fn its_chat(db: PgPool) {
    let mut den = Den::new(db, |_| {}).await;
    let (mochi, luna) = (den.mochi.id, den.luna.id);
    let key = den.mochi.setup().await.key;
    den.start(mochi, &key, "one").await;
    let stream = den.luna.live(1).await[0].id;
    den.mochi.live.send(FromApp::WatchStream { stream: Some(stream), after: 0 }).await;
    den.mochi.news().await;
    let line = Id::new();
    let say = Action::StreamSay { stream, line, text: " purr\n purr ".into() };
    den.luna.ok(say.clone()).await;
    den.luna.ok(say.clone()).await;
    let (at, hole, lines, now, _) = den.mochi.news().await;
    assert_eq!((at, hole, lines.len(), lines[0].text.as_str(), lines[0].by.account, now), (1, false, 1, "purr purr", luna, None));
    assert_eq!(den.mochi.no(say).await, Code::Conflict, "another's line");
    assert_eq!(den.luna.say(stream, " \n ").await.unwrap_err(), Code::BadRequest);
    assert_eq!(den.luna.say(stream, &"a".repeat(501)).await.unwrap_err(), Code::TooLarge);
    assert_eq!(den.luna.say(Id::new(), "purr").await.unwrap_err(), Code::NotFound);

    // One's own line, or for the streamer anyone's.
    let ours = den.mochi.say(stream, "hello").await.unwrap();
    assert_eq!(den.luna.no(Action::StreamUnsay { stream, line: ours }).await, Code::Forbidden);
    den.luna.ok(Action::StreamUnsay { stream, line }).await;
    den.luna.ok(Action::StreamUnsay { stream, line }).await;
    let page = den.luna.page(stream).await.unwrap();
    assert_eq!(page.lines.iter().map(|line| (line.n, line.changed, line.text.as_str(), line.deleted)).collect::<Vec<_>>(), [(1, 3, "", true), (2, 2, "hello", false)]);
    assert_eq!((page.at, page.more, page.muted), (3, false, None));

    // Muted, with what she wrote. That holds in his next streams too.
    let mut miso = cat(&den.server, "miso").await;
    for text in ["one", "two"] {
        den.luna.say(stream, text).await.unwrap();
    }
    miso.say(stream, "three").await.unwrap();
    assert_eq!(miso.no(Action::StreamMute { stream, account: luna, minutes: None }).await, Code::Forbidden);
    assert_eq!(den.mochi.no(Action::StreamMute { stream, account: mochi, minutes: None }).await, Code::Forbidden);
    assert_eq!(den.mochi.no(Action::StreamMute { stream, account: luna, minutes: Some(0) }).await, Code::BadRequest);
    den.mochi.ok(Action::StreamMute { stream, account: luna, minutes: Some(5) }).await;
    assert_eq!(den.luna.say(stream, "four").await.unwrap_err(), Code::Forbidden);
    let page = den.luna.page(stream).await.unwrap();
    assert_eq!(page.lines.iter().filter(|line| !line.deleted).map(|line| line.text.as_str()).collect::<Vec<_>>(), ["hello", "three"]);
    assert!((290..=300).contains(&page.muted.unwrap()));
    let Answer::StreamMuted { people, .. } = den.mochi.live.get(Query::StreamMuted {}).await.unwrap() else { panic!() };
    assert_eq!((people.len(), people[0].person.account), (1, luna));
    den.sql("update stream_mutes set until = until - 300000").await;
    den.luna.say(stream, "back").await.unwrap();
    den.mochi.ok(Action::StreamMute { stream, account: luna, minutes: None }).await;
    assert_eq!(den.luna.page(stream).await.unwrap().muted, Some(0));
    assert_eq!(den.luna.no(Action::StreamUnmute { streamer: mochi, account: luna }).await, Code::Forbidden);
    den.mochi.ok(Action::StreamUnmute { streamer: mochi, account: luna }).await;
    den.luna.say(stream, "again").await.unwrap();

    // Pages of it, and someone who was away for long.
    sqlx::query("insert into stream_lines (id, stream, n, changed, at, account, text) select gen_random_uuid(), $1, n, n, 0, $2, n::text from generate_series(100, 400) n").bind(stream.0).bind(luna.0).execute(&den.server.db).await.unwrap();
    den.sql("update streams set last = 400").await;
    let page = den.luna.page(stream).await.unwrap();
    assert_eq!((page.lines.len(), page.lines[0].n, page.more), (100, 301, true));
    let Answer::StreamLines { lines, more, .. } = den.luna.live.get(Query::StreamLines { stream, before: 101 }).await.unwrap() else { panic!() };
    assert_eq!((lines.last().unwrap().n, more), (100, false));
    miso.live.send(FromApp::WatchStream { stream: Some(stream), after: 150 }).await;
    let (at, hole, lines, ..) = miso.news().await;
    assert_eq!((at, hole, lines.len(), lines[0].n), (400, true, 100, 301));
    miso.live.send(FromApp::WatchStream { stream: Some(stream), after: 398 }).await;
    let (_, hole, lines, ..) = miso.news().await;
    assert_eq!((hole, lines.len()), (false, 2));
    miso.live.send(FromApp::WatchStream { stream: None, after: 0 }).await;
    den.luna.say(stream, "unheard").await.unwrap();
    miso.live.quiet().await;

    // Nothing more once it is over, but what is there stays with the replay.
    den.mochi.ok(Action::StreamEnd { stream }).await;
    assert_eq!(den.luna.say(stream, "late").await.unwrap_err(), Code::Conflict);
    assert_eq!(den.luna.page(stream).await.unwrap().lines.last().unwrap().text, "unheard");
}

#[sqlx::test]
async fn replays_go_when_there_is_no_room_or_time(db: PgPool) {
    let mut den = Den::new(db, |set| set.room = 80_000).await;
    let mochi = den.mochi.id;
    let key = den.mochi.setup().await.key;
    let mut made = Vec::new();
    for source in ["one", "two", "three"] {
        assert_eq!(den.start(mochi, &key, source).await, 200);
        made.push(den.luna.live(1).await[0].id);
        den.record(mochi, 0);
        sleep(Duration::from_millis(30)).await;
        den.stops(mochi);
        until("a replay", async || den.luna.streams().await.1.first().is_some_and(|stream| stream.id == *made.last().unwrap())).await;
        den.sql("update streams set ended = ended - 11000").await;
    }
    // Two of them fit into 80 KB.
    let ended: Vec<Id> = den.luna.streams().await.1.iter().map(|stream| stream.id).collect();
    assert_eq!(ended, [made[2], made[1]]);
    until("the files of the first go", async || std::fs::read_dir(den.folder.path().join("kept")).unwrap().count() == 2).await;
    // Three days later.
    den.sql("update streams set ended = ended - 259200000").await;
    assert!(den.luna.streams().await.1.is_empty());
    assert_eq!(den.luna.page(made[2]).await.unwrap_err(), Code::NotFound);
    // Something from a try that never went live.
    let old = den.record(mochi, 90_000_000);
    den.server.app.tidy().await.unwrap();
    assert_eq!(std::fs::read_dir(den.folder.path().join("kept")).unwrap().count(), 0);
    assert!(!old.exists());
    let left: i64 = sqlx::query_scalar("select count(*) from streams").fetch_one(&den.server.db).await.unwrap();
    assert_eq!(left, 0);
}

#[sqlx::test]
async fn from_a_browser(db: PgPool) {
    let mut den = Den::new(db, |_| {}).await;
    let setup = den.mochi.setup().await;
    let url = format!("http://{}{}", den.server.address, setup.whip);
    let ask = den.server.http.request(reqwest::Method::OPTIONS, &url).header("origin", "http://dioxus.localhost").send().await.unwrap();
    assert_eq!((ask.status().as_u16(), ask.headers()["access-control-allow-origin"].to_str().unwrap()), (204, "*"));
    // From any site: it goes by the key and not by a cookie.
    let made = den.server.http.post(&url).header("origin", "http://dioxus.localhost").header("content-type", "application/sdp").bearer_auth(&setup.bearer).body("offer").send().await.unwrap();
    let session = format!("{}/0b51d8a9-1fd6-4a01-a0c4-8d8e4a6de3a1", setup.whip);
    assert_eq!((made.status().as_u16(), made.headers()["location"].to_str().unwrap()), (201, session.as_str()));
    assert!(made.headers()["access-control-expose-headers"].to_str().unwrap().contains("location"));
    assert_eq!(made.text().await.unwrap(), "answer to offer");
    let mochi = short(den.mochi.id);
    assert_eq!(den.fake.lock().unwrap().asked.last().unwrap(), &format!("POST /live/{mochi}/whip Some(\"Bearer {}\")", setup.bearer));
    den.server.http.delete(format!("http://{}{session}", den.server.address)).send().await.unwrap();
    assert!(den.fake.lock().unwrap().asked.last().unwrap().starts_with(&format!("DELETE /live/{mochi}/whip/0b51")));
    let count = den.fake.lock().unwrap().asked.len();
    for wrong in ["/api/v1/streams/whip/else", "/api/v1/streams/whip/..%2f..%2fv3"] {
        assert_eq!(den.server.http.post(format!("http://{}{wrong}", den.server.address)).send().await.unwrap().status(), 404, "{wrong}");
    }
    assert_eq!(den.server.http.delete(format!("{url}/..%2f..%2f..%2fv3")).send().await.unwrap().status(), 404);
    assert_eq!(den.fake.lock().unwrap().asked.len(), count);
}

#[sqlx::test]
async fn an_admin_switches_them_off_and_on(db: PgPool) {
    let mut den = Den::new(db, |_| {}).await;
    assert!(purrlor_server::make_admin(&den.server.db, "mochi", true).await.unwrap());
    let set = async |den: &Den, what: Value| {
        let answer = den.server.http.patch(format!("http://{}/api/v1/admin/settings", den.server.address)).bearer_auth(&den.mochi.token).json(&what).send().await.unwrap();
        (answer.status().as_u16(), answer.json::<Value>().await.unwrap())
    };
    let features = async |den: &Den, token: &str| {
        let mut live = den.server.live().await;
        live.hello(token, &[]).await;
        let FromServer::Welcome { features, .. } = live.next().await else { panic!() };
        features.contains(&"streams".to_owned())
    };
    let setup = den.luna.setup().await;
    assert_eq!(den.start(den.luna.id, &setup.key, "one").await, 200);
    den.mochi.live(1).await;
    assert!(features(&den, &den.mochi.token).await);
    assert_eq!(set(&den, json!({ "stream_hours": 3 })).await.1["stream_hours"], json!(3));
    assert_eq!(set(&den, json!({ "stream_hours": 0 })).await.0, 400);

    let (status, now) = set(&den, json!({ "streams": false })).await;
    assert_eq!((status, &now["streams"]), (200, &json!(false)));
    until("it is cut", async || den.kicked() == ["one"]).await;
    den.stops(den.luna.id);
    assert!(!features(&den, &den.mochi.token).await);
    assert_eq!(den.knock(den.luna.id, &setup.key).await, 403);
    // One that got past the door just before.
    den.comes(den.luna.id, "late", "H264");
    until("that too", async || den.kicked().contains(&"late".into())).await;
    den.stops(den.luna.id);
    let going: i64 = sqlx::query_scalar("select count(*) from streams where ended is null").fetch_one(&den.server.db).await.unwrap();
    assert_eq!(going, 0);

    let (status, now) = set(&den, json!({ "streams": true, "stream_address": "rtmp://192.168.1.8:1935/live", "stream_kbps": 2500, "streams_most": 1, "replay_hours": 0 })).await;
    assert_eq!((status, &now["stream_kbps"]), (200, &json!(2500)));
    for wrong in [json!({ "stream_address": "https://purr.example" }), json!({ "stream_kbps": 0 }), json!({ "streams_most": 0 })] {
        assert_eq!(set(&den, wrong.clone()).await.0, 400, "{wrong}");
    }
    assert!(features(&den, &den.mochi.token).await);
    (den.luna.live, _) = den.server.hello(&den.luna.token, &[], 0).await;
    let setup = den.luna.setup().await;
    assert_eq!((setup.address.as_str(), setup.bitrate), ("rtmp://192.168.1.8:1935/live", 2500));
    // Whoever's stream has just ended waits a little before the next.
    den.sql("delete from streams").await;
    assert_eq!(den.start(den.luna.id, &setup.key, "two").await, 200);
    den.luna.live(1).await;
    (den.mochi.live, _) = den.server.hello(&den.mochi.token, &[], 0).await;
    let key = den.mochi.setup().await.key;
    assert_eq!(den.knock(den.mochi.id, &key).await, 403, "only one at once now");
}

#[sqlx::test]
async fn without_mediamtx_there_are_none(db: PgPool) {
    let server = common::server(db).await;
    let mut mochi = cat(&server, "mochi").await;
    assert_eq!(mochi.live.get(Query::Streams { by: None, before: None }).await.unwrap_err(), Code::NotFound);
    assert_eq!(mochi.live.get(Query::StreamSetup {}).await.unwrap_err(), Code::NotFound);
    assert_eq!(mochi.no(Action::StreamSet { stream: None, title: Some("Naps".into()), cover: None }).await, Code::NotFound);
    mochi.live.send(FromApp::WatchStream { stream: Some(Id::new()), after: 0 }).await;
    mochi.live.quiet().await;
    assert_eq!(server.http.post(format!("http://{}/api/v1/streams/door?secret=", server.address)).json(&json!({ "action": "api" })).send().await.unwrap().status(), 404);
}

#[sqlx::test]
async fn the_command_line_ends_and_deletes_them(db: PgPool) {
    use purrlor_server::admin;
    let mut den = Den::new(db.clone(), |_| {}).await;
    let set = common::config(&tempfile::tempdir().unwrap());
    let mochi = den.mochi.id;
    let key = den.mochi.setup().await.key;
    den.start(mochi, &key, "one").await;
    let id = den.luna.live(1).await[0].id;
    den.luna.ok(Action::StreamSay { stream: id, line: Id::new(), text: "hi \"all\"".into() }).await;
    let listed = admin::streamed(&db, None).await.unwrap().remove(0);
    assert_eq!((Id(listed.id), listed.name.as_str(), listed.live, listed.lines), (id, "mochi", true, 1));
    assert!(admin::stop_stream(&set, &db, id, true, "").await.unwrap_err().contains("live"));
    assert!(admin::stop_stream(&set, &db, Id::new(), false, "").await.unwrap_err().contains("no such"));

    den.record(mochi, 50);
    admin::stop_stream(&set, &db, id, false, "too loud").await.unwrap();
    until("it is cut off", async || den.kicked() == ["one"]).await;
    den.stops(mochi);
    assert!(admin::stop_stream(&set, &db, id, false, "").await.is_err(), "it is over");
    assert_eq!(den.mochi.live.act(Action::StreamReady {}).await.unwrap_err(), Code::Forbidden, "an admin ended it");
    until("a replay", async || admin::streamed(&db, Some(id)).await.unwrap()[0].ready).await;
    let over = admin::streamed(&db, Some(id)).await.unwrap().remove(0);
    assert!(over.size > 0 && den.folder.path().join(&over.files[0]).is_file(), "{:?}", over.files);
    let chat = admin::stream_chat(&set, &db, id).await.unwrap();
    assert!(chat.len() == 1 && chat[0].contains(r#""by":"luna:"#) && chat[0].contains(r#""text":"hi \"all\"""#), "{chat:?}");

    admin::stop_stream(&set, &db, id, true, "").await.unwrap();
    assert!(admin::streamed(&db, None).await.unwrap().is_empty());
    let log: Vec<String> = admin::audit(&db, 9).await.unwrap().into_iter().map(|(_, by, what, about, why)| format!("{by}, {what}, {about}, {why}")).collect();
    assert_eq!(log, ["command line, stream.delete, mochi, ", "command line, stream.end, mochi, too loud"]);
}
