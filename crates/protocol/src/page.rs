//! The page on someone's profile: how it looks, and the parts it is made of. All of it is a choice from fixed sets: a
//! page can be odd, but never more than the editor could make. `docs/protocol.md`, "Pages".
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};

use crate::{File, Id, Person, Player, again};

/// Parts of a page.
pub const MAX_BLOCKS: usize = 40;
/// Pictures that show at once: the background, pictures by themselves and covers.
pub const MAX_PAGE_PICTURES: usize = 40;
/// As many as the old app let into twelve to a part. A page's size is what really bounds these.
pub const MAX_PAGE_LINKS: usize = 480;
/// In all galleries of a page together, which open an album at a time.
pub const MAX_ALBUMS: usize = 200;
pub const MAX_PIECES: usize = 200;
pub const MAX_TAGS: usize = 6;
/// In all music of a page together.
pub const MAX_RECORDS: usize = 20;
pub const MAX_TRACKS: usize = 100;
pub const MAX_FRIENDS: usize = 8;
pub const MAX_PAGE_SPACES: usize = 8;
/// The words of one part, in characters, with the marks that make them bold and so on.
pub const MAX_PAGE_TEXT: usize = 8000;
/// Titles and other single lines, and what is said about something, in characters.
pub const MAX_LINE_LENGTH: usize = 100;
pub const MAX_CAPTION: usize = 200;
/// What someone writes in a guestbook, in characters, and how long they can be made to wait before the next, in seconds.
pub const MAX_SIGNATURE: usize = 500;
pub const MAX_WAIT: u32 = 3600;
/// Lists of videos on a page, and videos in all of them together.
pub const MAX_LISTS: usize = 20;
pub const MAX_LISTED: usize = 4000;
/// What an artist offers, what they are working on and the steps of that, and the most places of one offer.
pub const MAX_OFFERS: usize = 12;
pub const MAX_JOBS: usize = 40;
pub const MAX_STAGES: usize = 8;
pub const MAX_PLACES: u8 = 99;
/// Of an offer, in characters: its name, its price as the artist writes it, and what is said about it.
pub const MAX_OFFER: usize = 60;
pub const MAX_PRICE: usize = 24;
pub const MAX_OFFER_ABOUT: usize = 300;
pub const MAX_STAGE: usize = 20;
/// Signatures in one answer.
pub const SIGNATURES: usize = 30;

/// Something from a later version is as if it had been left out, and doesn't keep the rest from being read.
fn or_default<'de, D: Deserializer<'de>, T: DeserializeOwned + Default>(from: D) -> Result<T, D::Error> {
    Ok(again(&ciborium::Value::deserialize(from)?).unwrap_or_default())
}

