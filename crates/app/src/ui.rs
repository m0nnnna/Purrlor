//! The pieces every screen is made of.
use dioxus::prelude::*;
use serde_json::json;

use crate::{faces, page::{self, use_page}, social, state::use_app, words};

/// Line icons on a 24 by 24 grid, in the colour of the text around them.
#[component]
pub fn Icon(name: &'static str) -> Element {
    let lines = match name {
        "bell" => "M6 16V11a6 6 0 0 1 12 0v5l2 2H4zM10 21h4",
        "bell-off" => "M6 16V11a6 6 0 0 1 9-5.200M18 12v4l2 2H8M10 21h4M4 4l16 16",
        "eye-off" => "M3 12s3.500-6 9-6 9 6 9 6-3.500 6-9 6-9-6-9-6zM12 9.500a2.500 2.500 0 1 0 0 5 2.500 2.500 0 0 0 0-5M4 4l16 16",
        "home" => "M4 11 12 4l8 7v9h-5v-6H9v6H4z",
        "hash" => "M4 9h16M4 15h16M10 3 8 21M16 3l-2 18",
        "volume" => "M11 5 6 9H2v6h4l5 4V5zM15.5 8.5a5 5 0 0 1 0 7M19 5a10 10 0 0 1 0 14",
        "lock" => "M5 11h14v10H5zM8 11V7a4 4 0 0 1 8 0v4",
        "plus" => "M12 5v14M5 12h14",
        "clock" => "M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18zM12 7v5l3 2",
        "news" => "M4 10v4h3l9 4V6L7 10zM7 14l1 5h3l-1-4M19 9.5v5",
        "calendar" => "M4 6h16v14H4zM4 10h16M8 3v4M16 3v4",
        "close" => "M6 6l12 12M18 6 6 18",
        "back" => "M15 5l-7 7 7 7",
        "down" => "M6 9l6 6 6-6",
        "up" => "M6 15l6-6 6 6",
        "grip" => "M9 6h.5M15 6h.5M9 12h.5M15 12h.5M9 18h.5M15 18h.5",
        "send" => "M4 12 21 4l-6 17-3-7-8-2z",
        "forward" => "M15 7l5 5-5 5M20 12H10a6 6 0 0 0-6 6",
        "reply" => "M9 7 4 12l5 5M4 12h10a6 6 0 0 1 6 6v1",
        "pencil" => "M4 20l1-5L16 4l4 4L9 19l-5 1z",
        "trash" => "M4 7h16M9 7V4h6v3M6 7l1 14h10l1-14",
        "people" => "M9 11a4 4 0 1 0 0-8 4 4 0 0 0 0 8zM2 21v-2a5 5 0 0 1 5-5h4a5 5 0 0 1 5 5v2M16 3.5a4 4 0 0 1 0 7M19 14.5a5 5 0 0 1 3 4.5v2",
        "invite" => "M9 11a4 4 0 1 0 0-8 4 4 0 0 0 0 8zM2 21v-2a5 5 0 0 1 5-5h4a5 5 0 0 1 5 5v2M19 8v6M16 11h6",
        "gear" => "M4 7h10M18 7h2M4 17h2M10 17h10M16 4.500v5M8 14.500v5",
        "copy" => "M9 9h11v11H9zM5 15H4V4h11v1",
        "key" => "M8 19a4 4 0 1 0 0-8 4 4 0 0 0 0 8zM11 12 20 3M16 7l3 3",
        "warn" => "M12 4 2.500 20h19zM12 10v4M12 17v.5",
        "attach" => "M20 11.500l-8.500 8.500a5 5 0 0 1-7-7L13 4.500a3.500 3.500 0 0 1 5 5L9.500 18a2 2 0 0 1-3-3L14 7.500",
        "smile" => "M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18zM8 14a5 5 0 0 0 8 0M9 9v.500M15 9v.500",
        "search" => "M11 18a7 7 0 1 0 0-14 7 7 0 0 0 0 14zM16 16l5 5",
        "file" => "M6 3h8l5 5v13H6zM14 3v5h5",
        "download" => "M12 4v11M7 11l5 5 5-5M5 20h14",
        "mic" => "M12 14a3 3 0 0 0 3-3V6a3 3 0 0 0-6 0v5a3 3 0 0 0 3 3zM5 11a7 7 0 0 0 14 0M12 18v3M8 21h8",
        "mic-off" => "M9 9v2a3 3 0 0 0 4.500 2.600M15 10V6a3 3 0 0 0-5.800-1M5 11a7 7 0 0 0 11 5.700M19 11a7 7 0 0 1-.8 3.200M12 18v3M8 21h8M4 4l16 16",
        "headphones" => "M4 14v-2a8 8 0 0 1 16 0v2M4 14h4v7H4zM16 14h4v7h-4z",
        "deaf" => "M4 14v-2a8 8 0 0 1 1.800-5M9 4.600A8 8 0 0 1 20 12v5M4 14h4v7H4zM16 17v4h4M4 4l16 16",
        "camera" => "M3 6h12v12H3zM15 10l6-3v10l-6-3z",
        "screen" => "M3 4h18v12H3zM8 21h8M12 16v5M9 10l3-3 3 3M12 7v6",
        "chat" => "M4 4h16v12h-9l-5 4v-4H4z",
        "hang-up" => "M3 14c5-5 13-5 18 0l-2.500 3-4-2v-3a12 12 0 0 0-5 0v3l-4 2z",
        "whole" => "M4 9V4h5M15 4h5v5M20 15v5h-5M9 20H4v-5",
        "note" => "M9 18V6l11-2v12M9 18a3 3 0 1 1-6 0 3 3 0 0 1 6 0zM20 16a3 3 0 1 1-6 0 3 3 0 0 1 6 0z",
        "play" => "M8 5l12 7-12 7z",
        "feed" => "M4 5h16M4 10h16M4 15h10M4 20h10",
        "heart" => "M12 20 4 12a4.500 4.500 0 0 1 8-4 4.500 4.500 0 0 1 8 4z",
        "comment" => "M4 4h16v12h-9l-5 4v-4H4z",
        "repost" => "M4 11V7h15M16 4l3 3-3 3M20 13v4H5M8 20l-3-3 3-3",
        "more" => "M5 12h.5M12 12h.5M19 12h.5",
        "watch" => "M3 5h18v14H3zM10 9l5 3-5 3z",
        "live" => "M11 12h2M8.500 8.500a5 5 0 0 0 0 7M15.500 8.500a5 5 0 0 1 0 7M5.500 5.500a9 9 0 0 0 0 13M18.500 5.500a9 9 0 0 1 0 13",
        "upload" => "M12 16V5M7 10l5-5 5 5M5 20h14",
        "shuffle" => "M3 7h4l10 10h4M3 17h4l3-3M14 10l3-3h4M18 4l3 3-3 3M18 14l3 3-3 3",
        "again" => "M20 5v5h-5M19.2 10a8 8 0 1 0 .6 4",
        "repeat" => "M17 3l3 3-3 3M4 11V9a3 3 0 0 1 3-3h13M7 21l-3-3 3-3M20 13v2a3 3 0 0 1-3 3H4",
        "repeat-one" => "M17 3l3 3-3 3M4 11V9a3 3 0 0 1 3-3h13M7 21l-3-3 3-3M20 13v2a3 3 0 0 1-3 3H4M11 10.500l1.500-1v5",
        "pause" => "M8 5v14M16 5v14",
        "muted" => "M11 5 6 9H2v6h4l5 4V5zM16 9l6 6M22 9l-6 6",
        "pin" => "M9 3h6l-1 6 4 4H6l4-4-1-6zM12 13v8",
        "thread" => "M4 4h12v9H9l-4 3v-3H4zM9 13v3h6l4 3v-3h1V8h-4",
        "poll" => "M5 20V10M12 20V4M19 20v-7",
        "sun" => "M12 16a4 4 0 1 0 0-8 4 4 0 0 0 0 8zM12 2v3M12 19v3M2 12h3M19 12h3M5 5l2 2M17 17l2 2M5 19l2-2M17 7l2-2",
        "moon" => "M20 14.500A8.500 8.500 0 0 1 9.500 4a8.500 8.500 0 1 0 10.500 10.500z",
        "bookmark" => "M6 4h12v16l-6-4.5L6 20z",
        "flag" => "M5 21V4M5 4h12l-2 4 2 4H5",
        _ => "",
    };
    rsx! {
        svg { class: "icon", view_box: "0 0 24 24", "aria-hidden": "true", path { d: lines } }
    }
}

