//! Looking for messages in a Space, or in one of its channels.
use dioxus::prelude::*;
use purrlor_core::{protocol::{Answer, Hit, Id, Kind, Query}, text};

use crate::{files, hooks, nsfw::use_covers, people::use_blocked, state::{At, Found, use_app, use_crowd}, ui::{Dialog, Field, Pick, Switch}, words};

#[component]
pub fn Search(space: Id, channel: Option<Id>) -> Element {
    let covers = use_covers();
    let app = use_app();
    let crowd = use_crowd();
    let blocked = use_blocked();
    let channels = use_memo(move || app.channels(space));
    let wanted = use_signal(String::new);
    let author = use_signal(String::new);
    let mut only = use_signal(|| channel);
    let (mut with_files, mut with_links) = (use_signal(|| false), use_signal(|| false));
    let mut hits: Signal<Option<(Vec<Hit>, bool)>> = use_signal(|| None);
    let mut looking = use_signal(|| false);
    // What was last asked, for the page after it.
    let mut asked: Signal<Option<Query>> = use_signal(|| None);

    let run = use_callback(move |query: Query| {
        spawn(async move {
            let Some(client) = app.now() else { return };
            looking.set(true);
            let more_of_it = matches!(&query, Query::Search { before: Some(_), .. });
            match client.get(query).await {
                Ok(Answer::Search { hits: found, more }) => {
                    let mut all = if more_of_it { hits.peek().clone().map(|(all, _)| all).unwrap_or_default() } else { Vec::new() };
                    all.extend(found);
                    hits.set(Some((all, more)));
                }
                Err(code) => app.say_bad(words::why(code)),
                _ => {}
            }
            looking.set(false);
        });
    });
    let search = move |event: FormEvent| {
        event.prevent_default();
        let text = wanted.peek().trim().to_owned();
        // A name without the server is someone here.
        let from = author.peek().trim().trim_start_matches('@').to_lowercase();
        let from = (!from.is_empty()).then(|| {
            let home = app.account().and_then(|account| account.name.split_once(':').map(|(_, home)| home.to_owned())).unwrap_or_default();
            // By what they are called here too, if that is one person.
            let crowd = crowd.peek();
            let mut named = crowd.0.values().filter(|member| [&member.nick[..], crowd.1.likes(&member.name)].iter().any(|called| called.to_lowercase() == from));
            if let (Some(one), None) = (named.next(), named.next()) && !crowd.0.contains_key(&format!("@{from}:{home}")) {
                return one.name.clone();
            }
            if from.contains(':') { format!("@{from}") } else { format!("@{from}:{home}") }
        });
        if text.is_empty() && from.is_none() && !with_files() && !with_links() {
            return app.say("Write what to look for, or choose a filter.");
        }
        let query = Query::Search { space, channel: only(), text, author: from, files: with_files(), links: with_links(), before: None };
        asked.set(Some(query.clone()));
        run.call(query);
    };
    let more = move |_| {
        let last = hits.peek().as_ref().and_then(|(all, _)| all.last()).map(|hit| (hit.message.at, hit.message.id));
        if let Some(Query::Search { space, channel, text, author, files, links, .. }) = asked.peek().clone() {
            run.call(Query::Search { space, channel, text, author, files, links, before: last });
        }
    };
    let name = move |channel: Id| channels.read().iter().find(|badge| badge.channel.id == channel).map(|badge| badge.channel.name.clone()).unwrap_or_default();
    let mut options = vec![(String::new(), "Every channel".to_owned())];
    options.extend(channels.read().iter().filter(|badge| badge.channel.kind == Kind::Text).map(|badge| (badge.channel.id.to_string(), format!("#{}", badge.channel.name))));
    rsx! {
        Dialog { title: "Search", wide: true, onclose: move |()| app.close(),
            div { class: "body search",
                form { onsubmit: search,
                    Field { label: "Words", value: wanted, kind: "search", most: 200, focus: true }
                    div { class: "row",
                        Pick { label: "In", options, at: only().map(|id| id.to_string()).unwrap_or_default(), onpick: move |id: String| only.set(id.parse().ok()) }
                        Field { label: "From", value: author, placeholder: "name" }
                    }
                    Switch { label: "Has a file", on: with_files(), onchange: move |on| with_files.set(on) }
                    Switch { label: "Has a link", on: with_links(), onchange: move |on| with_links.set(on) }
                    button { class: "main", disabled: looking(), "Search" }
                }
                if let Some((all, has_more)) = hits() {
                    if all.is_empty() {
                        p { class: "quiet", role: "status", "Nothing found." }
                    }
                    ul { class: "hits", "aria-label": "Results",
                        for Hit { channel, message } in all.into_iter().filter(|hit| !blocked.read().contains(&hit.message.by)) {
                            li { key: "{message.id}",
                                button { r#type: "button",
                                    onclick: move |_| {
                                        let mut goto = app.goto;
                                        goto.set(Some(Found { channel, message: message.id, n: message.n, thread: message.thread, asked: false }));
                                        app.close();
                                        app.go(At::Space(space, Some(channel)));
                                    },
                                    span { class: "head", b { {hooks::author(&crowd.read().1, &message)} } span { "#{name(channel)}" } time { {words::moment(message.at, purrlor_core::now())} } }
                                    span { class: "preview", if covers.over(message.id, message.marks.nsfw, false) { "NSFW" } else { {text::plain(&message.text).chars().take(200).collect::<String>()} } }
                                    if !message.files.is_empty() {
                                        small { {files::list(&message.files)} }
                                    }
                                }
                            }
                        }
                    }
                    if has_more {
                        button { class: "wide", r#type: "button", disabled: looking(), onclick: more, "Older results" }
                    }
                }
            }
        }
    }
}