macro_rules! choices {
    ($(#[$about:meta])* $name:ident: $first:ident $(, $other:ident)*) => {
        $(#[$about])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum $name {
            $($other,)*
            /// Also anything this version doesn't know.
            #[default]
            #[serde(other)]
            $first,
        }

        impl $name {
            pub const ALL: &[Self] = &[Self::$first $(, Self::$other)*];
        }
    };
}

choices! { /// Beside someone's posts, where there is room for that.
    Side: Left, Right }
choices! { /// Fonts that come with the app. `Plain` is the app's own.
    Font: Plain, Figtree, Display, Pixel, Handwriting, Serif, Mono, Rounded, Typewriter, Comic, Condensed }
choices! { Border: Solid, None, Dashed, Double, Glow }
choices! { Effect: None, Sparkles, Snow, Hearts, Stars }
choices! { /// How a picture fills the background: all of it once, or as often as it fits.
    Fit: Fill, Tile }
choices! { Stroke: Line, Dots, Emotes }
choices! { /// Whether an artist takes commissions.
    Taking: Closed, Waitlist, Open }

tagged! { "back" "data" "Background" "snake_case"
/// What is behind everything. The page's own colour is under it.
#[derive(Eq)]
pub enum Background as ReadBackground {
    Plain,
    /// From one colour to another, `turn` degrees around.
    Blend { from: String, to: String, turn: u16 },
    Picture { file: File, #[serde(default)] fit: Fit },
}
}

// Not derived, which would put its mark in what is read too.
#[allow(clippy::derivable_impls)]
impl Default for Background {
    fn default() -> Self {
        Self::Plain
    }
}

/// How a page looks. Colours are `#rrggbb`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PageStyle {
    pub back: String,
    pub text: String,
    pub accent: String,
    pub link: String,
    /// Behind each part.
    pub block: String,
    pub line: String,
    #[serde(deserialize_with = "or_default")]
    pub background: Background,
    pub heading: Font,
    pub body: Font,
    /// How round the corners are, up to 32.
    pub corners: u8,
    pub border: Border,
    /// How little shows through the parts, 30 to 100.
    pub solid: u8,
    pub effect: Effect,
}

impl Default for PageStyle {
    fn default() -> Self {
        let color = str::to_owned;
        Self {
            back: color("#0c0916"), text: color("#f7f3ff"), accent: color("#d4ebff"), link: color("#d4ebff"), block: color("#171229"), line: color("#3b3054"),
            background: Background::Plain, heading: Font::Plain, body: Font::Plain, corners: 0, border: Border::Solid, solid: 90, effect: Effect::None,
        }
    }
}

/// `#rrggbb`, which is safe to put in a style.
pub fn is_color(color: &str) -> bool {
    color.strip_prefix('#').is_some_and(|digits| digits.len() == 6 && digits.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

impl PageStyle {
    /// Whether everything is within what the editor allows. The background's picture is for the server to look at.
    pub fn is_sane(&self) -> bool {
        let blend = match &self.background {
            Background::Blend { from, to, turn } => is_color(from) && is_color(to) && *turn < 360,
            _ => true,
        };
        blend && self.corners <= 32 && (30..=100).contains(&self.solid) && [&self.back, &self.text, &self.accent, &self.link, &self.block, &self.line].into_iter().all(|color| is_color(color))
    }

    pub fn picture(&self) -> Option<&File> {
        match &self.background {
            Background::Picture { file, .. } => Some(file),
            _ => None,
        }
    }
}

tagged! { "block" "data" "PageBlock" "snake_case"
/// A part of a page. For files the server takes `media` from these and says the rest itself.
#[derive(Eq)]
pub enum PageBlock as ReadPageBlock {
    Text {
        #[serde(default)]
        title: String,
        #[serde(default)]
        side: Side,
        text: String,
    },
    Links {
        #[serde(default)]
        title: String,
        #[serde(default)]
        side: Side,
        links: Vec<PageLink>,
    },
    Picture {
        #[serde(default)]
        side: Side,
        file: File,
        #[serde(default)]
        caption: String,
        /// Where a press on it leads, or empty.
        #[serde(default)]
        link: String,
    },
    Gallery {
        #[serde(default)]
        title: String,
        #[serde(default)]
        side: Side,
        albums: Vec<Album>,
    },
    /// One song, played by the site it is on once someone presses play. The server says which player that is.
    Song {
        #[serde(default)]
        title: String,
        #[serde(default)]
        side: Side,
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        player: Option<Player>,
    },
    Music {
        #[serde(default)]
        title: String,
        #[serde(default)]
        side: Side,
        records: Vec<Record>,
    },
    /// The server takes their accounts from these, and shows only those who follow the page's owner back.
    Friends {
        #[serde(default)]
        title: String,
        #[serde(default)]
        side: Side,
        people: Vec<Person>,
    },
    Spaces {
        #[serde(default)]
        title: String,
        #[serde(default)]
        side: Side,
        spaces: Vec<PageSpace>,
    },
    /// What visitors write, asked for with `guestbook`.
    Guestbook {
        #[serde(default)]
        title: String,
        #[serde(default)]
        side: Side,
        /// Only people the owner follows can write in it.
        #[serde(default)]
        followed: bool,
        /// How many seconds someone waits before writing again.
        #[serde(default)]
        wait: u32,
        /// Can't be in what they write. Only the owner is told.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        words: Vec<String>,
    },
    /// Videos of the page's owner in lists of their own. They are asked for with `picked`.
    Videos {
        #[serde(default)]
        title: String,
        #[serde(default)]
        side: Side,
        lists: Vec<VideoList>,
    },
    /// What an artist takes, for how much, and what they are working on. At most one on a page.
    Commissions {
        #[serde(default)]
        title: String,
        #[serde(default)]
        side: Side,
        #[serde(default)]
        taking: Taking,
        #[serde(default)]
        note: String,
        #[serde(default)]
        offers: Vec<Offer>,
        #[serde(default)]
        stages: Vec<String>,
        #[serde(default)]
        jobs: Vec<Commission>,
    },
    Divider {
        #[serde(default)]
        side: Side,
        #[serde(default)]
        stroke: Stroke,
        /// What a line of emotes is made of.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        emote: Option<File>,
    },
    /// From a later version.
    Unknown,
}
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PageLink {
    pub title: String,
    /// Always `https://`.
    pub url: String,
    /// Of the button, or empty for the page's own.
    #[serde(default)]
    pub color: String,
    /// The picture in front of its words, usually an emote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emote: Option<File>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Album {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub about: String,
    pub pieces: Vec<Piece>,
}

/// A picture in an album.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Piece {
    pub file: File,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub about: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Covered until someone presses it, and not there at all for people who aren't signed in.
    #[serde(default)]
    pub mature: bool,
}

/// An album of music.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Record {
    #[serde(default)]
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<u16>,
    #[serde(default)]
    pub about: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<File>,
    pub tracks: Vec<Track>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Track {
    pub file: File,
    pub title: String,
    #[serde(default)]
    pub artist: String,
    /// 0 if nobody knows.
    #[serde(default)]
    pub seconds: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct VideoList {
    #[serde(default)]
    pub title: String,
    pub posts: Vec<Id>,
}

/// Something an artist makes for others.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Offer {
    pub name: String,
    /// In the artist's own words. Purrlor takes no payments.
    pub price: String,
    #[serde(default)]
    pub about: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub example: Option<File>,
    /// How many there are at a time, or 0 if that isn't said, and how many of those are free.
    #[serde(default)]
    pub places: u8,
    #[serde(default)]
    pub free: u8,
}

/// Something an artist is working on, or will.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Commission {
    pub id: Id,
    pub title: String,
    /// Which of the steps it is at.
    #[serde(default)]
    pub stage: u8,
    /// Whom it is for. Others than those two are only told once the client has agreed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<Person>,
    /// The client has agreed to that, for what it is called now.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub agreed: bool,
}

/// A Space on someone's page, called what it was when it was put there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageSpace {
    pub space: Id,
    pub name: String,
    /// Where it is, if that isn't where the page is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
}

/// What someone wrote in a guestbook.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Signature {
    pub id: Id,
    pub by: Person,
    pub at: i64,
    pub text: String,
}

