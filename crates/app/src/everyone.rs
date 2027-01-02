//! What the server has for everyone: emotes that can be used anywhere, and the badges behind people's names. It is
//! kept between visits, and asked for after everything else. `docs/protocol.md`, "For everyone".
use std::{cell::RefCell, collections::{HashMap, HashSet}, rc::Rc, time::Duration};

use dioxus::prelude::*;
use purrlor_core::{Status, protocol::{Action, Answer, Badge, Directory, Emote, Id, MAX_GIVEN, MAX_SHARED, Query, Used}};
use serde_json::json;

use crate::{emotes::{Add, Image}, state::{App, use_app}, ui::Icon};

/// How often it is asked for again. The server says in a few letters that nothing is new.
const AGAIN: Duration = Duration::from_secs(600);
/// What is on the screen goes first.
const AFTER: Duration = Duration::from_millis(1500);
const NOTE: &str = "for everyone";

#[derive(Default)]
pub struct Everyone {
    mark: String,
    pub emotes: Vec<Emote>,
    /// Whose each of them is, in the same order.
    by: Vec<String>,
    worn: HashMap<String, Vec<Badge>>,
    /// What bugs can be reported of here.
    pub projects: Vec<String>,
    /// This person's own, also those they don't wear.
    given: Vec<Badge>,
    /// They may share emotes.
    share: bool,
    /// They look after those that are shared, without being an admin.
    keeps: bool,
}

impl Everyone {
    /// Which server an emote for everyone comes from.
    pub fn server(&self, emote: Id) -> Option<&str> {
        let at = self.emotes.iter().position(|one| one.id == emote)?;
        self.by.get(at)?.split_once(':').map(|(_, server)| server)
    }

    /// The server hasn't said yet.
    pub fn unknown(&self) -> bool {
        self.mark.is_empty()
    }

    fn of(mark: String, directory: Directory) -> Self {
        let badges: HashMap<Id, &Badge> = directory.badges.iter().map(|badge| (badge.id, badge)).collect();
        let worn = directory.worn.iter().map(|(name, all)| (name.clone(), all.iter().filter_map(|id| badges.get(id).map(|badge| (*badge).clone())).collect())).collect();
        // Of two with one name the first is meant.
        let mut names = HashSet::new();
        let (emotes, by) = directory.emotes.into_iter().filter(|shared| names.insert(shared.emote.name.clone())).map(|shared| (shared.emote, shared.by)).unzip();
        Self { mark, emotes, by, worn, projects: directory.projects, given: vec![], share: false, keeps: false }
    }
}

pub fn provide_everyone() {
    let app = use_app();
    let mut all = app.everyone;
    // As it was the last time, until the server has said.
    use_effect(move || {
        if app.client.read().is_some() && all.peek().mark.is_empty() && let Some((mark, directory)) = app.note(NOTE).and_then(|note| serde_json::from_str(&note).ok()) {
            all.set(Rc::new(Everyone::of(mark, directory)));
        }
    });
    use_future(move || async move {
        loop {
            purrlor_core::sleep(AFTER).await;
            if *app.status.peek() == Status::Online && refresh(app).await {
                purrlor_core::sleep(AGAIN).await;
            }
        }
    });
}

/// Asks for it now. False if there was no answer.
pub async fn refresh(app: App) -> bool {
    let mut all = app.everyone;
    let Some(client) = app.now() else { return false };
    let known = all.peek().mark.clone();
    let Ok(Answer::Directory { mark, directory, given, share, keeps }) = client.get(Query::Directory { known }).await else { return false };
    let now = all.peek().clone();
    let new = match directory {
        Some(directory) => {
            app.set_note(NOTE, &json!([mark, directory]).to_string());
            Everyone { given, share, keeps, ..Everyone::of(mark, directory) }
        }
        None if given == now.given && (share, keeps) == (now.share, now.keeps) => return true,
        None => Everyone { given, share, keeps, mark: now.mark.clone(), emotes: now.emotes.clone(), by: now.by.clone(), worn: now.worn.clone(), projects: now.projects.clone() },
    };
    all.set(Rc::new(new));
    true
}

/// An emote that isn't known here was seen. Once for each, since it may just be gone.
pub fn missing(app: App, hash: &str) {
    thread_local! {
        static ASKED: RefCell<(HashSet<String>, bool)> = RefCell::default();
    }
    let first = ASKED.with_borrow_mut(|(asked, waiting)| asked.insert(hash.to_owned()) && !std::mem::replace(waiting, true));
    if first {
        dioxus::core::spawn_forever(async move {
            // Once for all of those on a screen.
            purrlor_core::sleep(Duration::from_secs(1)).await;
            ASKED.with_borrow_mut(|(_, waiting)| *waiting = false);
            refresh(app).await;
        });
    }
}

