//! Files, custom emotes and link embeds, as messages and Spaces carry them.

use serde::{Deserialize, Serialize};

use crate::{ByteBuf, Id};

/// Files in one message.
pub const MAX_FILES: usize = 10;
/// Embeds under one message.
pub const MAX_EMBEDS: usize = 3;
/// A file over this goes up in parts, none larger.
pub const PART: u64 = 8 * 1024 * 1024;
/// Custom emotes in a Space.
pub const MAX_EMOTES: usize = 200;
/// An emote's picture, in bytes.
pub const MAX_EMOTE_SIZE: u64 = 512 * 1024;
/// A search's text, in characters.
pub const MAX_SEARCH: usize = 200;

/// A file on a server: what it is and how much room it takes, so a list never jumps when it loads.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct File {
    /// `purr.example/<BLAKE3 of the file>`
    pub media: String,
    #[serde(default)]
    pub name: String,
    /// The server's own reading of the content.
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub size: u64,
    /// 0 when not known.
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    /// A blurhash of a picture, to show while it loads.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub blur: String,
    /// In a DM the file is encrypted, and this opens it. It is only ever inside what is encrypted itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<ByteBuf>,
    /// It is a voice message: said into the app and not an audio file someone had.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<Voice>,
    /// Whoever sent this picture or video covers it: apps show it once someone wants to see it. Only in messages, and
    /// in a DM only inside what is encrypted.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub spoiler: bool,
    /// Who is in a picture of a post or a comment, and where. Nowhere else.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub people: Vec<Tagged>,
}

/// People one picture can name, each once.
pub const MAX_TAGGED: usize = 20;
/// How far a place in a picture goes, across and down.
pub const TAG_SCALE: u16 = 10_000;

/// Someone in a picture. `x` and `y` are ten-thousandths of its width and height.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tagged {
    /// Their full name.
    pub name: String,
    pub x: u16,
    pub y: u16,
}

/// The longest voice message, in milliseconds.
pub const MAX_VOICE: u32 = 15 * 60 * 1000;
/// Into how many parts its loudness is divided at most.
pub const MAX_WAVE: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Voice {
    /// In milliseconds, as the app that recorded it says.
    pub length: u32,
    /// How loud it is, from its beginning to its end, each part up to 255. Empty if that isn't known.
    #[serde(default)]
    pub wave: ByteBuf,
}

impl Voice {
    pub fn is_fine(&self) -> bool {
        self.length <= MAX_VOICE && self.wave.len() <= MAX_WAVE
    }

    /// Forty-eight bars to draw, in percent.
    pub fn bars(&self) -> [u8; 48] {
        std::array::from_fn(|at| {
            let part = |at: usize| at * self.wave.len() / 48;
            let loud = self.wave.get(part(at)..part(at + 1).max(part(at) + 1)).and_then(|some| some.iter().max()).copied().unwrap_or(0);
            (u32::from(loud) * 100 / 255).max(8) as u8
        })
    }
}

impl File {
    /// A voice message is sound, whatever it is packed in: from its beginning a recording looks like a video.
    pub fn spoken(mut self, voice: Option<Voice>) -> Self {
        self.voice = voice.filter(Voice::is_fine).filter(|_| matches!(self.shown_as(), Shows::Audio | Shows::Video));
        if self.voice.is_some() { self.as_sound() } else { self }
    }

    /// The same as sound alone: what is a song or a voice can look like a video from its beginning.
    pub fn as_sound(mut self) -> Self {
        if let Some(rest) = self.kind.strip_prefix("video/") {
            self.kind = format!("audio/{rest}");
        }
        self
    }

    /// Covered, if it is something to look at.
    pub fn covered(mut self, spoiler: bool) -> Self {
        self.spoiler = spoiler && matches!(self.shown_as(), Shows::Picture | Shows::Video);
        self
    }

    pub fn hash(&self) -> &str {
        hash_of(&self.media)
    }

    /// Whether who is in it is within the limits.
    pub fn has_sane_people(&self) -> bool {
        self.people.len() <= MAX_TAGGED && self.people.iter().all(|one| one.name.len() <= 400 && one.x <= TAG_SCALE && one.y <= TAG_SCALE)
    }

    /// Whether it is a picture, sound or video that a page may show by itself.
    pub fn shown_as(&self) -> Shows {
        shows(&self.kind)
    }
}

