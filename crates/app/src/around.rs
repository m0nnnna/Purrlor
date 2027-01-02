//! Who is there, who writes, how far others have read, and what one lets others see of oneself. None of it is in the
//! store, and it doesn't have anything else drawn again.
use std::{collections::BTreeMap, time::Duration};

use dioxus::prelude::*;
use purrlor_core::{Status as Connection, Writer, protocol::{Action, Here, Id, MAX_STATUS, MAX_TYPING, Presence, Status}};

use crate::{people, state::{App, Open, use_app, use_crowd}, ui::{Avatar, Dialog, Field, Switch}};

#[derive(Clone, Copy)]
pub struct Around {
    /// Everyone who is there, by full name.
    people: Signal<BTreeMap<String, Here>>,
    me: Signal<Option<Status>>,
    /// Goes up with every word about any of it.
    tick: Signal<u64>,
}

pub fn use_around() -> Around {
    use_context()
}

pub fn provide_around() {
    let app = use_app();
    let (mut people, mut me, mut tick) = (use_signal(BTreeMap::new), use_signal(|| None), use_signal(|| 0));
    use_context_provider(|| Around { people, me, tick });
    use_resource(move || {
        let client = app.client.read().as_ref().map(|handle| handle.0.clone());
        async move {
            let Some(client) = client else { return };
            let mut around = client.around();
            loop {
                around.borrow_and_update();
                let (all, mine) = client.people();
                if *people.peek() != all {
                    people.set(all);
                }
                if *me.peek() != mine {
                    me.set(mine);
                }
                *tick.write() += 1;
                if around.changed().await.is_err() {
                    return;
                }
            }
        }
    });
}

impl Around {
    pub fn state(&self, name: &str) -> Presence {
        self.people.read().get(name).map_or(Presence::Offline, |here| here.state)
    }

    pub fn text(&self, name: &str) -> String {
        self.people.read().get(name).map(|here| here.text.clone()).unwrap_or_default()
    }

    /// Whether the server says such things at all, and there is a connection to it.
    pub fn is_known(&self, app: App) -> bool {
        (app.status)() == Connection::Online && self.me.read().is_some()
    }

    /// Up to which number others have read a channel.
    pub fn reads(&self, app: App, channel: Id) -> BTreeMap<String, i64> {
        self.tick.read();
        app.now().map(|client| client.reads(channel)).unwrap_or_default()
    }
}

fn state_words(state: Presence) -> (&'static str, &'static str) {
    match state {
        Presence::Online => ("online", "Online"),
        Presence::Away => ("away", "Away"),
        Presence::Offline => ("offline", "Offline"),
    }
}

/// Someone's picture with whether they are there.
#[component]
pub fn There(name: String, #[props(default)] small: bool) -> Element {
    let around = use_around();
    let state = use_memo(use_reactive!(|name| around.state(&name)));
    let (state, called) = state_words(state());
    rsx! {
        span { class: "there",
            Avatar { name, small }
            i { class: "at", "data-state": state, title: called, role: "img", "aria-label": called }
        }
    }
}

/// "Away: Napping", for someone whose profile or window is open. Nothing for who isn't there.
#[component]
pub fn Standing(name: String) -> Element {
    let around = use_around();
    let state = around.state(&name);
    if state == Presence::Offline {
        return rsx! {};
    }
    let (state, called) = state_words(state);
    let text = around.text(&name);
    rsx! {
        p { class: "standing", i { class: "at", "data-state": state, "aria-hidden": "true" } if text.is_empty() { "{called}" } else { "{called}: {text}" } }
    }
}

/// One's own picture, with how others see one.
#[component]
pub fn Mine(name: String) -> Element {
    let app = use_app();
    let around = use_around();
    let state = around.me.read().as_ref().filter(|_| (app.status)() == Connection::Online).map(|status| status.state);
    // Away by itself, after a while without anyone here.
    let state = match state {
        Some(Presence::Online) if around.state(&name) == Presence::Away => Some(Presence::Away),
        state => state,
    };
    rsx! {
        span { class: "there",
            Avatar { name }
            if let Some(state) = state {
                i { class: "at", "data-state": state_words(state).0, "aria-hidden": "true" }
            }
        }
    }
}

