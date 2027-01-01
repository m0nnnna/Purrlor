//! What people are called, and that nobody passes for someone else by it (`docs/protocol.md`, "What people are called").
//! Only ever for showing: whatever is done goes by the account.
use std::{borrow::Cow, collections::{HashMap, HashSet}, sync::Arc};

/// An account's name as it is written: without the `@`, and without the server if that is `home`. Someone of another
/// server keeps theirs, or they could pass for the one here who is called the same.
pub fn handle<'a>(name: &'a str, home: &str) -> &'a str {
    let name = name.strip_prefix('@').unwrap_or(name);
    match name.split_once(':') {
        Some((own, server)) if home.is_empty() || server == home => own,
        _ => name,
    }
}

/// Letters that take no room and that nobody sees, or that turn the direction of what comes after them. Those that join
/// letters and emoji are seen by what they do.
fn is_hidden(letter: char) -> bool {
    letter.is_control() || matches!(letter, '\u{ad}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{180e}' | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{feff}' | '\u{ffa0}' | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e001f}')
}

/// What someone calls themselves, as it is shown. Empty if there is nothing to see.
pub fn visible(called: &str) -> Cow<'_, str> {
    let called = called.trim();
    if called.contains(is_hidden) {
        Cow::Owned(called.chars().filter(|letter| !is_hidden(*letter)).collect::<String>().trim().to_owned())
    } else {
        Cow::Borrowed(called)
    }
}

/// The same for names that look the same: without capitals, spaces, what can't be seen, and accents on top of letters.
pub fn alike(called: &str) -> String {
    let skipped = |letter: &char| !(letter.is_whitespace() || is_hidden(*letter) || matches!(letter, '\u{300}'..='\u{36f}' | '\u{200c}' | '\u{200d}' | '\u{fe00}'..='\u{fe0f}'));
    called.chars().filter(skipped).flat_map(char::to_lowercase).filter(skipped).collect()
}

/// A name with the account's behind it.
pub fn both(called: &str, name: &str, home: &str) -> String {
    format!("{called} (@{})", handle(name, home))
}

/// Whether a name could be taken for an account's, or for one with an account's behind it.
pub fn poses(called: &str) -> bool {
    called.contains(['@', '＠', '﹫'])
}

/// How someone is named where there is nobody to tell them apart from: both ways, unless it is the same.
pub fn full(called: &str, name: &str, home: &str) -> String {
    let (called, handle) = (visible(called), handle(name, home));
    if called.is_empty() || called == handle { handle.into() } else { both(&called, name, home) }
}

/// What people like to be called, by full name. Those who said nothing aren't in it.
pub type Displays = Arc<HashMap<String, String>>;

/// What the people of one place are called. Made once whenever who is there or what they are called changes, so that
/// naming someone beside a message is a look at a table.
#[derive(Debug, Clone, Default)]
pub struct Called {
    home: String,
    displays: Displays,
    /// Those that aren't just called what they like to be: by a name only this place has for them, or with their account behind it.
    other: HashMap<String, String>,
    /// Who is here, by full name.
    here: HashSet<String>,
    /// How they are called and what their accounts are, as [`alike`] has it.
    taken: HashSet<String>,
}

