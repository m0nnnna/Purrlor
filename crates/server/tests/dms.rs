//! DMs as the server sees them: who may start one, that it is sealed to exactly the people and devices there
//! are, and an account's keys. The server can't read a message, so these are made of made-up bytes.
#![allow(clippy::unwrap_used)]
mod common;

use common::{Live, PASSWORD, Server, channel_create, png, server, upload};
use purrlor_protocol::*;
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;

fn bytes(with: u8, count: usize) -> ByteBuf {
    ByteBuf::from(vec![with; count])
}

struct Cat {
    id: Id,
    session: Id,
    token: String,
    keys: AccountKeys,
    live: Live,
}

impl Cat {
    async fn new(server: &Server, name: &str, seed: u8) -> Self {
        let token = server.sign_up(name).await;
        let mut cat = Self::on(server, token, seed).await;
        cat.ok(Action::KeysCreate { keys: cat.keys.clone() }).await;
        cat.register(seed).await;
        cat
    }

    async fn on(server: &Server, token: String, seed: u8) -> Self {
        let mut live = server.live().await;
        live.hello(&token, &[]).await;
        let FromServer::Welcome { session, .. } = live.next().await else { panic!() };
        let FromServer::Snapshot { state: Snapshot::Account { account, .. }, .. } = live.next().await else { panic!() };
        let keys = AccountKeys { account: account.id, identity: bytes(seed, 32), archive: bytes(seed + 1, 32), signed: bytes(0, 64) };
        Self { id: account.id, session, token, keys, live }
    }

    /// Another device of theirs, which has the secret already.
    async fn again(&self, server: &Server, name: &str, seed: u8) -> Self {
        let (_, made) = server.login(name, PASSWORD).await;
        let mut other = Self::on(server, made["session"].as_str().unwrap().into(), self.keys.identity[0]).await;
        other.register(seed).await;
        other
    }

    fn device(&self, seed: u8) -> Device {
        Device { account: self.id, session: self.session, key: bytes(seed, 32), identity: self.keys.identity.clone(), signed: bytes(0, 64) }
    }

    async fn register(&mut self, seed: u8) {
        self.ok(Action::KeysDevice { device: self.device(seed), packages: vec![bytes(seed, 10), bytes(seed, 11)], last: Some(bytes(seed, 99)) }).await;
    }

    async fn ok(&mut self, action: Action) -> i64 {
        let what = format!("{action:?}");
        self.live.act(action).await.unwrap_or_else(|code| panic!("{what}: {code:?}"))
    }

    async fn no(&mut self, action: Action, code: Code) {
        let what = format!("{action:?}");
        assert_eq!(self.live.act(action).await, Err(code), "{what}");
    }

    async fn keys(&mut self) -> MyKeys {
        match self.live.get(Query::Keys {}).await {
            Ok(Answer::Keys(keys)) => keys,
            other => panic!("{other:?}"),
        }
    }

    /// Everyone's devices with the length of the key package each gave, and the group's number.
    async fn devices(&mut self, space: Id, claim: bool) -> (Vec<(Id, usize)>, i64) {
        match self.live.get(Query::DmKeys { space, claim }).await {
            Ok(Answer::DmKeys { people, group, .. }) => (people.into_iter().flat_map(|person| person.devices).map(|device| (device.device.session, device.package.map_or(0, |package| package.len()))).collect(), group),
            other => panic!("{other:?}"),
        }
    }

    /// The names of the Spaces and DMs they are in, as if they had just arrived: a DM's are its people.
    async fn dms(&self, server: &Server) -> Vec<(Space, Vec<Channel>)> {
        let mut live = server.live().await;
        live.hello(&self.token, &[]).await;
        let (_, first) = (live.next().await, live.next().await);
        let FromServer::Snapshot { state: Snapshot::Account { spaces, .. }, .. } = first else { panic!("{first:?}") };
        let mut found = Vec::new();
        for _ in spaces {
            let FromServer::Snapshot { state: Snapshot::Space { space, channels, .. }, .. } = live.next().await else { panic!() };
            if space.dm.is_some() {
                found.push((space, channels));
            }
        }
        found
    }