/// The hash in a `server/hash` reference.
pub fn hash_of(media: &str) -> &str {
    media.rsplit('/').next().unwrap_or(media)
}

/// Whether this is how a file's hash is written: 64 small hex digits.
pub fn is_hash(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shows {
    Picture,
    Video,
    Audio,
    /// Sent as a download.
    Nothing,
}

/// Only these open in a page. SVG and HTML never do.
pub fn shows(kind: &str) -> Shows {
    match kind {
        "image/png" | "image/jpeg" | "image/gif" | "image/webp" => Shows::Picture,
        "video/mp4" | "video/webm" | "video/ogg" => Shows::Video,
        "audio/mpeg" | "audio/ogg" | "audio/wav" | "audio/flac" | "audio/mp4" | "audio/webm" | "audio/aac" => Shows::Audio,
        _ => Shows::Nothing,
    }
}

/// A Space's own emote, written `<:name:hash>` in a message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Emote {
    pub id: Id,
    /// Small letters, digits and `_`.
    pub name: String,
    /// `purr.example/<hash>`
    pub media: String,
    #[serde(default, skip_serializing_if = "Used::is_emote")]
    pub used: Used,
}

/// What an emote is for. A sticker is a message of its own, drawn large.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Used {
    #[default]
    Emote,
    Sticker,
    Both,
}

impl Used {
    fn is_emote(&self) -> bool {
        *self == Self::Emote
    }

    pub fn as_sticker(self) -> bool {
        self != Self::Emote
    }

    pub fn as_emote(self) -> bool {
        self != Self::Sticker
    }
}

/// How long an emote's name may be: as long as in the old app, so that each keeps its own.
pub const MAX_EMOTE_NAME: usize = 100;

/// Whether an emote can be called this. Capitals make another name.
pub fn is_emote_name(name: &str) -> bool {
    (1..=MAX_EMOTE_NAME).contains(&name.len()) && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"_+-".contains(&byte))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EmbedKind {
    #[default]
    Card,
    Post,
    Player,
    Image,
    Video,
    Audio,
    #[serde(other)]
    Unknown,
}

/// A player that loads when someone presses play, built from a fixed table: [`player_address`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Player {
    pub provider: String,
    pub id: String,
}

/// What a linked page says about itself, as the server read it. All of it is plain text.
/// `docs/embeds.md` has the kinds; here the pictures are files on the server.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Embed {
    /// The link as it is in the message.
    pub url: String,
    pub kind: EmbedKind,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub site: String,
    /// `#rrggbb`, or empty.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub color: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub author: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub handle: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub author_url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar: Option<File>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<File>,
    /// For `video` and `audio`: the file itself.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media: Option<File>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub player: Option<Player>,
    /// When a linked post was made, in milliseconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub published: Option<i64>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub sensitive: bool,
}

impl Embed {
    /// The files it shows.
    pub fn files(&self) -> impl Iterator<Item = &File> {
        [&self.avatar, &self.image, &self.media].into_iter().flatten()
    }
}

/// How much of a link someone wants to see.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinksAs {
    /// No players: their picture leads to the site.
    Cards,
    /// Nothing but the link.
    Links,
    /// Cards, pictures, and players that load when they are pressed.
    #[default]
    #[serde(other)]
    All,
}

/// What someone chose about links, for all their devices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Previews {
    pub show: LinksAs,
    /// Links they send in DMs have a preview too. Their own server looks them up for it, so it learns of the links.
    pub dms: bool,
}

/// How long the address of a picture that is carried inside a message may be.
pub const MAX_CARRIED: usize = 40 * 1024;

/// The longer side of such a picture, at most. A few bytes can unpack into a picture that no device has room for.
const MAX_CARRIED_SIDE: u32 = 1024;

/// Whether this is a small picture itself and not the name of a file: what the preview of a link in a DM has.
pub fn is_carried(media: &str) -> bool {
    carried_size(media).is_some()
}

