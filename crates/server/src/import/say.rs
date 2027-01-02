//! Turning what was written on the old server into what is written here. Pure, and careful: anyone could have
//! written anything.
use std::collections::HashMap;

use purrlor_protocol::{is_emote_name, text::{self as new, Block, Span}, MAX_EMOTE_NAME};
use serde_json::Value;

use super::old::text;

/// How people and emotes are written here.
pub struct Words<'a> {
    /// `@mochi`, or `@luna:other.example`.
    pub name: &'a dyn Fn(&str) -> String,
    /// The hash of a picture that came along.
    pub emote: &'a dyn Fn(&str) -> Option<String>,
    /// What `:name:` is in this Space, when a message doesn't say so itself: a webhook's, or one from another Matrix app.
    pub own: &'a HashMap<String, String>,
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

/// A piece of a text as the old app read it: no marks within marks, nothing over the end of a line, and `\` was only a `\`.
#[derive(Debug, Clone)]
enum Piece<'a> {
    Plain(&'a str),
    /// A person or an emote, written as here.
    Named(String),
    Marked(&'static str, Vec<Piece<'a>>),
    Code(&'a str),
    Fence(&'a str, &'a str),
    Link(&'a str, &'a str),
    Address(&'a str),
}

/// What stands for a name at the start of this text, which may be in the middle of a word, and how much of it that is.
type Names<'a> = dyn FnMut(&str, Option<char>) -> Option<(String, usize)> + 'a;

const MARKS: [&str; 5] = ["**", "~~", "||", "*", "_"];

fn in_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// A piece with a mark at the start of this, and its length.
fn marked(rest: &str, before: Option<char>) -> Option<(Piece<'_>, usize)> {
    if let Some(inside) = rest.strip_prefix("```") && let Some(end) = inside.find("```") {
        let code = &inside[..end];
        let language = &code[..code.bytes().take_while(|byte| byte.is_ascii_alphanumeric() || *byte == b'_').count()];
        let told = code[language.len()..].strip_prefix('\n').unwrap_or(&code[language.len()..]);
        // Code of one word was taken for the name of a language, and nothing was shown.
        let piece = if told.is_empty() { Piece::Fence("", language) } else { Piece::Fence(language, told) };
        return Some((piece, end + 6));
    }
    if let Some(inside) = rest.strip_prefix('`') {
        let end = inside.find(['`', '\n']).filter(|end| *end > 0 && inside[*end..].starts_with('`'))?;
        return Some((Piece::Code(&inside[..end]), end + 2));
    }
    if let Some(inside) = rest.strip_prefix('[') {
        let end = inside.find([']', '\n']).filter(|end| *end > 0)?;
        let to = inside[end..].strip_prefix("](")?;
        let length = to.find(|c: char| c.is_whitespace() || "()<>\"".contains(c)).filter(|length| to[*length..].starts_with(')'))?;
        let to = &to[..length];
        let after = to.strip_prefix("https://").or(to.strip_prefix("http://"))?;
        return (!after.is_empty()).then(|| (Piece::Link(&inside[..end], to), 1 + end + 2 + length + 1));
    }
    if rest.starts_with('h') && !before.is_some_and(in_word) {
        let after = rest.strip_prefix("https://").or(rest.strip_prefix("http://"))?;
        let all = &rest[..rest.find(|c: char| c.is_whitespace() || "<>\"".contains(c)).unwrap_or(rest.len())];
        let address = all.trim_end_matches(['.', ',', '!', '?', ';', ':', '\'', ')', ']']);
        return (address.len() > rest.len() - after.len() + 1).then_some((Piece::Address(address), address.len()));
    }
    MARKS.into_iter().find_map(|mark| {
        let inside = rest.strip_prefix(mark)?;
        let end = inside.find([mark.chars().next()?, '\n']).filter(|end| inside[*end..].starts_with(mark))?;
        let (said, after) = (&inside[..end], inside[end + mark.len()..].chars().next());
        // The old app made `a_b_c` slanted in the middle and lost its `_`. Nobody meant that.
        let name = mark == "_" && (before.is_some_and(char::is_alphanumeric) || after.is_some_and(char::is_alphanumeric));
        (!said.is_empty() && said.trim() == said && !name).then(|| (Piece::Marked(mark, vec![Piece::Plain(said)]), end + 2 * mark.len()))
    })
}

fn pieces<'a>(text: &'a str, marks: bool, names: &mut Names) -> Vec<Piece<'a>> {
    let (mut found, mut at, mut from) = (Vec::new(), 0, 0);
    while let Some(c) = text[at..].chars().next() {
        let (rest, before) = (&text[at..], text[..at].chars().next_back());
        let piece = names(rest, before).map(|(name, length)| (Piece::Named(name), length)).or_else(|| if marks { marked(rest, before) } else { None });
        let Some((piece, length)) = piece else {
            at += c.len_utf8();
            continue;
        };
        if from < at {
            found.push(Piece::Plain(&text[from..at]));
        }
        found.push(match piece {
            Piece::Marked(mark, _) => Piece::Marked(mark, pieces(&text[at + mark.len()..at + length - mark.len()], false, names)),
            piece => piece,
        });
        at += length;
        from = at;
    }
    if from < text.len() {
        found.push(Piece::Plain(&text[from..]));
    }
    found
}

