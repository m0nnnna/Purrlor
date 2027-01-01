//! The frame: Spaces on the rail, a Space's channels, and what is in the open one.
use dioxus::prelude::*;
use purrlor_core::{Badge, Status, now, protocol::{Action, Answer, Channel, Feed, Id, Kind, Level, Permission, Query, Rule}};
use serde_json::json;

use crate::{
    around, builder::EditProfile, call::{CallBar, ChooseSource, Inside, use_voice}, card::{AudienceWindow, RepostWindow}, chat::Chat, dms::{DmPeople, Dms, KeysWindow, NewDm, NoDm}, forward::Forward, feed::SocialScreen, files::Viewer, host, golive::{self, AirBar, EndAsk, GoLive}, home::Home, live, me::Me, members::{Members, MemberCard}, notify::{ChannelNotify, SecurityAlert, use_notify}, old::{self, Bringing, OLD_APP, OldList, OldTalkView, use_beside}, page::{self, use_page},
    calendar::{DueCards, EventWindow, Events, RemindWindow}, manage::{Manage, Part}, likes::LikedBy, marks::{Pins, Versions}, nsfw, people, profile::Following, reports::{ReportWindow, Reports}, saved::{self, SavedMessages}, search::Search, social, space::{ChannelSettings, SpaceSettings},
    state::{App, Ask, At, Open, Watching, invite_in, may, provide_crowd, use_app}, stories::{NewStory, StoryViewer}, ui::{Avatar, Dialog, Field, Icon, Pick, Spinner, Switch}, video::{Edit as EditVideo, Upload}, words,
};