/// The width and height of a small picture that is carried inside a message, as the picture itself says. `None` for
/// anything but a JPEG like those that servers make.
fn carried_size(media: &str) -> Option<(u32, u32)> {
    let data = media.strip_prefix("data:image/jpeg;base64,").filter(|_| media.len() <= MAX_CARRIED)?;
    let bits = |byte: u8| Some(match byte {
        b'A'..=b'Z' => byte - b'A',
        b'a'..=b'z' => byte - b'a' + 26,
        b'0'..=b'9' => byte - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => return None,
    });
    if !data.trim_end_matches('=').bytes().all(|byte| bits(byte).is_some()) {
        return None;
    }
    // Its size is near the beginning.
    let all: Vec<u8> = data.bytes().take(4096).map_while(bits).collect();
    let head: Vec<u8> = all.as_chunks::<4>().0.iter().flat_map(|[a, b, c, d]| [(a << 2) | (b >> 4), (b << 4) | (c >> 2), (c << 6) | d]).collect();
    let (width, height) = jpeg_size(&head)?;
    ((1..=MAX_CARRIED_SIDE).contains(&width) && (1..=MAX_CARRIED_SIDE).contains(&height)).then_some((width, height))
}

/// Reads the parts of a JPEG up to the one with its size. Only the plain kind, which is drawn in one go.
fn jpeg_size(file: &[u8]) -> Option<(u32, u32)> {
    let mut rest = file.strip_prefix(b"\xff\xd8")?;
    loop {
        let [0xff, part, high, low, inside @ ..] = rest else { return None };
        match part {
            0xc0 => {
                let [_, tall, high, wide, wider, ..] = inside else { return None };
                return Some((u16::from_be_bytes([*wide, *wider]).into(), u16::from_be_bytes([*tall, *high]).into()));
            }
            // Tables, notes, and what programs add.
            0xc4 | 0xdb | 0xdd | 0xe0..=0xef | 0xfe => rest = inside.get(usize::from(u16::from_be_bytes([*high, *low])).checked_sub(2)?..)?,
            _ => return None,
        }
    }
}

/// What of these can be shown with a message of a DM that says `text`. They come from whoever wrote it and no server
/// has looked at them: only for links that are in it, and nothing that would be asked for from anywhere.
pub fn carried(embeds: Vec<Embed>, text: &str) -> Vec<Embed> {
    let mut links = crate::text::links(text);
    let line = |text: String, most: usize| -> String { text.chars().filter(|each| !each.is_control() || *each == '\n').take(most).collect() };
    embeds.into_iter().filter_map(|embed| {
        let at = links.iter().position(|link| *link == embed.url)?;
        let image = embed.image.and_then(|image| carried_size(&image.media).map(|(width, height)| File { media: image.media, width, height, kind: "image/jpeg".into(), ..File::default() }));
        let player = embed.player.filter(|player| player_address(player, "localhost").is_some());
        let kind = match embed.kind {
            EmbedKind::Image if image.is_some() => EmbedKind::Image,
            EmbedKind::Player if player.is_some() => EmbedKind::Player,
            EmbedKind::Post => EmbedKind::Post,
            _ => EmbedKind::Card,
        };
        let made = Embed {
            url: embed.url, kind, site: line(embed.site, 64), color: if crate::is_color(&embed.color) { embed.color } else { String::new() },
            title: line(embed.title, 256), description: line(embed.description, 1000), author: line(embed.author, 100), handle: line(embed.handle, 100),
            image, player, published: embed.published, sensitive: embed.sensitive, ..Embed::default()
        };
        if made.title.is_empty() && made.description.is_empty() && made.image.is_none() {
            return None;
        }
        links.remove(at);
        Some(made)
    }).take(MAX_EMBEDS).collect()
}

/// The frames a page may load for players, and no others: its content policy names exactly these.
pub const FRAMES: [&str; 7] = [
    "https://www.youtube-nocookie.com",
    "https://player.vimeo.com",
    "https://open.spotify.com",
    "https://w.soundcloud.com",
    "https://clips.twitch.tv",
    "https://player.twitch.tv",
    "https://streamable.com",
];

