//! Posts, comments, feeds, profiles and what is told of them. `docs/protocol.md`, "Posts and feeds".
use std::{convert::Infallible, fmt, str::FromStr};

use serde::{Deserialize, Serialize};

use crate::{Address, Embed, File, Id, Page, PageStyle, id::as_text};

/// Pictures and videos in one post or comment.
pub const MAX_POST_FILES: usize = 4;
/// The longest comment, in characters. A post can be as long as a message.
pub const MAX_COMMENT: usize = 2000;
/// Posts in one page of a feed, and comments in one page of a post.
pub const POSTS: usize = 20;
pub const COMMENTS: usize = 50;
/// People an answer about likes names at most.
pub const LIKERS: usize = 100;
/// Of a profile, in characters.
pub const MAX_DISPLAY: usize = 256;
pub const MAX_BIO: usize = 500;
/// People one account can follow.
pub const MAX_FOLLOWS: i64 = 2000;
/// A video's title, in characters, and how many videos one person can have.
pub const MAX_TITLE: usize = 100;
pub const MAX_VIDEOS: i64 = 500;
/// The longest a video may claim to be, in seconds.
pub const MAX_DURATION: u32 = 7 * 24 * 60 * 60;
/// A story's words, in characters, and how many one person can have at a time.
pub const MAX_STORY: usize = 200;
pub const MAX_STORIES: i64 = 30;
/// What a post is warned of, in characters.
pub const MAX_WARNING: usize = 200;
/// Posts, comments and messages one person can have covered for themselves.
pub const MAX_NSFW: i64 = 5000;
/// How long a story lives, in milliseconds from when the server got it.
pub const STORY_LIFE: i64 = 24 * 60 * 60 * 1000;

/// Who may see a post, its comments and its files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Audience {
    /// Everyone, also people who aren't signed in.
    Public,
    /// Everyone with an account, here or on a server that shares its posts with this one. Nobody else.
    SignedIn,
    /// Whoever follows the author. Anyone can, without asking.
    Followers,
    /// The members of a Space. Someone who leaves it doesn't see it any more, the author included.
    Space(Id),
    OnlyMe,
    /// From a later version.
    Unknown,
}

impl Audience {
    /// Whether everyone who sees a post with this audience also sees one with that.
    fn within(self, wider: Self) -> bool {
        self == wider || wider == Self::Public || (wider == Self::SignedIn && self != Self::Public) || self == Self::OnlyMe
    }

    /// Whether a post for these may repost one that is for `original`: only what is for everyone anyway, or for
    /// everyone who is signed in, which doesn't go on the web that way, or within the same Space.
    pub fn may_repost(self, original: Self) -> bool {
        self != Self::Unknown && match original {
            Self::Public => true,
            Self::SignedIn => self != Self::Public,
            Self::Space(_) => self == original,
            _ => false,
        }
    }

    /// The same for a post of a Space: an open one goes wherever one for everyone who is signed in does.
    pub fn may_repost_open(self, original: Self, open: bool) -> bool {
        self.may_repost(original) || (open && self.may_repost(Self::SignedIn))
    }

    /// For everyone with an account, whoever else sees it.
    pub fn is_wide(self) -> bool {
        matches!(self, Self::Public | Self::SignedIn)
    }

    /// Whether a post others have commented on can go from this to that. What they wrote for a few is never
    /// shown to more.
    pub fn may_become(self, new: Self) -> bool {
        new != Self::Unknown && new.within(self)
    }
}

impl fmt::Display for Audience {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Public => f.write_str("public"),
            Self::SignedIn => f.write_str("signed_in"),
            Self::Followers => f.write_str("followers"),
            Self::Space(id) => write!(f, "space:{id}"),
            Self::OnlyMe => f.write_str("only_me"),
            Self::Unknown => f.write_str("unknown"),
        }
    }
}