#[component]
pub fn Shell() -> Element {
    let app = use_app();
    provide_crowd();
    social::provide();
    people::provide_blocked();
    nsfw::provide();
    saved::provide_kept();
    live::provide();
    old::provide();
    use_notify();
    use_voice();
    golive::use_air_keeper();
    use_page("sort", "", move |news| sorted(app, &news));
    let spaces = use_memo(move || app.look(|store| store.spaces()));
    let at = (app.at)();

    // Out of a Space that is gone: to where they were last, or the first one.
    use_effect(move || {
        let spaces = spaces.read();
        let gone = match (app.at)() {
            // On a new device the first moment has no Spaces yet, and a link must not end up somewhere else.
            At::Space(space, _) | At::Feed(Feed::Space(space)) | At::Reports(Some(space)) | At::Events(space) | At::News(space) => !app.look(|store| Ok(store.space(space)?.is_some() || store.coming(space)?)) && app.sure(None),
            _ => false,
        };
        // Out of a group, back to the list of them.
        let at = app.at.peek().clone();
        if gone && let At::Space(space, _) = at && app.note("last dm").is_some_and(|last| last == space.to_string()) {
            return app.move_to(At::Dms);
        }
        if gone {
            let last = app.note("last").and_then(|id| id.parse::<Id>().ok()).filter(|last| spaces.iter().any(|space| space.id == *last));
            match last.or(spaces.first().map(|space| space.id)) {
                Some(space) => app.move_to(At::Space(space, if (app.narrow)() { None } else { app.last_in(space) })),
                None => app.move_to(At::Home),
            }
        }
    });
    // Next to the list there is always a channel open, also after the open one is deleted or hidden.
    use_effect(move || {
        if let At::Space(space, channel) = (app.at)() {
            let there = channel.is_some_and(|channel| app.channels(space).iter().any(|badge| badge.channel.id == channel));
            if !there && spaces.read().iter().any(|there| there.id == space) && (channel.is_none() || app.sure(Some(space))) {
                let next = if (app.narrow)() { None } else { app.last_in(space) };
                if next != channel {
                    app.move_to(At::Space(space, next));
                }
            }
        }
    });

    let (space, channel) = match at {
        At::Space(space, _) | At::Feed(Feed::Space(space)) if app.look(|store| store.space(space)).is_none() => return rsx! { Spinner {} },
        At::Space(space, channel) => (Some(space), channel),
        At::Reports(Some(space)) | At::Events(space) | At::News(space) => (Some(space), None),
        At::Feed(Feed::Space(space)) => (Some(space), None),
        _ => (None, None),
    };
    // A link to a channel that is so new that it isn't here yet.
    let coming = channel.zip(space).is_some_and(|(channel, space)| !app.sure(Some(space)) && !app.channels(space).iter().any(|badge| badge.channel.id == channel));
    let social = matches!(at, At::Feed(_) | At::Found(_) | At::Post(_) | At::Person(_) | At::Activity | At::Watch(_) | At::Live(_));
    let dm = space.is_some_and(|space| app.look(|store| store.dm(space)).is_some());
    rsx! {
        div { class: "shell", "data-pane": if channel.is_some() || social || matches!(at, At::Old(Some(_)) | At::Reports(_) | At::Events(_) | At::News(_) | At::Manage(_)) { "chat" } else { "list" },
            div { class: "tops",
                {update_pill()}
                Offline {}
                AirBar {}
                Bringing {}
            }
            Rail {}
            if dm || at == At::Dms {
                Dms { open: space }
            }
            if let At::Old(open) = at {
                OldList { open }
                // A list of one, for the key.
                for talk in open {
                    OldTalkView { key: "{talk}", at: talk }
                }
                if open.is_none() && !(app.narrow)() {
                    main { class: "empty", h1 { "Old messages" } p { "What you brought from the old Purrlor. Only you can read it." } }
                }
            } else if let At::Manage(part) = at {
                Manage { part }
            } else if let At::Events(of) = at {
                Channels { key: "{of}", space: of, open: None }
                for of in [of] {
                    Events { key: "{of}", space: of }
                }
            } else if let At::News(of) = at {
                Channels { key: "{of}", space: of, open: None }
                for of in [of] {
                    crate::news::News { key: "{of}", space: of }
                }
            } else if let At::Reports(of) = at {
                if let Some(space) = of {
                    Channels { key: "{space}", space, open: None }
                }
                // A list of one, for the key.
                for of in [of] {
                    Reports { key: "{of:?}", space: of }
                }
            } else if social {
                if let Some(space) = space {
                    Channels { key: "{space}", space, open: None, posts: true }
                }
                SocialScreen { at: at.clone() }
            } else if at == At::Dms {
                if !(app.narrow)() {
                    NoDm {}
                }
            } else if let Some(space) = space {
                if !dm {
                    Channels { key: "{space}", space, open: channel }
                }
                if coming {
                    main { class: "empty", Spinner {} }
                } else if let Some(channel) = channel {
                    // A list of one: keys only count inside a list, and each channel needs its own state.
                    for channel in [channel] {
                        nsfw::Door { key: "{channel}", space, channel, Chat { space, channel } }
                    }
                    if (app.members)() && !dm && (app.thread)().is_none_or(|(there, _)| there != channel) {
                        Members { key: "{space}", space }
                    }
                } else if !(app.narrow)() {
                    main { class: "empty", h1 { "No channel to show" } p { "There is none here that you can see." } }
                }
            } else {
                Home {}
            }
            if (app.ticker)() && !(app.narrow)() {
                crate::hearing::Ticker {}
            }
            crate::together::Song {}
        }
        if let At::Invite(invite, ref server) = at {
            Invited { key: "{invite}", invite, server: server.clone() }
        }
        match (app.open)() {
            Some(Open::NewSpace) => rsx! { NewSpace {} },
            Some(Open::NewChannel(space, parent)) => rsx! { NewChannel { space, parent } },
            Some(Open::Space(space)) => rsx! { SpaceSettings { space } },
            Some(Open::Channel(space, channel)) => rsx! { ChannelSettings { space, channel } },
            Some(Open::Member(space, account)) => rsx! { MemberCard { space, account } },
            Some(Open::Notify(space, channel)) => rsx! { ChannelNotify { space, channel } },
            Some(Open::Me) => rsx! { Me {} },
            Some(Open::Welcome) => rsx! { crate::welcome::Welcome {} },
            Some(Open::Status) => rsx! { around::StatusWindow {} },
            Some(Open::NewDm) => rsx! { NewDm {} },
            Some(Open::Saved) => rsx! { SavedMessages {} },
            Some(Open::Reminders) => rsx! { SavedMessages { reminders: true } },
            Some(Open::Remind(space, channel, message)) => rsx! { RemindWindow { space, channel, message } },
            Some(Open::Event(space, event)) => rsx! { EventWindow { space, event } },
            Some(Open::Dm(space)) => rsx! { DmPeople { key: "{space}", space } },
            Some(Open::Keys) => rsx! { KeysWindow {} },
            Some(Open::Ask(ask)) => rsx! { Asked { ask } },
            Some(Open::Forward(message, from)) => rsx! { Forward { message: *message, from } },
            Some(Open::View(file)) => rsx! { Viewer { key: "{file.media}", file } },
            Some(Open::Search(space, channel)) => rsx! { Search { space, channel } },
            Some(Open::Repost(post)) => rsx! { RepostWindow { key: "{post.id}", post } },
            Some(Open::Audience(post)) => rsx! { AudienceWindow { key: "{post.id}", post } },
            Some(Open::EditProfile) => rsx! { EditProfile {} },
            Some(Open::EditPage) => rsx! { EditProfile { page: true } },
            Some(Open::Circle(person, following)) => rsx! { crate::circle::Circle { key: "{person.account}-{following}", person, following } },
            Some(Open::Following) => rsx! { Following {} },
            Some(Open::Likes(post, comment)) => rsx! { LikedBy { post, comment } },
            Some(Open::Upload) => rsx! { Upload {} },
            Some(Open::EditVideo(post)) => rsx! { EditVideo { key: "{post.id}", post } },
            Some(Open::NewStory) => rsx! { NewStory {} },
            Some(Open::GoLive) => rsx! { GoLive {} },
            Some(Open::Pins(space, channel)) => rsx! { Pins { key: "{channel}", space, channel } },
        Some(Open::Versions(space, channel, message)) => rsx! { Versions { space, channel, message } },
            Some(Open::Report(about, what, text)) => rsx! { ReportWindow { about, what, text } },
            None => rsx! {},
        }
        StoryViewer {}
        DueCards {}
        SecurityAlert {}
        crate::hotkeys::CallKeys {}
        ChooseSource {}
        EndAsk {}
    }
}

