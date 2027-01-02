//! Who is there, who is writing and how far others have read.
#![allow(clippy::unwrap_used)]
mod common;

use common::{eyes::{Eyes, status}, *};
use purrlor_protocol::*;
use sqlx::PgPool;

#[sqlx::test]
async fn people_come_and_go(db: PgPool) {
    let server = server(db).await;
    let (one, two, other) = (server.sign_up("mochi").await, server.sign_up("tofu").await, server.sign_up("luna").await);
    let mochi = format!("@mochi:{}", server.config.domain);
    let (mut first, _) = server.hello(&one, &[], 0).await;
    let (space, _) = first.space().await;
    let (mut tofu, _) = server.hello(&two, &[], 0).await;
    tofu.act(Action::SpaceJoin { space, invite: None, server: None }).await.unwrap();
    // Someone who doesn't share a Space with them hears nothing.
    let mut luna = Eyes::new(&server, &other).await;
    let mut tofu = Eyes::new(&server, &two).await;
    tofu.sees(&mochi, Presence::Online).await;

    first.act(status(Presence::Away, "  Napping   a lot ")).await.unwrap();
    tofu.until("the words", |eyes| eyes.people.get(&mochi).is_some_and(|here| here.state == Presence::Away && here.text == "Napping a lot")).await;
    // Invisible is like not being there, to everyone but oneself.
    first.act(status(Presence::Offline, "Hiding")).await.unwrap();
    tofu.sees(&mochi, Presence::Offline).await;
    assert_eq!(tofu.people[&mochi].text, "");
    let mut mine = Eyes::new(&server, &one).await;
    assert_eq!(mine.me.as_ref().map(|status| (status.state, status.text.as_str())), Some((Presence::Offline, "Hiding")));
    // It is remembered, and one's other devices hear of it.
    first.act(status(Presence::Online, "")).await.unwrap();
    mine.until("their own", |eyes| eyes.me.as_ref().is_some_and(|status| status.state == Presence::Online)).await;
    tofu.sees(&mochi, Presence::Online).await;
    // A page that is loaded again isn't leaving.
    drop((first, mine));
    let (again, _) = server.hello(&one, &[], 1).await;
    tofu.wait().await;
    assert_eq!(tofu.state(&mochi), Presence::Online);
    drop(again);
    tofu.sees(&mochi, Presence::Offline).await;
    luna.wait().await;
    assert_eq!(luna.state(&mochi), Presence::Offline);
    assert!(!luna.people.contains_key(&mochi));
    for bad in ["x".repeat(MAX_STATUS + 1), "a\u{7}b".into()] {
        assert_eq!(tofu.live.act(status(Presence::Online, &bad)).await, Err(Code::BadRequest));
    }
}