    fn secret(&self, seed: u8, to: &[&Cat], mls: Option<Mls>) -> Option<Box<Secret>> {
        let seals = to.iter().map(|cat| Seal { account: cat.id, to: cat.keys.archive.clone(), sealed: bytes(1, 80) }).collect();
        Some(Box::new(Secret { body: bytes(9, 256), seals, mls, from: self.device(seed), signed: bytes(0, 64) }))
    }
}

/// Mochi, Luna and Tofu, who share a Space.
struct Den {
    server: Server,
    space: Id,
    channel: Id,
    mochi: Cat,
    luna: Cat,
    tofu: Cat,
}

const MOCHI: u8 = 10;
const LUNA: u8 = 20;
const TOFU: u8 = 30;

impl Den {
    async fn new(db: PgPool) -> Self {
        let server = server(db).await;
        let mut mochi = Cat::new(&server, "mochi", MOCHI).await;
        let (space, channel) = mochi.live.space().await;
        let (mut luna, mut tofu) = (Cat::new(&server, "luna", LUNA).await, Cat::new(&server, "tofu", TOFU).await);
        for cat in [&mut luna, &mut tofu] {
            cat.ok(Action::SpaceJoin { space, invite: None, server: None }).await;
        }
        Self { server, space, channel, mochi, luna, tofu }
    }

    /// Mochi's DM with Luna, or with both.
    async fn dm(&mut self, both: bool) -> (Id, Id) {
        let (space, channel) = (Id::new(), Id::new());
        let mut people = vec![self.luna.id];
        people.extend(both.then_some(self.tofu.id));
        self.mochi.ok(Action::DmStart { space, channel, people }).await;
        (space, channel)
    }
}

fn say(space: Id, channel: Id, text: &str, secret: Option<Box<Secret>>) -> Action {
    Action::MessageSend { space, channel, message: Id::new(), text: text.into(), reply: None, thread: None, poll: None, files: vec![], secret, nsfw: false }
}

fn mls(group: i64, starts: Option<&[Id]>) -> Option<Mls> {
    Some(Mls { group, message: bytes(5, 100), starts: starts.map(|sessions| Starts { welcome: bytes(6, 500), sessions: sessions.to_vec() }) })
}

#[sqlx::test]
async fn two_people_have_one_dm_whoever_starts_it(db: PgPool) {
    let mut den = Den::new(db).await;
    let (space, channel) = den.dm(false).await;
    // Both start one, and the first one is found.
    den.mochi.ok(Action::DmStart { space, channel, people: vec![den.luna.id] }).await;
    den.luna.ok(Action::DmStart { space: Id::new(), channel: Id::new(), people: vec![den.mochi.id] }).await;
    for cat in [&den.mochi, &den.luna] {
        let dms = cat.dms(&den.server).await;
        assert_eq!(dms.len(), 1);
        let dm = dms[0].0.dm.clone().unwrap();
        let names: Vec<_> = dm.people.iter().map(|person| person.name.as_str()).collect();
        assert!(dm.pair && names.len() == 2 && names.contains(&"@mochi:purr.example") && names.contains(&"@luna:purr.example"), "{names:?}");
        assert_eq!((dms[0].0.id, dms[0].1[0].id, dms[0].1.len()), (space, channel, 1));
    }
    assert!(den.tofu.dms(&den.server).await.is_empty());
    den.tofu.no(say(space, channel, "", den.tofu.secret(TOFU, &[&den.mochi, &den.luna], None)), Code::NotFound).await;
    assert_eq!(den.tofu.live.get(Query::DmKeys { space, claim: true }).await, Err(Code::NotFound));

    // Anyone, whether they share a Space or not, but for people without keys and people who blocked them.
    let mut stranger = Cat::new(&den.server, "stranger", 40).await;
    let to = |people: Vec<Id>| Action::DmStart { space: Id::new(), channel: Id::new(), people };
    stranger.ok(to(vec![den.luna.id])).await;
    assert_eq!(den.luna.dms(&den.server).await.len(), 2);
    den.luna.ok(to(vec![den.mochi.id, stranger.id])).await;
    let keyless = Cat::on(&den.server, den.server.sign_up("keyless").await, 50).await;
    den.mochi.no(to(vec![keyless.id]), Code::NotFound).await;
    den.mochi.no(to(vec![Id::new()]), Code::NotFound).await;
    den.tofu.ok(Action::PersonBlock { account: stranger.id, blocked: true }).await;
    stranger.no(to(vec![den.tofu.id]), Code::Forbidden).await;
    for people in [vec![], vec![den.mochi.id], vec![den.luna.id, den.luna.id]] {
        den.mochi.no(Action::DmStart { space: Id::new(), channel: Id::new(), people }, Code::BadRequest).await;
    }
}

