use std::collections::BTreeMap;

use ciborium::Value;
use serde::{Deserialize, Serialize};

use crate::Id;

/// How far along a log an app is. The epoch goes up when a server is restored from a backup, which makes
/// the old numbers mean something else.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Position {
    pub epoch: i32,
    pub n: i64,
}

/// One numbered change. `kind` and `data` are kept as they came, so an app stores kinds it doesn't know
/// and an update can show them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub n: i64,
    /// The home server's time, in milliseconds.
    pub at: i64,
    pub by: String,
    #[serde(rename = "in", default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<Id>,
    pub kind: String,
    pub data: Value,
}

impl Event {
    /// What changed, or `None` for a kind this version doesn't know.
    pub fn change(&self) -> Option<Change> {
        let whole = Value::Map(vec![
            (Value::Text("kind".into()), Value::Text(self.kind.clone())),
            (Value::Text("data".into()), self.data.clone()),
        ]);
        whole.deserialized().ok()
    }
}

/// The kinds of event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data")]
pub enum Change {
    // In a Space's log.
    #[serde(rename = "space.changed")]
    SpaceChanged { name: String },
    #[serde(rename = "channel.new")]
    ChannelNew(Channel),
    #[serde(rename = "member.joined")]
    MemberJoined { account: Id, name: String },
    #[serde(rename = "member.left")]
    MemberLeft { account: Id },
    #[serde(rename = "message.new")]
    MessageNew(Message),
    /// The message as it is now. An edit doesn't say what it was before.
    #[serde(rename = "message.edited")]
    MessageEdited(Message),
    #[serde(rename = "message.deleted")]
    MessageDeleted { id: Id },

    // In an account's log.
    #[serde(rename = "space.joined")]
    SpaceJoined { space: Id },
    #[serde(rename = "space.gone")]
    SpaceGone { space: Id },
    #[serde(rename = "read")]
    Read { channel: Id, n: i64 },
    /// Something about signing in changed: shown to the person, so they notice if it wasn't them.
    #[serde(rename = "security")]
    Security { what: String },
}

impl Change {
    /// The name and contents, as an [`Event`] holds them.
    pub fn parts(&self) -> (String, Value) {
        let Ok(Value::Map(fields)) = Value::serialized(self) else { unreachable!("a change is a map") };
        let (mut kind, mut data) = (String::new(), Value::Null);
        for (key, value) in fields {
            match (key.as_text(), value) {
                (Some("kind"), Value::Text(text)) => kind = text,
                (Some("data"), value) => data = value,
                _ => {}
            }
        }
        (kind, data)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Space {
    pub id: Id,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Channel {
    pub id: Id,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub id: Id,
    /// `@mochi:purr.example`
    pub name: String,
}

/// A message as it is now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub id: Id,
    /// Where it stands in its log. Messages are ordered by this and nothing else.
    pub n: i64,
    /// The last event that changed it, itself included.
    pub changed: i64,
    pub at: i64,
    pub by: String,
    /// Empty once deleted.
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<Id>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub edited: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deleted: bool,
}

/// What a channel's badge shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Counts {
    /// Messages from others after the read marker, up to 100.
    pub unread: i64,
    /// Where this person has read to.
    pub read: i64,
    /// The newest message.
    pub last: i64,
}

/// A log's subject as it is now, for an app that is new to it or too far behind.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "of", rename_all = "snake_case")]
pub enum Snapshot {
    Account { account: Account, spaces: Vec<Id> },
    Space { space: Space, channels: Vec<Channel>, counts: BTreeMap<Id, Counts> },
}
