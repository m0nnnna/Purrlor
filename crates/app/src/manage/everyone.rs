//! What is there for everyone, as an admin sees it: shared emotes, badges, and the bugs people found.
use super::*;
use crate::{emotes::Image, everyone::refresh};
use purrlor_core::protocol::{BADGE, Emote, Id, Used};

/// Asks again each time `again` changes.
pub(super) fn use_asked(path: impl Fn() -> String + 'static) -> (Resource<Result<Value, String>>, Signal<u32>) {
    let again = use_signal(|| 0_u32);
    let asked = use_resource(move || {
        again.read();
        let path = path();
        async move { get(&path).await }
    });
    (asked, again)
}

fn use_change(mut again: Signal<u32>) -> Callback<(&'static str, String, Value)> {
    let app = use_app();
    use_callback(move |(method, path, body): (&'static str, String, Value)| {
        spawn(async move {
            app.ask(method, &path, (!body.is_null()).then_some(body)).await;
            again += 1;
            refresh(app).await;
        });
    })
}

/// How an address names someone of this server.
fn short(name: &str) -> String {
    words::short(name).trim_start_matches('@').to_owned()
}

#[component]
pub fn Emotes() -> Element {
    let (all, again) = use_asked(|| "admin/emotes".into());
    let change = use_change(again);
    let Some(Ok(all)) = all() else { return waiting(&all()) };
    let (emotes, stopped) = (list(&all, "emotes"), list(&all, "stopped"));
    rsx! {
        section { "aria-label": "Shared emotes",
            h3 { "Shared emotes" }
            p { class: "quiet", "Anyone can use these everywhere. One that you hide is gone for everyone here, and its picture can't be shared again." }
            if emotes.is_empty() {
                p { class: "quiet", "Nobody shares any yet. People do that in their settings, under Emotes." }
            }
            ul { class: "things",
                for one in emotes {
                    {
                        let (name, by, id) = (text(&one, "name").to_owned(), text(&one, "by").to_owned(), text(&one, "id").to_owned());
                        let (hidden, own, may) = (on(&one, "hidden"), one["server"].is_null(), on(&one, "may_share"));
                        let emote = Emote { id: id.parse::<Id>().unwrap_or_default(), name: name.clone(), media: text(&one, "media").into(), used: Used::Emote };
                        let who = short(&by);
                        rsx! {
                            li { key: "{id}", "data-off": if hidden { "true" },
                                Image { emote }
                                div { ":{name}:" small { "{words::short(&by)}" if hidden { ", hidden" } } }
                                if own {
                                    button { class: "link", r#type: "button", "aria-label": if may { "Stop {who} from sharing" } else { "Let {who} share" }, onclick: move |_| change.call(("PUT", format!("admin/sharing/{who}"), json!({ "share": !may }))), if may { "No more from them" } else { "Let them share" } }
                                }
                                button { class: if hidden { "link" } else { "link danger" }, r#type: "button", "aria-label": if hidden { "Show {name}" } else { "Hide {name}" }, onclick: move |_| change.call(("PUT", format!("admin/emotes/{id}"), json!({ "hidden": !hidden }))), if hidden { "Show" } else { "Hide" } }
                            }
                        }
                    }
                }
            }
        }
        if !stopped.is_empty() {
            section { "aria-label": "Who may not share",
                h3 { "Who may not share" }
                ul { class: "things",
                    for who in stopped.iter().filter_map(Value::as_str).map(str::to_owned) {
                        li { key: "{who}", div { "{who}" } button { class: "link", r#type: "button", "aria-label": "Let {who} share again", onclick: move |_| change.call(("PUT", format!("admin/sharing/{who}"), json!({ "share": true }))), "Let them share again" } }
                    }
                }
            }
        }
    }
}

#[component]
pub fn Badges() -> Element {
    let app = use_app();
    let (all, mut again) = use_asked(|| "admin/badges".into());
    let change = use_change(again);
    let mut sure = use_signal(|| None::<Sure>);
    let (mut letters, mut color) = (use_signal(String::new), use_signal(|| "#a46cff".to_owned()));
    let make = move |event: FormEvent| async move {
        event.prevent_default();
        if app.ask("POST", "admin/badges", Some(json!({ "text": letters.peek().trim(), "color": *color.peek() }))).await.is_some() {
            letters.set(String::new());
            again += 1;
        }
    };
    let Some(Ok(all)) = all() else { return waiting(&all()) };
    rsx! {
        section { "aria-label": "Badges",
            h3 { "Badges" }
            p { class: "quiet", "A badge is a small coloured sign behind someone's name, which only admins can give. One person can have five." }
            ul { class: "things",
                for badge in list(&all, "badges") {
                    Given { key: "{text(&badge, \"id\")}", badge: badge.clone(), change, onask: move |ask| sure.set(Some(ask)) }
                }
            }
            form { onsubmit: make,
                Field { label: "New badge", value: letters, most: BADGE as i64, hint: "Up to {BADGE} letters or digits, or ! ? * + $ # &." }
                label { class: "color", input { r#type: "color", value: "{color}", oninput: move |event| color.set(event.value().to_lowercase()) } "Colour" }
                button { class: "wide", disabled: letters.read().trim().is_empty(), "Make the badge" }
            }
        }
        Certain { sure, ondone: move |_| { again += 1; spawn(async move { refresh(app).await; }); } }
    }
}

#[component]
fn Given(badge: Value, change: Callback<(&'static str, String, Value)>, onask: EventHandler<Sure>) -> Element {
    let (id, letters, color) = (text(&badge, "id").to_owned(), text(&badge, "text").to_owned(), text(&badge, "color").to_owned());
    let mut name = use_signal(String::new);
    let give = {
        let id = id.clone();
        move |event: FormEvent| {
            event.prevent_default();
            let who = name.peek().trim().trim_start_matches('@').to_lowercase();
            if !who.is_empty() {
                change.call(("PUT", format!("admin/badges/{id}/{who}"), json!({ "has": true })));
                name.set(String::new());
            }
        }
    };
    let drop = Sure { title: format!("Delete {letters}?"), about: "Everyone who has this badge loses it.", yes: "Delete", method: "DELETE", path: format!("admin/badges/{id}"), body: Value::Null, reason: None, danger: true };
    rsx! {
        li { class: "given", "aria-label": "{letters}",
            div {
                {crate::everyone::pill(&letters, &color)}
                div { class: "row",
                    for who in list(&badge, "people").iter().filter_map(Value::as_str).map(str::to_owned) {
                        button { key: "{who}", class: "chip", r#type: "button", title: "Take it back", "aria-label": "Take {letters} back from {who}", onclick: { let id = id.clone(); move |_| change.call(("PUT", format!("admin/badges/{id}/{who}"), json!({ "has": false }))) }, "{who} ×" }
                    }
                }
                form { class: "row", onsubmit: give,
                    Field { label: "Give it to", value: name, most: 32, placeholder: "username" }
                    button { class: "link", "Give" }
                }
            }
            button { class: "plain danger", r#type: "button", title: "Delete", "aria-label": "Delete {letters}", onclick: move |_| onask.call(drop.clone()), Icon { name: "trash" } }
        }
    }
}

#[component]
pub fn Bugs() -> Element {
    let app = use_app();
    let (mut open, mut project) = (use_signal(|| true), use_signal(String::new));
    let (mut all, mut more, mut projects, mut wrong) = (use_signal(Vec::<Value>::new), use_signal(|| false), use_signal(Vec::<String>::new), use_signal(|| None::<String>));
    let mut loaded = use_signal(|| false);
    let load = use_callback(move |before: Option<i64>| {
        let path = format!("admin/bugs?open={open}&project={project}{}", before.map(|before| format!("&before={before}")).unwrap_or_default());
        spawn(async move {
            match get(&path).await {
                Ok(answer) => {
                    let mut now = if before.is_some() { all.peek().clone() } else { vec![] };
                    now.extend(list(&answer, "bugs"));
                    all.set(now);
                    more.set(on(&answer, "more"));
                    projects.set(list(&answer, "projects").iter().filter_map(Value::as_str).map(str::to_owned).collect());
                    wrong.set(None);
                }
                Err(why) => wrong.set(Some(why)),
            }
            loaded.set(true);
        });
    });
    use_effect(move || {
        open.read();
        project.read();
        load.call(None);
    });
    let mut sure = use_signal(|| None::<Sure>);
    let reopen = move |id: String| async move {
        if app.ask("PUT", &format!("admin/bugs/{id}"), Some(json!({ "open": true }))).await.is_some() {
            load.call(None);
        }
    };
    let choices: Vec<(String, String)> = std::iter::once((String::new(), "Everything".to_owned())).chain(projects().into_iter().map(|name| (name.clone(), name))).collect();
    rsx! {
        section { "aria-label": "Bug reports",
            h3 { "Bug reports" }
            p { class: "quiet", "Someone who writes !bug in a channel tells only the admins. What can be reported on is under Features." }
            div { class: "row",
                Pick { label: "About", options: choices, at: project(), inline: true, onpick: move |to| project.set(to) }
                Switch { label: "Only open ones", on: open(), onchange: move |on| open.set(on) }
            }
            if let Some(why) = wrong() {
                p { class: "wrong", role: "alert", "{why}" }
            } else if loaded() && all.read().is_empty() {
                p { class: "quiet", if open() { "Nothing open." } else { "Nobody reported anything." } }
            }
            ul { class: "things bugs",
                for bug in all() {
                    {
                        let (id, done) = (text(&bug, "id").to_owned(), bug["done_at"].as_i64());
                        let place = [text(&bug, "space"), text(&bug, "app")].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(", ");
                        let reason = text(&bug, "reason").to_owned();
                        rsx! {
                            li { key: "{id}", "data-off": if done.is_some() { "true" },
                                div {
                                    small { b { {text(&bug, "project")} } " from {words::short(text(&bug, \"by\"))}, {when(bug[\"at\"].as_i64().unwrap_or(0))}" if !place.is_empty() { " ({place})" } }
                                    p { class: "said-so", {text(&bug, "text")} }
                                    if let Some(at) = done {
                                        small { "Resolved by {words::short(text(&bug, \"done_by\"))}, {when(at)}" if !reason.is_empty() { ": {reason}" } }
                                    }
                                }
                                if done.is_some() {
                                    button { class: "link", r#type: "button", onclick: move |_| reopen(id.clone()), "Open again" }
                                } else {
                                    button { class: "link", r#type: "button", onclick: move |_| sure.set(Some(Sure { title: "Is it resolved?".into(), about: "It leaves the list of open ones. You can open it again.", yes: "Resolved", method: "PUT", path: format!("admin/bugs/{id}"), body: json!({ "open": false }), reason: Some(super::WHY), danger: false })), "Resolve" }
                                }
                            }
                        }
                    }
                }
            }
            if more() {
                button { class: "wide", r#type: "button", onclick: move |_| load.call(all.peek().last().and_then(|last| last["at"].as_i64())), "Older ones" }
            }
        }
        Certain { sure, ondone: move |_| load.call(None) }
    }
}
