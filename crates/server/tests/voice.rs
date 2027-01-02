//! Calls, with a made-up LiveKit that does what the real one is asked for here. `dev/calls.mjs` uses the real one.
#![allow(clippy::unwrap_used)]
mod common;

use std::{collections::{BTreeMap, BTreeSet}, sync::{Arc, Mutex}, time::Duration};

use axum::{Json, Router, body::Bytes, extract::{Path, State}, http::{HeaderMap, StatusCode}, routing::post};
use common::{Live, Server, server_with};
use data_encoding::{BASE64, BASE64URL_NOPAD};
use hmac::{Hmac, KeyInit, Mac};
use purrlor_protocol::*;
use purrlor_server::Livekit;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tokio::net::TcpListener;

const SECRET: &str = "a secret that is long enough";

/// Rooms, who is in them, and what the server asked for.
#[derive(Default)]
struct Fake {
    rooms: BTreeMap<String, BTreeMap<String, Value>>,
    clock: i64,
}

type Shared = Arc<Mutex<Fake>>;

async fn twirp(State(fake): State<Shared>, Path(what): Path<String>, headers: HeaderMap, body: Bytes) -> Result<Json<Value>, StatusCode> {
    let claims = claims(headers["authorization"].to_str().unwrap().trim_start_matches("Bearer "));
    let body: Value = serde_json::from_slice(&body).unwrap();
    let mut fake = fake.lock().unwrap();
    if what == "ListRooms" {
        assert_eq!(claims["video"]["roomList"], true);
        return Ok(Json(json!({ "rooms": fake.rooms.keys().map(|name| json!({ "name": name })).collect::<Vec<_>>() })));
    }
    let name = body["room"].as_str().unwrap();
    assert_eq!((&claims["video"]["roomAdmin"], &claims["video"]["room"]), (&json!(true), &json!(name)), "a token for that room");
    if what == "DeleteRoom" {
        return fake.rooms.remove(name).map(|_| Json(json!({}))).ok_or(StatusCode::NOT_FOUND);
    }
    let room = fake.rooms.get_mut(name).ok_or(StatusCode::NOT_FOUND)?;
    let who = body["identity"].as_str().unwrap_or_default();
    match what.as_str() {
        "ListParticipants" => Ok(Json(json!({ "participants": room.values().collect::<Vec<_>>() }))),
        "RemoveParticipant" => room.remove(who).map(|_| Json(json!({}))).ok_or(StatusCode::NOT_FOUND),
        "UpdateParticipant" => {
            room.get_mut(who).ok_or(StatusCode::NOT_FOUND)?["permission"] = body["permission"].clone();
            Ok(Json(json!({})))
        }
        other => panic!("{other}"),
    }
}

fn sign(secret: &str, claims: &Value) -> String {
    let text = format!("{}.{}", BASE64URL_NOPAD.encode(b"{\"alg\":\"HS256\"}"), BASE64URL_NOPAD.encode(claims.to_string().as_bytes()));
    let mut hash = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
    hash.update(text.as_bytes());
    format!("{text}.{}", BASE64URL_NOPAD.encode(&hash.finalize().into_bytes()))
}

/// What a token says, once it is known to be signed with the secret.
fn claims(token: &str) -> Value {
    let (text, given) = token.rsplit_once('.').unwrap();
    let mut hash = Hmac::<Sha256>::new_from_slice(SECRET.as_bytes()).unwrap();
    hash.update(text.as_bytes());
    hash.verify_slice(&BASE64URL_NOPAD.decode(given.as_bytes()).unwrap()).unwrap();
    serde_json::from_slice(&BASE64URL_NOPAD.decode(text.split_once('.').unwrap().1.as_bytes()).unwrap()).unwrap()
}

struct Cat {
    id: Id,
    name: String,
    token: String,
    live: Live,
}

struct Den {
    server: Server,
    fake: Shared,
    space: Id,
    talk: Id,
    mochi: Cat,
    luna: Cat,
}

async fn cat(server: &Server, name: &str) -> Cat {
    let token = server.sign_up(name).await;
    let (live, frames) = server.hello(&token, &[], 0).await;
    let FromServer::Snapshot { state: Snapshot::Account { account, .. }, .. } = &frames[0] else { panic!("{frames:?}") };
    Cat { id: account.id, name: account.name.clone(), token, live }
}

