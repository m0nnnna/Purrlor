//! What a message's text means, and how an emote is written in the box one types in. The reading itself is in
//! the protocol, so that the server finds the same links as the apps draw.
use purrlor_protocol::{Emote, hash_of};

pub use purrlor_protocol::text::*;

/// Calls `change` on each stretch that isn't code, and keeps code as it is.
fn outside_code(text: &str, mut change: impl FnMut(&str) -> String) -> String {
    let mut out = String::with_capacity(text.len());
    let mut block = false;
    for line in text.split_inclusive('\n') {
        if !block && fenced(line).is_some() {
            out.push_str(line);
        } else if line.starts_with("```") {
            block = !block;
            out.push_str(line);
        } else if block {
            out.push_str(line);
        } else {
            // Every second piece is between backticks.
            let pieces: Vec<&str> = line.split('`').collect();
            for (at, piece) in pieces.iter().enumerate() {
                if at > 0 {
                    out.push('`');
                }
                if at % 2 == 1 && at + 1 < pieces.len() { out.push_str(piece) } else { out.push_str(&change(piece)) }
            }
        }
    }
    out
}

/// Turns `:name:` into `<:name:hash>` for the emotes there are. What is written that way already stays.
pub fn with_emotes(text: &str, emotes: &[Emote]) -> String {
    outside_code(text, |piece| {
        let mut out = String::new();
        let mut rest = piece;
        while let Some(colon) = rest.find(':') {
            let (before, after) = rest.split_at(colon);
            out.push_str(before);
            let name = after[1..].find(':').map(|end| &after[1..=end]);
            match name.and_then(|name| emotes.iter().find(|emote| emote.name == name)) {
                // Not one that is inside `<:name:hash>`.
                Some(emote) if !out.ends_with('<') => {
                    out.push_str(&format!("<:{}:{}>", emote.name, hash_of(&emote.media)));
                    rest = &after[emote.name.len() + 2..];
                }
                _ => {
                    out.push(':');
                    rest = &after[1..];
                }
            }
        }
        out.push_str(rest);
        out
    })
}

/// The other way, for a message that is edited.
pub fn without_emotes(text: &str, emotes: &[Emote]) -> String {
    let mut out = text.to_owned();
    for emote in emotes {
        out = out.replace(&format!("<:{}:{}>", emote.name, hash_of(&emote.media)), &format!(":{}:", emote.name));
    }
    out
}

/// A mention someone has begun at the end of what they are writing: what follows the `@`, which may be nothing yet.
pub fn mention_begun(text: &str) -> Option<&str> {
    let at = text.rfind('@')?;
    let (before, begun) = (&text[..at], &text[at + 1..]);
    let alone = before.is_empty() || before.ends_with(|c: char| c.is_whitespace() || c == '(');
    (alone && begun.len() <= 64 && !begun.contains(char::is_whitespace)).then_some(begun)
}

/// The name someone has begun to write at the end of this, such as `na` of `hi :na`.
pub fn emote_begun(text: &str) -> Option<&str> {
    let colon = text.rfind(':')?;
    let (before, begun) = (&text[..colon], &text[colon + 1..]);
    let alone = before.is_empty() || before.ends_with(char::is_whitespace);
    (alone && begun.len() >= 2 && begun.bytes().all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'_'))).then_some(begun)
}

#[cfg(test)]
mod tests {
    use purrlor_protocol::Id;

    use super::*;

    #[test]
    fn emotes_go_to_their_long_form_and_back() {
        let hash = "1a".repeat(32);
        let emotes = [Emote { id: Id::new(), name: "blep".into(), media: format!("purr.example/{hash}"), used: Default::default() }];
        let long = format!("<:blep:{hash}>");
        assert_eq!(with_emotes(":blep: a::blep: `:blep:` :nope: 10:30", &emotes), format!("{long} a:{long} `:blep:` :nope: 10:30"));
        assert_eq!(with_emotes("```:blep:```\n:blep:", &emotes), format!("```:blep:```\n{long}"));
        assert_eq!(with_emotes("```\n:blep:\n```\nit's ` :blep:", &emotes), format!("```\n:blep:\n```\nit's ` {long}"));
        assert_eq!(with_emotes(&long, &emotes), long);
        assert_eq!(without_emotes(&format!("hi {long}"), &emotes), "hi :blep:");
        assert_eq!((emote_begun("hi :bl"), emote_begun("hi:bl"), emote_begun(":b"), emote_begun(":bl ")), (Some("bl"), None, None, None));
    }

    #[test]
    fn a_mention_is_begun() {
        assert_eq!((mention_begun("@"), mention_begun("hi @lu"), mention_begun("(@lu")), (Some(""), Some("lu"), Some("lu")));
        assert_eq!((mention_begun("a@lu"), mention_begun("@lu "), mention_begun("hi")), (None, None, None));
    }
}
