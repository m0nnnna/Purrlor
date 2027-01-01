//! Messages as lines of a terminal.
use chrono::{DateTime, Local, TimeZone};
use purrlor_core::{Shown, protocol::{Id, Message}, text::{self, Block, Span as Part}};
use ratatui::{style::{Color, Modifier, Style}, text::{Line, Span}};
use std::collections::BTreeSet;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::words;

pub const DIM: Style = Style::new().fg(Color::Indexed(244));
pub const EDGE: Style = Style::new().fg(Color::Indexed(240));
pub const ACCENT: Style = Style::new().fg(Color::Indexed(213)).add_modifier(Modifier::BOLD);
pub const WARN: Style = Style::new().fg(Color::Indexed(203)).add_modifier(Modifier::BOLD);

type Pieces = Vec<(String, Style)>;

/// Breaks pieces into lines of this width: between words, or with `words` off wherever the width ends.
pub fn wrap(pieces: &[(String, Style)], width: usize, words: bool) -> Vec<Line<'static>> {
    let width = width.max(2);
    let letters: Vec<(&str, Style)> = pieces.iter().flat_map(|(text, style)| text.graphemes(true).map(|letter| (letter, *style))).collect();
    let mut lines = Vec::new();
    let mut from = 0;
    loop {
        let (mut to, mut taken, mut space) = (from, 0, None);
        while let Some((letter, _)) = letters.get(to) {
            if *letter == " " {
                space = Some(to);
            }
            if taken + letter.width() > width {
                break;
            }
            taken += letter.width();
            to += 1;
        }
        let whole = to == letters.len();
        let end = if whole || !words { to } else { space.filter(|space| *space > from).unwrap_or(to) };
        // One that is wider than all there is goes anyway, or this would never end.
        let end = if end == from && !whole { from + 1 } else { end };
        let mut line: Vec<Span<'static>> = Vec::new();
        for (letter, style) in &letters[from..end] {
            match line.last_mut() {
                Some(last) if last.style == *style => last.content.to_mut().push_str(letter),
                _ => line.push(Span::styled((*letter).to_owned(), *style)),
            }
        }
        lines.push(Line::from(line));
        from = end;
        if words && !whole && letters.get(from).is_some_and(|(letter, _)| *letter == " ") {
            from += 1;
        }
        if from >= letters.len() {
            return lines;
        }
    }
}

fn add(parts: &[Part], style: Style, open: bool, lines: &mut Vec<Pieces>) {
    for part in parts {
        let mut put = |text: &str, style| if let Some(line) = lines.last_mut() { line.push((words::clean(text), style)) };
        match part {
            Part::Text(text) => put(text, style),
            Part::Code(text) => put(text, style.fg(Color::Indexed(180))),
            Part::Bold(parts) => add(parts, style.add_modifier(Modifier::BOLD), open, lines),
            Part::Italic(parts) => add(parts, style.add_modifier(Modifier::ITALIC), open, lines),
            Part::Strike(parts) => add(parts, style.add_modifier(Modifier::CROSSED_OUT), open, lines),
            Part::Spoiler(parts) if open => add(parts, style, open, lines),
            Part::Spoiler(_) => put("▒▒▒▒▒▒", DIM),
            Part::Link { to, text, .. } => {
                let mut said = String::new();
                plain(text, &mut said);
                add(text, style.fg(Color::Indexed(75)).add_modifier(Modifier::UNDERLINED), open, lines);
                // Where it really goes, if it says anything else.
                if said.trim() != to && let Some(line) = lines.last_mut() {
                    line.push((format!(" ({})", words::clean(to)), DIM));
                }
            }
            Part::Emote { name, .. } => put(&format!(":{name}:"), style.fg(Color::Indexed(214))),
            Part::Break => lines.push(Vec::new()),
        }
    }
}

fn plain(parts: &[Part], out: &mut String) {
    for part in parts {
        match part {
            Part::Text(text) | Part::Code(text) => out.push_str(text),
            Part::Bold(parts) | Part::Italic(parts) | Part::Strike(parts) | Part::Spoiler(parts) | Part::Link { text: parts, .. } => plain(parts, out),
            Part::Emote { name, .. } => out.push_str(name),
            Part::Break => out.push(' '),
        }
    }
}

