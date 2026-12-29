use std::{collections::BTreeMap, fmt};

use serde::{Deserialize, Serialize};

use crate::{Counts, Event, Id, LogId, Message, Position, Snapshot};

/// What an app sends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum FromApp {
    /// The first frame.
    Hello {
        protocol: u32,
        app: String,
        /// Browsers sign in with a cookie and leave this out.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<String>,
        #[serde(default)]
        features: Vec<String>,
        /// Where the app is in each log it knows.
        #[serde(default)]
        logs: BTreeMap<LogId, Position>,
    },
    /// Start sending this channel's messages. `have` is the number up to which the app holds it whole.
    Open { id: u64, space: Id, channel: Id, have: i64 },
    Close { channel: Id },
    /// Messages before a number, for scrolling back.
    History { id: u64, space: Id, channel: Id, before: i64 },
    Do { id: u64, #[serde(flatten)] action: Action },
    #[serde(other)]
    Unknown,
}

/// Something a person does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", content = "data")]
pub enum Action {
    #[serde(rename = "space.create")]
    SpaceCreate { space: Id, name: String },
    #[serde(rename = "space.join")]
    SpaceJoin { space: Id },
    #[serde(rename = "space.leave")]
    SpaceLeave { space: Id },
    #[serde(rename = "channel.create")]
    ChannelCreate { space: Id, channel: Id, name: String },
    #[serde(rename = "message.send")]
    MessageSend {
        space: Id,
        channel: Id,
        message: Id,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply: Option<Id>,
    },
    #[serde(rename = "message.edit")]
    MessageEdit { space: Id, channel: Id, message: Id, text: String },
    #[serde(rename = "message.delete")]
    MessageDelete { space: Id, channel: Id, message: Id },
    #[serde(rename = "read")]
    Read { space: Id, channel: Id, n: i64 },
}

/// What a server sends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum FromServer {
    Welcome { protocol: u32, session: Id, #[serde(default)] features: Vec<String>, time: i64, limits: Limits },
    /// Everything from `from` to `to` in a log. Events left out (a channel that isn't open, or one this
    /// person can't see) are still covered, so they don't look like a gap.
    Batch {
        log: LogId,
        epoch: i32,
        from: i64,
        to: i64,
        events: Vec<Event>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        counts: BTreeMap<Id, Counts>,
    },
    /// Replaces what the app has of this log, apart from messages.
    Snapshot { log: LogId, at: Position, state: Snapshot },
    /// This person can't follow this log any more: forget it.
    Gone { log: LogId },
    /// Answers `open`: the messages that changed since `have`, or, if that is too many, the newest ones
    /// with `joined` false, meaning there is a hole before them. True up to number `at`.
    Opened { id: u64, channel: Id, at: i64, joined: bool, messages: Vec<Message> },
    /// Answers `history`, oldest first. `start` says nothing comes before these.
    History { id: u64, channel: Id, start: bool, messages: Vec<Message> },
    /// The action is done, as this number in this log.
    Done { id: u64, log: LogId, n: i64 },
    Error {
        /// The request it is about; absent when it is about the connection, which then closes.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<u64>,
        #[serde(flatten)]
        failure: Failure,
    },
    /// The server is closing for an update. Come back after `wait` milliseconds.
    Going { wait: u64 },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limits {
    /// Characters in a message.
    pub message: usize,
}

/// Why something wasn't done.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    pub code: Code,
    /// For `slow_down`: how many milliseconds to wait.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait: Option<u64>,
    /// For `server_error`: what to look for in the server's log.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
}

impl From<Code> for Failure {
    fn from(code: Code) -> Self {
        Self { code, wait: None, reference: None }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self.code)
    }
}

impl std::error::Error for Failure {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Code {
    BadRequest,
    SignedOut,
    /// Confirm it's you first.
    StepUp,
    /// The admin requires a second step, and this account has none yet.
    NeedsSecond,
    Forbidden,
    /// Also for things this person may not know exist.
    NotFound,
    Conflict,
    TooLarge,
    SlowDown,
    HomeOffline,
    /// Update the app.
    TooOld,
    ServerError,
    #[serde(other)]
    Unknown,
}

impl Code {
    /// Whether the same request may work later, so an unsent message stays in the queue.
    pub fn may_pass(self) -> bool {
        matches!(self, Self::SignedOut | Self::StepUp | Self::NeedsSecond | Self::SlowDown | Self::HomeOffline | Self::TooOld | Self::ServerError | Self::Unknown)
    }
}