#[sqlx::test]
async fn nobody_runs_a_dm(db: PgPool) {
    let mut den = Den::new(db).await;
    for both in [false, true] {
        let (space, channel) = den.dm(both).await;
        let (role, account) = (Id::new(), den.luna.id);
        for action in [
            Action::SpaceChange { space, name: None, description: Some("ours".into()), public: None, icon: None },
            Action::SpaceChange { space, name: Some("ours".into()), description: None, public: Some(true), icon: None },
            Action::SpaceGive { space, account },
            Action::SpaceDelete { space },
            channel_create(space, Id::new(), "more"),
            Action::ChannelChange { space, channel, name: Some("x".into()), topic: None, slowmode: None, nsfw: None, no_players: None, icon: None },
            Action::ChannelDelete { space, channel },
            Action::RoleCreate { space, role, name: "boss".into(), color: String::new(), can: [Permission::Admin].into() },
            Action::MemberKick { space, account, reason: String::new() },
            Action::MemberBan { space, account, reason: String::new() },
            Action::MemberTimeout { space, account, minutes: 5, reason: String::new() },
            Action::InviteCreate { space, invite: Id::new(), uses: None, hours: None },
        ] {
            den.mochi.no(action, Code::Forbidden).await;
        }
        assert_eq!(den.tofu.live.act(Action::SpaceJoin { space, invite: None, server: None }).await.is_ok(), both, "only someone already in it");
        assert_eq!(den.mochi.live.get(Query::Search { space, channel: None, text: "cat".into(), author: None, files: false, links: false, before: None }).await, Err(Code::BadRequest));
    }
    // Between two it is for good. Neither can end it or bring in a third.
    let (pair, _) = den.dm(false).await;
    let pair = den.mochi.dms(&den.server).await.into_iter().map(|dm| dm.0).find(|space| space.dm.as_ref().unwrap().pair).map_or(pair, |space| space.id);
    den.luna.no(Action::SpaceLeave { space: pair }, Code::Conflict).await;
    den.mochi.no(Action::DmAdd { space: pair, people: vec![den.tofu.id] }, Code::Forbidden).await;
    den.mochi.no(Action::SpaceChange { space: pair, name: Some("us".into()), description: None, public: None, icon: None }, Code::Forbidden).await;
}

