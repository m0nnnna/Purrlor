//! What someone listens for beside what each Space is set to, how messages sound on this device, and the line along
//! the bottom that says what was new lately.
use dioxus::prelude::*;
use purrlor_core::{Status, protocol::{Action, Activity, Answer, Hearing, MAX_KEYWORD, MAX_KEYWORDS, Notice, Query}};
use serde_json::json;

use crate::{activity::{Row, together}, page, state::{App, At, use_app}, ui::{Pick, Switch}};

const STYLES: [(&str, &str); 9] = [
    ("marimba", "Marimba"), ("pop", "Pop"), ("chime", "Chime"), ("drop", "Drop"), ("tick", "Tick"), ("bubble", "Bubble"), ("knock", "Knock"), ("glass", "Glass"), ("hum", "Hum"),
];
/// How many of the newest go along the bottom.
const NEWEST: usize = 8;

/// How messages sound on this device.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Sounds {
    sent: bool,
    received: bool,
    /// Received ones only while Purrlor isn't being looked at.
    away: bool,
    style: &'static str,
    /// Out of 100.
    volume: u32,
}

impl Default for Sounds {
    fn default() -> Self {
        Self { sent: true, received: true, away: false, style: STYLES[0].0, volume: 50 }
    }
}

impl Sounds {
    fn read(kept: &str) -> Self {
        let mut all = Self::default();
        for part in kept.split(' ') {
            match part {
                "-sent" => all.sent = false,
                "-received" => all.received = false,
                "away" => all.away = true,
                _ => {
                    if let Ok(volume) = part.parse::<u32>() {
                        all.volume = volume.min(100);
                    } else if let Some((style, _)) = STYLES.iter().find(|(style, _)| *style == part) {
                        all.style = style;
                    }
                }
            }
        }
        all
    }

    fn kept(&self) -> String {
        format!("{} {}{}{}{}", self.style, self.volume, if self.sent { "" } else { " -sent" }, if self.received { "" } else { " -received" }, if self.away { " away" } else { "" })
    }

    pub fn of(app: App) -> Self {
        app.note("sounds").map(|kept| Self::read(&kept)).unwrap_or_default()
    }

    /// Whether the server should tell this device of messages even where it shows no notifications.
    pub fn listens(&self) -> bool {
        self.received && self.volume > 0
    }

    fn play(&self, incoming: bool) {
        page::call("ring", &[json!(self.style), json!(incoming), json!(f64::from(self.volume) / 100.0)]);
    }

    /// One's own message went off.
    pub fn sent(app: App) {
        let sounds = Self::of(app);
        if sounds.sent {
            sounds.play(false);
        }
    }

    /// Something came. Only messages are heard, each of them, and only one of several that come at once.
    pub fn came(app: App, notices: &[Notice]) {
        let sounds = Self::of(app);
        if sounds.received && !(sounds.away && *app.looking.peek()) && notices.iter().any(|notice| notice.url.starts_with("/s/") && (notice.message.is_some() || !notice.quiet)) {
            sounds.play(true);
        }
    }
}

/// In someone's own settings, under the switch for this device.
#[component]
pub fn HearingSettings() -> Element {
    let app = use_app();
    let mut hearing = use_signal(|| None::<Hearing>);
    let mut word = use_signal(String::new);
    use_effect(move || {
        if (app.status)() == Status::Online && hearing.peek().is_none() {
            spawn(async move {
                if let Some(client) = app.now() && let Ok(Answer::Hearing { hearing: found }) = client.get(Query::Hearing {}).await {
                    hearing.set(Some(found));
                }
            });
        }
    });
    // Shown at once, and put back if the server won't have it.
    let change = use_callback(move |new: Hearing| {
        let old = hearing.replace(Some(new.clone()));
        spawn(async move {
            if !app.settle(Action::HearingSet { hearing: new }).await {
                hearing.set(old);
            }
        });
    });
    let add = move |event: FormEvent| {
        event.prevent_default();
        let new = word.peek().split_whitespace().collect::<Vec<_>>().join(" ");
        let Some(mut now) = hearing.peek().clone() else { return };
        if new.is_empty() {
            return;
        }
        if !new.chars().any(|c| !matches!(c, '*' | '?' | ' ')) {
            return app.say_bad("That would be every word there is.");
        }
        if now.words.len() >= MAX_KEYWORDS {
            return app.say_bad(format!("You can listen for {MAX_KEYWORDS} words or phrases."));
        }
        if !now.words.iter().any(|there| there.to_lowercase() == new.to_lowercase()) {
            now.words.push(new);
            change.call(now);
        }
        word.set(String::new());
    };
    let Some(now) = hearing() else { return rsx! { p { class: "quiet", if (app.status)() == Status::Online { "Loading…" } else { "You're offline. The rest shows once you're back." } } } };
    let (likes, comments, follows) = (now.clone(), now.clone(), now.clone());
    rsx! {
        h3 { "Words you listen for" }
        p { class: "quiet", "A message with one of these tells you as if it had mentioned you. Whole words, whatever the capitals; a * stands for any letters, so nap* finds napping too. Nobody is told what you listen for." }
        form { class: "row", onsubmit: add,
            crate::ui::Field { label: "Word or phrase", value: word, most: MAX_KEYWORD as i64 }
            button { class: "wide", disabled: word.read().trim().is_empty(), "Add" }
        }
        if !now.words.is_empty() {
            ul { class: "things", "aria-label": "Words you listen for",
                for one in now.words.iter().cloned() {
                    li { key: "{one}", div { "{one}" }
                        button { class: "link", r#type: "button", "aria-label": "Stop listening for {one}",
                            onclick: {
                                let (now, one) = (now.clone(), one.clone());
                                move |_| change.call(Hearing { words: now.words.iter().filter(|word| **word != one).cloned().collect(), ..now.clone() })
                            },
                            "Remove"
                        }
                    }
                }
            }
        }
        h3 { "Posts and profile" }
        p { class: "quiet", "What you turn off is still on the Notifications page, it just doesn't come to you. Mentions always do." }
        Switch { label: "Likes and reposts", on: now.likes, onchange: move |on| change.call(Hearing { likes: on, ..likes.clone() }) }
        Switch { label: "Comments and answers", on: now.comments, onchange: move |on| change.call(Hearing { comments: on, ..comments.clone() }) }
        Switch { label: "New followers", on: now.follows, onchange: move |on| change.call(Hearing { follows: on, ..follows.clone() }) }
    }
}

