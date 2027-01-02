//! Servers of other versions. One from the future says more than is known here, and what is known still works. One
//! that speaks no version spoken here is refused, and isn't tried over and over.
#![allow(clippy::unwrap_used)]
mod common;

use std::{
    sync::{Arc, Mutex, atomic::{AtomicU32, Ordering::Relaxed}},
    time::Duration,
};

use axum::{Router, body::Bytes, extract::{State as With, ws::{Message as Frame, WebSocket, WebSocketUpgrade}}, response::IntoResponse, routing::{get, post}};
use ciborium::Value;
use common::{Server, peers::*, server_called};
use data_encoding::BASE64;
use futures_util::StreamExt;
use purrlor_protocol::*;
use purrlor_server::{add_peer, ask_about};
use serde::{Serialize, de::DeserializeOwned};
use sqlx::PgPool;
use tokio::{net::TcpListener, sync::mpsc, time::sleep};
use tokio_tungstenite::{connect_async, tungstenite::{Message as Sent, client::IntoClientRequest}};

const FUTURE: &str = "future.example";

fn value<T: Serialize>(of: &T) -> Value {
    Value::serialized(of).unwrap()
}

fn map(entries: Vec<(&str, Value)>) -> Value {
    Value::Map(entries.into_iter().map(|(key, value)| (Value::Text(key.into()), value)).collect())
}

fn text(text: &str) -> Value {
    Value::Text(text.into())
}

fn field<'a>(of: &'a mut Value, name: &str) -> &'a mut Value {
    of.as_map_mut().unwrap().iter_mut().find(|(key, _)| key.as_text() == Some(name)).map(|(_, value)| value).unwrap()
}

/// With something new in every part of it that has parts with names. A list by names with nothing in it, such as
/// the Spaces in a hello, is left as it is: a new entry there would be a Space.
fn later(of: Value) -> Value {
    match of {
        Value::Array(all) => Value::Array(all.into_iter().map(later).collect()),
        Value::Map(entries) if !entries.is_empty() => {
            let mut entries: Vec<(Value, Value)> = entries.into_iter().map(|(key, value)| (key, later(value))).collect();
            entries.push((text("from_later"), map(vec![("and", Value::Array(vec![true.into()]))])));
            Value::Map(entries)
        }
        other => other,
    }
}

fn bytes_of(value: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    ciborium::into_writer(value, &mut out).unwrap();
    out
}

#[derive(Default)]
struct Heard {
    /// The version it says it speaks on a connection.
    speaks: u32,
    line: Option<mpsc::UnboundedSender<Vec<u8>>>,
    asked: Vec<PeerAsk>,
}

/// A server of the test's own.
struct Other {
    key: Forger,
    heard: Mutex<Heard>,
    connections: AtomicU32,
    /// What it answers an action with.
    done: Mutex<Option<Value>>,
    /// Where purr.example is, so that it can knock there.
    purr: Mutex<String>,
    knocks: std::sync::atomic::AtomicBool,
}

async fn line(With(other): With<Arc<Other>>, socket: WebSocketUpgrade) -> impl IntoResponse {
    socket.on_upgrade(async move |mut socket: WebSocket| {
        let Some(Ok(Frame::Binary(hello))) = socket.recv().await else { return };
        assert!(matches!(decode::<FromPeer>(&hello), Ok(FromPeer::Hello { protocol: PEER_PROTOCOL, .. })));
        other.connections.fetch_add(1, Relaxed);
        let (to, mut frames) = mpsc::unbounded_channel::<Vec<u8>>();
        let speaks = {
            let mut heard = other.heard.lock().unwrap();
            heard.line = Some(to);
            heard.speaks
        };
        let welcome = later(value(&ToPeer::Welcome { protocol: speaks, time: 0, everyone: false, calls: None }));
        let _ = socket.send(Frame::Binary(bytes_of(&welcome).into())).await;
        if other.knocks.load(Relaxed) {
            // As a server does that hasn't got its own connection: it tries again when the other one is heard from.
            let other = other.clone();
            tokio::spawn(async move { knock(&other, PEER_PROTOCOL + 2).await });
        }
        loop {
            tokio::select! {
                Some(frame) = frames.recv() => if socket.send(Frame::Binary(frame.into())).await.is_err() { return },
                got = socket.next() => if !matches!(got, Some(Ok(_))) { return },
            }
        }
    })
}

