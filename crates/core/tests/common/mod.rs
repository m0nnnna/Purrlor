//! A server to test against, and what an app shows of a Space.
#![allow(dead_code, clippy::unwrap_used)]
use std::time::Duration;

use purrlor_core::{Badge, Client, Options, Place, Store, protocol::*};
use purrlor_server::{App, Config, Limits};
use sqlx::PgPool;
use tokio::{net::TcpListener, sync::oneshot, task::JoinHandle, time::{Instant, sleep}};

pub struct Server {
    pub address: String,
    pub stop: Option<oneshot::Sender<()>>,
    pub done: JoinHandle<()>,
}

pub async fn serve(db: &PgPool) -> Server {
    let config = Config {
        domain: "purr.example".into(),
        origin: "http://localhost:8080".parse().unwrap(),
        sign_up: true,
        behind_proxy: false,
        secret: [7; 32],
        limits: Limits { actions: (1e6, 1e6), messages: (1e6, 1e6), reads: (1e6, 1e6), ..Limits::default() }, web: None, voice: None,
        // Nothing here uploads anything.
        media: std::env::temp_dir().join("purrlor-core-tests"),
    };
    let app = App::new(config, db.clone()).await.unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let (stop, stopped) = oneshot::channel::<()>();
    let done = tokio::spawn(async { app.serve(listener, async { drop(stopped.await) }).await.unwrap() });
    Server { address, stop: Some(stop), done }
}

/// Makes an account and gives its token.
pub async fn sign_up(server: &Server, name: &str) -> String {
    let body = serde_json::json!({ "name": name, "password": "correct horse", "app": "test" });
    let made = reqwest::Client::new().post(format!("http://{}/api/v1/auth/sign-up", server.address)).json(&body).send().await.unwrap();
    made.json::<serde_json::Value>().await.unwrap()["session"].as_str().unwrap().to_owned()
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