fn update_pill() -> Element {
    #[cfg(feature = "desktop")]
    return rsx! { crate::installed::UpdatePill {} };
    #[cfg(not(feature = "desktop"))]
    rsx! {}
}

/// Says so when there has been no connection for a moment. A short break isn't worth a word.
#[component]
fn Offline() -> Element {
    let app = use_app();
    let mut shown = use_signal(|| false);
    let mut since = use_signal(|| 0_u32);
    use_effect(move || {
        if (app.status)() == Status::Online {
            shown.set(false);
            since += 1;
        } else {
            let this = *since.peek();
            spawn(async move {
                purrlor_core::sleep(std::time::Duration::from_secs(3)).await;
                if *since.peek() == this {
                    shown.set(true);
                }
            });
        }
    });
    rsx! {
        if shown() {
            p { class: "offline", role: "status", "No connection. You can read and write: it is sent when you're back." }
        }
    }
}

/// Something was dragged to another place among its kind: a Space on the rail, or a channel or category in the list.
fn sorted(app: App, news: &serde_json::Value) {
    let id = |what: &str| news[what].as_str().and_then(|id| id.parse::<Id>().ok());
    let (Some(id), Some(to)) = (id("id"), id("to")) else { return };
    let (kind, place) = (news["kind"].as_str().unwrap_or_default(), news["place"].as_str().unwrap_or_default());
    let after = place == "after";
    if kind == "space" {
        let mut spaces: Vec<Id> = app.look(|store| store.spaces()).into_iter().map(|space| space.id).filter(|space| *space != id).collect();
        let Some(at) = spaces.iter().position(|space| *space == to) else { return };
        spaces.insert(at + usize::from(after), id);
        return app.act(Action::SpacesOrder { spaces });
    }
    let (At::Space(space, _) | At::Feed(Feed::Space(space)) | At::Events(space) | At::News(space) | At::Reports(Some(space))) = *app.at.peek() else { return };
    let all: Vec<_> = app.channels(space).into_iter().map(|badge| badge.channel).filter(|channel| channel.id != id).collect();
    let Some(there) = all.iter().find(|channel| channel.id == to) else { return };
    // Those it will be among, as they are shown.
    let parent = if place == "in" { Some(to) } else { there.parent };
    let near: Vec<Id> = all.iter().filter(|channel| channel.parent == parent && (channel.kind == Kind::Category) == (kind == "category")).map(|channel| channel.id).collect();
    let after = match near.iter().position(|channel| *channel == to) {
        Some(at) if after => Some(near[at]),
        Some(at) => at.checked_sub(1).map(|at| near[at]),
        // Into a category: last in it.
        None => near.last().copied(),
    };
    spawn(async move { app.settle(Action::ChannelMove { space, channel: id, parent, after }).await; });
}

