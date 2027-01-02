//! The home page: what is going on now, and where one could go. A part with nothing in it isn't there.
use std::rc::Rc;

use dioxus::prelude::*;
use purrlor_core::{Status, protocol::{Action, Answer, Code, Feed, Id, InCall, InSpace, Level, Post, Query, Space}};

use crate::{
    card::Card, dms, emotes::Emotes, feed::topped, files, live::{self, Refresh, StreamCard, use_lives}, old::OldThere, people::use_blocked, social::{Emblem, FollowSpace, Show, To, Which, use_social}, call::{CallBar, use_calls},
    state::{App, At, Open, use_app}, stories::Stories, ui::{Avatar, Icon}, words, write::emotes_of,
};

/// Posts of those one follows, waiting conversations and faces in a call that are shown at once.
const POSTS: usize = 6;
const WAITING: usize = 8;
const FACES: usize = 5;
const FOLLOWED: Which = (Feed::Home, Show::All);

/// A call that someone could join: where it is, and who is in it.
#[derive(Clone, PartialEq)]
struct Going {
    space: Id,
    of: String,
    channel: Id,
    name: String,
    people: Vec<InCall>,
}

fn going(app: App) -> Vec<Going> {
    app.look(|store| {
        let mut all = Vec::new();
        for space in store.spaces()? {
            let calls = store.calls(space.id)?;
            if calls.is_empty() {
                continue;
            }
            for badge in store.channels(space.id)? {
                let people: Vec<InCall> = calls.iter().filter(|person| person.channel == badge.channel.id).cloned().collect();
                if !people.is_empty() {
                    all.push(Going { space: space.id, of: space.name.clone(), channel: badge.channel.id, name: badge.channel.name, people });
                }
            }
        }
        Ok(all)
    })
}

/// Something that waits to be read.
#[derive(Clone, PartialEq)]
struct Unread {
    space: Id,
    channel: Id,
    name: String,
    /// The Space it is in, if it isn't a DM.
    of: Option<String>,
    count: i64,
}

impl Unread {
    fn icon(&self) -> &'static str {
        if self.of.is_some() { "hash" } else { "chat" }
    }
}

/// DMs with something unread, and channels where someone was mentioned.
fn unread(app: App, me: Id, blocked: &std::collections::BTreeSet<String>) -> Vec<Unread> {
    app.look(|store| {
        let mut all = Vec::new();
        for (space, badge) in store.dms()? {
            if badge.counts.unread > 0 && store.level(space.id)? != Some(Level::Nothing) && !dms::shut(&space, blocked) {
                all.push(Unread { space: space.id, channel: badge.channel.id, name: dms::title(app, &space, me), of: None, count: badge.counts.unread });
            }
        }
        for space in store.spaces()? {
            for badge in store.channels(space.id)?.into_iter().filter(|badge| badge.counts.mentions > 0) {
                all.push(Unread { space: space.id, channel: badge.channel.id, name: badge.channel.name, of: Some(space.name.clone()), count: badge.counts.mentions });
            }
        }
        all.truncate(WAITING);
        Ok(all)
    })
}

fn install_hint() -> Element {
    #[cfg(target_family = "wasm")]
    return rsx! { crate::web_app::InstallHint {} };
    #[cfg(not(target_family = "wasm"))]
    rsx! {}
}

