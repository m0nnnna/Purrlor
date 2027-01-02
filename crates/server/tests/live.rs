//! Logs, batches, snapshots and badges over the live connection.
#![allow(clippy::unwrap_used)]
mod common;

use common::{Live, Server, channel_create, server, server_with};
use purrlor_protocol::*;
use sqlx::PgPool;

/// Mochi with a Space and a channel, and Luna in it. Both are caught up.
async fn two(server: &Server) -> (Live, Live, Id, Id) {
    let (mochi, luna) = (server.sign_up("mochi").await, server.sign_up("luna").await);
    let (mut first, _) = server.hello(&mochi, &[], 0).await;
    let (space, channel) = first.space().await;
    let (mut second, _) = server.hello(&luna, &[], 0).await;
    second.act(Action::SpaceJoin { space, invite: None, server: None }).await.unwrap();
    let (mochi, _) = server.hello(&mochi, &[], 1).await;
    let (luna, _) = server.hello(&luna, &[], 1).await;
    (mochi, luna, space, channel)
}

fn text(event: &Event) -> String {
    match event.change() {
        Some(Change::MessageNew(message) | Change::MessageEdited(message)) => message.text,
        other => format!("{other:?}"),
    }
}

#[sqlx::test]
async fn an_open_channel_gets_messages_and_a_closed_one_gets_a_badge(db: PgPool) {
    let server = server(db).await;
    let (mut mochi, mut luna, space, channel) = two(&server).await;
    let (id, n) = mochi.say(space, channel, "hello").await;
    let (log, from, to, events, counts) = luna.batch().await;
    assert_eq!((log, from, to, events.len()), (LogId::Space(space), n, n, 0), "left out, and still covered");
    assert_eq!(counts[&channel].unread, 1);

    let (at, joined, messages) = luna.open(space, channel, 0).await;
    assert_eq!((at, joined, messages.len(), messages[0].id), (n, true, 1, id));
    mochi.act(Action::MessageEdit { space, channel, message: id, text: "hello!".into(), secret: None }).await.unwrap();
    let (.., events, _) = luna.batch().await;
    assert_eq!(text(&events[0]), "hello!");
    assert_eq!(luna.act(Action::MessageEdit { space, channel, message: id, text: "bye".into(), secret: None }).await, Err(Code::Forbidden));
    assert_eq!(luna.act(Action::MessageDelete { space, channel, message: id }).await, Err(Code::Forbidden));

    // Reading on one device clears the badge on it and the others.
    let (_, before) = luna.told(Action::Read { space, channel, n }).await;
    assert!(matches!(&before[..], [FromServer::Batch { log: LogId::Account(_), counts, .. }] if counts[&channel].unread == 0 && counts[&channel].read == n), "{before:?}");

    luna.send(FromApp::Close { channel }).await;
    let mine = Action::MessageSend { space, channel, message: Id::new(), text: "mine".into(), reply: None, thread: None, poll: None, files: vec![], secret: None, nsfw: false };
    let (n, before) = luna.told(mine).await;
    assert!(matches!(&before[..], [FromServer::Batch { to, events, counts, .. }] if *to == n && events.is_empty() && counts[&channel].unread == 0), "your own aren't unread: {before:?}");
}

/// An app takes something out of what it has yet to send at `done`. If it hadn't heard of it by then, it would
/// show it as undone for a moment.
#[sqlx::test]
async fn what_someone_did_comes_before_done(db: PgPool) {
    let server = server(db).await;
    let (mut mochi, _, space, channel) = two(&server).await;
    mochi.open(space, channel, 0).await;
    let message = Id::new();
    for action in [
        Action::MessageSend { space, channel, message, text: "purr".into(), reply: None, thread: None, poll: None, files: vec![], secret: None, nsfw: false },
        Action::MessageReact { space, channel, message, what: "🐟".into(), on: true },
        Action::MessageEdit { space, channel, message, text: "purrr".into(), secret: None },
        Action::NotifyLevel { space, channel: None, level: Some(Level::Nothing) },
        Action::MessageDelete { space, channel, message },
    ] {
        let (n, before) = mochi.told(action).await;
        assert!(matches!(&before[..], [FromServer::Batch { to, events, .. }] if *to == n && events.len() == 1), "{before:?}");
    }
}

