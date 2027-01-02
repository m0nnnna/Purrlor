//! What Purrlor apps and servers say to each other. `docs/protocol.md` explains it; these types are
//! the definition.
//!
//! Frames are CBOR maps with text keys. Fields and kinds this version doesn't know are ignored, so new
//! ones can be added without a new version.
mod calendar;
mod directory;
mod can;
#[macro_use]
mod tagged;
mod frames;
mod id;
mod hooks;
mod log;
mod marks;
mod media;
mod notify;
mod page;
mod peers;
mod posts;
mod reports;
mod secret;
mod streams;
pub mod names;
pub mod text;

pub use calendar::{Attending, CalendarEvent, Coming, EVENT_SOON, MAX_EVENT_PLACE, MAX_EVENT_TEXT, MAX_EVENT_TITLE, MAX_EVENTS, MAX_REMINDERS, PAST_EVENTS, Party, Plan, Reminder};
pub use directory::{BADGE, Badge, Directory, MAX_ALL_SHARED, MAX_BADGES, MAX_BUG, MAX_GIVEN, MAX_PROJECT, MAX_SHARED, Shared, is_project};
pub use can::{Permission, Permissions, Standing};
pub use frames::{Action, Address, Answer, Code, Failure, FromApp, FromServer, Here, Hit, Limits, MAX_STATUS, MAX_TYPING, Presence, Query, Status};
pub use id::{Id, LogId, ParseError};
pub use marks::{MAX_MARKS, MAX_OPTION, MAX_OPTIONS, MAX_PINS, MAX_REACTIONS, Marks, Nsfw, Poll, Reaction, Replies, is_reaction};
pub use media::{Embed, EmbedKind, LinksAs, MAX_CARRIED, Previews, carried, is_carried, Emote, FRAMES, File, MAX_EMBEDS, MAX_EMOTE_NAME, MAX_EMOTE_SIZE, MAX_EMOTES, MAX_FILES, MAX_SEARCH, MAX_TAGGED, MAX_VOICE, MAX_WAVE, PART, Playable, Player, Shows, TAG_SCALE, Tagged, Voice, hash_of, is_audio, is_emote_name, is_hash, playable, player_address, shows, Used};
pub use secret::{AccountKeys, Asking, ByteBuf, Device, DeviceKeys, Dm, LOW_PACKAGES, MAX_BODY, MAX_DM, MAX_OLD, MAX_PACKAGES, MAX_WELCOME, MOST_OLD, Mls, MyKeys, PersonKeys, Seal, Secret, Starts};
pub use notify::{FeedPicture, Hearing, MAX_DIM, Level, LevelSet, MAX_PEOPLE, MAX_ROLES, MAX_KEYWORD, MAX_KEYWORDS, Mentions, Notice, SecurityNote, security_words};
pub use page::{Album, Background, Border, Commission, Effect, Fit, Font, MAX_ALBUMS, MAX_BLOCKS, MAX_CAPTION, MAX_FRIENDS, MAX_JOBS, MAX_LISTED, MAX_LISTS, MAX_OFFER, MAX_OFFERS, MAX_OFFER_ABOUT, MAX_PLACES, MAX_PRICE, MAX_STAGE, MAX_STAGES, MAX_LINE_LENGTH, MAX_PAGE_LINKS, MAX_PAGE_PICTURES, MAX_PAGE_SPACES, MAX_PAGE_TEXT, MAX_PIECES, MAX_RECORDS, MAX_SIGNATURE, MAX_TAGS, MAX_TRACKS, MAX_WAIT, Offer, Page, PageBlock, PageDraft, PageLink, PageSpace, PageStyle, Piece, Record, SIGNATURES, Side, Signature, Stroke, Taking, Track, VideoList, is_color, is_page_link};
pub use peers::{AboutServer, FromPeer, MAX_PEER_FRAME, News, PEER_CLOCK, PEER_PAGE, PEER_PROTOCOL, SIGNED_IN, THREAD, PeerAsk, Placed, RelayAnswer, RelayAsk, State, ToPeer, Told};
pub use posts::{LIKERS, Activity, Addresses, Answered, Audience, COMMENTS, Comment, Feed, Happened, InSpace, MAX_BIO, MAX_COMMENT, MAX_DISPLAY, MAX_FOLLOWS, MAX_DURATION, MAX_NSFW, MAX_POST_FILES, MAX_STORIES, MAX_STORY, MAX_TITLE, MAX_WARNING, MAX_VIDEOS, POSTS, Person, Post, PostsAt, Profile, Remark, PublicPosts, PublicProfile, PublicStreams, Online, STORY_LIFE, StoriesOf, Story, Video, VideoChange, Trend};
pub use reports::{A_DM, Closed, MAX_REASON, MAX_WORD, MAX_WORDS, Outcome, Report, Reported};
pub use streams::{LINES, Line, MAX_LINE, MAX_MUTE, Muted, REPLAYS, Replay, Stream, StreamNow, StreamPage, StreamProblem, StreamSetup};
pub use hooks::{Hook, MAX_HOOK_NAME, MAX_WEBHOOKS, Webhook};
pub use log::{MAX_NEWS, MAX_SAVED, SpaceNews, Version, SILENT, Account, Audit, Ban, Change, Channel, Counts, Event, InCall, Invite, Kind, Member, Message, Position, Role, Rule, Saved, Snapshot, Space};

use serde::{Serialize, de::DeserializeOwned};

/// The version of the protocol these types describe.
pub const PROTOCOL: u32 = 1;
/// The largest frame either side accepts.
pub const MAX_FRAME: usize = 1024 * 1024;
/// Longer catch-ups than this many events get a snapshot instead.
pub const MAX_CATCH_UP: i64 = 1000;
/// Messages a page of history or a newly opened channel holds at most.
pub const PAGE: i64 = 50;
/// How far behind a channel can be and still be joined up with what the app has, in changed messages.
pub const MAX_JOIN: i64 = 200;
/// The longest message, in characters.
pub const MAX_TEXT: usize = 8000;

/// Bytes for the wire.
pub fn encode<T: Serialize>(value: &T) -> Vec<u8> {
    let mut out = Vec::with_capacity(256);
    ciborium::into_writer(value, &mut out).expect("frames hold nothing CBOR can't, and memory doesn't fail to write");
    out
}

/// Reads a part that was kept as it came. Through bytes, so that all that is ever read comes from the same place:
/// a browser would otherwise download the code for each kind once more.
pub fn again<T: DeserializeOwned>(value: &ciborium::Value) -> Result<T, String> {
    decode(&encode(value))
}

/// A frame from the wire. The error is for the log, not for people.
pub fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, String> {
    ciborium::from_reader(bytes).map_err(|error| error.to_string())
}
