//! A server of a test's own, on a database of its own.
#![allow(dead_code, clippy::unwrap_used)]
pub mod eyes;
pub mod peers;
pub mod proxy;

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use purrlor_protocol::*;
use purrlor_server::{App, Config, Limits};
use reqwest::{Client, Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::{net::{TcpListener, TcpStream}, sync::oneshot, time::timeout};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite};

pub const PASSWORD: &str = "correct horse";

pub struct Server {
    pub address: String,
    pub db: PgPool,
    pub app: App,
    pub http: Client,
    pub config: Config,
    stop: Option<oneshot::Sender<()>>,
    pub media: tempfile::TempDir,
}

pub async fn server(db: PgPool) -> Server {
    server_with(db, |_| {}).await
}

pub async fn server_with(db: PgPool, change: impl FnOnce(&mut Config)) -> Server {
    let media = tempfile::tempdir().unwrap();
    let mut config = config(&media);
    change(&mut config);
    begin(db, config, media, TcpListener::bind("127.0.0.1:0").await.unwrap()).await
}

pub fn config(media: &tempfile::TempDir) -> Config {
    Config {
        domain: "purr.example".into(),
        origin: "http://localhost:8080".parse().unwrap(),
        sign_up: true,
        behind_proxy: true,
        secret: [7; 32],
        limits: Limits { actions: (1e6, 1e6), messages: (1e6, 1e6), posts: (1e6, 1e6), comments: (1e6, 1e6), stories: (1e6, 1e6), reads: (1e6, 1e6), uploads: (1e9, 1e12), searches: (1e6, 1e6), dms: (1e6, 1e6), claims: (1e6, 1e6), embeds: (1e6, 1e6), public_pages: (1e6, 1e6), public_files: (1e6, 1e6), ..Limits::default() }, web: None, terms: None, old: None, old_name: None, old_app: false, proxy: None, proxy_names: false, voice: None, streams: None, calls_on: true, streams_on: true, previews_on: true,
        media: media.path().into(),
    }
}

/// A server that knows its own address, as others have to reach it there.
pub async fn server_called(db: PgPool, domain: &str, secret: u8, change: impl FnOnce(&mut Config)) -> Server {
    let (media, listener) = (tempfile::tempdir().unwrap(), TcpListener::bind("127.0.0.1:0").await.unwrap());
    let mut config = config(&media);
    config.domain = domain.into();
    config.origin = format!("http://localhost:{}", listener.local_addr().unwrap().port()).parse().unwrap();
    config.secret = [secret; 32];
    change(&mut config);
    begin(db, config, media, listener).await
}

async fn begin(db: PgPool, config: Config, media: tempfile::TempDir, listener: TcpListener) -> Server {
    // `TEST_LOG=1` shows what a failing test's servers had to say.
    if std::env::var_os("TEST_LOG").is_some() {
        let _ = tracing_subscriber::fmt().with_max_level(tracing::Level::DEBUG).with_test_writer().try_init();
    }
    db.set_connect_options(purrlor_server::connection((*db.connect_options()).clone()));
    let app = App::new(config.clone(), db.clone()).await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let (stop, stopped) = oneshot::channel();
    tokio::spawn(app.clone().serve(listener, async { drop(stopped.await) }));
    Server { address, db, app, http: Client::new(), stop: Some(stop), media, config }
}

impl Server {
    pub fn close(&mut self) {
        let _ = self.stop.take().unwrap().send(());
    }