impl FromStr for Audience {
    type Err = Infallible;
    fn from_str(text: &str) -> Result<Self, Infallible> {
        Ok(match (text, text.strip_prefix("space:").map(str::parse)) {
            ("public", _) => Self::Public,
            ("signed_in", _) => Self::SignedIn,
            ("followers", _) => Self::Followers,
            ("only_me", _) => Self::OnlyMe,
            (_, Some(Ok(id))) => Self::Space(id),
            _ => Self::Unknown,
        })
    }
}
as_text!(Audience);

/// A list of posts, newest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Feed {
    /// Their own posts, and those of the people and Spaces they follow.
    Home,
    /// Every post that is for everyone, or for everyone who is signed in.
    Everyone,
    Space(Id),
    /// One person's posts, by account.
    Person(Id),
    /// What moderators have hidden, for those who may show it again.
    Hidden,
    /// Every such video.
    Watch,
    /// The videos of the people and Spaces they follow, and their own.
    WatchFollowing,
    /// What they like themselves, by when it was posted. Nobody else can ask for it.
    Liked,
    /// From a later version.
    Unknown,
}

impl fmt::Display for Feed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Home => f.write_str("home"),
            Self::Everyone => f.write_str("everyone"),
            Self::Space(id) => write!(f, "space:{id}"),
            Self::Person(id) => write!(f, "person:{id}"),
            Self::Hidden => f.write_str("hidden"),
            Self::Watch => f.write_str("watch"),
            Self::WatchFollowing => f.write_str("watch.following"),
            Self::Liked => f.write_str("liked"),
            Self::Unknown => f.write_str("unknown"),
        }
    }
}

impl FromStr for Feed {
    type Err = Infallible;
    fn from_str(text: &str) -> Result<Self, Infallible> {
        Ok(match text.split_once(':').map(|(what, id)| (what, id.parse())) {
            None if text == "home" => Self::Home,
            None if text == "everyone" => Self::Everyone,
            None if text == "hidden" => Self::Hidden,
            None if text == "watch" => Self::Watch,
            None if text == "watch.following" => Self::WatchFollowing,
            None if text == "liked" => Self::Liked,
            Some(("space", Ok(id))) => Self::Space(id),
            Some(("person", Ok(id))) => Self::Person(id),
            _ => Self::Unknown,
        })
    }
}
as_text!(Feed);

/// Someone, as shown beside what they wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    pub account: Id,
    /// `@mochi:purr.example`
    pub name: String,
    /// What they like to be called. Anyone can call themselves anything, so show the name too.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub display: String,
    /// `purr.example/<hash>`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
    /// The colour they chose for their name, `#rrggbb`, or empty for none. Only said where it is asked how people look, and to those who aren't signed in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

/// A Space, as it is named to people who aren't in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InSpace {
    pub id: Id,
    /// Empty when it isn't known here.
    #[serde(default)]
    pub name: String,
}

/// A post as it is now, for the person who asked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Post {
    pub id: Id,
    /// Its place in every feed of this server. Higher is newer.
    pub n: i64,
    pub at: i64,
    pub by: Person,
    pub audience: Audience,
    /// It is of this Space, which shows its posts to everyone with an account. Only members answer and like it. With an
    /// `audience` of `signed_in` the Space is another server's, and nobody here is in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open: Option<Box<InSpace>>,
    #[serde(default)]
    pub text: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub edited: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<File>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub embeds: Vec<Embed>,
    /// Full names of the people it mentions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mentions: Vec<String>,
    #[serde(default)]
    pub likes: i64,
    #[serde(default)]
    pub comments: i64,
    #[serde(default)]
    pub reposts: i64,
    /// This person likes it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub liked: bool,
    /// Their own repost of it without a word, to take back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reposted: Option<Id>,
    /// It reposts another. Without `original` that one is gone, or not for this person.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub repost: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original: Option<Box<Post>>,
    /// The comment it shows, in the place of an `original`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remark: Option<Box<Remark>>,
    /// It is a video: its one file is what plays, and its text describes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video: Option<Box<Video>>,
    /// Not safe for work: apps cover what it shows until someone wants to see it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub nsfw: bool,
    /// A moderator says so, and the author can't take that back.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub nsfw_forced: bool,
    /// Its author says so too, which stays when a moderator takes back theirs. Only said beside `nsfw_forced`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub nsfw_own: bool,
    /// What its author warns of, in their own words: shown in the place of the post until someone opens it. Such a post
    /// is always `nsfw` too, so that an app or server that doesn't know of this covers it as well.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub warning: String,
    /// A moderator has hidden it. Only the author and moderators still get it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// Its author has it on top of their profile.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    /// This person wants to hear no more of what happens on it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub muted: bool,
}

