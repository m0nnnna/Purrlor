//! Notifications: saying how the app is being used, showing what the server says to show, what someone wants to
//! hear of, and the security notes that must be seen.
use std::collections::BTreeSet;

use dioxus::prelude::*;
use purrlor_core::protocol::{Action, Id, Level, security_words};
use serde_json::json;

use crate::{hearing::{HearingSettings, SoundSettings, Sounds}, host, marks, page, shell::when, state::{At, Open, use_app}, system, themed, ui::{Dialog, Pick, Switch}};

/// What goes on for as long as someone is signed in and the app is on the screen.
pub fn use_notify() {
    let app = use_app();
    let mut state = app.notify;
    let pointed = use_context::<themed::Pointed>();
    let account = use_hook(|| app.account().map(|account| account.name).unwrap_or_default());

    // Opened by a link to a message.
    use_hook(|| marks::linked(app, &host::path()));
    system::use_system(account, move |news| {
        if let Some(now) = news["state"].as_str() {
            state.set(["on", "off", "denied", "install"].into_iter().find(|known| *known == now).unwrap_or("unsupported"));
        }
        if news["failed"] == true {
            app.say_bad("Notifications couldn't be turned on. Try again in a while.");
        }
        // A notification was clicked.
        if let Some(path) = news["open"].as_str() {
            app.close();
            app.go(At::read(path));
            marks::linked(app, path);
            themed::point_at(pointed, path);
        }
    });

    let sounds = app.sounds;
    use_hook(|| { let mut ticker = app.ticker; ticker.set(app.note("ticker").unwrap_or_default() != "off"); });
    // So the server knows whom not to ring, and on which device.
    use_effect(move || {
        let channel = match (app.at)() {
            At::Space(_, channel) => channel,
            _ => None,
        };
        // The computer knows better than the page whether anyone is at it.
        let desk = (app.desk)();
        let active = (app.looking)() && desk.map_or(!(app.idle)(), |desk| desk.lately);
        sounds.read();
        let notices = state() == "on" || Sounds::of(app).listens();
        if let Some(handle) = app.client.read().as_ref() {
            handle.0.attend(active, desk.is_some_and(|desk| desk.here), notices, channel);
        }
        if let Some(channel) = channel.filter(|_| active) {
            system::close(&[channel.to_string()]);
        }
    });

    use_effect(move || {
        app.changed();
        let Some(client) = app.now() else { return };
        let notices = client.notices();
        Sounds::came(app, &notices);
        for notice in notices {
            if *state.peek() != "on" {
                continue;
            }
            system::show(&notice);
            if let Some(message) = notice.message {
                client.shown(message);
            }
        }
    });

    // What has been read elsewhere needs no notification any more.
    let unread = use_memo(move || app.look(|store| store.unread_channels()).into_iter().collect::<BTreeSet<Id>>());
    let mut before = use_hook(|| CopyValue::new(BTreeSet::<Id>::new()));
    use_effect(move || {
        let now = unread();
        let read: Vec<String> = before.peek().difference(&now).map(Id::to_string).collect();
        if !read.is_empty() {
            system::close(&read);
        }
        before.set(now);
    });

    // The page's title says how many mentions wait, and where someone is.
    let title = use_memo(move || {
        let mentions: i64 = app.look(|store| store.unread()).values().map(|(_, mentions)| mentions).sum();
        let here = match (app.at)() {
            At::Space(space, Some(channel)) => app.channels(space).into_iter().find(|badge| badge.channel.id == channel).map(|badge| format!("#{} · ", badge.channel.name)),
            At::Feed(_) => Some("Feed · ".into()),
            At::Post(_) => Some("Post · ".into()),
            At::Person(name) => Some(format!("@{name} · ")),
            At::Activity => Some("Notifications · ".into()),
            At::Watch(_) => Some("WATCH · ".into()),
            _ => None,
        };
        let count = if mentions > 0 { format!("({mentions}) ") } else { String::new() };
        format!("{count}{}Purrlor", here.unwrap_or_default())
    });
    use_effect(move || page::call("title", &[json!(title())]));
}

