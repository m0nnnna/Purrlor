//! What servers say to each other. `docs/protocol.md`, "Between servers".
use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize};

use crate::{Account, Action, Attending, CalendarEvent, Channel, Emote, Event, File, Happened, Here, Id, InCall, Member, Person, PersonKeys, Position, Post, Query, Remark, Role, Space};

/// The version of what servers say to each other. Its own, since servers and apps are updated apart.
pub const PEER_PROTOCOL: u32 = 1;
/// The largest frame or request between servers.
pub const MAX_PEER_FRAME: usize = 4 * 1024 * 1024;
/// The oldest a signed request may be, in seconds.
pub const PEER_CLOCK: i64 = 5 * 60;
/// Messages in one page of a copied channel.
pub const PEER_PAGE: i64 = 200;

/// Said in `knows` by a server that keeps posts for people who are signed in from everyone else. To one that doesn't
/// say it, such a post doesn't exist.
pub const SIGNED_IN: &str = "signed_in";
/// The same of an answer in a thread of comments that someone wrote in.
pub const THREAD: &str = "thread";

/// `GET /.well-known/purrlor`: what an admin elsewhere is shown before approving a server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AboutServer {
    /// The part after the colon in its people's names.
    pub server: String,
    /// Versions of [`PEER_PROTOCOL`] it speaks.
    pub protocols: Vec<u32>,
    /// `https://purr.example`: what the signed addresses begin with.
    pub origin: String,
    /// Ed25519, in base64.
    pub key: String,
    /// Where its calls are, if it has any: `wss://calls.purr.example`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calls: Option<String>,
    /// Whether it is a relay, which others can find each other through.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub relay: bool,
}

/// `POST /api/v1/relay`, signed: what a server tells a relay it uses, every few minutes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayAsk {
    /// Whether it wants to be on the list. Without it, it is taken off.
    pub listed: bool,
}

/// What the relay answers: names of servers and nothing else about them. Whoever hears of one asks that one who
/// it is.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RelayAnswer {
    /// The relay's admin hasn't let this server in yet, so there is no list.
    #[serde(default)]
    pub waiting: bool,
    /// The servers on the list, the relay too, without the one that asks.
    #[serde(default)]
    pub nodes: Vec<String>,
    /// Those the relay's admin has banned.
    #[serde(default)]
    pub blocked: Vec<String>,
}

/// What the server that follows sends on its connection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum FromPeer {
    /// The first frame, and the only one there is.
    Hello {
        protocol: u32,
        /// Its admin wants the public posts of everyone here, and shares theirs.
        #[serde(default)]
        everyone: bool,
        /// Where its calls are, as in [`AboutServer`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        calls: Option<String>,
        /// Where it is in each Space it has a copy of.
        #[serde(default)]
        spaces: BTreeMap<Id, Position>,
        /// Where it is in the list of changes to posts, stories and profiles.
        news: Position,
        /// What it knows of that was added later, such as [`SIGNED_IN`].
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        knows: Vec<String>,
    },
    #[serde(other)]
    Unknown,
}

/// A Space without its messages and members, as far as the server that follows may know it: only channels that
/// one of its people can see.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    pub space: Space,
    /// Its owner's name comes with them, since they may be no member any more.
    pub owner: Account,
    pub roles: Vec<Role>,
    pub channels: Vec<Channel>,
    #[serde(default)]
    pub emotes: Vec<Emote>,
    #[serde(default)]
    pub calls: Vec<InCall>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<CalendarEvent>,
    /// What people of the server that follows have said of those.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attending: Vec<Attending>,
}

/// A member with the events that made them one and last changed them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Placed {
    #[serde(flatten)]
    pub member: Member,
    pub since: i64,
    pub changed: i64,
}

/// Something in the list of changes, as it is now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "news", content = "data", rename_all = "snake_case")]
pub enum News {
    Post(Box<Post>),
    /// It is gone, or not for anyone there any more.
    PostGone { id: Id },
    Story {
        id: Id,
        by: Person,
        at: i64,
        #[serde(default)]
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<Box<File>>,
    },
    StoryGone { id: Id },
    /// A comment the server that is told holds, because a post there shows it.
    Comment(Box<Remark>),
    /// It is gone, or not for anyone there any more.
    CommentGone { id: Id },
    /// How one of its people is shown.
    Person(Person),
    /// The keys and devices of one of its people, for DMs.
    Keys(Box<PersonKeys>),
    /// From a later version.
    Unknown,
}

/// Reads what it knows, so that one thing from a later version doesn't lose the others.
fn each<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<News>, D::Error> {
    let news = Vec::<ciborium::Value>::deserialize(from)?;
    Ok(news.into_iter().map(|one| crate::again(&one).unwrap_or(News::Unknown)).collect())
}

