//! Mentions, how much someone wants to hear, and what a notice says. `docs/protocol.md`, "Mentions" and
//! "Notifications".
use serde::{Deserialize, Serialize};

use crate::Id;

/// The most people, and the most roles, one message can mention. Any named after these stay text.
pub const MAX_PEOPLE: usize = 25;
pub const MAX_ROLES: usize = 10;

/// Who a message mentions: only those its sender may mention and who can see the channel.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Mentions {
    /// Full names, such as `@mochi:purr.example`.
    #[serde(default)]
    pub people: Vec<String>,
    #[serde(default)]
    pub roles: Vec<Id>,
    #[serde(default)]
    pub everyone: bool,
}

impl Mentions {
    pub fn is_empty(&self) -> bool {
        self.people.is_empty() && self.roles.is_empty() && !self.everyone
    }

    /// Whether this is for someone with this name who holds these roles.
    pub fn is_for(&self, name: &str, roles: &[Id]) -> bool {
        self.everyone || self.people.iter().any(|person| person == name) || self.roles.iter().any(|role| roles.contains(role))
    }
}

/// How much of a Space or a channel someone wants to be told about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    /// What goes for who has chosen nothing.
    #[default]
    All,
    Mentions,
    Nothing,
}

impl Level {
    /// What a channel goes by: its own, or its Space's, or else everything.
    pub fn of(channel: Option<Self>, space: Option<Self>) -> Self {
        channel.or(space).unwrap_or_default()
    }

    /// Whether a message is worth telling them about.
    pub fn wants(self, mentioned: bool) -> bool {
        self == Self::All || (self == Self::Mentions && mentioned)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Mentions => "mentions",
            Self::Nothing => "nothing",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        [Self::All, Self::Mentions, Self::Nothing].into_iter().find(|level| level.name() == name)
    }
}

/// What someone wants to be told of besides what each Space and channel is set to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Hearing {
    /// Likes and reposts of their posts, and likes of their comments.
    pub likes: bool,
    /// Comments on their posts. Answers to their own comments and mentions are always told.
    pub comments: bool,
    pub follows: bool,
    /// Words that count as a mention of them, wherever they are said: a whole word or phrase, in any capitals, with `*` for any
    /// letters and `?` for one.
    pub words: Vec<String>,
}

impl Default for Hearing {
    fn default() -> Self {
        Self { likes: true, comments: true, follows: true, words: Vec::new() }
    }
}

/// What is behind someone's own feeds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedPicture {
    pub media: String,
    /// How much of the app's own background lies over it, in percent, up to `MAX_DIM`.
    pub dim: u8,
}

pub const MAX_DIM: u8 = 90;

pub const MAX_KEYWORDS: usize = 30;
/// Characters in one of them.
pub const MAX_KEYWORD: usize = 50;

/// A level someone chose, for a Space or for one channel of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LevelSet {
    pub space: Id,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<Id>,
    pub level: Level,
}

/// Something about signing in that changed and that this person hasn't said they've seen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecurityNote {
    /// Its number in the account's log.
    pub n: i64,
    pub at: i64,
    pub what: String,
    /// The session it was done from, if it was done from one. That one isn't told.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<Id>,
}

/// A security change in words, for the screens and for notices.
pub fn security_words(what: &str) -> &'static str {
    match what {
        "password" => "Your password was changed.",
        "passkey.added" => "A passkey was added to your account.",
        "passkey.removed" => "A passkey was removed from your account.",
        "authenticator.on" => "An authenticator app was added to your account.",
        "authenticator.off" => "The authenticator app was removed from your account.",
        "recovery.used" => "A recovery code was used to sign in to your account.",
        "recovery.new" => "New recovery codes were made for your account.",
        "keys.given" => "A new device can read your DMs.",
        "keys.recovered" => "Your recovery key was used to read your DMs on a new device.",
        "keys.new" => "Your account started over with new keys for DMs. Older DMs can't be read any more.",
        "keys.backup" => "A new recovery key was made for your DMs.",
        "second.removed" => "An admin of this server removed your second step.",
        _ => "Something about signing in to your account changed.",
    }
}

/// A notification, for the person it is sent to: over the connection to an app that is open, or in a push.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Notice {
    /// Plain text.
    pub title: String,
    pub body: String,
    /// Where a click goes, as a path on the server's own site.
    pub url: String,
    /// Notices with the same tag replace each other: a channel's ID, or `security`.
    pub tag: String,
    /// The message it is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<Id>,
    /// It only brings one already there up to date: no sound, no popping up again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quiet: bool,
}
