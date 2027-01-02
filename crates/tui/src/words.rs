//! How things are said.
use purrlor_core::{Called, protocol::{Code, Failure, Id, Space}};
use ratatui::style::Color;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub fn why(code: Code) -> &'static str {
    match code {
        Code::BadRequest => "That can't be done like this.",
        Code::SignedOut => "You are signed out.",
        Code::StepUp | Code::NeedsSecond => "This server asks for a second sign-in step. Set one up on its website first.",
        Code::Forbidden => "You aren't allowed to do that.",
        Code::NotFound => "That isn't there any more.",
        Code::BlockedWord => "There is a word in it that isn't allowed here.",
        Code::Conflict => "That doesn't fit with how things are now.",
        Code::TooLarge => "That is too long or too much.",
        Code::SlowDown => "Too many tries. Wait a moment.",
        Code::HomeOffline => "The server can't be reached.",
        Code::TooOld => "This version is too old for the server. Get the newest purrlor-tui.",
        Code::ServerError | Code::Unknown => "Something went wrong on the server.",
    }
}

pub fn failure(failure: &Failure) -> String {
    match (failure.code, failure.wait, &failure.reference) {
        (Code::SlowDown, Some(wait), _) => format!("Too many tries. Try again in {wait} s."),
        (code, _, Some(reference)) => format!("{} Reference: {reference}", why(code)),
        (code, ..) => why(code).into(),
    }
}

/// Text from others as a terminal may have it. Nothing in it moves the cursor, changes colours or turns the
/// direction of what comes after it.
pub fn clean(text: &str) -> String {
    text.chars().filter_map(|letter| match letter {
        '\t' => Some(' '),
        '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}' => None,
        letter if letter.is_control() => None,
        letter => Some(letter),
    }).collect()
}

/// Someone's name, without the server if that is ours. Someone of another one keeps theirs, or they could pass for
/// the one here who is called the same.
pub fn short(name: &str, home: &str) -> String {
    let name = name.strip_prefix('@').unwrap_or(name);
    clean(match name.split_once(':') {
        Some((own, server)) if home.is_empty() || server == home => own,
        _ => name,
    })
}

/// What a DM is called: its name if it has one, or who else is in it.
pub fn title(space: &Space, me: Id, called: &Called) -> String {
    if !space.name.is_empty() {
        return clean(&space.name);
    }
    let mut others: Vec<String> = space.dm.iter().flat_map(|dm| &dm.people).filter(|person| person.id != me).map(|person| clean(&called.name(&person.name))).collect();
    others.sort_unstable();
    if others.is_empty() { "Only you".into() } else { others.join(", ") }
}

const COLOURS: [u8; 12] = [203, 209, 214, 149, 114, 79, 81, 75, 111, 141, 177, 212];

/// Always the same one for the same name.
pub fn colour(name: &str) -> Color {
    let hash = name.bytes().fold(7_u32, |hash, byte| hash.wrapping_mul(31).wrapping_add(byte.into()));
    Color::Indexed(COLOURS[hash as usize % COLOURS.len()])
}

/// At most this many columns of it.
pub fn cut(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.into();
    }
    let mut out = String::new();
    let mut taken = 1;
    for letter in text.graphemes(true) {
        taken += letter.width();
        if taken > width {
            break;
        }
        out.push_str(letter);
    }
    if width > 0 {
        out.push('…');
    }
    out
}

/// How well a channel fits what was typed, if it does: letters in their order, best next to each other and early.
pub fn fits(name: &str, typed: &str) -> Option<usize> {
    let name: Vec<char> = name.to_lowercase().chars().collect();
    let (mut at, mut cost) = (0, 0);
    for letter in typed.to_lowercase().chars().filter(|letter| !letter.is_whitespace()) {
        let skipped = name[at..].iter().position(|there| *there == letter)?;
        cost += skipped * 4;
        at += skipped + 1;
    }
    Some(cost + name.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_from_others_steers_the_terminal() {
        assert_eq!(clean("a\u{1b}[2Jb\u{7}\u{9b}31m\u{202e}c\td"), "a[2Jb31mc d");
        assert_eq!(short("@evil\u{1b}]0;x\u{7}:purr.example", "purr.example"), "evil]0;x");
    }

    #[test]
    fn names_say_where_from() {
        assert_eq!(short("@mochi:purr.example", "purr.example"), "mochi");
        assert_eq!(short("@mochi:other.example", "purr.example"), "mochi:other.example");
    }

    #[test]
    fn texts_are_cut_by_columns() {
        assert_eq!((cut("mochi", 5), cut("mochi", 4), cut("猫猫猫", 5), cut("x", 0)), ("mochi".into(), "moc…".into(), "猫猫…".into(), String::new()));
    }

    #[test]
    fn the_nearest_channel_is_first() {
        assert!(fits("general", "gen") < fits("garden-angle", "gen"));
        assert!(fits("Nap Zone", "nz").is_some());
        assert_eq!(fits("general", "xyz"), None);
    }
}
