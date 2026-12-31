//! Telling those who look after a Space or a server that something isn't right.
use serde::{Deserialize, Serialize};

use crate::{Account, Id};

pub const MAX_REASON: usize = 1000;
/// Words a Space doesn't allow, and how long each may be.
pub const MAX_WORDS: usize = 500;
pub const MAX_WORD: usize = 100;

/// What a report is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "of", rename_all = "snake_case")]
pub enum Reported {
    Message { space: Id, channel: Id, message: Id },
    Post { post: Id },
    Comment { post: Id, comment: Id },
    Story { story: Id },
    Stream { stream: Id },
    Person { account: Id },
    #[serde(other)]
    Unknown,
}

/// How a report was dealt with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Deleted,
    /// Whoever wrote it was put out.
    Removed,
    Banned,
    /// What was reported is marked as not safe for work.
    Nsfw,
    Hidden,
    /// Nothing was wrong with it.
    Dismissed,
    #[serde(other)]
    Unknown,
}

impl Outcome {
    pub fn name(self) -> &'static str {
        match self {
            Self::Deleted => "deleted",
            Self::Removed => "removed",
            Self::Banned => "banned",
            Self::Nsfw => "nsfw",
            Self::Hidden => "hidden",
            Self::Dismissed => "dismissed",
            Self::Unknown => "unknown",
        }
    }

    pub fn from_name(name: &str) -> Self {
        [Self::Deleted, Self::Removed, Self::Banned, Self::Nsfw, Self::Hidden, Self::Dismissed].into_iter().find(|outcome| outcome.name() == name).unwrap_or(Self::Unknown)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub id: Id,
    pub at: i64,
    /// Who reported it.
    pub by: String,
    pub about: Reported,
    /// Who it is from.
    pub author: Account,
    /// Where it is, in words.
    pub place: String,
    /// What it said when it was reported. Of a DM, whatever the reporter's app says it did.
    pub text: String,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done: Option<Closed>,
}

/// What the server calls the place of something in a DM. A channel's begins with `#`.
pub const A_DM: &str = "a DM";

impl Report {
    /// It is about something the server couldn't read, so nobody can check that this is what it said.
    pub fn is_hearsay(&self) -> bool {
        matches!(self.about, Reported::Message { .. }) && self.place == A_DM
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Closed {
    pub by: String,
    pub at: i64,
    pub outcome: Outcome,
}
