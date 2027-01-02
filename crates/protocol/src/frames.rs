use std::{collections::BTreeMap, fmt};

use serde::{Deserialize, Serialize};

use crate::{Account, AccountKeys, Previews, FeedPicture, Activity, Addresses, Audience, Audit, Ban, ByteBuf, Badge, Coming, Comment, Counts, Device, Directory, Embed, Event, Feed, File, Hearing, Id, InSpace, Invite, Kind, Level, Line, LogId, Member, Message, Muted, MyKeys, Notice, Outcome, Page, PageStyle, Permissions, Person, PersonKeys, Plan, Poll, Position, Post, Profile, Reminder, Report, Reported, Rule, Saved, Secret, Signature, Snapshot, Space, SpaceNews, Used, Version, Starts, StoriesOf, Stream, StreamNow, StreamPage, StreamSetup, Video, VideoChange, Trend, Webhook};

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
    /// A page of messages: before a number, for scrolling back; after one, for scrolling on; or around one, to
    /// look at what was found. `after` and `around` go before `before`.
    History {
        id: u64,
        space: Id,
        channel: Id,
        #[serde(default)]
        before: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        around: Option<i64>,
    },
    Do { id: u64, #[serde(flatten)] action: Action },
    /// Something to look at that isn't kept up to date by itself.
    Get { id: u64, #[serde(flatten)] query: Query },
    /// Anyone there? A browser doesn't show a page the pings of the connection itself.
    Ping,
    /// How the app is being used, said after `welcome` and whenever it changes.
    Use {
        /// Someone is at it: the window is the one in front, and they did something lately.
        active: bool,
        /// Someone is at the device, with whatever is in front there. Only the desktop app can know.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        here: bool,
        /// It can show notifications.
        #[serde(default)]
        notices: bool,
        /// The channel on the screen.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel: Option<Id>,
    },
    /// A notice for this message was shown, so it needn't be pushed.
    Shown { message: Id },
    /// A feed is on the screen, with everything up to number `after`: `now` says when there is more. Without
    /// one there is none. It is forgotten with the connection.
    Watch {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        feed: Option<Feed>,
        #[serde(default)]
        after: i64,
    },
    /// A stream's page is on the screen, with its chat up to number `after`: `stream` says what comes. Without
    /// one there is none. It is forgotten with the connection.
    WatchStream {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stream: Option<Id>,
        #[serde(default)]
        after: i64,
    },
    /// This person is writing in this channel, said again every few seconds while they are, or has stopped.
    Typing { space: Id, channel: Id, on: bool },
    #[serde(other)]
    Unknown,
}

/// Whether someone is there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Presence {
    #[default]
    Online,
    Away,
    /// As something someone chose, it is being there without anyone seeing it.
    #[serde(other)]
    Offline,
}

/// What someone chose others to see of them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Status {
    pub state: Presence,
    /// In their own words.
    pub text: String,
    /// What they do instead of "typing".
    pub typing: String,
    /// Others see how far they have read.
    pub receipts: bool,
}

impl Default for Status {
    fn default() -> Self {
        Self { state: Presence::Online, text: String::new(), typing: String::new(), receipts: true }
    }
}

pub const MAX_STATUS: usize = 256;
pub const MAX_TYPING: usize = 30;

/// How someone is at this moment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Here {
    pub name: String,
    pub state: Presence,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
}

