//! Every frame survives the wire, and things added by a later version don't break this one.
use std::collections::BTreeMap;

use ciborium::{Value, cbor};
use purrlor_protocol::*;

fn id(n: u128) -> Id {
    Id(uuid::Uuid::from_u128(n))
}

fn message() -> Message {
    Message { id: id(9), n: 5, changed: 6, at: 7, by: "@mochi:purr.example".into(), text: "hi".into(), reply: Some(id(8)), edited: true, deleted: false, files: vec![a_file()], mentions: Mentions { people: vec!["@tom:purr.example".into()], roles: vec![id(6)], everyone: true }, embeds: vec![an_embed()], secret: Some(secret()) }
}

fn bytes() -> ByteBuf {
    ByteBuf::from(vec![0, 1, 255])
}

fn device() -> Device {
    Device { account: id(4), session: id(5), key: bytes(), identity: bytes(), signed: bytes() }
}

fn keys() -> AccountKeys {
    AccountKeys { account: id(4), identity: bytes(), archive: bytes(), signed: bytes() }
}

fn starts() -> Starts {
    Starts { welcome: bytes(), sessions: vec![id(5)] }
}

fn secret() -> Box<Secret> {
    let mls = Mls { group: 2, message: bytes(), starts: Some(starts()) };
    Box::new(Secret { body: bytes(), seals: vec![Seal { account: id(4), to: bytes(), sealed: bytes() }], mls: Some(mls), from: device(), signed: bytes() })
}

fn a_file() -> File {
    File { media: format!("purr.example/{}", "ab".repeat(32)), name: "cat.png".into(), kind: "image/png".into(), size: 5, width: 2, height: 3, blur: "x".into(), key: Some(bytes()) }
}

fn an_embed() -> Embed {
    Embed { url: "https://a.example".into(), kind: EmbedKind::Player, title: "t".into(), image: Some(a_file()), player: Some(Player { provider: "vimeo".into(), id: "1".into() }), published: Some(3), sensitive: true, ..Default::default() }
}

fn rule() -> Rule {
    Rule { role: id(6), allow: [Permission::ChannelSee].into(), deny: [Permission::MessageSend].into() }
}

fn a_channel() -> Channel {
    Channel { id: id(2), name: "general".into(), kind: Kind::Voice, parent: Some(id(7)), position: 3, topic: "cats".into(), slowmode: 5, rules: vec![rule()] }
}

fn a_space() -> Space {
    Space { id: id(1), name: "Cats".into(), description: "Meow".into(), owner: id(4), public: true, dm: Some(Dm { pair: true, people: vec![Account { id: id(4), name: "@mochi:purr.example".into() }] }) }
}

fn a_role() -> Role {
    Role { id: id(6), name: "Helper".into(), color: "#7fb2ff".into(), position: 1, can: [Permission::MessagePin, Permission::Admin].into() }
}

fn in_call() -> InCall {
    InCall { channel: id(2), account: id(4), name: "@mochi:purr.example".into() }
}

fn a_member() -> Member {
    Member { account: id(4), name: "@mochi:purr.example".into(), roles: vec![id(6)], timeout: 9, muted: false }
}

fn same<T: serde::Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug>(frame: T) {
    assert_eq!(decode::<T>(&encode(&frame)).expect("CBOR reads back"), frame);
    let json = serde_json::to_string(&frame).expect("JSON writes");
    assert_eq!(serde_json::from_str::<T>(&json).expect("JSON reads back"), frame, "{json}");
}

