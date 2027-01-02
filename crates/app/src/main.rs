//! Purrlor's screens. What they show comes from the shared core's own store, so they never wait for the network
//! and hold no logic of their own.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod activity;
mod around;
#[cfg(target_os = "android")]
mod android;
mod builder;
mod calendar;
mod call;
mod card;
mod circle;
mod commissions;
mod lists;
mod tags;
#[cfg(all(target_os = "linux", feature = "desktop"))]
mod call_linux;
mod chat;
mod code;
mod commands;
#[cfg(not(any(target_family = "wasm", target_os = "android")))]
mod desktop;
mod dms;
mod embeds;
mod emotes;
mod everyone;
mod faces;
mod feed;
mod files;
mod forward;
mod golive;
mod hearing;
mod home;
mod hooks;
mod host;
mod hotkeys;
#[cfg(all(feature = "desktop", not(target_family = "wasm")))]
mod installed;
mod keys;
mod later;
mod likes;
mod live;
mod look;
mod manage;
mod marks;
mod me;
mod members;
mod mentions;
mod music;
mod news;
mod notify;
mod nsfw;
mod old;
mod order;
mod page;
mod people;
mod polls;
// Read by the Android app, and tested anywhere.
#[cfg(any(target_os = "android", test))]
mod phone;
mod profile;
mod reports;
mod saved;
mod search;
#[cfg(any(target_os = "android", target_family = "wasm", test))]
#[cfg_attr(not(any(target_os = "android", target_family = "wasm")), allow(dead_code))]
mod share;
mod shell;
mod sign_in;
mod social;
mod space;
mod state;
mod stories;
mod stream;
mod stream_chat;
mod suggest;
mod system;
mod terms;
mod themed;
mod together;
mod thread;
mod threads;
mod ui;
mod upload;
mod voice;
mod video;
#[cfg(target_family = "wasm")]
mod visitor;
#[cfg(target_family = "wasm")]
mod web_app;
mod welcome;
mod words;
mod write;
mod yours;

use dioxus::prelude::*;
use purrlor_core::{Status, Store, protocol::Code};
use serde_json::json;

use crate::{later::{Later, What}, page::use_page, sign_in::{Confirm, Gate}, state::{App, At}, ui::{Notes, Spinner}};

fn main() {
    #[cfg(feature = "desktop")]
    {
        use dioxus::desktop::{Config, LogicalSize, WindowBuilder};
        // Another copy may run already.
        if installed::start().is_none() {
            return;
        }
        let window = WindowBuilder::new().with_title("Purrlor").with_inner_size(LogicalSize::new(1280.0, 820.0)).with_min_inner_size(LogicalSize::new(360.0, 480.0));
        let window = installed::window(window);
        #[cfg(target_os = "linux")]
        let calls = [include_str!("../web/call_linux.js")];
        // The kit first: what follows doesn't look for it then.
        #[cfg(not(target_os = "linux"))]
        let calls = [include_str!("../web/livekit/livekit-client.umd.js"), include_str!("../web/call.js")];
        // hls.js and live.js with them, since this page can't fetch scripts. Nothing else says what the text is in.
        let head = format!("<meta charset=\"utf-8\"><style>{}</style><script>{}</script><script>{}</script><script>{}</script><script>{}</script><script>{}</script><script>{}</script>", include_str!("../web/app.css"), include_str!("../web/page.js"), include_str!("../web/secret.js"), concat!(include_str!("../web/emoji.js"), "\n", include_str!("../web/sounds.js"), "\n", include_str!("../web/together.js"), "\n", include_str!("../web/themes.js")), include_str!("../web/hls/hls.min.js"), include_str!("../web/live.js"), calls.join("</script><script>"));
        LaunchBuilder::desktop().with_cfg(Config::new().with_window(window).with_menu(None).with_close_behaviour(installed::close_behaviour()).with_data_directory(installed::web_folder()).with_disable_drag_drop_handler(true).with_disable_context_menu(false).with_custom_head(head).with_background_color((5, 6, 7, 255))).launch(Root);
    }
    #[cfg(feature = "android")]
    {
        use dioxus::mobile::{Config, WindowBuilder};
        let calls = [include_str!("../web/livekit/livekit-client.umd.js"), include_str!("../web/call.js")];
        let head = format!("<meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1, viewport-fit=cover, interactive-widget=resizes-content\"><style>{}</style><script>{}</script><script>{}</script><script>{}</script><script>{}</script><script>{}</script><script>{}</script><script>{}</script>", include_str!("../web/app.css"), include_str!("../web/page.js"), include_str!("../web/android.js"), include_str!("../web/secret.js"), concat!(include_str!("../web/emoji.js"), "\n", include_str!("../web/sounds.js"), "\n", include_str!("../web/together.js"), "\n", include_str!("../web/themes.js")), include_str!("../web/hls/hls.min.js"), include_str!("../web/live.js"), calls.join("</script><script>"));
        // Said to be invisible, the renderer applies changes without waiting for a frame to be drawn, which never
        // comes in the background: a call's buttons must work there too.
        let window = WindowBuilder::new().with_visible(false);
        LaunchBuilder::mobile().with_cfg(Config::new().with_window(window).with_custom_head(head).with_disable_drag_drop_handler(true).with_background_color((5, 6, 7, 255))).launch(Root);
    }
    #[cfg(not(any(feature = "desktop", feature = "android")))]
    dioxus::launch(Root);
}

