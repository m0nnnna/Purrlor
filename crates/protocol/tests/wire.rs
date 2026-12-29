//! Every frame survives the wire, and things added by a later version don't break this one.
use std::collections::BTreeMap;

use ciborium::{Value, cbor};
use purrlor_protocol::*;

fn id(n: u128) -> Id {
    Id(uuid::Uuid::from_u128(n))
}

fn message() -> Message {
    Message { id: id(9), n: 5, changed: 6, at: 7, by: "@mochi:purr.example".into(), text: "hi".into(), reply: Some(id(8)), edited: true, deleted: false }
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
    same(FromApp::History { id: 2, space, channel, before: 50 });
    for action in [
        Action::SpaceCreate { space, name: "Cats".into() },
        Action::SpaceJoin { space },
        Action::SpaceLeave { space },
        Action::ChannelCreate { space, channel, name: "general".into() },
        Action::MessageSend { space, channel, message: message_id, text: "hi".into(), reply: None },
        Action::MessageEdit { space, channel, message: message_id, text: "hi".into() },
        Action::MessageDelete { space, channel, message: message_id },
        Action::Read { space, channel, n: 3 },
    ] {
        same(FromApp::Do { id: 3, action });
    }

    let counts = BTreeMap::from([(channel, Counts { unread: 1, read: 2, last: 3 })]);
    let (kind, data) = Change::MessageNew(message()).parts();
    let event = Event { n: 5, at: 7, by: "@mochi:purr.example".into(), channel: Some(channel), kind, data };
    same(FromServer::Welcome { protocol: 1, session: id(5), features: vec![], time: 1, limits: Limits { message: MAX_TEXT } });
    same(FromServer::Batch { log: LogId::Space(space), epoch: 1, from: 5, to: 6, events: vec![event], counts: counts.clone() });
    let channels = vec![Channel { id: channel, name: "general".into() }];
    let state = Snapshot::Space { space: Space { id: space, name: "Cats".into() }, channels, counts };
    same(FromServer::Snapshot { log: LogId::Space(space), at: Position { epoch: 1, n: 6 }, state });
    same(FromServer::Gone { log: LogId::Space(space) });
    same(FromServer::Opened { id: 1, channel, at: 6, joined: true, messages: vec![message()] });
    same(FromServer::History { id: 1, channel, start: true, messages: vec![message()] });
    same(FromServer::Done { id: 3, log: LogId::Space(space), n: 7 });
    same(FromServer::Error { id: Some(3), failure: Failure { code: Code::SlowDown, wait: Some(5), reference: None } });
    same(FromServer::Error { id: None, failure: Code::TooOld.into() });
    same(FromServer::Going { wait: 1000 });
}

#[test]
fn every_change_reads_back() {
    for change in [
        Change::SpaceChanged { name: "Cats".into() },
        Change::ChannelNew(Channel { id: id(2), name: "general".into() }),
        Change::MemberJoined { account: id(4), name: "@mochi:purr.example".into() },
        Change::MemberLeft { account: id(4) },
        Change::MessageNew(message()),
        Change::MessageEdited(message()),
        Change::MessageDeleted { id: id(9) },
        Change::SpaceJoined { space: id(1) },
        Change::SpaceGone { space: id(1) },
        Change::Read { channel: id(2), n: 4 },
        Change::Security { what: "password".into() },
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
    let action = Action::MessageSend { space: id(1), channel: id(2), message: id(3), text: "morning **all**".into(), reply: None };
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