#[test]
fn every_frame_reads_back() {
    let (space, channel, message_id) = (id(1), id(2), id(3));
    let logs = BTreeMap::from([(LogId::Account(id(4)), Position { epoch: 1, n: 2 }), (LogId::Space(space), Position { epoch: 1, n: 9 })]);
    same(FromApp::Hello { protocol: 1, app: "test".into(), token: Some("t".into()), features: vec![], logs });
    same(FromApp::Open { id: 1, space, channel, have: 4 });
    same(FromApp::Close { channel });
    same(FromApp::History { id: 2, space, channel, before: 50, after: None, around: None });
    same(FromApp::History { id: 2, space, channel, before: 0, after: Some(3), around: Some(4) });
    for action in [
        Action::SpaceCreate { space, name: "Cats".into() },
        Action::SpaceChange { space, name: None, description: Some("Meow".into()), public: Some(true) },
        Action::SpaceGive { space, account: id(4) },
        Action::SpaceDelete { space },
        Action::SpaceJoin { space, invite: Some(id(5)) },
        Action::SpaceLeave { space },
        Action::ChannelCreate { space, channel, name: "general".into(), kind: Kind::Text, parent: None, rules: vec![rule()] },
        Action::ChannelChange { space, channel, name: Some("cats".into()), topic: None, slowmode: Some(3) },
        Action::ChannelMove { space, channel, parent: Some(id(7)), after: None },
        Action::ChannelRole { space, channel, role: id(6), allow: [Permission::ChannelSee].into(), deny: Permissions::default(), clear: Permissions::default() },
        Action::ChannelDelete { space, channel },
        Action::RoleCreate { space, role: id(6), name: "Helper".into(), color: String::new(), can: Permissions::default() },
        Action::RoleChange { space, role: id(6), name: None, color: None, add: [Permission::MemberKick].into(), remove: Permissions::default() },
        Action::RoleOrder { space, roles: vec![id(6)] },
        Action::RoleDelete { space, role: id(6) },
        Action::MemberRole { space, account: id(4), role: id(6), has: true },
        Action::MemberTimeout { space, account: id(4), minutes: 5, reason: "hissing".into() },
        Action::MemberKick { space, account: id(4), reason: String::new() },
        Action::MemberBan { space, account: id(4), reason: String::new() },
        Action::MemberUnban { space, account: id(4) },
        Action::InviteCreate { space, invite: id(5), uses: Some(1), hours: None },
        Action::InviteDelete { space, invite: id(5) },
        Action::MessageSend { space, channel, message: message_id, text: "hi".into(), reply: None, files: vec![a_file()], secret: Some(secret()) },
        Action::MessageUnembed { space, channel, message: message_id, url: "https://a.example".into() },
        Action::EmoteAdd { space, emote: id(8), name: "blep".into(), media: a_file().media },
        Action::EmoteRename { space, emote: id(8), name: "blop".into() },
        Action::EmoteDelete { space, emote: id(8) },
        Action::MessageEdit { space, channel, message: message_id, text: "hi".into(), secret: None },
        Action::MessageDelete { space, channel, message: message_id },
        Action::Read { space, channel, n: 3 },
        Action::NotifyLevel { space, channel: None, level: Some(Level::All) },
        Action::SecuritySeen { n: 3 },
        Action::DmStart { space, channel, people: vec![id(4)] },
        Action::DmAdd { space, people: vec![id(4)] },
        Action::KeysCreate { keys: keys() },
        Action::KeysDevice { device: device(), packages: vec![bytes()], last: Some(bytes()) },
        Action::KeysAsk { key: bytes() },
        Action::KeysGive { session: id(5), sealed: bytes() },
        Action::KeysGot { recovered: true },
        Action::VoiceMute { space, account: id(4), muted: true },
        Action::VoiceMove { space, account: id(4), channel: Some(channel) },
    ] {
        same(FromApp::Do { id: 3, action });
    }

    for query in [Query::Keys {}, Query::DmKeys { space, claim: true }, Query::Voice { space, channel }, Query::Members { space, after: Some(id(4)) }, Query::Invites { space }, Query::Invite { invite: id(5) }, Query::Bans { space }, Query::Audit { space, before: Some(9) }, Query::Media { media: vec!["ab".into()] }, Query::Upload { upload: id(3), size: 5 }, Query::Search { space, channel: Some(channel), text: "cat".into(), author: Some("@mochi:x".into()), files: true, links: false, before: Some((3, id(4))) }] {
        same(FromApp::Get { id: 4, query });
    }
    let (by, at) = ("@mochi:purr.example".to_owned(), 7);
    for answer in [
        Answer::Members { members: vec![a_member()], more: true },
        Answer::Invites { invites: vec![Invite { id: id(5), by: by.clone(), used: 1, uses: Some(2), until: None }] },
        Answer::Invite { space: a_space(), members: 3 },
        Answer::Bans { bans: vec![Ban { account: id(4), name: by.clone(), by: by.clone(), reason: "hissing".into(), at }] },
        Answer::Keys(MyKeys { keys: Some(keys()), backup: Some(bytes()), device: Some(bytes()), packages: 3, asking: vec![Asking { session: id(5), app: "phone".into(), at: 3, key: bytes() }], given: Some(bytes()) }),
        Answer::DmKeys { people: vec![PersonKeys { keys: keys(), name: by.clone(), devices: vec![DeviceKeys { device: device(), package: Some(bytes()) }] }], group: 2, starts: Some(starts()) },
        Answer::Voice { address: "wss://calls.example".into(), token: "t".into() },
        Answer::Audit { lines: vec![Audit { id: 1, at, by: by.clone(), action: "member.kick".into(), about: by.clone(), detail: String::new() }], more: false },
    ] {
        same(FromServer::Got { id: 4, answer });
    }

    let counts = BTreeMap::from([(channel, Counts { unread: 1, read: 2, last: 3, mentions: 1 })]);
    // Events hold values, and JSON has no bytes. Apps never see it: the wire is CBOR.
    let plain = Message { files: vec![], embeds: vec![], secret: None, ..message() };
    let (kind, data) = Change::MessageNew(plain).parts();
    let event = Event { n: 5, at: 7, by: "@mochi:purr.example".into(), channel: Some(channel), kind, data };
    same(FromServer::Welcome { protocol: 1, session: id(5), features: vec![], time: 1, limits: Limits { message: MAX_TEXT, upload: 5 } });
    same(FromServer::Batch { log: LogId::Space(space), epoch: 1, from: 5, to: 6, events: vec![event], counts: counts.clone() });
    let state = Snapshot::Space { space: a_space(), roles: vec![a_role()], me: a_member(), channels: vec![a_channel()], counts, emotes: vec![Emote { id: id(8), name: "blep".into(), media: a_file().media }], calls: vec![in_call()] };
    same(FromServer::Snapshot { log: LogId::Space(space), at: Position { epoch: 1, n: 6 }, state });
    same(FromServer::Gone { log: LogId::Space(space) });
    same(FromServer::Opened { id: 1, channel, at: 6, joined: true, messages: vec![message()] });
    same(FromServer::History { id: 1, channel, start: true, end: false, messages: vec![message()] });
    same(FromServer::Done { id: 3, log: LogId::Space(space), n: 7 });
    same(FromServer::Error { id: Some(3), failure: Failure { code: Code::SlowDown, wait: Some(5), reference: None } });
    same(FromServer::Error { id: None, failure: Code::TooOld.into() });
    same(FromServer::Going { wait: 1000 });
    same(FromServer::Move { space, channel });
    same(FromApp::Use { active: true, notices: true, channel: Some(channel) });
    same(FromApp::Shown { message: message_id });
    same(FromServer::Notice(Notice { title: "t".into(), body: "b".into(), url: "/s".into(), tag: "c".into(), message: Some(message_id), quiet: true }));
    let state = Snapshot::Account { account: Account { id: id(4), name: "@mochi:purr.example".into() }, spaces: vec![space], levels: vec![LevelSet { space, channel: None, level: Level::Nothing }], security: vec![SecurityNote { n: 1, at: 2, what: "password".into(), session: None }] };
    same(FromServer::Snapshot { log: LogId::Account(id(4)), at: Position { epoch: 1, n: 1 }, state });
}

