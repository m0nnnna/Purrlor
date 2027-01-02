//! Mentions, how much someone wants to hear, who is told and where, and the pushes themselves, against a push
//! service of the test's own on this machine.
#![allow(clippy::unwrap_used)]
mod common;

use std::{collections::BTreeMap, sync::{Arc, Mutex}, time::{Duration, Instant}};

use aes_gcm::{Aes128Gcm, KeyInit, aead::Aead};
use axum::{Router, body::Bytes, extract::{Path, State}, http::{HeaderMap, StatusCode}, routing::post};
use common::{Live, PASSWORD, Server, server_with};
use data_encoding::BASE64URL_NOPAD;
use hkdf::Hkdf;
use p256::{PublicKey, SecretKey, ecdsa::{Signature, VerifyingKey, signature::Verifier}};
use purrlor_protocol::*;
use reqwest::Method;
use serde_json::{Value, json};
use sha2::Sha256;
use sqlx::PgPool;
use tokio::{sync::mpsc, time::{sleep, timeout}};

const DELAY: Duration = Duration::from_millis(300);
const GATHER: Duration = Duration::from_millis(1500);

async fn server(db: PgPool) -> Server {
    server_with(db, |config| (config.limits.push_delay, config.limits.push_gather) = (DELAY, GATHER)).await
}

struct Cat {
    id: Id,
    name: String,
    token: String,
    live: Live,
}

impl Cat {
    async fn new(server: &Server, name: &str) -> Self {
        let token = server.sign_up(name).await;
        let (live, frames) = server.hello(&token, &[], 0).await;
        let FromServer::Snapshot { state: Snapshot::Account { account, .. }, .. } = &frames[0] else { panic!("{frames:?}") };
        Self { id: account.id, name: account.name.clone(), token, live }
    }

    async fn ok(&mut self, action: Action) -> i64 {
        let what = format!("{action:?}");
        self.live.act(action).await.unwrap_or_else(|code| panic!("{what}: {code:?}"))
    }
}

/// Mochi's Space with a public channel, and Luna and Tofu in it.
struct Den {
    server: Server,
    space: Id,
    channel: Id,
    mochi: Cat,
    luna: Cat,
    tofu: Cat,
}

impl Den {
    async fn new(db: PgPool) -> Self {
        let server = server(db).await;
        let mut mochi = Cat::new(&server, "mochi").await;
        let (space, channel) = mochi.live.space().await;
        let (mut luna, mut tofu) = (Cat::new(&server, "luna").await, Cat::new(&server, "tofu").await);
        for cat in [&mut luna, &mut tofu] {
            cat.ok(Action::SpaceJoin { space, invite: None, server: None }).await;
        }
        // Most of these tests are about mentions.
        sqlx::query("insert into space_levels (space, account, level) select space, account, 'mentions' from members").execute(&server.db).await.unwrap();
        Self { server, space, channel, mochi, luna, tofu }
    }

    async fn role(&mut self, name: &str, holders: &[Id], can: &[Permission]) -> Id {
        let (space, role) = (self.space, Id::new());
        self.mochi.ok(Action::RoleCreate { space, role, name: name.into(), color: String::new(), can: can.iter().copied().collect() }).await;
        for account in holders {
            self.mochi.ok(Action::MemberRole { space, account: *account, role, has: true }).await;
        }
        role
    }

    /// A channel only Mochi and those holding the role see.
    async fn hidden(&mut self, role: Id) -> Id {
        let (space, channel) = (self.space, Id::new());
        let rule = |role, allow: &[Permission], deny: &[Permission]| Rule { role, allow: allow.iter().copied().collect(), deny: deny.iter().copied().collect() };
        let rules = vec![rule(space, &[], &[Permission::ChannelSee]), rule(role, &[Permission::ChannelSee], &[])];
        self.mochi.ok(Action::ChannelCreate { space, channel, name: "plans".into(), kind: Kind::Text, parent: None, rules }).await;
        channel
    }

    /// A message by Mochi as it is stored.
    async fn said(&mut self, channel: Id, text: &str) -> Message {
        let (id, n) = self.mochi.live.say(self.space, channel, text).await;
        self.message(channel, id, n).await
    }

    async fn message(&mut self, channel: Id, id: Id, n: i64) -> Message {
        let space = self.space;
        match self.mochi.live.ask(|request| FromApp::History { id: request, space, channel, before: 0, after: None, around: Some(n) }).await {
            FromServer::History { messages, .. } => messages.into_iter().find(|message| message.id == id).unwrap(),
            other => panic!("{other:?}"),
        }
    }

    /// Someone's counts for a channel, as an app that just arrived is told.
    async fn counts(&self, token: &str, channel: Id) -> Option<Counts> {
        let (_live, frames) = self.server.hello(token, &[], 1).await;
        frames.into_iter().find_map(|frame| match frame {
            FromServer::Snapshot { state: Snapshot::Space { counts, .. }, .. } => counts.get(&channel).copied(),
            _ => None,
        })
    }

    async fn mentions(&self, token: &str, channel: Id) -> i64 {
        self.counts(token, channel).await.unwrap().mentions
    }
}

/// The next counts a connection is told for a channel.
async fn next_counts(live: &mut Live, channel: Id) -> Counts {
    loop {
        if let FromServer::Batch { counts, .. } = live.next().await
            && let Some(counts) = counts.get(&channel)
        {
            return *counts;
        }
    }
}

/// The next notice a connection is sent.
async fn next_notice(live: &mut Live) -> Notice {
    loop {
        if let FromServer::Notice(notice) = live.next().await {
            return notice;
        }
    }
}

/// No notice comes for a while, whatever else does.
async fn no_notice(live: &mut Live) {
    let got = timeout(Duration::from_millis(500), next_notice(live)).await;
    assert!(got.is_err(), "didn't expect {got:?}");
}

/// Says how the app is used, and waits for the server to have heard it.
async fn using(live: &mut Live, active: bool, channel: Option<Id>) {
    live.send(FromApp::Use { active, here: false, notices: true, channel }).await;
    live.send(FromApp::Ping).await;
    while !matches!(live.next().await, FromServer::Pong) {}
}

struct Got {
    path: String,
    headers: HeaderMap,
    body: Vec<u8>,
}

#[derive(Clone)]
struct Service {
    got: mpsc::UnboundedSender<Got>,
    /// What to answer for a path, and after how long. 201 at once if nothing is said.
    answers: Arc<Mutex<BTreeMap<String, (u16, Duration)>>>,
}

/// A push service on this machine, which the server knows as `push.test`.
struct PushService {
    got: mpsc::UnboundedReceiver<Got>,
    answers: Arc<Mutex<BTreeMap<String, (u16, Duration)>>>,
}

async fn take(State(service): State<Service>, Path(path): Path<String>, headers: HeaderMap, body: Bytes) -> StatusCode {
    let (status, wait) = service.answers.lock().unwrap().get(&path).copied().unwrap_or((201, Duration::ZERO));
    let _ = service.got.send(Got { path, headers, body: body.to_vec() });
    sleep(wait).await;
    StatusCode::from_u16(status).unwrap()
}

impl PushService {
    async fn new(server: &Server) -> Self {
        let (got, rest) = mpsc::unbounded_channel();
        let answers: Arc<Mutex<BTreeMap<String, (u16, Duration)>>> = Default::default();
        let router = Router::new().route("/{path}", post(take)).with_state(Service { got, answers: answers.clone() });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        server.app.add_test_site("push.test", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await });
        Self { got: rest, answers }
    }

    fn answer(&self, path: &str, status: u16, after: Duration) {
        self.answers.lock().unwrap().insert(path.into(), (status, after));
    }

    async fn next(&mut self) -> Got {
        timeout(Duration::from_secs(10), self.got.recv()).await.expect("a push in time").unwrap()
    }

    async fn quiet(&mut self, time: Duration) {
        if let Ok(Some(got)) = timeout(time, self.got.recv()).await {
            panic!("didn't expect a push to {}", got.path);
        }
    }
}