/// Parts as lines, each beginning with `rest` but the first with `first`.
fn led(parts: &[Part], [first, rest]: [&str; 2], style: Style, open: bool, width: usize, out: &mut Vec<Line<'static>>) {
    let mut lines = vec![Vec::new()];
    add(parts, style, open, &mut lines);
    let mut lead = first;
    for mut line in lines.iter().flat_map(|line| wrap(line, width.saturating_sub(first.width()), true)) {
        if !lead.is_empty() {
            line.spans.insert(0, Span::styled(lead.to_owned(), DIM));
        }
        out.push(line);
        lead = rest;
    }
}

/// What a text says. With `open` its spoilers show.
pub fn said(text: &str, style: Style, open: bool, width: usize) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    blocks(text::parse(text), style, open, width, &mut out);
    out
}

fn blocks(all: Vec<Block>, style: Style, open: bool, width: usize, out: &mut Vec<Line<'static>>) {
    for block in all {
        match block {
            Block::Text(parts) => led(&parts, ["", ""], style, open, width, out),
            Block::Quote(parts) => led(&parts, ["▎ ", "▎ "], style.fg(Color::Indexed(250)), open, width, out),
            Block::List(items) => items.iter().for_each(|parts| led(parts, ["• ", "  "], style, open, width, out)),
            // Only posts have these, and there are none here.
            Block::Heading(_, parts) => led(&parts, ["", ""], style.add_modifier(Modifier::BOLD), open, width, out),
            Block::Numbers(first, items) => items.iter().zip(first..).for_each(|(parts, at)| led(parts, [&format!("{at}. "), "   "], style, open, width, out)),
            Block::Rule => out.push(Line::styled("─".repeat(width.min(20)), EDGE)),
            Block::Quoted(inside) => blocks(inside, style.fg(Color::Indexed(250)), open, width, out),
            // A picture made of letters would fall apart if it broke between words.
            Block::Code { text, .. } => out.extend(text.lines().flat_map(|line| wrap(&[(words::clean(line), style.fg(Color::Indexed(180)))], width, false))),
        }
    }
}

/// This device couldn't read it.
pub fn is_closed(message: &Message) -> bool {
    message.secret.as_ref().is_some_and(|secret| !secret.is_open())
}

/// What there is to know for drawing messages.
pub struct Look<'a> {
    pub width: usize,
    /// One line for each, as on IRC.
    pub compact: bool,
    /// This person's full name, and their roles here.
    pub me: &'a str,
    pub roles: &'a [Id],
    /// What someone is called here.
    pub called: &'a dyn Fn(&str) -> String,
    pub blocked: &'a BTreeSet<String>,
    /// Covered by this person for themselves.
    pub covered: &'a BTreeSet<Id>,
    pub picked: Option<Id>,
    /// What a message answers, if it is known.
    pub about: &'a dyn Fn(Id) -> Option<Message>,
}

pub fn when(at: i64) -> DateTime<Local> {
    Local.timestamp_millis_opt(at).single().unwrap_or_default()
}

/// Messages of one person this close to each other stand under one name.
const TOGETHER: i64 = 5 * 60 * 1000;