#[test]
fn every_change_reads_back() {
    for change in [
        Change::SpaceChanged(a_space()),
        Change::RoleChanged(a_role()),
        Change::RoleDeleted { role: id(6) },
        Change::RoleOrdered { roles: vec![id(6)] },
        Change::ChannelChanged(a_channel()),
        Change::ChannelDeleted { channel: id(2) },
        Change::MemberJoined(a_member()),
        Change::MemberChanged(a_member()),
        Change::MemberLeft { account: id(4) },
        Change::MessageNew(message()),
        Change::MessageEdited(message()),
        Change::MessageDeleted { id: id(9) },
        Change::VoiceJoined(in_call()),
        Change::VoiceLeft { channel: id(2), account: id(4) },
        Change::SpaceJoined { space: id(1) },
        Change::SpaceGone { space: id(1) },
        Change::Read { channel: id(2), n: 4 },
        Change::Security { what: "password".into(), session: Some(id(5)) },
        Change::SecuritySeen { n: 3 },
        Change::KeysChanged {},
        Change::Level { space: id(1), channel: Some(id(2)), level: None },
    ] {
        let (kind, data) = change.parts();
        let event = Event { n: 1, at: 1, by: String::new(), channel: None, kind, data };
        assert_eq!(event.change(), Some(change));
    }
}

