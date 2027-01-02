//! The welcome guide: four short steps for someone new. Who you are, a Space to join, what is where, and where to go
//! next. Each step can be skipped, and closing it counts as having seen it, on every device. The settings open it again.
use std::collections::BTreeSet;

use dioxus::prelude::*;
use purrlor_core::{Status, protocol::{Action, MAX_DISPLAY}};

use crate::{
    builder::{Arriving, Choose, Got}, home::Explore, host, social, state::{App, At, Open, use_app}, ui::{Avatar, Dialog, Field, Icon},
};

/// Opens it for whoever hasn't seen it and is in no Space yet.
pub async fn greet(app: App) {
    let Ok(me) = host::request("GET", "auth/me", None).await else { return };
    // Meanwhile they may have gone somewhere.
    if me["welcomed"] == false && app.open.peek().is_none() && *app.at.peek() == At::Home {
        app.show(Open::Welcome);
    }
}

const TITLES: [&str; 4] = ["Welcome to Purrlor", "Join a Space", "Finding your way around", "You’re all set"];

const PLACES: [(&str, &str, &str); 6] = [
    ("home", "Home", "What is going on now: calls, streams, what waits to be read and what is new from people you follow."),
    ("chat", "Direct messages", "Write to one person or a few. Only you and they can read it."),
    ("hash", "Spaces and channels", "Each Space is a community. Its channels are listed beside it, and a click on a voice channel joins the call. Drag Spaces into your own order."),
    ("feed", "Feed and Watch", "Posts, stories, videos and live streams, from here and from the servers this one knows."),
    ("bell", "Notifications", "Mentions, answers, likes and new followers, all in one place."),
    ("gear", "Your own corner", "Click your picture at the bottom left for your profile, your status, light or dark, and every setting."),
];

#[component]
pub fn Welcome() -> Element {
    let app = use_app();
    let mut step = use_signal(|| 0_usize);
    let online = use_memo(move || (app.status)() == Status::Online);
    let spaces = use_memo(move || app.look(|store| store.spaces()));
    use_context_provider(|| Arriving(Signal::new(BTreeSet::new())));
    let me = use_memo(move || app.account().map(|account| account.name).unwrap_or_default());
    let name = use_signal(String::new);
    // Seen from the moment it is open: whoever reloads the page instead of closing it isn't asked again.
    use_future(|| async {
        let _ = host::request("POST", "auth/welcomed", None).await;
    });
    let save = move || {
        let display = name.peek().trim().to_owned();
        if !display.is_empty() {
            dioxus::core::spawn_forever(async move {
                app.settle(Action::ProfileChange { display: Some(display), bio: None, color: None, avatar: None, banner: None, page: None, style: None, plain: false }).await;
            });
        }
    };
    let picked = move |got: Got| {
        spawn(async move {
            if app.settle(Action::ProfileChange { display: None, bio: None, color: None, avatar: Some(got.file.media), banner: None, page: None, style: None, plain: false }).await {
                app.say("That's you now.");
            }
        });
    };
    let next = move |event: FormEvent| {
        event.prevent_default();
        if step() == 0 {
            save();
        }
        if step() + 1 < TITLES.len() {
            return step += 1;
        }
        app.close();
        if let Some(space) = spaces.peek().first() {
            app.go(At::Space(space.id, None));
        }
    };
    let at = step();
    let joined = spaces.read().iter().map(|space| space.name.clone()).collect::<Vec<_>>();
    let go = match (at, joined.first()) {
        (3, Some(space)) => format!("Go to {space}"),
        (3, None) => "Start exploring".into(),
        _ => "Next".into(),
    };
    rsx! {
        Dialog { title: TITLES[at], wide: true, onclose: move |()| { if at == 0 { save(); } app.close(); },
            form { class: "body welcome", onsubmit: next,
                ol { class: "dots", role: "img", "aria-label": "Step {at + 1} of {TITLES.len()}",
                    for one in 0..TITLES.len() {
                        li { key: "{one}", "data-on": if one <= at { "true" } }
                    }
                }
                match at {
                    0 => rsx! {
                        p { "Purrlor is a place for your communities: chat, calls, posts, videos and profile pages. First, how people will see you." }
                        div { class: "you",
                            Avatar { name: me() }
                            Choose { id: "welcome-picture", label: "Choose a picture", crop: (1.0, 512), onpicked: picked }
                        }
                        Field { label: "Your name", value: name, most: MAX_DISPLAY as i64, placeholder: social::handle(&me(), &social::home(app)), hint: format!("What you like to be called. People can always find you as {}.", me()) }
                    },
                    1 => rsx! {
                        p { "Spaces are communities, each with its own channels, voice rooms and posts. Join one or two to get started." }
                        Explore { online }
                        p { class: "quiet", "You can also open an invite link that someone gave you, or start a Space of your own and invite your friends." }
                        button { class: "wide", r#type: "button", onclick: move |_| app.show(Open::NewSpace), "Use an invite link, or make a Space" }
                        if !joined.is_empty() {
                            p { role: "status", "You're in {joined.join(\", \")}." }
                        }
                    },
                    2 => rsx! {
                        ul { class: "guide",
                            for (icon, title, text) in PLACES {
                                li { key: "{title}", Icon { name: icon } span { b { "{title}" } " {text}" } }
                            }
                        }
                    },
                    _ => rsx! {
                        p { if let Some(space) = joined.first() { "{space} is waiting for you." } else { "Join a Space whenever you’re ready: they are on the home page." } }
                        ul { class: "guide",
                            li { Icon { name: "pencil" } span { b { "Make your profile yours." } " It has a page you can decorate: colours, music, art, friends. "
                                button { class: "link", r#type: "button", onclick: move |_| { app.close(); app.go(At::Person(social::handle(&me.peek(), &social::home(app)))); }, "Open my profile" } } }
                            li { Icon { name: "bell" } span { b { "Be told on your phone." } " Open Purrlor there, and turn notifications on in the settings." } }
                            li { Icon { name: "smile" } span { b { "Mention someone" } " with @ and their name, and react to a message by pointing at it or holding it." } }
                            li { Icon { name: "key" } span { b { "Keep your recovery key safe." } " You get it when you first write to someone. It is the only way to read your direct messages on a new device." } }
                        }
                    },
                }
                div { class: "row",
                    if at > 0 {
                        button { class: "wide", r#type: "button", onclick: move |_| step -= 1, "Back" }
                    }
                    span { class: "gap" }
                    if at < 3 {
                        button { class: "link", r#type: "button", onclick: move |_| { if at == 0 { save(); } app.close(); }, "Skip" }
                    }
                    button { class: "main", "{go}" }
                }
            }
        }
    }
}