#[component]
pub fn Home() -> Element {
    let app = use_app();
    let social = use_social();
    let addresses = use_context::<files::Addresses>();
    let lives = use_lives();
    let emotes = use_memo(move || emotes_of(app, None));
    use_context_provider(|| Emotes(emotes));
    let blocked = use_blocked();
    let online = use_memo(move || (app.status)() == Status::Online);
    let spaces = use_memo(move || app.look(|store| store.spaces()).len());
    let calls = use_memo(move || if online() { going(app) } else { vec![] });
    let waiting = use_memo(move || app.account().map(|me| unread(app, me.id, &blocked.read())).unwrap_or_default());
    let streams = use_memo(move || live::on(app));
    let on_air = use_memo(move || lives.latest().map(|lists| (lists.at, lists.live.iter().filter(|stream| stream.now.live).cloned().collect::<Vec<_>>())).unwrap_or_default());

    // The newest page of the feed of those one follows, asked for when this opens and when the connection is back.
    let mut asked = use_signal(|| false);
    let missing = use_memo(move || social.kept(FOLLOWED).is_none() || social.is_stale(FOLLOWED));
    use_effect(move || {
        if !online() {
            return asked.set(false);
        }
        if *asked.peek() && !missing() {
            return;
        }
        asked.set(true);
        spawn(async move {
            let Some(client) = app.now() else { return };
            if let Ok(Answer::Feed { posts, more, at, files }) = client.get(Query::Feed { feed: Feed::Home, before: None, files: false, videos: false, mine: false }).await {
                addresses.take(files);
                social.keep(FOLLOWED, topped(social.old(FOLLOWED), posts.into_iter().map(Rc::new).collect(), more, at));
            }
        });
    });
    let posts = use_memo(move || social.kept(FOLLOWED).map(|kept| kept.posts.iter().take(POSTS).cloned().collect::<Vec<Rc<Post>>>()).unwrap_or_default());
    // Once, when what there is has come from the server.
    let mut greeted = use_signal(|| false);
    use_effect(move || {
        if online() && !*greeted.peek() {
            greeted.set(true);
            if app.look(|store| store.spaces()).is_empty() {
                spawn(crate::welcome::greet(app));
            }
        }
    });
    let quiet = calls.read().is_empty() && waiting.read().is_empty() && posts.read().is_empty() && on_air.read().1.is_empty();

    rsx! {
        main { class: "social home", "aria-label": "Home",
            CallBar {}
            header { h2 { "Home" } }
            if streams() {
                Refresh {}
            }
            div { class: "feed", tabindex: "0", role: "region", "aria-label": "What's happening",
                div { class: "column",
                    Stories { home: true }
                    {install_hint()}
                    OldThere {}
                    if spaces() == 0 {
                        section { class: "newcomer",
                            h3 { "Welcome to Purrlor" }
                            p { "Spaces are where people talk: each has its own channels, voice rooms and posts. Join one below, open an invite link, or make your own." }
                            div { class: "row",
                                button { class: "main", r#type: "button", onclick: move |_| app.show(Open::NewSpace), "Make or join a Space" }
                                button { class: "wide", r#type: "button", onclick: move |_| app.show(Open::NewDm), "Write to someone" }
                                button { class: "link", r#type: "button", onclick: move |_| app.show(Open::Welcome), "Show me around" }
                            }
                        }
                    }
                    if !calls.read().is_empty() || !on_air.read().1.is_empty() {
                        section { "aria-label": "Live now",
                            h3 { "Live now" }
                            div { class: "grid",
                                for stream in on_air().1 {
                                    StreamCard { key: "{stream.id}", since: on_air.read().0, stream }
                                }
                            }
                            div { class: "home-tiles",
                                for call in calls() {
                                    CallCard { key: "{call.channel}", call }
                                }
                            }
                        }
                    }
                    if !waiting.read().is_empty() {
                        section { "aria-label": "Unread messages",
                            h3 { "Unread messages" }
                            div { class: "home-tiles",
                                for one in waiting() {
                                    button { key: "{one.channel}", class: "tile-link", r#type: "button", onclick: move |_| app.go(At::Space(one.space, Some(one.channel))),
                                        Icon { name: one.icon() }
                                        span { b { "{one.name}" } if let Some(of) = &one.of { small { "{of}" } } }
                                        b { class: if one.of.is_some() { "badge mentions" } else { "badge" }, "aria-label": "{one.count} unread", if one.count > 99 { "99+" } else { "{one.count}" } }
                                    }
                                }
                            }
                        }
                    }
                    if !posts.read().is_empty() {
                        section { "aria-label": "From people you follow",
                            div { class: "row", h3 { "From people you follow" } To { at: At::Feed(Feed::Home), class: "link", "See all" } }
                            for post in posts() {
                                Card { key: "{post.id}", post }
                            }
                        }
                    }
                    if quiet && spaces() > 0 {
                        p { class: "nothing quiet", "All quiet for now. Who is in a call, what is new from people you follow and what waits to be read shows here." }
                    }
                    Explore { online }
                }
            }
        }
    }
}

#[component]
fn CallCard(call: Going) -> Element {
    let app = use_app();
    let count = call.people.len();
    let people = if count == 1 { "1 person".to_owned() } else { format!("{count} people") };
    let screen = call.people.iter().any(|person| person.screen);
    let calls = use_calls();
    let there = move || {
        app.go(At::Space(call.space, Some(call.channel)));
        calls.join(call.space, call.channel);
    };
    rsx! {
        button { class: "tile-link", r#type: "button", title: "Join the call", "aria-label": "Join {call.name} in {call.of}, {people} in the call", onclick: move |_| there(),
            Icon { name: "volume" }
            span { b { "{call.name}" } small { "{call.of}" } }
            if screen {
                small { class: "shares", Icon { name: "screen" } "Screen shared" }
            }
            span { class: "callers",
                for person in call.people.iter().take(FACES) {
                    Avatar { key: "{person.account}", name: person.name.clone(), small: true }
                }
                if count > FACES {
                    small { "+{count - FACES}" }
                }
            }
        }
    }
}

/// Spaces that anyone may join, and this person hasn't.
#[component]
pub fn Explore(online: Memo<bool>) -> Element {
    let app = use_app();
    let mut words = use_signal(String::new);
    let mut found = use_signal(|| None::<Result<(Vec<(Space, i64)>, bool), Code>>);
    let mut busy = use_signal(|| None::<Id>);
    // Joining or leaving one changes what there is.
    let mine = use_memo(move || app.look(|store| store.spaces()).into_iter().map(|space| space.id).collect::<Vec<_>>());
    use_effect(move || {
        let text = words();
        let _ = mine.read();
        if !online() {
            return;
        }
        spawn(async move {
            let Some(client) = app.now() else { return };
            let here = client.get(Query::Spaces { text: text.clone(), elsewhere: false }).await;
            if *words.peek() != text {
                return;
            }
            found.set(Some(match &here {
                Ok(Answer::Spaces { spaces, more }) => Ok((spaces.clone(), *more)),
                Ok(_) => Err(Code::Unknown),
                Err(code) => Err(*code),
            }));
            // Other servers take longer to answer, and what they have goes after it.
            let answer = match (here, client.get(Query::Spaces { text: text.clone(), elsewhere: true }).await) {
                (Ok(Answer::Spaces { mut spaces, more }), Ok(Answer::Spaces { spaces: others, more: further })) => {
                    let known: Vec<Id> = spaces.iter().map(|(space, _)| space.id).collect();
                    spaces.extend(others.into_iter().filter(|(space, _)| !known.contains(&space.id)));
                    Ok(Answer::Spaces { spaces, more: more || further })
                }
                _ => return,
            };
            // Other words may have been asked for meanwhile.
            if *words.peek() == text {
                found.set(Some(match answer {
                    Ok(Answer::Spaces { spaces, more }) => Ok((spaces, more)),
                    Ok(_) => Err(Code::Unknown),
                    Err(code) => Err(code),
                }));
            }
        });
    });
    let join = move |space: Space| {
        spawn(async move {
            busy.set(Some(space.id));
            if app.settle(Action::SpaceJoin { space: space.id, invite: None, server: space.server }).await {
                app.go_when_there(space.id, None).await;
            }
            busy.set(None);
        });
    };
    let Some(answer) = found() else { return rsx! {} };
    let searched = !words.read().is_empty();
    rsx! {
        section { "aria-label": "Spaces to explore",
            div { class: "row", h3 { "Spaces to explore" }
                button { class: "link", r#type: "button", onclick: move |_| app.show(Open::NewSpace), "Make or join one" }
            }
            match answer {
                Err(code) => rsx! { p { class: "quiet", "{words::why(code)}" } },
                Ok((spaces, more)) => {
                    let spaces: Vec<_> = spaces.into_iter().filter(|(space, _)| !mine.read().contains(&space.id)).collect();
                    rsx! {
                        if more || searched {
                            input { r#type: "search", placeholder: "Find a Space", "aria-label": "Find a Space", maxlength: "100", oninput: move |event| words.set(event.value().trim().to_owned()) }
                        }
                        ul { class: "home-tiles",
                            for (space, people) in spaces.iter().cloned() {
                                li { key: "{space.id}", class: "to-join",
                                    Emblem { space: space.clone() }
                                    span {
                                        b { "{space.name}" }
                                        small { if people == 1 { "1 member" } else { "{people} members" } if let Some(server) = &space.server { ", on {server}" } }
                                        if !space.description.is_empty() {
                                            p { "{space.description}" }
                                        }
                                    }
                                    if space.open {
                                        FollowSpace { space: InSpace { id: space.id, name: space.name.clone() }, server: space.server.clone() }
                                    }
                                    button { class: "wide", r#type: "button", "aria-label": "Join {space.name}", disabled: busy().is_some(), onclick: { let space = space.clone(); move |_| join(space.clone()) }, if busy() == Some(space.id) { "Joining…" } else { "Join" } }
                                }
                            }
                        }
                        if spaces.is_empty() {
                            p { class: "quiet", if searched { "No Space has those words." } else { "None that you aren't in already. Whoever runs a Space can put it here with “Anyone may join” in its settings." } }
                        }
                    }
                }
            }
        }
    }
}