/// What the server that is followed sends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
// Few of these exist at a time.
#[allow(clippy::large_enum_variant)]
pub enum ToPeer {
    Welcome {
        protocol: u32,
        time: i64,
        #[serde(default)]
        everyone: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        calls: Option<String>,
    },
    /// Begin a copy of this Space, or begin it again. Its members follow, and the last page of them completes it.
    Whole { space: Id, at: Position, state: State },
    Members { space: Id, members: Vec<Placed>, more: bool },
    /// Everything from `from` to `to` that this server may know. `state` comes with it when who can see what may
    /// have changed, and is as new as `to` or newer: what is about roles and channels counts there, not in events.
    Batch {
        space: Id,
        epoch: i32,
        from: i64,
        to: i64,
        events: Vec<Event>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        state: Option<State>,
    },
    /// None of its people are in this Space any more: delete the copy.
    Gone { space: Id },
    /// How people are at this moment in Spaces that its own are in. Forgotten with the connection.
    Here { people: Vec<Here> },
    /// Someone writes in a channel one of its people can see, or has stopped.
    Typing { space: Id, channel: Id, name: String, #[serde(default)] words: String, on: bool },
    /// How far people have read in such a channel.
    Reads { space: Id, channel: Id, reads: Vec<(String, i64)> },
    /// Changes up to number `at`.
    News {
        at: Position,
        #[serde(deserialize_with = "each")]
        news: Vec<News>,
    },
    #[serde(other)]
    Unknown,
}

/// One request, in the body of a signed `POST /api/v1/peer/ask`. The answer is a frame like the ones an app gets:
/// `done`, `got`, `history` or `error`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "ask", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum PeerAsk {
    /// Someone of the asking server does something to a thing that lives here.
    Do {
        #[serde(rename = "as")]
        by: Account,
        /// Their session there, which is the name of their device in DMs.
        session: Id,
        #[serde(flatten)]
        action: Action,
        /// What the asking server knows of the files in it. They are fetched from there.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        known: Vec<File>,
    },
    Get {
        #[serde(rename = "as")]
        by: Account,
        session: Id,
        #[serde(flatten)]
        query: Query,
    },
    /// Messages of a channel one of its people can see, before a number, newest first.
    Before { space: Id, channel: Id, before: i64 },
    /// The keys of its own people that the asked server has, for a DM. With `claim` a key package of each device.
    Keys { accounts: Vec<Id>, #[serde(default)] claim: bool },
    /// The asked server's own people by a part of what they are called. Who looks for them isn't said.
    Find { text: String },
    /// The asked server's public Spaces, as an app gets them. Who looks for them isn't said.
    Spaces { #[serde(default)] text: String, #[serde(default)] skip: u32 },
    /// How to show some of the asked server's own people, at most 100. Answered like `find`.
    Faces { names: Vec<String> },
    /// A comment on a post of the asked server that any of the other's people may see, to show it in a post there. Answered
    /// like `get post`, with that one comment.
    Comment { post: Id, comment: Id },
    /// The asked server's own emotes and badges for everyone. Answered like an app, without what is about one person.
    Directory { #[serde(default, skip_serializing_if = "String::is_empty")] known: String },
    /// Something the asked server's people should hear of.
    Tell {
        #[serde(flatten)]
        told: Told,
    },
    #[serde(other)]
    Unknown,
}

/// What one server lets another know, without being asked.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "tell", content = "data", rename_all = "snake_case")]
pub enum Told {
    /// Someone did something with a post or comment of this account, or mentioned them.
    Happened {
        /// Its own, so that it counts once however often it is told.
        id: Id,
        account: Id,
        what: Happened,
        by: Person,
        at: i64,
        post: Id,
        /// Which comment, or the repost.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        about: Option<Id>,
        /// As in [`Activity`](crate::Activity).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        quote: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        remark: bool,
        /// How that begins, or the post itself. Plain text.
        #[serde(default)]
        text: String,
    },
    /// Someone this account waits for takes commissions again.
    Open { account: Id, by: Person, at: i64 },
    /// This account was invited to a Space of the server that tells.
    Invited { account: Id, invite: Id, space: Id, name: String, by: Account, at: i64 },
    /// Such an invite is off: declined, or withdrawn.
    Uninvited { account: Id, invite: Id },
    /// A moderator wants this person in another voice channel.
    Move { account: Id, space: Id, channel: Id },
    /// How its own people are that are in Spaces here.
    Here { people: Vec<Here> },
    /// One of them writes in a channel here, or has stopped.
    Typing { space: Id, channel: Id, name: String, #[serde(default)] words: String, on: bool },
    /// How far they have read in a channel here.
    Reads { space: Id, channel: Id, reads: Vec<(String, i64)> },
    #[serde(other)]
    Unknown,
}
