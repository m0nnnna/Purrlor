//! What others did with one's posts and comments, newest first.
use dioxus::prelude::*;
use purrlor_core::{Status, now, protocol::{Action, Activity, Answer, Code, Happened, Id, Query}, text::plain};
use serde_json::json;

use crate::{files, marks, page::use_page, social::{Face, To, called, handle, home, use_social}, state::{At, use_app}, words};

fn did(what: Happened, comment: bool) -> &'static str {
    match what {
        Happened::Follow => "followed you",
        Happened::Tagged => "tagged you in a picture",
        Happened::Open => "takes commissions again",
        Happened::Called => "mentioned you in",
        Happened::Answered => "answered you in",
        Happened::Invited => "invites you to",
        Happened::Word => "said a word you listen for in",
        Happened::Like if comment => "liked your comment",
        Happened::Like => "liked your post",
        Happened::Repost => "reposted your post",
        Happened::Comment => "commented on your post",
        Happened::Reply => "answered your comment",
        Happened::Thread => "answered in a thread you’re in",
        Happened::Mention => "mentioned you",
        Happened::Unknown => "did something",
    }
}

/// The newest page on top of what was there. As in a feed: if none of it was, the old ones go.
fn topped(old: Option<(Vec<Activity>, bool)>, new: Vec<Activity>, more: bool) -> (Vec<Activity>, bool) {
    let Some((old, old_more)) = old.filter(|(old, _)| new.iter().any(|one| old.iter().any(|there| there.id == one.id))) else { return (new, more) };
    let oldest = new.last().map_or(i64::MAX, |one| one.n);
    let rest: Vec<Activity> = old.into_iter().filter(|one| one.n < oldest).collect();
    let more = if rest.is_empty() { more } else { old_more };
    (new.into_iter().chain(rest).collect(), more)
}