#[component]
pub fn Avatar(name: String, #[props(default)] small: bool) -> Element {
    let face = faces::use_face(&name);
    if let Some(Some(media)) = face {
        return rsx! { social::Portrait { key: "{media}", media, name, small } };
    }
    let hue = words::hue(&name);
    rsx! {
        span { class: if small { "avatar small" } else { "avatar" }, style: "--hue:{hue}", "aria-hidden": "true", {words::initials(&name)} }
    }
}

/// A window on top of everything. It keeps the focus inside, and Escape or a click outside closes it.
#[component]
pub fn Dialog(title: String, onclose: EventHandler<()>, #[props(default)] wide: bool, children: Element) -> Element {
    let id = use_hook(|| format!("dialog-{}", purrlor_core::protocol::Id::new()));
    use_page("dialog", id.clone(), move |_| onclose.call(()));
    rsx! {
        dialog { id: "{id}", class: if wide { "dialog large" } else { "dialog" }, "aria-labelledby": "{id}-title",
            div { class: "inside",
                header {
                    h2 { id: "{id}-title", "{title}" }
                    button { class: "plain", r#type: "button", "aria-label": "Close", onclick: move |_| onclose.call(()), Icon { name: "close" } }
                }
                {children}
            }
        }
    }
}

/// A line of text to fill in.
#[component]
pub fn Field(
    label: String,
    value: Signal<String>,
    #[props(default = "text")] kind: &'static str,
    #[props(default)] hint: String,
    #[props(default)] placeholder: String,
    #[props(default = "off")] autocomplete: &'static str,
    #[props(default)] most: Option<i64>,
    #[props(default)] focus: bool,
    #[props(default)] numeric: bool,
) -> Element {
    let mut value = value;
    // While someone types, the field's own text counts: in the desktop app an answer to an earlier letter can
    // come after the next one. Only a change from elsewhere is written into it.
    let mut typed = use_hook(|| CopyValue::new(value.peek().clone()));
    let id = use_hook(|| format!("field-{}", purrlor_core::protocol::Id::new()));
    use_effect({
        let id = id.clone();
        move || {
            let now = value();
            if *typed.peek() != now {
                page::call("put", &[json!(id), json!(now)]);
                typed.set(now);
            }
        }
    });
    rsx! {
        div { class: "field",
            label { r#for: "{id}", "{label}" }
            input {
                id: "{id}",
                r#type: kind,
                initial_value: "{value.peek()}",
                placeholder: "{placeholder}",
                autocomplete,
                autocapitalize: "none",
                spellcheck: "false",
                maxlength: most,
                inputmode: if numeric { "numeric" },
                "data-focus": if focus { "true" },
                "aria-describedby": if !hint.is_empty() { "{id}-hint" },
                oninput: move |event| {
                    typed.set(event.value());
                    value.set(event.value());
                },
            }
            if !hint.is_empty() {
                small { id: "{id}-hint", "{hint}" }
            }
        }
    }
}

/// One of several, each a value and what it is called.
#[component]
pub fn Pick(label: String, options: Vec<(String, String)>, at: String, #[props(default)] inline: bool, #[props(default)] disabled: bool, onpick: EventHandler<String>) -> Element {
    let id = use_hook(|| format!("pick-{}", purrlor_core::protocol::Id::new()));
    rsx! {
        div { class: if inline { "field inline" } else { "field" },
            label { r#for: "{id}", "{label}" }
            select { id: "{id}", disabled, onchange: move |event| onpick.call(event.value()),
                for (value, name) in options {
                    option { key: "{value}", value: "{value}", selected: value == at, "{name}" }
                }
            }
        }
    }
}

/// The same for numbers.
pub fn named<const N: usize>(all: [(u32, &str); N]) -> Vec<(String, String)> {
    all.map(|(count, name)| (count.to_string(), name.to_owned())).into()
}

#[component]
pub fn Switch(label: String, #[props(default)] hint: String, on: bool, #[props(default)] disabled: bool, onchange: EventHandler<bool>) -> Element {
    rsx! {
        label { class: "switch",
            span {
                "{label}"
                if !hint.is_empty() {
                    small { "{hint}" }
                }
            }
            input { r#type: "checkbox", role: "switch", checked: on, disabled, onchange: move |event| onchange.call(event.checked()) }
        }
    }
}

/// Tabs on the left of a settings window, or above it on a phone.
#[component]
pub fn Tabs(names: Vec<&'static str>, at: Signal<&'static str>) -> Element {
    let mut at = at;
    rsx! {
        div { class: "tabs", role: "tablist",
            for name in names {
                button { key: "{name}", r#type: "button", role: "tab", "aria-selected": if at() == name { "true" } else { "false" }, onclick: move |_| at.set(name), "{name}" }
            }
        }
    }
}

/// Short messages about what just happened.
#[component]
pub fn Notes() -> Element {
    let app = use_app();
    let mut notes = app.notes;
    // Above any window that was opened before it.
    use_effect(move || {
        if !notes.read().is_empty() {
            page::call("raise", &[json!("notes")]);
        }
    });
    rsx! {
        div { id: "notes", class: "notes", popover: "manual", role: "status", "aria-live": "polite",
            for note in notes() {
                button { key: "{note.id}", class: if note.bad { "note bad" } else { "note" }, r#type: "button", title: "Dismiss", onclick: move |_| notes.write().retain(|there| there.id != note.id), "{note.text}" }
            }
        }
    }
}

#[component]
pub fn Spinner() -> Element {
    let mut long = use_signal(|| false);
    use_future(move || async move {
        purrlor_core::sleep(std::time::Duration::from_secs(5)).await;
        long.set(true);
    });
    rsx! { div { class: "splash", role: "status", span { class: "mark", "Purrlor" } span { class: "bar" } if long() { p { class: "quiet", "The server isn't answering. Still trying…" } } } }
}