#[component]
fn Rail() -> Element {
    let app = use_app();
    let social = social::use_social();
    let spaces = use_memo(move || app.look(|store| store.spaces()));
    let unread = use_memo(move || app.look(|store| store.unread()));
    let me = use_memo(move || app.account().map(|account| account.name).unwrap_or_default());
    let blocked = people::use_blocked();
    let dms = use_memo(move || app.look(|store| store.dms()).into_iter().map(|(space, _)| space.id).collect::<Vec<_>>());
    // What is written by somebody blocked isn't counted.
    let shut = use_memo(move || app.look(|store| store.dms()).into_iter().filter(|(space, _)| crate::dms::shut(space, &blocked.read())).map(|(space, _)| space.id).collect::<Vec<_>>());
    let here = match (app.at)() {
        At::Space(space, _) | At::Feed(Feed::Space(space)) => Some(space),
        _ => None,
    };
    // A video's page is WATCH's, wherever they came from.
    let video = use_memo(move || matches!((app.at)(), At::Post(id) if social.thread.read().as_ref().is_some_and(|thread| thread.post.id == id && thread.post.video.is_some())));
    let in_watch = video() || matches!((app.at)(), At::Watch(_) | At::Live(_));
    let in_feed = !video() && matches!((app.at)(), At::Feed(Feed::Home | Feed::Everyone) | At::Found(_) | At::Post(_) | At::Person(_));
    let unseen = use_memo(move || {
        app.changed();
        app.now().map_or(0, |client| client.unseen())
    });
    let in_dms = matches!((app.at)(), At::Dms | At::Old(_)) || here.is_some_and(|here| dms.read().contains(&here));
    let written: i64 = dms.read().iter().filter(|dm| !shut.read().contains(dm)).filter_map(|dm| unread.read().get(dm).map(|(unread, _)| *unread)).sum();
    // To the one they had open last, or on a phone to the list.
    let to_dms = move |_| {
        let last = app.note("last dm").and_then(|id| id.parse::<Id>().ok()).filter(|last| !*app.narrow.peek() && dms.peek().contains(last));
        app.go(last.and_then(|last| app.last_in(last).map(|channel| At::Space(last, Some(channel)))).unwrap_or(At::Dms));
    };
    rsx! {
        nav { class: "rail", "aria-label": "Spaces",
            div { class: "spaces",
                button { class: "space dms", title: "Home", "aria-label": "Home", "aria-current": if (app.at)() == At::Home { "true" }, onclick: move |_| app.go(At::Home), Icon { name: "home" } }
                button { class: "space dms", title: "Feed", "aria-label": "Feed", "aria-current": if in_feed { "true" }, onclick: move |_| app.go(At::Feed(Feed::Home)),
                    Icon { name: "feed" }
                }
                button { class: "space dms", title: "WATCH", "aria-label": "WATCH", "aria-current": if in_watch { "true" }, onclick: move |_| app.go(At::Watch(Watching::Latest)),
                    Icon { name: "watch" }
                }
                button { class: "space dms", title: "Direct messages", "aria-label": if written > 0 { "Direct messages, {written} unread" } else { "Direct messages" }, "aria-current": if in_dms { "true" }, "data-unread": if written > 0 { "true" }, onclick: to_dms,
                    Icon { name: "chat" }
                    if written > 0 {
                        b { class: "count", "aria-hidden": "true", if written > 99 { "99+" } else { "{written}" } }
                    }
                }
                button { class: "space dms", title: "Notifications", "aria-label": if unseen() > 0 { "Notifications, {unseen} new" } else { "Notifications" }, "aria-current": if (app.at)() == At::Activity { "true" }, "data-unread": if unseen() > 0 { "true" },
                    onclick: move |_| app.go(At::Activity),
                    Icon { name: "bell" }
                    if unseen() > 0 {
                        b { class: "count", "aria-hidden": "true", if unseen() > 99 { "99+" } else { "{unseen}" } }
                    }
                }
                for (space, unread, mentions) in spaces().into_iter().map(|space| { let (unread, mentions) = unread.read().get(&space.id).copied().unwrap_or_default(); (space, unread, mentions) }) {
                    button {
                        key: "{space.id}",
                        class: "space",
                        "data-drag": "space",
                        "data-id": "{space.id}",
                        title: "{space.name}",
                        "aria-label": if mentions > 0 { "{space.name}, {mentions} mentions" } else if unread > 0 { "{space.name}, unread messages" } else { "{space.name}" },
                        "aria-current": if here == Some(space.id) { "true" },
                        "data-unread": if unread > 0 { "true" },
                        style: "--hue:{words::hue(&space.id.to_string())}",
                        onclick: move |_| app.go_to(space.id),
                        social::Emblem { space: space.clone(), own: false }
                        if mentions > 0 {
                            b { class: "count", "aria-hidden": "true", if mentions > 99 { "99+" } else { "{mentions}" } }
                        }
                    }
                }
                button { class: "space add", title: "Make or join a Space", "aria-label": "Make or join a Space", onclick: move |_| app.show(Open::NewSpace), Icon { name: "plus" } }
            }
            if !(app.narrow)() {
                crate::look::RailClock {}
            }
            SelfMenu { name: me() }
        }
    }
}