/// Connects to purr.example as a follower of this version, with more said than is known, and gives what comes back.
async fn knock(other: &Other, version: u32) -> Option<ToPeer> {
    let address = format!("{}/api/v1/peer/live", other.purr.lock().unwrap());
    let mut request = address.replacen("http", "ws", 1).into_client_request().unwrap();
    for (name, value) in other.key.headers("GET", &address, b"", now(), &nonce()) {
        request.headers_mut().insert(name, value.parse().unwrap());
    }
    let (mut socket, _) = connect_async(request).await.ok()?;
    let hello = later(value(&FromPeer::Hello { protocol: version, everyone: false, calls: None, spaces: Default::default(), news: Position { epoch: 0, n: 0 }, knows: vec![] }));
    futures_util::SinkExt::send(&mut socket, Sent::binary(bytes_of(&hello))).await.ok()?;
    loop {
        match socket.next().await? {
            Ok(Sent::Binary(bytes)) => return decode(&bytes).ok(),
            Ok(_) => {}
            Err(_) => return None,
        }
    }
}

async fn asked(With(other): With<Arc<Other>>, body: Bytes) -> Vec<u8> {
    let ask: PeerAsk = decode(&body).unwrap();
    let action = matches!(ask, PeerAsk::Do { .. });
    // Everything has been said already, so there is nothing before it.
    let history = match &ask {
        PeerAsk::Before { channel, .. } => Some(encode(&FromServer::History { id: 0, channel: *channel, start: true, end: false, messages: vec![] })),
        _ => None,
    };
    other.heard.lock().unwrap().asked.push(ask);
    match other.done.lock().unwrap().clone().filter(|_| action) {
        Some(done) => bytes_of(&done),
        None if history.is_some() => history.unwrap_or_default(),
        None => encode(&FromServer::Error { id: Some(0), failure: Code::NotFound.into() }),
    }
}

impl Other {
    async fn new(purr: &Server, speaks: u32) -> Arc<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://localhost:{}", listener.local_addr().unwrap().port());
        let key = Forger::new(66, FUTURE);
        let about = later(value(&AboutServer { server: FUTURE.into(), protocols: vec![PEER_PROTOCOL, PEER_PROTOCOL + 1], origin: origin.clone(), key: BASE64.encode(key.key.verifying_key().as_bytes()), calls: None, relay: false }));
        let other = Arc::new(Self { key, heard: Mutex::new(Heard { speaks, ..Default::default() }), connections: Default::default(), done: Default::default(), purr: Mutex::new(own(purr)), knocks: Default::default() });
        let well_known = serde_json::to_string(&about.deserialized::<serde_json::Value>().unwrap()).unwrap();
        let routes = Router::new().route("/.well-known/purrlor", get(async move || ([("content-type", "application/json")], well_known.clone())))
            .route("/api/v1/peer/live", get(line)).route("/api/v1/peer/ask", post(asked)).with_state(other.clone());
        tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
        let found = ask_about(&purr.config, &origin).await.unwrap();
        add_peer(&purr.config, &purr.db, &found).await.unwrap();
        purr.app.look_at_peers().await;
        other
    }

    fn put(&self, frame: &Value) {
        let _ = self.heard.lock().unwrap().line.as_ref().expect("a connection").send(bytes_of(frame));
    }

    async fn ask<T: DeserializeOwned>(&self, purr: &Server, ask: &Value) -> T {
        let (address, body) = (format!("{}/api/v1/peer/ask", own(purr)), bytes_of(ask));
        let mut request = purr.http.post(&address).body(body.clone());
        for (name, value) in self.key.headers("POST", &address, &body, now(), &nonce()) {
            request = request.header(name, value);
        }
        let answer = request.send().await.unwrap().bytes().await.unwrap();
        decode(&answer).unwrap()
    }
}