/// How messages sound here, and whether the line along the bottom is there.
#[component]
pub fn SoundSettings() -> Element {
    let app = use_app();
    let mut sounds = use_signal(|| Sounds::of(app));
    let mut change = move |new: Sounds| {
        sounds.set(new);
        app.set_note("sounds", &new.kept());
        app.notify_again();
    };
    let now = sounds();
    rsx! {
        h3 { "Sounds" }
        Switch { label: "When you send a message", on: now.sent, onchange: move |sent| change(Sounds { sent, ..now }) }
        Switch { label: "When a message comes that you want to hear of", on: now.received, onchange: move |received| change(Sounds { received, ..now }) }
        if now.received {
            Switch { label: "Only while you're not looking at Purrlor", on: now.away, onchange: move |away| change(Sounds { away, ..now }) }
        }
        Pick { label: "Sound", at: now.style, options: STYLES.iter().map(|(style, name)| ((*style).to_owned(), (*name).to_owned())).collect::<Vec<_>>(),
            onpick: move |to: String| {
                let style = STYLES.iter().find(|(style, _)| *style == to).map_or(now.style, |(style, _)| style);
                change(Sounds { style, ..now });
                Sounds { style, ..now }.play(true);
            }
        }
        label { class: "slide",
            span { "Volume" }
            input { r#type: "range", min: "0", max: "100", step: "5", initial_value: "{now.volume}",
                onchange: move |event| {
                    let now = Sounds { volume: event.value().parse().unwrap_or(50), ..*sounds.peek() };
                    change(now);
                    now.play(true);
                }
            }
        }
        div { class: "row",
            button { class: "wide", r#type: "button", onclick: move |_| now.play(false), "Hear sending" }
            button { class: "wide", r#type: "button", onclick: move |_| now.play(true), "Hear one coming" }
        }
        h3 { "Along the bottom" }
        Switch { label: "Show what's new along the bottom", hint: "On wide screens.", on: (app.ticker)(), onchange: move |on| { let mut ticker = app.ticker; ticker.set(on); app.set_note("ticker", if on { "" } else { "off" }); } }
        p { class: "quiet", "Sounds and this line are kept on this device." }
    }
}

/// The newest of the Notifications page, moving along under everything else. It stops under the pointer, and for who
/// wants nothing to move.
#[component]
pub fn Ticker() -> Element {
    let app = use_app();
    let mut all = use_signal(Vec::<Activity>::new);
    let unseen = use_memo(move || {
        app.changed();
        app.now().map_or(0, |client| client.unseen())
    });
    let told = use_memo(move || {
        app.changed();
        app.now().map_or(0, |client| client.unseen_told())
    });
    let mut asked = use_hook(|| CopyValue::new(0_u32));
    use_effect(move || {
        told.read();
        if (app.status)() != Status::Online {
            return;
        }
        asked += 1;
        let this = *asked.peek();
        spawn(async move {
            // What is on the screen first, and several that come at once are asked for once.
            purrlor_core::sleep(std::time::Duration::from_secs(2)).await;
            if *asked.peek() == this && let Some(client) = app.now() && let Ok(Answer::Activity { activity, .. }) = client.get(Query::Activity { before: None, mentions: false }).await && *all.peek() != activity {
                all.set(activity);
            }
        });
    });
    let groups: Vec<Vec<Activity>> = together(&all.read()).into_iter().take(NEWEST).collect();
    if groups.is_empty() {
        return rsx! {};
    }
    let seconds = (groups.len() * 9).max(30);
    rsx! {
        aside { class: "ticker", "aria-label": "What's new",
            button { r#type: "button", "aria-label": if unseen() > 0 { "Notifications, {unseen} new" } else { "All notifications" }, onclick: move |_| app.go(At::Activity),
                "NOTIFY"
                if unseen() > 0 { b { if unseen() > 99 { "99+" } else { "{unseen}" } } }
            }
            div { class: "moving",
                ul { style: "--long:{seconds}s",
                    for group in groups {
                        Row { key: "{group[0].id}", new: group.iter().any(|one| !one.seen), all: group, small: true }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Sounds;

    #[test]
    fn sounds_are_kept_as_they_were() {
        assert_eq!(Sounds::read(""), Sounds::default());
        for sounds in [Sounds::default(), Sounds { sent: false, received: false, away: true, style: "glass", volume: 5 }, Sounds { volume: 0, ..Sounds::default() }] {
            assert_eq!(Sounds::read(&sounds.kept()), sounds);
        }
        assert_eq!(Sounds::read("klaxon 900"), Sounds { volume: 100, ..Sounds::default() });
    }
}
