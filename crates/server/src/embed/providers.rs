//! Sites with their own public answer about a link (`docs/embeds.md`, "How a link is resolved"). Whatever an
//! answer doesn't have is left out, never guessed.
use purrlor_protocol::{EmbedKind, Player, player_address};
use reqwest::Url;
use serde_json::Value;

use super::{Draft, fetch::Fetcher, html};

#[derive(Debug, PartialEq)]
pub enum Site {
    YouTube(String),
    Vimeo(String),
    Spotify(String),
    SoundCloud(String),
    Streamable(String),
    /// The provider of its player, and the ID.
    Twitch(&'static str, String),
    TikTok,
    X(String, String),
    Bluesky(String, String),
    Reddit(String),
    Mastodon(String),
}

/// Which site's answer to ask for, going by the address alone.
pub fn site(url: &Url) -> Option<Site> {
    let full = url.host_str()?.to_ascii_lowercase();
    let host = ["www.", "m.", "mobile.", "old.", "new.", "np."].iter().find_map(|start| full.strip_prefix(start)).unwrap_or(&full);
    let parts: Vec<&str> = url.path_segments()?.filter(|part| !part.is_empty()).collect();
    let digits = |text: &str| !text.is_empty() && text.len() <= 20 && text.bytes().all(|byte| byte.is_ascii_digit());
    let word = |text: &str| !text.is_empty() && text.len() <= 200 && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b':'));
    let playable = |provider: &str, id: &str| player_address(&Player { provider: provider.into(), id: id.into() }, "a").is_some();
    let player = |provider: &str, id: String| playable(provider, &id).then_some(id);
    match (host, parts.as_slice()) {
        ("youtu.be", [id, ..]) => player("youtube", (*id).into()).map(Site::YouTube),
        ("youtube.com" | "music.youtube.com" | "youtube-nocookie.com", _) => {
            let id = url.query_pairs().find(|(name, _)| name == "v").map(|(_, id)| id.into_owned()).or_else(|| match parts.as_slice() {
                ["shorts" | "live" | "embed", id, ..] => Some((*id).into()),
                _ => None,
            })?;
            player("youtube", id).map(Site::YouTube)
        }
        ("vimeo.com", [id] | ["video", id]) if digits(id) => Some(Site::Vimeo((*id).into())),
        ("open.spotify.com", [.., what, id]) if parts.len() == 2 || parts[0].starts_with("intl-") => player("spotify", format!("{what}/{id}")).map(Site::Spotify),
        ("soundcloud.com", _) => player("soundcloud", parts.join("/").to_ascii_lowercase()).map(Site::SoundCloud),
        ("streamable.com", [id] | ["e", id]) => player("streamable", (*id).into()).map(Site::Streamable),
        ("clips.twitch.tv", [id]) | ("twitch.tv", [_, "clip", id]) => player("twitch-clip", (*id).into()).map(|id| Site::Twitch("twitch-clip", id)),
        ("twitch.tv", ["videos", id, ..]) => player("twitch-video", (*id).into()).map(|id| Site::Twitch("twitch-video", id)),
        ("tiktok.com", [who, "video", id]) if who.starts_with('@') && digits(id) => Some(Site::TikTok),
        ("vm.tiktok.com" | "vt.tiktok.com", [_]) => Some(Site::TikTok),
        ("twitter.com" | "x.com", [user, "status" | "statuses", id, ..]) if word(user) && digits(id) => Some(Site::X((*user).into(), (*id).into())),
        ("bsky.app", ["profile", actor, "post", key]) if word(actor) && word(key) => Some(Site::Bluesky((*actor).into(), (*key).into())),
        ("reddit.com", ["r", _, "comments", id, ..]) if word(id) => Some(Site::Reddit((*id).into())),
        // A Mastodon server can have any name, so it goes by the shape of the path.
        (_, [who, id]) if who.starts_with('@') && digits(id) => Some(Site::Mastodon((*id).into())),
        (_, ["users", _, "statuses", id]) if digits(id) => Some(Site::Mastodon((*id).into())),
        _ => None,
    }
}

/// The player for a link, if it leads to one of the sites that have one.
pub fn player_of(url: &str) -> Option<Player> {
    let (provider, id) = match site(&Url::parse(url).ok()?)? {
        Site::YouTube(id) => ("youtube", id),
        Site::Vimeo(id) => ("vimeo", id),
        Site::Spotify(id) => ("spotify", id),
        Site::SoundCloud(id) => ("soundcloud", id),
        Site::Streamable(id) => ("streamable", id),
        Site::Twitch(provider, id) => (provider, id),
        _ => return None,
    };
    let player = Player { provider: provider.into(), id };
    player_address(&player, "a").is_some().then_some(player)
}