/// Plain text with a `\` before each mark that could be taken for one. `before` is what it stands behind.
fn escaped(text: &str, before: Option<char>) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        // A line across, and the point of a list: those are for the app to show.
        let bare: String = line.split_whitespace().collect();
        if bare.len() > 2 && ["-", "*", "_"].iter().any(|mark| bare.trim_matches(|c| mark.starts_with(c)).is_empty()) {
            out.push_str(line);
            continue;
        }
        for (at, c) in line.char_indices() {
            let after = line[at + c.len_utf8()..].chars().next();
            let alone = c != '\\' && c != '`' && line[..at].chars().next_back().or(before.filter(|_| out.is_empty())).is_none_or(char::is_whitespace) && after.is_some_and(char::is_whitespace);
            if "\\*_~|`[".contains(c) && !alone && !(c == '\\' && after.is_some_and(|c| !c.is_ascii_punctuation())) {
                out.push('\\');
            }
            out.push(c);
        }
    }
    out
}

fn written(pieces: &[Piece], careful: bool) -> String {
    let plain = |text: &str, before: &str| if careful { escaped(text, before.chars().next_back()) } else { text.to_owned() };
    let mut out = String::new();
    let mut after_fence = false;
    for piece in pieces {
        if std::mem::take(&mut after_fence) {
            match piece {
                Piece::Plain(text) if text.trim_start_matches([' ', '\t']).starts_with('\n') => {
                    let more = plain(text.trim_start_matches([' ', '\t']), &out);
                    out.push_str(&more);
                    continue;
                }
                _ => out.push('\n'),
            }
        }
        match piece {
            Piece::Plain(text) => {
                let more = plain(text, &out);
                out.push_str(&more);
            }
            Piece::Named(name) => out.push_str(name),
            Piece::Address(to) => out.push_str(to),
            Piece::Code(code) => out.extend(["`", code, "`"]),
            Piece::Marked(mark, inside) => out.extend([mark, written(inside, careful).as_str(), mark]),
            Piece::Link(name, to) => {
                // An address in brackets can't end like a sentence here.
                let mut to = (*to).to_owned();
                if let Some(last) = to.pop() {
                    if ".,;:!?'*_~]".contains(last) {
                        to.push_str(&format!("%{:02X}", u32::from(last)));
                    } else {
                        to.push(last);
                    }
                }
                out.extend(["[", &plain(name, "["), "](", &to, ")"]);
            }
            // Here it has lines of its own.
            Piece::Fence(language, code) => {
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
                out.extend(["```", language, "\n", code.strip_suffix('\n').unwrap_or(code), "\n```"]);
                after_fence = true;
            }
        }
    }
    out
}

/// What a text looks like, in one string: the marks are `\u{1}`, which one it is, what is in it, and `\u{2}`.
fn then(pieces: &[Piece], to: &mut String) {
    for piece in pieces {
        let (mark, inside) = match piece {
            Piece::Plain(text) | Piece::Address(text) => {
                to.push_str(text);
                continue;
            }
            Piece::Named(name) => {
                to.push_str(name);
                continue;
            }
            Piece::Fence(..) => continue,
            Piece::Marked(mark, inside) => (if *mark == "_" { "*" } else { mark }, inside.clone()),
            Piece::Code(code) => ("`", vec![Piece::Plain(code)]),
            Piece::Link(name, _) => ("[", vec![Piece::Plain(name)]),
        };
        to.extend(["\u{1}", mark]);
        then(&inside, to);
        to.push('\u{2}');
    }
}

