//! Turning what was written on the old server into what is written here. Pure, and careful: anyone could have
//! written anything.
use std::collections::HashMap;

use purrlor_protocol::{MAX_EMOTE_NAME, is_emote_name};
use serde_json::Value;

use super::old::text;

/// How people and emotes are written here.
pub struct Words<'a> {
    /// `@mochi`, or `@luna:other.example`.
    pub name: &'a dyn Fn(&str) -> String,
    /// The hash of a picture that came along.
    pub emote: &'a dyn Fn(&str) -> Option<String>,
}

/// `&lt;` and its like, and tags left out.
fn plain(html: &str) -> String {
    let (mut out, mut inside) = (String::with_capacity(html.len()), false);
    for c in html.chars() {
        match c {
            '<' => inside = true,
            '>' if inside => inside = false,
            c if !inside => out.push(c),
            _ => {}
        }
    }
    unescape(&out)
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&#x27;", "'").replace("&nbsp;", " ").replace("&amp;", "&")
}

/// Every tag with this name: what is in it, and what follows it.
fn tags<'a>(html: &'a str, name: &str) -> Vec<(&'a str, &'a str)> {
    let mut found = Vec::new();
    for (at, _) in html.match_indices('<') {
        let rest = &html[at + 1..];
        if let Some(inside) = rest.strip_prefix(name).filter(|rest| rest.starts_with(char::is_whitespace))
            && let Some(end) = inside.find('>')
        {
            found.push((&inside[..end], &inside[end + 1..]));
        }
    }
    found
}

fn attribute(tag: &str, name: &str) -> Option<String> {
    let mut rest = tag;
    loop {
        let at = rest.find(name)?;
        let (before, after) = (&rest[..at], &rest[at + name.len()..]);
        if (before.is_empty() || before.ends_with(char::is_whitespace)) && let Some(value) = after.trim_start().strip_prefix('=') {
            let value = value.trim_start();
            let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
            return value[1..].split(quote).next().map(unescape);
        }
        rest = after;
    }
}

/// A name an emote can have here.
pub fn emote_name(name: &str) -> String {
    let mut fine: String = name.trim_matches(':').chars().map(|c| if c.is_ascii_alphanumeric() || "_+-".contains(c) { c } else { '_' }).take(MAX_EMOTE_NAME).collect();
    if fine.is_empty() {
        fine.push('_');
    }
    debug_assert!(is_emote_name(&fine));
    fine
}

/// The emotes in this text: how each is written in it, and its picture.
pub fn emotes(html: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for (tag, _) in tags(html, "img") {
        if !tag.contains("data-mx-emoticon") {
            continue;
        }
        let said = attribute(tag, "alt").or_else(|| attribute(tag, "title"));
        if let (Some(said), Some(src)) = (said.filter(|said| !said.is_empty()), attribute(tag, "src").filter(|src| src.starts_with("mxc://"))) {
            found.push((said, src));
        }
    }
    found
}

/// The people this names, as it writes them and who they are, in order.
fn people(html: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for (tag, rest) in tags(html, "a") {
        let who = attribute(tag, "href").and_then(|to| to.strip_prefix("https://matrix.to/#/").map(|who| who.replace("%40", "@").replace("%3A", ":").replace("%3a", ":")));
        if let Some(who) = who.filter(|who| who.starts_with('@') && who.contains(':') && !who.contains(['/', '?']))
            && let Some(end) = rest.find("</a>")
        {
            found.push((plain(&rest[..end]), who));
        }
    }
    found
}

