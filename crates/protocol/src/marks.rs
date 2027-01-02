//! What others did to a message: reactions, a pin, answers in its thread, votes. It is kept with the message,
//! and [`Message::follow`] is the one place that says what an event does to it.
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{Change, Id, Message, is_emote_name};

/// Different reactions on one message.
pub const MAX_REACTIONS: usize = 20;
/// Reactions and votes on one message, everyone's together.
pub const MAX_MARKS: usize = 1000;
/// Pinned messages in one channel.
pub const MAX_PINS: i64 = 100;
/// Answers of a poll, and how long each may be.
pub const MAX_OPTIONS: usize = 20;
pub const MAX_OPTION: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Marks {
    /// In the order they were first made.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reactions: Vec<Reaction>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    /// How much there is in its thread, if there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replies: Option<Replies>,
    /// The message's text is what it asks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll: Option<Poll>,
    /// It tells of this event in the Space's calendar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<Id>,
    /// Not safe for work: apps cover what it shows until someone wants to see it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub nsfw: bool,
    /// A moderator says so, and the author can't take that back.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub nsfw_forced: bool,
    /// Its author says so too, which stays when a moderator takes back theirs. Only said beside `nsfw_forced`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub nsfw_own: bool,
}

/// Who says that something is not safe for work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Nsfw {
    pub author: bool,
    pub moderator: bool,
}

impl Nsfw {
    /// From the three fields that a message, a post and a comment have.
    pub fn of(nsfw: bool, forced: bool, own: bool) -> Self {
        Self { author: nsfw && (own || !forced), moderator: nsfw && forced }
    }

    /// And back to them.
    pub fn fields(self) -> (bool, bool, bool) {
        (self.author || self.moderator, self.moderator, self.author && self.moderator)
    }

