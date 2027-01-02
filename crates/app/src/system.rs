//! The system's own notifications. In a browser the page and its service worker do it (web/page.js, web/sw.js),
//! and in the desktop app desktop.rs talks to the system.
use purrlor_core::protocol::Notice;
use serde_json::{Value, json};

use crate::state::App;

pub use here::*;

#[cfg(target_family = "wasm")]
mod here {
    use super::*;
    use crate::page::{self, use_page};

    pub const WEB: bool = true;

    /// Tells whether notifications are on here, and what was clicked. `account` is whose choice counts.
    pub fn use_system(account: String, on: impl FnMut(Value) + 'static) {
        use_page("notices", account, on);
    }

    /// Call this right from the click: a browser only asks then.
    pub fn turn(_: App, on: bool) {
        page::call("turnNotices", &[json!(on)]);
    }

    pub fn show(notice: &Notice) {
        page::call("notify", &[json!(notice)]);
    }

    /// Takes away the notifications with these tags.
    pub fn close(tags: &[String]) {
        page::call("unnotify", &[json!(tags)]);
    }

    /// Nothing of this account is pushed here any more. Keeping the choice, it starts again when they sign in.
    pub fn forget(keep_choice: bool) {
        page::call("forgetNotices", &[json!(keep_choice)]);
    }
}

#[cfg(not(any(target_family = "wasm", target_os = "android")))]
mod here {
    use super::*;
    use crate::desktop;
    use dioxus::prelude::*;

    pub const WEB: bool = false;

    pub fn use_system(_: String, on: impl FnMut(Value) + 'static) {
        let app = crate::state::use_app();
        let on = use_callback({
            let mut on = on;
            move |news| on(news)
        });
        use_future(move || async move {
            let mut clicked = desktop::clicks();
            let there = desktop::start().await;
            // On unless they turned it off: it is their own computer, and nothing asks first.
            let off = app.note("notify").as_deref() == Some("off");
            on.call(json!({ "state": if !there { "unsupported" } else if off { "off" } else { "on" } }));
            while let Some(url) = futures_util::StreamExt::next(&mut clicked).await {
                desktop::come_forward();
                // The app's own notices lead nowhere in particular.
                if !url.is_empty() {
                    on.call(json!({ "open": url }));
                }
            }
        });
    }

    pub fn turn(app: App, on: bool) {
        app.set_note("notify", if on { "on" } else { "off" });
        let mut state = app.notify;
        state.set(if on { "on" } else { "off" });
    }

    pub fn show(notice: &Notice) {
        desktop::show(notice);
    }

    pub fn close(tags: &[String]) {
        desktop::close(tags);
    }

    pub fn forget(_: bool) {
        desktop::close_all();
    }
}

/// The phone's notifications are Java's (crates/deploy/android), which also takes pushes while the app is closed.
#[cfg(target_os = "android")]
mod here {
    use super::*;
    use crate::{android::{say, use_phone}, host};
    use dioxus::prelude::*;

    /// Registers with the app on the phone that wakes Purrlor, if there is one. `ask` asks for the permission.
    fn register(app: App, ask: bool) {
        spawn(async move {
            let key = host::request("GET", "push/key", None).await.ok().and_then(|answer| answer["key"].as_str().map(str::to_owned));
            say(json!({ "do": "push", "on": true, "ask": ask, "key": key }));
            app.set_note("notify", "on");
        });
    }

    pub fn use_system(_: String, on: impl FnMut(Value) + 'static) {
        let app = crate::state::use_app();
        let mut phone = use_phone();
        let on = use_callback({
            let mut on = on;
            move |news| on(news)
        });
        // Addresses change, and the app that wakes us may have been installed since.
        use_hook(|| {
            if app.note("notify").as_deref() == Some("on") {
                register(app, false);
            }
        });
        use_effect(move || {
            let now = (phone.push)();
            let wanted = app.note("notify").as_deref() == Some("on");
            on.call(json!({ "state": match now.state.as_str() {
                "denied" => "denied",
                "on" if wanted => "on",
                _ => "off",
            } }));
        });
        use_effect(move || {
            if (phone.open)().is_some() && let Some(path) = phone.open.write().take() {
                on.call(json!({ "open": path }));
            }
        });
    }

    /// Android asks for the permission itself.
    pub fn turn(app: App, on: bool) {
        if on {
            return register(app, true);
        }
        app.set_note("notify", "off");
        say(json!({ "do": "push", "on": false }));
    }

    pub fn show(notice: &Notice) {
        say(json!({ "do": "notify", "notice": notice }));
    }

    pub fn close(tags: &[String]) {
        say(json!({ "do": "unnotify", "tags": tags }));
    }

    pub fn forget(_: bool) {
        say(json!({ "do": "push", "on": false, "forget": true }));
    }
}