fn voice(space: Id, channel: Id, name: &str, rules: Vec<Rule>) -> Action {
    Action::ChannelCreate { space, channel, name: name.into(), kind: Kind::Voice, parent: None, rules }
}

fn hidden(space: Id) -> Vec<Rule> {
    vec![Rule { role: space, allow: Permissions::default(), deny: [Permission::ChannelSee].into() }]
}

impl Den {
    async fn new(db: PgPool) -> Self {
        let fake = Shared::default();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let inside = format!("http://{}", listener.local_addr().unwrap()).parse().unwrap();
        let router = Router::new().route("/twirp/livekit.RoomService/{what}", post(twirp)).with_state(fake.clone());
        tokio::spawn(async move { axum::serve(listener, router).await });
        let server = server_with(db, |config| config.voice = Some(Livekit { address: "wss://calls.purr.example".parse().unwrap(), inside, key: "key".into(), secret: SECRET.into() })).await;
        let (mut mochi, mut luna) = (cat(&server, "mochi").await, cat(&server, "luna").await);
        let (space, _) = mochi.live.space().await;
        let talk = Id::new();
        mochi.live.act(voice(space, talk, "talk", vec![])).await.unwrap();
        luna.live.act(Action::SpaceJoin { space, invite: None, server: None }).await.unwrap();
        Self { server, fake, space, talk, mochi, luna }
    }

    async fn news(&self, event: &str, room: Id, sid: &str) -> StatusCode {
        let body = json!({ "event": event, "room": { "name": room.to_string() }, "participant": { "sid": sid, "identity": "x" } }).to_string();
        let token = sign(SECRET, &json!({ "iss": "key", "exp": 4_000_000_000_i64, "sha256": BASE64.encode(&Sha256::digest(body.as_bytes())) }));
        self.tell(&token, body).await
    }

    async fn leave(&self, token: &str) -> StatusCode {
        self.server.http.post(format!("http://{}/api/v1/voice/leave", self.server.address)).bearer_auth(token).json(&json!({ "channel": self.talk })).send().await.unwrap().status()
    }

    async fn tell(&self, token: &str, body: String) -> StatusCode {
        self.server.http.post(format!("http://{}/api/v1/voice/news", self.server.address)).header("authorization", token).body(body).send().await.unwrap().status()
    }

    /// Goes into a call as an app would: with what the server gave them.
    async fn enter(&self, cat: &mut Cat, room: Id) {
        let Answer::Voice { address, token } = cat.live.get(Query::Voice { space: self.space, channel: room }).await.unwrap() else { panic!() };
        assert_eq!(address, "wss://calls.purr.example");
        self.arrive(&token);
        self.news("participant_joined", room, "").await;
    }

    fn arrive(&self, token: &str) {
        let claims = claims(token);
        let mut fake = self.fake.lock().unwrap();
        fake.clock += 1;
        let (who, video, at) = (claims["sub"].as_str().unwrap().to_owned(), &claims["video"], fake.clock);
        assert_eq!((&video["roomJoin"], &video["canPublishData"]), (&json!(true), &json!(video["canPublishSources"].as_array().unwrap().contains(&json!("microphone")))));
        let person = json!({ "sid": format!("PA_{at}"), "identity": who, "state": "ACTIVE", "joined_at": at.to_string(), "permission": { "can_publish": video["canPublish"], "can_publish_sources": upper(&video["canPublishSources"]) } });
        fake.rooms.entry(video["room"].as_str().unwrap().into()).or_default().insert(who, person);
    }

    fn inside(&self, room: Id) -> BTreeSet<String> {
        self.fake.lock().unwrap().rooms.get(&room.to_string()).map(|room| room.keys().cloned().collect()).unwrap_or_default()
    }