/// The switch in someone's own settings.
#[component]
pub fn NotifySettings() -> Element {
    let app = use_app();
    let state = (app.notify)();
    #[cfg(target_os = "android")]
    let why = match state {
        "denied" => "Notifications are blocked for Purrlor. Allow them in the phone's settings, then turn this on.",
        _ => "",
    };
    #[cfg(not(target_os = "android"))]
    let why = match state {
        "denied" => "Your browser has blocked notifications from this site. Allow them in the browser's settings for this site, then turn this on.",
        "install" => "On an iPhone or iPad, first add Purrlor to the home screen (Share, then Add to Home Screen), open it from there, and turn this on.",
        "unsupported" if system::WEB => "This browser can't show notifications.",
        "unsupported" => "There is no notification service on this computer.",
        _ => "",
    };
    rsx! {
        Switch { label: "Notify me on this device", hint: "Mentions of you, and whatever else you've asked for per Space or channel.", on: state == "on",
            disabled: !why.is_empty(), onchange: move |on| system::turn(app, on) }
        if !why.is_empty() {
            p { class: "wrong", role: "status", "{why}" }
        }
        {wake_hint(state)}
        p { class: "quiet", "What you hear of is chosen in each Space's settings, and with the bell at the top of a channel." }
        HearingSettings {}
        SoundSettings {}
    }
}

/// On a phone, a closed app hears of nothing without another app to wake it.
fn wake_hint(state: &str) -> Element {
    #[cfg(target_os = "android")]
    if state == "on" && !(consume_context::<crate::android::Phone>().push)().distributor {
        return rsx! { p { class: "wrong", role: "status", "No UnifiedPush app is installed, so you only hear of things while Purrlor is running. Install one such as ntfy, then turn this off and on again." } };
    }
    let _ = state;
    rsx! {}
}

fn called(level: Level) -> &'static str {
    match level {
        Level::All => "All messages",
        Level::Mentions => "Only mentions",
        Level::Nothing => "Nothing",
    }
}

/// What to be told about, for a Space or one of its channels.
#[component]
pub fn LevelPick(space: Id, channel: Option<Id>) -> Element {
    let app = use_app();
    let whole = use_memo(move || app.look(|store| store.level(space)));
    let chosen = use_memo(move || app.look(|store| store.level(channel.unwrap_or(space))));
    let dm = use_memo(move || app.look(|store| store.dm(space)).is_some());
    let mut options: Vec<(String, String)> = [Level::All, Level::Mentions, Level::Nothing].into_iter().filter(|level| !dm() || *level != Level::Mentions).map(|level| (level.name().into(), called(level).into())).collect();
    let at = if channel.is_some() {
        options.insert(0, (String::new(), format!("As the Space: {}", called(whole().unwrap_or_default()).to_lowercase())));
        chosen().map(|level| level.name().to_owned()).unwrap_or_default()
    } else {
        // Nobody is mentioned in a DM: the server can't tell.
        chosen().unwrap_or(if dm() { Level::All } else { Level::default() }).name().to_owned()
    };
    rsx! {
        Pick { label: "Notify me about", at, options, onpick: move |to: String| app.act(Action::NotifyLevel { space, channel, level: Level::from_name(&to) }) }
    }
}

/// Opened by the bell at the top of a channel.
#[component]
pub fn ChannelNotify(space: Id, channel: Id) -> Element {
    let app = use_app();
    let name = app.channels(space).into_iter().find(|badge| badge.channel.id == channel).map(|badge| badge.channel.name).unwrap_or_default();
    let dm = app.look(|store| store.dm(space)).is_some();
    rsx! {
        Dialog { title: if dm { "Notifications from here".to_owned() } else { format!("Notifications in #{name}") }, onclose: move |()| app.close(),
            div { class: "body",
                LevelPick { space, channel: (!dm).then_some(channel) }
                if (app.notify)() != "on" {
                    p { class: "quiet", "Notifications are off on this device." }
                    button { class: "link", onclick: move |_| app.show(Open::Me), "Your settings" }
                }
            }
        }
    }
}

/// Changes to how the account is signed in to, until the person says they've seen them.
#[component]
pub fn SecurityAlert() -> Element {
    let app = use_app();
    let notes = use_memo(move || app.look(|store| store.security()));
    // Closed for now: it comes back the next time the app is opened.
    let mut later = use_signal(|| 0_i64);
    let newest = use_memo(move || notes.read().last().map_or(0, |note| note.n));
    if newest() <= later() || (app.open)().is_some() {
        return rsx! {};
    }
    rsx! {
        Dialog { title: "Your account's security changed", onclose: move |()| later.set(newest()),
            div { class: "body",
                ul { class: "things",
                    for note in notes() {
                        li { key: "{note.n}", div { {security_words(&note.what)} small { {when(note.at)} } } }
                    }
                }
                p { "If this wasn't you, set a new password and look through your devices." }
                div { class: "row",
                    button { class: "wide", onclick: move |_| { later.set(newest()); app.show(Open::Me); }, "Your settings" }
                    button { class: "main", "data-focus": "true", onclick: move |_| app.act(Action::SecuritySeen { n: newest() }), "I've seen this" }
                }
            }
        }
    }
}