impl Called {
    /// Of these people, each by full name with what only this place calls them, or nothing.
    pub fn new<'a>(people: impl Iterator<Item = (&'a str, &'a str)> + Clone, displays: Displays, home: &str) -> Self {
        // Most are called what their account is, which is nobody else's but on another server, where it says so.
        let mut taken: HashMap<String, u32> = HashMap::new();
        for (name, _) in people.clone() {
            *taken.entry(alike(handle(name, home))).or_default() += 1;
        }
        let here = people.clone().map(|(name, _)| name.to_owned()).collect();
        let mut chosen: Vec<(&str, Cow<str>, String, bool)> = Vec::new();
        for (name, nick) in people {
            let nicked = visible(nick);
            let called = if nicked.is_empty() { displays.get(name).map_or(Cow::Borrowed(""), |display| visible(display)) } else { nicked.clone() };
            if called.is_empty() {
                continue;
            }
            let key = alike(&called);
            // One's own account's name, written nicer, is nobody else's.
            if key != alike(handle(name, home)) {
                *taken.entry(key.clone()).or_default() += 1;
            }
            chosen.push((name, called, key, !nicked.is_empty()));
        }
        let mut other = HashMap::new();
        for (name, called, key, nicked) in chosen {
            if poses(&called) || taken.get(&key).is_some_and(|count| *count > 1) {
                other.insert(name.to_owned(), both(&called, name, home));
            } else if nicked || displays.get(name).is_none_or(|display| *display != called) {
                other.insert(name.to_owned(), called.into_owned());
            }
        }
        let taken = taken.into_keys().collect();
        Self { home: home.into(), here, other, taken, displays }
    }

    /// Where it isn't known who is there. There are no two to tell apart.
    pub fn anywhere(displays: Displays, home: &str) -> Self {
        Self { home: home.into(), displays, ..Self::default() }
    }

    /// What someone likes to be called, as they wrote it, or nothing.
    pub fn likes(&self, name: &str) -> &str {
        self.displays.get(name).map_or("", String::as_str)
    }

    /// An account's name as it is written here.
    pub fn handle<'a>(&self, name: &'a str) -> &'a str {
        handle(name, &self.home)
    }

    /// What someone is called, by their full name.
    pub fn name<'a>(&'a self, name: &'a str) -> Cow<'a, str> {
        if let Some(other) = self.other.get(name) {
            return Cow::Borrowed(other);
        }
        let account = handle(name, &self.home);
        let Some(display) = self.displays.get(name) else { return Cow::Borrowed(account) };
        let shown = visible(display);
        if shown.is_empty() {
            return Cow::Borrowed(account);
        }
        // Somebody who wrote here and has left isn't among those who were compared.
        let taken = || !self.here.is_empty() && !self.here.contains(name) && self.taken.contains(&alike(&shown));
        if poses(&shown) || taken() { Cow::Owned(both(&shown, name, &self.home)) } else { shown }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: &str = "purr.example";

    fn displays(all: &[(&str, &str)]) -> Displays {
        Arc::new(all.iter().map(|(name, display)| (format!("@{name}"), (*display).to_owned())).collect())
    }

    fn names(people: &[(&str, &str)], all: &[(&str, &str)], of: &[&str]) -> Vec<String> {
        let people: Vec<(String, &str)> = people.iter().map(|(name, nick)| (format!("@{name}"), *nick)).collect();
        let called = Called::new(people.iter().map(|(name, nick)| (name.as_str(), *nick)), displays(all), HOME);
        of.iter().map(|name| called.name(&format!("@{name}")).into_owned()).collect()
    }

    #[test]
    fn the_name_here_goes_first_then_the_one_they_like_then_the_account() {
        let people = [("luna:purr.example", "Moon"), ("mochi:purr.example", ""), ("tofu:purr.example", ""), ("miso:meow.example", "")];
        let likes = [("luna:purr.example", "Luna Cat"), ("mochi:purr.example", "Mochi!"), ("miso:meow.example", "\u{200b}")];
        assert_eq!(names(&people, &likes, &["luna:purr.example", "mochi:purr.example", "tofu:purr.example", "miso:meow.example", "gone:purr.example"]), ["Moon", "Mochi!", "tofu", "miso:meow.example", "gone"]);
    }

    #[test]
    fn nobody_passes_for_someone_else() {
        let people = [("luna:purr.example", ""), ("mochi:purr.example", ""), ("tofu:purr.example", "luna cat"), ("eve:purr.example", ""), ("sly:purr.example", ""), ("nice:purr.example", "")];
        let likes = [("luna:purr.example", "Luna Cat"), ("eve:purr.example", "M\u{200b}ochi"), ("sly:purr.example", "Tofu (@tofu)"), ("nice:purr.example", "Nice"), ("left:purr.example", "MOCHI"), ("old:purr.example", "Old")];
        assert_eq!(
            names(&people, &likes, &["luna:purr.example", "tofu:purr.example", "mochi:purr.example", "eve:purr.example", "sly:purr.example", "nice:purr.example", "left:purr.example", "old:purr.example"]),
            ["Luna Cat (@luna)", "luna cat (@tofu)", "mochi", "Mochi (@eve)", "Tofu (@tofu) (@sly)", "Nice", "MOCHI (@left)", "Old"],
        );
        // Without knowing who is there, a name still can't bring an account's with it.
        assert_eq!(Called::anywhere(displays(&[("sly:x", "Tofu (@tofu)")]), "x").name("@sly:x"), "Tofu (@tofu) (@sly)");
    }

    /// What a Space of 5,000 costs when someone's name changes, and what it costs to name whoever wrote a message.
    /// `cargo test --release -p purrlor-protocol cost -- --ignored --nocapture`
    #[test]
    #[ignore = "measures"]
    fn cost() {
        let all: Vec<(String, &str)> = (0..5000).map(|n| (format!("@cat{n}:{HOME}"), if n % 5 == 0 { "Somebody" } else { "" })).collect();
        let likes: Displays = Arc::new((0..5000).filter(|n| n % 2 == 0).map(|n| (format!("@cat{n}:{HOME}"), format!("Cat Number {n}"))).collect());
        let start = std::time::Instant::now();
        let make = || Called::new(all.iter().map(|(name, nick)| (name.as_str(), *nick)), likes.clone(), HOME);
        let mut called = make();
        for _ in 1..100 {
            called = std::hint::black_box(make());
        }
        println!("everyone: {:?}", start.elapsed() / 100);
        let start = std::time::Instant::now();
        let length: usize = (0..1_000_000).map(|n| called.name(&all[n % 5000].0).len()).sum();
        println!("one: {:?} ({length})", start.elapsed() / 1_000_000);
    }

    #[test]
    fn an_account_is_written_without_our_own_server() {
        assert_eq!((handle("@luna:purr.example", "purr.example"), handle("@luna:meow.example", "purr.example"), handle("@luna:meow.example", "")), ("luna", "luna:meow.example", "luna"));
    }

    #[test]
    fn what_cannot_be_seen_is_not_shown() {
        assert_eq!(visible(" Luna\u{202e} Cat\u{200b}\n"), "Luna Cat");
        assert_eq!(visible("\u{200b}\u{3164} "), "");
        // A family is one emoji, and stays one.
        assert_eq!(visible("👩\u{200d}🚀"), "👩\u{200d}🚀");
    }

    #[test]
    fn names_that_look_the_same_are() {
        for other in ["mochi", "MOCHI", "Mo chi", "Mo\u{200b}chi", "M\u{200d}ochi", "Mochi\u{301}"] {
            assert_eq!(alike(other), "mochi", "{other:?}");
        }
        assert_ne!(alike("Mochi"), alike("Mocha"));
        assert_eq!(alike("İstanbul"), alike("istanbul"));
    }

    #[test]
    fn a_name_alone_has_the_account_behind_it() {
        let named = |called| full(called, "@luna:purr.example", "purr.example");
        assert_eq!((named("Luna Cat"), named("luna"), named(" ")), ("Luna Cat (@luna)".into(), "luna".into(), "luna".into()));
    }
}
