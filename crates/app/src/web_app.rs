//! The app in a browser, and installed from one: a count on its icon, what is shared into it, and how to install it.
use dioxus::prelude::*;
use serde_json::json;

use crate::{page::{self, use_page}, share::{Share, ShareTo, Sharing}, state::{At, use_app}, ui::Icon};

/// What the browser can do about installing it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum How {
    /// Nothing is known yet.
    #[default]
    Unknown,
    /// It is installed, and this is that.
    Done,
    /// The browser asks when we tell it to.
    Ask,
    /// On an iPhone or iPad, by hand.
    Apple,
    /// Perhaps from the browser's menu.
    Menu,
}

static HOW: GlobalSignal<How> = Signal::global(How::default);

#[component]
pub fn WebApp() -> Element {
    let app = use_app();
    let mut sharing = use_context::<Sharing>().0;
    let waiting = use_memo(move || app.waiting());
    use_effect(move || page::call("badge", &[json!(waiting())]));
    use_page("installed", "", move |news| {
        *HOW.write() = match news["how"].as_str() {
            Some("done") => How::Done,
            Some("ask") => How::Ask,
            Some("apple") => How::Apple,
            _ => How::Menu,
        };
    });
    use_page("shared", "", move |news| {
        if let Some(share) = serde_json::from_value::<Share>(news).ok().filter(|share| !share.is_empty()) {
            sharing.set(Some(share));
        }
    });
    rsx! {
        if app.account().is_some() && (app.at)() != At::Connect && sharing.read().is_some() {
            ShareTo {}
        }
    }
}

/// In the settings.
#[component]
pub fn Install() -> Element {
    rsx! {
        h3 { "Install Purrlor" }
        match *HOW.read() {
            How::Done => rsx! { p { class: "quiet", "You're using the installed app." } },
            How::Ask => rsx! {
                p { class: "quiet", "Open Purrlor from your home screen or list of apps, like any other app." }
                button { class: "wide", r#type: "button", onclick: move |_| page::call("install", &[]), "Install" }
            },
            How::Apple => rsx! { p { class: "quiet", "In Safari, tap Share, then " b { "Add to Home Screen" } ". On an iPhone or iPad, notifications only come to the installed app." } },
            How::Menu | How::Unknown => rsx! { p { class: "quiet", "Look for “Install app” or “Add to Home screen” in your browser's menu. Not every browser has it." } },
        }
    }
}

/// On a phone, until it is installed or they don't want to hear of it.
#[component]
pub fn InstallHint() -> Element {
    let app = use_app();
    let mut gone = use_signal(|| app.note("install hint").is_some());
    let how = *HOW.read();
    if gone() || !matches!(how, How::Ask | How::Apple) {
        return rsx! {};
    }
    let mut close = move || {
        gone.set(true);
        app.set_note("install hint", "gone");
    };
    rsx! {
        div { class: "install-hint", role: "status",
            p {
                if how == How::Apple {
                    "Add Purrlor to your home screen for notifications: tap Share, then " b { "Add to Home Screen" } "."
                } else {
                    "Install Purrlor for notifications and the whole screen."
                }
            }
            if how == How::Ask {
                button { class: "wide", r#type: "button", onclick: move |_| { page::call("install", &[]); close(); }, "Install" }
            }
            button { class: "plain", r#type: "button", "aria-label": "Don't show this again", onclick: move |_| close(), Icon { name: "close" } }
        }
    }
}