#[component]
pub fn ActivityList() -> Element {
    let app = use_app();
    let social = use_social();
    let addresses = use_context::<files::Addresses>();
    let mut list = social.activity;
    let mut failed = use_signal(|| None::<Code>);
    let mut loading = use_signal(|| false);
    // What was new when it was opened stays marked while it is on the screen.
    let mut new = use_signal(Vec::<i64>::new);
    // Something came while the list was on its way.
    let mut again = use_hook(|| CopyValue::new(false));
    let load = use_callback(move |before: Option<i64>| {
        if *loading.peek() {
            again.set(true);
            return;
        }
        loading.set(true);
        spawn(async move {
            let mut before = before;
            loop {
                let answer = match app.now() {
                    Some(client) => client.get(Query::Activity { before }).await,
                    None => Err(Code::HomeOffline),
                };
                match answer {
                    Ok(Answer::Activity { activity, more, files }) => {
                        addresses.take(files);
                        let unseen: Vec<i64> = activity.iter().filter(|one| !one.seen).map(|one| one.n).collect();
                        new.write().extend(unseen);
                        match (before, &mut *list.write()) {
                            (Some(_), Some((had, rest))) => {
                                had.extend(activity);
                                *rest = more;
                            }
                            (_, all) => *all = Some(topped(all.take(), activity, more)),
                        }
                        failed.set(None);
                    }
                    Ok(_) => failed.set(Some(Code::Unknown)),
                    Err(code) => failed.set(Some(code)),
                }
                if !again.replace(false) {
                    break;
                }
                before = None;
            }
            loading.set(false);
        });
    });
    let unseen = use_memo(move || {
        app.changed();
        app.now().map_or(0, |client| client.unseen())
    });
    // Each time it is opened, the connection comes back, or something new is there.
    use_effect(move || {
        unseen.read();
        if (app.status)() == Status::Online {
            load.call(None);
        }
    });
    // Looked at.
    use_effect(move || {
        let newest = list.read().as_ref().and_then(|(all, _)| all.first().filter(|one| !one.seen).map(|one| one.n));
        if let Some(n) = newest && (app.looking)() {
            app.act(Action::ActivitySeen { n });
        }
    });

    // Held still while something new comes on top, as a feed is. All of it is drawn.
    let id = use_hook(|| format!("activity-{}", Id::new()));
    use_page("feed", json!({ "id": id, "top": 0, "post": null }).to_string(), |_| {});

    let online = (app.status)() == Status::Online;
    let all = list();
    rsx! {
        div { id: "{id}", class: "feed", tabindex: "0", role: "region", "aria-label": "Notifications",
            div { class: "column",
                if let Some((all, more)) = all {
                    if all.is_empty() {
                        p { class: "nothing quiet", "Likes, reposts, comments, mentions, answers and new followers show here." }
                    }
                    ul { class: "activity",
                        for one in all.iter().cloned() {
                            Row { key: "{one.id}", new: new.read().contains(&one.n), one }
                        }
                    }
                    div { class: "end",
                        if let Some(code) = failed() {
                            p { class: "wrong", "{words::why(code)}" }
                            button { class: "wide", r#type: "button", onclick: move |_| load.call(None), "Try again" }
                        } else if more {
                            button { class: "wide", r#type: "button", disabled: loading() || !online, onclick: move |_| load.call(all.last().map(|one| one.n)), "Show older" }
                        }
                    }
                } else {
                    div { class: "end",
                        if let Some(code) = failed() {
                            p { class: "wrong", "{words::why(code)}" }
                            button { class: "wide", r#type: "button", onclick: move |_| { failed.set(None); load.call(None); }, "Try again" }
                        } else if online {
                            p { class: "quiet", role: "status", "Loading…" }
                        } else {
                            p { class: "quiet", role: "status", "You're offline. This isn't kept on this device, so it shows once you're back." }
                        }
                    }
                }
            }
        }
    }
}

/// One of them, in the list or along the bottom.
#[component]
pub fn Row(one: Activity, new: bool, #[props(default)] small: bool) -> Element {
    let app = use_app();
    let words = plain(&one.text);
    // A message in a channel, or else something about a post or a person.
    let said = one.space.zip(one.channel).zip(one.about);
    let (at, place) = match (said, one.what) {
        (Some(((space, channel), _)), _) => {
            let name = app.channels(space).into_iter().find(|badge| badge.channel.id == channel).map(|badge| format!(" #{}", badge.channel.name));
            (At::Space(space, Some(channel)), name.unwrap_or_else(|| " a channel".into()))
        }
        (None, Happened::Invited) => (At::Person(handle(&one.by.name, &home(app))), format!(" {words}")),
        (None, Happened::Follow | Happened::Open) => (At::Person(handle(&one.by.name, &home(app))), String::new()),
        (None, _) => (At::Post(one.post), String::new()),
    };
    rsx! {
        li { class: "slot", "data-post": "{one.id}", "data-new": if new { "true" },
            To { at, class: "happened",
                onclick: move |()| if let Some(((space, channel), message)) = said { marks::find(app, space, channel, message) },
                Face { person: one.by.clone(), small }
                span {
                    b { {called(&one.by)} }
                    if !small { " @{handle(&one.by.name, &home(app))}" }
                    " {did(one.what, one.about.is_some())}{place}"
                    if !words.is_empty() && one.what != Happened::Invited {
                        small { "{words}" }
                    }
                    time { "{words::moment(one.at, now())}" }
                }
                if new {
                    span { class: "dot", role: "img", "aria-label": "New" }
                }
            }
            if let (Happened::Invited, Some(space), Some(invite), false) = (one.what, one.space, one.about, small) {
                Invited { space, invite, server: one.server.clone() }
            }
        }
    }
}

/// What someone who is invited to a Space can say to that.
#[component]
fn Invited(space: Id, invite: Id, server: Option<String>) -> Element {
    let app = use_app();
    let mut list = use_social().activity;
    let mut busy = use_signal(|| false);
    let answer = use_callback(move |joins: bool| {
        let server = server.clone();
        spawn(async move {
            busy.set(true);
            let there = app.look(|store| store.spaces()).iter().any(|one| one.id == space);
            let joined = joins && (there || app.settle(Action::SpaceJoin { space, invite: Some(invite), server }).await);
            if (joined || !joins) && app.settle(Action::InviteDrop { invite }).await && let Some((all, _)) = &mut *list.write() {
                all.retain(|one| one.about != Some(invite));
            }
            if joined {
                app.go_when_there(space, None).await;
            }
            busy.set(false);
        });
    });
    rsx! {
        div { class: "row answer",
            button { class: "main", r#type: "button", disabled: busy(), onclick: move |_| answer.call(true), "Accept" }
            button { class: "wide", r#type: "button", disabled: busy(), onclick: move |_| answer.call(false), "Decline" }
        }
    }
}