/// The address of a player's frame, or `None` for a provider or ID that isn't in the table. `host` is the
/// name of the page it goes in, which Twitch asks for.
pub fn player_address(player: &Player, host: &str) -> Option<String> {
    let id = player.id.as_str();
    let all = |text: &str, good: fn(u8) -> bool| !text.is_empty() && text.len() <= 200 && text.bytes().all(good);
    let digits = |text: &str| all(text, |byte| byte.is_ascii_digit());
    let word = |text: &str| all(text, |byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
    let small = |text: &str| all(text, |byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-' || byte == b'_');
    let host = if all(host, |byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'.') { host } else { "localhost" };
    Some(match player.provider.as_str() {
        "youtube" if id.len() == 11 && word(id) => format!("https://www.youtube-nocookie.com/embed/{id}?autoplay=1"),
        "vimeo" if digits(id) => format!("https://player.vimeo.com/video/{id}?dnt=1&autoplay=1"),
        "spotify" => {
            let (what, which) = id.split_once('/')?;
            let known = ["track", "album", "playlist", "episode", "show", "artist"].contains(&what);
            (known && which.len() == 22 && all(which, |byte| byte.is_ascii_alphanumeric())).then(|| format!("https://open.spotify.com/embed/{id}"))?
        }
        "soundcloud" => {
            let parts: Vec<&str> = id.split('/').collect();
            let good = match parts[..] {
                [user, track] => small(user) && small(track),
                [user, "sets", track] => small(user) && small(track),
                _ => false,
            };
            good.then(|| format!("https://w.soundcloud.com/player/?url=https://soundcloud.com/{id}&auto_play=true"))?
        }
        "twitch-clip" if word(id) => format!("https://clips.twitch.tv/embed?clip={id}&parent={host}&autoplay=true"),
        "twitch-video" if digits(id) => format!("https://player.twitch.tv/?video={id}&parent={host}&autoplay=true"),
        "streamable" if all(id, |byte| byte.is_ascii_lowercase() || byte.is_ascii_digit()) => format!("https://streamable.com/e/{id}?autoplay=1"),
        _ => return None,
    })
}

/// What can be played for everyone in a call at once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Playable {
    /// A YouTube video's ID.
    YouTube(String),
    /// Anything else, which is taken for a video or audio file. The player finds out.
    File,
}

/// Whether this link can be played together, and how.
pub fn playable(link: &str) -> Option<Playable> {
    let link = link.trim();
    let rest = link.strip_prefix("https://").or_else(|| link.strip_prefix("http://"))?;
    if link.len() > 2000 || link.chars().any(|char| char.is_whitespace() || char.is_control()) {
        return None;
    }
    let (host, rest) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    let (path, query) = rest.split('#').next().unwrap_or_default().split_once('?').unwrap_or((rest.split('#').next().unwrap_or_default(), ""));
    let host = host.to_ascii_lowercase();
    if host.is_empty() || host.contains(['@', '<', '>', '"', '\\']) {
        return None;
    }
    let youtube = |id: &str| (id.len() == 11 && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))).then(|| Playable::YouTube(id.into()));
    let mut parts = path.split('/').filter(|part| !part.is_empty());
    match host.trim_start_matches("www.") {
        "youtu.be" => youtube(parts.next()?),
        "youtube.com" | "m.youtube.com" | "music.youtube.com" | "youtube-nocookie.com" => match query.split('&').find_map(|pair| pair.strip_prefix("v=")) {
            Some(id) => youtube(id),
            None => matches!(parts.next()?, "shorts" | "live" | "embed").then(|| youtube(parts.next()?)).flatten(),
        },
        _ => Some(Playable::File),
    }
}

