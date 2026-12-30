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

#[cfg(not(target_family = "wasm"))]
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