#[component]
fn Channels(space: Id, open: Option<Id>, #[props(default)] posts: bool) -> Element {
    let app = use_app();
    let new_posts = use_memo(move || app.look(|store| store.posts_at(space)));
    let place = use_memo(move || app.place(space));
    let channels = use_memo(move || app.channels(space));
    let mut folded = use_signal(|| app.note(&format!("folded {space}")).unwrap_or_default().split(' ').filter_map(|id| id.parse::<Id>().ok()).collect::<Vec<_>>());
    let mut fold = move |category: Id| {
        let mut now = folded.write();
        match now.iter().position(|there| *there == category) {
            Some(at) => drop(now.remove(at)),
            None => now.push(category),
        }
        app.set_note(&format!("folded {space}"), &now.iter().map(Id::to_string).collect::<Vec<_>>().join(" "));
    };
    let Some(place) = place() else { return rsx! { nav { class: "channels" } } };
    let everyone = place.space.id;
    let manage = may(&place, Permission::ChannelManage, None);
    let review = may(&place, Permission::ReportReview, None);
    let reports = matches!((app.at)(), At::Reports(Some(of)) if of == space);
    let events = (app.at)() == At::Events(space);
    let news = (app.at)() == At::News(space);
    let fresh = place.space.news > new_posts().news;
    let shown = channels().into_iter().filter(|Badge { channel, counts, level, .. }| {
        // A folded category still shows what is unread in it.
        let in_folded = channel.parent.is_some_and(|parent| folded.read().contains(&parent));
        !in_folded || (counts.unread > 0 && *level != Level::Nothing) || open == Some(channel.id)
    });
    rsx! {
        nav { class: "channels", "aria-label": "Channels",
            header {
                button { class: "title", onclick: move |_| app.show(Open::Space(space)), title: "About this Space",
                    h2 { "{place.space.name}" }
                    if let Some(server) = &place.space.server { small { "{server}" } } Icon { name: "down" } }
            }
            div { class: "list",
                button { class: "find", r#type: "button", onclick: move |_| app.show(Open::Search(space, None)), Icon { name: "search" } "Search this Space" }
                div { class: "channel", "data-on": if posts { "true" }, "data-unread": if new_posts().last > new_posts().seen { "true" },
                    button { "aria-current": if posts { "page" }, "aria-label": if new_posts().last > new_posts().seen { "Posts, new ones" } else { "Posts" }, onclick: move |_| app.go(At::Feed(Feed::Space(space))),
                        Icon { name: "feed" }
                        span { "Posts" }
                        if new_posts().last > new_posts().seen {
                            b { class: "dot" }
                        }
                    }
                }
                if place.space.news > 0 || may(&place, Permission::NewsEdit, None) {
                    div { class: "channel", "data-on": if news { "true" }, "data-unread": if fresh { "true" },
                        button { "aria-current": if news { "page" }, "aria-label": if fresh { "News, not seen yet" } else { "News" }, onclick: move |_| app.go(At::News(space)), Icon { name: "news" } span { "News" }
                            if fresh { b { class: "dot" } }
                        }
                    }
                }
                div { class: "channel", "data-on": if events { "true" },
                    button { "aria-current": if events { "page" }, onclick: move |_| app.go(At::Events(space)), Icon { name: "calendar" } span { "Events" } }
                }
                if review {
                    div { class: "channel", "data-on": if reports { "true" },
                        button { "aria-current": if reports { "page" }, onclick: move |_| app.go(At::Reports(Some(space))), Icon { name: "flag" } span { "Reports" } }
                    }
                }
                for Badge { channel, counts, level, .. } in shown {
                    if channel.kind == Kind::Category {
                        div { key: "{channel.id}", class: "category", "data-drag": if manage { "category" }, "data-id": "{channel.id}",
                            button { "aria-expanded": if folded.read().contains(&channel.id) { "false" } else { "true" }, onclick: move |_| fold(channel.id), Icon { name: "down" } span { "{channel.name}" } }
                            if manage {
                                button { class: "plain", title: "New channel here", "aria-label": "New channel in {channel.name}", onclick: move |_| app.show(Open::NewChannel(space, Some(channel.id))), Icon { name: "plus" } }
                            }
                            if may(&place, Permission::ChannelManage, Some(&channel)) {
                                button { class: "plain", title: "Settings", "aria-label": "Settings of {channel.name}", onclick: move |_| app.show(Open::Channel(space, channel.id)), Icon { name: "gear" } }
                            }
                        }
                    } else {
                        div { key: "{channel.id}", class: "channel", "data-drag": if manage { "channel" }, "data-id": "{channel.id}", "data-on": if open == Some(channel.id) { "true" }, "data-unread": if counts.unread > 0 && level != Level::Nothing { "true" }, "data-quiet": if level == Level::Nothing { "true" },
                            button {
                                "aria-current": if open == Some(channel.id) { "page" },
                                onclick: move |_| app.go(At::Space(space, Some(channel.id))),
                                Icon { name: icon(&channel.kind, &channel.rules, everyone) }
                                span { "{channel.name}" }
                                if channel.nsfw {
                                    small { class: "nsfw", "NSFW" }
                                }
                                if level == Level::Nothing {
                                    small { class: "muted", title: "Nothing from here is notified", "aria-label": "Quiet", Icon { name: "bell-off" } }
                                } else if counts.mentions > 0 {
                                    b { class: "badge mentions", "aria-label": "{counts.mentions} mentions", "@{counts.mentions}" }
                                } else if counts.unread > 0 {
                                    b { class: "badge", "aria-label": "{counts.unread} unread", if counts.unread > 99 { "99+" } else { "{counts.unread}" } }
                                }
                            }
                            if may(&place, Permission::ChannelManage, Some(&channel)) {
                                button { class: "plain", title: "Settings", "aria-label": "Settings of {channel.name}", onclick: move |_| app.show(Open::Channel(space, channel.id)), Icon { name: "gear" } }
                            }
                            if channel.kind == Kind::Voice {
                                Inside { space, channel: channel.id }
                            }
                        }
                    }
                }
                if manage {
                    button { class: "link", onclick: move |_| app.show(Open::NewChannel(space, None)), Icon { name: "plus" } "New channel" }
                }
            }
            CallBar {}
        }
    }
}

/// A channel not everyone can see has a lock.
pub fn icon(kind: &Kind, rules: &[Rule], everyone: Id) -> &'static str {
    match kind {
        _ if rules.iter().any(|rule| rule.role == everyone && rule.deny.has(Permission::ChannelSee)) => "lock",
        Kind::Voice => "volume",
        _ => "hash",
    }
}