fn now(spans: &[Span], to: &mut String) {
    for span in spans {
        let (mark, inside) = match span {
            Span::Text(text) => {
                to.push_str(text);
                continue;
            }
            Span::Break => continue,
            Span::Emote { name, hash } => {
                to.extend(["<:", name, ":", hash, ">"]);
                continue;
            }
            Span::Link { to: address, text, embed } if text[..] == [Span::Text(address.clone())] => {
                to.extend(if *embed { ["", address, ""] } else { ["<", address, ">"] });
                continue;
            }
            Span::Bold(inside) => ("**", inside.clone()),
            Span::Italic(inside) => ("*", inside.clone()),
            Span::Strike(inside) => ("~~", inside.clone()),
            Span::Spoiler(inside) => ("||", inside.clone()),
            Span::Link { text, .. } => ("[", text.clone()),
            Span::Code(code) => ("`", vec![Span::Text(code.clone())]),
        };
        to.extend(["\u{1}", mark]);
        now(&inside, to);
        to.push('\u{2}');
    }
}

/// Whether this is shown here as the old app showed it. What a line begins with (a list, a quote, a heading) and code with
/// lines of its own are left out of it: those are written here as they were there.
fn looks_the_same(pieces: &[Piece], written: &str) -> bool {
    let (mut old, mut here) = (String::new(), String::new());
    then(pieces, &mut old);
    for part in written.split("```").step_by(2) {
        // Something that can't be seen before every line, so that none of them begins a block.
        for block in new::parse(&format!("\u{200b}{}", part.replace('\n', "\n\u{200b}"))) {
            if let Block::Text(spans) = block {
                now(&spans, &mut here);
            }
        }
    }
    let bare = |text: &str| text.replace(['\u{200b}', '\n', '\r'], "");
    bare(&old) == bare(&here)
}