/// What makes a post a video.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Video {
    pub title: String,
    /// In whole seconds, as the app that uploaded it read it.
    pub duration: u32,
    /// A picture. For this the server takes `media` and says the rest itself.
    pub thumbnail: File,
    /// Counted by the server. What an app says here is ignored.
    #[serde(default)]
    pub views: i64,
}

/// What of a video's own the author changes. What is left out stays as it is.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct VideoChange {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<File>,
}

/// One picture, one video or only words, for a day.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Story {
    pub id: Id,
    pub at: i64,
    /// Over the file, or all there is.
    #[serde(default)]
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<File>,
    /// Whoever asked has watched it. Nobody else is told.
    #[serde(default)]
    pub seen: bool,
    /// How long it still has, when this was answered. An app's clock may be off.
    pub seconds: u64,
}

/// Someone's stories, oldest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoriesOf {
    pub by: Person,
    pub stories: Vec<Story>,
}

impl Post {
    /// The Space it is of, whoever can see it.
    pub fn space(&self) -> Option<Id> {
        match self.audience {
            Audience::Space(space) => Some(space),
            _ => self.open.as_ref().map(|open| open.id),
        }
    }

    /// Whether a post for these may repost it.
    pub fn may_go_to(&self, to: Audience) -> bool {
        to.may_repost_open(self.audience, self.open.is_some())
    }

    /// About how many bytes it takes in a frame.
    pub fn weight(&self) -> usize {
        let embed = |embed: &Embed| [&embed.url, &embed.title, &embed.description, &embed.author, &embed.author_url].iter().map(|text| text.len()).sum::<usize>() + 400 + embed.files().count() * 500;
        // Each file comes with its address.
        900 + self.open.as_ref().map_or(0, |open| 60 + open.name.len()) + self.text.len() + self.warning.len() + self.files.iter().map(|file| 500 + file.name.len()).sum::<usize>() + self.embeds.iter().map(embed).sum::<usize>()
            + self.mentions.iter().map(|name| name.len() + 4).sum::<usize>() + self.video.as_ref().map_or(0, |video| 600 + video.title.len()) + self.original.as_ref().map_or(0, |original| original.weight())
            + self.remark.as_ref().map_or(0, |remark| 800 + remark.comment.text.len() + remark.comment.files.len() * 500)
    }
}

/// A comment that a post shows, and where it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Remark {
    /// The post it is on, who wrote that, and who sees it.
    pub post: Id,
    pub to: Person,
    pub audience: Audience,
    /// That post is of an open Space.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub open: bool,
    pub comment: Comment,
}

/// The comment another one answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answered {
    pub comment: Id,
    /// Whose it is.
    pub by: Person,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comment {
    pub id: Id,
    /// Its place among the post's comments.
    pub n: i64,
    pub at: i64,
    pub by: Person,
    #[serde(default)]
    pub text: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub edited: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<Answered>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<File>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mentions: Vec<String>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub likes: i64,
    /// This person likes it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub liked: bool,
    #[serde(default, skip_serializing_if = "is_none")]
    pub reposts: i64,
    /// Their own repost of it without a word, to take back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reposted: Option<Id>,
    /// As of a post.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub nsfw: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub nsfw_forced: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub nsfw_own: bool,
}