impl Look<'_> {
    fn writer(&self, message: &Message) -> String {
        message.hook.as_ref().map_or_else(|| (self.called)(&message.by), |hook| format!("{} (bot)", words::clean(&hook.name)))
    }

    /// Whether someone wanted it out of sight.
    fn hides(&self, message: &Message) -> Option<&'static str> {
        if self.blocked.contains(&message.by) {
            Some("From someone you blocked. Pick it to read it.")
        } else if (message.marks.nsfw && message.by != self.me) || self.covered.contains(&message.id) {
            Some("NSFW. Pick it to see it.")
        } else {
            None
        }
    }

    fn short(&self, message: &Message) -> String {
        if message.deleted {
            return "a deleted message".into();
        }
        if is_closed(message) || self.hides(message).is_some() {
            return "…".into();
        }
        match (text::plain(&message.text), message.files.first()) {
            (text, Some(file)) if text.trim().is_empty() => format!("[{}]", words::clean(&file.name)),
            (text, _) => words::clean(&text),
        }
    }

    /// A message under the one before it.
    pub fn message(&self, shown: &Shown, before: Option<&Shown>) -> Vec<Line<'static>> {
        let Shown { message, sending, failed, doubt, .. } = shown;
        let picked = self.picked == Some(message.id);
        let time = when(message.at);
        let mut out = Vec::new();
        if before.is_none_or(|before| when(before.message.at).date_naive() != time.date_naive()) {
            out.push(Line::styled(format!("── {} ──", time.format("%A, %-d %B %Y")), EDGE));
        }
        let writer = self.writer(message);
        let named = Style::new().fg(words::colour(&message.by)).add_modifier(Modifier::BOLD);
        let follows = before.is_some_and(|before| before.message.by == message.by && before.message.hook == message.hook && !before.message.deleted && text::doing(&before.message.text).is_none() && (0..TOGETHER).contains(&(message.at - before.message.at)));
        let style = if *sending { DIM } else { Style::new() };
        let answers = message.reply.map(|reply| (self.about)(reply).map_or_else(|| "an older message".into(), |to| format!("{}: {}", self.writer(&to), self.short(&to))));

        // The edge on the left says which one is picked, and which are for this person.
        let edge = if picked {
            Span::styled("▌", ACCENT)
        } else if message.by != self.me && !message.deleted && message.mentions.is_for(self.me, self.roles) {
            Span::styled("▌", WARN)
        } else {
            Span::raw(" ")
        };
        let width = self.width.saturating_sub(1);
        let mut lines: Vec<Line<'static>> = Vec::new();

        let doing = text::doing(&message.text).filter(|_| !message.deleted);
        let indent = if self.compact { 0 } else { 2 };
        let mut body = self.body(message, doing.unwrap_or(&message.text), style, picked, width - indent.min(width));
        let edited = (message.edited && !message.deleted).then(|| Span::styled(" (edited)", DIM));
        let clock = time.format("%H:%M").to_string();
        // What someone does goes on behind their name.
        if self.compact || doing.is_some() {
            if let Some(answers) = answers {
                lines.push(Line::styled(words::cut(&format!("      ↳ {answers}"), width), DIM));
            }
            let mut head = if self.compact { vec![Span::styled(format!("{clock} "), DIM)] } else { Vec::new() };
            head.extend(if doing.is_some() { vec![Span::styled(format!("* {writer} "), named)] } else { vec![Span::styled("<", DIM), Span::styled(writer, named), Span::styled("> ", DIM)] });
            // The text goes on behind the name.
            let mut all: Pieces = head.into_iter().map(|span| (span.content.into_owned(), span.style)).collect();
            let inline = text::parse(&message.text).iter().all(|block| matches!(block, Block::Text(_)));
            if inline && let Some(first) = (!body.is_empty()).then(|| body.remove(0)) {
                all.extend(first.spans.into_iter().map(|span| (span.content.into_owned(), span.style)));
            }
            lines.extend(wrap(&all, width, true));
            lines.extend(body);
        } else {
            if !follows || answers.is_some() {
                let mut head = vec![Span::styled(writer, named), Span::styled(format!("  {clock}"), DIM)];
                if message.marks.pinned {
                    head.push(Span::styled("  pinned", DIM));
                }
                lines.push(Line::from(head));
            }
            if let Some(answers) = answers {
                lines.push(Line::styled(words::cut(&format!("  ↳ {answers}"), width), DIM));
            }
            for mut line in body {
                line.spans.insert(0, Span::raw("  "));
                lines.push(line);
            }
        }
        if let (Some(edited), Some(last)) = (edited, lines.last_mut()) {
            if last.width() + edited.width() <= width { last.spans.push(edited) } else { lines.push(Line::from(edited)) }
        }
        let lead = " ".repeat(indent);
        lines.extend(self.marks(message).into_iter().flat_map(|pieces| wrap(&pieces, width - indent.min(width), true)).map(|mut line| {
            line.spans.insert(0, Span::raw(lead.clone()));
            line
        }));
        if *doubt {
            lines.push(Line::styled(format!("{lead}⚠ This may not be from {}: it isn't signed with a key of theirs.", self.writer(message)), WARN));
        }
        if let Some(why) = failed {
            lines.push(Line::styled(words::cut(&format!("{lead}✗ Not sent. {}", words::why(*why)), width), WARN));
        }
        out.extend(lines.into_iter().map(|mut line| {
            line.spans.insert(0, edge.clone());
            line
        }));
        out
    }

    fn body(&self, message: &Message, text: &str, style: Style, picked: bool, width: usize) -> Vec<Line<'static>> {
        if message.deleted {
            return vec![Line::styled("deleted", DIM.add_modifier(Modifier::ITALIC))];
        }
        if is_closed(message) {
            return vec![Line::styled("🔒 This device can't open it.", DIM)];
        }
        if let Some(why) = self.hides(message).filter(|_| !picked) {
            return vec![Line::styled(why, DIM.add_modifier(Modifier::ITALIC))];
        }
        let mut out = said(text, style, picked, width);
        for file in &message.files {
            let name = if file.voice.is_some() { "voice message".into() } else { words::clean(&file.name) };
            out.push(Line::from(vec![Span::styled(format!("[{}]", words::cut(&name, width.saturating_sub(20))), Style::new().fg(Color::Indexed(75))), Span::styled(format!(" {}{}", size(file.size), if file.spoiler { ", a spoiler" } else { "" }), DIM)]));
        }
        for embed in message.embeds.iter().filter(|embed| !embed.title.is_empty()) {
            out.push(Line::styled(words::cut(&format!("▎ {}", words::clean(&embed.title)), width), DIM));
        }
        out
    }

    /// A poll's answers, reactions, and what there is in a thread.
    fn marks(&self, message: &Message) -> Vec<Pieces> {
        if message.deleted {
            return Vec::new();
        }
        let mut out = Vec::new();
        if let Some(poll) = message.marks.poll.as_ref().filter(|poll| !poll.is_sealed()) {
            let hidden = poll.hidden && !poll.ended;
            for (at, option) in poll.options.iter().enumerate() {
                let votes = poll.votes.get(at).map(Vec::as_slice).unwrap_or_default();
                let mine = votes.iter().any(|name| name == self.me);
                let count = if hidden { String::new() } else { format!("  {}", votes.len()) };
                out.push(vec![(format!("{} {}. {}{count}", if mine { "◉" } else { "○" }, at + 1, words::clean(option)), if mine { ACCENT } else { Style::new() })]);
            }
            out.push(vec![(if poll.ended { "The poll has ended." } else if poll.most > 1 { "A poll: pick it, then 1 to 9 to vote for any that fit." } else { "A poll: pick it, then 1 to 9 to vote." }.into(), DIM)]);
        }
        if !message.marks.reactions.is_empty() {
            out.push(message.marks.reactions.iter().flat_map(|reaction| {
                let mine = reaction.by.iter().any(|name| name == self.me);
                [(format!("{} {}", words::clean(&reaction.what), reaction.by.len()), if mine { ACCENT } else { DIM }), ("  ".into(), DIM)]
            }).collect());
        }
        if let Some(replies) = message.marks.replies {
            out.push(vec![(format!("💬 {} in its thread", replies.count), DIM)]);
        }
        out
    }
}