/// A device that pushes can be sent to, with keys of its own: a browser, or a UnifiedPush distributor's app.
struct Device {
    path: String,
    key: SecretKey,
    auth: [u8; 16],
}

impl Device {
    fn new(path: &str) -> Self {
        let key = std::iter::repeat_with(rand::random::<[u8; 32]>).find_map(|bytes| SecretKey::from_slice(&bytes).ok()).unwrap();
        Self { path: path.into(), key, auth: rand::random() }
    }

    fn asks(&self, endpoint: &str) -> Value {
        json!({ "endpoint": endpoint, "p256dh": BASE64URL_NOPAD.encode(&self.key.public_key().to_sec1_bytes()), "auth": BASE64URL_NOPAD.encode(&self.auth) })
    }

    async fn subscribe(&self, server: &Server, token: &str) {
        let endpoint = format!("http://push.test/{}", self.path);
        assert_eq!(push_call(server, Method::PUT, token, self.asks(&endpoint)).await, StatusCode::NO_CONTENT);
    }

    /// Opens a push as the device would.
    fn read(&self, got: &Got) -> Notice {
        let body = &got.body;
        let (salt, rest) = body.split_at(16);
        assert_eq!(rest[..4], 4096u32.to_be_bytes());
        let (theirs, sealed) = rest[5..].split_at(rest[4] as usize);
        let shared = p256::ecdh::diffie_hellman(self.key.to_nonzero_scalar(), PublicKey::from_sec1_bytes(theirs).unwrap().as_affine());
        let ours = self.key.public_key().to_sec1_bytes();
        let mut input = [0; 32];
        Hkdf::<Sha256>::new(Some(&self.auth), shared.raw_secret_bytes()).expand(&[b"WebPush: info\0", &ours[..], theirs].concat(), &mut input).unwrap();
        let keys = Hkdf::<Sha256>::new(Some(salt), &input);
        let (mut key, mut nonce) = ([0; 16], [0; 12]);
        keys.expand(b"Content-Encoding: aes128gcm\0", &mut key).unwrap();
        keys.expand(b"Content-Encoding: nonce\0", &mut nonce).unwrap();
        let mut plain = Aes128Gcm::new_from_slice(&key).unwrap().decrypt(&nonce.into(), sealed).unwrap();
        assert_eq!(plain.pop(), Some(2));
        serde_json::from_slice(&plain).unwrap()
    }
}

async fn push_call(server: &Server, method: Method, token: &str, body: Value) -> StatusCode {
    let mut request = server.http.request(method, format!("http://{}/api/v1/push/subscription", server.address)).bearer_auth(token);
    if !body.is_null() {
        request = request.json(&body);
    }
    request.send().await.unwrap().status()
}

async fn subscriptions(server: &Server) -> i64 {
    sqlx::query_scalar("select count(*) from push_subscriptions").fetch_one(&server.db).await.unwrap()
}