/// What a message says, the way it is written here.
pub fn said(content: &Value, words: &Words) -> String {
    let body = text(content, &["body"]);
    // Older apps put what is answered on top.
    let answers = content["m.relates_to"]["m.in_reply_to"].is_object();
    let body = if answers && body.starts_with("> <@") { body.split_once("\n\n").map_or("", |(_, said)| said) } else { body };
    let html = text(content, &["formatted_body"]);
    let bare = if body.is_empty() && !html.is_empty() { plain(&html.replace("<br", "\n<br").replace("</p>", "\n")) } else { String::new() };
    let body = if bare.is_empty() { body } else { bare.trim() };
    let people = people(html);
    let mut used = vec![false; people.len()];
    let mut emotes_in: HashMap<String, String> = HashMap::new();
    for (said, src) in emotes(html) {
        if let Some(hash) = (words.emote)(&src) {
            emotes_in.entry(format!(":{}:", said.trim_matches(':').trim())).or_insert_with(|| format!("<:{}:{hash}>", emote_name(&said)));
        }
    }
    let everyone = content["m.mentions"]["room"] == true;
    let starts = |rest: &str, said: &str| rest.get(..said.len()).is_some_and(|there| there.eq_ignore_ascii_case(said));
    // Where a word ends: `@roomy` and `@room:purr.example` are people.
    let ends = |rest: &str| !rest.starts_with(in_word) && !rest.strip_prefix(':').is_some_and(|rest| rest.starts_with(char::is_alphanumeric));
    let mut names = |rest: &str, before: Option<char>| {
        if let Some(inside) = rest.strip_prefix(':') {
            let code = &rest[..inside.find(':')? + 2];
            return emotes_in.get(code).or_else(|| words.own.get(code)).map(|new| (new.clone(), code.len()));
        }
        if before.is_some_and(|c| in_word(c) || matches!(c, '.' | '-')) {
            return None;
        }
        // Some apps leave the @ out of the link.
        let at = rest.strip_prefix('@').unwrap_or(rest);
        let is = |said: &str| !said.is_empty() && (rest.starts_with(said) || at.starts_with(said));
        // Each link once and in order, since two people can have one name. Said again without one, it is who it was.
        let which = people.iter().zip(&used).position(|((said, _), used)| !used && is(said)).or_else(|| if rest.starts_with('@') { people.iter().position(|(said, _)| is(said)) } else { None });
        if let Some(which) = which {
            used[which] = true;
            let (said, who) = &people[which];
            let length = if rest.starts_with(said.as_str()) { said.len() } else { rest.len() - at.len() + said.len() };
            // A display name can end where a name would go on.
            let glued = rest[length..].starts_with(in_word);
            return Some(((words.name)(who) + if glued { " " } else { "" }, length));
        }
        if !rest.starts_with('@') {
            return None;
        }
        // A role could be called by the name for more of them, and is by its own here.
        let roles = [("@moderators", "@Moderator"), ("@admins", "@Admin")];
        let all = ["@everynyan", "@everyone", "@room"].into_iter().filter(|_| everyone).map(|said| (said, "@everyone"));
        all.chain(roles).find(|(said, _)| starts(rest, said) && ends(&rest[said.len()..])).map(|(said, new)| (new.to_owned(), said.len()))
    };
    let pieces = pieces(body, true, &mut names);
    let out = written(&pieces, false);
    let out = if looks_the_same(&pieces, &out) { out } else {
        Some(written(&pieces, true)).filter(|careful| looks_the_same(&pieces, careful)).unwrap_or(out)
    };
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
        let own = HashMap::from([(":paw:".to_owned(), "<:paw:cd34>".to_owned()), (":owl:".to_owned(), format!("<:owl:{}>", "ab".repeat(32)))]);
        let words = Words { own: &own, name: &|who| who.trim_end_matches(":purr.example").to_owned(), emote: &|src| src.ends_with("wave").then(|| "ab12".into()) };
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
    fn what_is_written_looks_as_it_did() {
        for same in [
            "**bold**, *slanted*, _too_, ~~gone~~, ||hidden||, `code`, [a link](https://cats.example/a) and https://cats.example/x_y_z.",
            "# Cats\n\n1. one\n2. two\n\n---\n***\n- a\n* b\n+ c\n> quoted\n\n## More ##", "snake_case_name and 2 * 3 * 4", "```js\nlet a = '*';\n```", "```\na\n```\nafter", "<https://cats.example>",
            "| a | b |\n|---|---|\n| 1 | 2 |", "a\\b C:\\cats", "no *end", "@mochi: hi", "1 < 2 > 1 & 3",
        ] {
            assert_eq!(say(json!({ "body": same })), same);
        }
        for (old, here) in [
            // There was no `\`, and no `__`.
            ("¯\\_(ツ)_/¯", "¯\\\\_(ツ)_/¯"), ("a ¯\\_(ツ)_/¯ __init__ b", "a ¯\\\\_(ツ)_/¯ \\__init_\\_ b"), ("\\_ :owl:", "\\\\\\_ <:owl:HASH>"), ("__init__", "\\__init_\\_"), ("\\*cats\\*", "\\\\*cats\\\\*"),
            // Nothing went over the end of a line, and nothing was in anything else.
            ("*a\nb* c", "\\*a\nb\\* c"), ("**a *b* c**", "\\*\\*a *b* c\\*\\*"), ("**a `b` c**", "**a \\`b\\` c**"),
            // Code could begin anywhere.
            ("see ```rust\nfn a() {}``` there", "see \n```rust\nfn a() {}\n```\n there"), ("```hello```", "```\nhello\n```"), ("```a b```\nc", "```a\n b\n```\nc"),
            ("[cats](https://cats.example/a.)", "[cats](https://cats.example/a%2E)"),
        ] {
            assert_eq!(say(json!({ "body": old })), here.replace("HASH", &"ab".repeat(32)));
        }
    }

    #[test]
    fn names_are_found_as_they_were() {
        let all = |body: &str| say(json!({ "body": body, "m.mentions": { "room": true } }));
        assert_eq!(all("@Everynyan, @everyone! @roomy @room:b.example me@room"), "@everyone, @everyone! @roomy @room:b.example me@room");
        assert_eq!(all("@Moderators and @admins, @Admin, not @adminsonly"), "@Moderator and @Admin, @Admin, not @adminsonly");
        assert_eq!(all(":paw: in `:paw:` and `@room`, ||@room||"), "<:paw:cd34> in `:paw:` and `@room`, ||@everyone||", "code stays what it is");
        let link = "<a href=\"https://matrix.to/#/@mo:purr.example\">@Mo Cat</a>";
        assert_eq!(say(json!({ "body": "@Mo Cat and @Mo Cat, Mo Cat", "formatted_body": link })), "@mo and @mo, Mo Cat");
        assert_eq!(say(json!({ "body": "", "formatted_body": "<p>Hi <b>you</b></p><p>two<br/>three</p>" })), "Hi you\ntwo\nthree");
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