#[component]
fn NewSpace() -> Element {
    let app = use_app();
    let (name, link) = (use_signal(String::new), use_signal(String::new));
    let make = move |event: FormEvent| async move {
        event.prevent_default();
        let (space, channel) = (Id::new(), Id::new());
        if app.settle(Action::SpaceCreate { space, name: name().trim().into() }).await {
            // Somewhere to talk from the start.
            app.settle(Action::ChannelCreate { space, channel, name: "general".into(), kind: Kind::Text, parent: None, rules: vec![] }).await;
            app.go_when_there(space, Some(channel)).await;
            // Last, since what a window does ends with it.
            app.close();
        }
    };
    let join = move |event: FormEvent| {
        event.prevent_default();
        match invite_in(&link(), &host::origin()) {
            Some((invite, server)) => {
                app.close();
                app.go(At::Invite(invite, server));
            }
            None => app.say_bad("That isn't an invite link."),
        }
    };
    rsx! {
        Dialog { title: "Make or join a Space", onclose: move |()| app.close(),
            div { class: "body",
                form { onsubmit: make,
                    Field { label: "Name of a new Space", value: name, most: 100, focus: true }
                    button { class: "main", disabled: name().trim().is_empty(), "Make it" }
                }
                hr {}
                form { onsubmit: join,
                    Field { label: "Or an invite link", value: link, placeholder: "https://…/invite/…" }
                    button { class: "wide", disabled: link().trim().is_empty(), "Look at the invite" }
                }
            }
        }
    }
}