/// Image and GIF hosts whose pages are mostly one picture: the picture itself.
pub fn is_media_page(host: &str) -> bool {
    let host = ["www.", "i.", "media."].iter().find_map(|start| host.strip_prefix(start)).unwrap_or(host);
    matches!(host, "imgur.com" | "giphy.com" | "tenor.com")
}

fn string(value: &Value, most: usize) -> String {
    value.as_str().map(|text| html::line(text, most)).unwrap_or_default()
}

fn link(value: &Value) -> Option<String> {
    let url = Url::parse(value.as_str()?).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| url.into())
}

fn named(name: &str, color: &str, kind: EmbedKind) -> Draft {
    let mut draft = Draft::default();
    (draft.embed.site, draft.embed.color, draft.embed.kind) = (name.into(), color.into(), kind);
    draft
}

/// What a site gives for when its own answer has nothing: the page is read, with this in front.
pub fn fallback(site: &Site) -> Option<Draft> {
    Some(match site {
        Site::Twitch(provider, id) => {
            let mut draft = named("Twitch", "#9146ff", EmbedKind::Player);
            draft.embed.player = Some(Player { provider: (*provider).into(), id: id.clone() });
            draft
        }
        Site::X(..) => named("X", "#000000", EmbedKind::Post),
        Site::Reddit(_) => named("Reddit", "#ff4500", EmbedKind::Card),
        _ => return None,
    })
}

/// The answer of a site that speaks oEmbed, about one of its pages.
async fn oembed(fetch: &Fetcher, endpoint: &str, about: &str) -> Option<Value> {
    let mut url = Url::parse(endpoint).ok()?;
    url.query_pairs_mut().append_pair("url", about);
    fetch.json(url.as_str(), 512 * 1024).await
}

/// The parts of an oEmbed answer that are a player's.
fn player(name: &str, color: &str, provider: &str, id: &str, answer: &Value) -> Draft {
    let mut draft = named(name, color, EmbedKind::Player);
    draft.embed.title = string(&answer["title"], 256);
    draft.embed.author = string(&answer["author_name"], 128);
    draft.embed.author_url = link(&answer["author_url"]).unwrap_or_default();
    draft.embed.player = Some(Player { provider: provider.into(), id: id.into() });
    draft.image = link(&answer["thumbnail_url"]);
    draft
}