#[sqlx::test]
async fn sending_twice_is_harmless(db: PgPool) {
    let server = server(db.clone()).await;
    let (mut mochi, mut luna, space, channel) = two(&server).await;
    let message = Id::new();
    let send = |text: &str| Action::MessageSend { space, channel, message, text: text.into(), reply: None, thread: None, poll: None, files: vec![], secret: None, nsfw: false };
    let n = mochi.act(send("once")).await.unwrap();
    assert_eq!(mochi.act(send("once")).await, Ok(n));
    assert_eq!(mochi.act(send("something else")).await, Err(Code::Conflict));
    assert_eq!(luna.act(send("once")).await, Err(Code::Conflict), "someone else's ID");
    mochi.act(Action::MessageDelete { space, channel, message }).await.unwrap();
    assert_eq!(mochi.act(send("once")).await, Ok(n), "a late retry doesn't bring it back");
    assert!(mochi.act(Action::SpaceCreate { space, name: "Cats".into() }).await.is_ok());
    assert_eq!(luna.act(Action::SpaceCreate { space, name: "Cats".into() }).await, Err(Code::Conflict));
    assert!(mochi.act(channel_create(space, channel, "general")).await.is_ok());
    let count: i64 = sqlx::query_scalar("select count(*) from messages").fetch_one(&db).await.unwrap();
    assert_eq!(count, 1);
}

#[sqlx::test]
async fn a_deleted_messages_text_is_gone_everywhere(db: PgPool) {
    let server = server(db.clone()).await;
    let (mut mochi, _luna, space, channel) = two(&server).await;
    let (id, _) = mochi.say(space, channel, "a secret").await;
    mochi.act(Action::MessageEdit { space, channel, message: id, text: "a secret still".into(), secret: None }).await.unwrap();
    mochi.act(Action::MessageDelete { space, channel, message: id }).await.unwrap();
    let left: i64 = sqlx::query_scalar("select (select count(*) from events where position('secret'::bytea in data) > 0) + (select count(*) from messages where text <> '')").fetch_one(&db).await.unwrap();
    assert_eq!(left, 0);
    let (_, _, messages) = mochi.open(space, channel, 0).await;
    assert!(messages[0].deleted && messages[0].text.is_empty());
}

#[sqlx::test]
async fn coming_back_gets_what_was_missed(db: PgPool) {
    let server = server(db.clone()).await;
    let (mochi, luna) = (server.sign_up("mochi").await, server.sign_up("luna").await);
    let (mut first, _) = server.hello(&mochi, &[], 0).await;
    let (space, channel) = first.space().await;
    let log = LogId::Space(space);
    let (mut second, _) = server.hello(&luna, &[], 0).await;
    let here = second.act(Action::SpaceJoin { space, invite: None, server: None }).await.unwrap();
    drop(second);
    let more = Id::new();
    first.say(space, channel, "one").await;
    first.act(channel_create(space, more, "more")).await.unwrap();
    let (_, last) = first.say(space, channel, "two").await;

    let at = |n, epoch| [(log, Position { epoch, n })];
    let (_live, frames) = server.hello(&luna, &at(here, 1), 1).await;
    let FromServer::Snapshot { at: Position { n, .. }, state: Snapshot::Space { channels, counts, .. }, .. } = &frames[1] else { panic!("{frames:?}") };
    assert_eq!((*n, channels.len()), (last, 2), "all of it, as there is a new channel");
    assert_eq!((counts[&channel].unread, counts[&more].unread), (2, 0));
    let (_, last) = first.say(space, channel, "three").await;
    let (_live, frames) = server.hello(&luna, &at(last - 2, 1), 1).await;
    let FromServer::Batch { from, to, events, counts, .. } = &frames[1] else { panic!("{frames:?}") };
    assert_eq!((*from, *to, events.len(), counts[&channel].unread), (last - 1, last, 0, 3), "messages only as a badge");

    let (_live, frames) = server.hello(&luna, &at(last, 1), 1).await;
    assert!(matches!(&frames[1], FromServer::Batch { from, to, events, .. } if (*from, *to) == (last + 1, last) && events.is_empty()), "nothing missed");
    for (n, epoch, why) in [(last + 1, 1, "ahead of the server"), (last, 2, "another epoch")] {
        let (_live, frames) = server.hello(&luna, &at(n, epoch), 1).await;
        assert!(matches!(&frames[1], FromServer::Snapshot { at, .. } if at.n == last), "{why}");
    }

    // A month later the events are gone and the messages aren't.
    sqlx::query("update events set at = 0 where n < $1").bind(last).execute(&db).await.unwrap();
    server.app.tidy().await.unwrap();
    let (_live, frames) = server.hello(&luna, &at(here, 1), 1).await;
    assert!(matches!(&frames[1], FromServer::Snapshot { state: Snapshot::Space { channels, .. }, .. } if channels.len() == 2));
    let (mut live, frames) = server.hello(&luna, &at(last - 1, 1), 1).await;
    assert!(matches!(&frames[1], FromServer::Batch { .. }), "what is kept still joins up");
    assert_eq!(live.open(space, channel, 0).await.2.len(), 3);

    purrlor_server::restored(&db).await.unwrap();
    let (_live, frames) = server.hello(&luna, &at(last, 1), 1).await;
    assert!(matches!(&frames[1], FromServer::Snapshot { at, .. } if at.epoch == 2));
}