#[sqlx::test]
async fn a_message_is_sealed_to_everyone_there_and_to_nobody_else(db: PgPool) {
    let mut den = Den::new(db.clone()).await;
    let (space, channel) = den.dm(false).await;
    let seal = |to: &[&Cat]| den.mochi.secret(MOCHI, to, None);
    let (right, missing, extra) = (seal(&[&den.mochi, &den.luna]), seal(&[&den.luna]), seal(&[&den.mochi, &den.luna, &den.tofu]));
    let mut old_key = right.clone();
    old_key.as_mut().unwrap().seals[1].to = bytes(77, 32);
    let mut not_mine = right.clone();
    not_mine.as_mut().unwrap().from = den.luna.device(LUNA);
    let mut unknown_device = right.clone();
    unknown_device.as_mut().unwrap().from.key = bytes(78, 32);
    for (action, code) in [
        (say(space, channel, "in the clear", None), Code::BadRequest),
        (say(space, channel, "both", right.clone()), Code::BadRequest),
        (say(space, channel, "", None), Code::BadRequest),
        (say(space, channel, "", missing), Code::Conflict),
        (say(space, channel, "", extra), Code::Conflict),
        (say(space, channel, "", old_key), Code::Conflict),
        (say(space, channel, "", not_mine), Code::BadRequest),
        (say(space, channel, "", unknown_device), Code::Conflict),
        (say(den.space, den.channel, "", right.clone()), Code::BadRequest),
    ] {
        den.mochi.no(action, code).await;
    }

    // A file's name is for those who can read the message.
    let mut file = upload(&den.server, &den.mochi.token, &png(4, 4, 1)).await;
    (file.name, file.key, file.spoiler) = ("us two.png".into(), Some(bytes(8, 32)), true);
    let message = Id::new();
    let send = Action::MessageSend { space, channel, message, text: String::new(), reply: None, thread: None, poll: None, files: vec![file], secret: right.clone(), nsfw: false };
    let n = den.mochi.ok(send.clone()).await;
    assert_eq!(den.mochi.ok(send).await, n, "once, however often it is sent");
    let (_, _, messages) = den.luna.live.open(space, channel, 0).await;
    let [said] = &messages[..] else { panic!("{messages:?}") };
    let secret = said.secret.clone().unwrap();
    assert_eq!((secret.seals.len(), secret.seals[0].account, &secret.body), (1, den.luna.id, &right.as_ref().unwrap().body), "only her own seal");
    assert_eq!((said.text.as_str(), said.files[0].name.as_str(), &said.files[0].key, said.files[0].spoiler), ("", "", &None, false));

    den.luna.no(Action::MessageDelete { space, channel, message }, Code::Forbidden).await;
    den.luna.no(Action::MessageEdit { space, channel, message, text: String::new(), secret: den.luna.secret(LUNA, &[&den.mochi, &den.luna], None) }, Code::Forbidden).await;
    den.mochi.no(Action::MessageEdit { space, channel, message, text: "clear".into(), secret: None }, Code::BadRequest).await;
    den.mochi.ok(Action::MessageEdit { space, channel, message, text: String::new(), secret: right }).await;
    den.mochi.ok(Action::MessageDelete { space, channel, message }).await;
    let left: (bool, i64) = sqlx::query_as("select secret is null, (select count(*) from events where kind like 'message.%' and kind <> 'message.deleted') from messages where id = $1").bind(message.0).fetch_one(&db).await.unwrap();
    assert_eq!(left, (true, 0), "nothing of it is kept");
}

#[sqlx::test]
async fn a_group_dm_starts_for_someone_when_they_come(db: PgPool) {
    let mut den = Den::new(db.clone()).await;
    let mut kiki = Cat::new(&den.server, "kiki", 50).await;
    kiki.ok(Action::SpaceJoin { space: den.space, invite: None, server: None }).await;
    let (space, channel) = den.dm(true).await;
    den.mochi.ok(say(space, channel, "", den.mochi.secret(MOCHI, &[&den.mochi, &den.luna, &den.tofu], None))).await;
    den.tofu.ok(Action::DmAdd { space, people: vec![kiki.id, den.luna.id] }).await;
    // Who was there before wrote for those who were there before.
    den.mochi.no(say(space, channel, "", den.mochi.secret(MOCHI, &[&den.mochi, &den.luna, &den.tofu], None)), Code::Conflict).await;
    let n = den.mochi.ok(say(space, channel, "", den.mochi.secret(MOCHI, &[&den.mochi, &den.luna, &den.tofu, &kiki], None))).await;
    let mut kiki = kiki.again(&den.server, "kiki", 51).await;
    let (_, joined, messages) = kiki.live.open(space, channel, 0).await;
    assert_eq!((joined, messages.iter().map(|message| message.n).collect::<Vec<_>>()), (true, vec![n]));
    for (before, after, around) in [(i64::MAX, None, None), (0, Some(0), None), (0, None, Some(1))] {
        let FromServer::History { messages, .. } = kiki.live.ask(|id| FromApp::History { id, space, channel, before, after, around }).await else { panic!() };
        assert_eq!(messages.iter().map(|message| message.n).collect::<Vec<_>>(), [n], "{before} {after:?} {around:?}");
    }
    assert_eq!(den.luna.live.open(space, channel, 0).await.2.len(), 2);

    den.luna.ok(Action::SpaceChange { space, name: Some("Nap club".into()), description: None, public: None, icon: None }).await;
    den.luna.ok(Action::SpaceLeave { space }).await;
    let there = den.mochi.dms(&den.server).await.remove(0).0;
    assert_eq!((there.name.as_str(), there.dm.unwrap().people.len()), ("Nap club", 3));
    den.mochi.ok(say(space, channel, "", den.mochi.secret(MOCHI, &[&den.mochi, &den.tofu, &kiki], None))).await;
    for cat in [&mut den.mochi, &mut den.tofu, &mut kiki] {
        cat.ok(Action::SpaceLeave { space }).await;
    }
    let left: i64 = sqlx::query_scalar("select (select count(*) from messages) + (select count(*) from spaces where dm is not null) + (select count(*) from logs where id = $1)").bind(LogId::Space(space).to_string()).fetch_one(&db).await.unwrap();
    assert_eq!(left, 0, "the last one out leaves nothing");
}

