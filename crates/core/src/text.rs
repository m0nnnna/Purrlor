//! What a message's text means, and how an emote is written in the box one types in. The reading itself is in
//! the protocol, so that the server finds the same links as the apps draw.
use purrlor_protocol::{Emote, hash_of, names::Called};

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

/// Writes `@luna` for each `@Luna Cat`, outside code and links: `names` are what people are called, each with their
/// account's name as it is to be written. An account or a role that is called that goes first, and where two people
/// are, it stays as it is: a message says which account is meant, or none.
pub fn with_names(text: &str, names: &[(&str, &str)], roles: &[&str]) -> String {
    if !text.contains('@') {
        return text.to_owned();
    }
    let word = |letter: char| letter.is_alphanumeric() || letter == '_';
    outside_code(text, |piece| {
        let taken = mentions_in(piece, roles);
        let (mut out, mut after) = (String::new(), 0);
        for (at, _) in piece.match_indices('@').take(100) {
            let before = &piece[..at];
            let linked = before.rsplit(char::is_whitespace).next().is_some_and(|start| start.contains("://"));
            if at < after || linked || before.ends_with(|letter| word(letter) || letter == '.' || letter == '-') {
                continue;
            }
            let rest = &piece[at + 1..];
            let fits = |(called, write): &(&str, &str)| same_start(rest, called).filter(|length| !rest[*length..].starts_with(word)).map(|length| (length, (*write).to_owned()));
            let mut found: Vec<(usize, String)> = names.iter().filter_map(fits).collect();
            let Some(longest) = found.iter().map(|(length, _)| *length).max() else { continue };
            // What the server takes it for, if that is somebody.
            let is = taken.iter().find(|(range, _)| range.start == at).filter(|(range, mention)| {
                range.end > at + longest && match mention {
                    Mention::Name(name) => names.iter().any(|(_, write)| write.eq_ignore_ascii_case(name)),
                    _ => true,
                }
            });
            found.retain(|(length, _)| *length == longest);
            found.dedup_by(|a, b| a.1 == b.1);
            if let ([(length, write)], None) = (&found[..], is) {
                out.push_str(&piece[after..=at]);
                out.push_str(write);
                after = at + 1 + length;
            }
        }
        out.push_str(&piece[after..]);
        out
    })
}

/// The same for these people, each by full name with their nickname where it is written, if they have one there.
pub fn with_people<'a>(text: &str, people: impl Iterator<Item = (&'a str, &'a str)>, called: &Called, roles: &[&str]) -> String {
    if !text.contains('@') {
        return text.to_owned();
    }
    let names: Vec<(&str, &str)> = people.flat_map(|(name, nick)| {
        let write = called.handle(name);
        [nick.trim(), called.likes(name).trim(), write].map(|name| (name, write))
    }).filter(|(name, _)| !name.is_empty()).collect();
    with_names(text, &names, roles)
}

/// How well a name fits what someone begins to write, in small letters, and nothing if it doesn't: the lower the better.
pub fn fits(name: &str, begun: &str) -> Option<u8> {
    let name = name.to_lowercase();
    let at = name.find(begun)?;
    let starts = |at: usize| name[..at].chars().next_back().is_none_or(|before| !before.is_alphanumeric());
    Some(match at {
        0 if name.len() == begun.len() => 0,
        0 => 1,
        _ if name.match_indices(begun).any(|(at, _)| starts(at)) => 2,
        _ => 3,
    })
}

/// A mention someone has begun at the end of what they are writing: what follows the `@`, which may be nothing yet.
pub fn mention_begun(text: &str) -> Option<&str> {
    let at = text.rfind('@')?;
    let (before, begun) = (&text[..at], &text[at + 1..]);
    let alone = before.is_empty() || before.ends_with(|c: char| c.is_whitespace() || c == '(');
    (alone && begun.len() <= 64 && !begun.contains(char::is_whitespace)).then_some(begun)
}

/// The name of an emote or emoji someone has begun to write at the end of this, such as `na` of `hi :na`.
pub fn emote_begun(text: &str) -> Option<&str> {
    let colon = text.rfind(':')?;
    let (before, begun) = (&text[..colon], &text[colon + 1..]);
    let alone = before.is_empty() || before.ends_with(char::is_whitespace);
    (alone && begun.len() >= 2 && begun.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"_+-".contains(&byte))).then_some(begun)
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
    fn what_people_are_called_becomes_their_account() {
        let names = [("Luna Cat", "luna"), ("luna", "luna"), ("Luna", "moon"), ("moon", "moon"), ("Mods", "eve"), ("eve", "eve"), ("Twin", "a"), ("a", "a"), ("Twin", "b:other.ex"), ("b:other.ex", "b:other.ex"), ("🐈 Éclair (she)", "ec"), ("ec", "ec"), ("everyone", "sly")];
        let named = |text: &str| with_names(text, &names, &["Mods"]);
        assert_eq!(named("hi @luna cat, @LUNA CAT!"), "hi @luna, @luna!");
        // An account goes before what someone else calls themselves, and so do roles and everyone.
        assert_eq!(named("@Luna @mods @everyone @moon"), "@Luna @mods @everyone @moon");
        assert_eq!(named("@Twin and @b:other.ex"), "@Twin and @b:other.ex");
        assert_eq!(named("(@🐈 éclair (she)) *@Luna Cat*"), "(@ec) *@luna*");
        for same in ["`@Luna Cat`", "```\n@Luna Cat\n```", "https://a.example/@Luna Cat", "me@Luna Cat", "@Luna Cats", "@", "@nobody here", ""] {
            assert_eq!(named(same), if same == "@Luna Cats" { "@Luna Cats" } else { same });
        }
        assert_eq!(with_names("@Luna", &[("Luna", "moon"), ("moon", "moon")], &[]), "@moon");
    }

    #[test]
    fn the_best_fit_is_first() {
        assert_eq!([fits("Luna", "luna"), fits("Luna Cat", "lu"), fits("The Luna", "lu"), fits("Saluna", "lu"), fits("Mochi", "lu"), fits("x", "")], [Some(0), Some(1), Some(2), Some(3), None, Some(1)]);
    }

    #[test]
    fn a_mention_is_begun() {
        assert_eq!((mention_begun("@"), mention_begun("hi @lu"), mention_begun("(@lu")), (Some(""), Some("lu"), Some("lu")));
        assert_eq!((mention_begun("a@lu"), mention_begun("@lu "), mention_begun("hi")), (None, None, None));
    }
}