#[sqlx::test]
async fn a_server_from_the_future_is_understood(db: PgPool) {
    let purr = server_called(db, "purr.example", 1, |_| {}).await;
    let mut mochi = Cat::new(&purr, "mochi").await;
    let other = Other::new(&purr, PEER_PROTOCOL).await;
    soon("it is followed", || async { purr.app.follows(FUTURE).then_some(()) }).await;

    let eve = Account { id: Id::new(), name: format!("@eve:{FUTURE}") };
    let (den, lair, deck) = (Id::new(), Id::new(), Id::new());
    let role = Role { id: den, name: "Member".into(), color: String::new(), position: 0, can: [Permission::ChannelSee, Permission::MessageSend].into() };
    let channel = |id: Id, name: &str, position| Channel { id, name: name.into(), kind: Kind::Text, parent: None, position, topic: String::new(), slowmode: 0, nsfw: false, no_players: false, icon: None, rules: vec![] };
    let state = State { space: Space { id: den, name: "Den".into(), description: String::new(), owner: eve.id, public: true, open: false, dm: None, server: None, icon: None, news: 0 }, owner: eve.clone(), roles: vec![role], channels: vec![channel(lair, "lair", 1), channel(deck, "deck", 2)], emotes: vec![], calls: vec![], events: vec![], attending: vec![] };

    // Someone here joins a Space there.
    *other.done.lock().unwrap() = Some(later(value(&FromServer::Done { id: 0, log: LogId::Space(den), n: 5 })));
    let member = |id: Id, name: &str, n| Placed { member: Member { nick: String::new(), account: id, name: name.into(), roles: vec![], timeout: 0, muted: false }, since: n, changed: n };
    let (me, my_name) = (mochi.id, mochi.name.clone());
    tokio::join!(mochi.ok(Action::SpaceJoin { space: den, invite: None, server: Some(FUTURE.into()) }), async {
        soon("it is asked", || async { (!other.heard.lock().unwrap().asked.is_empty()).then_some(()) }).await;
        let mut whole = later(value(&ToPeer::Whole { space: den, at: Position { epoch: 1, n: 5 }, state: state.clone() }));
        // A permission and a kind of channel that don't exist yet.
        let state = field(&mut whole, "state");
        field(&mut field(state, "roles").as_array_mut().unwrap()[0], "can").as_array_mut().unwrap().push(text("space.levitate"));
        *field(&mut field(state, "channels").as_array_mut().unwrap()[1], "kind") = text("holodeck");
        // A kind of frame that doesn't, either.
        other.put(&map(vec![("t", text("sparkle")), ("space", value(&den))]));
        other.put(&whole);
        other.put(&later(value(&ToPeer::Members { space: den, members: vec![member(eve.id, &eve.name, 1), member(me, &my_name, 5)], more: false })));
    });
    let has = |table: &'static str, columns: &'static str| format!("select {columns} from {table} where space = $1 order by 1");
    let can: Vec<String> = sqlx::query_scalar("select unnest(can) from roles where space = $1 order by 1").bind(den.0).fetch_all(&purr.db).await.unwrap();
    assert_eq!(can, ["channel.see", "message.send"]);
    let channels: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(has("channels", "name"))).bind(den.0).fetch_all(&purr.db).await.unwrap();
    assert_eq!(channels, ["deck", "lair"]);

    // Events of a kind that doesn't exist, among ones that do.
    mochi.live.open(den, lair, 0).await;
    let message = |id: Id, n: i64, words: &str| Message { hook: None, thread: None, marks: Default::default(), id, n, changed: n, at: now() * 1000, by: eve.name.clone(), text: words.into(), reply: None, edited: false, deleted: false, files: vec![], mentions: Mentions::default(), embeds: vec![], secret: None };
    let event = |n: i64, words: &str| {
        let (kind, data) = Change::MessageNew(message(Id::new(), n, words)).parts();
        Event { n, at: now() * 1000, by: eve.name.clone(), channel: Some(lair), kind, data }
    };
    let mut batch = later(value(&ToPeer::Batch { space: den, epoch: 1, from: 6, to: 8, events: vec![event(6, "before it"), event(8, "after it")], state: None }));
    field(&mut batch, "events").as_array_mut().unwrap().insert(1, map(vec![("n", 7.into()), ("at", (now() * 1000).into()), ("by", text(&eve.name)), ("in", value(&lair)), ("kind", text("confetti.thrown")), ("data", map(vec![("how_much", 9.into())]))]));
    other.put(&batch);
    // News of a kind that doesn't exist, a post for people who don't, and then someone.
    let person = Person { account: eve.id, name: eve.name.clone(), display: "Eve of later".into(), avatar: None, color: None };
    let post = |id: Id, audience: &str| {
        later(map(vec![("news", text("post")), ("data", map(vec![("id", value(&id)), ("n", 1.into()), ("at", (now() * 1000).into()), ("by", value(&person)), ("audience", text(audience)), ("text", text(audience))]))]))
    };
    mochi.ok(Action::FollowPerson { account: eve.id, following: true }).await;
    let (seen, unseen) = (Id::new(), Id::new());
    other.put(&map(vec![("t", text("news")), ("at", value(&Position { epoch: 1, n: 3 })), ("news", Value::Array(vec![
        map(vec![("news", text("hologram")), ("data", map(vec![("id", value(&Id::new()))]))]),
        post(unseen, "galaxy:far"),
        post(seen, "public"),
        later(map(vec![("news", text("person")), ("data", value(&person))])),
    ]))]));
    soon("it is heard", || async { sqlx::query_scalar::<_, i32>("select 1 from profiles where account = $1 and display = 'Eve of later'").bind(eve.id.0).fetch_optional(&purr.db).await.unwrap() }).await;
    let posts: Vec<String> = sqlx::query_scalar("select text from posts where home = $1").bind(FUTURE).fetch_all(&purr.db).await.unwrap();
    assert_eq!(posts, ["public"]);
    let words: Vec<String> = mochi.texts(den, lair).await.into_iter().map(|(.., words)| words).collect();
    assert_eq!(words, ["before it", "after it"]);
    assert_eq!(sqlx::query_scalar::<_, i64>("select last from logs where id = $1").bind(LogId::Space(den).to_string()).fetch_one(&purr.db).await.unwrap(), 8);

    // And what it asks: with more in it than is known, and things that aren't.
    let by = value(&eve);
    let answer: FromServer = other.ask(&purr, &later(value(&PeerAsk::Keys { accounts: vec![mochi.id], claim: false }))).await;
    assert!(matches!(answer, FromServer::Got { .. }), "{answer:?}");
    for unknown in [
        map(vec![("ask", text("dance")), ("with", text("mochi"))]),
        map(vec![("ask", text("do")), ("as", by.clone()), ("session", value(&Id::new())), ("action", text("space.levitate")), ("data", map(vec![]))]),
        map(vec![("ask", text("get")), ("as", by.clone()), ("session", value(&Id::new())), ("get", text("horoscope")), ("data", map(vec![]))]),
        // Refused too, so that the other one gives it up and doesn't keep it waiting.
        map(vec![("ask", text("tell")), ("tell", text("horoscope")), ("data", map(vec![]))]),
    ] {
        let answer: FromServer = other.ask(&purr, &unknown).await;
        assert!(matches!(&answer, FromServer::Error { failure, .. } if failure.code == Code::BadRequest), "{unknown:?}: {answer:?}");
    }
    assert!(matches!(knock(&other, PEER_PROTOCOL).await, Some(ToPeer::Welcome { protocol: PEER_PROTOCOL, .. })));

    assert!(purr.app.follows(FUTURE));
    assert_eq!(other.connections.load(Relaxed), 1, "the connection stayed through all of it");
}

#[sqlx::test]
async fn a_server_of_no_version_spoken_here_is_refused_and_left_alone(db: PgPool) {
    let purr = server_called(db, "purr.example", 1, |_| {}).await;
    let mut mochi = Cat::new(&purr, "mochi").await;
    // It was approved as one that speaks ours, and no longer does.
    let other = Other::new(&purr, PEER_PROTOCOL + 2).await;
    other.knocks.store(true, Relaxed);
    soon("it is tried", || async { (other.connections.load(Relaxed) > 0).then_some(()) }).await;
    sleep(Duration::from_secs(3)).await;
    assert_eq!(other.connections.load(Relaxed), 1, "tried again and again");
    assert!(!purr.app.follows(FUTURE));
    mochi.no(Action::SpaceJoin { space: Id::new(), invite: None, server: Some(FUTURE.into()) }, Code::HomeOffline).await;
    // Whoever comes with another version hears which one is spoken here.
    assert!(matches!(knock(&other, PEER_PROTOCOL + 2).await, Some(ToPeer::Welcome { protocol: PEER_PROTOCOL, .. })));
}
