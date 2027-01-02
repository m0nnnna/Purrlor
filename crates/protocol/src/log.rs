use std::collections::BTreeMap;

use ciborium::Value;
use serde::{Deserialize, Serialize};

use crate::{CalendarEvent, Coming, Dm, Embed, Emote, File, Hook, Id, Level, LevelSet, Marks, Mentions, Permissions, PostsAt, Previews, Reminder, Secret, SecurityNote, again, can::Standing};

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

/// The kind of an event that only says that something about a copied Space changed. Apps never get one.
pub const SILENT: &str = "state";

impl Event {
    /// Stands for changes that a server was told of all at once.
    pub fn silent(n: i64, at: i64) -> Self {
        Self { n, at, by: String::new(), channel: None, kind: SILENT.into(), data: Value::Null }
    }

    /// What changed, or `None` for a kind this version doesn't know.
    pub fn change(&self) -> Option<Change> {
        let whole = Value::Map(vec![
            (Value::Text("kind".into()), Value::Text(self.kind.clone())),
            (Value::Text("data".into()), self.data.clone()),
        ]);
        again(&whole).ok()
    }
}

tagged! { "kind" "data" "Change"
/// The kinds of event.
pub enum Change as ReadChange {
    // In a Space's log.
    #[serde(rename = "space.changed")]
    SpaceChanged(Space),
    /// A role, new or changed, as it is now.
    #[serde(rename = "role.changed")]
    RoleChanged(Role),
    #[serde(rename = "role.deleted")]
    RoleDeleted { role: Id },
    /// Every role but Member, lowest first.
    #[serde(rename = "role.ordered")]
    RoleOrdered { roles: Vec<Id> },
    /// A channel as it is now: new, changed, or one this person can see from now on.
    #[serde(rename = "channel.changed")]
    ChannelChanged(Channel),
    /// It is gone, or this person can't see it any more. Which of the two isn't said.
    #[serde(rename = "channel.deleted")]
    ChannelDeleted { channel: Id },
    /// An emote, new or renamed.
    #[serde(rename = "emote.changed")]
    EmoteChanged(Emote),
    #[serde(rename = "emote.deleted")]
    EmoteDeleted { emote: Id },
    /// Something in the calendar, new or changed.
    #[serde(rename = "event.changed")]
    EventChanged(CalendarEvent),
    #[serde(rename = "event.deleted")]
    EventDeleted { event: Id },
    /// What someone says of an event now, and how many say what. Without `coming` they have taken it back.
    #[serde(rename = "event.answered")]
    EventAnswered {
        event: Id,
        account: Id,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        coming: Option<Coming>,
        going: i64,
        interested: i64,
    },
    /// Someone put a post in this Space. `last` is its number.
    #[serde(rename = "space.posts")]
    SpacePosts { last: i64 },
    #[serde(rename = "member.joined")]
    MemberJoined(Member),
    #[serde(rename = "member.changed")]
    MemberChanged(Member),
    #[serde(rename = "member.left")]
    MemberLeft { account: Id },
    #[serde(rename = "message.new")]
    MessageNew(Message),
    /// The message as it is now. An edit doesn't say what it was before.
    #[serde(rename = "message.edited")]
    MessageEdited(Message),
    /// `thread` says whose thread it was in.
    #[serde(rename = "message.deleted")]
    MessageDeleted {
        id: Id,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread: Option<Id>,
    },
    /// Whoever did it reacted, or took that back.
    #[serde(rename = "message.reacted")]
    MessageReacted { id: Id, what: String, on: bool },
    #[serde(rename = "message.pinned")]
    MessagePinned { id: Id, pinned: bool },
    /// It was marked not safe for work, or that was taken back. `forced`: by a moderator, and with `own` by its author too.
    #[serde(rename = "message.nsfw")]
    MessageNsfw {
        id: Id,
        nsfw: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        forced: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        own: bool,
    },
    /// What whoever did it chooses now, in place of what they chose before.
    #[serde(rename = "poll.voted")]
    PollVoted { id: Id, options: Vec<u32> },
    #[serde(rename = "poll.ended")]
    PollEnded { id: Id },
    /// Someone is in a voice channel. An account is in one at a time, and leaves it before it joins another.
    #[serde(rename = "voice.joined")]
    VoiceJoined(InCall),
    #[serde(rename = "voice.left")]
    VoiceLeft { channel: Id, account: Id },
    /// What the server made of a message's links, or what is left after one was removed.
    #[serde(rename = "message.embeds")]
    MessageEmbeds { id: Id, embeds: Vec<Embed> },

    // In an account's log.
    #[serde(rename = "space.joined")]
    SpaceJoined { space: Id },
    #[serde(rename = "space.gone")]
    SpaceGone { space: Id },
    #[serde(rename = "read")]
    Read { channel: Id, n: i64 },
    /// They have looked at a Space's posts up to this number.
    #[serde(rename = "posts.seen")]
    PostsSeen { space: Id, n: i64 },
    /// They have seen a Space's news of this time.
    #[serde(rename = "news.seen")]
    NewsSeen { space: Id, at: i64 },
    /// The order in which they want their Spaces. Those that aren't in it come after.
    #[serde(rename = "spaces.ordered")]
    SpacesOrdered { spaces: Vec<Id> },
    /// They took a DM off their list, until something newer than `n` is in it.
    #[serde(rename = "dm.away")]
    DmAway { space: Id, n: i64 },
    /// What they chose about links.
    #[serde(rename = "previews.set")]
    PreviewsSet(Previews),
    /// Something about signing in changed: shown to the person, so they notice if it wasn't them.
    #[serde(rename = "security")]
    Security {
        what: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<Id>,
    },
    /// Security notices up to this number have been seen.
    #[serde(rename = "security.seen")]
    SecuritySeen { n: i64 },
    /// Something about the account's keys for DMs changed: ask for them again.
    #[serde(rename = "keys.changed")]
    KeysChanged {},
    /// They want nothing more to do with someone, or again.
    #[serde(rename = "person.blocked")]
    PersonBlocked { person: Account, blocked: bool },
    /// They want a post, comment or message covered as not safe for work, for themselves only, or no more.
    #[serde(rename = "nsfw.mine")]
    NsfwMine { id: Id, nsfw: bool },
    /// They have saved a message to find it again, or taken it off that list.
    #[serde(rename = "message.saved")]
    MessageSaved { message: Id, saved: bool },
    /// A message to be reminded of, or the same one at another time.
    #[serde(rename = "reminder.set")]
    ReminderSet(Reminder),
    #[serde(rename = "reminder.dropped")]
    ReminderDropped { message: Id },
    /// How much they want to hear from a Space or a channel. Without one it goes back to the default.
    #[serde(rename = "notify.level")]
    Level {
        space: Id,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel: Option<Id>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        level: Option<Level>,
    },
}
}