/// A link to an audio file: there is nothing to watch.
pub fn is_audio(link: &str) -> bool {
    let path = link.split(['?', '#']).next().unwrap_or_default().to_ascii_lowercase();
    path.rsplit_once('.').is_some_and(|(_, kind)| ["mp3", "m4a", "aac", "ogg", "oga", "opus", "wav", "flac", "weba"].contains(&kind))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_can_be_played_together() {
        let video = Some(Playable::YouTube("dQw4w9WgXcQ".into()));
        for link in ["https://youtu.be/dQw4w9WgXcQ?t=3", "https://www.youtube.com/watch?list=x&v=dQw4w9WgXcQ#now", "https://youtube.com/shorts/dQw4w9WgXcQ", " https://music.youtube.com/watch?v=dQw4w9WgXcQ "] {
            assert_eq!(playable(link), video, "{link}");
        }
        assert_eq!(playable("https://cats.example/purr.mp3"), Some(Playable::File));
        for link in ["https://youtube.com/@cats", "https://youtu.be/", "ftp://cats.example/a.mp4", "javascript:alert(1)", "https://", "https://a b.example/x", "https://youtu.be/\"><script>"] {
            assert_eq!(playable(link), None, "{link}");
        }
        assert!(is_audio("https://cats.example/Purr.MP3?x=1") && !is_audio("https://cats.example/purr.mp4"));
    }

    #[test]
    fn a_player_comes_only_from_the_table() {
        let player = |provider: &str, id: &str| player_address(&Player { provider: provider.into(), id: id.into() }, "purr.example");
        for (provider, id) in [("youtube", "dQw4w9WgXcQ"), ("vimeo", "1234"), ("spotify", "track/4uLU6hMCjMI75M1A2tKUQC"), ("soundcloud", "a/sets/b"), ("twitch-clip", "Abc-1"), ("twitch-video", "9"), ("streamable", "abc12")] {
            let address = player(provider, id).expect(provider);
            assert!(FRAMES.iter().any(|frame| address.starts_with(&format!("{frame}/"))), "{address}");
        }
        for (provider, id) in [("youtube", "../../etc?x"), ("youtube", "short"), ("vimeo", "1a"), ("spotify", "user/4uLU6hMCjMI75M1A2tKUQC"), ("soundcloud", "a/b/c"), ("soundcloud", "a/b?x=1"), ("evil", "1"), ("twitch-clip", "a&b=1")] {
            assert_eq!(player(provider, id), None, "{provider} {id}");
        }
    }

    #[test]
    fn what_a_dm_carries_is_checked() {
        // What it says of its size counts for nothing. The picture itself says 40 by 30.
        let picture = |media: &str| Some(File { media: media.into(), name: "x".into(), width: 9999, height: 1, ..File::default() });
        let good = Embed { url: "https://cats.example/a".into(), title: "A\u{7} cat".into(), image: picture("data:image/jpeg;base64,/9j/4AAQSkZJRgABAQAAAQABAAD/wAALCAAeACgBAREA/9kA"), color: "#aabbcc".into(), ..Embed::default() };
        let text = "see https://cats.example/a and https://cats.example/b";
        let [shown] = &carried(vec![good.clone(), good.clone()], text)[..] else { panic!("one for each link") };
        assert_eq!((shown.title.as_str(), shown.color.as_str()), ("A cat", "#aabbcc"));
        assert!(shown.image.as_ref().is_some_and(|image| image.name.is_empty() && (image.width, image.height) == (40, 30)));
        // For a link that isn't there, and with what would be asked for from somewhere or isn't a picture.
        assert!(carried(vec![Embed { url: "https://dogs.example/".into(), ..good.clone() }], text).is_empty());
        for bad in [
            "https://evil.example/seen.png", "purr.example/abc", "data:image/svg+xml;base64,AAAA", "data:image/jpeg;base64,AA\");x", "data:image/jpeg;base64,", "data:image/jpeg;base64,/9j/4AAQ",
            // 20,000 by 20,000, one that is drawn in many goes, one with something after its end, and a PNG.
            "data:image/jpeg;base64,/9j/4AAQSkZJRgABAQAAAQABAAD/wAALCE4gTiABAREA/9kA", "data:image/jpeg;base64,/9j/4AAQSkZJRgABAQAAAQABAAD/wgALCAAeACgBAREA/9kA",
            "data:image/jpeg;base64,/9j/4AAQSkZJRgABAQAAAQABAAD/wAALCAAeACgBAREA/9kA\");x", "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAACgAAAAeCAIAAADRv8uK",
        ] {
            let [shown] = &carried(vec![Embed { image: picture(bad), media: picture(bad), avatar: picture(bad), color: "red".into(), ..good.clone() }], text)[..] else { panic!("{bad}") };
            assert!(shown.files().next().is_none() && shown.color.is_empty(), "{bad}");
        }
        let player = |id: &str| carried(vec![Embed { kind: EmbedKind::Player, player: Some(Player { provider: "youtube".into(), id: id.into() }), ..good.clone() }], text).remove(0);
        assert_eq!(player("dQw4w9WgXcQ").kind, EmbedKind::Player);
        assert!(player("../../evil").player.is_none());
        assert!(!is_carried(&format!("data:image/jpeg;base64,{}", "A".repeat(MAX_CARRIED))));
    }
}