tagged! {
"action" "data" "Action"
/// Something a person does.
pub enum Action as ReadAction {
    #[serde(rename = "space.create")]
    SpaceCreate { space: Id, name: String },
    /// What is left out stays as it is.
    #[serde(rename = "space.change")]
    SpaceChange {
        space: Id,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        public: Option<bool>,
        /// A picture that was uploaded, or nothing in it for none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        icon: Option<String>,
    },
    /// Whether people who aren't in it can read and follow what is posted there: only what is posted while that is so, and
    /// only for as long as it is. It has to be a Space that anyone may join.
    #[serde(rename = "space.open")]
    SpaceOpen { space: Id, open: bool },
    /// All the words and phrases that can't be said in this Space, except by who may delete messages.
    #[serde(rename = "space.words")]
    SpaceWords { space: Id, words: Vec<String> },
    /// What everyone in a Space should know. Nothing in it takes the news away. With `tell` everyone is shown it once more.
    #[serde(rename = "news.write")]
    NewsWrite { space: Id, text: String, #[serde(default)] tell: bool },
    /// They have seen a Space's news, as [`Space::news`] says when it is from.
    #[serde(rename = "news.seen")]
    NewsSeen { space: Id, at: i64 },
    /// The order in which someone wants their Spaces.
    #[serde(rename = "spaces.order")]
    SpacesOrder { spaces: Vec<Id> },
    /// Takes a DM off one's own list, until something newer than `n`, its newest message, is written in it.
    #[serde(rename = "dm.away")]
    DmAway { space: Id, n: i64 },
    /// What someone wants of links, on all their devices.
    #[serde(rename = "previews.set")]
    PreviewsSet(Previews),
    /// Makes another member the owner.
    #[serde(rename = "space.give")]
    SpaceGive { space: Id, account: Id },
    #[serde(rename = "space.delete")]
    SpaceDelete { space: Id },
    /// Without an invite only a public Space can be joined. `server` is where it lives, as an invite link to
    /// another server says it: `purr.example`. Left out for one of this server.
    #[serde(rename = "space.join")]
    SpaceJoin {
        space: Id,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        invite: Option<Id>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        server: Option<String>,
    },
    #[serde(rename = "space.leave")]
    SpaceLeave { space: Id },
    #[serde(rename = "channel.create")]
    ChannelCreate {
        space: Id,
        channel: Id,
        name: String,
        #[serde(default)]
        kind: Kind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent: Option<Id>,
        /// With it from the start, so a private channel is never seen by others for a moment.
        #[serde(default)]
        rules: Vec<Rule>,
    },
    #[serde(rename = "channel.change")]
    ChannelChange {
        space: Id,
        channel: Id,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        topic: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        slowmode: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        nsfw: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        no_players: Option<bool>,
        /// A picture that was uploaded. An empty one takes it away.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        icon: Option<String>,
    },
    /// Puts it under a category, or under none, and after another channel there, or first.
    #[serde(rename = "channel.move")]
    ChannelMove { space: Id, channel: Id, #[serde(default)] parent: Option<Id>, #[serde(default)] after: Option<Id> },
    /// What a role may do in a channel. Permissions named nowhere stay as they are.
    #[serde(rename = "channel.role")]
    ChannelRole {
        space: Id,
        channel: Id,
        role: Id,
        #[serde(default)]
        allow: Permissions,
        #[serde(default)]
        deny: Permissions,
        /// Go by the role again.
        #[serde(default)]
        clear: Permissions,
    },
    #[serde(rename = "channel.delete")]
    ChannelDelete { space: Id, channel: Id },
    /// Goes in at the bottom, just above Member.
    #[serde(rename = "role.create")]
    RoleCreate { space: Id, role: Id, name: String, #[serde(default)] color: String, #[serde(default)] can: Permissions },
    #[serde(rename = "role.change")]
    RoleChange {
        space: Id,
        role: Id,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<String>,
        #[serde(default)]
        add: Permissions,
        #[serde(default)]
        remove: Permissions,
    },
    /// Every role but Member, lowest first.
    #[serde(rename = "role.order")]
    RoleOrder { space: Id, roles: Vec<Id> },
    #[serde(rename = "role.delete")]
    RoleDelete { space: Id, role: Id },
    /// Gives someone a role or takes it away.
    #[serde(rename = "member.role")]
    MemberRole { space: Id, account: Id, role: Id, has: bool },
    /// What someone is called in this Space: oneself, or someone lower for who may time them out. An empty one
    /// takes it away.
    #[serde(rename = "member.nick")]
    MemberNick { space: Id, account: Id, #[serde(default)] nick: String },
    /// Lets someone only read for so many minutes. 0 ends it.
    #[serde(rename = "member.timeout")]
    MemberTimeout { space: Id, account: Id, minutes: u32, #[serde(default)] reason: String },
    /// Whether a member is kept from speaking in this Space's voice channels.
    #[serde(rename = "voice.mute")]
    VoiceMute { space: Id, account: Id, muted: bool },
    /// Asks a member's app to go to another voice channel, or takes them out of the one they are in.
    #[serde(rename = "voice.move")]
    VoiceMove {
        space: Id,
        account: Id,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel: Option<Id>,
    },
    /// Whether this person is muted or deafened in the call they are in, for others to see.
    #[serde(rename = "voice.state")]
    VoiceState {
        space: Id,
        channel: Id,
        muted: bool,
        deaf: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        screen: bool,
    },
    #[serde(rename = "member.kick")]
    MemberKick { space: Id, account: Id, #[serde(default)] reason: String },
    /// Also for someone who isn't in the Space.
    #[serde(rename = "member.ban")]
    MemberBan { space: Id, account: Id, #[serde(default)] reason: String },
    #[serde(rename = "member.unban")]
    MemberUnban { space: Id, account: Id },
    /// `invite` is what goes in the link.
    #[serde(rename = "invite.create")]
    InviteCreate {
        space: Id,
        invite: Id,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        uses: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hours: Option<u32>,
    },
    #[serde(rename = "invite.delete")]
    InviteDelete { space: Id, invite: Id },
    /// Invites someone by their full name, here or on another server: they are told, and it is for them alone.
    #[serde(rename = "member.invite")]
    MemberInvite { space: Id, invite: Id, name: String },
    /// Someone who was invited has joined, or doesn't want to.
    #[serde(rename = "invite.drop")]
    InviteDrop { invite: Id },
    #[serde(rename = "message.send")]
    MessageSend {
        space: Id,
        channel: Id,
        message: Id,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply: Option<Id>,
        /// Puts it in this message's thread. That one can't be in a thread itself. In a DM it is also inside
        /// what is encrypted, and that is the one that counts.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread: Option<Id>,
        /// Makes it a poll, which asks what the text says. Not in a thread. In a DM it is [`Poll::sealed`], and the real
        /// one is encrypted.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        poll: Option<Box<Poll>>,
        /// Uploaded before. The server takes `media` and `name` from these and says the rest itself.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        files: Vec<File>,
        /// In a DM. `text` is empty then, and of the files only `media` is told.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        secret: Option<Box<Secret>>,
        /// Not safe for work. Not in a DM, where the server is told nothing of what is said.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        nsfw: bool,
    },
    #[serde(rename = "message.edit")]
    MessageEdit {
        space: Id,
        channel: Id,
        message: Id,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        secret: Option<Box<Secret>>,
    },
    #[serde(rename = "message.delete")]
    MessageDelete { space: Id, channel: Id, message: Id },
    /// Reacts with an emoji or a custom emote of the Space, or takes that back.
    #[serde(rename = "message.react")]
    MessageReact { space: Id, channel: Id, message: Id, what: String, on: bool },
    #[serde(rename = "message.pin")]
    MessagePin { space: Id, channel: Id, message: Id, pinned: bool },
    /// What this person chooses, by place from 0, in place of what they chose before. Nothing takes it back.
    #[serde(rename = "poll.vote")]
    PollVote { space: Id, channel: Id, message: Id, options: Vec<u32> },
    /// Whoever started it, or who may delete messages.
    #[serde(rename = "poll.end")]
    PollEnd { space: Id, channel: Id, message: Id },
    /// The sender takes one link's embed away.
    #[serde(rename = "message.unembed")]
    MessageUnembed { space: Id, channel: Id, message: Id, url: String },
    /// `media` is a picture uploaded before.
    #[serde(rename = "emote.add")]
    EmoteAdd { space: Id, emote: Id, name: String, media: String, #[serde(default)] used: Used },
    #[serde(rename = "emote.rename")]
    EmoteRename { space: Id, emote: Id, name: String, #[serde(default, skip_serializing_if = "Option::is_none")] used: Option<Used> },
    #[serde(rename = "emote.delete")]
    EmoteDelete { space: Id, emote: Id },
    #[serde(rename = "read")]
    Read { space: Id, channel: Id, n: i64 },
    /// Tells those who look after the Space it is in, and the server's admins. `text` is what a DM said, which
    /// the server can't know.
    #[serde(rename = "report.create")]
    ReportCreate {
        report: Id,
        about: Reported,
        #[serde(default)]
        reason: String,
        #[serde(default)]
        text: String,
    },
    /// Lets everyone use an emote everywhere. The picture is one this account can see.
    #[serde(rename = "emote.share")]
    EmoteShare { emote: Id, name: String, media: String, #[serde(default)] used: Used },
    /// Takes back one's own.
    #[serde(rename = "emote.unshare")]
    EmoteUnshare { emote: Id },
    /// Which of their badges they wear, in this order. The others stay theirs.
    #[serde(rename = "badges.wear")]
    BadgesWear { badges: Vec<Id> },
    /// Tells the server's admins of a bug: of the server of `space`, or else of this one. `app` is what it is sent from.
    #[serde(rename = "bug.report")]
    BugReport {
        report: Id,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        space: Option<Id>,
        project: String,
        text: String,
        #[serde(default)]
        app: String,
    },
    /// Notes what was done about a report. It does nothing else. With `space` one of that Space's.
    #[serde(rename = "report.close")]
    ReportClose {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        space: Option<Id>,
        report: Id,
        outcome: Outcome,
    },
    /// Marks a post, comment or message of a Space as not safe for work, or takes that back. The author can, and
    /// whoever may delete it. What a moderator has marked the author can't take back, also if they had marked it
    /// themselves before.
    #[serde(rename = "nsfw.mark")]
    NsfwMark { about: Reported, nsfw: bool },
    /// The same for this person only. Nobody else is told, and not the author either.
    #[serde(rename = "nsfw.mine")]
    NsfwMine { id: Id, nsfw: bool },
    /// An address at which something that isn't a person writes into a channel. The app makes the secret in it
    /// and gives only its SHA-256.
    #[serde(rename = "webhook.create")]
    WebhookCreate {
        space: Id,
        channel: Id,
        webhook: Id,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        icon: Option<String>,
        token: ByteBuf,
    },
    /// An empty `icon` takes the picture away.
    #[serde(rename = "webhook.change")]
    WebhookChange {
        space: Id,
        channel: Id,
        webhook: Id,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        icon: Option<String>,
    },
    #[serde(rename = "webhook.delete")]
    WebhookDelete { space: Id, channel: Id, webhook: Id },
    /// Puts a message on this person's own list of them, or takes it off. Nobody else is told.
    #[serde(rename = "message.save")]
    MessageSave { space: Id, channel: Id, message: Id, saved: bool },
    /// Adds something to the Space's calendar. `tell` is a channel to say so in, which notifies nobody.
    #[serde(rename = "event.create")]
    EventCreate {
        space: Id,
        event: Id,
        plan: Box<Plan>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tell: Option<Id>,
    },
    #[serde(rename = "event.change")]
    EventChange { space: Id, event: Id, plan: Box<Plan> },
    #[serde(rename = "event.delete")]
    EventDelete { space: Id, event: Id },
    /// Whether this person comes. Without `coming` they have said nothing.
    #[serde(rename = "event.answer")]
    EventAnswer {
        space: Id,
        event: Id,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        coming: Option<Coming>,
    },
    /// Reminds this person of a message, at this time in place of any other.
    #[serde(rename = "reminder.set")]
    ReminderSet(Reminder),
    #[serde(rename = "reminder.drop")]
    ReminderDrop { message: Id },
    /// Whoever may delete someone else's post can hide it instead, and show it again.
    #[serde(rename = "post.hide")]
    PostHide { post: Id, hidden: bool },
    /// Whoever is blocked can't start a DM with this person or write in the one they have, and nobody hears of
    /// what they do. Apps don't show what they write.
    #[serde(rename = "person.block")]
    PersonBlock { account: Id, blocked: bool },
    /// What others see of whether one is there.
    #[serde(rename = "status.set")]
    StatusSet { status: Status },
    /// What else to be told of.
    #[serde(rename = "hearing.set")]
    HearingSet { hearing: Hearing },
    /// A picture behind the main feeds that only this person sees, on every device. Without one it is taken away.
    #[serde(rename = "feed.picture")]
    FeedPicture {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        picture: Option<FeedPicture>,
    },
    /// Nothing more of what happens on a post. Mentions in a comment on it go quiet too.
    #[serde(rename = "post.mute")]
    PostMute { post: Id, muted: bool },
    /// How much to be told about a Space, or one channel. Without a level it goes back to the default.
    #[serde(rename = "notify.level")]
    NotifyLevel {
        space: Id,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel: Option<Id>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        level: Option<Level>,
    },
    /// Security notices up to this number have been seen.
    #[serde(rename = "security.seen")]
    SecuritySeen { n: i64 },
    /// `repost` is a post to show inside it. Without text and files it is a bare repost, and a person has at
    /// most one of those of a post.
    #[serde(rename = "post.create")]
    PostCreate {
        post: Id,
        audience: Audience,
        #[serde(default)]
        text: String,
        /// Uploaded before, as in a message. Pictures and videos.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        files: Vec<File>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repost: Option<Id>,
        /// Makes it a video. Then there is exactly one file, an MP4 or WebM, and no `repost`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        video: Option<Box<Video>>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        nsfw: bool,
        /// As in [`Post::warning`]. One line.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        warning: String,
    },
    #[serde(rename = "post.edit")]
    PostEdit {
        post: Id,
        text: String,
        /// For a video.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        video: Option<Box<VideoChange>>,
    },
    /// This person has started playing this video. Counted once a day.
    #[serde(rename = "post.view")]
    PostView { post: Id },
    /// `file` is one picture or video, uploaded before. Without it `text` is all there is.
    #[serde(rename = "story.create")]
    StoryCreate {
        story: Id,
        #[serde(default)]
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<Box<File>>,
    },
    #[serde(rename = "story.delete")]
    StoryDelete { story: Id },
    #[serde(rename = "story.seen")]
    StorySeen { story: Id },
    /// The title and picture of the next stream and of the one that is live, or with `stream` of that one alone.
    /// What is left out stays as it is. An empty text takes something away.
    #[serde(rename = "stream.set")]
    StreamSet {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stream: Option<Id>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        /// A picture uploaded before.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cover: Option<String>,
    },
    /// Replaces the stream key. `key` is an ID made for this. Whoever streams with the old one is cut off.
    #[serde(rename = "stream.key")]
    StreamKey { key: Id },
    /// Lets the key work again right after a stream was ended from an app.
    #[serde(rename = "stream.ready")]
    StreamReady {},
    /// The streamer, or an admin of the server.
    #[serde(rename = "stream.end")]
    StreamEnd { stream: Id },
    /// With its replay and chat. It has to have ended.
    #[serde(rename = "stream.delete")]
    StreamDelete { stream: Id },
    #[serde(rename = "stream.say")]
    StreamSay { stream: Id, line: Id, text: String },
    /// One's own line, or anyone's for the streamer and admins of the server. The same people can mute.
    #[serde(rename = "stream.unsay")]
    StreamUnsay { stream: Id, line: Id },
    /// Keeps someone from writing in this streamer's chats, for so many minutes or without them for good, and
    /// deletes what they wrote in this one.
    #[serde(rename = "stream.mute")]
    StreamMute {
        stream: Id,
        account: Id,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        minutes: Option<u32>,
    },
    /// `streamer` is whose chats it is about.
    #[serde(rename = "stream.unmute")]
    StreamUnmute { streamer: Id, account: Id },
    /// What the author warns of, in their own words, which marks it too. Empty takes the words away and leaves the mark.
    #[serde(rename = "post.warning")]
    PostWarning { post: Id, text: String },
    /// Once others have commented, only to fewer people.
    #[serde(rename = "post.audience")]
    PostAudience { post: Id, audience: Audience },
    #[serde(rename = "post.delete")]
    PostDelete { post: Id },
    /// The author takes one link's embed away.
    #[serde(rename = "post.unembed")]
    PostUnembed { post: Id, url: String },
    #[serde(rename = "post.like")]
    PostLike { post: Id, liked: bool },
    #[serde(rename = "comment.like")]
    CommentLike { post: Id, comment: Id, liked: bool },
    /// `reply` is the comment it answers.
    #[serde(rename = "comment.create")]
    CommentCreate {
        post: Id,
        comment: Id,
        #[serde(default)]
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply: Option<Id>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        files: Vec<File>,
    },
    /// Shows a comment in a new `post`. `of` is the post it is on. The rest is as in making a post, and without text and
    /// files it is a bare repost of it, at most one by a person. Deleting that post takes it back.
    #[serde(rename = "comment.repost")]
    CommentRepost {
        post: Id,
        of: Id,
        comment: Id,
        audience: Audience,
        #[serde(default)]
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        files: Vec<File>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        nsfw: bool,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        warning: String,
    },
    #[serde(rename = "comment.edit")]
    CommentEdit { post: Id, comment: Id, text: String },
    #[serde(rename = "comment.delete")]
    CommentDelete { post: Id, comment: Id },
    #[serde(rename = "follow.person")]
    FollowPerson { account: Id, following: bool },
    /// Has its posts in the home feed: of a Space they are in, or of one that is `open`, maybe on another `server`.
    /// Leaving the Space ends it.
    #[serde(rename = "follow.space")]
    FollowSpace { space: Id, following: bool, #[serde(default, skip_serializing_if = "Option::is_none")] server: Option<String> },
    /// Puts one's own post on top of one's profile, in place of any other, or takes it off.
    #[serde(rename = "post.pin")]
    PostPin { post: Id, pinned: bool },
    /// What is left out stays as it is. An empty text takes something away.
    #[serde(rename = "profile.change")]
    ProfileChange {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        display: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bio: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<String>,
        /// Pictures uploaded before.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        avatar: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        banner: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        page: Option<Page>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        style: Option<Box<PageStyle>>,
        /// The page looks like the rest of the app from now on. Goes before `style`.
        #[serde(default)]
        plain: bool,
    },
    /// Writes in the guestbook on someone's page.
    #[serde(rename = "guestbook.sign")]
    GuestbookSign { account: Id, signature: Id, text: String },
    /// Takes something out of it: one's own, or anything from one's own guestbook.
    #[serde(rename = "guestbook.remove")]
    GuestbookRemove { account: Id, signature: Id },
    /// Agrees to be named on what an artist is making for this person, as that is called now, or no longer does.
    #[serde(rename = "commission.agree")]
    CommissionAgree { account: Id, commission: Id, title: String, agree: bool },
    /// To be told when this artist takes commissions again, or not.
    #[serde(rename = "commission.wait")]
    CommissionWait { account: Id, on: bool },
    /// A Space's posts have been seen up to this number.
    #[serde(rename = "posts.seen")]
    PostsSeen { space: Id, n: i64 },
    /// What happened up to this number has been seen.
    #[serde(rename = "activity.seen")]
    ActivitySeen { n: i64 },
    /// Starts a DM, whose ID is a Space's. With one person there is only ever one, which this then finds.
    #[serde(rename = "dm.start")]
    DmStart { space: Id, channel: Id, people: Vec<Id> },
    /// Adds people to a group DM. They see what is written from then on.
    #[serde(rename = "dm.add")]
    DmAdd { space: Id, people: Vec<Id> },
    /// The account's first keys. `conflict` if it has some.
    #[serde(rename = "keys.create")]
    KeysCreate { keys: AccountKeys },
    /// This session's device. Another key than before replaces it, and the same one adds its packages.
    #[serde(rename = "keys.device")]
    KeysDevice {
        device: Device,
        #[serde(default)]
        packages: Vec<ByteBuf>,
        /// The one that is given out when the others are used up, any number of times.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        last: Option<ByteBuf>,
    },
    /// Asks the account's other devices for its secret.
    #[serde(rename = "keys.ask")]
    KeysAsk { key: ByteBuf },
    /// Gives it to one that asked, sealed to the key it asked with.
    #[serde(rename = "keys.give")]
    KeysGive { session: Id, sealed: ByteBuf },
    /// This session has the secret now, by the recovery key or from another device.
    #[serde(rename = "keys.got")]
    KeysGot { recovered: bool },
    /// Keeps something for this account alone: a piece of the messages it brought from the old server, sealed with
    /// its own secret, and which files belong to it. The same ID again replaces it, and with nothing in it, it goes.
    #[serde(rename = "old.keep")]
    OldKeep {
        id: Id,
        sealed: ByteBuf,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        files: Vec<String>,
    },
    /// Deletes all of it.
    #[serde(rename = "old.drop")]
    OldDrop {},
}
}

impl Action {
    /// The Space it is done in, for whatever belongs to that Space's server. Not for what is about how someone
    /// here follows it.
    pub fn space(&self) -> Option<Id> {
        match *self {
            Self::SpaceChange { space, .. } | Self::SpaceOpen { space, .. } | Self::SpaceGive { space, .. } | Self::SpaceDelete { space } | Self::SpaceLeave { space }
            | Self::ChannelCreate { space, .. } | Self::ChannelChange { space, .. } | Self::ChannelMove { space, .. } | Self::ChannelRole { space, .. } | Self::ChannelDelete { space, .. }
            | Self::RoleCreate { space, .. } | Self::RoleChange { space, .. } | Self::RoleOrder { space, .. } | Self::RoleDelete { space, .. }
            | Self::MemberRole { space, .. } | Self::MemberTimeout { space, .. } | Self::MemberKick { space, .. } | Self::MemberBan { space, .. } | Self::MemberUnban { space, .. }
            | Self::MemberInvite { space, .. } | Self::InviteCreate { space, .. } | Self::InviteDelete { space, .. } | Self::VoiceMute { space, .. } | Self::VoiceMove { space, .. } | Self::VoiceState { space, .. }
            | Self::SpaceWords { space, .. } | Self::NewsWrite { space, .. } | Self::MemberNick { space, .. } | Self::MessageReact { space, .. } | Self::MessagePin { space, .. } | Self::PollVote { space, .. } | Self::PollEnd { space, .. } | Self::ReportClose { space: Some(space), .. }
            | Self::MessageSend { space, .. } | Self::MessageEdit { space, .. } | Self::MessageDelete { space, .. } | Self::MessageUnembed { space, .. }
            | Self::EmoteAdd { space, .. } | Self::EmoteRename { space, .. } | Self::EmoteDelete { space, .. } | Self::DmAdd { space, .. }
            | Self::WebhookCreate { space, .. } | Self::WebhookChange { space, .. } | Self::WebhookDelete { space, .. }
            | Self::EventCreate { space, .. } | Self::EventChange { space, .. } | Self::EventDelete { space, .. } | Self::EventAnswer { space, .. } | Self::BugReport { space: Some(space), .. }
            | Self::NsfwMark { about: Reported::Message { space, .. }, .. } | Self::PostCreate { audience: Audience::Space(space), .. } | Self::CommentRepost { audience: Audience::Space(space), .. } => Some(space),
            _ => None,
        }
    }

    /// The post it is done to, which belongs to that post's server.
    pub fn post(&self) -> Option<Id> {
        match *self {
            Self::PostEdit { post, .. } | Self::PostWarning { post, .. } | Self::PostAudience { post, .. } | Self::PostDelete { post } | Self::PostUnembed { post, .. } | Self::PostLike { post, .. } | Self::PostView { post }
            | Self::CommentCreate { post, .. } | Self::CommentEdit { post, .. } | Self::CommentDelete { post, .. } | Self::CommentLike { post, .. }
            | Self::PostHide { post, .. } | Self::NsfwMark { about: Reported::Post { post } | Reported::Comment { post, .. }, .. } => Some(post),
            _ => None,
        }
    }

    /// The files it names, as `purr.example/<hash>`.
    pub fn media(&self) -> Vec<&str> {
        match self {
            Self::MessageSend { files, .. } | Self::CommentCreate { files, .. } | Self::CommentRepost { files, .. } => files.iter().map(|file| file.media.as_str()).collect(),
            Self::PostCreate { files, video, .. } => files.iter().chain(video.iter().map(|video| &video.thumbnail)).map(|file| file.media.as_str()).collect(),
            Self::PostEdit { video: Some(video), .. } => video.thumbnail.iter().map(|file| file.media.as_str()).collect(),
            Self::EmoteAdd { media, .. } | Self::EmoteShare { media, .. } | Self::SpaceChange { icon: Some(media), .. } | Self::ChannelChange { icon: Some(media), .. } | Self::WebhookCreate { icon: Some(media), .. } | Self::WebhookChange { icon: Some(media), .. } => vec![media],
            _ => Vec::new(),
        }
    }
}

fn none_yet(skip: &u32) -> bool {
    *skip == 0
}

/// Something to look at. Lists come in pages: ask again after the last one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "get", content = "data")]
pub enum Query {
    /// Everyone in a Space, by account. Kept right afterwards by the `member` events.
    #[serde(rename = "members")]
    Members { space: Id, #[serde(default)] after: Option<Id> },
    #[serde(rename = "invites")]
    Invites { space: Id },
    /// What an invite is to, for someone who isn't in there yet.
    #[serde(rename = "invite")]
    Invite {
        invite: Id,
        /// The server in the link, if it isn't this one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        server: Option<String>,
    },
    #[serde(rename = "bans")]
    Bans { space: Id },
    /// The audit log, newest first.
    #[serde(rename = "audit")]
    Audit { space: Id, #[serde(default)] before: Option<i64> },
    /// One message, whether it is in a thread or not, for who can see it: what a report or a list points at.
    #[serde(rename = "message")]
    Message { space: Id, channel: Id, message: Id },
    /// A channel's pinned messages, newest first.
    #[serde(rename = "pins")]
    Pins { space: Id, channel: Id },
    /// A channel's webhooks, for who may change the channel.
    #[serde(rename = "webhooks")]
    Webhooks { space: Id, channel: Id },
    /// The messages this person has saved, last saved first. `before` is the last one's ID of the page before.
    #[serde(rename = "saved")]
    Saved {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<Id>,
    },
    /// The messages this person waits to be reminded of, soonest first, as `saved` ones with the time as `at`.
    #[serde(rename = "reminders")]
    Reminders {},
    /// What one is told of besides what each Space is set to.
    Hearing {},
    /// The picture behind one's own feeds.
    #[serde(rename = "feed.picture")]
    FeedPicture {},
    /// Who has said of an event that they are going, and who is interested.
    #[serde(rename = "attending")]
    Attending { space: Id, event: Id },
    /// What is in a message's thread, oldest first: the newest page of it, or the one before a number.
    #[serde(rename = "thread")]
    Thread {
        space: Id,
        channel: Id,
        message: Id,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<i64>,
    },
    /// Messages of a channel that have a thread, those last answered in first. `before` is when that was for the
    /// last one of the page before.
    #[serde(rename = "threads")]
    Threads {
        space: Id,
        channel: Id,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<i64>,
    },
    /// A piece that `old.keep` kept.
    #[serde(rename = "old")]
    Old { id: Id },
    /// The words that can't be said in a Space, for who can change them.
    #[serde(rename = "words")]
    Words { space: Id },
    /// Reports, newest first: a Space's, or for the server's admins all of them. `before` is the last one of the
    /// page before.
    #[serde(rename = "reports")]
    Reports {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        space: Option<Id>,
        /// Those that were dealt with, and not the others.
        #[serde(default)]
        done: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<Id>,
    },
    /// Signed addresses for files, by hash. Those this person can't see are left out.
    #[serde(rename = "media")]
    Media { media: Vec<String> },
    /// Permission to upload one file without the session, for the desktop app's page.
    #[serde(rename = "upload")]
    Upload { upload: Id, size: u64 },
    /// How this account's keys for DMs stand.
    #[serde(rename = "keys")]
    Keys {},
    /// The keys of everyone in a DM. `claim` takes a key package of each device too, for starting a group.
    #[serde(rename = "dm.keys")]
    DmKeys { space: Id, #[serde(default)] claim: bool },
    /// The way into a voice channel's call. It is good for a few minutes.
    #[serde(rename = "voice")]
    Voice { space: Id, channel: Id },
    /// A page of a feed. `before` is the number of the last post of the page before it.
    #[serde(rename = "feed")]
    Feed {
        feed: Feed,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<i64>,
        /// Only posts with pictures or videos. For one person's.
        #[serde(default)]
        files: bool,
        /// Only videos. For one person's.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        videos: bool,
        /// Only their own, in a Space's.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        mine: bool,
    },
    /// Public videos whose title, description or author have these words, newest first. Answered as a feed.
    #[serde(rename = "videos")]
    Videos {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<i64>,
    },
    /// Posts with these words in them or in their author's names, newest first, among those this person may see. Or
    /// with a hashtag, if that is all there is: `#cats`. Answered as a feed.
    #[serde(rename = "posts")]
    Posts {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<i64>,
        /// Only what is in their home feed.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        following: bool,
    },
    /// The hashtags that most public posts of the last day have.
    #[serde(rename = "tags")]
    Tags {},
    /// Who has stories. With `home` their own and those of people they follow, otherwise everyone's.
    #[serde(rename = "stories")]
    Stories {
        #[serde(default)]
        home: bool,
    },
    /// Who is live, newest first, and replays. With `by` only one person's. `before` is the number of the last
    /// replay of the page before.
    #[serde(rename = "streams")]
    Streams {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<Id>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<i64>,
    },
    /// One stream, with the way to watch it and the newest of its chat.
    #[serde(rename = "stream")]
    Stream { stream: Id },
    /// Lines of its chat before this one.
    #[serde(rename = "stream.lines")]
    StreamLines { stream: Id, before: i64 },
    /// How this person streams, with their key.
    #[serde(rename = "stream.setup")]
    StreamSetup {},
    /// Whom they have muted.
    #[serde(rename = "stream.muted")]
    StreamMuted {},
    /// One post with its newest comments.
    #[serde(rename = "post")]
    Post { post: Id },
    /// Comments before this one.
    #[serde(rename = "comments")]
    Comments { post: Id, before: i64 },
    /// Who likes a post, or a comment of it, the latest first. Answered as people.
    #[serde(rename = "likes")]
    Likes {
        post: Id,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        comment: Option<Id>,
    },
    /// By name, with or without the server.
    #[serde(rename = "profile")]
    Profile { name: String },
    /// What was written in the guestbook on someone's page before this moment, the newest first.
    #[serde(rename = "guestbook")]
    Guestbook {
        account: Id,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<i64>,
    },
    /// How to show these accounts, at most 100. Ones there aren't are left out.
    #[serde(rename = "people")]
    People { accounts: Vec<Id> },
    /// The same by full name, at most 100. From then on this connection hears in `now` when one of them changes.
    #[serde(rename = "faces")]
    Faces { names: Vec<String> },
    /// People by the beginning or a part of what they are called, as it is typed: `lun`, or `luna:other.ex`. Those of
    /// this server and those it knows, or with `elsewhere` what the servers it knows find among their own people.
    #[serde(rename = "find")]
    Find { text: String, #[serde(default)] elsewhere: bool },
    /// What these links say of themselves, at most 3, for a message in a DM that the server can't read. Only with
    /// [`Previews::dms`]. Pictures come inside, small, and nothing of it is kept. With `space` they are for a message being
    /// written there, where the server reads what is said anyway, and with `post` for a post.
    #[serde(rename = "links.look")]
    LinksLook {
        links: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        space: Option<Id>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        post: bool,
    },
    /// The emotes and badges for everyone, of this server and those it knows. With the mark of an answer that is here
    /// already, the same isn't sent again.
    #[serde(rename = "directory")]
    Directory { #[serde(default, skip_serializing_if = "String::is_empty")] known: String },
    /// Who and which Spaces they follow.
    #[serde(rename = "follows")]
    Follows {},
    /// Who follows someone, or with `following` whom they follow: by name, at most 100, after the one named.
    #[serde(rename = "circle")]
    Circle {
        account: Id,
        #[serde(default)]
        following: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<Id>,
    },
    /// These videos of one person, at most 20, those that there are and this person may see. In no order.
    #[serde(rename = "picked")]
    Picked { account: Id, posts: Vec<Id> },
    /// Spaces that anyone may join and this person isn't in, those with the most people first. With words, those
    /// that have them in their name or description. `elsewhere` asks the other servers, or only `server`. `skip` is how
    /// many of this one, or of `server`, the app has already.
    #[serde(rename = "spaces")]
    Spaces {
        #[serde(default)]
        text: String,
        #[serde(default)]
        elsewhere: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        server: Option<String>,
        #[serde(default, skip_serializing_if = "none_yet")]
        skip: u32,
    },
    /// What a Space's news says.
    #[serde(rename = "news")]
    News { space: Id },
    /// What a message said before, the first first.
    #[serde(rename = "versions")]
    Versions { space: Id, channel: Id, message: Id },
    /// What others did with their posts and comments, newest first.
    #[serde(rename = "activity")]
    Activity {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<i64>,
        /// Only where somebody speaks to them: [`Happened::is_mention`].
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        mentions: bool,
    },
    /// Messages in the channels this person can see, newest first. `before` is the number of the last one seen.
    #[serde(rename = "search")]
    Search {
        space: Id,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel: Option<Id>,
        #[serde(default)]
        text: String,
        /// Their full name.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        author: Option<String>,
        #[serde(default)]
        files: bool,
        #[serde(default)]
        links: bool,
        /// When the last one seen was sent, and which it was.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<(i64, Id)>,
    },
}

/// A message that was found.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hit {
    pub channel: Id,
    pub message: Message,
}

/// The query string that opens one file for a while.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Address {
    pub media: String,
    pub query: String,
}

tagged! { "got" "data" "Answer"
pub enum Answer as ReadAnswer {
    #[serde(rename = "members")]
    Members {
        members: Vec<Member>,
        more: bool,
        /// What those of them like to be called who said so, by account. Not in the log, as `nick` is: it is the same everywhere.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        called: Vec<(Id, String)>,
    },
    #[serde(rename = "invites")]
    Invites { invites: Vec<Invite> },
    #[serde(rename = "invite")]
    Invite { space: Space, members: i64 },
    /// Each with how many people are in it. `more` says that there are others. `servers` are those that can be asked, if
    /// others were.
    #[serde(rename = "spaces")]
    Spaces {
        spaces: Vec<(Space, i64)>,
        more: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        servers: Vec<String>,
    },
    #[serde(rename = "news")]
    News { news: Option<SpaceNews> },
    #[serde(rename = "versions")]
    Versions { versions: Vec<Version> },
    #[serde(rename = "bans")]
    Bans { bans: Vec<Ban> },
    #[serde(rename = "audit")]
    Audit { lines: Vec<Audit>, more: bool },
    #[serde(rename = "media")]
    Media {
        addresses: Vec<Address>,
        /// In how many seconds they stop working, at the soonest.
        seconds: u64,
    },
    #[serde(rename = "upload")]
    Upload { query: String },
    /// LiveKit's address and what lets this person into one call there.
    #[serde(rename = "voice")]
    Voice { address: String, token: String },
    #[serde(rename = "search")]
    Search { hits: Vec<Hit>, more: bool },
    /// What the thread is about, and a page of it.
    #[serde(rename = "thread")]
    Thread { root: Box<Message>, messages: Vec<Message>, more: bool },
    /// For `pins` and `threads`.
    #[serde(rename = "messages")]
    Messages { messages: Vec<Message>, more: bool },
    #[serde(rename = "saved")]
    Saved { saved: Vec<Saved>, more: bool },
    Hearing { hearing: Hearing },
    #[serde(rename = "links.look")]
    LinksLook { embeds: Vec<Embed> },
    #[serde(rename = "feed.picture")]
    FeedPicture {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        picture: Option<FeedPicture>,
    },
    /// The first of them, by who said so first.
    #[serde(rename = "attending")]
    Attending { going: Vec<Account>, interested: Vec<Account> },
    #[serde(rename = "webhooks")]
    Webhooks { webhooks: Vec<Webhook> },
    /// `None` if there is none.
    #[serde(rename = "old")]
    Old {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sealed: Option<ByteBuf>,
    },
    #[serde(rename = "words")]
    Words { words: Vec<String> },
    #[serde(rename = "reports")]
    Reports { reports: Vec<Report>, more: bool },
    #[serde(rename = "keys")]
    Keys(MyKeys),
    #[serde(rename = "dm.keys")]
    DmKeys {
        people: Vec<PersonKeys>,
        /// The number of the DM's newest MLS group, 0 before the first, and how to get in.
        group: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        starts: Option<Starts>,
    },
    #[serde(rename = "tags")]
    Tags { tags: Vec<Trend> },
    #[serde(rename = "feed")]
    Feed {
        posts: Vec<Post>,
        more: bool,
        /// The newest number there was. Say it in `watch` to hear of newer ones.
        at: i64,
        files: Addresses,
    },
    #[serde(rename = "post")]
    Post {
        post: Box<Post>,
        /// Oldest first.
        comments: Vec<Comment>,
        /// There are some before these.
        more: bool,
        files: Addresses,
    },
    #[serde(rename = "comments")]
    Comments { comments: Vec<Comment>, more: bool, files: Addresses },
    #[serde(rename = "profile")]
    Profile { profile: Box<Profile>, files: Addresses },
    #[serde(rename = "guestbook")]
    Guestbook { signatures: Vec<Signature>, more: bool, files: Addresses },
    #[serde(rename = "people")]
    People { people: Vec<Person>, files: Addresses },
    /// Those that fit best first. Nothing here opens their pictures.
    #[serde(rename = "found")]
    Found { people: Vec<Person> },
    /// `directory` is left out if it is the one they know. `given` are all of this person's badges, those they wear first.
    #[serde(rename = "directory")]
    Directory {
        mark: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        directory: Option<Directory>,
        #[serde(default)]
        given: Vec<Badge>,
        /// Whether they may share emotes.
        #[serde(default)]
        share: bool,
        /// Whether they look after those of everyone.
        #[serde(default)]
        keeps: bool,
    },
    #[serde(rename = "follows")]
    Follows {
        people: Vec<Person>,
        spaces: Vec<Id>,
        /// Those of the Spaces they aren't in themselves.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        open: Vec<InSpace>,
        files: Addresses,
    },
    #[serde(rename = "activity")]
    Activity { activity: Vec<Activity>, more: bool, files: Addresses },
    /// Their own first, then those with something unseen.
    #[serde(rename = "stories")]
    Stories {
        people: Vec<StoriesOf>,
        /// There are more people than are here.
        more: bool,
        files: Addresses,
    },
    #[serde(rename = "streams")]
    Streams {
        /// Everyone who is live, on the first page alone.
        live: Vec<Stream>,
        /// Ended, with a replay, newest first.
        ended: Vec<Stream>,
        more: bool,
        files: Addresses,
    },
    #[serde(rename = "stream")]
    Stream(Box<StreamPage>),
    /// Oldest first.
    #[serde(rename = "stream.lines")]
    StreamLines { lines: Vec<Line>, more: bool, files: Addresses },
    #[serde(rename = "stream.setup")]
    StreamSetup(Box<StreamSetup>),
    #[serde(rename = "stream.muted")]
    StreamMuted { people: Vec<Muted>, files: Addresses },
    /// From a later version.
    #[serde(other)]
    Unknown,
}
}

/// Reads a failure with its request beside it. Written out, since serde would read it through a buffer.
fn refused<'de, D: serde::Deserializer<'de>>(from: D) -> Result<(Option<u64>, Failure), D::Error> {
    #[derive(Deserialize)]
    struct Refused {
        #[serde(default)]
        id: Option<u64>,
        code: Code,
        #[serde(default)]
        wait: Option<u64>,
        #[serde(default)]
        reference: Option<String>,
        #[serde(default)]
        word: Option<String>,
    }
    let Refused { id, code, wait, reference, word } = Refused::deserialize(from)?;
    Ok((id, Failure { code, wait, reference, word }))
}

tagged! { "t" beside "FromServer"
/// What a server sends.
// A snapshot is the largest, and there is never more than one of these at a time.
#[allow(clippy::large_enum_variant)]
pub enum FromServer as ReadFromServer {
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
    Opened {
        id: u64,
        channel: Id,
        at: i64,
        joined: bool,
        messages: Vec<Message>,
        /// How many are pinned in it. Not said of a channel that lives on another server.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pins: Option<i64>,
    },
    /// Answers `history`, oldest first. `start` says nothing comes before these, `end` nothing after.
    History {
        id: u64,
        channel: Id,
        start: bool,
        #[serde(default)]
        end: bool,
        messages: Vec<Message>,
    },
    /// Answers `get`.
    #[serde(deserialize_with = "crate::tagged::with_id")]
    Got { id: u64, #[serde(flatten)] answer: Answer },
    /// The action is done, as this number in this log.
    Done { id: u64, log: LogId, n: i64 },
    #[serde(deserialize_with = "refused")]
    Error {
        /// The request it is about; absent when it is about the connection, which then closes.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<u64>,
        #[serde(flatten)]
        failure: Failure,
    },
    /// The server is closing for an update. Come back after `wait` milliseconds.
    Going { wait: u64 },
    /// Answers `ping`.
    Pong,
    /// Something to show as a notification.
    Notice(Notice),
    /// Counts as they are at this moment, both up to 100. They are in no log.
    Now {
        /// New posts by others in the feed that is watched.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        feed: Option<(Feed, i64)>,
        /// Things others did with their posts and comments that they haven't seen.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        activity: Option<i64>,
        /// Those of the `faces` it asked for that have another name or picture now, by full name.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        faces: Vec<String>,
    },
    /// How people are that they share a Space or a DM with. Who isn't named with `whole` isn't there.
    Here {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        whole: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        people: Vec<Here>,
        /// What they chose themselves.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        me: Option<Status>,
    },
    /// Someone writes in a channel that is open, for the next few seconds, or has stopped.
    Typing {
        channel: Id,
        name: String,
        /// What they do instead of "typing".
        #[serde(default, skip_serializing_if = "String::is_empty")]
        words: String,
        on: bool,
    },
    /// Up to which number others have read a channel that is open. All that is known, with `whole`.
    Reads {
        channel: Id,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        whole: bool,
        reads: Vec<(String, i64)>,
    },
    /// A moderator wants this person in another voice channel. An app that isn't in a call ignores it.
    Move { space: Id, channel: Id },
    /// About the stream that is watched: lines that are new or changed, oldest first, up to number `at`.
    Stream {
        stream: Id,
        at: i64,
        /// There were too many: these are only the newest, with a hole before them.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        hole: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        lines: Vec<Line>,
        /// How it stands, if that changed. Its title too: apps ask again for the rest.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        now: Option<StreamNow>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        /// It is deleted.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        gone: bool,
        #[serde(default)]
        files: Addresses,
    },
    #[serde(other)]
    Unknown,
}
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limits {
    /// Characters in a message.
    pub message: usize,
    /// Bytes in one file.
    #[serde(default)]
    pub upload: u64,
    /// Bytes in the file of a video post.
    #[serde(default)]
    pub video: u64,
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
    /// For `blocked_word`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub word: Option<String>,
}

impl From<Code> for Failure {
    fn from(code: Code) -> Self {
        Self { code, wait: None, reference: None, word: None }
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
    /// A word in it can't be said in this Space. `word` says which.
    BlockedWord,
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