impl Change {
    /// Whether it changes a Space's roles or channels, and so perhaps who can see what.
    pub fn shapes(&self) -> bool {
        matches!(self, Self::SpaceChanged(_) | Self::RoleChanged(_) | Self::RoleDeleted { .. } | Self::RoleOrdered { .. } | Self::ChannelChanged(_) | Self::ChannelDeleted { .. })
    }

    /// The voice channel a change is about. Nobody who can't see that channel may hear of it.
    pub fn call(&self) -> Option<Id> {
        match self {
            Self::VoiceJoined(InCall { channel, .. }) | Self::VoiceLeft { channel, .. } => Some(*channel),
            _ => None,
        }
    }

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
    #[serde(default)]
    pub description: String,
    /// The account that can do everything.
    pub owner: Id,
    /// Anyone may join.
    #[serde(default)]
    pub public: bool,
    /// It is `public`, and shows what is posted in it to everyone with an account, here and on other servers.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub open: bool,
    /// It is a DM, and these are the people in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dm: Option<Dm>,
    /// The server it lives on, if that isn't the one the app is connected to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    /// Its picture, as [`File::media`](crate::File) names one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// When its news was last written for everyone to see, or 0 for none. Who hasn't seen that is shown it first.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub news: i64,
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

/// How long a Space's news can be, in characters.
pub const MAX_NEWS: usize = 10_000;

/// What a Space's news says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceNews {
    pub text: String,
    /// When it was last changed, and by whom.
    pub at: i64,
    pub by: String,
}

/// What a message said at a time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Version {
    pub text: String,
    /// When it was written. 0 if that isn't known.
    pub at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Role {
    /// Member, which everyone holds, has the Space's own ID.
    pub id: Id,
    pub name: String,
    /// `#rrggbb`, or empty.
    #[serde(default)]
    pub color: String,
    /// Higher is more. Member is 0.
    pub position: i64,
    pub can: Permissions,
}