#[sqlx::test]
async fn long_channels_come_in_pages(db: PgPool) {
    let server = server(db).await;
    let (mut mochi, mut luna, space, channel) = two(&server).await;
    let mut numbers = Vec::new();
    for n in 0..260 {
        numbers.push(mochi.say(space, channel, &n.to_string()).await.1);
    }
    let (at, joined, newest) = luna.open(space, channel, 0).await;
    assert_eq!((at, joined, newest.len()), (numbers[259], false, 50));
    let (_, joined, some) = luna.open(space, channel, numbers[100]).await;
    assert_eq!((joined, some.len()), (true, 159));

    let mut all: Vec<i64> = newest.iter().map(|message| message.n).collect();
    loop {
        let FromServer::History { start, messages, .. } = luna.ask(|id| FromApp::History { id, space, channel, before: all[0], after: None, around: None }).await else { panic!() };
        all.splice(0..0, messages.iter().map(|message| message.n));
        if start {
            break;
        }
    }
    assert_eq!(all, numbers, "every one, once, in order");
}

#[sqlx::test]
async fn frames_stay_under_the_limit(db: PgPool) {
    let server = server(db).await;
    let (mut mochi, mut luna, space, channel) = two(&server).await;
    luna.open(space, channel, 0).await;
    // The longest message there can be, in letters that take four bytes.
    let long = "🐈".repeat(MAX_TEXT);
    assert_eq!(mochi.act(Action::MessageSend { space, channel, message: Id::new(), text: format!("{long}!"), reply: None, thread: None, poll: None, files: vec![], secret: None, nsfw: false }).await, Err(Code::TooLarge));
    for _ in 0..60 {
        mochi.say(space, channel, &long).await;
    }
    let (mut got, mut next) = (0, None);
    while got < 60 {
        let (_, from, to, events, _) = luna.batch().await;
        assert!(next.is_none_or(|next| next == from), "no hole");
        (got, next) = (got + events.len(), Some(to + 1));
    }
    let (_, joined, messages) = luna.open(space, channel, 0).await;
    assert!(!joined && (10..50).contains(&messages.len()), "{}", messages.len());
    let FromServer::History { start, messages, .. } = luna.ask(|id| FromApp::History { id, space, channel, before: messages[0].n, after: None, around: None }).await else { panic!() };
    assert!(!start && messages.len() >= 10);
}

#[sqlx::test]
async fn leaving_ends_what_you_see(db: PgPool) {
    let server = server(db).await;
    let (mut mochi, mut luna, space, channel) = two(&server).await;
    luna.open(space, channel, 0).await;
    let (_, before) = luna.told(Action::SpaceLeave { space }).await;
    assert!(before.contains(&FromServer::Gone { log: LogId::Space(space) }), "{before:?}");
    mochi.say(space, channel, "about luna").await;
    luna.quiet().await;
    let denied = luna.ask(|id| FromApp::Open { id, space, channel, have: 0 }).await;
    assert!(matches!(denied, FromServer::Error { failure, .. } if failure.code == Code::NotFound));
    for action in [Action::Read { space, channel, n: 1 }, Action::MessageSend { space, channel, message: Id::new(), text: "hi".into(), reply: None, thread: None, poll: None, files: vec![], secret: None, nsfw: false }] {
        assert_eq!(luna.act(action).await, Err(Code::NotFound));
    }
    assert_eq!(mochi.act(Action::SpaceLeave { space }).await, Err(Code::Conflict), "an owner can't walk out");

    // Back again, with what was said meanwhile not unread.
    let (_, before) = luna.told(Action::SpaceJoin { space, invite: None, server: None }).await;
    let counts = before.iter().find_map(|frame| if let FromServer::Snapshot { state: Snapshot::Space { counts, .. }, .. } = frame { Some(counts) } else { None });
    assert_eq!(counts.unwrap()[&channel].unread, 0);
    mochi.say(space, channel, "welcome back").await;
    loop {
        if let FromServer::Batch { counts, .. } = luna.next().await && let Some(counts) = counts.get(&channel) {
            assert_eq!(counts.unread, 1);
            break;
        }
    }
}

