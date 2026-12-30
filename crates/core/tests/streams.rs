//! A stream's chat on two devices, while the network keeps breaking.
#![allow(clippy::unwrap_used)]
mod common;

use std::{sync::atomic::Ordering::Relaxed, time::Duration};

use common::{Line as Wire, serve_with, sign_up};
use purrlor_core::{Client, Options, Store, protocol::*};
use purrlor_server::Mediamtx;
use sqlx::PgPool;
use tokio::time::{Instant, sleep};

fn start(address: &str, token: &str) -> Client {
    let mut options = Options::new(format!("ws://{address}/api/v1/live"), token, "test");
    options.wait = (Duration::from_millis(2), Duration::from_millis(20));
    Client::start(Store::in_memory().unwrap(), options)
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(20), "waited for {what}");
        sleep(Duration::from_millis(5)).await;
    }
}

/// Says it until the server has it. That is safe, since the line keeps its ID.
async fn say(client: &Client, stream: Id, text: String) -> Id {
    let line = Id::new();
    loop {
        match client.act_now(Action::StreamSay { stream, line, text: text.clone() }).await {
            Ok(()) => return line,
            Err(Code::HomeOffline) => sleep(Duration::from_millis(10)).await,
            Err(code) => panic!("{code:?}"),
        }
    }
}

#[sqlx::test]
async fn a_bad_network_loses_nothing_of_a_chat(db: PgPool) {
    const LINES: usize = 150;
    let folder = tempfile::tempdir().unwrap();
    let server = serve_with(&db, |config| {
        // Nobody is there: the stream is only in the database, and waits for its streamer for long enough.
        let mut set = Mediamtx::new("rtmp://purr.example/live".into(), "http://127.0.0.1:9".parse().unwrap(), "0123456789abcdefghijklmnopqrstuvwxyz".into(), folder.path().into());
        set.patience = Duration::from_secs(600);
        config.streams = Some(set);
    }).await;
    let tokens = [sign_up(&server, "mochi").await, sign_up(&server, "luna").await];
    let wires = [Wire::new(&server.address).await, Wire::new(&server.address).await];
    let [mochi, luna] = [0, 1].map(|at| start(&wires[at].address, &tokens[at]));
    until("the accounts", || [&mochi, &luna].iter().all(|cat| cat.account().unwrap().is_some())).await;
    let stream = Id::new();
    sqlx::query("insert into streams (id, account, title, at, source) values ($1, $2, 'Naps', 0, 'x')").bind(stream.0).bind(mochi.account().unwrap().unwrap().id.0).execute(&db).await.unwrap();
    until("the streams", || luna.streams()).await;
    let page = loop {
        if let Ok(Answer::Stream(page)) = luna.get(Query::Stream { stream }).await { break page }
        sleep(Duration::from_millis(10)).await;
    };
    luna.enter(Some(&page));
    assert_eq!(luna.room().unwrap().title, "Naps");
    let mut gone = Vec::new();
    for at in 0..LINES {
        let line = say(&mochi, stream, at.to_string()).await;
        if at % 10 == 0 {
            while mochi.act_now(Action::StreamUnsay { stream, line }).await.is_err() {
                sleep(Duration::from_millis(10)).await;
            }
            gone.push(at);
        }
    }
    let cuts = wires.iter().map(|wire| wire.cuts.load(Relaxed)).sum::<usize>();
    assert!(cuts > 5, "only {cuts} cuts");
    wires.iter().for_each(|wire| wire.breaks.store(false, Relaxed));
    let wanted: Vec<String> = (0..LINES).filter(|at| !gone.contains(at)).map(|at| at.to_string()).collect();
    until("every line", || luna.room().unwrap().lines.iter().filter(|line| !line.deleted).map(|line| line.text.clone()).collect::<Vec<_>>() == wanted).await;
    // The same as someone who only comes now, who has to ask for the older ones.
    let Ok(Answer::Stream(page)) = mochi.get(Query::Stream { stream }).await else { panic!() };
    mochi.enter(Some(&page));
    assert!(mochi.room().unwrap().more);
    mochi.older_lines().await.unwrap();
    let (theirs, ours) = (mochi.room().unwrap(), luna.room().unwrap());
    assert_eq!((theirs.lines, theirs.more, theirs.at), (ours.lines, false, ours.at));
    // It is over, and then gone.
    mochi.act_now(Action::StreamEnd { stream }).await.unwrap();
    until("the end", || !luna.room().unwrap().now.live).await;
    assert_eq!(mochi.act_now(Action::StreamSay { stream, line: Id::new(), text: "late".into() }).await, Err(Code::Conflict));
    assert_eq!(mochi.unsent().unwrap(), 0, "nothing waits to be said later");
    luna.enter(None);
    assert!(luna.room().is_none());
}
