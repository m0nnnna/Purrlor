//! What a message's text means: a small part of Markdown, the same in every app. There is no HTML in it, so
//! nothing someone writes can be more than text on a page.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Text(Vec<Span>),
    Quote(Vec<Span>),
    List(Vec<Vec<Span>>),
    Code { language: String, text: String },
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
    /// `to` always starts with `http://` or `https://`.
    Link { to: String, text: Vec<Span> },
    Break,
}

/// Marks inside marks inside marks: deeper than this they are text.
const DEPTH: usize = 6;

/// The text in one line without its marks, for a preview. A spoiler stays hidden.
pub fn plain(text: &str) -> String {
    fn add(spans: &[Span], to: &mut String) {
        for span in spans {
            match span {
                Span::Text(text) | Span::Code(text) => to.push_str(text),
                Span::Bold(spans) | Span::Italic(spans) | Span::Strike(spans) | Span::Link { text: spans, .. } => add(spans, to),
                Span::Spoiler(_) => to.push('…'),
                Span::Break => to.push(' '),
            }
        }
    }
    let mut line = String::new();
    for block in parse(text) {
        if !line.is_empty() {
            line.push(' ');
        }
        match block {
            Block::Text(spans) | Block::Quote(spans) => add(&spans, &mut line),
            Block::List(items) => items.iter().enumerate().for_each(|(at, spans)| {
                line.push_str(if at == 0 { "" } else { ", " });
                add(spans, &mut line);
            }),
            Block::Code { text, .. } => line.push_str(&text.replace('\n', " ")),
        }
    }
    line
}

pub fn parse(text: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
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
            b'h' if !word_before => link(rest).map(|to| (Span::Link { to: to.into(), text: vec![Span::Text(to.into())] }, to.len())),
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
    let to = &rest[..end];
    if name.contains(['[', '\n']) || link(to) != Some(to) {
        return None;
    }
    // A link inside a link would say one thing and go to another.
    let name = spans(name, depth + 1);
    let name = if name.iter().any(|span| matches!(span, Span::Link { .. })) { vec![Span::Text(to.into())] } else { name };
    Some((Span::Link { to: to.into(), text: name }, middle + 2 + end + 1))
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
        let link = |to: &str| Link { to: to.into(), text: vec![t(to)] };
        assert_eq!(one("see https://a.example/x_y_z?q=1, ok"), [t("see "), link("https://a.example/x_y_z?q=1"), t(", ok")]);
        assert_eq!(one("(https://a.example/b_(c))"), [t("("), link("https://a.example/b_(c)"), t(")")]);
        assert_eq!(one("[*cat*](https://a.example)"), [Link { to: "https://a.example".into(), text: vec![Italic(vec![t("cat")])] }]);
        assert_eq!(one("[https://bank.example](https://evil.example)"), [link("https://evil.example")]);
        assert_eq!(one("xhttps://a.example"), [t("xhttps://a.example")]);
    }

    #[test]
    fn blocks() {
        let code = |language: &str, text: &str| Block::Code { language: language.into(), text: text.into() };
        assert_eq!(parse("```rust\nlet *a*;\n\n```\nafter"), [code("rust", "let *a*;\n"), Block::Text(vec![t("after")])]);
        assert_eq!(parse("```\nnever closed"), [Block::Text(vec![t("```"), Break, t("never closed")])]);
        assert_eq!(parse("> a\n> b\nc"), [Block::Quote(vec![t("a"), Break, t("b")]), Block::Text(vec![t("c")])]);
        assert_eq!(parse("- a\n- **b**"), [Block::List(vec![vec![t("a")], vec![Bold(vec![t("b")])]])]);
        assert_eq!(parse(""), []);
    }

    #[test]
    fn in_one_line() {
        assert_eq!(super::plain("**hi** _you_\nsee ||the end|| `x`\n- a\n- b\n```\n1\n2\n```"), "hi you see … x a, b 1 2");
    }

    /// The worst someone can put in a message is read quickly, and nothing cuts a letter in half.
    #[test]
    fn nothing_is_slow_or_breaks() {
        let start = std::time::Instant::now();
        for piece in ["*", "_", "**a", "*a ", "~~", "||", "`", "[", "[a](", "> ", "- ", "```\n", "**_~~||", "é*", "🐈_", "https://a", "*a**", "\\"] {
            parse(&piece.repeat(8000 / piece.chars().count()));
        }
        assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    }
}
