//! What a server has for everyone: emotes that anyone may use anywhere, and badges that its admins give.
use serde::{Deserialize, Serialize};

use crate::{Emote, Id, is_color};

/// Emotes one person may share with everyone, and all of one server.
pub const MAX_SHARED: i64 = 50;
pub const MAX_ALL_SHARED: i64 = 1000;
/// Kinds of badges of a server, and how many one person can have.
pub const MAX_BADGES: i64 = 200;
pub const MAX_GIVEN: i64 = 5;
/// Letters on a badge.
pub const BADGE: usize = 4;
/// A bug report, and the name of what it is about.
pub const MAX_BUG: usize = 2000;
pub const MAX_PROJECT: usize = 32;

/// A coloured pill behind someone's name. Only the admins of a server make and give them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Badge {
    pub id: Id,
    pub text: String,
    /// `#aa66ff`
    pub color: String,
}

impl Badge {
    pub fn is_fine(&self) -> bool {
        (1..=BADGE).contains(&self.text.len()) && self.text.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"!?*+$#&".contains(&byte)) && is_color(&self.color)
    }
}

/// An emote that can be used everywhere, and whose it is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Shared {
    #[serde(flatten)]
    pub emote: Emote,
    pub by: String,
}

/// All of it, of this server and those it knows.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Directory {
    #[serde(default)]
    pub badges: Vec<Badge>,
    /// Who wears which, by full name, in the order they chose.
    #[serde(default)]
    pub worn: Vec<(String, Vec<Id>)>,
    /// Those of this server come first: of two with one name, the first is meant.
    #[serde(default)]
    pub emotes: Vec<Shared>,
    /// What bugs can be reported of on this server.
    #[serde(default)]
    pub projects: Vec<String>,
}

pub fn is_project(name: &str) -> bool {
    (1..=MAX_PROJECT).contains(&name.len()) && !name.starts_with(['-', '_']) && name.bytes().all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn badges_and_projects() {
        let badge = |text: &str, color: &str| Badge { id: Id::new(), text: text.into(), color: color.into() }.is_fine();
        assert!(badge("STAR", "#aa66ff") && badge("1!", "#000000"));
        assert!(!badge("", "#aa66ff") && !badge("STARS", "#aa66ff") && !badge("é", "#aa66ff") && !badge("STAR", "red"));
        assert!(is_project("purrlor") && is_project("nte-2") && !is_project("Purrlor") && !is_project("-x") && !is_project(""));
    }
}