fn is_none(count: &i64) -> bool {
    *count == 0
}

/// What opens the files of an answer, so that nobody has to ask again.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Addresses {
    #[serde(default)]
    pub addresses: Vec<Address>,
    /// In how many seconds they stop working, at the soonest.
    #[serde(default)]
    pub seconds: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub person: Person,
    #[serde(default)]
    pub bio: String,
    /// `#rrggbb`, or empty.
    #[serde(default)]
    pub color: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub banner: Option<File>,
    #[serde(default)]
    pub page: Page,
    /// How the page looks, if it doesn't look like the rest of the app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<Box<PageStyle>>,
    /// It came from the old Purrlor and wasn't changed since. Only its owner is told.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub brought: bool,
    /// An admin has hidden their page: nobody else sees it, or how it looks. Only its owner is told.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// Whoever asked follows them.
    #[serde(default)]
    pub following: bool,
    /// How many people follow them, and how many they follow. Not there if nobody knows just now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub followers: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follows: Option<i64>,
    /// Whoever asked is told when they take commissions again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub waiting: bool,
    /// The post they have on top, if whoever asked may see it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<Box<Post>>,
}

/// A hashtag in small letters, and how many public posts of the last day have it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trend {
    pub tag: String,
    pub posts: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Happened {
    Like,
    Repost,
    Comment,
    /// To a comment of theirs.
    Reply,
    /// To someone else's comment, in a thread of comments that they wrote in.
    Thread,
    /// In a post or a comment.
    Mention,
    /// Someone follows them now.
    Follow,
    /// Said who they are in a picture of a post or a comment.
    Tagged,
    /// Someone they wait for takes commissions.
    Open,
    /// Mentioned in a channel.
    Called,
    /// A message of theirs was answered.
    Answered,
    /// One of the words they listen for was said in a channel.
    Word,
    /// Invited to a Space: `about` is the invite, `space` and `server` say where, and the text is its name.
    Invited,
    #[serde(other)]
    Unknown,
}

impl Happened {
    /// Those where somebody speaks to them, and not just likes, comments or follows.
    pub const MENTIONS: [Self; 8] = [Self::Mention, Self::Reply, Self::Thread, Self::Tagged, Self::Called, Self::Answered, Self::Word, Self::Invited];

    pub fn is_mention(self) -> bool {
        Self::MENTIONS.contains(&self)
    }

    pub const ALL: &[Self] = &[Self::Like, Self::Repost, Self::Comment, Self::Reply, Self::Thread, Self::Mention, Self::Follow, Self::Tagged, Self::Open, Self::Called, Self::Answered, Self::Word, Self::Invited];

    pub fn name(self) -> &'static str {
        match self {
            Self::Like => "like",
            Self::Repost => "repost",
            Self::Comment => "comment",
            Self::Reply => "reply",
            Self::Thread => "thread",
            Self::Mention => "mention",
            Self::Follow => "follow",
            Self::Tagged => "tagged",
            Self::Open => "open",
            Self::Called => "called",
            Self::Answered => "answered",
            Self::Word => "word",
            Self::Invited => "invited",
            Self::Unknown => "unknown",
        }
    }

    pub fn from_name(name: &str) -> Self {
        Self::ALL.iter().copied().find(|what| what.name() == name).unwrap_or(Self::Unknown)
    }

    /// Shown without a sound.
    pub fn quiet(self) -> bool {
        matches!(self, Self::Like | Self::Repost | Self::Follow | Self::Unknown)
    }
}