const CHOICES: [(Presence, &str, &str); 3] = [
    (Presence::Online, "Online", "Away by itself after ten minutes"),
    (Presence::Away, "Away", "Around, but not watching"),
    (Presence::Offline, "Invisible", "Offline to everyone else"),
];

/// The three choices, in one's own menu.
#[component]
pub fn Choices() -> Element {
    let app = use_app();
    let around = use_around();
    let Some(now) = around.me.read().clone() else { return rsx! {} };
    let text = if now.text.is_empty() { "Set a status".to_owned() } else { now.text.clone() };
    rsx! {
        div { class: "states", role: "group", "aria-label": "How others see you",
            for (state, called, _) in CHOICES {
                button { "popovertarget": "self-menu", "popovertargetaction": "hide", "aria-pressed": if now.state == state { "true" } else { "false" },
                    onclick: { let now = now.clone(); move |_| app.act(Action::StatusSet { status: Status { state, ..now.clone() } }) },
                    i { class: "at", "data-state": state_words(state).0, "aria-hidden": "true" }
                    "{called}"
                }
            }
        }
        button { "popovertarget": "self-menu", "popovertargetaction": "hide", onclick: move |_| app.show(Open::Status), crate::ui::Icon { name: "pencil" } span { class: "cut", "{text}" } }
    }
}