/// Black or white, whichever can be read on a colour.
fn ink(color: &str) -> &'static str {
    let part = |from: usize| color.get(from..from + 2).and_then(|part| u32::from_str_radix(part, 16).ok()).unwrap_or(0);
    if part(1) * 299 + part(3) * 587 + part(5) * 114 > 140_000 { "#000" } else { "#fff" }
}

/// One badge as it looks.
pub fn pill(text: &str, color: &str) -> Element {
    rsx! { span { class: "badge", style: "background:{color};color:{ink(color)}", "{text}" } }
}

/// The badges someone wears, for behind their name. Nobody else can make anything look like one.
pub fn badges(app: App, name: &str) -> Element {
    let all = app.everyone.read();
    let Some(worn) = all.worn.get(name).filter(|worn| !worn.is_empty()) else { return rsx! {} };
    let said = format!("Badges: {}", worn.iter().map(|badge| badge.text.as_str()).collect::<Vec<_>>().join(", "));
    rsx! {
        span { class: "badges", role: "img", "aria-label": "{said}",
            for badge in worn.iter() {
                span { key: "{badge.id}", class: "badge", style: "background:{badge.color};color:{ink(&badge.color)}", "{badge.text}" }
            }
        }
    }
}

/// What someone who isn't signed in is told of badges: those of the people on the page they look at.
pub fn wear(app: App, worn: &[(String, Vec<Badge>)]) {
    let mut all = app.everyone;
    if worn.iter().any(|(name, badges)| all.peek().worn.get(name) != Some(badges)) {
        let now = all.peek().clone();
        let worn = now.worn.clone().into_iter().chain(worn.iter().cloned()).collect();
        all.set(Rc::new(Everyone { worn, ..Everyone::default() }));
    }
}

