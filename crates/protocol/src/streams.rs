//! Live streams, their replays and their chat. `docs/protocol.md`, "Live streams".
use serde::{Deserialize, Serialize};

use crate::{Addresses, File, Id, Person};

/// A line in a stream's chat, in characters.
pub const MAX_LINE: usize = 500;
/// Lines of chat in one answer.
pub const LINES: usize = 100;
/// Replays in one page.
pub const REPLAYS: usize = 20;
/// The longest a streamer can keep someone from writing without doing it for good, in minutes.
pub const MAX_MUTE: u32 = 30 * 24 * 60;

/// A stream that is live, or was and has a replay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stream {
    pub id: Id,
    /// Its place among this server's streams. Higher is newer.
    pub n: i64,
    /// When it went live.
    pub at: i64,
    pub by: Person,
    /// May be empty.
    #[serde(default)]
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<File>,
    #[serde(flatten)]
    pub now: StreamNow,
    /// How long the replay is, in seconds. Without it there is none, or none yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replay: Option<u32>,
    /// In how many seconds it goes, with its replay and chat. Once it has ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seconds: Option<u64>,
}

/// What of a stream changes while it is watched.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct StreamNow {
    #[serde(default)]
    pub live: bool,
    /// Nothing comes from the streamer at the moment. It ends if that stays so for two minutes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub away: bool,
    /// Who is watching now.
    #[serde(default)]
    pub viewers: i64,
}

/// One part of a replay. There is more than one if the streamer's connection broke.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Replay {
    pub seconds: u32,
    pub size: u64,
    /// Where it is on the server, for as long as the addresses beside it work. An MP4, with ranges.
    pub path: String,
}

/// A line in a stream's chat, as it is now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    pub id: Id,
    /// Its place in the chat.
    pub n: i64,
    /// The number of its newest change.
    pub changed: i64,
    pub at: i64,
    pub by: Person,
    /// Empty once it is deleted.
    #[serde(default)]
    pub text: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deleted: bool,
}

/// Everything for a stream's page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamPage {
    pub stream: Stream,
    /// The HLS playlist, as a path on the server, while it is live. It stands for this person alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch: Option<String>,
    /// The server can't carry another viewer at the moment. The chat and `watch` are there all the same.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub full: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub replay: Vec<Replay>,
    /// The newest lines, oldest first. `more` says there are some before.
    #[serde(default)]
    pub lines: Vec<Line>,
    #[serde(default)]
    pub more: bool,
    /// The chat's newest number. Say it in `watch_stream` to be told what comes after.
    #[serde(default)]
    pub at: i64,
    /// This person may delete lines and mute people here.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub moderator: bool,
    /// They can't write here, for so many more seconds, or with 0 for good.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub muted: Option<u64>,
    /// For someone who isn't signed in: the badges that those in it wear, by full name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub worn: Vec<(String, Vec<crate::Badge>)>,
    #[serde(default)]
    pub files: Addresses,
}

/// How this person streams.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamSetup {
    /// Of the next stream, and of the one that is live.
    #[serde(default)]
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<File>,
    /// What goes into OBS as the server: `rtmp://purr.example/live`.
    pub address: String,
    /// What goes into OBS as the stream key. Whoever has it can stream as this person.
    pub key: String,
    /// Where an app or OBS sends WebRTC (WHIP) instead, as a path on the server, with `bearer` as its token.
    pub whip: String,
    pub bearer: String,
    /// The most the server takes, sound included, in kilobits a second.
    pub bitrate: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live: Option<Id>,
    /// The key does nothing for so many seconds, since the stream was ended from an app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resting: Option<u64>,
    /// An admin ended it, so `stream.ready` doesn't help.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_admin: bool,
    /// Why the last try didn't go live or didn't stay so, if that was a moment ago.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<StreamProblem>,
    #[serde(default)]
    pub files: Addresses,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StreamProblem {
    /// As many are live as the server takes.
    Full,
    /// The key rests: see `resting`.
    Resting,
    /// It sent more than `bitrate`.
    TooFast,
    /// Its picture is in a format that can't be passed on. H.264 always can.
    Format,
    /// The server can't reach what carries streams.
    Offline,
    #[serde(other)]
    Unknown,
}

/// Someone who can't write in this person's chats.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Muted {
    pub person: Person,
    /// Without it, for good.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seconds: Option<u64>,
}