#[component]
fn Root() -> Element {
    let app = App::provide();
    files::provide_addresses();
    faces::provide_faces();
    everyone::provide_everyone();
    around::provide_around();
    embeds::provide_playing();
    music::provide_tunes();
    #[cfg(any(target_family = "wasm", target_os = "android"))]
    share::provide_sharing();
    themed::provide_pointed();
    look::provide_feed_back();
    let air = golive::Air::provide();
    call::Calls::provide(app, air);
    #[cfg(target_os = "android")]
    android::Phone::provide();
    let (mut looking, mut narrow, mut at, mut idle, mut members, mut dense) = (app.looking, app.narrow, app.at, app.idle, app.members, app.dense);
    // Whether there is anyone to connect as. In a browser only the server knows.
    let mut signed_in = use_signal(|| None::<bool>);

    use_page("watch", "", move |news| {
        if let Some(now) = news["looking"].as_bool() {
            looking.set(now);
            if let Some(client) = app.now() {
                if now {
                    client.hurry();
                } else {
                    spawn(async move { host::save_now(&client).await });
                }
            }
        }
        if let Some(now) = news["idle"].as_bool() {
            idle.set(now);
        }
        if let Some(now) = news["narrow"].as_bool() {
            narrow.set(now);
        }
        if let Some(room) = news["room"].as_bool() {
            members.set(room && app.note("members").is_none());
        }
        if let Some(now) = news["dense"].as_bool() {
            dense.set(now);
        }
        if let Some(path) = news["moved"].as_str() {
            at.set(At::read(path));
        }
        if let (true, Some(client)) = (news["online"] == true, app.now()) {
            client.hurry();
        }
        if news["write"] == true && app.now().is_some() {
            app.go(At::Feed(purrlor_core::protocol::Feed::Home));
        }
    });
    let start = use_callback(move |store: Store| {
        let note = |name| store.note(name).ok().flatten();
        page::call("look", &["theme", "accent", "drawing", "density"].map(|name| note(name).into()));
        if let Some(density) = note("density") {
            dense.set(density == "irc");
        }
        if let Some(css) = note("css") {
            page::call("wear", &[css.into()]);
        }
        if note("members").is_some() {
            members.set(false);
        }
        signed_in.set(Some(true));
        spawn(app.follow(store));
    });
    // The same store goes on, with whatever was still to be sent, if it is the same person.
    let again = use_callback(move |()| {
        spawn(async move {
            let (mut store, _) = host::open_again(app.now()).await;
            // Of whoever was here before, nothing is shown to somebody else, not even until the server says who this is.
            if let Ok(Some(before)) = store.account() && let Ok(me) = host::request("GET", "auth/me", None).await && me["account"] != json!(before.id) {
                let _ = store.erase();
            }
            start.call(store);
        });
    });
    use_future(move || async move {
        let (store, there) = host::open().await;
        #[cfg(target_family = "wasm")]
        if !there && host::from_old().await {
            app.say("You're signed in, as you were in the old Purrlor.");
            return again.call(());
        }
        if there { start.call(store) } else { signed_in.set(Some(false)) }
    });

    // Signed out from elsewhere: nothing more about them is shown here.
    use_effect(move || {
        if (app.status)() == Status::Stopped(Code::SignedOut) {
            system::forget(true);
            // The next one to sign in here may be someone else.
            let mut fresh = app.fresh;
            fresh.set(Default::default());
        }
    });

    let status = (app.status)();
    let account = app.account();
    if let Some(account) = &account {
        words::at_home(&account.name);
    }
    let known = account.is_some();
    let screen = match (signed_in(), status) {
        // Public posts and pages need no account.
        #[cfg(target_family = "wasm")]
        (Some(false), _) | (_, Status::Stopped(Code::SignedOut)) if visitor::shows(&(app.at)()) => rsx! { Later { what: What::Visitor(EventHandler::new(move |()| again.call(()))) } },
        #[cfg(not(target_family = "wasm"))]
        (Some(false), _) | (_, Status::Stopped(Code::SignedOut)) => rsx! { sign_in::PickServer { onin: move |()| again.call(()) } },
        #[cfg(target_family = "wasm")]
        (Some(false), _) | (_, Status::Stopped(Code::SignedOut)) => rsx! { Later { what: What::SignIn(EventHandler::new(move |()| again.call(()))) } },
        (_, Status::Stopped(Code::NeedsSecond)) => rsx! { Later { what: What::SetUp(EventHandler::new(move |()| again.call(()))) } },
        (_, Status::Stopped(code)) => rsx! {
            Gate { title: if code == Code::TooOld { "Purrlor was updated" } else { "Purrlor stopped" },
                p { {words::why(code)} }
                button { class: "main", onclick: move |_| host::reload(), "Reload" }
            }
        },
        _ if !known => rsx! { Spinner {} },
        _ if (app.at)() == At::Connect => rsx! { Later { what: What::Connect } },
        // A list of one, so that nothing the screens hold of one person is there for the next.
        _ => rsx! { for id in account.iter().map(|account| account.id) { shell::Shell { key: "{id}" } } },
    };
    rsx! {
        {screen}
        if (app.confirming)().is_some() {
            Confirm {}
        }
        music::Player {}
        Notes {}
        {program(EventHandler::new(move |()| again.call(())))}
    }
}

/// The tray, updates and the rest of being a program, or what the phone or an installed web app needs.
#[cfg_attr(not(target_os = "android"), allow(unused_variables))]
fn program(onin: EventHandler<()>) -> Element {
    #[cfg(feature = "desktop")]
    return rsx! { installed::Desktop {} };
    #[cfg(target_os = "android")]
    return rsx! { android::Screen { onin } };
    #[cfg(target_family = "wasm")]
    return rsx! { web_app::WebApp {} };
    #[cfg(not(any(feature = "desktop", target_os = "android", target_family = "wasm")))]
    rsx! {}
}