/// What a message says, the way it is written here.
pub fn said(content: &Value, words: &Words) -> String {
    let body = text(content, &["body"]);
    // Older apps put what is answered on top.
    let answers = content["m.relates_to"]["m.in_reply_to"].is_object();
    let body = if answers && body.starts_with("> <@") { body.split_once("\n\n").map_or("", |(_, said)| said) } else { body };
    let html = text(content, &["formatted_body"]);
    let mut people = people(html);
    let emotes: HashMap<String, String> = emotes(html).into_iter().filter_map(|(said, src)| Some((format!("<:{}:{}>", emote_name(&said), (words.emote)(&src)?), said))).map(|(new, said)| (said, new)).collect();
    let everyone = content["m.mentions"]["room"] == true;
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    let word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | '-' | ':');
    while let Some(c) = rest.chars().next() {
        let before = out.chars().next_back().is_none_or(|c| !(c.is_alphanumeric() || matches!(c, '_' | '.' | '-')));
        // Some apps leave the @ out of the link.
        let at = rest.strip_prefix('@').unwrap_or(rest);
        let person = people.iter().position(|(said, _)| !said.is_empty() && (rest.starts_with(said.as_str()) || at.starts_with(said.as_str()))).filter(|_| before);
        if let Some(which) = person {
            let (said, who) = people.remove(which);
            out.push_str(&(words.name)(&who));
            rest = rest.strip_prefix(said.as_str()).unwrap_or_else(|| &at[said.len()..]);
            // A display name can end where a name would go on.
            if rest.starts_with(word) && !rest.starts_with(['.', ':', '-']) {
                out.push(' ');
            }
            continue;
        }
        if c == ':' && let Some((said, new)) = emotes.iter().find(|(said, _)| rest.starts_with(said.as_str())) {
            out.push_str(new);
            rest = &rest[said.len()..];
            continue;
        }
        if everyone && c == '@' && let Some(length) = ["@everynyan", "@room"].iter().find(|said| rest.starts_with(**said)).map(|said| said.len()) {
            out.push_str("@everyone");
            rest = &rest[length..];
            continue;
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    // A database can't hold these.
    out.replace('\0', "")
}

/// At most so many characters in each part, cut at the end of a line if there is one near.
pub fn parts(text: &str, most: usize) -> Vec<String> {
    let (mut parts, mut rest) = (Vec::new(), text);
    while let Some((end, _)) = rest.char_indices().nth(most) {
        let at = rest[..end].rfind('\n').filter(|at| *at > end / 2).unwrap_or(end);
        parts.push(rest[..at].to_owned());
        rest = rest[at..].trim_start_matches('\n');
    }
    parts.push(rest.to_owned());
    parts
}

pub fn cut(text: &str, most: usize) -> String {
    text.replace('\0', "").trim().chars().take(most).collect()
}

/// A name someone can sign in with here. Most stay as they are.
pub fn name(old: &str) -> String {
    let fine: String = old.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '_' }).collect();
    let mut fine: String = fine.trim_start_matches(['.', '_', '-']).chars().take(32).collect();
    while fine.len() < 2 {
        fine.push('0');
    }
    fine
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use serde_json::json;

    use super::*;

    fn say(content: Value) -> String {
        let words = Words { name: &|who| who.trim_end_matches(":purr.example").to_owned(), emote: &|src| src.ends_with("wave").then(|| "ab12".into()) };
        said(&content, &words)
    }

    #[test]
    fn people_and_emotes_are_written_as_here() {
        let link = |who: &str, said: &str| format!("<a href=\"https://matrix.to/#/{who}\">{said}</a>");
        let html = format!("{} and {}: <img data-mx-emoticon src=\"mxc://purr.example/wave\" alt=\":Wave-Hi:\" title=\":Wave-Hi:\" height=\"32\" /> &amp; more", link("@mochi:purr.example", "@Mochi &lt;3"), link("@mochi:other.example", "@Mochi &lt;3"));
        let content = json!({ "body": "@Mochi <3 and @Mochi <3: :Wave-Hi: & more :nope: @room", "formatted_body": html, "m.mentions": { "room": true } });
        assert_eq!(say(content), "@mochi and @mochi:other.example: <:Wave-Hi:ab12> & more :nope: @everyone");
        // One that didn't come along stays as it was written.
        assert_eq!(say(json!({ "body": ":hm:", "formatted_body": "<img data-mx-emoticon src='mxc://purr.example/hm' alt=':hm:'>" })), ":hm:");
        assert_eq!(say(json!({ "body": "mail@Mo", "formatted_body": link("@mo:purr.example", "@Mo") })), "mail@Mo");
        assert_eq!(say(json!({ "body": "@Mox", "formatted_body": link("@mo:purr.example", "@Mo") })), "@mo x");
        assert_eq!(say(json!({ "body": "Mo: hi, @Mo", "formatted_body": format!("{0}: hi, @{0}", link("@mo:purr.example", "Mo")) })), "@mo: hi, @mo");
        assert_eq!(say(json!({ "body": "@room" })), "@room", "it wasn't meant for everyone");
    }

    #[test]
    fn what_was_answered_is_left_out() {
        let relates = json!({ "m.in_reply_to": { "event_id": "$a" } });
        assert_eq!(say(json!({ "body": "> <@a:b> hm\n> more\n\nyes", "m.relates_to": relates })), "yes");
        assert_eq!(say(json!({ "body": "> a quote\n\nyes", "m.relates_to": relates })), "> a quote\n\nyes");
    }

    #[test]
    fn odd_things_do_no_harm() {
        for html in ["<", "<a", "<a href", "<a href=", "<a href=\"", "<a href=\"https://matrix.to/#/@a:b", "<a href=\"https://matrix.to/#/@a:b\">x", "<img data-mx-emoticon alt=é src=é>", "<img data-mx-emoticon alt=\"é\" src=\"mxc://é\">", "<a href=\"https://matrix.to/#/@:\"></a>"] {
            assert_eq!(say(json!({ "body": "é:é:@", "formatted_body": html })), "é:é:@", "{html}");
        }
        assert_eq!(say(json!({ "body": 5 })), "");
        assert_eq!(say(json!({ "body": "a\0b" })), "ab");
    }

    #[test]
    fn long_texts_are_cut_and_names_fit() {
        assert_eq!(parts("short", 8), ["short"]);
        assert_eq!(parts("", 8), [""]);
        assert_eq!(parts("12345678", 8), ["12345678"]);
        assert_eq!(parts("éééé\nééééé", 8), ["éééé", "ééééé"]);
        assert_eq!(parts("0123456789", 4), ["0123", "4567", "89"]);
        for (old, new) in [("mochi", "mochi"), ("Mochi=Cat/1", "mochi_cat_1"), ("_x", "x0"), ("a.b-c", "a.b-c"), ("+", "00")] {
            assert_eq!(name(old), new);
        }
        assert_eq!(emote_name(":Wave-Hi+1:"), "Wave-Hi+1");
        assert_eq!(emote_name("é"), "_");
    }
}