/// What one role may or may not do in one channel, whatever the role says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub role: Id,
    #[serde(default)]
    pub allow: Permissions,
    #[serde(default)]
    pub deny: Permissions,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    #[default]
    Text,
    Voice,
    /// A heading that other channels are under.
    Category,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Channel {
    pub id: Id,
    pub name: String,
    #[serde(default)]
    pub kind: Kind,
    /// The category it is under. That may be one this person can't see.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<Id>,
    /// Lower comes first. Only good for sorting: the numbers have holes.
    pub position: i64,
    #[serde(default)]
    pub topic: String,
    /// Seconds each person waits between messages.
    #[serde(default)]
    pub slowmode: u32,
    /// Not safe for work: whoever opens it first is asked whether they want to.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub nsfw: bool,
    /// What links show has no players here, only pictures.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_players: bool,
    /// Its picture, as `purr.example/<hash>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default)]
    pub rules: Vec<Rule>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Member {
    pub account: Id,
    pub name: String,
    /// Member isn't listed.
    #[serde(default)]
    pub roles: Vec<Id>,
    /// They may only read until then, in the server's milliseconds.
    #[serde(default)]
    pub timeout: i64,
    /// They can't speak in voice channels, whatever their roles say.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub muted: bool,
    /// What they are called in this Space, if that isn't what they are called elsewhere.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub nick: String,
}

/// Someone in a voice channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InCall {
    pub channel: Id,
    pub account: Id,
    pub name: String,
    /// What their app last said: nobody hears them, and they hear nobody.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub muted: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deaf: bool,
    /// They share a screen.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub screen: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Invite {
    /// Also what is in the link: 74 of its bits are random.
    pub id: Id,
    pub by: String,
    pub used: i64,
    /// How often it can be used, if there is a limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uses: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<i64>,
    /// The one it is for, if it is for one person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ban {
    pub account: Id,
    pub name: String,
    pub by: String,
    pub reason: String,
    pub at: i64,
}

/// One line of a Space's audit log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Audit {
    pub id: i64,
    pub at: i64,
    pub by: String,
    /// The action, such as `member.kick`.
    pub action: String,
    /// Who or what it was done to, as it was called then.
    pub about: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub id: Id,
    /// `@mochi:purr.example`
    pub name: String,
}

/// A message as it is now.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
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
    /// The message whose thread it is in. Apps show it there and not among the others.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<Id>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub edited: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deleted: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<File>,
    /// Who it mentions, as the server worked out from the text.
    #[serde(default, skip_serializing_if = "Mentions::is_empty")]
    pub mentions: Mentions,
    /// Added by the server after the message is sent.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub embeds: Vec<Embed>,
    /// Reactions, votes and the like.
    #[serde(default, skip_serializing_if = "Marks::is_empty")]
    pub marks: Marks,
    /// In a DM, what the rest is encrypted in. An app takes it out once it has read it, so one that is still
    /// here couldn't be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<Box<Secret>>,
    /// What wrote it, if no person did. `by` is nobody's name then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hook: Option<Box<Hook>>,
}

impl Message {
    /// About how many bytes it takes in a frame.
    pub fn weight(&self) -> usize {
        let embed = |embed: &Embed| [&embed.url, &embed.title, &embed.description, &embed.author, &embed.author_url].iter().map(|text| text.len()).sum::<usize>() + 400 + embed.files().count() * 200;
        let mentions = self.mentions.people.iter().map(|name| name.len() + 4).sum::<usize>() + self.mentions.roles.len() * 40;
        200 + self.marks.weight() + self.secret.as_ref().map_or(0, |secret| secret.weight()) + mentions + self.text.len() + self.files.iter().map(|file| 200 + file.name.len()).sum::<usize>() + self.embeds.iter().map(embed).sum::<usize>()
    }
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
    /// Those of the unread that mention them, up to 100.
    #[serde(default)]
    pub mentions: i64,
}

tagged! { "of" beside "Snapshot"
/// A log's subject as it is now, for an app that is new to it or too far behind.
// Each is made once and taken apart right away.
#[allow(clippy::large_enum_variant)]
pub enum Snapshot as ReadSnapshot {
    Account {
        account: Account,
        spaces: Vec<Id>,
        #[serde(default)]
        levels: Vec<LevelSet>,
        #[serde(default)]
        security: Vec<SecurityNote>,
        /// Those they have blocked.
        #[serde(default)]
        blocked: Vec<Account>,
        /// What they have covered for themselves.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        nsfw: Vec<Id>,
        /// The messages they have saved.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        saved: Vec<Id>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        reminders: Vec<Reminder>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        order: Vec<Id>,
        #[serde(default)]
        previews: Previews,
        /// DMs that are off their list, and up to which message.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        away: BTreeMap<Id, i64>,
    },
    /// Only the channels this person can see. `me` is their own membership.
    Space {
        space: Space,
        roles: Vec<Role>,
        me: Member,
        channels: Vec<Channel>,
        counts: BTreeMap<Id, Counts>,
        #[serde(default)]
        emotes: Vec<Emote>,
        /// Who is in those channels' calls.
        #[serde(default)]
        calls: Vec<InCall>,
        #[serde(default)]
        posts: PostsAt,
        /// What is coming up, and what was last.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        events: Vec<CalendarEvent>,
    },
}
}

impl Space {
    pub fn standing<'a>(&self, roles: &'a [Role], member: &'a Member) -> Standing<'a> {
        Standing { space: self.id, owner: self.owner, dm: self.dm.is_some(), roles, member }
    }
}

/// How many messages someone can save.
pub const MAX_SAVED: i64 = 1000;

/// A message someone has saved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saved {
    pub id: Id,
    pub space: Id,
    pub channel: Id,
    pub at: i64,
    /// Not there if it was deleted, they can't see it any more, or this server has no copy of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<Message>,
}
