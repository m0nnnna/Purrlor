//! What a message's text means: a small part of Markdown, the same in every app. There is no HTML in it, so
//! nothing someone writes can be more than text on a page.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Text(Vec<Span>),
    Quote(Vec<Span>),
    List(Vec<Vec<Span>>),
    Code { language: String, text: String },
    /// The rest is in posts and comments only. How large it is, from 1 to 6.
    Heading(u8, Vec<Span>),
    /// Numbered, from this number on.
    Numbers(u32, Vec<Vec<Span>>),
    /// A line across.
    Rule,
    /// A quote with more in it than words.
    Quoted(Vec<Block>),
}

impl Block {
    /// Gives each run of words in it. There are none in code.
    fn words(&self, to: &mut dyn FnMut(&[Span])) {
        match self {
            Self::Text(spans) | Self::Quote(spans) | Self::Heading(_, spans) => to(spans),
            Self::List(items) | Self::Numbers(_, items) => items.iter().for_each(|spans| to(spans)),
            Self::Quoted(blocks) => blocks.iter().for_each(|block| block.words(to)),
            Self::Code { .. } | Self::Rule => {}
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Span {
    Text(String),
    Bold(Vec<Span>),
    Italic(Vec<Span>),
    Strike(Vec<Span>),
    /// Hidden until someone wants to see it.
    Spoiler(Vec<Span>),
    Code(String),
    /// `to` always starts with `http://` or `https://`. A link written `<https://…>` gets no embed.
    Link { to: String, text: Vec<Span>, embed: bool },
    /// `<:name:hash>`, a Space's own emote.
    Emote { name: String, hash: String },
    Break,
}

/// Marks inside marks inside marks: deeper than this they are text.
const DEPTH: usize = 6;

/// The longest hashtag, in characters without its `#`.
pub const MAX_TAG: usize = 64;

/// Words with the hashtags among them apart: each piece, and the tag it is in small letters. A tag is `#` and
/// letters, digits or `_`, with a letter among them, and doesn't begin within a word or a link: `C#` and `#1` are none.
pub fn tagged(words: &str) -> Vec<(&str, Option<String>)> {
    let part = |char: char| char.is_alphabetic() || char.is_ascii_digit() || char == '_';
    let (mut pieces, mut from, mut at) = (Vec::new(), 0, 0);
    while let Some(next) = words[at..].find('#') {
        let hash = at + next;
        let rest = &words[hash + 1..];
        let end = rest.find(|char| !part(char)).unwrap_or(rest.len());
        let glued = words[..hash].chars().next_back().is_some_and(|before| part(before) || "&#/".contains(before));
        at = hash + 1 + end;
        if !glued && rest[..end].contains(char::is_alphabetic) && rest[..end].chars().count() <= MAX_TAG {
            if from < hash {
                pieces.push((&words[from..hash], None));
            }
            pieces.push((&words[hash..at], Some(rest[..end].to_lowercase())));
            from = at;
        }
    }
    if from < words.len() {
        pieces.push((&words[from..], None));
    }
    pieces
}

/// The hashtag that is all there is.
pub fn only_tag(words: &str) -> Option<String> {
    match &mut tagged(words.trim())[..] {
        [(_, tag)] => tag.take(),
        _ => None,
    }
}

/// What someone does, of a message that begins with `/me`: it is shown behind their name.
pub fn doing(text: &str) -> Option<&str> {
    text.strip_prefix("/me ").map(str::trim_start).filter(|rest| !rest.is_empty())
}

/// The text in one line without its marks, for a preview. A spoiler stays hidden.
pub fn plain(text: &str) -> String {
    in_line(parse(doing(text).unwrap_or(text)))
}

/// The same of a post or a comment.
pub fn plain_post(text: &str) -> String {
    in_line(parse_post(text))
}

fn in_line(blocks: Vec<Block>) -> String {
    fn add(spans: &[Span], to: &mut String) {
        for span in spans {
            match span {
                Span::Text(text) | Span::Code(text) => to.push_str(text),
                Span::Bold(spans) | Span::Italic(spans) | Span::Strike(spans) | Span::Link { text: spans, .. } => add(spans, to),
                Span::Emote { name, .. } => {
                    to.push(':');
                    to.push_str(name);
                    to.push(':');
                }
                Span::Spoiler(_) => to.push('…'),
                Span::Break => to.push(' '),
            }
        }
    }
    let mut line = String::new();
    for block in blocks {
        if !line.is_empty() && block != Block::Rule {
            line.push(' ');
        }
        match block {
            Block::Text(spans) | Block::Quote(spans) | Block::Heading(_, spans) => add(&spans, &mut line),
            Block::Rule => {}
            Block::Quoted(blocks) => line.push_str(&in_line(blocks)),
            Block::List(items) | Block::Numbers(_, items) => items.iter().enumerate().for_each(|(at, spans)| {
                line.push_str(if at == 0 { "" } else { ", " });
                add(spans, &mut line);
            }),
            Block::Code { text, .. } => line.push_str(&text.replace('\n', " ")),
        }
    }
    line
}

/// The code of a block that begins and ends on this line.
pub fn fenced(line: &str) -> Option<&str> {
    let code = line.trim_end().strip_prefix("```")?.strip_suffix("```")?.trim();
    (!code.is_empty() && !code.contains('`')).then_some(code)
}

/// What a line of a post is, if it is more than words. A message knows some of these too, written more strictly.
enum Line<'a> {
    Heading(u8, &'a str),
    Rule,
    Item(&'a str),
    Number(u32, &'a str),
}

fn line_of(line: &str) -> Option<Line<'_>> {
    let rest = line.trim_start_matches(' ');
    let indent = line.len() - rest.len();
    let first = rest.bytes().next().filter(|_| indent < 4)?;
    let after = |rest: &str| rest.starts_with(char::is_whitespace);
    match first {
        b'#' if indent == 0 => {
            let words = line.trim_start_matches('#');
            let level = line.len() - words.len();
            let said = words.trim().trim_end_matches('#').trim_end();
            (level <= 6 && after(words) && !said.is_empty()).then_some(Line::Heading(level as u8, said))
        }
        b'-' | b'*' | b'+' | b'_' => {
            let mark = char::from(first);
            if mark != '+' && rest.chars().all(|each| each == mark || each.is_whitespace()) && rest.matches(mark).count() >= 3 {
                return Some(Line::Rule);
            }
            (mark != '_' && after(&rest[1..])).then(|| Line::Item(rest[1..].trim_start()))
        }
        b'0'..=b'9' => {
            let words = rest.trim_start_matches(|each: char| each.is_ascii_digit());
            let number = rest[..rest.len() - words.len()].parse().ok().filter(|_| rest.len() - words.len() < 10)?;
            let words = words.strip_prefix(['.', ')']).filter(|words| after(words))?;
            Some(Line::Number(number, words.trim_start()))
        }
        _ => None,
    }
}

/// A post or a comment: what a message can have, and headings, numbered lists and lines across.
pub fn parse_post(text: &str) -> Vec<Block> {
    post_blocks(text, 0)
}

fn post_blocks(text: &str, depth: usize) -> Vec<Block> {
    let lines: Vec<&str> = text.lines().collect();
    let quoted = |line: &&str| line.strip_prefix('>').map(|rest| rest.strip_prefix(' ').unwrap_or(rest).to_owned());
    // One that is never closed is text.
    let fence = |at: usize| lines[at].strip_prefix("```").and_then(|language| Some((language.trim(), at + 1 + lines[at + 1..].iter().position(|line| line.trim_end() == "```")?)));
    let (mut blocks, mut at) = (Vec::new(), 0);
    while at < lines.len() {
        if lines[at].trim().is_empty() {
            at += 1;
            continue;
        }
        if let Some((language, end)) = fence(at) {
            blocks.push(Block::Code { language: language.into(), text: lines[at + 1..end].join("\n") });
            at = end + 1;
            continue;
        }
        if let Some(text) = fenced(lines[at]) {
            blocks.push(Block::Code { language: String::new(), text: text.into() });
            at += 1;
            continue;
        }
        let quote: Vec<String> = lines[at..].iter().map_while(quoted).collect();
        if !quote.is_empty() {
            at += quote.len();
            let quote = quote.join("\n");
            let inside = if depth < DEPTH { post_blocks(&quote, depth + 1) } else { Vec::new() };
            blocks.push(if inside.iter().all(|block| matches!(block, Block::Text(_))) { Block::Quote(spans(&quote, 0)) } else { Block::Quoted(inside) });
            continue;
        }
        match line_of(lines[at]) {
            Some(Line::Heading(level, words)) => blocks.push(Block::Heading(level, spans(words, 0))),
            Some(Line::Rule) => blocks.push(Block::Rule),
            Some(first) => {
                let number = if let Line::Number(number, _) = first { Some(number) } else { None };
                let mut items: Vec<String> = Vec::new();
                while let Some(line) = lines.get(at) {
                    match line_of(line) {
                        Some(Line::Item(words)) if number.is_none() => items.push(words.into()),
                        Some(Line::Number(_, words)) if number.is_some() => items.push(words.into()),
                        // An indented line goes on with the one above it.
                        None if line.starts_with("  ") && !line.trim().is_empty() => if let Some(last) = items.last_mut() {
                            last.push('\n');
                            last.push_str(line.trim());
                        },
                        _ => break,
                    }
                    at += 1;
                }
                let items = items.iter().map(|item| spans(item, 0)).collect();
                blocks.push(number.map_or_else(|| Block::List(vec![]), |number| Block::Numbers(number, vec![])));
                if let Some(Block::List(all) | Block::Numbers(_, all)) = blocks.last_mut() {
                    *all = items;
                }
                continue;
            }
            None => {
                let from = at;
                at += 1;
                // A fence that isn't closed here isn't closed further on either.
                let mut closed = true;
                while let Some(line) = lines.get(at) {
                    if line.starts_with("```") && closed {
                        if fence(at).is_some() {
                            break;
                        }
                        closed = false;
                    }
                    if line.starts_with('>') || fenced(line).is_some() || line_of(line).is_some() {
                        break;
                    }
                    at += 1;
                }
                blocks.push(Block::Text(spans(lines[from..at].join("\n").trim_end(), 0)));
                continue;
            }
        }
        at += 1;
    }
    blocks
}

pub fn parse(text: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        if let Some(text) = fenced(line) {
            blocks.push(Block::Code { language: String::new(), text: text.into() });
            continue;
        }
        if let Some(language) = line.strip_prefix("```") {
            // One that is never closed is text, so that a stray one doesn't swallow the rest.
            let rest: Vec<&str> = lines.clone().collect();
            if let Some(end) = rest.iter().position(|line| line.trim_end() == "```") {
                blocks.push(Block::Code { language: language.trim().into(), text: rest[..end].join("\n") });
                lines.nth(end);
                continue;
            }
        }
        let quoted = |line: &str| line.strip_prefix('>').map(|rest| rest.strip_prefix(' ').unwrap_or(rest).to_owned());
        let item = |line: &str| line.strip_prefix("- ").or(line.strip_prefix("* ")).map(str::to_owned);
        let more = |lines: &mut std::iter::Peekable<std::str::Lines>, first: String, of: &dyn Fn(&str) -> Option<String>| {
            let mut all = vec![first];
            while let Some(next) = lines.peek().and_then(|line| of(line)) {
                all.push(next);
                lines.next();
            }
            all
        };
        if let Some(first) = quoted(line) {
            blocks.push(Block::Quote(spans(&more(&mut lines, first, &quoted).join("\n"), 0)));
        } else if let Some(first) = item(line) {
            blocks.push(Block::List(more(&mut lines, first, &item).iter().map(|item| spans(item, 0)).collect()));
        } else {
            let plain = |line: &str| (quoted(line).is_none() && item(line).is_none() && !line.starts_with("```")).then(|| line.to_owned());
            blocks.push(Block::Text(spans(&more(&mut lines, line.into(), &plain).join("\n"), 0)));
        }
    }
    blocks
}

type Wrap = fn(Vec<Span>) -> Span;
const MARKS: [(&str, Wrap); 6] = [("**", Span::Bold), ("__", Span::Bold), ("~~", Span::Strike), ("||", Span::Spoiler), ("*", Span::Italic), ("_", Span::Italic)];

fn spans(text: &str, depth: usize) -> Vec<Span> {
    let mut out: Vec<Span> = Vec::new();
    // Marks with no end after here, so that a thousand stars don't each look for theirs.
    let mut endless = [false; MARKS.len() + 1];
    let (mut at, mut from) = (0, 0);
    while at < text.len() {
        let rest = &text[at..];
        let word_before = text[..at].chars().next_back().is_some_and(char::is_alphanumeric);
        let found = match rest.as_bytes()[0] {
            b'\n' => Some((Span::Break, 1)),
            b'\\' if rest[1..].starts_with(|c: char| c.is_ascii_punctuation()) => Some((Span::Text(rest[1..2].into()), 2)),
            b'`' if !endless[MARKS.len()] => {
                let end = rest[1..].find('`').filter(|end| *end > 0);
                endless[MARKS.len()] = end.is_none();
                end.map(|end| (Span::Code(rest[1..=end].into()), end + 2))
            }
            b'h' if !word_before => link(rest).map(|to| (Span::Link { to: to.into(), text: vec![Span::Text(to.into())], embed: true }, to.len())),
            b'<' => emote(rest).or_else(|| quiet_link(rest)),
            b'[' if depth < DEPTH => named_link(rest, depth),
            b'*' | b'_' | b'~' | b'|' if depth < DEPTH => MARKS.iter().enumerate().find(|(_, (mark, _))| rest.starts_with(mark)).and_then(|(which, (mark, wrap))| {
                if endless[which] || (mark.starts_with('_') && word_before) {
                    return None;
                }
                let inside = &rest[mark.len()..];
                if inside.starts_with(char::is_whitespace) {
                    return None;
                }
                let end = close(inside, mark);
                endless[which] = end.is_none();
                end.filter(|end| *end > 0).map(|end| (wrap(spans(&inside[..end], depth + 1)), end + 2 * mark.len()))
            }),
            _ => None,
        };
        if let Some((span, length)) = found {
            push(&mut out, &text[from..at]);
            match span {
                Span::Text(text) => push(&mut out, &text),
                span => out.push(span),
            }
            at += length;
            from = at;
        } else {
            // All of a run of the same mark, so that `***` isn't tried again from its middle.
            let first = rest.chars().next().map_or(1, char::len_utf8);
            at += if "*_~|".contains(&rest[..first]) { rest.len() - rest.trim_start_matches(&rest[..first]).len() } else { first };
        }
    }
    push(&mut out, &text[from..]);
    out
}

/// `<:name:hash>` at the start of this.
fn emote(text: &str) -> Option<(Span, usize)> {
    let inside = text.strip_prefix("<:")?;
    let colon = inside.bytes().take(crate::MAX_EMOTE_NAME + 1).position(|byte| byte == b':')?;
    let (name, hash) = (&inside[..colon], inside.get(colon + 1..colon + 65)?);
    let good = crate::is_emote_name(name) && crate::is_hash(hash) && inside[colon + 65..].starts_with('>');
    good.then(|| (Span::Emote { name: name.into(), hash: hash.into() }, colon + 68))
}

/// `<https://…>`: a link that asks for no embed. Shown without the brackets.
fn quiet_link(text: &str) -> Option<(Span, usize)> {
    let rest = &text[1..];
    let to = link(rest)?;
    rest[to.len()..].starts_with('>').then(|| (Span::Link { to: to.into(), text: vec![Span::Text(to.into())], embed: false }, to.len() + 2))
}

/// The links of a message that may get an embed, in order and each once: not those in code or spoilers, nor
/// those written `<like this>`.
pub fn links(text: &str) -> Vec<String> {
    fn add(spans: &[Span], to: &mut Vec<String>) {
        for span in spans {
            match span {
                Span::Link { to: link, embed: true, .. } if !to.contains(link) => to.push(link.clone()),
                Span::Bold(spans) | Span::Italic(spans) | Span::Strike(spans) => add(spans, to),
                _ => {}
            }
        }
    }
    let mut found = Vec::new();
    parse(text).iter().for_each(|block| block.words(&mut |spans| add(spans, &mut found)));
    found
}

/// The text with these links written so that they get no embed: `<https://…>`, also as `[name](<https://…>)`.
pub fn without_embeds(text: &str, links: &[String]) -> String {
    /// How many links in it are to get one.
    fn open(text: &str, to: &str) -> usize {
        fn count(spans: &[Span], to: &str) -> usize {
            spans.iter().map(|span| match span {
                Span::Link { to: link, embed: true, .. } => usize::from(link == to),
                Span::Bold(spans) | Span::Italic(spans) | Span::Strike(spans) => count(spans, to),
                _ => 0,
            }).sum()
        }
        let mut all = 0;
        parse(text).iter().for_each(|block| block.words(&mut |spans| all += count(spans, to)));
        all
    }
    let mut text = text.to_owned();
    for to in links {
        let (mut left, mut at) = (open(&text, to), 0);
        while left > 0 && let Some(found) = text[at..].find(to.as_str()) {
            at += found;
            let quiet = format!("{}<{to}>{}", &text[..at], &text[at + to.len()..]);
            // One in code, or that is only the beginning of another, stays as it is.
            let now = open(&quiet, to);
            if now < left {
                (text, left) = (quiet, now);
                at += 2;
            }
            at += to.len();
        }
    }
    text
}

/// What may be a mention, as written. Whether it is one is for the server to say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mention {
    Everyone,
    /// Which of the roles given.
    Role(usize),
    /// `mochi`, or `mochi:purr.example`, in small letters.
    Name(String),
    /// A role's name that could also be a person's: the person, if there is one by it.
    Either(String, usize),
}

/// The ways to write a mention of everyone.
pub const EVERYONE: [&str; 3] = ["everyone", "everynyan", "room"];

/// The most `@`s of one text that are looked at.
const ATS: usize = 100;

/// The mentions in a run of plain text, each with where it is. `roles` are the names that can be mentioned.
pub fn mentions_in(text: &str, roles: &[&str]) -> Vec<(std::ops::Range<usize>, Mention)> {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut found = Vec::new();
    let mut after = 0;
    for (at, _) in text.match_indices('@').take(ATS) {
        // Not in the middle of a word, such as an address.
        if at < after || text[..at].chars().next_back().is_some_and(|c| word(c) || c == '.' || c == '-') {
            continue;
        }
        let rest = &text[at + 1..];
        let ends = |length: usize| !rest[length..].starts_with(word);
        let person = name(rest).filter(|length| ends(*length));
        let role = roles.iter().enumerate().filter_map(|(which, role)| Some((same_start(rest, role)?, which))).filter(|(length, _)| ends(*length)).max_by_key(|(length, _)| *length);
        let (length, mention) = match (person, role) {
            (Some(length), _) if EVERYONE.iter().any(|all| rest[..length].eq_ignore_ascii_case(all)) => (length, Mention::Everyone),
            (person, Some((length, which))) if person.is_none_or(|person| length > person) => (length, Mention::Role(which)),
            // A role never takes over a person's name.
            (Some(person), Some((length, which))) if person == length => (person, Mention::Either(rest[..person].to_ascii_lowercase(), which)),
            (Some(person), _) => (person, Mention::Name(rest[..person].to_ascii_lowercase())),
            _ => continue,
        };
        after = at + 1 + length;
        found.push((at..after, mention));
    }
    found
}

/// How long the name at the start of this is, with its server if it says one.
fn name(text: &str) -> Option<usize> {
    let run = |text: &str, more: &str, most: usize| text.bytes().take(most).take_while(|byte| byte.is_ascii_alphanumeric() || more.as_bytes().contains(byte)).count();
    let trimmed = |text: &str| text.trim_end_matches(['.', '-']).len();
    if !text.starts_with(|c: char| c.is_ascii_alphanumeric()) {
        return None;
    }
    // Counted in bytes, and what comes after may be any letter: it is only cut behind what was counted.
    let mut length = run(text, "._-", 33);
    if let Some(server) = text[length..].strip_prefix(':') {
        let host = trimmed(&server[..run(server, ".-", usize::MAX)]);
        if host > 0 {
            let port = server[host..].strip_prefix(':').map_or(0, |port| port.bytes().take_while(u8::is_ascii_digit).count());
            return Some(length + 1 + host + if port > 0 { port + 1 } else { 0 });
        }
    }
    length = trimmed(&text[..length]);
    Some(length)
}

/// If the text starts with this word, whatever the capitals, how many bytes of the text that is.
pub fn same_start(text: &str, start: &str) -> Option<usize> {
    let mut chars = text.char_indices();
    for wanted in start.chars() {
        let (_, found) = chars.next()?;
        if found != wanted && !found.to_lowercase().eq(wanted.to_lowercase()) {
            return None;
        }
    }
    (!start.is_empty()).then(|| chars.next().map_or(text.len(), |(at, _)| at))
}

/// Everything in a message that may be a mention: in its words, never in code or inside a link.
pub fn mentions(text: &str, roles: &[&str]) -> Vec<Mention> {
    fn add(spans: &[Span], roles: &[&str], to: &mut Vec<Mention>) {
        for span in spans {
            match span {
                Span::Text(text) => to.extend(mentions_in(text, roles).into_iter().map(|(_, mention)| mention)),
                Span::Bold(spans) | Span::Italic(spans) | Span::Strike(spans) | Span::Spoiler(spans) => add(spans, roles, to),
                _ => {}
            }
        }
    }
    let mut found = Vec::new();
    // Most messages mention nobody.
    if !text.contains('@') {
        return found;
    }
    parse(text).iter().for_each(|block| block.words(&mut |spans| add(spans, roles, &mut found)));
    found
}

/// Whether there is any link at all, for search's "has a link".
pub fn has_link(text: &str) -> bool {
    fn any(spans: &[Span]) -> bool {
        spans.iter().any(|span| match span {
            Span::Link { .. } => true,
            Span::Bold(spans) | Span::Italic(spans) | Span::Strike(spans) | Span::Spoiler(spans) => any(spans),
            _ => false,
        })
    }
    let mut found = false;
    parse(text).iter().for_each(|block| block.words(&mut |spans| found |= any(spans)));
    found
}

/// Whether a message is emotes and nothing else, which draws them large.
pub fn only_emotes(blocks: &[Block]) -> bool {
    let mut count = 0;
    let fine = blocks.iter().all(|block| match block {
        Block::Text(spans) => spans.iter().all(|span| match span {
            Span::Emote { .. } => {
                count += 1;
                true
            }
            Span::Text(text) => text.trim().is_empty(),
            Span::Break => true,
            _ => false,
        }),
        _ => false,
    });
    fine && (1..=27).contains(&count)
}

fn push(out: &mut Vec<Span>, more: &str) {
    match out.last_mut() {
        _ if more.is_empty() => {}
        Some(Span::Text(text)) => text.push_str(more),
        _ => out.push(Span::Text(more.into())),
    }
}

/// Where a mark ends: after something other than a space, and for `_` not in the middle of a word.
fn close(text: &str, mark: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(end) = text[from..].find(mark).map(|end| from + end) {
        let after = &text[end + mark.len()..];
        let own = mark.len() == 2 || !after.starts_with(mark);
        let word = mark.starts_with('_') && after.starts_with(char::is_alphanumeric);
        if own && !word && !text[..end].ends_with(char::is_whitespace) {
            return Some(end);
        }
        // Past a double one, which a single mark isn't the end of.
        from = end + if own { mark.len() } else { 2 };
    }
    None
}

/// The address at the start of this, without the punctuation of the sentence it is in.
fn link(text: &str) -> Option<&str> {
    let after = text.strip_prefix("https://").or(text.strip_prefix("http://"))?;
    if !after.starts_with(char::is_alphanumeric) {
        return None;
    }
    let end = text.find(|c: char| c.is_whitespace() || "<>\"`|".contains(c)).unwrap_or(text.len());
    let mut found = &text[..end];
    while let Some(last) = found.chars().next_back() {
        let open = last == ')' && found.matches('(').count() >= found.matches(')').count();
        if open || !".,;:!?'*_~)]".contains(last) {
            break;
        }
        found = &found[..found.len() - 1];
    }
    Some(found)
}

fn named_link(text: &str, depth: usize) -> Option<(Span, usize)> {
    let middle = text.find("](").filter(|middle| *middle > 1 && *middle < 1000)?;
    let name = &text[1..middle];
    let rest = &text[middle + 2..];
    let end = rest.find(')')?;
    // `[name](<https://…>)` asks for no embed.
    let (to, embed) = match rest[..end].strip_prefix('<').and_then(|to| to.strip_suffix('>')) {
        Some(to) => (to, false),
        None => (&rest[..end], true),
    };
    if name.contains(['[', '\n']) || link(to) != Some(to) {
        return None;
    }
    // A link inside a link would say one thing and go to another.
    let name = spans(name, depth + 1);
    let name = if name.iter().any(|span| matches!(span, Span::Link { .. })) { vec![Span::Text(to.into())] } else { name };
    Some((Span::Link { to: to.into(), text: name, embed }, middle + 2 + end + 1))
}

#[cfg(test)]
mod tests {
    use super::{Block, Span::{self, *}, parse};

    fn t(text: &str) -> Span {
        Text(text.into())
    }

    fn one(text: &str) -> Vec<Span> {
        match parse(text).as_slice() {
            [Block::Text(spans)] => spans.clone(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn marks() {
        assert_eq!(one("a **b *c* d** ~~e~~ ||f||"), [t("a "), Bold(vec![t("b "), Italic(vec![t("c")]), t(" d")]), t(" "), Strike(vec![t("e")]), t(" "), Spoiler(vec![t("f")])]);
        assert_eq!(one("`**x**` ok"), [Code("**x**".into()), t(" ok")]);
        assert_eq!(one("one\ntwo"), [t("one"), Break, t("two")]);
        assert_eq!(one(r"\*not\* this"), [t("*not* this")]);
    }

    #[test]
    fn ordinary_text_stays_as_it_is() {
        for text in ["snake_case_name", "2 * 3 * 4", "a ** b", "**", "`", "*a", "__init__x", "<b>hi</b>", "ends with \\", "🐈 *", "[x](javascript:alert(1))", "[a](b)"] {
            assert_eq!(one(text), [t(text)], "{text}");
        }
    }

    #[test]
    fn links() {
        let link = |to: &str| Link { to: to.into(), text: vec![t(to)], embed: true };
        assert_eq!(one("see https://a.example/x_y_z?q=1, ok"), [t("see "), link("https://a.example/x_y_z?q=1"), t(", ok")]);
        assert_eq!(one("(https://a.example/b_(c))"), [t("("), link("https://a.example/b_(c)"), t(")")]);
        assert_eq!(one("[*cat*](https://a.example)"), [Link { to: "https://a.example".into(), text: vec![Italic(vec![t("cat")])], embed: true }]);
        assert_eq!(one("[https://bank.example](https://evil.example)"), [link("https://evil.example")]);
        assert_eq!(one("xhttps://a.example"), [t("xhttps://a.example")]);
        assert_eq!(one("<https://a.example/x>!"), [Link { to: "https://a.example/x".into(), text: vec![t("https://a.example/x")], embed: false }, t("!")]);
    }

    #[test]
    fn links_that_get_embeds() {
        let text = "**https://a.example** <https://b.example> `https://c.example` ||https://d.example|| [e](https://e.example) https://a.example\n```\nhttps://f.example\n```";
        assert_eq!(super::links(text), ["https://a.example", "https://e.example"]);
        assert!(super::has_link("||https://d.example||") && !super::has_link("`https://c.example`"));
    }

    #[test]
    fn links_lose_their_embeds() {
        let quiet = |text: &str, links: &[&str]| super::without_embeds(text, &links.iter().map(|link| (*link).to_owned()).collect::<Vec<_>>());
        let (a, longer) = ("https://a.example", "https://a.example/more");
        assert_eq!(quiet("see https://a.example, **https://a.example** and https://b.example", &[a]), "see <https://a.example>, **<https://a.example>** and https://b.example");
        assert_eq!(quiet("`https://a.example` https://a.example/more https://a.example", &[a]), "`https://a.example` https://a.example/more <https://a.example>");
        assert_eq!(quiet("[cat](https://a.example) (https://a.example/more)", &[a, longer]), "[cat](<https://a.example>) (<https://a.example/more>)");
        assert_eq!(quiet("<https://a.example> nothing", &[a]), "<https://a.example> nothing");
        for text in ["[cat](https://a.example) https://a.example/more", "- https://a.example\n> https://a.example/more"] {
            assert!(super::links(&quiet(text, &[a, longer])).is_empty(), "{text}");
        }
        assert_eq!(one("[cat](<https://a.example>)"), [Link { to: a.into(), text: vec![t("cat")], embed: false }]);
    }

    #[test]
    fn mentions() {
        use super::Mention::{Either, Everyone, Name, Role};
        let cat = || Either("cat".into(), 1);
        let roles = ["Cat Wranglers", "Cat", "Éclair"];
        let found = |text: &str| super::mentions(text, &roles);
        assert_eq!(found("hi @Mochi, @mochi:purr.example. and @tom-cat_2!"), [Name("mochi".into()), Name("mochi:purr.example".into()), Name("tom-cat_2".into())]);
        assert_eq!(found("@cat wranglers @Cat: @CAT wran @éclair @everyone, @Everyone."), [Role(0), cat(), cat(), Role(2), Everyone, Everyone]);
        assert_eq!(found("**@a1** ||@b1|| > @c1\n- @d1"), [Name("a1".into()), Name("b1".into()), Name("c1".into()), Name("d1".into())]);
        assert_eq!(found("`@mochi` https://a.example/@mochi me@mochi.example [@mochi](https://a.example) @ @_ @@"), []);
        assert_eq!(found("```\n@everyone\n```"), []);
        assert_eq!(found("@everyones @everyone_"), [Name("everyones".into()), Name("everyone_".into())]);
        assert_eq!(found("@room, @EveryNyan @roomy @room:purr.example"), [Everyone, Everyone, Name("roomy".into()), Name("room:purr.example".into())]);
        assert_eq!(found("mail me@cat.example"), []);
        // Where the longest name would end there may be half a letter.
        assert_eq!(found("@mochi likes naps and says: hi “cat” and more"), [Name("mochi".into())]);
        assert_eq!(found(&format!("@mochi{}", "🐈".repeat(20))), [Name("mochi".into())]);
        // A role with a person's name doesn't take it over.
        assert_eq!(super::mentions("@mochi", &["mochi"]), [Either("mochi".into(), 0)]);
        assert_eq!(super::mentions("@mochi:x", &["mochi"]), [Name("mochi:x".into())]);
    }

    /// Anyone can write anything, and it is read on the server and in every app.
    #[test]
    fn nothing_that_is_written_breaks_it() {
        const PARTS: [&str; 44] = [
            "@", "mochi", "everyone", ":", ".", "-", "_", "*", "**", "~~", "||", "`", "```", "\n", " ", "“", "”", "é", "🐈", "👩\u{200d}🚀", "İ", "ß", "\u{0301}", "\u{202e}", "漢字", "[", "](", ")", "(", "<", ">", "<:", "blep",
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcde", "f", "https://", "http://", "a.example", "/", "\\", "- ", "> ", "# ", "1. ",
        ];
        let mut seed = 1u64;
        let mut next = |most: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as usize % most
        };
        for _ in 0..60_000 {
            let text: String = (0..next(24)).map(|_| PARTS[next(PARTS.len())]).collect();
            let blocks = parse(&text);
            super::only_emotes(&blocks);
            super::plain_post(&text);
            super::links(&text);
            super::has_link(&text);
            super::mentions(&text, &["Éclair", "everyone", "İ"]);
        }
    }

    #[test]
    fn what_someone_does() {
        assert_eq!(super::doing("/me *waves*"), Some("*waves*"));
        assert_eq!(super::plain("/me *waves*"), "waves");
        for text in ["/me", "/me ", "/mean", "a /me b"] {
            assert_eq!(super::doing(text), None, "{text}");
        }
    }

    #[test]
    fn emotes() {
        let hash = "0f".repeat(32);
        let emote = |name: &str| Span::Emote { name: name.into(), hash: hash.clone() };
        assert_eq!(one(&format!("a <:blep:{hash}> b")), [t("a "), emote("blep"), t(" b")]);
        // As they were called in the old app.
        for name in ["Blep", "b", "+1", "no-way_2", &"x".repeat(crate::MAX_EMOTE_NAME)] {
            assert_eq!(one(&format!("<:{name}:{hash}>")), [emote(name)]);
        }
        for text in [format!("<:bl ep:{hash}>"), format!("<::{hash}>"), format!("<:{}:{hash}>", "x".repeat(crate::MAX_EMOTE_NAME + 1)), "<:blep:123>".into(), format!("<:blep:{hash}"), format!("`<:blep:{hash}>`"), "<:blep:é>".into(), format!("<:blep:{}é>", "0".repeat(63))] {
            assert!(!format!("{:?}", super::parse(&text)).contains("Emote"), "{text}");
        }
        assert!(super::only_emotes(&super::parse(&format!("<:aa:{hash}> <:bb:{hash}>\n<:aa:{hash}>"))));
        assert!(!super::only_emotes(&super::parse(&format!("<:aa:{hash}> ok"))) && !super::only_emotes(&super::parse("")));
        assert_eq!(super::plain(&format!("hi <:blep:{hash}>")), "hi :blep:");
    }

    #[test]
    fn blocks() {
        let code = |language: &str, text: &str| Block::Code { language: language.into(), text: text.into() };
        assert_eq!(parse("```rust\nlet *a*;\n\n```\nafter"), [code("rust", "let *a*;\n"), Block::Text(vec![t("after")])]);
        assert_eq!(parse("```let *a*;```\nafter"), [code("", "let *a*;"), Block::Text(vec![t("after")])]);
        assert_eq!(parse("``````"), [Block::Text(vec![t("``````")])]);
        assert_eq!(parse("```\nnever closed"), [Block::Text(vec![t("```"), Break, t("never closed")])]);
        assert_eq!(parse("> a\n> b\nc"), [Block::Quote(vec![t("a"), Break, t("b")]), Block::Text(vec![t("c")])]);
        assert_eq!(parse("- a\n- **b**"), [Block::List(vec![vec![t("a")], vec![Bold(vec![t("b")])]])]);
        assert_eq!(parse(""), []);
    }

    #[test]
    fn what_only_posts_have() {
        use super::{parse_post, plain_post};
        let text = "# Cats *and* dogs #\nThey nap.\n\n3. one\n4) two\n  and a half\n---\n + a\n + b\n\nEnd\n";
        let blocks = [
            Block::Heading(1, vec![t("Cats "), Italic(vec![t("and")]), t(" dogs")]), Block::Text(vec![t("They nap.")]), Block::Numbers(3, vec![vec![t("one")], vec![t("two"), Break, t("and a half")]]),
            Block::Rule, Block::List(vec![vec![t("a")], vec![t("b")]]), Block::Text(vec![t("End")]),
        ];
        assert_eq!(parse_post(text), blocks);
        assert_eq!(plain_post(text), "Cats and dogs They nap. one, two and a half a, b End");
        // In a message they are words.
        assert_eq!(parse("# Cats\n1. one"), [Block::Text(vec![t("# Cats"), Break, t("1. one")])]);
        for words in ["#tag", "#", "# ", "####### seven", "1.5 cats", "1.", "1234567890. much", "-- ", "-", "-5 degrees", "+1", "--a--", "#1 fan", "=== a", "**bold** start", "__x__", "    # far in", "```\nnever closed"] {
            assert!(matches!(&parse_post(words)[..], [Block::Text(_)]), "{words}: {:?}", parse_post(words));
        }
        for line in ["---", "***", "_ _ _", "- - -", "  ------ "] {
            assert_eq!(parse_post(line), [Block::Rule], "{line}");
        }
        assert_eq!(parse_post("a\n\n\nb"), [Block::Text(vec![t("a"), Break, Break, Break, t("b")])]);
        assert_eq!(parse_post("> a\n> b"), parse("> a\n> b"));
        assert_eq!(parse_post("> # a\n> b"), [Block::Quoted(vec![Block::Heading(1, vec![t("a")]), Block::Text(vec![t("b")])])]);
        assert_eq!(parse_post("a\n```\n# x\n```\nb"), parse("a\n```\n# x\n```\nb"));
    }

    #[test]
    fn in_one_line() {
        assert_eq!(super::plain("**hi** _you_\nsee ||the end|| `x`\n- a\n- b\n```\n1\n2\n```"), "hi you see … x a, b 1 2");
    }

    /// The worst someone can put in a message is read quickly, and nothing cuts a letter in half.
    #[test]
    fn nothing_is_slow_or_breaks() {
        let start = std::time::Instant::now();
        for piece in ["*", "_", "**a", "*a ", "~~", "||", "`", "[", "[a](", "> ", "- ", "```\n", "```\n> ", "# a\n", "1. ", "1. \n", "  a\n", "- a\n  b\n", "**_~~||", "é*", "🐈_", "https://a", "*a**", "\\", "<:", "<:aé", "<https://a"] {
            parse(&piece.repeat(8000 / piece.chars().count()));
            super::parse_post(&piece.repeat(8000 / piece.chars().count()));
        }
        let roles: Vec<String> = (0..1000).map(|at| format!("role {at}")).collect();
        let roles: Vec<&str> = roles.iter().map(String::as_str).collect();
        for piece in ["@", "@a ", "@role 9", "@é", "@a:", "@a:b:"] {
            super::mentions(&piece.repeat(8000 / piece.chars().count()), &roles);
        }
        assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    }
}

#[cfg(test)]
mod tag_tests {
    use super::*;

    #[test]
    fn hashtags() {
        let tags = |words: &str| tagged(words).into_iter().filter_map(|(_, tag)| tag).collect::<Vec<_>>();
        assert_eq!(tags("#Cats and #мяу_2, (#nap)"), ["cats", "мяу_2", "nap"]);
        assert_eq!(tags("C# a#b #1 ## #! x/#y &#z ##w"), [""; 0]);
        assert_eq!(tagged("a #b c"), [("a ", None), ("#b", Some("b".into())), (" c", None)]);
        assert_eq!((only_tag(" #Cats "), only_tag("#cats nap"), only_tag("cats")), (Some("cats".into()), None, None));
        assert_eq!(tags(&format!("#{}", "a".repeat(MAX_TAG + 1))), [""; 0]);
    }
}