#[sqlx::test]
async fn groups_follow_each_other_and_are_for_the_devices_there_are(db: PgPool) {
    let mut den = Den::new(db).await;
    let (space, channel) = den.dm(false).await;
    let sessions = [den.mochi.session, den.luna.session];
    let send = |cat: &Cat, seed, mls| say(space, channel, "", cat.secret(seed, &[&den.mochi, &den.luna], mls));
    let first = send(&den.mochi, MOCHI, mls(1, Some(&sessions)));
    let too_soon = send(&den.mochi, MOCHI, mls(1, None));
    let hers = send(&den.luna, LUNA, mls(1, Some(&sessions)));
    let goes_on = send(&den.luna, LUNA, mls(1, None));
    let (skips, short) = (send(&den.mochi, MOCHI, mls(3, Some(&sessions))), send(&den.mochi, MOCHI, mls(2, Some(&sessions[..1]))));
    den.mochi.no(too_soon, Code::Conflict).await;
    den.mochi.ok(first).await;
    den.luna.no(hers, Code::Conflict).await;
    den.luna.ok(goes_on).await;
    den.mochi.no(skips, Code::Conflict).await;
    den.mochi.no(short, Code::Conflict).await;
    // The way in is only with the message that started it, as it is sent, and with the group.
    let (_, _, messages) = den.luna.live.open(space, channel, 0).await;
    assert!(messages.iter().all(|message| message.secret.as_ref().unwrap().mls.as_ref().unwrap().starts.is_none()));
    let Ok(Answer::DmKeys { group: 1, starts: Some(starts), .. }) = den.luna.live.get(Query::DmKeys { space, claim: false }).await else { panic!() };
    assert_eq!(starts.welcome, bytes(6, 500));

    // Each package once, and then the last one.
    let mut gave = Vec::new();
    for _ in 0..4 {
        let (devices, _) = den.mochi.devices(space, true).await;
        gave.push(devices.iter().find(|device| device.0 == den.luna.session).unwrap().1);
        assert_eq!(devices.iter().find(|device| device.0 == den.mochi.session).unwrap().1, 0, "none of its own");
    }
    assert_eq!(gave, [10, 11, 99, 99]);
    assert_eq!((den.luna.keys().await.packages, den.mochi.keys().await.packages), (0, 2));

    // A new device, and one that is signed out: the group that was is over.
    let phone = den.luna.again(&den.server, "luna", LUNA + 5).await;
    let still = say(space, channel, "", den.luna.secret(LUNA, &[&den.mochi, &den.luna], mls(1, None)));
    den.luna.no(still, Code::Conflict).await;
    let (devices, _) = den.luna.devices(space, false).await;
    assert_eq!(devices.len(), 3);
    den.luna.ok(say(space, channel, "", den.luna.secret(LUNA, &[&den.mochi, &den.luna], mls(2, Some(&[den.mochi.session, den.luna.session, phone.session]))))).await;
    let (status, _) = den.server.call(reqwest::Method::DELETE, &format!("sessions/{}", phone.session), &den.luna.token, Value::Null).await;
    assert!(status.is_success());
    den.luna.no(say(space, channel, "", den.luna.secret(LUNA, &[&den.mochi, &den.luna], mls(2, None))), Code::Conflict).await;
    assert_eq!(den.luna.devices(space, false).await.0.len(), 2);
}