/// Waits for something in the database to become true.
async fn until(server: &Server, count: i64) {
    for _ in 0..100 {
        if subscriptions(server).await == count {
            return;
        }
        sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(subscriptions(server).await, count);
}

#[sqlx::test]
async fn mentions_are_worked_out_from_the_words(db: PgPool) {
    let mut den = Den::new(db).await;
    let (space, channel) = (den.space, den.channel);
    let (luna, tofu) = (den.luna.name.clone(), den.tofu.name.clone());
    let cats = den.role("Cat Wranglers", &[den.luna.id], &[]).await;

    let said = den.said(channel, "@luna and @tofu:purr.example, not @tofu:else.example or @nobody").await;
    assert_eq!(said.mentions, Mentions { people: vec![luna.clone(), tofu.clone()], roles: vec![], everyone: false });
    assert_eq!(den.said(channel, "`@luna` https://a.example/@tofu\n```\n@everyone\n```").await.mentions, Mentions::default());
    assert_eq!(den.said(channel, "@cat wranglers, @everyone").await.mentions, Mentions { people: vec![], roles: vec![cats], everyone: true });
    // Member is everyone.
    assert!(den.said(channel, "@Member").await.mentions.everyone);

    // Anyone may mention a role and people. Without the permission everyone is only a word.
    let (id, n) = den.tofu.live.say(space, channel, "@everyone @room @everynyan @Member @Cat Wranglers @luna").await;
    assert_eq!(den.message(channel, id, n).await.mentions, Mentions { people: vec![luna.clone()], roles: vec![cats], everyone: false });
    den.role("Herald", &[den.tofu.id], &[Permission::MentionEveryone]).await;
    let (id, n) = den.tofu.live.say(space, channel, "@everynyan").await;
    assert!(den.message(channel, id, n).await.mentions.everyone);

    // An edit works them out again, by what the sender may do then.
    let (id, n) = den.tofu.live.say(space, channel, "hello").await;
    let edited = den.tofu.ok(Action::MessageEdit { space, channel, message: id, text: "hello @luna".into(), secret: None }).await;
    assert_eq!(den.message(channel, id, n).await.mentions.people, std::slice::from_ref(&luna));
    assert!(edited > n);
    den.tofu.ok(Action::MessageDelete { space, channel, message: id }).await;
    assert_eq!(den.message(channel, id, n).await.mentions, Mentions::default());
}

#[sqlx::test]
async fn a_message_mentions_only_so_many(db: PgPool) {
    let mut den = Den::new(db).await;
    let (space, channel) = (den.space, den.channel);
    let mut roles = String::new();
    for at in 0..MAX_ROLES + 2 {
        den.role(&format!("r{at}x"), &[], &[]).await;
        roles.push_str(&format!("@r{at}x "));
    }
    // A litter of them, put straight into the database: signing up that fast is refused.
    sqlx::query("insert into accounts (id, name, password) select gen_random_uuid(), 'kitten' || at, '' from generate_series(0, $1) at").bind(MAX_PEOPLE as i32 + 2).execute(&den.server.db).await.unwrap();
    sqlx::query("insert into members (space, account, since) select $1, id, 0 from accounts where name like 'kitten%'").bind(space.0).execute(&den.server.db).await.unwrap();
    let people: String = (0..MAX_PEOPLE + 3).map(|at| format!("@kitten{at} @kitten{at} ")).collect();
    let said = den.said(channel, &format!("{people}{roles}")).await;
    assert_eq!((said.mentions.people.len(), said.mentions.roles.len()), (MAX_PEOPLE, MAX_ROLES));
    // As much as a message can hold is read in no time.
    let start = Instant::now();
    den.said(channel, &"@a ".repeat(2600)).await;
    assert!(start.elapsed() < Duration::from_secs(2), "{:?}", start.elapsed());
}

#[sqlx::test]
async fn mention_counts_stay_right(db: PgPool) {
    let mut den = Den::new(db).await;
    let (space, channel) = (den.space, den.channel);
    let luna = den.luna.token.clone();
    let cats = den.role("cats", &[], &[]).await;
    let (mut watching, _) = den.server.hello(&luna, &[], 1).await;

    let (one, _) = den.mochi.live.say(space, channel, "@luna look").await;
    let counts = next_counts(&mut watching, channel).await;
    assert_eq!((counts.unread, counts.mentions), (1, 1));
    den.mochi.live.say(space, channel, "and this").await;
    assert_eq!(next_counts(&mut watching, channel).await.mentions, 1);
    assert_eq!(den.counts(&luna, channel).await.map(|counts| (counts.unread, counts.mentions)), Some((2, 1)));

    // An edit that takes the mention away, and one that brings it back.
    den.mochi.ok(Action::MessageEdit { space, channel, message: one, text: "look".into(), secret: None }).await;
    assert_eq!(next_counts(&mut watching, channel).await.mentions, 0);
    den.mochi.ok(Action::MessageEdit { space, channel, message: one, text: "@everyone look".into(), secret: None }).await;
    assert_eq!(next_counts(&mut watching, channel).await.mentions, 1);
    den.mochi.ok(Action::MessageDelete { space, channel, message: one }).await;
    assert_eq!(next_counts(&mut watching, channel).await.mentions, 0);

    // A role's mention counts for whoever holds it now.
    let (_, n) = den.mochi.live.say(space, channel, "@cats").await;
    assert_eq!(next_counts(&mut watching, channel).await.mentions, 0);
    den.mochi.ok(Action::MemberRole { space, account: den.luna.id, role: cats, has: true }).await;
    assert_eq!(next_counts(&mut watching, channel).await.mentions, 1);
    assert_eq!(den.mentions(&luna, channel).await, 1);

    // Reading ends it.
    den.luna.ok(Action::Read { space, channel, n }).await;
    assert_eq!(next_counts(&mut watching, channel).await.mentions, 0);
    // One's own mention of oneself never counts.
    den.luna.live.say(space, channel, "@luna").await;
    assert_eq!(den.mentions(&luna, channel).await, 0);
}

#[sqlx::test]
async fn whoever_cannot_see_a_channel_hears_nothing(db: PgPool) {
    let mut den = Den::new(db).await;
    let mut push = PushService::new(&den.server).await;
    let (space, open) = (den.space, den.channel);
    let insiders = den.role("insiders", &[den.luna.id], &[]).await;
    let secret = den.hidden(insiders).await;
    let phone = Device::new("tofu");
    phone.subscribe(&den.server, &den.tofu.token).await;
    let (mut tofu, _) = den.server.hello(&den.tofu.token, &[], 1).await;
    using(&mut tofu, false, None).await;
    // Even set to hear everything from the Space.
    den.tofu.ok(Action::NotifyLevel { space, channel: None, level: Some(Level::All) }).await;

    let said = den.said(secret, "@tofu @luna @everyone @insiders").await;
    assert_eq!(said.mentions.people, [den.luna.name.clone()]);
    push.quiet(DELAY * 3).await;
    no_notice(&mut tofu).await;
    assert_eq!(den.counts(&den.tofu.token, secret).await, None);
    assert_eq!(den.mentions(&den.tofu.token, open).await, 0);
    // Nor can a level be set for it, or its being there found out that way.
    let level = |channel| Action::NotifyLevel { space, channel: Some(channel), level: Some(Level::All) };
    assert_eq!(den.tofu.live.act(level(secret)).await, Err(Code::NotFound));
    assert_eq!(den.tofu.live.act(level(Id::new())).await, Err(Code::NotFound));
    // Someone outside the Space has no levels there at all.
    let mut pip = Cat::new(&den.server, "pip").await;
    assert_eq!(pip.live.act(Action::NotifyLevel { space, channel: None, level: Some(Level::All) }).await, Err(Code::NotFound));

    // Losing sight of it takes its mentions away too.
    let (mut luna, _) = den.server.hello(&den.luna.token, &[], 1).await;
    assert_eq!(den.mentions(&den.luna.token, secret).await, 1);
    den.mochi.ok(Action::MemberRole { space, account: den.luna.id, role: insiders, has: false }).await;
    loop {
        let FromServer::Batch { events, .. } = luna.next().await else { continue };
        if events.iter().any(|event| event.change() == Some(Change::ChannelDeleted { channel: secret })) {
            break;
        }
    }
    assert_eq!(den.counts(&den.luna.token, secret).await, None);
}

#[sqlx::test]
async fn levels_are_kept_in_the_account_log(db: PgPool) {
    let mut den = Den::new(db).await;
    let (space, channel) = (den.space, den.channel);
    sqlx::query("delete from space_levels").execute(&den.server.db).await.unwrap();
    let (mut other, _) = den.server.hello(&den.luna.token, &[], 1).await;
    let level = |channel, level| Action::NotifyLevel { space, channel, level };
    den.luna.ok(level(None, Some(Level::Nothing))).await;
    let n = den.luna.ok(level(Some(channel), Some(Level::All))).await;
    assert_eq!(den.luna.ok(level(Some(channel), Some(Level::All))).await, n, "twice is once");
    let mut heard = Vec::new();
    while heard.len() < 2 {
        let FromServer::Batch { events, .. } = other.next().await else { continue };
        heard.extend(events.iter().filter_map(Event::change));
    }
    assert_eq!(heard, [
        Change::Level { space, channel: None, level: Some(Level::Nothing) },
        Change::Level { space, channel: Some(channel), level: Some(Level::All) },
    ]);
    let levels = async |den: &Den| {
        let (_live, frames) = den.server.hello(&den.luna.token, &[], 1).await;
        let Some(FromServer::Snapshot { state: Snapshot::Account { levels, .. }, .. }) = frames.into_iter().next() else { panic!() };
        levels
    };
    assert_eq!(levels(&den).await, [LevelSet { space, channel: None, level: Level::Nothing }, LevelSet { space, channel: Some(channel), level: Level::All }]);
    den.luna.ok(level(Some(channel), None)).await;
    assert_eq!(levels(&den).await, [LevelSet { space, channel: None, level: Level::Nothing }]);
    // Leaving forgets them.
    den.luna.ok(Action::SpaceLeave { space }).await;
    let left: i64 = sqlx::query_scalar("select count(*) from space_levels").fetch_one(&den.server.db).await.unwrap();
    assert_eq!(left, 0);
}

#[sqlx::test]
async fn who_chose_nothing_hears_of_every_message(db: PgPool) {
    let mut den = Den::new(db).await;
    sqlx::query("delete from space_levels").execute(&den.server.db).await.unwrap();
    let mut push = PushService::new(&den.server).await;
    let (space, channel) = (den.space, den.channel);
    let few = den.role("few", &[den.luna.id], &[]).await;
    let private = den.hidden(few).await;
    for cat in [&den.luna, &den.tofu] {
        Device::new(&cat.name[1..5]).subscribe(&den.server, &cat.token).await;
    }
    let (mut luna, _) = den.server.hello(&den.luna.token, &[], 1).await;
    using(&mut luna, false, None).await;
    den.tofu.ok(Action::NotifyLevel { space, channel: None, level: Some(Level::Mentions) }).await;

    den.mochi.live.say(space, channel, "plain words").await;
    assert_eq!(next_notice(&mut luna).await.body, "plain words");
    assert_eq!(push.next().await.path, "luna");
    // A private channel is no quieter.
    den.mochi.live.say(space, private, "among few").await;
    assert_eq!(next_notice(&mut luna).await.body, "among few");
    assert_eq!(push.next().await.path, "luna");
    // Whoever chose mentions hears of those only, and of everything again once the choice is taken back.
    push.quiet(DELAY * 3).await;
    den.tofu.ok(Action::NotifyLevel { space, channel: None, level: None }).await;
    den.luna.ok(Action::NotifyLevel { space, channel: Some(channel), level: Some(Level::Nothing) }).await;
    sleep(GATHER).await;
    den.mochi.live.say(space, channel, "more of them").await;
    assert_eq!(push.next().await.path, "tofu");
    push.quiet(DELAY * 3).await;
}

#[sqlx::test]
async fn a_push_says_who_and_where(db: PgPool) {
    let mut den = Den::new(db).await;
    let mut push = PushService::new(&den.server).await;
    let (space, channel) = (den.space, den.channel);
    let phone = Device::new("luna-phone");
    phone.subscribe(&den.server, &den.luna.token).await;
    // Her apps are all closed.
    drop(std::mem::replace(&mut den.luna.live, den.server.live().await));
    sleep(Duration::from_millis(100)).await;

    // Mentions only, unless she says otherwise.
    den.mochi.live.say(space, channel, "not for you").await;
    push.quiet(DELAY * 3).await;
    let start = Instant::now();
    let (message, _) = den.mochi.live.say(space, channel, "**hey** @luna the ||secret|| is out").await;
    let got = push.next().await;
    assert!(start.elapsed() >= DELAY, "it waits, in case she reads it");
    assert_eq!(got.path, "luna-phone");
    assert_eq!(phone.read(&got), Notice { title: "mochi in #general · Cats".into(), body: "hey @luna the … is out".into(), url: format!("/s/{space}/{channel}"), tag: channel.to_string(), message: Some(message), quiet: false });

    // What the push service sees: no words, no channel, and who the server is.
    let header = |name: &str| got.headers.get(name).and_then(|value| value.to_str().ok()).unwrap().to_owned();
    assert_eq!((header("content-encoding").as_str(), header("ttl").as_str()), ("aes128gcm", "86400"));
    let topic = header("topic");
    assert!(topic.len() == 32 && !topic.contains(&channel.to_string()[..8]), "{topic}");
    let authorization = header("authorization");
    let (token, key) = authorization.strip_prefix("vapid t=").unwrap().split_once(", k=").unwrap();
    let published: Value = den.server.http.get(format!("http://{}/api/v1/push/key", den.server.address)).send().await.unwrap().json().await.unwrap();
    assert_eq!(published["key"], key);
    let (signed, signature) = token.rsplit_once('.').unwrap();
    let decode = |text: &str| BASE64URL_NOPAD.decode(text.as_bytes()).unwrap();
    let key = VerifyingKey::from_sec1_bytes(&decode(key)).unwrap();
    key.verify(signed.as_bytes(), &Signature::from_slice(&decode(signature)).unwrap()).unwrap();
    let claims: Value = serde_json::from_slice(&decode(signed.split_once('.').unwrap().1)).unwrap();
    assert_eq!((&claims["aud"], &claims["sub"]), (&json!("http://push.test"), &json!("http://localhost:8080")));

    // Her own messages are never for her.
    den.luna.live = den.server.hello(&den.luna.token, &[], 1).await.0;
    den.luna.live.say(space, channel, "@luna me").await;
    push.quiet(DELAY * 3).await;
}

#[sqlx::test]
async fn nothing_is_pushed_about_what_is_read_deleted_or_hidden(db: PgPool) {
    let mut den = Den::new(db).await;
    let mut push = PushService::new(&den.server).await;
    let (space, channel) = (den.space, den.channel);
    Device::new("luna").subscribe(&den.server, &den.luna.token).await;

    // Read in time.
    let (_, n) = den.mochi.live.say(space, channel, "@luna one").await;
    den.luna.ok(Action::Read { space, channel, n }).await;
    push.quiet(DELAY * 3).await;
    // Deleted in time.
    sleep(GATHER).await;
    let (message, _) = den.mochi.live.say(space, channel, "@luna two").await;
    den.mochi.ok(Action::MessageDelete { space, channel, message }).await;
    push.quiet(DELAY * 3).await;
    // Turned off in time.
    sleep(GATHER).await;
    den.mochi.live.say(space, channel, "@luna three").await;
    den.luna.ok(Action::NotifyLevel { space, channel: Some(channel), level: Some(Level::Nothing) }).await;
    push.quiet(DELAY * 3).await;
    den.luna.ok(Action::NotifyLevel { space, channel: Some(channel), level: None }).await;
    // Put out of the channel in time.
    sleep(GATHER).await;
    den.mochi.live.say(space, channel, "@luna four").await;
    let hide = Action::ChannelRole { space, channel, role: space, allow: Permissions::default(), deny: [Permission::ChannelSee].into(), clear: Permissions::default() };
    den.mochi.ok(hide).await;
    push.quiet(DELAY * 3).await;
}

#[sqlx::test]
async fn an_app_in_use_is_told_and_the_rest_stay_quiet(db: PgPool) {
    let mut den = Den::new(db).await;
    let mut push = PushService::new(&den.server).await;
    let (space, channel) = (den.space, den.channel);
    let phone = Device::new("phone");
    // The phone is a session of its own, with no app open.
    let (_, signed) = den.server.login("luna", PASSWORD).await;
    let phone_token = signed["session"].as_str().unwrap().to_owned();
    phone.subscribe(&den.server, &phone_token).await;
    let (mut desk, _) = den.server.hello(&den.luna.token, &[], 1).await;
    den.luna.live = den.server.live().await;

    // Looking at the channel: nothing anywhere.
    using(&mut desk, true, Some(channel)).await;
    den.mochi.live.say(space, channel, "@luna see this").await;
    no_notice(&mut desk).await;
    push.quiet(DELAY * 2).await;

    // At the desk but elsewhere: the desk says so, the phone doesn't.
    using(&mut desk, true, None).await;
    den.mochi.live.say(space, channel, "@luna and this").await;
    assert_eq!(next_notice(&mut desk).await.body, "@luna and this");
    push.quiet(DELAY * 3).await;

    // Open but not looked at: the desk says so at once, and the phone a moment later.
    sleep(GATHER).await;
    using(&mut desk, false, Some(channel)).await;
    let (message, _) = den.mochi.live.say(space, channel, "@luna away?").await;
    let notice = next_notice(&mut desk).await;
    assert_eq!((notice.message, notice.quiet), (Some(message), false));
    let got = push.next().await;
    // With the two from before still unread, it says how many.
    assert_eq!((phone.read(&got).title.as_str(), phone.read(&got).body.as_str()), ("3 new in #general · Cats", "mochi: @luna away?"));

    // The same session never twice: once it has shown it, no push for it.
    let both = Device::new("desk");
    both.subscribe(&den.server, &den.luna.token).await;
    sleep(GATHER).await;
    let (message, _) = den.mochi.live.say(space, channel, "@luna once").await;
    assert_eq!(next_notice(&mut desk).await.message, Some(message));
    desk.send(FromApp::Shown { message }).await;
    assert_eq!(push.next().await.path, "phone");
    push.quiet(DELAY * 3).await;
}

/// A laptop that was in use and lost its network still counts as in use for a while. The phone has to ring.
#[sqlx::test]
async fn an_app_that_is_gone_keeps_nothing_quiet(db: PgPool) {
    let mut den = Den::new(db).await;
    let mut push = PushService::new(&den.server).await;
    let (space, channel) = (den.space, den.channel);
    let phone = Device::new("phone");
    let (_, signed) = den.server.login("luna", PASSWORD).await;
    phone.subscribe(&den.server, signed["session"].as_str().unwrap()).await;
    let (mut desk, _) = den.server.hello(&den.luna.token, &[], 1).await;
    den.luna.live = den.server.live().await;
    for at in [None, Some(channel)] {
        using(&mut desk, true, at).await;
        // Nothing reads from the desk's connection now, so nothing answers on it either.
        let (message, _) = den.mochi.live.say(space, channel, "@luna are you there?").await;
        assert_eq!(phone.read(&push.next().await).message, Some(message));
        sleep(GATHER).await;
    }
}

/// Each device is asked at the same time: some that don't answer hold up none of the others.
#[sqlx::test]
async fn a_dead_device_holds_up_no_other(db: PgPool) {
    let mut den = Den::new(db).await;
    let mut push = PushService::new(&den.server).await;
    let (space, channel) = (den.space, den.channel);
    for path in ["dead1", "dead2", "dead3", "phone"] {
        push.answer(path, 201, Duration::from_secs(if path == "phone" { 0 } else { 30 }));
        let (_, signed) = den.server.login("luna", PASSWORD).await;
        Device::new(path).subscribe(&den.server, signed["session"].as_str().unwrap()).await;
    }
    den.luna.live = den.server.live().await;
    den.mochi.live.say(space, channel, "@luna").await;
    let start = Instant::now();
    while push.next().await.path != "phone" {}
    assert!(start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());
}

#[sqlx::test]
async fn many_are_gathered_into_one(db: PgPool) {
    let mut den = Den::new(db).await;
    let mut push = PushService::new(&den.server).await;
    let (space, channel) = (den.space, den.channel);
    let phone = Device::new("luna");
    phone.subscribe(&den.server, &den.luna.token).await;
    den.luna.ok(Action::NotifyLevel { space, channel: None, level: Some(Level::All) }).await;
    den.luna.live = den.server.live().await;
    sleep(Duration::from_millis(100)).await;

    for text in ["one", "two", "three"] {
        den.mochi.live.say(space, channel, text).await;
    }
    let first = phone.read(&push.next().await);
    assert_eq!((first.title.as_str(), first.body.as_str()), ("3 new in #general · Cats", "mochi: three"));
    // The next comes no sooner than a while after, and speaks of all that is unread.
    let start = Instant::now();
    for at in 0..20 {
        den.mochi.live.say(space, channel, &format!("more {at}")).await;
    }
    let next = phone.read(&push.next().await);
    assert!(start.elapsed() >= GATHER - DELAY - Duration::from_millis(200), "{:?}", start.elapsed());
    assert_eq!((next.title.as_str(), next.body.as_str()), ("23 new in #general · Cats", "mochi: more 19"));
    push.quiet(GATHER + DELAY).await;
}

#[sqlx::test]
async fn a_push_service_that_is_slow_or_down_holds_nothing_up(db: PgPool) {
    let mut den = Den::new(db).await;
    let mut push = PushService::new(&den.server).await;
    let (space, channel) = (den.space, den.channel);
    push.answer("slow", 201, Duration::from_secs(30));
    push.answer("down", 500, Duration::ZERO);
    Device::new("slow").subscribe(&den.server, &den.luna.token).await;
    Device::new("down").subscribe(&den.server, &den.tofu.token).await;
    (den.luna.live, den.tofu.live) = (den.server.live().await, den.server.live().await);
    sleep(Duration::from_millis(100)).await;

    den.mochi.live.say(space, channel, "@luna @tofu").await;
    let mut tries = 0;
    let start = Instant::now();
    // Three tries for the one that is down, each waiting longer, and then it is left.
    while tries < 3 {
        if push.next().await.path == "down" {
            tries += 1;
        }
    }
    assert!(start.elapsed() >= DELAY * 6, "{:?}", start.elapsed());
    let start = Instant::now();
    for at in 0..10 {
        den.mochi.live.say(space, channel, &format!("{at}")).await;
    }
    assert!(start.elapsed() < Duration::from_secs(2), "sending waits for no push service: {:?}", start.elapsed());
    push.quiet(DELAY * 10).await;
    assert_eq!(subscriptions(&den.server).await, 2);
}

#[sqlx::test]
async fn whose_subscriptions_are(db: PgPool) {
    let mut den = Den::new(db).await;
    let mut push = PushService::new(&den.server).await;
    let (space, channel) = (den.space, den.channel);
    let (luna, tofu) = (den.luna.token.clone(), den.tofu.token.clone());
    let device = Device::new("luna");
    let good = "http://push.test/luna";

    for endpoint in ["http://push.example/x", "https://127.0.0.1/x", "https://localhost/x", "https://192.168.1.1/x", "https://[::1]/x", "https://db/x", "https://a.example:22/x", "file:///etc/passwd", "nonsense"] {
        assert_eq!(push_call(&den.server, Method::PUT, &luna, device.asks(endpoint)).await, StatusCode::BAD_REQUEST, "{endpoint}");
    }
    let long = format!("https://a.example/{}", "x".repeat(1100));
    assert_eq!(push_call(&den.server, Method::PUT, &luna, device.asks(&long)).await, StatusCode::BAD_REQUEST);
    for (field, value) in [("p256dh", "AAAA"), ("auth", "AAAA"), ("p256dh", "!!")] {
        let mut asked = device.asks(good);
        asked[field] = json!(value);
        assert_eq!(push_call(&den.server, Method::PUT, &luna, asked).await, StatusCode::BAD_REQUEST, "{field} {value}");
    }
    assert_eq!(push_call(&den.server, Method::PUT, "nobody", device.asks(good)).await, StatusCode::UNAUTHORIZED);
    // Another site's page can't register for someone who is signed in here.
    let from_elsewhere = den.server.http.put(format!("http://{}/api/v1/push/subscription", den.server.address)).bearer_auth(&luna).header("origin", "https://evil.example").json(&device.asks(good)).send().await.unwrap();
    assert_eq!(from_elsewhere.status(), StatusCode::FORBIDDEN);
    assert_eq!(subscriptions(&den.server).await, 0);

    device.subscribe(&den.server, &luna).await;
    device.subscribe(&den.server, &luna).await;
    assert_eq!(subscriptions(&den.server).await, 1);
    // Knowing the address gets nobody else anything: not her notices, and not removing it. The answers are the
    // same as for one nobody has.
    let stranger = Device::new("luna");
    assert_eq!(push_call(&den.server, Method::PUT, &tofu, stranger.asks(good)).await, StatusCode::NO_CONTENT);
    assert_eq!(push_call(&den.server, Method::DELETE, &tofu, Value::Null).await, StatusCode::NO_CONTENT);
    assert_eq!(push_call(&den.server, Method::DELETE, &tofu, Value::Null).await, StatusCode::NO_CONTENT);
    assert_eq!(subscriptions(&den.server).await, 1);
    // The same browser, signed in as someone else, stops getting the first one's.
    assert_eq!(push_call(&den.server, Method::PUT, &tofu, device.asks(good)).await, StatusCode::NO_CONTENT);
    assert_eq!(subscriptions(&den.server).await, 1);
    assert_eq!(push_call(&den.server, Method::DELETE, &tofu, Value::Null).await, StatusCode::NO_CONTENT);

    // Signing out ends it, and so does ending the session from another device.
    for way in ["out", "from elsewhere", "expired"] {
        let (_, signed) = den.server.login("luna", PASSWORD).await;
        let (token, id) = (signed["session"].as_str().unwrap().to_owned(), signed["id"].as_str().unwrap().to_owned());
        device.subscribe(&den.server, &token).await;
        assert_eq!(subscriptions(&den.server).await, 1, "{way}");
        match way {
            "out" => drop(den.server.ok("logout", &token, Value::Null).await),
            "from elsewhere" => assert!(den.server.call(Method::DELETE, &format!("sessions/{id}"), &luna, Value::Null).await.0.is_success()),
            _ => {
                sqlx::query("update sessions set used_at = now() - interval '91 days' where id = $1").bind(id.parse::<Id>().unwrap().0).execute(&den.server.db).await.unwrap();
                // Not even before tidying up has removed it.
                den.luna.live = den.server.live().await;
                sleep(Duration::from_millis(100)).await;
                den.mochi.live.say(space, channel, "@luna").await;
                push.quiet(DELAY * 3).await;
                den.server.app.tidy().await.unwrap();
            }
        }
        until(&den.server, 0).await;
    }

    // A device that is gone is forgotten.
    for status in [404, 410] {
        push.answer("luna", status, Duration::ZERO);
        device.subscribe(&den.server, &luna).await;
        sleep(GATHER).await;
        den.mochi.live.say(space, channel, "@luna").await;
        push.next().await;
        until(&den.server, 0).await;
    }

    // Only so many for one person, the newest.
    for at in 0..12 {
        let (_, signed) = den.server.login("tofu", PASSWORD).await;
        Device::new(&format!("t{at}")).subscribe(&den.server, signed["session"].as_str().unwrap()).await;
    }
    assert_eq!(subscriptions(&den.server).await, 10);
    let oldest: i64 = sqlx::query_scalar("select count(*) from push_subscriptions where endpoint in ('http://push.test/t0', 'http://push.test/t1')").fetch_one(&den.server.db).await.unwrap();
    assert_eq!(oldest, 0);
}

#[sqlx::test]
async fn a_security_change_cannot_be_missed(db: PgPool) {
    let den = Den::new(db).await;
    let mut push = PushService::new(&den.server).await;
    let (_, signed) = den.server.login("luna", PASSWORD).await;
    let phone_token = signed["session"].as_str().unwrap().to_owned();
    let phone = Device::new("phone");
    phone.subscribe(&den.server, &phone_token).await;
    let desk = Device::new("desk");
    desk.subscribe(&den.server, &den.luna.token).await;
    let (_, signed) = den.server.login("luna", PASSWORD).await;
    let (mut laptop, _) = den.server.hello(signed["session"].as_str().unwrap(), &[], 1).await;
    using(&mut laptop, false, None).await;

    // Changing the password signs the others out. They are told all the same.
    den.server.ok("password", &den.luna.token, json!({ "password": "a new one entirely" })).await;
    let got = push.next().await;
    assert_eq!(got.path, "phone", "not the device it was done on");
    let notice = phone.read(&got);
    assert_eq!((notice.title.as_str(), notice.body.as_str(), notice.tag.as_str()), ("Your account on purr.example", "Your password was changed.", "security"));
    push.quiet(DELAY * 3).await;

    let notes = async |token: &str| {
        let (live, frames) = den.server.hello(token, &[], 1).await;
        let Some(FromServer::Snapshot { state: Snapshot::Account { security, .. }, .. }) = frames.into_iter().next() else { panic!() };
        (live, security)
    };
    let (mut again, found) = notes(&den.luna.token).await;
    assert_eq!(found.iter().map(|note| note.what.as_str()).collect::<Vec<_>>(), ["password"]);
    assert!(found[0].session.is_some());
    again.act(Action::SecuritySeen { n: found[0].n }).await.unwrap();
    assert!(notes(&den.luna.token).await.1.is_empty());
    // Nobody else's "seen" touches it.
    let admin = den.server.sign_up("root").await;
    den.server.app.tidy().await.unwrap();
    sqlx::query("update accounts set admin = true where name = 'root'").execute(&den.server.db).await.unwrap();
    assert!(den.server.call(Method::POST, "admin/accounts/luna/remove-second-steps", &admin, json!({})).await.0.is_success());
    let got = push.next().await;
    assert_eq!(desk.read(&got).body, "An admin of this server removed your second step.");
    let (_, signed) = den.server.login("luna", "a new one entirely").await;
    let (mut back, found) = notes(signed["session"].as_str().unwrap()).await;
    assert_eq!(found.iter().map(|note| note.what.as_str()).collect::<Vec<_>>(), ["second.removed"]);
    let mut other = Cat::new(&den.server, "nix").await;
    other.live.act(Action::SecuritySeen { n: i64::MAX }).await.unwrap();
    assert_eq!(notes(signed["session"].as_str().unwrap()).await.1.len(), 1);
    back.act(Action::SecuritySeen { n: found[0].n }).await.unwrap();
}

#[sqlx::test]
async fn a_dm_is_told_of_without_a_word_of_it(db: PgPool) {
    let mut den = Den::new(db).await;
    let bytes = |with: u8, count| ByteBuf::from(vec![with; count]);
    let mut seals = Vec::new();
    for (at, cat) in [&mut den.mochi, &mut den.luna].into_iter().enumerate() {
        let keys = AccountKeys { account: cat.id, identity: bytes(at as u8, 32), archive: bytes(at as u8 + 5, 32), signed: bytes(0, 64) };
        seals.push(Seal { account: cat.id, to: keys.archive.clone(), sealed: bytes(1, 80) });
        cat.ok(Action::KeysCreate { keys }).await;
    }
    let session = Id(sqlx::query_scalar("select id from sessions where account = $1").bind(den.mochi.id.0).fetch_one(&den.server.db).await.unwrap());
    let from = purrlor_protocol::Device { account: den.mochi.id, session, key: bytes(9, 32), identity: bytes(0, 32), signed: bytes(0, 64) };
    den.mochi.ok(Action::KeysDevice { device: from.clone(), packages: vec![], last: None }).await;
    let (space, channel) = (Id::new(), Id::new());
    den.mochi.ok(Action::DmStart { space, channel, people: vec![den.luna.id] }).await;
    den.luna.live.send(FromApp::Use { active: true, here: false, notices: true, channel: None }).await;
    let secret = Some(Box::new(Secret { body: bytes(3, 256), seals, mls: None, from, signed: bytes(0, 64) }));
    let send = |message| Action::MessageSend { space, channel, message, text: String::new(), reply: None, thread: None, poll: None, files: vec![], secret: secret.clone(), nsfw: false };
    let message = Id::new();
    den.mochi.ok(send(message)).await;
    let notice = loop {
        if let FromServer::Notice(notice) = den.luna.live.next().await {
            break notice;
        }
    };
    assert_eq!((notice.title.as_str(), notice.body.as_str(), notice.url, notice.message), ("mochi", "Sent you a message", format!("/s/{space}/{channel}"), Some(message)));
    // Unless she wants to hear nothing of it.
    den.luna.ok(Action::NotifyLevel { space, channel: None, level: Some(Level::Nothing) }).await;
    den.mochi.ok(send(Id::new())).await;
    let quiet = timeout(Duration::from_millis(500), async { loop { if let FromServer::Notice(notice) = den.luna.live.next().await { break notice } } }).await;
    assert!(quiet.is_err(), "{quiet:?}");
}

fn posted(post: Id, text: &str) -> Action {
    Action::PostCreate { post, audience: Audience::Public, text: text.into(), files: vec![], repost: None, video: None, nsfw: false, warning: String::new() }
}

fn commented(post: Id, text: &str) -> Action {
    Action::CommentCreate { post, comment: Id::new(), text: text.into(), reply: None, files: vec![] }
}

#[sqlx::test]
async fn what_happens_to_a_post_is_told_and_pushed(db: PgPool) {
    let mut den = Den::new(db).await;
    let mut service = PushService::new(&den.server).await;
    let phone = Device::new("phone");
    phone.subscribe(&den.server, &den.mochi.token).await;
    using(&mut den.mochi.live, false, None).await;
    let post = Id::new();
    den.mochi.ok(posted(post, "my ||secret|| cat")).await;
    // Gathered: two comments are one push. The first is told at once where Mochi is connected.
    den.luna.ok(commented(post, "so *sweet*")).await;
    let notice = next_notice(&mut den.mochi.live).await;
    assert_eq!((notice.title.as_str(), notice.body.as_str(), notice.url, notice.tag, notice.quiet), ("luna commented on your post", "so sweet", format!("/p/{post}"), format!("post-{post}"), false));
    den.tofu.ok(commented(post, "aww")).await;
    let push = phone.read(&service.next().await);
    assert_eq!((push.title.as_str(), push.body.as_str(), push.quiet), ("2 new on a post", "tofu: aww", false));
    assert!(push.message.is_some());
    // Likes keep to themselves, and give away nothing hidden.
    den.luna.ok(Action::PostLike { post, liked: true }).await;
    let push = phone.read(&service.next().await);
    assert_eq!((push.title.as_str(), push.tag, push.quiet), ("luna liked your post", format!("likes-{post}"), true));
    assert!(!push.body.contains("secret"), "{}", push.body);
    // However many of those there are, a comment before them isn't lost.
    sleep(GATHER).await;
    den.luna.ok(commented(post, "still here")).await;
    let count = "insert into activity (id, account, at, what, by, post) select gen_random_uuid(), $1, 0, 'like', $2, $3 from generate_series(1, 150)";
    sqlx::query(count).bind(den.mochi.id.0).bind(den.tofu.id.0).bind(post.0).execute(&den.server.db).await.unwrap();
    let push = phone.read(&service.next().await);
    assert_eq!((push.title.as_str(), push.body.as_str()), ("luna commented on your post", "still here"));
    // The next like waits much longer, and a comment doesn't wait for it.
    den.tofu.ok(Action::PostLike { post, liked: true }).await;
    den.luna.ok(commented(post, "more")).await;
    assert_eq!(phone.read(&service.next().await).title, "luna commented on your post");
    service.quiet(GATHER).await;
}

#[sqlx::test]
async fn nothing_is_pushed_of_a_post_that_was_seen_or_undone(db: PgPool) {
    let mut den = Den::new(db).await;
    let mut service = PushService::new(&den.server).await;
    let phone = Device::new("phone");
    phone.subscribe(&den.server, &den.mochi.token).await;
    let (post, comment) = (Id::new(), Id::new());
    den.mochi.ok(posted(post, "hi")).await;
    // Liked by mistake, and a comment taken back.
    den.luna.ok(Action::PostLike { post, liked: true }).await;
    den.luna.ok(Action::PostLike { post, liked: false }).await;
    den.luna.ok(Action::CommentCreate { post, comment, text: "oops".into(), reply: None, files: vec![] }).await;
    den.luna.ok(Action::CommentDelete { post, comment }).await;
    service.quiet(DELAY * 3).await;
    // Seen on another device before it went out.
    sleep(GATHER).await;
    den.luna.ok(commented(post, "look")).await;
    den.mochi.ok(Action::ActivitySeen { n: i64::MAX }).await;
    service.quiet(DELAY * 3).await;
    // At a device, that one says it and the phone stays quiet.
    sleep(GATHER).await;
    using(&mut den.mochi.live, true, None).await;
    den.luna.ok(commented(post, "again")).await;
    assert_eq!(next_notice(&mut den.mochi.live).await.body, "again");
    den.mochi.live.send(FromApp::Ping).await;
    service.quiet(DELAY * 3).await;
    // A post for fewer people by then tells nobody who can't see it.
    sleep(GATHER).await;
    let luna = Device::new("luna");
    luna.subscribe(&den.server, &den.luna.token).await;
    let post = Id::new();
    den.mochi.ok(posted(post, "hey @luna")).await;
    den.mochi.ok(Action::PostAudience { post, audience: Audience::OnlyMe }).await;
    service.quiet(DELAY * 3).await;
}

#[sqlx::test]
async fn a_report_is_told_to_who_can_deal_with_it(db: PgPool) {
    let mut den = Den::new(db).await;
    let (space, channel) = (den.space, den.channel);
    den.role("Mod", &[den.luna.id], &[Permission::ReportReview]).await;
    let message = den.said(channel, "hiss").await;
    for cat in [&mut den.mochi, &mut den.luna, &mut den.tofu] {
        using(&mut cat.live, true, None).await;
    }
    let report = Id::new();
    den.tofu.ok(Action::ReportCreate { report, about: Reported::Message { space, channel, message: message.id }, reason: String::new(), text: String::new() }).await;
    for cat in [&mut den.mochi, &mut den.luna] {
        let notice = next_notice(&mut cat.live).await;
        assert_eq!((notice.title.as_str(), notice.url), ("New report", format!("/s/{space}/reports")));
        assert!(notice.body.contains("mochi") && !notice.body.contains("hiss"), "{}", notice.body);
    }
    no_notice(&mut den.tofu.live).await;
}

#[sqlx::test]
async fn who_is_blocked_rings_nobody(db: PgPool) {
    let mut den = Den::new(db).await;
    let (space, channel) = (den.space, den.channel);
    using(&mut den.luna.live, true, None).await;
    den.luna.ok(Action::PersonBlock { account: den.tofu.id, blocked: true }).await;
    den.tofu.live.say(space, channel, "@luna hey").await;
    no_notice(&mut den.luna.live).await;
    den.mochi.live.say(space, channel, "@luna hey").await;
    next_notice(&mut den.luna.live).await;
}

async fn happened(live: &mut Live) -> Vec<Activity> {
    match live.get(Query::Activity { before: None, mentions: false }).await.unwrap() {
        Answer::Activity { activity, .. } => activity,
        other => panic!("{other:?}"),
    }
}

/// What happened, and how it begins, of what is new.
async fn new_of(live: &mut Live) -> Vec<(Happened, String)> {
    happened(live).await.into_iter().filter(|one| !one.seen).map(|one| (one.what, one.text)).collect()
}

/// Waits for the count of what is new to be this.
async fn unseen(live: &mut Live, count: i64) {
    while !matches!(live.next().await, FromServer::Now { activity: Some(now), .. } if now == count) {}
}

fn said(den: &Den, message: Id, text: &str, reply: Option<Id>) -> Action {
    Action::MessageSend { space: den.space, channel: den.channel, message, text: text.into(), reply, thread: None, poll: None, files: vec![], secret: None, nsfw: false }
}

#[sqlx::test]
async fn words_someone_listens_for(db: PgPool) {
    let mut den = Den::new(db).await;
    let hearing = |words: &[&str]| Action::HearingSet { hearing: Hearing { words: words.iter().map(|word| word.to_string()).collect(), ..Hearing::default() } };
    for bad in [&["*"][..], &[" "], &["a\u{7}b"], &["x".repeat(51).as_str()]] {
        assert_eq!(den.luna.live.act(hearing(bad)).await, Err(Code::BadRequest), "{bad:?}");
    }
    let many: Vec<String> = (0..31).map(|n| format!("word{n}")).collect();
    assert_eq!(den.luna.live.act(hearing(&many.iter().map(String::as_str).collect::<Vec<_>>())).await, Err(Code::TooLarge));
    den.luna.ok(hearing(&["tuna", " Fish  cake ", "TUNA", "nap*"])).await;
    let Ok(Answer::Hearing { hearing: now }) = den.luna.live.get(Query::Hearing {}).await else { panic!() };
    assert_eq!(now, Hearing { words: vec!["tuna".into(), "Fish cake".into(), "nap*".into()], ..Hearing::default() });
    using(&mut den.luna.live, true, None).await;
    using(&mut den.tofu.live, true, None).await;

    // As if she had been mentioned, though nobody is told that she listens.
    let message = den.said(den.channel, "who has TUNA?").await;
    assert!(message.mentions.is_empty());
    assert_eq!(next_notice(&mut den.luna.live).await.body, "who has TUNA?");
    assert_eq!(den.mentions(&den.luna.token, den.channel).await, 1);
    assert_eq!(den.mentions(&den.tofu.token, den.channel).await, 0);
    den.said(den.channel, "tunas don't count").await;
    no_notice(&mut den.luna.live).await;
    no_notice(&mut den.tofu.live).await;
    assert_eq!(new_of(&mut den.luna.live).await, [(Happened::Word, "who has TUNA?".into())]);
    let one = happened(&mut den.luna.live).await.remove(0);
    assert_eq!((one.about, one.space, one.channel), (Some(message.id), Some(den.space), Some(den.channel)));

    // Her own words tell her nothing, and an edit that takes the word out takes it off her page.
    den.luna.ok(said(&den, Id::new(), "tuna tuna tuna", None)).await;
    den.mochi.ok(Action::MessageEdit { space: den.space, channel: den.channel, message: message.id, text: "who has salmon?".into(), secret: None }).await;
    assert!(happened(&mut den.luna.live).await.is_empty());
    assert_eq!(den.mentions(&den.luna.token, den.channel).await, 0);

    // Not from a channel she can't see, and not where she wants nothing.
    let role = den.role("crew", &[], &[]).await;
    let hidden = den.hidden(role).await;
    den.said(hidden, "secret tuna").await;
    den.luna.ok(Action::NotifyLevel { space: den.space, channel: Some(den.channel), level: Some(Level::Nothing) }).await;
    den.said(den.channel, "napping").await;
    no_notice(&mut den.luna.live).await;
    // There to be found, but it isn't new.
    assert_eq!(happened(&mut den.luna.live).await.into_iter().map(|one| (one.text, one.seen)).collect::<Vec<_>>(), [("napping".into(), true)]);
}

#[sqlx::test]
async fn answers_and_mentions_are_on_the_page(db: PgPool) {
    let mut den = Den::new(db).await;
    using(&mut den.mochi.live, true, None).await;
    let first = den.said(den.channel, "anyone here?").await;
    let answer = Id::new();
    den.luna.ok(said(&den, answer, "me", Some(first.id))).await;
    assert_eq!(next_notice(&mut den.mochi.live).await.body, "me");
    den.tofu.ok(said(&den, Id::new(), "hi @mochi", Some(first.id))).await;
    unseen(&mut den.mochi.live, 2).await;
    assert_eq!(new_of(&mut den.mochi.live).await, [(Happened::Called, "hi @mochi".into()), (Happened::Answered, "me".into())]);
    assert_eq!(den.mentions(&den.mochi.token, den.channel).await, 2);
    // Answering oneself is nothing.
    den.luna.ok(said(&den, Id::new(), "and me", Some(answer))).await;
    assert!(happened(&mut den.luna.live).await.is_empty());

    // A deleted one is gone.
    den.luna.ok(Action::MessageDelete { space: den.space, channel: den.channel, message: answer }).await;
    unseen(&mut den.mochi.live, 1).await;
    // Reading the channel is enough.
    den.mochi.ok(Action::Read { space: den.space, channel: den.channel, n: i64::MAX }).await;
    unseen(&mut den.mochi.live, 0).await;
    assert_eq!(happened(&mut den.mochi.live).await.len(), 1);

    // Who leaves no longer sees what was said there.
    den.mochi.ok(said(&den, Id::new(), "@tofu bye", None)).await;
    sleep(Duration::from_millis(200)).await;
    assert_eq!(happened(&mut den.tofu.live).await.len(), 1);
    den.tofu.ok(Action::SpaceLeave { space: den.space }).await;
    assert!(happened(&mut den.tofu.live).await.is_empty());
}

#[sqlx::test]
async fn follows_and_what_one_wants_to_hear(db: PgPool) {
    let mut den = Den::new(db).await;
    using(&mut den.mochi.live, true, None).await;
    let follow = |account, following| Action::FollowPerson { account, following };
    den.luna.ok(follow(den.mochi.id, true)).await;
    let notice = next_notice(&mut den.mochi.live).await;
    assert_eq!((notice.title.as_str(), notice.url.as_str(), notice.quiet), ("luna followed you", "/u/luna", true));
    den.luna.ok(follow(den.mochi.id, true)).await;
    den.tofu.ok(follow(den.mochi.id, true)).await;
    assert_eq!(next_notice(&mut den.mochi.live).await.title, "tofu followed you");
    assert_eq!(new_of(&mut den.mochi.live).await, [(Happened::Follow, String::new()), (Happened::Follow, String::new())]);
    den.tofu.ok(follow(den.mochi.id, false)).await;
    assert_eq!(happened(&mut den.mochi.live).await.len(), 1);

    // Each switch stops the notice, and it is on the page all the same.
    den.mochi.ok(Action::HearingSet { hearing: Hearing { likes: false, comments: false, follows: false, words: vec![] } }).await;
    let post = Id::new();
    den.mochi.ok(posted(post, "my cat")).await;
    den.tofu.ok(follow(den.mochi.id, true)).await;
    den.luna.ok(Action::PostLike { post, liked: true }).await;
    den.luna.ok(commented(post, "aww")).await;
    no_notice(&mut den.mochi.live).await;
    assert_eq!(new_of(&mut den.mochi.live).await.into_iter().map(|one| one.0).collect::<Vec<_>>(), [Happened::Comment, Happened::Like, Happened::Follow, Happened::Follow]);
    den.luna.ok(commented(post, "@mochi look")).await;
    assert_eq!(next_notice(&mut den.mochi.live).await.title, "luna mentioned you in a comment");

    // Nothing more of a muted post, not even on the page.
    den.mochi.ok(Action::HearingSet { hearing: Hearing::default() }).await;
    den.mochi.ok(Action::PostMute { post, muted: true }).await;
    let Ok(Answer::Post { post: shown, .. }) = den.mochi.live.get(Query::Post { post }).await else { panic!() };
    assert!(shown.muted);
    den.luna.ok(commented(post, "hello?")).await;
    den.tofu.ok(Action::PostLike { post, liked: true }).await;
    no_notice(&mut den.mochi.live).await;
    assert!(new_of(&mut den.mochi.live).await.into_iter().all(|one| one.0 == Happened::Follow));
    den.mochi.ok(Action::PostMute { post, muted: false }).await;
    den.luna.ok(commented(post, "there you are")).await;
    assert_eq!(next_notice(&mut den.mochi.live).await.body, "there you are");
    assert_eq!(den.mochi.live.act(Action::PostMute { post: Id::new(), muted: true }).await, Err(Code::NotFound));
}

/// What someone likes to be called is in no log, and whoever looks at the Space hears of it at once. Notices go by it too.
#[sqlx::test]
async fn people_go_by_what_they_like_to_be_called(db: PgPool) {
    let mut den = Den::new(db).await;
    let (space, channel) = (den.space, den.channel);
    let (luna, mochi) = (den.luna.id, den.mochi.name.clone());
    let called = async |live: &mut Live| {
        let Answer::Members { called, .. } = live.get(Query::Members { space, after: None }).await.unwrap() else { panic!() };
        called
    };
    let like = |display: &str| Action::ProfileChange { display: Some(display.into()), bio: None, color: None, avatar: None, banner: None, page: None, style: None, plain: false };
    using(&mut den.luna.live, true, None).await;
    assert_eq!(called(&mut den.luna.live).await, []);
    let last = async |db: &PgPool| sqlx::query_scalar::<_, i64>("select last from logs where id = $1").bind(LogId::Space(space).to_string()).fetch_one(db).await.unwrap();
    let before = last(&den.server.db).await;
    den.mochi.ok(like("Mochi the Cat")).await;
    let changed = loop {
        if let FromServer::Now { faces, .. } = den.luna.live.next().await && !faces.is_empty() {
            break faces;
        }
    };
    assert_eq!(changed, std::slice::from_ref(&mochi));
    assert_eq!(called(&mut den.luna.live).await, [(den.mochi.id, "Mochi the Cat".to_owned())]);
    assert_eq!(last(&den.server.db).await, before, "nothing is written in the Space's log");

    let title = async |den: &mut Den| {
        den.mochi.live.say(space, channel, "@luna look").await;
        next_notice(&mut den.luna.live).await.title
    };
    assert_eq!(title(&mut den).await, "Mochi the Cat in #general · Cats");
    den.mochi.ok(Action::MemberNick { space, account: den.mochi.id, nick: "Boss".into() }).await;
    assert_eq!(title(&mut den).await, "Boss in #general · Cats");
    // Who is called like someone else is shown with their account.
    den.mochi.ok(Action::MemberNick { space, account: den.mochi.id, nick: "L\u{200b}una".into() }).await;
    assert_eq!(title(&mut den).await, "Luna (@mochi) in #general · Cats");
    assert_ne!(luna, den.mochi.id);
}
