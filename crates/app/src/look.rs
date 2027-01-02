//! How the app looks on this device: light or dark, a look of one's own, how close together everything is and how much is
//! drawn. Also the picture behind one's own feeds, which comes along to every device, and the clock.
use std::collections::BTreeSet;

use dioxus::prelude::*;
use purrlor_core::{Status, protocol::{Action, Answer, FeedPicture, MAX_DIM, Query}};
use serde::Deserialize;
use serde_json::json;

use crate::{
    builder::{Arriving, Choose, Got}, calendar::use_clock, files, page::{self, use_page}, social::{handle, home},
    state::use_app, ui::Switch, words,
};

/// As much as someone may write of their own.
const MAX_CSS: usize = 300_000;

/// What one of their own can set, for who writes one.
const NAMES: &[(&str, &str)] = &[
    ("--bg", "Behind messages and posts, and the page itself"),
    ("--side, --panel", "The rail, and the lists beside it"),
    ("--raised, --high", "Buttons and menus, and those under the pointer"),
    ("--line", "Every line and edge"),
    ("--text, --soft, --faint", "Text, from strong to weak"),
    ("--accent, --on-accent", "Main buttons and links, and the text on such buttons"),
    ("--glow, --spark", "The light on panels and in main buttons"),
    ("--danger, --success, --warning", "What is bad, good, or to be careful about"),
    ("--cut", "The shape of cut corners; none for whole ones"),
    ("--mono", "The font of small words and code"),
];

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct Dress {
    name: String,
    one: String,
    two: String,
    css: String,
}

