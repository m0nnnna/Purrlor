//! A Space's calendar, and messages to be reminded of.
use serde::{Deserialize, Serialize};

use crate::{Id, playable};

/// Events of a Space that aren't over yet.
pub const MAX_EVENTS: usize = 200;
/// What an event is called, in characters.
pub const MAX_EVENT_TITLE: usize = 200;
pub const MAX_EVENT_TEXT: usize = 4000;
pub const MAX_EVENT_PLACE: usize = 500;
/// Events that are over and still shown.
pub const PAST_EVENTS: usize = 20;
/// How long before an event whoever goes is told, in milliseconds.
pub const EVENT_SOON: i64 = 15 * 60 * 1000;
/// Messages one person waits to be reminded of.
pub const MAX_REMINDERS: i64 = 200;
/// How long an event is that doesn't say.
const HOUR: i64 = 60 * 60 * 1000;

/// What an event is, as whoever makes it says. Times are in milliseconds since 1970.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Plan {
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    pub start: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<i64>,
    /// The channel of the Space it is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<Id>,
    /// Somewhere else.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub place: String,
    /// What is played in that channel, which is a voice channel then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub party: Option<Party>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Party {
    pub url: String,
    /// Only to be heard.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub listen: bool,
}

impl Plan {
    pub fn over(&self) -> i64 {
        self.end.unwrap_or(self.start.saturating_add(HOUR))
    }

    pub fn is_live(&self, now: i64) -> bool {
        self.start <= now && now < self.over()
    }

    /// Whether an event can be like this, apart from where it is.
    pub fn is_fine(&self) -> bool {
        // Somewhere in the years that a calendar can show.
        const LAST: i64 = 253_402_300_799_000;
        let fits = |text: &str, most: usize| text.chars().count() <= most;
        let title = !self.title.trim().is_empty() && fits(&self.title, MAX_EVENT_TITLE) && !self.title.contains('\n');
        let times = (0..=LAST).contains(&self.start) && self.end.is_none_or(|end| end > self.start && end <= LAST);
        let party = self.party.as_ref().is_none_or(|party| self.channel.is_some() && playable(&party.url).is_some());
        title && times && party && fits(&self.text, MAX_EVENT_TEXT) && fits(&self.place, MAX_EVENT_PLACE)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Coming {
    Going,
    Interested,
}

/// An event in a Space's calendar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalendarEvent {
    pub id: Id,
    #[serde(flatten)]
    pub plan: Plan,
    /// Who made it.
    pub by: String,
    #[serde(default)]
    pub going: i64,
    #[serde(default)]
    pub interested: i64,
    /// What this person has said. Not in the log, which is the same for everyone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mine: Option<Coming>,
}

/// What someone has said of an event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attending {
    pub event: Id,
    pub account: Id,
    pub coming: Coming,
}

/// A message to be reminded of. Once its time has come it stays until the person takes it off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reminder {
    pub message: Id,
    pub space: Id,
    pub channel: Id,
    pub at: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans() {
        let plan = Plan { title: "Movie night".into(), start: 1000, ..Plan::default() };
        assert!(plan.is_fine() && plan.is_live(1000) && !plan.is_live(999) && !plan.is_live(1000 + HOUR));
        assert!(!Plan { title: " ".into(), ..plan.clone() }.is_fine());
        assert!(!Plan { end: Some(1000), ..plan.clone() }.is_fine());
        assert!(!Plan { start: -1, ..plan.clone() }.is_fine() && !Plan { start: i64::MAX, ..plan.clone() }.is_fine());
        let party = Some(Party { url: "https://youtu.be/dQw4w9WgXcQ".into(), listen: false });
        assert!(!Plan { party: party.clone(), ..plan.clone() }.is_fine(), "nowhere to watch it");
        assert!(Plan { party, channel: Some(Id::new()), ..plan.clone() }.is_fine());
        assert!(!Plan { party: Some(Party { url: "javascript:1".into(), listen: false }), channel: Some(Id::new()), ..plan }.is_fine());
    }
}