/// Something others did with someone's posts and comments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Activity {
    pub id: Id,
    /// Higher is newer.
    pub n: i64,
    pub at: i64,
    pub what: Happened,
    pub by: Person,
    /// The post it is on. Where it is on none, an ID that no post has.
    pub post: Id,
    /// Which comment, or the repost, or the message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<Id>,
    /// Where the message is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<Id>,
    /// The server of a Space they are invited to, if it isn't this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    /// It was quoted, and not just reposted: `about` has words of its own, and `text` is how they begin.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quote: bool,
    /// What was reposted is a comment of theirs on `post`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub remark: bool,
    /// How that begins, or the post itself for a like. Plain text.
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub seen: bool,
}

/// How far a Space's posts are, for the dot beside them: there are new ones if `last` is over `seen`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PostsAt {
    /// The newest by someone else.
    pub last: i64,
    pub seen: i64,
    /// The Space's news they have seen, as [`Space::news`](crate::Space::news) says when it is from.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub news: i64,
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

/// What someone who isn't signed in gets of public posts: `GET /api/v1/public/feed`. `files` are what opens
/// their pictures, as for anyone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicPosts {
    pub posts: Vec<Post>,
    /// There are older ones.
    pub more: bool,
    /// The badges that those in it wear, by full name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub worn: Vec<(String, Vec<crate::Badge>)>,
    pub files: crate::Addresses,
}

/// `GET /api/v1/public/streams`: who is live. One of them, `GET /api/v1/public/streams/<id>`, is a `StreamPage`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicStreams {
    pub live: Vec<crate::Stream>,
    /// The badges that those in it wear, by full name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub worn: Vec<(String, Vec<crate::Badge>)>,
    pub files: crate::Addresses,
}

/// `GET /api/v1/public/online`: how many people of the server have the app open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Online {
    pub online: usize,
}

/// `GET /api/v1/public/profiles/<name>`, of someone who has switched their page on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicProfile {
    pub profile: Profile,
    /// The videos in the lists on their page that anyone may see. The lists name no others.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub videos: Vec<Post>,
    /// How many pictures were left out of the page because they are for people with an account.
    #[serde(default)]
    pub mature: usize,
    /// The badges that those in it wear, by full name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub worn: Vec<(String, Vec<crate::Badge>)>,
    pub files: crate::Addresses,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::is_page_link;

    #[test]
    fn a_post_never_reaches_more_through_a_repost_or_after_a_comment() {
        use Audience::*;
        let (a, b) = (Space(Id::new()), Space(Id::new()));
        let all = [Public, SignedIn, Followers, a, b, OnlyMe];
        for original in all {
            for by in all {
                assert_eq!(by.may_repost(original), original == Public || (original == SignedIn && by != Public) || (original == by && matches!(by, Space(_))), "{by} of {original}");
                let narrower = original == by || original == Public || (original == SignedIn && by != Public) || by == OnlyMe;
                assert_eq!(original.may_become(by), narrower, "{original} to {by}");
            }
            assert!(!Unknown.may_repost(original) && !original.may_become(Unknown));
        }
    }

    #[test]
    fn feeds_and_audiences_are_text() {
        let id = Id::new();
        for feed in [Feed::Home, Feed::Everyone, Feed::Space(id), Feed::Person(id), Feed::Watch, Feed::WatchFollowing, Feed::Unknown] {
            assert_eq!(feed.to_string().parse(), Ok(feed));
        }
        for audience in [Audience::Public, Audience::SignedIn, Audience::Followers, Audience::Space(id), Audience::OnlyMe, Audience::Unknown] {
            assert_eq!(audience.to_string().parse(), Ok(audience));
        }
        assert_eq!(("home:x".parse(), "space:cats".parse()), (Ok(Feed::Unknown), Ok(Audience::Unknown)));
    }

    #[test]
    fn a_page_links_only_to_sites() {
        assert!(is_page_link("https://a.example/x?y=1#z"));
        for bad in ["http://a.example", "javascript:alert(1)", "https://", "https:///x", "https://a.example/ x", "https://a.example/\"onclick", "//a.example"] {
            assert!(!is_page_link(bad), "{bad}");
        }
    }
}