/// What version 1 looks like on the wire. If this fails, apps already out there can't read us.
#[test]
fn version_1_still_reads() {
    let sent = cbor!({
        "t" => "do", "id" => 31, "action" => "message.send",
        "data" => { "space" => "00000000-0000-0000-0000-000000000001", "channel" => "00000000-0000-0000-0000-000000000002",
                    "message" => "00000000-0000-0000-0000-000000000003", "text" => "morning **all**" }
    }).expect("a value");
    let action = Action::MessageSend { space: id(1), channel: id(2), message: id(3), text: "morning **all**".into(), reply: None, files: vec![], secret: None };
    assert_eq!(decode::<FromApp>(&encode(&sent)), Ok(FromApp::Do { id: 31, action }));
}

#[test]
fn a_later_version_can_add_things() {
    let frame = cbor!({ "t" => "sparkle", "how_many" => 3 }).expect("a value");
    assert_eq!(decode::<FromServer>(&encode(&frame)), Ok(FromServer::Unknown));
    assert_eq!(decode::<FromApp>(&encode(&frame)), Ok(FromApp::Unknown));
    let frame = cbor!({ "t" => "going", "wait" => 5, "why" => "update" }).expect("a value");
    assert_eq!(decode::<FromServer>(&encode(&frame)), Ok(FromServer::Going { wait: 5 }));
    let frame = cbor!({ "t" => "error", "id" => 1, "code" => "too_sparkly" }).expect("a value");
    assert_eq!(decode::<FromServer>(&encode(&frame)), Ok(FromServer::Error { id: Some(1), failure: Code::Unknown.into() }));

    let mut role = Value::serialized(&a_role()).expect("a value");
    if let Value::Map(fields) = &mut role {
        fields.last_mut().expect("its permissions").1 = Value::Array(vec![Value::Text("cat.pet".into()), Value::Text("admin".into())]);
    }
    assert_eq!(role.deserialized::<Role>().expect("still reads").can, [Permission::Admin].into(), "a permission we don't know");
    let channel = cbor!({ "id" => "00000000-0000-0000-0000-000000000002", "name" => "cinema", "kind" => "cinema", "position" => 1 }).expect("a value");
    assert_eq!(channel.deserialized::<Channel>().expect("still reads").kind, Kind::Unknown);

    let event = Event { n: 1, at: 1, by: String::new(), channel: None, kind: "cat.sat".into(), data: Value::Text("on the mat".into()) };
    assert_eq!(event.change(), None);
    assert_eq!(decode::<Event>(&encode(&event)), Ok(event), "kept as it came");
}

#[test]
fn rubbish_is_an_error_and_not_a_crash() {
    for bytes in [&b""[..], b"\xff", b"hello", &[0x9b, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff], &[0x81; 5000]] {
        assert!(decode::<FromApp>(bytes).is_err());
    }
}