#[sqlx::test]
async fn an_account_keeps_its_keys_until_its_person_starts_over(db: PgPool) {
    let server = server(db.clone()).await;
    let mut mochi = Cat::new(&server, "mochi", MOCHI).await;
    mochi.ok(Action::KeysCreate { keys: mochi.keys.clone() }).await;
    let (_, made) = server.login("mochi", PASSWORD).await;
    let mut phone = Cat::on(&server, made["session"].as_str().unwrap().into(), 60).await;
    phone.no(Action::KeysCreate { keys: phone.keys.clone() }, Code::Conflict).await;
    phone.no(Action::KeysDevice { device: phone.device(61), packages: vec![], last: None }, Code::Conflict).await;
    mochi.no(Action::KeysDevice { device: phone.device(61), packages: vec![], last: None }, Code::BadRequest).await;
    assert_eq!(phone.keys().await, MyKeys { keys: Some(mochi.keys.clone()), ..Default::default() });

    // It asks, another device gives, and nobody else can do either.
    let mut luna = Cat::new(&server, "luna", LUNA).await;
    phone.ok(Action::KeysAsk { key: bytes(62, 32) }).await;
    let asking = mochi.keys().await.asking;
    assert_eq!(asking.iter().map(|ask| (ask.session, ask.app.as_str(), ask.key.clone())).collect::<Vec<_>>(), [(phone.session, "test", bytes(62, 32))]);
    assert!(luna.keys().await.asking.is_empty() && phone.keys().await.asking.is_empty());
    luna.no(Action::KeysGive { session: phone.session, sealed: bytes(63, 80) }, Code::NotFound).await;
    mochi.ok(Action::KeysGive { session: phone.session, sealed: bytes(63, 80) }).await;
    assert_eq!(phone.keys().await.given, Some(bytes(63, 80)));
    assert!(mochi.keys().await.asking.is_empty() && mochi.keys().await.given.is_none());
    phone.ok(Action::KeysGot { recovered: false }).await;
    assert_eq!(phone.keys().await.given, None);

    // What someone at a forgotten screen can't do.
    let old = async || sqlx::query("update sessions set confirmed_at = now() - interval '11 minutes'").execute(&db).await.unwrap();
    let backup = json!({ "sealed": bytes(64, 90), "identity": mochi.keys.identity });
    old().await;
    for (path, body) in [("keys/backup", &backup), ("keys/start-over", &json!(phone.keys))] {
        let (status, answer) = server.post(path, &mochi.token, body.clone()).await;
        assert_eq!((status, answer["code"].as_str()), (StatusCode::FORBIDDEN, Some("step_up")), "{path}");
    }
    server.ok("step-up", &mochi.token, json!({ "password": PASSWORD })).await;
    server.ok("keys/backup", &mochi.token, backup.clone()).await;
    assert_eq!(phone.keys().await.backup, Some(bytes(64, 90)));

    let other = AccountKeys { account: mochi.id, ..phone.keys.clone() };
    server.ok("keys/start-over", &mochi.token, json!(other)).await;
    assert_eq!(mochi.keys().await, MyKeys { keys: Some(other), ..Default::default() }, "no device, package or backup of before");
    assert_eq!(server.post("keys/backup", &mochi.token, backup).await.0, StatusCode::CONFLICT);
    let notes: Vec<String> = sqlx::query_scalar("select what from security_notes where account = $1 order by n").bind(mochi.id.0).fetch_all(&db).await.unwrap();
    assert_eq!(notes, ["keys.given", "keys.backup", "keys.new"]);
}