#[sqlx::test]
async fn writing_and_reading(db: PgPool) {
    let server = server(db).await;
    let (one, two) = (server.sign_up("mochi").await, server.sign_up("tofu").await);
    let mochi = format!("@mochi:{}", server.config.domain);
    let (mut first, _) = server.hello(&one, &[], 0).await;
    let (space, channel) = first.space().await;
    let (mut live, _) = server.hello(&two, &[], 0).await;
    live.act(Action::SpaceJoin { space, invite: None, server: None }).await.unwrap();
    let (_, n) = live.say(space, channel, "hello").await;
    let mut tofu = Eyes::new(&server, &two).await;
    // Only where one looks.
    first.send(FromApp::Typing { space, channel, on: true }).await;
    tofu.wait().await;
    assert!(tofu.typing.is_empty());
    tofu.open(space, channel).await;
    first.act(Action::StatusSet { status: Status { typing: "purring".into(), ..Status::default() } }).await.unwrap();
    first.send(FromApp::Typing { space, channel, on: true }).await;
    tofu.until("writing", |eyes| !eyes.typing.is_empty()).await;
    assert_eq!(tofu.typing, [(mochi.clone(), "purring".to_owned(), true)]);
    first.act(Action::Read { space, channel, n }).await.unwrap();
    tofu.until("reading", |eyes| eyes.reads.get(&mochi) == Some(&n)).await;
    // Also for who looks later.
    let mut later = Eyes::new(&server, &two).await;
    later.open(space, channel).await;
    assert_eq!(later.reads.get(&mochi), Some(&n));

    // Not with receipts off, nor for whoever is invisible.
    let (_, n) = live.say(space, channel, "and again").await;
    first.act(Action::StatusSet { status: Status { receipts: false, ..Status::default() } }).await.unwrap();
    first.act(Action::Read { space, channel, n }).await.unwrap();
    first.act(status(Presence::Offline, "")).await.unwrap();
    first.send(FromApp::Typing { space, channel, on: true }).await;
    tofu.typing.clear();
    tofu.wait().await;
    assert!(tofu.typing.is_empty() && tofu.reads.get(&mochi) != Some(&n));
    later.open(space, channel).await;
    assert_eq!(later.reads.get(&mochi), None);

    // Nor between two of whom one blocked the other.
    first.act(status(Presence::Online, "")).await.unwrap();
    tofu.sees(&mochi, Presence::Online).await;
    let blocked = sqlx::query_scalar("select id from accounts where name = 'tofu'").fetch_one(&server.db).await.map(Id).unwrap();
    first.act(Action::PersonBlock { account: blocked, blocked: true }).await.unwrap();
    tofu.sees(&mochi, Presence::Offline).await;
    first.send(FromApp::Typing { space, channel, on: true }).await;
    tofu.wait().await;
    assert!(tofu.typing.is_empty());
}

/// In a large Space one is told of those who have read the furthest, and then of whoever reads on.
#[sqlx::test]
async fn reading_in_a_crowd(db: PgPool) {
    let server = server(db).await;
    let (one, two) = (server.sign_up("mochi").await, server.sign_up("tofu").await);
    let mochi = format!("@mochi:{}", server.config.domain);
    let (mut first, _) = server.hello(&one, &[], 0).await;
    let (space, channel) = first.space().await;
    let (mut live, _) = server.hello(&two, &[], 0).await;
    live.act(Action::SpaceJoin { space, invite: None, server: None }).await.expect("in");
    let crowd = std::env::var("CROWD").map_or(300, |crowd| crowd.parse::<i32>().expect("a number"));
    sqlx::query("insert into accounts (id, name, password) select gen_random_uuid(), 'kitten' || at, '' from generate_series(1, $1) at").bind(crowd).execute(&server.db).await.expect("kittens");
    sqlx::query("insert into members (space, account, since) select $1, id, 0 from accounts where name like 'kitten%'").bind(space.0).execute(&server.db).await.expect("in");
    sqlx::query("insert into read_markers (account, channel, n) select id, $1, -substr(name, 7)::int from accounts where name like 'kitten%'").bind(channel.0).execute(&server.db).await.expect("marks");
    sqlx::query("analyze").execute(&server.db).await.expect("counted");
    let (_, n) = live.say(space, channel, "hello").await;

    let mut tofu = Eyes::new(&server, &two).await;
    let start = std::time::Instant::now();
    tofu.open(space, channel).await;
    eprintln!("opened with {crowd} in {:?}", start.elapsed());
    assert_eq!((tofu.reads.len(), tofu.reads.values().min()), (200, Some(&-200)));
    first.act(Action::Read { space, channel, n }).await.expect("read");
    tofu.until("reading", |eyes| eyes.reads.get(&mochi) == Some(&n)).await;
    // Nothing comes of a channel that isn't open any more.
    tofu.live.send(FromApp::Close { channel }).await;
    let (_, n) = live.say(space, channel, "and again").await;
    first.act(Action::Read { space, channel, n }).await.expect("read");
    tofu.wait().await;
    assert_ne!(tofu.reads.get(&mochi), Some(&n));
}