#[component]
fn Invited(invite: Id, server: Option<String>) -> Element {
    let app = use_app();
    let mut busy = use_signal(|| false);
    let to = use_hook(|| CopyValue::new(server.clone()));
    let found = use_resource(move || async move {
        // Again once there is a connection.
        if (app.status)() != Status::Online {
            return None;
        }
        Some(app.now()?.get(Query::Invite { invite, server: to.cloned() }).await)
    });
    let leave = move |()| app.move_to(At::Home);
    let (title, body) = match found().flatten() {
        None => ("An invite".to_owned(), rsx! { p { "Looking it up…" } }),
        Some(Ok(Answer::Invite { space, members })) => {
            let there = app.look(|store| store.spaces()).iter().any(|there| there.id == space.id);
            let id = space.id;
            let join = move |_| async move {
                busy.set(true);
                if there || app.settle(Action::SpaceJoin { space: id, invite: Some(invite), server: to.cloned() }).await {
                    app.go_when_there(id, None).await;
                }
                busy.set(false);
            };
            (format!("Join {}?", space.name), rsx! {
                if space.icon.is_some() {
                    social::Emblem { space: space.clone() }
                }
                if !space.description.is_empty() {
                    p { "{space.description}" }
                }
                p { class: "quiet",
                    if members == 1 { "1 member" } else { "{members} members" }
                    if let Some(server) = &space.server { ", on {server}" }
                }
                button { class: "main", disabled: busy(), "data-focus": "true", onclick: join, if there { "Open it" } else { "Join" } }
            })
        }
        Some(Err(purrlor_core::protocol::Code::HomeOffline)) => {
            let there = to.cloned().unwrap_or_else(|| "That server".into());
            ("Not from here".to_owned(), rsx! { p { "{there} can't be reached, or the people who run your server haven't connected the two." } button { class: "wide", onclick: move |_| leave(()), "Close" } })
        }
        Some(_) => ("This invite is over".to_owned(), rsx! { p { "It ran out, was used up or was withdrawn. Ask for a new one." } button { class: "wide", onclick: move |_| leave(()), "Close" } }),
    };
    rsx! { Dialog { key: "{title}", title, onclose: leave, div { class: "body", {body} } } }
}

#[component]
fn NewChannel(space: Id, parent: Option<Id>) -> Element {
    let app = use_app();
    let place = use_memo(move || app.place(space));
    let mut parent = use_signal(|| parent);
    let mut kind = use_signal(|| "text");
    let category = use_memo(move || kind() == "category");
    let voice = app.now().is_some_and(|client| client.voice());
    let kinds = [("text", "Text"), ("voice", "Voice: talk, cameras and screens"), ("category", "Category: a heading that channels go under")];
    let kinds: Vec<_> = kinds.into_iter().filter(|(kind, _)| voice || *kind != "voice").collect();
    let picked = kinds.clone();
    let name = use_signal(String::new);
    let mut private = use_signal(|| false);
    let mut allowed = use_signal(Vec::<Id>::new);
    let categories: Vec<_> = app.channels(space).into_iter().map(|badge| badge.channel).filter(|channel| channel.kind == Kind::Category).collect();
    let Some(there) = place() else { return rsx! {} };
    let roles: Vec<_> = there.roles.iter().rev().filter(|role| role.id != space && role.position < there.standing().rank()).cloned().collect();
    let mine = there.me.roles.clone();
    let owner = there.space.owner == there.me.account || may(&there, Permission::Admin, None);

    let make = move |event: FormEvent| {
        let (categories, mine) = (app.channels(space), mine.clone());
        async move {
            event.prevent_default();
            let channel = Id::new();
            // What the category says goes for a new channel in it, unless it is set here.
            let mut rules = parent().and_then(|parent| categories.iter().find(|badge| badge.channel.id == parent)).map(|badge| badge.channel.rules.clone()).unwrap_or_default();
            if private() {
                rules = vec![Rule { role: space, allow: [].into(), deny: [Permission::ChannelSee].into() }];
                let mut allowed = allowed();
                // Nobody can shut themselves out.
                if !owner && !allowed.iter().any(|role| mine.contains(role)) {
                    allowed.extend(mine.first());
                }
                rules.extend(allowed.into_iter().map(|role| Rule { role, allow: [Permission::ChannelSee].into(), deny: [].into() }));
            }
            let kind = match kind() { "voice" => Kind::Voice, "category" => Kind::Category, _ => Kind::Text };
            let action = Action::ChannelCreate { space, channel, name: name().trim().into(), kind, parent: parent().filter(|_| !category()), rules };
            if app.settle(action).await {
                if !category() {
                    app.go_when_there(space, Some(channel)).await;
                }
                app.close();
            }
        }
    };
    rsx! {
        Dialog { title: if category() { "New category" } else { "New channel" }, onclose: move |()| app.close(),
            form { class: "body", onsubmit: make,
                Field { label: "Name", value: name, most: 100, focus: true }
                Pick { label: "Kind", at: kind(), options: kinds.iter().map(|(kind, name)| ((*kind).to_owned(), (*name).to_owned())).collect::<Vec<_>>(), onpick: move |to: String| kind.set(picked.iter().find(|(kind, _)| *kind == to).map_or("text", |(kind, _)| kind)) }
                if !category() && !categories.is_empty() {
                    Under { categories, parent: parent(), onpick: move |to| parent.set(to) }
                }
                Switch { label: "Private", hint: "Only administrators and the roles you pick can see it.", on: private(), onchange: move |on| private.set(on) }
                if private() {
                    fieldset { class: "picks",
                        legend { "Who can see it" }
                        for role in roles.clone() {
                            Switch { key: "{role.id}", label: "{role.name}", on: allowed.read().contains(&role.id), onchange: move |on| {
                                let mut allowed = allowed.write();
                                allowed.retain(|there| *there != role.id);
                                if on {
                                    allowed.push(role.id);
                                }
                            } }
                        }
                        if roles.is_empty() {
                            p { class: "quiet", "There are no roles yet. Make them in the Space's settings, and let them in afterwards." }
                        }
                    }
                }
                button { class: "main", disabled: name().trim().is_empty(), "Make it" }
            }
        }
    }
}