#[component]
pub fn Look() -> Element {
    let app = use_app();
    let theme = use_signal(|| app.note("theme").unwrap_or_default());
    let accent = use_signal(|| app.note("accent").unwrap_or_default());
    let mut drawing = use_signal(|| "auto".to_owned());
    let mut safe = use_signal(|| false);
    use_page("wardrobe", "", move |news| {
        if let Some(now) = news["drawing"].as_str() {
            drawing.set(now.to_owned());
            safe.set(news["safe"] == true);
        }
    });
    let pick = move |mut which: Signal<String>, name: &'static str, value: &'static str| {
        which.set(value.into());
        app.set_note(name, value);
        page::call("look", &[json!(*theme.peek()), json!(*accent.peek())]);
    };
    let mut draw = move |value: &'static str| {
        drawing.set(value.into());
        app.set_note("drawing", value);
        page::call("look", &[json!(*theme.peek()), json!(*accent.peek()), json!(value)]);
    };
    rsx! {
        fieldset { class: "looks", legend { "Theme" }
            for (value, name) in [("", "As the device"), ("dark", "Dark"), ("light", "Light")] {
                button { key: "{name}", r#type: "button", "aria-pressed": if *theme.read() == value { "true" } else { "false" }, onclick: move |_| pick(theme, "theme", value), "{name}" }
            }
        }
        fieldset { class: "looks", legend { "Accent" }
            for (value, name) in [("", "Ice"), ("rose", "Rose"), ("mint", "Mint"), ("amber", "Amber"), ("violet", "Violet")] {
                button { key: "{name}", r#type: "button", "aria-pressed": if *accent.read() == value { "true" } else { "false" }, onclick: move |_| pick(accent, "accent", value), span { class: "dot", "data-accent": if value.is_empty() { "ice" } else { value } } "{name}" }
            }
        }
        fieldset { class: "looks", legend { "Effects" }
            for (value, name) in [("auto", "Auto"), ("full", "Full"), ("safe", "Less to draw")] {
                button { key: "{name}", r#type: "button", "aria-pressed": if *drawing.read() == value { "true" } else { "false" }, onclick: move |_| draw(value), "{name}" }
            }
        }
        p { class: "quiet",
            match drawing.read().as_str() {
                "full" => "Everything that glows and moves.",
                "safe" => "Flat panels and nothing that moves, for an old or weak computer.",
                _ if safe() => "Auto draws less here, as this device has no graphics card for it or is set to less motion.",
                _ => "Auto draws everything here. Where there is no graphics card for it, or the device is set to less motion, it draws less.",
            }
        }
        Switch { label: "IRC mode", hint: "Everything closer together, and the time before each message.", on: (app.dense)(),
            onchange: move |on| {
                let mut dense = app.dense;
                dense.set(on);
                let value = if on { "irc" } else { "roomy" };
                app.set_note("density", value);
                page::call("look", &[json!(*theme.peek()), json!(*accent.peek()), json!(*drawing.peek()), json!(value)]);
            }
        }
        crate::embeds::LinksShown {}
        Wardrobe {}
        p { class: "quiet", "Your look is kept on this device." }
        Behind {}
    }
}

/// Ready looks to start from, and one's own.
#[component]
fn Wardrobe() -> Element {
    let app = use_app();
    let mut looks = use_signal(|| None::<Vec<Dress>>);
    let mut old = use_signal(String::new);
    let mut on = use_signal(|| app.note("css").unwrap_or_default());
    let mut css = use_signal(|| on.peek().clone());
    // What is being put on, and which rules were left out of it.
    let mut going = use_signal(|| None::<(u32, String)>);
    let mut left = use_signal(Vec::<String>::new);
    use_page("wardrobe", "", move |mut news| {
        if let Ok(found) = serde_json::from_value(news["looks"].take()) {
            looks.set(Some(found));
            old.set(news["old"].as_str().unwrap_or_default().to_owned());
        } else if news["unfetched"] == true {
            app.say_bad("The looks couldn't be fetched. Open this again once you're online.");
        }
    });
    let mut wear = move |new: String| {
        if new.len() > MAX_CSS {
            return app.say_bad("That's too long to be kept.");
        }
        let count = going.peek().as_ref().map_or(0, |(count, _)| *count) + 1;
        going.set(Some((count, new)));
    };
    let Some(all) = looks() else { return rsx! { p { class: "quiet", "Loading…" } } };
    let others = !old().is_empty() && old() != css();
    rsx! {
        h3 { "A look of your own" }
        div { class: "wardrobe", role: "group", "aria-label": "Ready looks",
            for dress in all {
                button { key: "{dress.name}", r#type: "button", "aria-pressed": if on() == dress.css { "true" } else { "false" }, style: "--one:{dress.one};--two:{dress.two}",
                    onclick: { let new = dress.css.clone(); move |_| { css.set(new.clone()); wear(new.clone()); } },
                    i { "aria-hidden": "true" } "{dress.name}"
                }
            }
        }
        details { open: !on.peek().is_empty(),
            summary { "Write it yourself" }
            div { class: "field",
                label { r#for: "own-css", "CSS" }
                textarea { id: "own-css", class: "own-css", spellcheck: "false", placeholder: ":root {{\n  --accent: #ff5e8a;\n}}", value: "{css}", oninput: move |event| css.set(event.value()) }
            }
            div { class: "row",
                button { class: "main", r#type: "button", disabled: css() == on(), onclick: move |_| { let new = css.peek().clone(); wear(new) }, "Put it on" }
                label { class: "wide",
                    "From a file"
                    input { r#type: "file", accept: ".css,text/css",
                        onchange: move |event| async move {
                            if let Some(file) = event.files().into_iter().next() {
                                match file.read_string().await {
                                    Ok(new) => css.set(new),
                                    Err(_) => app.say_bad("That file can't be read."),
                                }
                            }
                        }
                    }
                }
                if others {
                    button { class: "wide", r#type: "button", onclick: move |_| css.set(old()), "The one from the old Purrlor" }
                }
                if !on().is_empty() {
                    button { class: "wide", r#type: "button", onclick: move |_| { css.set(String::new()); wear(String::new()) }, "Take it off" }
                }
            }
            if !left().is_empty() {
                div { class: "left-out", role: "status",
                    p { class: "wrong", "Left out, because they go by what is on the page, which could be told to others that way:" }
                    ul { for (at, rule) in left().into_iter().enumerate() { li { key: "{at}", "{rule}" } } }
                }
            }
            details {
                summary { "What can be set" }
                dl { class: "names", for (name, what) in NAMES { dt { "{name}" } dd { "{what}" } } }
            }
        }
        // One at a time, and each in its own: what is put on is asked of the page once.
        if let Some((count, new)) = going() {
            for count in [count] {
                PutOn { key: "{count}", css: new.clone(),
                    ondone: {
                        let new = new.clone();
                        move |without: Option<Vec<String>>| match without {
                            Some(without) => {
                                app.set_note("css", &new);
                                on.set(new.clone());
                                left.set(without);
                            }
                            None => app.say_bad("It couldn't be put on. Try again once you're online."),
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn PutOn(css: String, ondone: EventHandler<Option<Vec<String>>>) -> Element {
    use_page("putOn", css, move |mut news| ondone.call(serde_json::from_value(news["left"].take()).ok()));
    rsx! {}
}

/// Asked for once, when a feed or the settings are first looked at.
#[derive(Clone, Copy)]
pub struct FeedBack(Signal<Option<Option<FeedPicture>>>);

pub fn provide_feed_back() {
    use_context_provider(|| FeedBack(Signal::new(None)));
}

fn use_feed_back() -> Signal<Option<Option<FeedPicture>>> {
    let app = use_app();
    let FeedBack(mut behind) = use_context();
    use_effect(move || {
        if (app.status)() == Status::Online && behind.peek().is_none() {
            spawn(async move {
                if let Some(client) = app.now() && let Ok(Answer::FeedPicture { picture }) = client.get(Query::FeedPicture {}).await {
                    behind.set(Some(picture));
                }
            });
        }
    });
    behind
}

/// In the settings: the picture behind one's own feeds.
#[component]
fn Behind() -> Element {
    let app = use_app();
    let arriving = use_signal(BTreeSet::new);
    use_context_provider(|| Arriving(arriving));
    let mut behind = use_feed_back();
    // The one behind their page, which they may want here too.
    let of_page = use_resource(move || async move {
        let (Some(client), Some(account)) = (app.now(), app.account()) else { return None };
        match client.get(Query::Profile { name: handle(&account.name, &home(app)) }).await {
            Ok(Answer::Profile { profile, .. }) => profile.style.as_ref().and_then(|style| style.picture()).map(|file| file.media.clone()),
            _ => None,
        }
    });
    // Shown at once, and put back if the server won't have it.
    let change = use_callback(move |new: Option<FeedPicture>| {
        let old = behind.replace(Some(new.clone()));
        // Also when the settings are closed at once.
        dioxus::core::spawn_forever(async move {
            if !app.settle(Action::FeedPicture { picture: new }).await {
                behind.set(old);
            }
        });
    });
    let picked = behind().flatten();
    let dim = picked.as_ref().map_or(60, |picture| picture.dim);
    let page = of_page().flatten().filter(|media| picked.as_ref().is_none_or(|picture| picture.media != *media));
    let label = if picked.is_some() { "Change the picture" } else { "Choose a picture" };
    rsx! {
        h3 { "Behind your feeds" }
        p { class: "quiet", "A picture behind Following and Everyone. Only you see it, on every device you're signed in on." }
        div { class: "row",
            Choose { id: "feed-picture", label, onpicked: move |got: Got| change.call(Some(FeedPicture { media: got.file.media, dim })) }
            if let Some(media) = page {
                button { class: "wide", r#type: "button", onclick: move |_| change.call(Some(FeedPicture { media: media.clone(), dim })), "The one behind my page" }
            }
            if picked.is_some() {
                button { class: "wide", r#type: "button", onclick: move |_| change.call(None), "Take it away" }
            }
        }
        if let Some(picture) = picked {
            label { class: "slide",
                span { "How dim it is" }
                input { r#type: "range", min: 0, max: i64::from(MAX_DIM), step: 5, initial_value: "{picture.dim}",
                    onchange: move |event| change.call(Some(FeedPicture { dim: event.value().parse().unwrap_or(60).min(MAX_DIM), ..picture.clone() }))
                }
            }
        }
    }
}

/// Behind the posts of a feed.
#[component]
pub fn FeedPictureBehind() -> Element {
    let behind = use_feed_back();
    let Some(picture) = behind().flatten() else { return rsx! {} };
    rsx! { Shown { key: "{picture.media}", media: picture.media, dim: picture.dim } }
}

#[component]
fn Shown(media: String, dim: u8) -> Element {
    let src = files::use_src(media);
    rsx! {
        if let Some(src) = src() {
            div { class: "behind", "aria-hidden": "true", style: "--dimmed:{f32::from(dim) / 100.0}", img { src: "{src}", alt: "" } }
        }
    }
}

/// The time and the day above the members. A screen reader has a clock of its own.
#[component]
pub fn Clock() -> Element {
    let app = use_app();
    let clock = use_clock(true);
    let name = use_memo(move || app.account().map(|account| handle(&account.name, &home(app))).unwrap_or_default());
    let online = (app.status)() == Status::Online;
    let (time, day) = words::clock_face(clock());
    rsx! {
        div { class: "clock", "aria-hidden": "true",
            b { "{time}" }
            span { i { "{day}" } i { if online { "Online" } else { "Offline" } } }
            span { i { "{name}" } span { class: "at", "data-state": if online { "online" } else { "offline" } } }
        }
    }
}

/// The same, small, at the foot of the rail where there is no list of members.
#[component]
pub fn RailClock() -> Element {
    let clock = use_clock(false);
    rsx! { div { class: "clock", "aria-hidden": "true", {words::clock(clock())} } }
}