#[sqlx::test]
async fn what_someone_brought_is_theirs_alone(db: PgPool) {
    let server = server(db.clone()).await;
    let mut mochi = Cat::new(&server, "mochi", 1).await;
    let mut tom = Cat::new(&server, "tom", 11).await;
    let picture = upload(&server, &mochi.token, &png(8, 8, 1)).await;
    let read = async |cat: &mut Cat, id: Id| match cat.live.get(Query::Old { id }).await {
        Ok(Answer::Old { sealed }) => sealed,
        other => panic!("{other:?}"),
    };
    let keep = |id, with, files| Action::OldKeep { id, sealed: bytes(with, 100), files };
    let (piece, media) = (Id::new(), picture.media.clone());
    assert!(!mochi.keys().await.old);
    mochi.ok(keep(piece, 1, vec![media.clone()])).await;
    assert!(mochi.keys().await.old);
    mochi.ok(keep(piece, 2, vec![media.clone()])).await;
    assert_eq!(read(&mut mochi, piece).await, Some(bytes(2, 100)));
    assert_eq!(read(&mut mochi, Id::new()).await, None);

    // Nobody else reads it, sees its files, or gets in its way with the same ID.
    assert_eq!(read(&mut tom, piece).await, None);
    tom.no(keep(piece, 3, vec![media.clone()]), Code::NotFound).await;
    tom.ok(keep(piece, 3, vec![])).await;
    assert_eq!(read(&mut mochi, piece).await, Some(bytes(2, 100)));
    let sees = async |cat: &mut Cat| match cat.live.get(Query::Media { media: vec![media.clone()] }).await {
        Ok(Answer::Media { addresses, .. }) => addresses.len(),
        other => panic!("{other:?}"),
    };
    sqlx::query("update uploads set at = now() - interval '2 days'").execute(&db).await.unwrap();
    server.app.tidy().await.unwrap();
    assert_eq!((sees(&mut mochi).await, sees(&mut tom).await), (1, 0), "kept for as long as it is shown");

    mochi.no(keep(Id::new(), 0, vec![Id::new().to_string()]), Code::NotFound).await;
    mochi.no(Action::OldKeep { id: Id::new(), sealed: bytes(1, MAX_OLD + 1), files: vec![] }, Code::TooLarge).await;
    mochi.no(Action::OldKeep { id: piece, sealed: bytes(1, 0), files: vec![media.clone()] }, Code::BadRequest).await;

    // A piece that another takes the place of goes, and the picture that both have stays.
    let other = Id::new();
    let empty = |id| Action::OldKeep { id, sealed: bytes(1, 0), files: vec![] };
    mochi.ok(keep(other, 4, vec![media.clone()])).await;
    for _ in 0..2 {
        mochi.ok(empty(piece)).await;
    }
    assert_eq!((read(&mut mochi, piece).await, read(&mut mochi, other).await), (None, Some(bytes(4, 100))));
    assert_eq!((sees(&mut mochi).await, mochi.keys().await.old), (1, true));
    assert_eq!(read(&mut tom, piece).await, Some(bytes(3, 100)), "someone else's with the same ID stays");
    mochi.ok(empty(other)).await;
    assert_eq!((sees(&mut mochi).await, mochi.keys().await.old), (0, false), "nothing is left");
    let picture = upload(&server, &mochi.token, &png(40, 30, 1)).await;
    mochi.ok(keep(piece, 2, vec![picture.media.clone()])).await;

    mochi.ok(Action::OldDrop {}).await;
    assert_eq!((read(&mut mochi, piece).await, sees(&mut mochi).await, mochi.keys().await.old), (None, 0, false));
    assert_eq!(read(&mut tom, piece).await, Some(bytes(3, 100)));
    // Without the keys it was sealed with it is no use, so it goes with them.
    server.ok("keys/start-over", &tom.token, json!(AccountKeys { identity: bytes(50, 32), ..tom.keys.clone() })).await;
    assert_eq!(read(&mut tom, piece).await, None);
}