    /// What it is after its author (`mine`) or a moderator marked it or took that back. Whether they may isn't asked.
    pub fn after(self, nsfw: bool, mine: bool) -> Self {
        match (nsfw, mine) {
            (true, true) => Self { author: true, ..self },
            (true, false) => Self { moderator: true, ..self },
            // An author who may take back a moderator's wants none at all.
            (false, true) => Self::default(),
            // First the moderators' own word, and what the author said only after that.
            (false, false) => Self { author: self.author && self.moderator, moderator: false },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reaction {
    /// An emoji, or a custom emote's name in colons.
    pub what: String,
    /// Full names, first come first.
    pub by: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Replies {
    pub count: i64,
    /// When the newest one was sent.
    pub at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Poll {
    pub options: Vec<String>,
    /// How many of them one person may choose.
    pub most: u32,
    /// Apps show no results before it has ended.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ended: bool,
    /// Who chose each option, by full name. Left out of a new poll.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub votes: Vec<Vec<String>>,
}

impl Poll {
    /// Whether one like this can be started.
    pub fn is_fine(&self) -> bool {
        let said = |option: &String| !option.trim().is_empty() && option.chars().count() <= MAX_OPTION;
        (2..=MAX_OPTIONS).contains(&self.options.len()) && self.options.iter().all(said) && (1..=self.options.len()).contains(&(self.most as usize)) && !self.ended && self.votes.is_empty()
    }

    /// What the server gets of a poll in a DM: that it is one. What it asks and its options are encrypted, and how many
    /// there are isn't said either.
    pub fn sealed() -> Self {
        Self { options: vec![String::new(); MAX_OPTIONS], most: MAX_OPTIONS as u32, hidden: false, ended: false, votes: Vec::new() }
    }

    /// Whether it is one of those, with whatever votes.
    pub fn is_sealed(&self) -> bool {
        self.options.len() == MAX_OPTIONS && self.options.iter().all(String::is_empty)
    }

    /// The poll that was encrypted, with the votes the server has for it. `None` if there can't be one like it.
    pub fn opened(&self, inside: Self) -> Option<Self> {
        let mut poll = Self { ended: false, votes: Vec::new(), ..inside };
        if !poll.is_fine() {
            return None;
        }
        let mut chosen: BTreeMap<&str, Vec<u32>> = BTreeMap::new();
        for (at, by) in self.votes.iter().enumerate() {
            by.iter().for_each(|name| chosen.entry(name).or_default().push(at as u32));
        }
        poll.votes = self.votes.iter().take(poll.options.len()).map(|by| by.iter().filter(|name| chosen.get(name.as_str()).is_some_and(|options| poll.allows(options))).cloned().collect()).collect();
        poll.ended = self.ended;
        Some(poll)
    }

    /// Whether someone can choose these. The server checks it too, but of an encrypted poll it doesn't know.
    fn allows(&self, options: &[u32]) -> bool {
        options.len() <= self.most as usize && options.iter().enumerate().all(|(at, option)| (*option as usize) < self.options.len() && !options[..at].contains(option))
    }

    /// What someone chose.
    pub fn of(&self, name: &str) -> Vec<u32> {
        self.votes.iter().enumerate().filter(|(_, by)| by.iter().any(|other| other == name)).map(|(at, _)| at as u32).collect()
    }

    /// One that makes no sense is none.
    fn vote(&mut self, name: &str, options: &[u32]) {
        let options = if self.allows(options) { options } else { &[] };
        self.votes.resize(self.options.len(), Vec::new());
        for (at, by) in self.votes.iter_mut().enumerate() {
            by.retain(|other| other != name);
            if options.contains(&(at as u32)) {
                by.push(name.into());
            }
        }
    }
}

impl Marks {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Reactions and votes.
    pub fn count(&self) -> usize {
        self.reactions.iter().map(|reaction| reaction.by.len()).sum::<usize>() + self.poll.iter().flat_map(|poll| &poll.votes).map(Vec::len).sum::<usize>()
    }

    /// Whether someone reacted with this.
    pub fn has(&self, what: &str, name: &str) -> bool {
        self.reactions.iter().any(|reaction| reaction.what == what && reaction.by.iter().any(|other| other == name))
    }

    fn react(&mut self, what: &str, name: &str, on: bool) {
        if on == self.has(what, name) {
            return;
        }
        match self.reactions.iter_mut().find(|reaction| reaction.what == what) {
            Some(reaction) if on => reaction.by.push(name.into()),
            Some(reaction) => reaction.by.retain(|other| other != name),
            None => self.reactions.push(Reaction { what: what.into(), by: vec![name.into()] }),
        }
        self.reactions.retain(|reaction| !reaction.by.is_empty());
    }

    pub fn weight(&self) -> usize {
        let names = |by: &[String]| by.iter().map(|name| name.len() + 4).sum::<usize>();
        let poll = self.poll.as_ref().map_or(0, |poll| 60 + poll.options.iter().map(|option| option.len() + 4).sum::<usize>() + poll.votes.iter().map(|by| names(by) + 4).sum::<usize>());
        60 + poll + self.reactions.iter().map(|reaction| 20 + reaction.what.len() + names(&reaction.by)).sum::<usize>()
    }
}

impl Change {
    /// The messages it changes, apart from a new one itself: the one it is about, and the one whose thread that
    /// is in.
    pub fn touches(&self) -> impl Iterator<Item = Id> {
        let (about, thread) = match self {
            Self::MessageNew(message) => (None, message.thread),
            Self::MessageEdited(message) => (Some(message.id), None),
            Self::MessageDeleted { id, thread } => (Some(*id), *thread),
            Self::MessageEmbeds { id, .. } | Self::MessageReacted { id, .. } | Self::MessagePinned { id, .. } | Self::MessageNsfw { id, .. } | Self::PollVoted { id, .. } | Self::PollEnded { id } => (Some(*id), None),
            _ => (None, None),
        };
        about.into_iter().chain(thread)
    }
}

impl Message {
    /// Makes it what it is after an event: its number, its time, and who did it. False if that changes nothing
    /// here, because the event is about something else or no news.
    pub fn follow(&mut self, n: i64, at: i64, by: &str, change: &Change) -> bool {
        if n <= self.changed || !change.touches().any(|id| id == self.id) {
            return false;
        }
        match change {
            Change::MessageNew(_) => {
                let count = self.marks.replies.map_or(0, |replies| replies.count);
                self.marks.replies = Some(Replies { count: count + 1, at });
            }
            Change::MessageDeleted { id, .. } if *id != self.id => {
                self.marks.replies = self.marks.replies.map(|replies| Replies { count: replies.count - 1, ..replies }).filter(|replies| replies.count > 0);
            }
            // What was answered to it is still there.
            Change::MessageDeleted { .. } => {
                let marks = Marks { replies: self.marks.replies, ..Marks::default() };
                (self.text, self.deleted, self.marks) = (String::new(), true, marks);
                (self.files, self.embeds, self.mentions, self.secret) = (Vec::new(), Vec::new(), Default::default(), None);
            }
            Change::MessageEdited(new) => *self = new.clone(),
            _ if self.deleted => return false,
            // Nobody but its writer knows what is in an encrypted message, so whoever says this made it up.
            Change::MessageEmbeds { .. } if self.secret.is_some() => return false,
            Change::MessageEmbeds { embeds, .. } => self.embeds.clone_from(embeds),
            Change::MessageReacted { what, on, .. } => self.marks.react(what, by, *on),
            Change::MessagePinned { pinned, .. } => self.marks.pinned = *pinned,
            Change::MessageNsfw { nsfw, forced, own, .. } => (self.marks.nsfw, self.marks.nsfw_forced, self.marks.nsfw_own) = (*nsfw, *nsfw && *forced, *nsfw && *forced && *own),
            Change::PollVoted { options, .. } => if let Some(poll) = &mut self.marks.poll {
                poll.vote(by, options);
            },
            Change::PollEnded { .. } => if let Some(poll) = &mut self.marks.poll {
                poll.ended = true;
            },
            _ => return false,
        }
        self.changed = n;
        true
    }
}

/// Whether this can be reacted with: one emoji, or a custom emote's name in colons.
pub fn is_reaction(what: &str) -> bool {
    if let Some(name) = what.strip_prefix(':').and_then(|rest| rest.strip_suffix(':')) {
        return is_emote_name(name);
    }
    let picture = |c: char| matches!(c, '©' | '®' | '\u{203c}' | '\u{2049}' | '\u{20e3}' | '\u{2122}' | '\u{2139}' | '\u{2190}'..='\u{23ff}' | '\u{24c2}' | '\u{25a0}'..='\u{27bf}' | '\u{2900}'..='\u{297f}' | '\u{2b00}'..='\u{2bff}' | '\u{3030}' | '\u{303d}' | '\u{3297}' | '\u{3299}' | '\u{1f000}'..='\u{1faff}');
    let joins = |c: char| matches!(c, '\u{200d}' | '\u{fe0f}' | '\u{e0020}'..='\u{e007f}');
    let key = |c: char| c.is_ascii_digit() || c == '#' || c == '*';
    what.chars().count() <= 16 && what.chars().any(picture) && what.chars().all(|c| picture(c) || joins(c) || key(c)) && (!what.chars().any(key) || what.contains('\u{20e3}'))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const MOCHI: &str = "@mochi:purr.example";
    const LUNA: &str = "@luna:purr.example";

    fn message(n: i64) -> Message {
        Message { hook: None, id: Id::new(), n, changed: n, at: n, by: MOCHI.into(), text: "nap?".into(), reply: None, thread: None, edited: false, deleted: false, files: vec![], mentions: Default::default(), embeds: vec![], marks: Marks::default(), secret: None }
    }

    #[test]
    fn an_event_counts_once_and_only_for_its_message() {
        let mut said = message(5);
        let react = |what: &str, on| Change::MessageReacted { id: said.id, what: what.into(), on };
        let (heart, gone, other) = (react("❤️", true), react("❤️", false), Change::MessageReacted { id: Id::new(), what: "❤️".into(), on: true });
        assert!(said.follow(6, 6, LUNA, &heart) && said.follow(7, 7, MOCHI, &heart));
        assert!(!said.follow(7, 7, LUNA, &gone) && !said.follow(9, 9, LUNA, &other), "old news, and another's");
        assert_eq!((said.marks.reactions[0].by.as_slice(), said.changed), (&[LUNA.to_owned(), MOCHI.into()][..], 7));
        // Twice the same is one.
        assert!(said.follow(8, 8, LUNA, &heart) && said.marks.count() == 2);
        assert!(said.follow(9, 9, LUNA, &gone) && said.follow(10, 10, MOCHI, &gone) && said.marks.is_empty());
    }

    #[test]
    fn a_thread_counts_what_is_in_it() {
        let mut root = message(1);
        let answer = |n| Message { thread: Some(root.id), ..message(n) };
        let (first, second) = (answer(2), answer(3));
        assert!(root.follow(2, 20, LUNA, &Change::MessageNew(first.clone())) && root.follow(3, 30, LUNA, &Change::MessageNew(second)));
        assert_eq!(root.marks.replies, Some(Replies { count: 2, at: 30 }));
        // Its answers outlive it.
        assert!(root.follow(4, 40, MOCHI, &Change::MessageDeleted { id: root.id, thread: None }));
        assert!(root.deleted && root.text.is_empty() && root.marks.replies.is_some());
        assert!(root.follow(5, 50, LUNA, &Change::MessageDeleted { id: first.id, thread: Some(root.id) }));
        assert_eq!(root.marks.replies.unwrap().count, 1);
        assert!(!root.follow(6, 60, LUNA, &Change::MessageReacted { id: root.id, what: "❤️".into(), on: true }));
    }

    #[test]
    fn the_author_and_a_moderator_each_have_their_say() {
        let none = Nsfw::default();
        let (author, moderator) = (none.after(true, true), none.after(true, false));
        let both = author.after(true, false);
        assert_eq!([none, author, moderator, both].map(Nsfw::fields), [(false, false, false), (true, false, false), (true, true, false), (true, true, true)]);
        assert_eq!((both, both.after(false, false), author.after(false, false), moderator.after(false, false)), (moderator.after(true, true), author, none, none));
        assert_eq!((both.after(false, true), both.after(true, false)), (none, both), "an author who is a moderator takes back all of it");
        for one in [none, author, moderator, both] {
            let (nsfw, forced, own) = one.fields();
            assert_eq!(Nsfw::of(nsfw, forced, own), one);
        }
        // A server that doesn't say whose it is: a moderator's alone.
        assert_eq!(Nsfw::of(true, true, false), moderator);
        let mut said = message(1);
        assert!(said.follow(2, 2, LUNA, &Change::MessageNsfw { id: said.id, nsfw: true, forced: true, own: true }) && said.marks.nsfw_own);
        assert!(said.follow(3, 3, LUNA, &Change::MessageNsfw { id: said.id, nsfw: true, forced: false, own: false }) && said.marks.nsfw && !said.marks.nsfw_forced && !said.marks.nsfw_own);
    }

    #[test]
    fn a_vote_replaces_the_one_before() {
        let mut asks = message(1);
        asks.marks.poll = Some(Poll { options: ["bed", "sofa", "box"].map(String::from).into(), most: 2, hidden: false, ended: false, votes: vec![] });
        assert!(asks.marks.poll.as_ref().unwrap().is_fine());
        let vote = |options: &[u32]| Change::PollVoted { id: asks.id, options: options.into() };
        let (both, one, none) = (vote(&[0, 2]), vote(&[1]), vote(&[]));
        assert!(asks.follow(2, 2, LUNA, &both) && asks.marks.poll.as_ref().unwrap().of(LUNA) == [0, 2]);
        assert!(asks.follow(3, 3, LUNA, &one) && asks.follow(4, 4, MOCHI, &one) && asks.marks.count() == 2);
        assert!(asks.follow(5, 5, LUNA, &none) && asks.marks.poll.as_ref().unwrap().of(LUNA).is_empty());
        assert!(asks.follow(6, 6, MOCHI, &Change::PollEnded { id: asks.id }) && asks.marks.poll.unwrap().ended);
    }

    #[test]
    fn an_encrypted_poll_counts_only_votes_that_make_sense() {
        let options = || ["bed", "sofa", "box"].map(String::from).to_vec();
        let inside = Poll { options: options(), most: 2, hidden: true, ended: false, votes: vec![] };
        // To the server all of these could be chosen.
        let votes: [(&str, &[u32]); 5] = [(LUNA, &[2, 0]), (MOCHI, &[1]), ("@tofu:a", &[0, 1, 2]), ("@kiki:a", &[7]), ("@biscuit:a", &[1, 19])];
        let (mut theirs, mut live) = (message(1), message(1));
        (theirs.marks.poll, live.marks.poll) = (Some(Poll::sealed()), Poll::sealed().opened(inside.clone()));
        assert_eq!(live.marks.poll, Some(inside.clone()));
        for (at, (name, options)) in votes.into_iter().enumerate() {
            let n = at as i64 + 2;
            for message in [&mut theirs, &mut live] {
                let vote = Change::PollVoted { id: message.id, options: options.into() };
                assert!(message.follow(n, n, name, &vote));
            }
        }
        let server = theirs.marks.poll.unwrap();
        assert!(server.is_sealed() && server.votes.iter().map(Vec::len).sum::<usize>() == 9);
        let counted = server.opened(inside.clone()).unwrap();
        assert_eq!(counted.votes, [vec![LUNA.to_owned()], vec![MOCHI.into()], vec![LUNA.into()]]);
        assert_eq!(Some(counted), live.marks.poll, "the same, whether one saw the votes come or reads them later");
        assert!(Poll { ended: true, ..Poll::sealed() }.opened(inside.clone()).unwrap().ended);
        // What is inside says nothing of votes, and has to be a poll.
        let claimed = Poll { ended: true, votes: vec![vec![LUNA.into()]], ..inside.clone() };
        assert_eq!(Poll::sealed().opened(claimed), Some(inside.clone()));
        for wrong in [Poll { options: vec!["bed".into()], ..inside.clone() }, Poll { most: 9, ..inside.clone() }, Poll { options: vec![String::new(); 3], ..inside }] {
            assert_eq!(Poll::sealed().opened(wrong), None);
        }
    }

    #[test]
    fn only_emoji_and_emotes_are_reactions() {
        for fine in ["❤️", "👍🏽", "👩‍👩‍👧", "🏴󠁧󠁢󠁷󠁬󠁳󠁿", "🇯🇵", "#️⃣", "3⃣", "ℹ️", "Ⓜ️", "🫠", ":nap_time:", "©"] {
            assert!(is_reaction(fine), "{fine}");
        }
        for wrong in ["", "nap", "3", "#", "❤️ ", "a❤️", ":a b:", ":", "::", "<b>", "\u{200d}", "\u{202e}❤️", &"🐱".repeat(17)] {
            assert!(!is_reaction(wrong), "{wrong}");
        }
    }
}