/// Everything others can see of whether one is there.
#[component]
pub fn StatusWindow() -> Element {
    let app = use_app();
    let around = use_around();
    let now = use_hook(|| around.me.peek().clone().unwrap_or_default());
    let mut state = use_signal(|| now.state);
    let (text, typing) = (use_signal(|| now.text.clone()), use_signal(|| now.typing.clone()));
    let mut receipts = use_signal(|| now.receipts);
    let save = move |event: FormEvent| {
        event.prevent_default();
        app.act(Action::StatusSet { status: Status { state: state(), text: text.peek().trim().to_owned(), typing: typing.peek().trim().trim_end_matches(['.', '…']).to_owned(), receipts: receipts() } });
        app.close();
    };
    rsx! {
        Dialog { title: "Your status", onclose: move |()| app.close(),
            form { class: "body", onsubmit: save,
                fieldset { class: "picks",
                    legend { "Others see you as" }
                    for (each, called, hint) in CHOICES {
                        label { class: "switch",
                            span { "{called}" small { "{hint}" } }
                            input { r#type: "radio", name: "state", checked: state() == each, onchange: move |_| state.set(each) }
                        }
                    }
                }
                Field { label: "Status", value: text, most: MAX_STATUS as i64, placeholder: "What are you up to?" }
                Field { label: "While you write, others see", value: typing, most: MAX_TYPING as i64, placeholder: "typing", hint: "Your name goes before it: “Mochi is purring…”" }
                Switch { label: "Show what you have read", hint: "Others see how far you have read, in Spaces and in direct messages.", on: receipts(), onchange: move |on| receipts.set(on) }
                p { class: "quiet", "Only people you share a Space or a conversation with see any of this." }
                button { class: "main", "Save" }
            }
        }
    }
}

/// "Mochi is purring and Tofu is typing"
fn writing(all: &[(String, String)]) -> String {
    let words = |words: &str| if words.is_empty() { "typing".to_owned() } else { words.trim_start_matches("is ").to_owned() };
    match all {
        [] => String::new(),
        [(name, what)] => format!("{name} is {}…", words(what)),
        [(one, first), (other, second)] if words(first) == words(second) => format!("{one} and {other} are {}…", words(first)),
        [(one, first), (other, second)] => format!("{one} is {} and {other} is {}…", words(first), words(second)),
        more => format!("{} people are typing…", more.len()),
    }
}

/// Who writes in the channel on the screen. There is always room for it, so that nothing moves.
#[component]
pub fn Writers(channel: Id) -> Element {
    let app = use_app();
    let around = use_around();
    let crowd = use_crowd();
    let blocked = people::use_blocked();
    let mut writers = use_signal(Vec::<Writer>::new);
    // Again when the first of them has said nothing for too long.
    use_resource(move || {
        around.tick.read();
        async move {
            loop {
                let now = app.now().map(|client| client.writers(channel)).unwrap_or_default();
                let next = now.iter().map(|writer| writer.until).min();
                if *writers.peek() != now {
                    writers.set(now);
                }
                let Some(next) = next else { return };
                purrlor_core::sleep(Duration::from_millis((next - purrlor_core::now()).max(0) as u64 + 20)).await;
            }
        }
    });
    let all: Vec<(String, String)> = writers.read().iter().filter(|writer| !blocked.read().contains(&writer.name)).map(|writer| {
        (people::called(&crowd.read(), &writer.name), writer.words.clone())
    }).collect();
    let text = writing(&all);
    rsx! {
        p { class: "writers", role: "status", title: "{text}",
            if !text.is_empty() {
                span { "{text}" }
                b { "aria-hidden": "true", i {} i {} i {} }
            }
        }
    }
}

/// Those whose reading ends at a message.
#[component]
pub fn Seen(names: Vec<String>) -> Element {
    let crowd = use_crowd();
    let mut all = names.iter().take(20).map(|name| people::called(&crowd.read(), name)).collect::<Vec<_>>().join(", ");
    if names.len() > 20 {
        all.push_str(" and others");
    }
    let more = names.len().saturating_sub(5);
    rsx! {
        span { class: "seen", title: "Read by {all}", role: "img", "aria-label": "Read by {all}",
            for name in names.into_iter().take(5) {
                Avatar { key: "{name}", name, small: true }
            }
            if more > 0 {
                // In a large Space not all of them are known.
                small { if more < 100 { "+{more}" } else { "99+" } }
            }
        }
    }
}

/// Under which of these messages, by number and oldest first, each reader is. Those who stopped before the first
/// aren't on the screen.
pub fn seen(numbers: &[(i64, &str)], reads: &BTreeMap<String, i64>) -> BTreeMap<i64, Vec<String>> {
    let mut found: BTreeMap<i64, Vec<String>> = BTreeMap::new();
    let wrote: BTreeMap<&str, usize> = if reads.is_empty() { BTreeMap::new() } else { numbers.iter().enumerate().map(|(at, (_, by))| (*by, at)).collect() };
    for (name, read) in reads {
        // Whoever writes something has read what is before it.
        let at = numbers.partition_point(|(n, _)| n <= read).checked_sub(1).max(wrote.get(name.as_str()).copied()).map(|at| numbers[at]);
        if let Some((n, by)) = at && by != name {
            found.entry(n).or_default().push(name.clone());
        }
    }
    found
}

/// Whether they are to be under "Offline" in a list, which is where they are once the server says who is there.
pub fn is_out(around: Around, app: App, name: &str) -> bool {
    around.is_known(app) && around.state(name) == Presence::Offline
}

/// Someone's words about themselves, for a list.
#[component]
pub fn Words(name: String) -> Element {
    let around = use_around();
    let text = use_memo(use_reactive!(|name| around.text(&name)));
    rsx! {
        if !text.read().is_empty() {
            small { class: "words cut", title: "{text}", "{text}" }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_writes_is_one_line() {
        let one = |name: &str, words: &str| (name.to_owned(), words.to_owned());
        assert_eq!(writing(&[one("Mochi", "")]), "Mochi is typing…");
        assert_eq!(writing(&[one("Mochi", ""), one("Tofu", "")]), "Mochi and Tofu are typing…");
        assert_eq!(writing(&[one("Mochi", "purring"), one("Tofu", "")]), "Mochi is purring and Tofu is typing…");
        assert_eq!(writing(&[one("a", ""), one("b", ""), one("c", "")]), "3 people are typing…");
    }

    #[test]
    fn readers_are_under_the_last_they_read() {
        let numbers = [(5, "mochi"), (7, "luna"), (9, "mochi")];
        let reads = |all: &[(&str, i64)]| all.iter().map(|(name, n)| ((*name).to_owned(), *n)).collect();
        let found = seen(&numbers, &reads(&[("tofu", 8), ("felix", 20), ("early", 4), ("luna", 6), ("mochi", 5)]));
        assert_eq!(found, BTreeMap::from([(7, vec!["tofu".to_owned()]), (9, vec!["felix".to_owned()])]));
    }
}