#[sqlx::test]
async fn threads_and_polls_in_a_dm(db: PgPool) {
    let mut den = Den::new(db).await;
    let mut live = den.server.live().await;
    live.hello(&den.mochi.token, &[]).await;
    let FromServer::Welcome { features, .. } = live.next().await else { panic!() };
    assert!(features.iter().any(|feature| feature == "dm-threads"));

    let mut kiki = Cat::new(&den.server, "kiki", 50).await;
    kiki.ok(Action::SpaceJoin { space: den.space, invite: None, server: None }).await;
    let (space, channel) = den.dm(true).await;
    let all = den.mochi.secret(MOCHI, &[&den.mochi, &den.luna, &den.tofu], None);
    let send = |message, thread, poll: Option<Poll>, text: &str, secret: &Option<Box<Secret>>| Action::MessageSend { space, channel, message, text: text.into(), reply: None, thread, poll: poll.map(Box::new), files: vec![], secret: secret.clone(), nsfw: false };
    let (root, quiet, asks) = (Id::new(), Id::new(), Id::new());
    den.mochi.ok(send(root, None, None, "", &all)).await;
    den.mochi.ok(send(quiet, None, None, "", &all)).await;
    let first = Id::new();
    den.mochi.ok(send(first, Some(root), None, "", &all)).await;
    den.mochi.no(send(Id::new(), Some(first), None, "", &all), Code::BadRequest).await;
    den.mochi.no(send(Id::new(), Some(Id::new()), None, "", &all), Code::NotFound).await;

    // Of a poll the server takes only that it is one.
    let open = Poll { options: vec!["bed".into(), "box".into()], most: 1, hidden: false, ended: false, votes: vec![] };
    let voted = Poll { votes: vec![vec!["@luna:purr.example".into()]], ..Poll::sealed() };
    for (thread, poll, text, secret) in [
        (None, open.clone(), "", &all), (None, open, "Where?", &None), (None, Poll::sealed(), "Where?", &None), (None, Poll::sealed(), "", &None),
        (None, voted, "", &all), (None, Poll { most: 2, ..Poll::sealed() }, "", &all), (Some(root), Poll::sealed(), "", &all),
    ] {
        den.mochi.no(send(Id::new(), thread, Some(poll), text, secret), Code::BadRequest).await;
    }
    let in_the_open = Action::MessageSend { space: den.space, channel: den.channel, message: Id::new(), text: "Where?".into(), reply: None, thread: None, poll: Some(Box::new(Poll::sealed())), files: vec![], secret: None, nsfw: false };
    den.mochi.no(in_the_open, Code::BadRequest).await;
    den.mochi.ok(send(asks, None, Some(Poll::sealed()), "", &all)).await;
    let vote = |options: &[u32]| Action::PollVote { space, channel, message: asks, options: options.into() };
    den.luna.ok(vote(&[19, 3])).await;
    den.luna.no(vote(&[20]), Code::BadRequest).await;
    den.luna.no(Action::PollEnd { space, channel, message: asks }, Code::Forbidden).await;
    den.mochi.ok(Action::PollEnd { space, channel, message: asks }).await;
    den.tofu.no(vote(&[0]), Code::Forbidden).await;
    let (_, _, messages) = den.tofu.live.open(space, channel, 0).await;
    let poll = messages.iter().find(|message| message.id == asks).unwrap().marks.poll.clone().unwrap();
    assert!(poll.is_sealed() && poll.ended && poll.of("@luna:purr.example") == [3, 19]);

    // Who came later sees of a thread from before what was answered since.
    den.tofu.ok(Action::DmAdd { space, people: vec![kiki.id] }).await;
    let list = async |cat: &mut Cat| {
        let Ok(Answer::Messages { messages, .. }) = cat.live.get(Query::Threads { space, channel, before: None }).await else { panic!() };
        messages
    };
    assert_eq!((list(&mut den.luna).await.len(), list(&mut kiki).await.len()), (1, 0));
    let later = Id::new();
    let four = den.mochi.secret(MOCHI, &[&den.mochi, &den.luna, &den.tofu, &kiki], None);
    den.mochi.ok(send(later, Some(root), None, "", &four)).await;
    let listed = list(&mut kiki).await.remove(0);
    assert!(listed.id == root && listed.secret.is_none() && listed.marks.replies.is_some());
    for (cat, answers, whole) in [(&mut den.luna, vec![first, later], true), (&mut kiki, vec![later], false)] {
        let Ok(Answer::Thread { root, messages, more: false }) = cat.live.get(Query::Thread { space, channel, message: root, before: None }).await else { panic!() };
        assert_eq!((root.secret.is_some(), messages.iter().map(|message| message.id).collect::<Vec<_>>()), (whole, answers));
    }
}

#[sqlx::test]
async fn a_dm_is_off_the_list_of_who_took_it_off(db: PgPool) {
    let mut den = Den::new(db).await;
    let (dm, _) = den.dm(false).await;
    den.mochi.ok(Action::DmAway { space: dm, n: 3 }).await;
    // An older app, or the same again, takes nothing back.
    den.mochi.ok(Action::DmAway { space: dm, n: 2 }).await;
    den.mochi.no(Action::DmAway { space: den.space, n: 3 }, Code::BadRequest).await;
    den.tofu.no(Action::DmAway { space: dm, n: 3 }, Code::NotFound).await;
    for (cat, off) in [(&den.mochi, vec![(dm, 3)]), (&den.luna, vec![])] {
        let mut live = den.server.live().await;
        live.hello(&cat.token, &[]).await;
        let (_, first) = (live.next().await, live.next().await);
        let FromServer::Snapshot { state: Snapshot::Account { spaces, away, .. }, .. } = first else { panic!("{first:?}") };
        assert!(spaces.contains(&dm), "both are still in it");
        assert_eq!(away.into_iter().collect::<Vec<_>>(), off);
    }
}