/// A page's parts, in order. One this version doesn't know is `Unknown`, and the others still read.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(transparent)]
pub struct Page(pub Vec<PageBlock>);

/// How a gallery was before there were albums.
#[derive(Deserialize)]
#[serde(tag = "block", content = "data", rename_all = "snake_case")]
enum Before {
    Gallery { files: Vec<File> },
}

impl<'de> Deserialize<'de> for Page {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let blocks = Vec::<ciborium::Value>::deserialize(from)?;
        Ok(Self(blocks.into_iter().map(|block| {
            again(&block).or_else(|_| {
                again(&block).map(|Before::Gallery { files }| {
                    let pieces = files.into_iter().map(|file| Piece { file, ..Piece::default() }).collect();
                    PageBlock::Gallery { title: String::new(), side: Side::Left, albums: vec![Album { pieces, ..Album::default() }] }
                })
            }).unwrap_or(PageBlock::Unknown)
        }).collect()))
    }
}

impl Page {
    pub fn files(&self) -> impl Iterator<Item = &File> {
        self.0.iter().flat_map(PageBlock::files)
    }

    /// How many pictures in its galleries only people with an account see.
    pub fn mature(&self) -> usize {
        self.0.iter().filter_map(|block| match block { PageBlock::Gallery { albums, .. } => Some(albums), _ => None }).flatten().flat_map(|album| &album.pieces).filter(|piece| piece.mature).count()
    }

    /// Without what only people with an account see. Which videos they may see is for the server to say.
    pub fn for_visitors(mut self) -> Self {
        for block in &mut self.0 {
            match block {
                PageBlock::Gallery { albums, .. } => {
                    albums.iter_mut().for_each(|album| album.pieces.retain(|piece| !piece.mature));
                    albums.retain(|album| !album.pieces.is_empty());
                }
                PageBlock::Guestbook { words, .. } => words.clear(),
                PageBlock::Videos { lists, .. } => lists.clear(),
                PageBlock::Commissions { taking, note, offers, stages, jobs, .. } => {
                    (*taking, *note) = (Taking::Closed, String::new());
                    offers.clear();
                    stages.clear();
                    jobs.clear();
                }
                _ => {}
            }
        }
        self.0.retain(|block| !matches!(block, PageBlock::Gallery { albums, .. } if albums.is_empty()));
        self
    }
}

impl PageBlock {
    /// Every file it shows or plays.
    pub fn files(&self) -> Vec<&File> {
        match self {
            Self::Picture { file, .. } => vec![file],
            Self::Gallery { albums, .. } => albums.iter().flat_map(|album| &album.pieces).map(|piece| &piece.file).collect(),
            Self::Music { records, .. } => records.iter().flat_map(|record| record.cover.iter().chain(record.tracks.iter().map(|track| &track.file))).collect(),
            Self::Commissions { offers, .. } => offers.iter().filter_map(|offer| offer.example.as_ref()).collect(),
            Self::Links { links, .. } => links.iter().filter_map(|link| link.emote.as_ref()).collect(),
            Self::Divider { emote, .. } => emote.iter().collect(),
            _ => Vec::new(),
        }
    }

