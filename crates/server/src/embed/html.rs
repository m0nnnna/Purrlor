//! What a page says about itself in its head: OpenGraph, the Twitter card, and the plain title, description
//! and theme colour. Pages are strangers' text, so this is a small forgiving reader that only ever gives
//! plain strings.
use std::collections::HashMap;

/// The character a name or number after `&` stands for.
fn entity(name: &str) -> Option<char> {
    if let Some(number) = name.strip_prefix('#') {
        let code = match number.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => number.parse().ok()?,
        };
        return char::from_u32(code).filter(|&letter| letter != '\0');
    }
    Some(match name {
        "amp" => '&', "lt" => '<', "gt" => '>', "quot" => '"', "apos" => '\'', "nbsp" => ' ', "mdash" => '—', "ndash" => '–',
        "hellip" => '…', "lsquo" => '‘', "rsquo" => '’', "ldquo" => '“', "rdquo" => '”', "middot" => '·', "bull" => '•',
        "copy" => '©', "reg" => '®', "trade" => '™',
        _ => return None,
    })
}

pub fn decode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest.bytes().take(12).position(|byte| byte == b';');
        match end.and_then(|end| entity(&rest[1..end]).map(|letter| (letter, end))) {
            Some((letter, end)) => {
                out.push(letter);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out + rest
}

/// Characters that show nothing themselves, or turn around how what follows them is read.
fn trick(letter: char) -> bool {
    matches!(letter, '\u{200b}' | '\u{2060}' | '\u{feff}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// One line of at most `most` characters, with control characters and runs of space gone.
pub fn line(text: &str, most: usize) -> String {
    let text = text.replace(trick, "");
    let words: Vec<&str> = text.split(|letter: char| letter.is_whitespace() || letter.is_control()).filter(|word| !word.is_empty()).collect();
    words.join(" ").chars().take(most).collect()
}

/// Text of several lines: line breaks stay, at most one empty line in a row.
pub fn lines(text: &str, most: usize) -> String {
    let mut out: Vec<String> = Vec::new();
    for each in text.split('\n') {
        let each = line(each, most);
        if !each.is_empty() || out.last().is_some_and(|last| !last.is_empty()) {
            out.push(each);
        }
    }
    out.join("\n").trim().chars().take(most).collect()
}

struct Tag<'a> {
    name: String,
    attributes: &'a str,
}

/// The tag that begins at `<`, and how long it is. Quoted values may hold a `>`.
fn tag(text: &str) -> Option<(Tag<'_>, usize)> {
    let inside = text.strip_prefix('<')?;
    let (slash, inside) = match inside.strip_prefix('/') {
        Some(rest) => ("/", rest),
        None => ("", inside),
    };
    let name = inside.find(|letter: char| !letter.is_ascii_alphanumeric()).unwrap_or(inside.len());
    if name == 0 {
        return None;
    }
    let (mut quote, mut before) = (None, b' ');
    // No tag worth reading is longer than this, and a page full of unfinished ones must not take long.
    for (at, byte) in inside.bytes().enumerate().skip(name).take(4096) {
        match quote {
            Some(open) if byte == open => quote = None,
            Some(_) => continue,
            // A quote opens a value only right after `=`.
            None if (byte == b'"' || byte == b'\'') && before == b'=' => quote = Some(byte),
            None if byte == b'>' => {
                let found = Tag { name: format!("{slash}{}", inside[..name].to_ascii_lowercase()), attributes: &inside[name..at] };
                return Some((found, 1 + slash.len() + at + 1));
            }
            None => {}
        }
        if !byte.is_ascii_whitespace() {
            before = byte;
        }
    }
    None
}

fn attributes(text: &str) -> HashMap<String, String> {
    let mut found = HashMap::new();
    let mut rest = text;
    loop {
        rest = rest.trim_start_matches(|letter: char| letter.is_whitespace() || letter == '/');
        let end = rest.find(|letter: char| letter.is_whitespace() || matches!(letter, '=' | '/')).unwrap_or(rest.len());
        if end == 0 {
            let Some(next) = rest.chars().next() else { return found };
            rest = &rest[next.len_utf8()..];
            continue;
        }
        let name = rest[..end].to_ascii_lowercase();
        rest = rest[end..].trim_start();
        let mut value = "";
        if let Some(after) = rest.strip_prefix('=') {
            let after = after.trim_start();
            match after.chars().next() {
                Some(quote @ ('"' | '\'')) => {
                    let end = after[1..].find(quote).unwrap_or(after.len() - 1);
                    value = &after[1..=end];
                    rest = after.get(end + 2..).unwrap_or("");
                }
                _ => {
                    let end = after.find(char::is_whitespace).unwrap_or(after.len());
                    value = &after[..end];
                    rest = &after[end..];
                }
            }
        }
        found.entry(name).or_insert_with(|| decode(value));
    }
}

/// Text from HTML: tags gone, `<br>` and the end of a paragraph as line breaks, entities decoded.
pub fn plain(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        match tag(rest) {
            Some((found, length)) => {
                rest = &rest[length..];
                if matches!(found.name.as_str(), "br" | "/p") {
                    out.push('\n');
                }
                if matches!(found.name.as_str(), "script" | "style") {
                    rest = &rest[rest.find("</").unwrap_or(rest.len())..];
                }
            }
            None => {
                out.push('<');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    decode(&out)
}

/// A page's bytes as text, in the character set its answer or its `<meta>` names, else UTF-8.
pub fn text(body: &[u8], charset: Option<&str>) -> String {
    let declared = || {
        let head = String::from_utf8_lossy(&body[..body.len().min(2048)]).to_ascii_lowercase();
        let after = &head[head.find("charset=")? + 8..];
        Some(after.trim_start_matches(['"', '\'']).split(|letter: char| !(letter.is_ascii_alphanumeric() || letter == '-' || letter == '_')).next()?.to_owned())
    };
    let label = charset.map(str::to_owned).or_else(declared).unwrap_or_default();
    encoding_rs::Encoding::for_label(label.as_bytes()).unwrap_or(encoding_rs::UTF_8).decode(body).0.into_owned()
}

#[derive(Debug, Default, PartialEq)]
pub struct Meta {
    pub title: String,
    pub description: String,
    pub site: String,
    pub image: Option<String>,
    pub video: Option<String>,
    pub video_type: String,
    pub color: String,
    pub adult: bool,
}

pub fn read(html: &str) -> Meta {
    // Only the head matters. A page without an end of head gets its first part.
    let mut end = html.len().min(300_000);
    while !html.is_char_boundary(end) {
        end -= 1;
    }
    let mut meta: HashMap<String, String> = HashMap::new();
    let mut title = None;
    let mut rest = &html[..end];
    while let Some(at) = rest.find('<') {
        rest = &rest[at..];
        if let Some(comment) = rest.strip_prefix("<!--") {
            rest = &comment[comment.find("-->").map_or(comment.len(), |end| end + 3)..];
            continue;
        }
        let Some((found, length)) = tag(rest) else {
            rest = &rest[1..];
            continue;
        };
        rest = &rest[length..];
        match found.name.as_str() {
            "/head" | "body" => break,
            "meta" => {
                let mut all = attributes(found.attributes);
                let key = all.remove("property").or_else(|| all.remove("name")).or_else(|| all.remove("itemprop"));
                if let (Some(key), Some(content)) = (key, all.remove("content")) {
                    // The first of each wins: the first picture is the page's main one.
                    meta.entry(key.to_ascii_lowercase()).or_insert(content);
                }
            }
            // What is inside these isn't markup.
            name @ ("title" | "script" | "style" | "noscript") => {
                let close = format!("</{name}");
                let until = rest.as_bytes().windows(close.len()).position(|part| part.eq_ignore_ascii_case(close.as_bytes())).unwrap_or(rest.len());
                if name == "title" && title.is_none() {
                    title = Some(decode(&rest[..until]));
                }
                rest = &rest[until..];
            }
            _ => {}
        }
    }
    let get = |keys: &[&str]| keys.iter().filter_map(|key| meta.get(*key)).find(|value| !value.trim().is_empty()).cloned();
    let color = get(&["theme-color"]).unwrap_or_default().trim().to_ascii_lowercase();
    let adult = get(&["og:restrictions:age"]).is_some_and(|age| age.trim().trim_end_matches('+').parse::<u32>().is_ok_and(|age| age >= 18));
    let rating = get(&["rating"]).unwrap_or_default().to_ascii_lowercase();
    Meta {
        title: line(&get(&["og:title", "twitter:title"]).or(title).unwrap_or_default(), 256),
        description: line(&get(&["og:description", "twitter:description", "description"]).unwrap_or_default(), 1000),
        site: line(&get(&["og:site_name", "application-name"]).unwrap_or_default(), 64),
        image: get(&["og:image:secure_url", "og:image", "og:image:url", "twitter:image", "twitter:image:src"]),
        video: get(&["og:video:secure_url", "og:video", "og:video:url"]),
        video_type: get(&["og:video:type"]).unwrap_or_default(),
        color: if color.len() == 7 && color.starts_with('#') && color[1..].bytes().all(|byte| byte.is_ascii_hexdigit()) { color } else { String::new() },
        adult: adult || ["adult", "mature", "rta-5042"].iter().any(|word| rating.contains(word)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_head_is_read() {
        let page = "<!doctype html><html><head><!-- <meta property='og:title' content='no'> --><script>\"<meta name=description content=no>\"</script>\
            <title>Plain &amp; simple</title><META PROPERTY=\"og:image\" CONTENT='/a.png'><meta property=og:image content=/b.png>\
            <meta name=\"description\" content=\"About &quot;cats&quot; &#x1F408; > dogs\"><meta name=theme-color content=#AbC123>\
            <meta name=rating content=adult></head><body><meta property=og:title content=no></body>";
        let meta = read(page);
        assert_eq!(meta.title, "Plain & simple");
        assert_eq!(meta.description, "About \"cats\" 🐈 > dogs");
        assert_eq!((meta.image.as_deref(), meta.color.as_str(), meta.adult), (Some("/a.png"), "#abc123", true));
        assert_eq!(plain("<p>a<br/>b <a href=x>c</a></p><script>bad()</script>d &lt;i&gt;"), "a\nb c\nd <i>");
        assert_eq!(lines("a \n\n\n\n b\n", 100), "a\n\nb");
    }

    #[test]
    fn nothing_breaks_it() {
        let pieces = ["<", "<meta", " content=", "\"", "'", ">", "</", "&", "&#99999999;", "é", "<title>", "<!--", "=", "/", " "];
        for one in pieces {
            for two in pieces {
                for three in pieces {
                    let page = format!("{one}{two}{three}é{one}");
                    read(&page);
                    plain(&page);
                    decode(&page);
                }
            }
        }
        let long = "<".repeat(200_000);
        let start = std::time::Instant::now();
        read(&long);
        read(&"<a x=\"".repeat(30_000));
        // Reading it again and again would take minutes.
        assert!(start.elapsed().as_secs() < 30, "{:?}", start.elapsed());
    }

    #[test]
    fn other_character_sets() {
        assert_eq!(text(b"<meta charset=iso-8859-1>caf\xe9", None), "<meta charset=iso-8859-1>café");
        assert_eq!(text(b"caf\xc3\xa9", Some("nonsense")), "café");
    }
}