pub fn size(bytes: u64) -> String {
    match bytes {
        0..1_000 => format!("{bytes} B"),
        1_000..1_000_000 => format!("{} KB", bytes / 1_000),
        _ => format!("{:.1} MB", bytes as f64 / 1e6),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn texts(lines: &[Line]) -> Vec<String> {
        lines.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn lines_break_between_words() {
        let wrapped = |text: &str, width, words| texts(&wrap(&[(text.into(), Style::new())], width, words));
        assert_eq!(wrapped("naps are good", 8, true), ["naps are", "good"]);
        assert_eq!(wrapped("naps  are", 5, true), ["naps ", "are"]);
        assert_eq!(wrapped("abcdefgh ij", 5, true), ["abcde", "fgh", "ij"]);
        assert_eq!(wrapped("猫猫猫", 5, true), ["猫猫", "猫"]);
        assert_eq!(wrapped(" a  b", 4, false), [" a  ", "b"]);
        assert_eq!(wrapped("", 5, true), [""]);
        // Nothing fits, and it ends all the same.
        assert!(!wrapped("👩‍🚀👩‍🚀", 0, true).is_empty());
    }

    #[test]
    fn marks_become_styles() {
        let emote = format!("<:nap:{}>", "a".repeat(64));
        let lines = said(&format!("**bold** ||secret|| {emote}\n> quoted\n- one\n- two\n```\n /\\_/\\\n( o.o )\n```"), Style::new(), false, 40);
        assert_eq!(texts(&lines), ["bold ▒▒▒▒▒▒ :nap:", "▎ quoted", "• one", "• two", " /\\_/\\", "( o.o )"]);
        assert!(lines[0].spans[0].style.add_modifier.contains(Modifier::BOLD));
        assert_eq!(texts(&said("||secret||", Style::new(), true, 40)), ["secret"]);
        // A link that says something else shows where it goes.
        assert_eq!(texts(&said("[bank](https://evil.example)", Style::new(), false, 60)), ["bank (https://evil.example)"]);
        assert_eq!(texts(&said("a\u{1b}[2Jb", Style::new(), false, 60)), ["a[2Jb"]);
    }
}