/// One's own badges: which are worn, and in what order. Nothing for who has none.
#[component]
pub fn OwnBadges() -> Element {
    let app = use_app();
    use_future(move || async move { refresh(app).await; });
    let all = (app.everyone)();
    if all.given.is_empty() {
        return rsx! {};
    }
    let me = app.account().map(|account| account.name).unwrap_or_default();
    let worn: Vec<Id> = all.worn.get(&me).map(|worn| worn.iter().map(|badge| badge.id).collect()).unwrap_or_default();
    let wear = use_callback(move |badges: Vec<Id>| {
        spawn(async move {
            if app.settle(Action::BadgesWear { badges }).await {
                refresh(app).await;
            }
        });
    });
    let (mut shown, rest): (Vec<Badge>, Vec<Badge>) = all.given.iter().cloned().partition(|badge| worn.contains(&badge.id));
    shown.sort_by_key(|badge| worn.iter().position(|id| *id == badge.id));
    let moved = |from: usize, to: usize| {
        let mut new = worn.clone();
        new.swap(from, to);
        new
    };
    rsx! {
        section { class: "own-badges", "aria-label": "Your badges",
            h3 { "Your badges" }
            p { class: "quiet", "The admins gave you these. They show behind your name, in this order." }
            ul { class: "things",
                for (at, badge) in shown.iter().enumerate() {
                    li { key: "{badge.id}",
                        div { {pill(&badge.text, &badge.color)} }
                        if at > 0 {
                            button { class: "link", r#type: "button", "aria-label": "Move {badge.text} forward", onclick: { let new = moved(at, at - 1); move |_| wear.call(new.clone()) }, "Move forward" }
                        }
                        button { class: "link", r#type: "button", "aria-label": "Don't wear {badge.text}", onclick: { let new: Vec<Id> = worn.iter().copied().filter(|id| *id != badge.id).collect(); move |_| wear.call(new.clone()) }, "Take off" }
                    }
                }
                for badge in rest.iter() {
                    li { key: "{badge.id}",
                        div { class: "off", {pill(&badge.text, &badge.color)} }
                        button { class: "link", r#type: "button", "aria-label": "Wear {badge.text}", disabled: worn.len() as i64 >= MAX_GIVEN, onclick: { let new: Vec<Id> = worn.iter().copied().chain([badge.id]).collect(); move |_| wear.call(new.clone()) }, "Wear" }
                    }
                }
            }
        }
    }
}

/// The tab in one's settings with the emotes one shares.
#[component]
pub fn SharedEmotes() -> Element {
    let app = use_app();
    use_future(move || async move { refresh(app).await; });
    let all = (app.everyone)();
    let me = app.account().map(|account| account.name).unwrap_or_default();
    let mine: Vec<Emote> = all.emotes.iter().zip(&all.by).filter(|(_, by)| **by == me).map(|(emote, _)| emote.clone()).collect();
    let others: Vec<(Emote, String)> = all.emotes.iter().cloned().zip(all.by.iter().cloned()).filter(|(_, by)| *by != me).collect();
    let make = use_callback(|(emote, name, media, used): (Id, String, String, Used)| Action::EmoteShare { emote, name, media, used });
    let drop = move |emote: Id| async move {
        if app.settle(Action::EmoteUnshare { emote }).await {
            refresh(app).await;
        }
    };
    rsx! {
        h3 { "Emotes for everyone" }
        p { class: "quiet", "Anyone on this server and the servers it knows can use these, in every Space, in posts and in direct messages. You share {mine.len()} of {MAX_SHARED}." }
        if all.share {
            Add { id: "emote-share", make, ondone: move |()| { spawn(async move { refresh(app).await; }); } }
        } else if *app.status.peek() == Status::Online && !all.mark.is_empty() {
            p { class: "quiet", "The admins don't let you share emotes." }
        }
        ul { class: "things", "aria-label": "Emotes you share",
            for emote in mine {
                li { key: "{emote.id}",
                    Image { key: "{emote.media}", emote: emote.clone() }
                    div { ":{emote.name}:" }
                    button { class: "plain danger", title: "Stop sharing", "aria-label": "Stop sharing {emote.name}", onclick: move |_| drop(emote.id), Icon { name: "trash" } }
                }
            }
        }
        if all.keeps {
            crate::manage::Emotes {}
        } else if !others.is_empty() {
            h3 { "Shared by others" }
            ul { class: "things", "aria-label": "Emotes others share",
                for (emote, by) in others {
                    li { key: "{emote.id}",
                        Image { key: "{emote.media}", emote: emote.clone() }
                        div { ":{emote.name}:" small { "{app.called(&by)}" } }
                    }
                }
            }
        }
    }
}

/// What a bug is about and what it is, of what someone wrote behind the command. With one project it needn't be named.
pub fn bug<'a>(written: &'a str, projects: &[String]) -> Result<(String, &'a str), String> {
    let written = written.trim();
    let (first, rest) = written.split_once(char::is_whitespace).unwrap_or((written, ""));
    let named = first.to_lowercase();
    let list = || projects.join(", ");
    match projects {
        [] => Err("Bugs can't be reported on this server.".into()),
        _ if written.is_empty() => Err(format!("Write it as !bug project what is wrong. The projects: {}.", list())),
        _ if projects.contains(&named) && rest.trim().is_empty() => Err(format!("Write what is wrong behind {named}.")),
        _ if projects.contains(&named) => Ok((named, rest.trim())),
        [only] => Ok((only.clone(), written)),
        _ => Err(format!("There is no project called {first}. There are: {}.", list())),
    }
}

/// The same where the projects aren't known here: its name has to be there.
pub fn bug_away(written: &str) -> Result<(String, &str), String> {
    match written.trim().split_once(char::is_whitespace) {
        Some((project, rest)) => Ok((project.to_lowercase(), rest.trim())),
        None => Err("Write it as !bug project what is wrong.".into()),
    }
}

/// What the app says of itself in a bug report.
pub fn this_app(app: App) -> String {
    let what = if cfg!(feature = "android") { "Android app" } else if cfg!(feature = "desktop") { "desktop app" } else if *app.narrow.peek() { "browser on a phone" } else { "browser" };
    format!("{what}, {}", env!("CARGO_PKG_VERSION"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_bug_is_about() {
        let all = ["purrlor".to_owned(), "ultimit".into()];
        assert_eq!(bug("Ultimit  too hard\nby far", &all), Ok(("ultimit".into(), "too hard\nby far")));
        assert_eq!(bug("the emoji are gone", &all[..1]), Ok(("purrlor".into(), "the emoji are gone")));
        assert_eq!(bug("purrlor the emoji are gone", &all[..1]), Ok(("purrlor".into(), "the emoji are gone")));
        for wrong in ["", "kitten is gone", "purrlor", "purrlor  "] {
            assert!(bug(wrong, &all).is_err(), "{wrong}");
        }
        assert!(bug("purrlor x", &[]).is_err());
    }

    #[test]
    fn badges_can_be_read() {
        assert_eq!((ink("#ffffff"), ink("#000000"), ink("#aa66ff"), ink("#ffdd55"), ink("no")), ("#000", "#fff", "#fff", "#000", "#fff"));
    }
}