    /// Waits until LiveKit has these people in a room.
    async fn holds(&self, room: Id, people: &[&Cat]) {
        let wanted: BTreeSet<String> = people.iter().map(|cat| cat.id.to_string()).collect();
        for _ in 0..200 {
            if self.inside(room) == wanted {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(self.inside(room), wanted);
    }

    fn sends(&self, room: Id, cat: &Cat) -> Vec<String> {
        let fake = self.fake.lock().unwrap();
        serde_json::from_value(fake.rooms[&room.to_string()][&cat.id.to_string()]["permission"]["can_publish_sources"].clone()).unwrap()
    }

    /// Who someone new to the Space's state is told is in a call.
    async fn seen_by(&self, cat: &Cat) -> Vec<(Id, String)> {
        let (_live, mut frames) = self.server.hello(&cat.token, &[], 1).await;
        let Some(FromServer::Snapshot { state: Snapshot::Space { calls, .. }, .. }) = frames.pop() else { panic!() };
        calls.into_iter().map(|person| (person.channel, person.name)).collect()
    }
}

fn upper(sources: &Value) -> Vec<String> {
    sources.as_array().unwrap().iter().map(|source| source.as_str().unwrap().to_uppercase()).collect()
}

/// The next events about calls, in order.
async fn heard(cat: &mut Cat, count: usize) -> Vec<Change> {
    let mut found = Vec::new();
    while found.len() < count {
        if let FromServer::Batch { events, .. } = cat.live.next().await {
            found.extend(events.iter().filter_map(Event::change).filter(|change| change.call().is_some()));
        }
    }
    found
}

fn joined(channel: Id, cat: &Cat) -> Change {
    Change::VoiceJoined(InCall { channel, account: cat.id, name: cat.name.clone(), muted: false, deaf: false, screen: false })
}

#[sqlx::test]
async fn everyone_sees_who_is_muted(db: PgPool) {
    let mut den = Den::new(db).await;
    let (space, talk) = (den.space, den.talk);
    let mut mochi = std::mem::replace(&mut den.mochi, cat(&den.server, "spare").await);
    let state = |muted, deaf, screen| Action::VoiceState { space, channel: talk, muted, deaf, screen };
    let say = |muted, deaf| state(muted, deaf, false);
    assert_eq!(mochi.live.act(say(true, false)).await, Err(Code::NotFound), "in no call");
    den.enter(&mut mochi, talk).await;
    assert_eq!(heard(&mut den.luna, 1).await, [joined(talk, &mochi)]);
    let now = |muted, deaf, screen| Change::VoiceJoined(InCall { channel: talk, account: mochi.id, name: mochi.name.clone(), muted, deaf, screen });
    let (muted, deaf, shares) = (now(true, false, false), now(true, true, false), now(true, true, true));
    mochi.live.act(say(true, false)).await.expect("they say so themself");
    // Said twice it is no news.
    mochi.live.act(say(true, false)).await.expect("nothing to do");
    mochi.live.act(say(true, true)).await.expect("and hear nobody");
    mochi.live.act(state(true, true, true)).await.expect("and shares a screen");
    assert_eq!(heard(&mut den.luna, 3).await, [muted, deaf, shares]);
    // Whoever comes later is told too.
    let (_live, mut frames) = den.server.hello(&den.luna.token, &[], 1).await;
    let Some(FromServer::Snapshot { state: Snapshot::Space { calls, .. }, .. }) = frames.pop() else { panic!() };
    assert_eq!(calls.iter().map(|person| (person.muted, person.deaf, person.screen)).collect::<Vec<_>>(), [(true, true, true)]);
    // Nobody says it for a call they aren't in, and the next call begins anew.
    assert_eq!(den.luna.live.act(say(true, false)).await, Err(Code::NotFound));
    den.leave(&mochi.token).await;
    assert_eq!(heard(&mut den.luna, 1).await, [Change::VoiceLeft { channel: talk, account: mochi.id }]);
    den.enter(&mut mochi, talk).await;
    assert_eq!(heard(&mut den.luna, 1).await, [joined(talk, &mochi)]);
}

#[sqlx::test]
async fn everyone_hears_who_comes_and_goes(db: PgPool) {
    let mut den = Den::new(db).await;
    let (space, talk) = (den.space, den.talk);
    let mut mochi = std::mem::replace(&mut den.mochi, cat(&den.server, "spare").await);
    den.enter(&mut mochi, talk).await;
    assert_eq!(heard(&mut den.luna, 1).await, [joined(talk, &mochi)]);
    assert_eq!(den.seen_by(&mochi).await, [(talk, mochi.name.clone())]);
    // The same news again says nothing new.
    den.news("participant_joined", talk, "").await;
    // LiveKit says they left while it still lists them.
    let sid = den.fake.lock().unwrap().rooms[&talk.to_string()][&mochi.id.to_string()]["sid"].as_str().unwrap().to_owned();
    den.news("participant_left", talk, &sid).await;
    assert_eq!(heard(&mut den.luna, 1).await, [Change::VoiceLeft { channel: talk, account: mochi.id }]);
    assert!(den.seen_by(&mochi).await.is_empty());
    let _ = space;
}

#[sqlx::test]
async fn news_has_to_be_signed(db: PgPool) {
    let den = Den::new(db).await;
    let body = json!({ "event": "participant_joined", "room": { "name": den.talk.to_string() } }).to_string();
    let sha = BASE64.encode(&Sha256::digest(body.as_bytes()));
    let far = 4_000_000_000_i64;
    for (secret, claims) in [
        ("another secret", json!({ "iss": "key", "exp": far, "sha256": sha })),
        (SECRET, json!({ "iss": "other", "exp": far, "sha256": sha })),
        (SECRET, json!({ "iss": "key", "exp": 5, "sha256": sha })),
        (SECRET, json!({ "iss": "key", "exp": far, "sha256": "of something else" })),
        // What apps are given is signed with the same secret, and isn't this.
        (SECRET, json!({ "iss": "key", "exp": far, "sub": "x", "video": { "roomJoin": true } })),
    ] {
        assert_eq!(den.tell(&sign(secret, &claims), body.clone()).await, StatusCode::FORBIDDEN, "{claims}");
    }
    assert_eq!(den.tell("", body.clone()).await, StatusCode::FORBIDDEN);
    assert_eq!(den.tell(&sign(SECRET, &json!({ "iss": "key", "exp": far, "sha256": sha })), body).await, StatusCode::OK);
}

#[sqlx::test]
async fn only_those_who_may_get_in(db: PgPool) {
    let mut den = Den::new(db).await;
    let (space, talk) = (den.space, den.talk);
    let (secret, text) = (Id::new(), Id::new());
    den.mochi.live.act(voice(space, secret, "secret", hidden(space))).await.unwrap();
    den.mochi.live.act(common::channel_create(space, text, "text")).await.unwrap();
    let ask = |channel| Query::Voice { space, channel };
    assert_eq!(den.luna.live.get(ask(secret)).await, Err(Code::NotFound));
    assert_eq!(den.luna.live.get(ask(text)).await, Err(Code::BadRequest));
    let mut tofu = cat(&den.server, "tofu").await;
    assert_eq!(tofu.live.get(ask(talk)).await, Err(Code::NotFound), "not in the Space");

    // No camera for Member there.
    den.mochi.live.act(Action::ChannelRole { space, channel: talk, role: space, allow: Permissions::default(), deny: [Permission::VoiceVideo].into(), clear: Permissions::default() }).await.unwrap();
    let Answer::Voice { token, .. } = den.luna.live.get(ask(talk)).await.unwrap() else { panic!() };
    let said = claims(&token);
    assert_eq!(said["video"]["canPublishSources"], json!(["microphone", "screen_share", "screen_share_audio"]));
    assert_eq!((said["sub"].as_str(), said["name"].as_str(), said["video"]["room"].as_str()), (Some(&*den.luna.id.to_string()), Some(&*den.luna.name), Some(&*talk.to_string())));
    assert!(said["exp"].as_i64().unwrap() - said["nbf"].as_i64().unwrap() <= 610);

    den.mochi.live.act(Action::ChannelRole { space, channel: talk, role: space, allow: Permissions::default(), deny: [Permission::VoiceJoin].into(), clear: Permissions::default() }).await.unwrap();
    assert_eq!(den.luna.live.get(ask(talk)).await, Err(Code::Forbidden));
}

#[sqlx::test]
async fn nobody_hears_of_a_call_they_cant_see(db: PgPool) {
    let mut den = Den::new(db).await;
    let (space, secret) = (den.space, Id::new());
    den.mochi.live.act(voice(space, secret, "secret", hidden(space))).await.unwrap();
    let mut mochi = std::mem::replace(&mut den.mochi, cat(&den.server, "spare").await);
    let before = den.luna.live.get(Query::Members { space, after: None }).await;
    assert!(before.is_ok());
    den.enter(&mut mochi, secret).await;
    assert_eq!(heard(&mut mochi, 1).await, [joined(secret, &mochi)]);
    assert!(den.seen_by(&den.luna).await.is_empty(), "nor in a fresh copy");
    // Nor by catching up from before it.
    let (_live, frames) = den.server.hello(&den.luna.token, &[], 1).await;
    let FromServer::Snapshot { at, .. } = frames[1] else { panic!() };
    let (_live, frames) = den.server.hello(&den.luna.token, &[(LogId::Space(space), Position { n: at.n - 1, ..at })], 1).await;
    assert!(matches!(&frames[1], FromServer::Batch { events, .. } if events.is_empty()), "{frames:?}");
    // The first thing Luna hears of it is when it is shown to them, with who is in it.
    den.mochi = mochi;
    den.mochi.live.act(Action::ChannelRole { space, channel: secret, role: space, allow: Permissions::default(), deny: Permissions::default(), clear: [Permission::ChannelSee].into() }).await.unwrap();
    assert_eq!(heard(&mut den.luna, 1).await, [joined(secret, &den.mochi)]);
    // Hidden again: they are put out of nothing, and hear nothing of who leaves.
    den.mochi.live.act(Action::ChannelRole { space, channel: secret, role: space, allow: Permissions::default(), deny: [Permission::ChannelSee].into(), clear: Permissions::default() }).await.unwrap();
    den.fake.lock().unwrap().rooms.clear();
    den.news("room_finished", secret, "").await;
    assert_eq!(heard(&mut den.mochi, 1).await, [Change::VoiceLeft { channel: secret, account: den.mochi.id }]);
    let mut kinds = Vec::new();
    den.luna.live.send(FromApp::Ping).await;
    loop {
        match den.luna.live.next().await {
            FromServer::Batch { events, .. } => kinds.extend(events.into_iter().map(|event| event.kind)),
            FromServer::Pong => break,
            _ => {}
        }
    }
    assert_eq!(kinds, ["channel.deleted"]);
}

#[sqlx::test]
async fn losing_the_right_to_be_there_ends_it(db: PgPool) {
    let mut den = Den::new(db).await;
    let (space, talk) = (den.space, den.talk);
    let mut luna = std::mem::replace(&mut den.luna, cat(&den.server, "spare").await);
    let nothing = Permissions::default;
    let (spot, back) = (|deny: Permissions, clear: Permissions| Action::ChannelRole { space, channel: talk, role: space, allow: nothing(), deny, clear }, luna.id);
    for (take, give) in [
        (spot([Permission::VoiceJoin].into(), nothing()), Some(spot(nothing(), [Permission::VoiceJoin].into()))),
        (spot([Permission::ChannelSee].into(), nothing()), Some(spot(nothing(), [Permission::ChannelSee].into()))),
        (Action::MemberTimeout { space, account: back, minutes: 5, reason: String::new() }, Some(Action::MemberTimeout { space, account: back, minutes: 0, reason: String::new() })),
        (Action::MemberKick { space, account: back, reason: String::new() }, None),
    ] {
        den.enter(&mut luna, talk).await;
        assert_eq!(heard(&mut den.mochi, 1).await, [joined(talk, &luna)]);
        den.mochi.live.act(take.clone()).await.unwrap();
        den.holds(talk, &[]).await;
        assert_eq!(heard(&mut den.mochi, 1).await, [Change::VoiceLeft { channel: talk, account: luna.id }], "{take:?}");
        if let Some(give) = give {
            den.mochi.live.act(give).await.unwrap();
        }
    }
    // A token from before the kick still opens LiveKit's door, and is of no use.
    luna.live.act(Action::SpaceJoin { space, invite: None, server: None }).await.unwrap();
    let Answer::Voice { token, .. } = luna.live.get(Query::Voice { space, channel: talk }).await.unwrap() else { panic!() };
    den.mochi.live.act(Action::MemberBan { space, account: luna.id, reason: String::new() }).await.unwrap();
    den.arrive(&token);
    den.news("participant_joined", talk, "").await;
    den.holds(talk, &[]).await;
    assert!(den.seen_by(&den.mochi).await.is_empty());
}

#[sqlx::test]
async fn an_account_is_in_one_call(db: PgPool) {
    let mut den = Den::new(db).await;
    let (space, talk, music) = (den.space, den.talk, Id::new());
    den.mochi.live.act(voice(space, music, "music", vec![])).await.unwrap();
    let mut luna = std::mem::replace(&mut den.luna, cat(&den.server, "spare").await);
    den.enter(&mut luna, talk).await;
    den.enter(&mut luna, music).await;
    den.holds(talk, &[]).await;
    den.holds(music, &[&luna]).await;
    assert_eq!(heard(&mut den.mochi, 3).await, [joined(talk, &luna), Change::VoiceLeft { channel: talk, account: luna.id }, joined(music, &luna)]);
    // Late news about the call they left doesn't take them back there.
    den.fake.lock().unwrap().rooms.entry(talk.to_string()).or_default().insert(luna.id.to_string(), json!({ "sid": "PA_old", "identity": luna.id.to_string(), "state": "ACTIVE", "joined_at": "1" }));
    den.news("participant_left", talk, "PA_other").await;
    den.holds(talk, &[]).await;
    den.holds(music, &[&luna]).await;
    assert_eq!(den.seen_by(&luna).await, [(music, luna.name.clone())]);
}

#[sqlx::test]
async fn an_app_that_closes_can_say_so(db: PgPool) {
    let mut den = Den::new(db).await;
    let mut luna = std::mem::replace(&mut den.luna, cat(&den.server, "spare").await);
    den.enter(&mut luna, den.talk).await;
    den.holds(den.talk, &[&luna]).await;
    assert_eq!(den.leave("").await, StatusCode::UNAUTHORIZED);
    assert_eq!(den.leave(&den.mochi.token).await, StatusCode::NO_CONTENT);
    tokio::time::sleep(Duration::from_millis(100)).await;
    den.holds(den.talk, &[&luna]).await;
    assert_eq!(den.leave(&luna.token).await, StatusCode::NO_CONTENT);
    den.holds(den.talk, &[]).await;
}

#[sqlx::test]
async fn moderators_can_mute_move_and_remove(db: PgPool) {
    let mut den = Den::new(db).await;
    let (space, talk, music) = (den.space, den.talk, Id::new());
    den.mochi.live.act(voice(space, music, "music", vec![])).await.unwrap();
    let mut luna = std::mem::replace(&mut den.luna, cat(&den.server, "spare").await);
    let mute = |muted| Action::VoiceMute { space, account: luna.id, muted };
    let to = |channel| Action::VoiceMove { space, account: luna.id, channel };
    let (muted, unmuted, moved, removed, nowhere) = (mute(true), mute(false), to(Some(music)), to(None), to(Some(Id::new())));
    assert_eq!(den.mochi.live.act(moved.clone()).await, Err(Code::NotFound), "in no call");
    den.enter(&mut luna, talk).await;
    assert_eq!(heard(&mut den.mochi, 1).await.len(), 1);

    // Someone without the permissions can't, and nobody can to an owner.
    let mut tofu = cat(&den.server, "tofu").await;
    tofu.live.act(Action::SpaceJoin { space, invite: None, server: None }).await.unwrap();
    for action in [&muted, &moved, &removed] {
        assert_eq!(tofu.live.act(action.clone()).await, Err(Code::Forbidden), "{action:?}");
    }
    let role = Id::new();
    den.mochi.live.act(Action::RoleCreate { space, role, name: "Mod".into(), color: String::new(), can: [Permission::VoiceMute, Permission::VoiceMove].into() }).await.unwrap();
    den.mochi.live.act(Action::MemberRole { space, account: tofu.id, role, has: true }).await.unwrap();
    assert_eq!(tofu.live.act(Action::VoiceMute { space, account: den.mochi.id, muted: true }).await, Err(Code::Forbidden));

    tofu.live.act(muted.clone()).await.unwrap();
    for _ in 0..200 {
        if !den.sends(talk, &luna).contains(&"MICROPHONE".to_owned()) { break; }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(den.sends(talk, &luna), ["CAMERA", "SCREEN_SHARE", "SCREEN_SHARE_AUDIO"]);
    let Answer::Members { members, .. } = tofu.live.get(Query::Members { space, after: None }).await.unwrap() else { panic!() };
    assert_eq!(members.iter().filter(|member| member.muted).map(|member| member.account).collect::<Vec<_>>(), [luna.id]);
    // Leaving the Space and coming back is no way out of it.
    luna.live.act(Action::SpaceLeave { space }).await.unwrap();
    den.holds(talk, &[]).await;
    luna.live.act(Action::SpaceJoin { space, invite: None, server: None }).await.unwrap();
    den.enter(&mut luna, talk).await;
    den.holds(talk, &[&luna]).await;
    assert_eq!(den.sends(talk, &luna), ["CAMERA", "SCREEN_SHARE", "SCREEN_SHARE_AUDIO"]);
    tofu.live.act(unmuted).await.unwrap();
    for _ in 0..200 {
        if den.sends(talk, &luna).contains(&"MICROPHONE".to_owned()) { break; }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(den.sends(talk, &luna).contains(&"MICROPHONE".to_owned()));

    assert_eq!(tofu.live.act(nowhere).await, Err(Code::NotFound));
    tofu.live.act(moved.clone()).await.unwrap();
    loop {
        if let FromServer::Move { space: there, channel } = luna.live.next().await {
            assert_eq!((there, channel), (space, music));
            break;
        }
    }
    // Not to where they couldn't go themselves.
    den.mochi.live.act(Action::ChannelRole { space, channel: music, role: space, allow: Permissions::default(), deny: [Permission::VoiceJoin].into(), clear: Permissions::default() }).await.unwrap();
    assert_eq!(tofu.live.act(moved).await, Err(Code::Forbidden));
    tofu.live.act(removed).await.unwrap();
    den.holds(talk, &[]).await;
    let Answer::Audit { lines, .. } = den.mochi.live.get(Query::Audit { space, before: None }).await.unwrap() else { panic!() };
    let did: Vec<&str> = lines.iter().map(|line| line.action.as_str()).filter(|action| action.starts_with("voice.")).collect();
    assert_eq!(did, ["voice.remove", "voice.move", "voice.unmute", "voice.mute"]);
}

#[sqlx::test]
async fn deleting_a_channel_or_a_space_ends_its_calls(db: PgPool) {
    let mut den = Den::new(db).await;
    let (space, talk, music) = (den.space, den.talk, Id::new());
    den.mochi.live.act(voice(space, music, "music", vec![])).await.unwrap();
    let mut luna = std::mem::replace(&mut den.luna, cat(&den.server, "spare").await);
    den.enter(&mut luna, talk).await;
    assert_eq!(heard(&mut den.mochi, 1).await.len(), 1);
    den.mochi.live.act(Action::ChannelDelete { space, channel: talk }).await.unwrap();
    den.holds(talk, &[]).await;
    den.enter(&mut luna, music).await;
    assert_eq!(heard(&mut den.mochi, 1).await, [joined(music, &luna)]);
    den.mochi.live.act(Action::SpaceDelete { space }).await.unwrap();
    den.holds(music, &[]).await;
}

#[sqlx::test]
async fn an_admin_switches_them_off_and_on(db: PgPool) {
    let mut den = Den::new(db).await;
    let (talk, space) = (den.talk, den.space);
    let mut luna = std::mem::replace(&mut den.luna, cat(&den.server, "tofu").await);
    den.enter(&mut luna, talk).await;
    den.holds(talk, &[&luna]).await;
    assert!(purrlor_server::make_admin(&den.server.db, "mochi", true).await.unwrap());
    let set = async |den: &Den, on: bool| {
        let answer = den.server.http.patch(format!("http://{}/api/v1/admin/settings", den.server.address)).bearer_auth(&den.mochi.token).json(&json!({ "calls": on })).send().await.unwrap();
        assert_eq!(answer.status(), 200);
    };
    set(&den, false).await;
    den.holds(talk, &[]).await;
    assert!(den.seen_by(&luna).await.is_empty());
    let live = &mut den.server.hello(&luna.token, &[], 1).await.0;
    assert_eq!(live.get(Query::Voice { space, channel: talk }).await.unwrap_err(), Code::NotFound);
    set(&den, true).await;
    (luna.live, _) = den.server.hello(&luna.token, &[], 1).await;
    den.enter(&mut luna, talk).await;
    den.holds(talk, &[&luna]).await;
}

#[sqlx::test]
async fn without_livekit_there_are_no_calls(db: PgPool) {
    let server = common::server(db).await;
    let mut mochi = cat(&server, "mochi").await;
    let (space, _) = mochi.live.space().await;
    let talk = Id::new();
    mochi.live.act(voice(space, talk, "talk", vec![])).await.unwrap();
    assert_eq!(mochi.live.get(Query::Voice { space, channel: talk }).await, Err(Code::NotFound));
    let mut live = server.live().await;
    live.hello(&mochi.token, &[]).await;
    assert!(matches!(live.next().await, FromServer::Welcome { features, .. } if features.iter().all(|feature| feature != "voice")));
    let answer = server.http.post(format!("http://{}/api/v1/voice/news", server.address)).body("{}").send().await.unwrap();
    assert_eq!(answer.status(), StatusCode::NOT_FOUND);
}