    /// Starts again at the same address, after `close`.
    pub async fn again(self) -> Server {
        for _ in 0..200 {
            if let Ok(listener) = TcpListener::bind(&self.address).await {
                return begin(self.db, self.config, self.media, listener).await;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("{} is still in use", self.address);
    }

    pub async fn call(&self, method: Method, path: &str, token: &str, body: Value) -> (StatusCode, Value) {
        let mut request = self.http.request(method, format!("http://{}/api/v1/auth/{path}", self.address));
        if !token.is_empty() {
            request = request.bearer_auth(token);
        }
        if !body.is_null() {
            request = request.json(&body);
        }
        let answer = request.send().await.unwrap();
        (answer.status(), answer.json().await.unwrap_or(Value::Null))
    }

    pub async fn post(&self, path: &str, token: &str, body: Value) -> (StatusCode, Value) {
        self.call(Method::POST, path, token, body).await
    }

    /// Posts something that should work.
    pub async fn ok(&self, path: &str, token: &str, body: Value) -> Value {
        let (status, answer) = self.post(path, token, body).await;
        assert!(status.is_success(), "{path}: {status} {answer}");
        answer
    }

    /// Makes an account and gives its token.
    pub async fn sign_up(&self, name: &str) -> String {
        let made = self.ok("sign-up", "", json!({ "name": name, "password": PASSWORD, "app": "test" })).await;
        made["session"].as_str().unwrap().into()
    }

    pub async fn login(&self, name: &str, password: &str) -> (StatusCode, Value) {
        self.post("login", "", json!({ "name": name, "password": password, "app": "test" })).await
    }

    pub async fn live(&self) -> Live {
        let (socket, _) = tokio_tungstenite::connect_async(format!("ws://{}/api/v1/live", self.address)).await.unwrap();
        Live { socket, next: 0 }
    }

    /// Connects, says hello and takes everything up to being caught up with `spaces` Spaces.
    pub async fn hello(&self, token: &str, logs: &[(LogId, Position)], spaces: usize) -> (Live, Vec<FromServer>) {
        let mut live = self.live().await;
        live.hello(token, logs).await;
        assert!(matches!(live.next().await, FromServer::Welcome { .. }));
        let mut frames = Vec::new();
        for _ in 0..=spaces {
            frames.push(live.next().await);
        }
        (live, frames)
    }
}

pub fn channel_create(space: Id, channel: Id, name: &str) -> Action {
    Action::ChannelCreate { space, channel, name: name.into(), kind: Kind::Text, parent: None, rules: vec![] }
}

pub struct Live {
    pub socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    next: u64,
}

impl Live {
    /// Over a connection that is already there, with nothing said on it yet.
    pub fn over(socket: WebSocketStream<MaybeTlsStream<TcpStream>>) -> Self {
        Self { socket, next: 0 }
    }

    pub async fn hello(&mut self, token: &str, logs: &[(LogId, Position)]) {
        self.send(FromApp::Hello { protocol: 1, app: "test".into(), token: Some(token.into()), features: vec![], logs: logs.iter().copied().collect() }).await;
    }

    pub async fn send(&mut self, frame: FromApp) {
        self.socket.send(tungstenite::Message::binary(encode(&frame))).await.unwrap();
    }

    /// The next frame, or `None` if the server hung up.
    pub async fn maybe(&mut self) -> Option<FromServer> {
        loop {
            match timeout(Duration::from_secs(10), self.socket.next()).await.expect("a frame in time")? {
                Ok(tungstenite::Message::Binary(bytes)) => return Some(decode(&bytes).unwrap()),
                Ok(tungstenite::Message::Close(_)) | Err(_) => return None,
                Ok(_) => {}
            }
        }
    }

    pub async fn next(&mut self) -> FromServer {
        self.maybe().await.expect("still connected")
    }

    /// Nothing comes for a moment.
    pub async fn quiet(&mut self) {
        if let Ok(frame) = timeout(Duration::from_millis(200), self.next()).await {
            panic!("didn't expect {frame:?}");
        }
    }

    /// The next batch, and that it goes on from the last.
    pub async fn batch(&mut self) -> (LogId, i64, i64, Vec<Event>, std::collections::BTreeMap<Id, Counts>) {
        match self.next().await {
            FromServer::Batch { log, from, to, events, counts, .. } => (log, from, to, events, counts),
            other => panic!("not a batch: {other:?}"),
        }
    }

    /// Sends a request and gives its answer, dropping what comes in between.
    pub async fn ask(&mut self, make: impl FnOnce(u64) -> FromApp) -> FromServer {
        self.next += 1;
        let mine = self.next;
        self.send(make(mine)).await;
        loop {
            let frame = self.next().await;
            match &frame {
                FromServer::Done { id, .. } | FromServer::Got { id, .. } | FromServer::Opened { id, .. } | FromServer::History { id, .. } | FromServer::Error { id: Some(id), .. } if *id == mine => return frame,
                _ => {}
            }
        }
    }

    /// Does something, and gives its number and what came before the answer: what it did, for one.
    pub async fn told(&mut self, action: Action) -> (i64, Vec<FromServer>) {
        self.next += 1;
        let mine = self.next;
        self.send(FromApp::Do { id: mine, action }).await;
        let mut before = Vec::new();
        loop {
            match self.next().await {
                FromServer::Done { id, n, .. } if id == mine => return (n, before),
                FromServer::Error { id: Some(id), failure } if id == mine => panic!("{failure:?}"),
                other => before.push(other),
            }
        }
    }

    /// Does something, and gives its number or why not.
    pub async fn act(&mut self, action: Action) -> Result<i64, Code> {
        match self.ask(|id| FromApp::Do { id, action }).await {
            FromServer::Done { n, .. } => Ok(n),
            FromServer::Error { failure, .. } => Err(failure.code),
            other => panic!("{other:?}"),
        }
    }

    pub async fn get(&mut self, query: Query) -> Result<Answer, Code> {
        match self.ask(|id| FromApp::Get { id, query }).await {
            FromServer::Got { answer, .. } => Ok(answer),
            FromServer::Error { failure, .. } => Err(failure.code),
            other => panic!("{other:?}"),
        }
    }

    /// Makes a public Space with one channel.
    pub async fn space(&mut self) -> (Id, Id) {
        let (space, channel) = (Id::new(), Id::new());
        self.act(Action::SpaceCreate { space, name: "Cats".into() }).await.unwrap();
        self.act(Action::SpaceChange { space, name: None, description: None, public: Some(true), icon: None }).await.unwrap();
        self.act(channel_create(space, channel, "general")).await.unwrap();
        (space, channel)
    }

    pub async fn say(&mut self, space: Id, channel: Id, text: &str) -> (Id, i64) {
        let message = Id::new();
        let n = self.act(Action::MessageSend { space, channel, message, text: text.into(), reply: None, thread: None, poll: None, files: vec![], secret: None, nsfw: false }).await.unwrap();
        (message, n)
    }

    pub async fn open(&mut self, space: Id, channel: Id, have: i64) -> (i64, bool, Vec<Message>) {
        match self.ask(|id| FromApp::Open { id, space, channel, have }).await {
            FromServer::Opened { at, joined, messages, .. } => (at, joined, messages),
            other => panic!("{other:?}"),
        }
    }
}

/// Sends one part of an upload.
pub async fn part(server: &Server, token: &str, query: &str, body: Vec<u8>) -> (StatusCode, Value) {
    let request = server.http.post(format!("http://{}/api/v1/media?{query}", server.address)).bearer_auth(token).body(body);
    let answer = request.send().await.unwrap();
    (answer.status(), answer.json().await.unwrap_or(Value::Null))
}

/// Uploads a small file whole, and gives what the server says it is.
pub async fn upload(server: &Server, token: &str, bytes: &[u8]) -> File {
    let (status, answer) = part(server, token, &format!("upload={}&size={}", Id::new(), bytes.len()), bytes.to_vec()).await;
    assert!(status.is_success(), "{status} {answer}");
    serde_json::from_value(answer).unwrap()
}

/// A picture, different for each shade.
pub fn png(width: u32, height: u32, shade: u8) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    let pixels = image::RgbImage::from_fn(width, height, |x, y| image::Rgb([x as u8, y as u8, shade]));
    pixels.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

impl Live {
    pub async fn attach(&mut self, space: Id, channel: Id, text: &str, files: Vec<File>) -> Result<Id, Code> {
        let message = Id::new();
        self.act(Action::MessageSend { space, channel, message, text: text.into(), reply: None, thread: None, poll: None, files, secret: None, nsfw: false }).await?;
        Ok(message)
    }

    /// The query that opens a file, if this person gets one.
    pub async fn address(&mut self, media: &str) -> Option<String> {
        match self.get(Query::Media { media: vec![media.into()] }).await {
            Ok(Answer::Media { addresses, .. }) => addresses.into_iter().next().map(|address| address.query),
            other => panic!("{other:?}"),
        }
    }
}

impl Server {
    /// Asks for a file, with no session at all.
    pub async fn fetch(&self, media: &str, query: &str) -> reqwest::Response {
        self.http.get(format!("http://{}/media/{media}?{query}", self.address)).send().await.unwrap()
    }

    pub async fn stored(&self) -> i64 {
        sqlx::query_scalar("select count(*) from media").fetch_one(&self.db).await.unwrap()
    }
}

impl Live {
    /// Waits for the embeds the server makes of a message's links, in a channel that is open.
    pub async fn embeds(&mut self, message: Id) -> Vec<Embed> {
        loop {
            let FromServer::Batch { events, .. } = self.next().await else { continue };
            for event in events {
                if let Some(Change::MessageEmbeds { id, embeds }) = event.change()
                    && id == message
                {
                    return embeds;
                }
            }
        }
    }
}