    /// Where it goes. One without a side goes left.
    pub fn side(&self) -> Side {
        match self {
            Self::Text { side, .. } | Self::Links { side, .. } | Self::Picture { side, .. } | Self::Gallery { side, .. } | Self::Song { side, .. } | Self::Music { side, .. }
            | Self::Friends { side, .. } | Self::Spaces { side, .. } | Self::Guestbook { side, .. } | Self::Videos { side, .. } | Self::Commissions { side, .. } | Self::Divider { side, .. } => *side,
            Self::Unknown => Side::Left,
        }
    }

    pub fn side_mut(&mut self) -> Option<&mut Side> {
        match self {
            Self::Text { side, .. } | Self::Links { side, .. } | Self::Picture { side, .. } | Self::Gallery { side, .. } | Self::Song { side, .. } | Self::Music { side, .. }
            | Self::Friends { side, .. } | Self::Spaces { side, .. } | Self::Guestbook { side, .. } | Self::Videos { side, .. } | Self::Commissions { side, .. } | Self::Divider { side, .. } => Some(side),
            Self::Unknown => None,
        }
    }

    pub fn title(&self) -> &str {
        match self {
            Self::Text { title, .. } | Self::Links { title, .. } | Self::Gallery { title, .. } | Self::Song { title, .. } | Self::Music { title, .. }
            | Self::Friends { title, .. } | Self::Spaces { title, .. } | Self::Guestbook { title, .. } | Self::Videos { title, .. } | Self::Commissions { title, .. } => title,
            _ => "",
        }
    }

    pub fn title_mut(&mut self) -> Option<&mut String> {
        match self {
            Self::Text { title, .. } | Self::Links { title, .. } | Self::Gallery { title, .. } | Self::Song { title, .. } | Self::Music { title, .. }
            | Self::Friends { title, .. } | Self::Spaces { title, .. } | Self::Guestbook { title, .. } | Self::Videos { title, .. } | Self::Commissions { title, .. } => Some(title),
            _ => None,
        }
    }
}

/// A page someone is building and hasn't shown yet. Only they get it, on every device.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PageDraft {
    #[serde(default)]
    pub page: Page,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<Box<PageStyle>>,
    /// When it was last saved. The server says so.
    #[serde(default)]
    pub at: i64,
    #[serde(default)]
    pub files: crate::Addresses,
}

/// Whether a page may link to this.
pub fn is_page_link(url: &str) -> bool {
    url.len() <= 2000 && url.strip_prefix("https://").is_some_and(|rest| rest.starts_with(|c: char| c.is_alphanumeric())) && !url.chars().any(|c| c.is_whitespace() || c.is_control() || "<>\"`\\".contains(c))
}

#[cfg(test)]
mod tests {
    use ciborium::cbor;

    use super::*;

    #[test]
    fn a_style_from_a_later_version_still_reads() {
        let value = cbor!({ "back" => "#112233", "background" => { "back" => "film", "data" => { "x" => 1 } }, "effect" => "fireworks", "new" => 5 }).expect("reads");
        let style: PageStyle = value.deserialized().expect("reads");
        assert_eq!((style.back.as_str(), &style.background, style.effect), ("#112233", &Background::Plain, Effect::None));
        assert!(style.is_sane() && PageStyle::default().is_sane());
        assert!(!PageStyle { back: "red;x:url(a)".into(), ..PageStyle::default() }.is_sane());
        assert!(!PageStyle { solid: 0, ..PageStyle::default() }.is_sane());
        assert!(!PageStyle { background: Background::Blend { from: "#000000".into(), to: "x".into(), turn: 0 }, ..PageStyle::default() }.is_sane());
    }

    #[test]
    fn a_gallery_from_before_albums_is_one() {
        let file = File { media: "a/b".into(), ..File::default() };
        let old = cbor!([{ "block" => "gallery", "data" => { "files" => [file] } }, { "block" => "hologram" }]).expect("reads");
        let page: Page = old.deserialized().expect("reads");
        assert_eq!(page.files().count(), 1);
        assert_eq!((page.0[0].side(), &page.0[1]), (Side::Left, &PageBlock::Unknown));
    }

    #[test]
    fn visitors_do_not_get_what_is_for_members() {
        let piece = |mature| Piece { mature, ..Piece::default() };
        let gallery = |pieces| PageBlock::Gallery { title: String::new(), side: Side::Left, albums: vec![Album { pieces, ..Album::default() }] };
        let page = Page(vec![gallery(vec![piece(true)]), gallery(vec![piece(true), piece(false)]), PageBlock::Guestbook { title: String::new(), side: Side::Left, followed: false, wait: 0, words: vec!["dog".into()] }]).for_visitors();
        assert_eq!(page.files().count(), 1);
        assert_eq!(page.0.len(), 2);
        assert!(matches!(&page.0[1], PageBlock::Guestbook { words, .. } if words.is_empty()));
    }
}