pub async fn resolve(fetch: &Fetcher, url: &Url, site: &Site) -> Option<Draft> {
    match site {
        Site::YouTube(id) => {
            let answer = oembed(fetch, "https://www.youtube.com/oembed?format=json", &format!("https://www.youtube.com/watch?v={id}")).await?;
            let mut draft = player("YouTube", "#ff0000", "youtube", id, &answer);
            draft.image = Some(format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg"));
            Some(draft)
        }
        Site::Vimeo(id) => Some(player("Vimeo", "#1ab7ea", "vimeo", id, &oembed(fetch, "https://vimeo.com/api/oembed.json", url.as_str()).await?)),
        Site::Spotify(id) => Some(player("Spotify", "#1db954", "spotify", id, &oembed(fetch, "https://open.spotify.com/oembed", &format!("https://open.spotify.com/{id}")).await?)),
        Site::SoundCloud(id) => Some(player("SoundCloud", "#ff5500", "soundcloud", id, &oembed(fetch, "https://soundcloud.com/oembed?format=json", &format!("https://soundcloud.com/{id}")).await?)),
        Site::Streamable(id) => Some(player("Streamable", "#0f90fa", "streamable", id, &oembed(fetch, "https://api.streamable.com/oembed.json", &format!("https://streamable.com/{id}")).await?)),
        // No answer without a key: the player is from the address, the rest from the page.
        Site::Twitch(..) => None,
        Site::TikTok => tiktok(&oembed(fetch, "https://www.tiktok.com/oembed", url.as_str()).await?),
        Site::X(user, id) => tweet(&oembed(fetch, "https://publish.twitter.com/oembed?omit_script=1&dnt=true", &format!("https://twitter.com/{user}/status/{id}")).await?, user),
        Site::Bluesky(actor, key) => {
            let mut ask = Url::parse("https://public.api.bsky.app/xrpc/app.bsky.feed.getPostThread?depth=0&parentHeight=0").ok()?;
            ask.query_pairs_mut().append_pair("uri", &format!("at://{actor}/app.bsky.feed.post/{key}"));
            bluesky(&fetch.json(ask.as_str(), 512 * 1024).await?)
        }
        Site::Reddit(id) => reddit(&fetch.json(&format!("https://www.reddit.com/comments/{id}.json?raw_json=1&limit=1"), 2 * 1024 * 1024).await?),
        Site::Mastodon(id) => mastodon(&fetch.json(&format!("{}/api/v1/statuses/{id}", url.origin().ascii_serialization()), 512 * 1024).await?, url.host_str()?),
    }
}

/// When a time like `2026-05-04T12:30:00.000Z` was, in milliseconds.
pub fn time(text: &str) -> Option<i64> {
    let number = |from: usize, to: usize| text.get(from..to)?.parse::<i64>().ok();
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let (hour, minute, second) = (number(11, 13)?, number(14, 16)?, number(17, 19)?);
    if !(1..=12).contains(&month) {
        return None;
    }
    // Days since 1970, counting years from March so that the leap day comes last.
    let year = if month <= 2 { year - 1 } else { year };
    let of_era = year.rem_euclid(400);
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = year.div_euclid(400) * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468;
    let rest = &text[19..];
    let zone = rest.find(['+', '-']).and_then(|at| {
        let ahead = rest.get(at + 1..at + 3)?.parse::<i64>().ok()? * 60 + rest.get(at + 4..at + 6)?.parse::<i64>().ok()?;
        Some(if rest.as_bytes()[at] == b'+' { ahead } else { -ahead })
    });
    Some((days * 86_400 + hour * 3600 + minute * 60 + second - zone.unwrap_or(0) * 60) * 1000)
}

fn tiktok(answer: &Value) -> Option<Draft> {
    let mut draft = named("TikTok", "#fe2c55", EmbedKind::Post);
    draft.embed.description = string(&answer["title"], 1000);
    draft.embed.author = string(&answer["author_name"], 128);
    draft.embed.author_url = link(&answer["author_url"]).unwrap_or_default();
    if let Some((_, handle)) = draft.embed.author_url.split_once("/@") {
        draft.embed.handle = html::line(&format!("@{}", handle.split(['/', '?', '#']).next().unwrap_or("")), 128);
    }
    draft.image = link(&answer["thumbnail_url"]);
    Some(draft)
}

/// X answers with a quote in HTML: its first paragraph is the text.
fn tweet(answer: &Value, user: &str) -> Option<Draft> {
    let quote = answer["html"].as_str()?;
    let from = quote.find("<p")?;
    let paragraph = &quote[from..from + quote[from..].find("</p>")?];
    let text = html::lines(&html::plain(paragraph), 1000);
    if text.is_empty() {
        return None;
    }
    let mut draft = named("X", "#000000", EmbedKind::Post);
    draft.embed.description = text;
    draft.embed.author = string(&answer["author_name"], 128);
    draft.embed.handle = format!("@{user}");
    draft.embed.author_url = link(&answer["author_url"]).unwrap_or_default();
    Some(draft)
}

fn bluesky(answer: &Value) -> Option<Draft> {
    let post = &answer["thread"]["post"];
    let (author, record) = (post["author"].as_object()?, post["record"].as_object()?);
    let embed = &post["embed"];
    let media = if embed["media"].is_object() { &embed["media"] } else { embed };
    let mut draft = named("Bluesky", "#1185fe", EmbedKind::Post);
    draft.embed.description = html::lines(record.get("text").and_then(Value::as_str).unwrap_or(""), 1000);
    let handle = string(author.get("handle").unwrap_or(&Value::Null), 128);
    draft.embed.author = Some(string(author.get("displayName").unwrap_or(&Value::Null), 128)).filter(|name| !name.is_empty()).unwrap_or_else(|| handle.clone());
    if !handle.is_empty() {
        draft.embed.handle = format!("@{handle}");
        draft.embed.author_url = format!("https://bsky.app/profile/{handle}");
    }
    draft.avatar = author.get("avatar").and_then(link);
    draft.image = link(&media["images"][0]["fullsize"]).or_else(|| link(&media["images"][0]["thumb"])).or_else(|| link(&media["external"]["thumb"]));
    draft.embed.published = record.get("createdAt").and_then(Value::as_str).and_then(time);
    draft.embed.sensitive = post["labels"].as_array().is_some_and(|labels| labels.iter().any(|label| matches!(label["val"].as_str(), Some("porn" | "sexual" | "nudity" | "graphic-media" | "gore"))));
    Some(draft)
}

fn mastodon(status: &Value, host: &str) -> Option<Draft> {
    let account = status["account"].as_object()?;
    let content = status["content"].as_str()?;
    let field = |name: &str| account.get(name).unwrap_or(&Value::Null);
    let acct = string(field("acct"), 128);
    let mut draft = named(host, "", EmbedKind::Post);
    draft.embed.title = string(&status["spoiler_text"], 200);
    draft.embed.description = html::lines(&html::plain(content), 1000);
    draft.embed.author = Some(string(field("display_name"), 128)).filter(|name| !name.is_empty()).unwrap_or_else(|| acct.clone());
    if !acct.is_empty() {
        draft.embed.handle = if acct.contains('@') { format!("@{acct}") } else { format!("@{acct}@{host}") };
    }
    draft.embed.author_url = link(field("url")).unwrap_or_default();
    draft.avatar = link(field("avatar_static")).or_else(|| link(field("avatar")));
    let picture = status["media_attachments"].as_array().and_then(|all| all.iter().find(|one| matches!(one["type"].as_str(), Some("image" | "gifv" | "video"))));
    draft.image = picture.and_then(|one| link(if one["type"] == "image" { &one["url"] } else { &one["preview_url"] }));
    draft.embed.published = status["created_at"].as_str().and_then(time);
    draft.embed.sensitive = status["sensitive"] == true || !draft.embed.title.is_empty();
    Some(draft)
}

fn reddit(answer: &Value) -> Option<Draft> {
    let post = &answer[0]["data"]["children"][0]["data"];
    post["title"].as_str()?;
    let name = Some(string(&post["subreddit_name_prefixed"], 64)).filter(|name| !name.is_empty()).unwrap_or_else(|| "Reddit".into());
    let mut draft = named(&name, "#ff4500", EmbedKind::Post);
    draft.embed.title = string(&post["title"], 256);
    draft.embed.description = html::lines(post["selftext"].as_str().unwrap_or(""), 1000);
    let author = string(&post["author"], 64);
    if !author.is_empty() {
        draft.embed.author = format!("u/{author}");
        let mut about = Url::parse("https://www.reddit.com/user/").ok()?;
        about.path_segments_mut().ok()?.pop_if_empty().push(&author);
        draft.embed.author_url = about.into();
    }
    draft.image = link(&post["preview"]["images"][0]["source"]["url"]);
    draft.embed.published = post["created_utc"].as_f64().map(|at| (at * 1000.0) as i64);
    draft.embed.sensitive = post["over_18"] == true;
    Some(draft)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn links_are_known_by_their_address() {
        let of = |text: &str| site(&Url::parse(text).expect("an address"));
        let video = Some(Site::YouTube("dQw4w9WgXcQ".into()));
        for text in ["https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=1", "https://youtu.be/dQw4w9WgXcQ", "https://m.youtube.com/shorts/dQw4w9WgXcQ"] {
            assert_eq!(of(text), video, "{text}");
        }
        assert_eq!(of("https://youtube.com/watch?v=../../x"), None);
        assert_eq!(of("https://vimeo.com/123"), Some(Site::Vimeo("123".into())));
        assert_eq!(of("https://open.spotify.com/intl-de/track/4uLU6hMCjMI75M1A2tKUQC"), Some(Site::Spotify("track/4uLU6hMCjMI75M1A2tKUQC".into())));
        assert_eq!(of("https://soundcloud.com/A/sets/b/"), Some(Site::SoundCloud("a/sets/b".into())));
        assert_eq!(of("https://www.twitch.tv/x/clip/Abc-1"), Some(Site::Twitch("twitch-clip", "Abc-1".into())));
        assert_eq!(of("https://x.com/cat/status/5"), Some(Site::X("cat".into(), "5".into())));
        assert_eq!(of("https://old.reddit.com/r/cats/comments/abc/title"), Some(Site::Reddit("abc".into())));
        assert_eq!(of("https://any.example/@cat/55"), Some(Site::Mastodon("55".into())));
        assert_eq!(of("https://any.example/cat"), None);
    }

    #[test]
    fn answers_become_plain_text() {
        let quote = json!({"author_name": "Cat", "author_url": "javascript:alert(1)", "html": "<blockquote><p lang=\"en\">Meow<br>&amp; <a href=x>purr</a><script>x</script></p>&mdash; Cat</blockquote>"});
        let draft = tweet(&quote, "cat").expect("a post");
        assert_eq!((draft.embed.description.as_str(), draft.embed.author_url.as_str()), ("Meow\n& purr", ""));

        let status = json!({"account": {"acct": "cat", "display_name": ""}, "content": "<p>Hi <b>there</b></p><p>x</p>", "spoiler_text": "food", "created_at": "2026-05-04T12:30:00.000Z",
            "media_attachments": [{"type": "video", "url": "https://a.example/v.mp4", "preview_url": "https://a.example/p.png"}]});
        let draft = mastodon(&status, "a.example").expect("a post");
        assert_eq!((draft.embed.handle.as_str(), draft.embed.sensitive, draft.image.as_deref()), ("@cat@a.example", true, Some("https://a.example/p.png")));
        assert_eq!(draft.embed.description, "Hi there\nx");
        assert!(reddit(&json!([])).is_none() && bluesky(&json!({})).is_none());
    }

    #[test]
    fn times_are_read() {
        assert_eq!(time("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(time("2026-05-04T12:30:00.000Z"), Some(1_777_897_800_000));
        assert_eq!(time("2024-03-01T01:00:00+01:00"), Some(1_709_251_200_000));
        assert_eq!(time("yesterday"), None);
    }
}