/// Which category a channel is under.
#[component]
pub fn Under(categories: Vec<Channel>, parent: Option<Id>, onpick: EventHandler<Option<Id>>) -> Element {
    let mut options = vec![(String::new(), "No category".to_owned())];
    options.extend(categories.into_iter().map(|channel| (channel.id.to_string(), channel.name)));
    rsx! { Pick { label: "Under", at: parent.map(|id| id.to_string()).unwrap_or_default(), options, onpick: move |to: String| onpick.call(to.parse().ok()) } }
}

#[component]
fn Asked(ask: Ask) -> Element {
    let app = use_app();
    let posts = social::use_social();
    let mut busy = use_signal(|| false);
    let action = ask.action.clone();
    let yes = move |_| {
        let action = action.clone();
        async move {
            busy.set(true);
            // What is done to a post shows at once, and on the post if it can't be done.
            if social::about(&action).is_some() {
                posts.act(app, action);
                app.close();
            } else if app.settle(action).await {
                app.close();
            }
            busy.set(false);
        }
    };
    rsx! {
        Dialog { title: ask.title.clone(), onclose: move |()| app.close(),
            div { class: "body",
                p { "{ask.text}" }
                div { class: "row",
                    button { class: "wide", "data-focus": "true", onclick: move |_| app.close(), "Cancel" }
                    button { class: "main danger", disabled: busy(), onclick: yes, "{ask.yes}" }
                }
            }
        }
    }
}

/// When something happened, for lists.
pub fn when(at: i64) -> String {
    words::moment(at, now())
}

/// Their own picture in the corner, and the menu it opens. The browser shows and closes it: a press anywhere else or Escape do.
#[component]
fn SelfMenu(name: String) -> Element {
    let app = use_app();
    let look = move |theme: &'static str| {
        app.set_note("theme", theme);
        page::call("look", &[json!(theme), json!(app.note("accent").unwrap_or_default())]);
    };
    // Asked each time it is opened: who runs the server can change.
    let covers = nsfw::use_covers();
    let admin = covers.admin;
    let opened = move |_| covers.ask_admin();
    let beside = use_beside();
    let profile = At::Person(social::handle(&name, &social::home(app)));
    rsx! {
        button { class: "self", title: "You and your settings", "aria-label": "You and your settings", "popovertarget": "self-menu", onclick: opened, around::Mine { name: name.clone() } }
        div { id: "self-menu", class: "self-menu", popover: "auto", role: "group", "aria-label": "You",
            div { class: "who", Avatar { name: name.clone() } span { "{social::handle(&name, &social::home(app))}" } }
            button { "popovertarget": "self-menu", "popovertargetaction": "hide", onclick: move |_| app.go(profile.clone()), Icon { name: "people" } "Your profile" }
            around::Choices {}
            // One of the two shows, by how it is now (`app.css`).
            button { class: "to-light", "popovertarget": "self-menu", "popovertargetaction": "hide", onclick: move |_| look("light"), Icon { name: "sun" } "Light look" }
            button { class: "to-dark", "popovertarget": "self-menu", "popovertargetaction": "hide", onclick: move |_| look("dark"), Icon { name: "moon" } "Dark look" }
            button { "popovertarget": "self-menu", "popovertargetaction": "hide", onclick: move |_| app.show(Open::Saved), Icon { name: "bookmark" } "Saved messages" }
            button { "popovertarget": "self-menu", "popovertargetaction": "hide", onclick: move |_| app.show(Open::Reminders), Icon { name: "clock" } "Reminders" }
            button { "popovertarget": "self-menu", "popovertargetaction": "hide", onclick: move |_| app.show(Open::Me), Icon { name: "gear" } "Settings" }
            if beside() {
                a { href: OLD_APP, Icon { name: "back" } "The old Purrlor" }
            }
            if admin() {
                button { "popovertarget": "self-menu", "popovertargetaction": "hide", onclick: move |_| app.go(At::Manage(Part::Overview)), Icon { name: "key" } "Server admin" }
            }
        }
    }
}