#[sqlx::test]
async fn many_at_once_make_no_holes(db: PgPool) {
    let server = server(db).await;
    let (_mochi, mut luna, space, channel) = two(&server).await;
    luna.open(space, channel, 0).await;
    let mut tasks = Vec::new();
    for writer in 0..8 {
        let token = server.sign_up(&format!("cat{writer}")).await;
        let (mut live, _) = server.hello(&token, &[], 0).await;
        tasks.push(tokio::spawn(async move {
            live.act(Action::SpaceJoin { space, invite: None, server: None }).await.unwrap();
            for n in 0..25 {
                live.say(space, channel, &n.to_string()).await;
            }
        }));
    }
    let (mut messages, mut next) = (0, None);
    while messages < 200 {
        let (log, from, to, events, _) = luna.batch().await;
        assert_eq!(log, LogId::Space(space));
        assert!(next.is_none_or(|next| next == from), "{next:?} {from}");
        assert!(events.is_sorted_by_key(|event| event.n));
        messages += events.iter().filter(|event| event.kind == "message.new").count();
        next = Some(to + 1);
    }
    for task in tasks {
        task.await.unwrap();
    }
}

#[sqlx::test]
async fn too_much_too_fast_waits(db: PgPool) {
    let server = server_with(db, |config| config.limits = Default::default()).await;
    let token = server.sign_up("mochi").await;
    let (mut mochi, _) = server.hello(&token, &[], 0).await;
    let (space, channel) = mochi.space().await;
    for _ in 0..5 {
        mochi.say(space, channel, "hi").await;
    }
    let action = Action::MessageSend { space, channel, message: Id::new(), text: "hi".into(), reply: None, thread: None, poll: None, files: vec![], secret: None, nsfw: false };
    let answer = mochi.ask(|id| FromApp::Do { id, action }).await;
    assert!(matches!(answer, FromServer::Error { failure: Failure { code: Code::SlowDown, wait: Some(1..=1000), .. }, .. }), "{answer:?}");
}

#[sqlx::test]
async fn odd_visitors_are_handled(db: PgPool) {
    use futures_util::SinkExt;
    let mut server = server(db).await;
    let token = server.sign_up("mochi").await;
    let ends_with = async |frame: FromApp| {
        let mut live = server.live().await;
        live.send(frame).await;
        let FromServer::Error { id: None, failure } = live.next().await else { panic!() };
        assert_eq!(live.maybe().await, None);
        failure.code
    };
    let hello = |protocol, token: Option<&str>| FromApp::Hello { protocol, app: "test".into(), token: token.map(Into::into), features: vec![], logs: Default::default() };
    assert_eq!(ends_with(hello(99, Some(&token))).await, Code::TooOld);
    assert_eq!(ends_with(hello(1, None)).await, Code::SignedOut);
    assert_eq!(ends_with(hello(1, Some("nonsense"))).await, Code::SignedOut);
    assert_eq!(ends_with(FromApp::Close { channel: Id::new() }).await, Code::BadRequest);

    let (mut live, _) = server.hello(&token, &[], 0).await;
    live.socket.send(tokio_tungstenite::tungstenite::Message::binary(b"rubbish".to_vec())).await.unwrap();
    live.space().await;

    // A closing server says so.
    server.close();
    loop {
        if matches!(live.next().await, FromServer::Going { .. }) {
            break;
        }
    }
    assert_eq!(live.maybe().await, None);
}

#[sqlx::test]
async fn one_account_has_so_many_connections(db: PgPool) {
    let server = server(db).await;
    let (token, other) = (server.sign_up("mochi").await, server.sign_up("luna").await);
    let mut all = Vec::new();
    for _ in 0..100 {
        all.push(server.hello(&token, &[], 0).await.0);
    }
    let mut more = server.live().await;
    more.send(FromApp::Hello { protocol: 1, app: "test".into(), token: Some(token.clone()), features: vec![], logs: Default::default() }).await;
    let FromServer::Error { id: None, failure } = more.next().await else { panic!() };
    assert!(failure.code == Code::SlowDown && failure.wait.is_some(), "{failure:?}");
    server.hello(&other, &[], 0).await;
    // One that ends makes room.
    all.pop();
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    server.hello(&token, &[], 0).await;
}

/// Two small frames in a row were held back for 40 ms by the network code's own saving up.
#[sqlx::test]
async fn small_frames_leave_at_once(db: PgPool) {
    let server = server(db).await;
    let (mut mochi, _luna, space, channel) = two(&server).await;
    // A new connection is quick at first either way.
    for _ in 0..60 {
        mochi.say(space, channel, "hello").await;
    }
    let mut took = Vec::new();
    for _ in 0..21 {
        let start = std::time::Instant::now();
        mochi.say(space, channel, "hello").await;
        took.push(start.elapsed().as_millis());
    }
    took.sort();
    assert!(took[10] < 25, "{took:?}");
}
