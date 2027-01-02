//! A server to test against, and what an app shows of a Space.
#![allow(dead_code, clippy::unwrap_used)]
use std::{sync::{Arc, Mutex, atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed}}, time::Duration};

use purrlor_core::{Badge, Client, Options, Place, Store, protocol::*};
use purrlor_server::{App, Config, Limits};
use rand::random_range;
use sqlx::PgPool;
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::{TcpListener, TcpStream, tcp::{OwnedReadHalf, OwnedWriteHalf}}, sync::oneshot, task::JoinHandle, time::{Instant, sleep}};

pub struct Server {
    pub address: String,
    pub stop: Option<oneshot::Sender<()>>,
    pub done: JoinHandle<()>,
}

pub async fn serve(db: &PgPool) -> Server {
    serve_with(db, |_| {}).await
}

pub async fn serve_with(db: &PgPool, change: impl FnOnce(&mut Config)) -> Server {
    let mut config = Config {
        calls_on: true,
        previews_on: true,
        streams_on: true,
        domain: "purr.example".into(),
        origin: "http://localhost:8080".parse().unwrap(),
        sign_up: true,
        behind_proxy: false,
        secret: [7; 32],
        limits: Limits { actions: (1e6, 1e6), messages: (1e6, 1e6), posts: (1e6, 1e6), comments: (1e6, 1e6), stories: (1e6, 1e6), reads: (1e6, 1e6), ..Limits::default() }, web: None, terms: None, old: None, old_name: None, old_app: false, proxy: None, proxy_names: false, voice: None, streams: None,
        // Nothing here uploads anything.
        media: std::env::temp_dir().join("purrlor-core-tests"),
    };
    change(&mut config);
    let app = App::new(config, db.clone()).await.unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let (stop, stopped) = oneshot::channel::<()>();
    let done = tokio::spawn(async { app.serve(listener, async { drop(stopped.await) }).await.unwrap() });
    Server { address, stop: Some(stop), done }
}

/// Asks the server for something over HTTP, as the apps do about accounts.
pub async fn call(server: &Server, method: &str, path: &str, token: &str, body: serde_json::Value) -> serde_json::Value {
    let request = reqwest::Client::new().request(method.parse().unwrap(), format!("http://{}/api/v1/{path}", server.address)).bearer_auth(token).json(&body);
    let answer = request.send().await.unwrap();
    assert!(answer.status().is_success(), "{path}: {}", answer.text().await.unwrap());
    answer.json().await.unwrap_or_default()
}

/// Makes an account and gives its token.
pub async fn sign_up(server: &Server, name: &str) -> String {
    let made = call(server, "POST", "auth/sign-up", "", serde_json::json!({ "name": name, "password": "correct horse", "app": "test" })).await;
    made["session"].as_str().unwrap().to_owned()
}

/// Another session of an account.
pub async fn sign_in(server: &Server, name: &str) -> String {
    let made = call(server, "POST", "auth/login", "", serde_json::json!({ "name": name, "password": "correct horse", "app": "test" })).await;
    made["session"].as_str().unwrap().to_owned()
}

/// A line to the server that breaks after a random number of bytes, wherever that is.
pub struct Line {
    pub address: String,
    pub to: Mutex<String>,
    pub breaks: AtomicBool,
    pub cuts: AtomicUsize,
    /// Cuts after the server had started answering.
    pub late: AtomicUsize,
}

impl Line {
    pub async fn new(to: &str) -> Arc<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let line = Arc::new(Self { address, to: Mutex::new(to.into()), breaks: AtomicBool::new(true), cuts: AtomicUsize::new(0), late: AtomicUsize::new(0) });
        let this = line.clone();
        tokio::spawn(async move {
            while let Ok((app, _)) = listener.accept().await {
                tokio::spawn(this.clone().carry(app));
            }
        });
        line
    }

    async fn carry(self: Arc<Self>, app: TcpStream) {
        let to = self.to.lock().unwrap().clone();
        let Ok(server) = TcpStream::connect(to).await else { return };
        let ((app_in, app_out), (server_in, server_out)) = (app.into_split(), server.into_split());
        // Each way has its own budget. The first few hundred bytes are only the handshake.
        let (mut up, mut down) = (random_range(0..4000), random_range(0..12000));
        let before = down;
        let cut = tokio::select! {
            cut = self.copy(app_in, server_out, &mut up) => cut,
            cut = self.copy(server_in, app_out, &mut down) => cut,
        };
        if cut {
            self.cuts.fetch_add(1, Relaxed);
            if before - down > 300 {
                self.late.fetch_add(1, Relaxed);
            }
        }
    }

    /// True if we broke it, false if someone hung up.
    async fn copy(&self, mut from: OwnedReadHalf, mut to: OwnedWriteHalf, left: &mut usize) -> bool {
        let mut buffer = [0; 1500];
        loop {
            let Ok(got @ 1..) = from.read(&mut buffer).await else { return false };
            let breaks = self.breaks.load(Relaxed);
            let pass = if breaks { got.min(*left) } else { got };
            if to.write_all(&buffer[..pass]).await.is_err() {
                return false;
            }
            if breaks {
                *left -= pass;
                if pass < got {
                    return true;
                }
            }
        }
    }
}

/// An app that knows nothing yet, once it has this Space.
pub async fn fresh(server: &Server, token: &str, space: Id) -> Client {
    let client = Client::start(Store::in_memory().unwrap(), Options::new(format!("ws://{}/api/v1/live", server.address), token, "fresh"));
    let start = Instant::now();
    while client.place(space).unwrap().is_none() {
        assert!(start.elapsed() < Duration::from_secs(10), "no Space");
        sleep(Duration::from_millis(5)).await;
    }
    client
}

/// Everything an app shows of a Space but its messages.
pub fn view(client: &Client, space: Id) -> (Option<Place>, Vec<Badge>) {
    (client.place(space).unwrap(), client.channels(space).unwrap())
}
