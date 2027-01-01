//! What everyone in a Space should know: one page, which each of them is shown first after it changed.
use dioxus::prelude::*;
use purrlor_core::protocol::{Action, Answer, Id, MAX_NEWS, Permission, Query, SpaceNews};

use crate::{chat::Text, emotes::Emotes, shell::when, state::{App, At, may, use_app}, ui::{Icon, Spinner, Switch}, words, write::emotes_of};

/// Whether there is news in a Space that this person hasn't seen.
pub fn fresh(app: App, space: Id) -> bool {
    app.look(|store| Ok(match store.space(space)? {
        Some(there) => there.news > store.posts_at(space)?.news,
        None => false,
    }))
}

#[component]
pub fn News(space: Id) -> Element {
    let app = use_app();
    let place = use_memo(move || app.place(space));
    let written = use_memo(move || place.read().as_ref().map_or(0, |place| place.space.news));
    let emotes = use_memo(move || emotes_of(app, Some(space)));
    use_context_provider(|| Emotes(emotes));
    let (mut editing, mut again) = (use_signal(|| false), use_signal(|| 0));
    let found = use_resource(move || async move {
        let _ = (written(), again());
        Some(match app.now()?.get(Query::News { space }).await {
            Ok(Answer::News { news }) => Ok(news),
            Ok(_) => Err(words::why(purrlor_core::protocol::Code::Unknown)),
            Err(code) => Err(words::why(code)),
        })
    });
    // Seen is what was on the screen, and not what couldn't be fetched.
    use_effect(move || {
        let read = matches!(&*found.read(), Some(Some(Ok(Some(_)))));
        if read && app.look(|store| store.posts_at(space)).news < written() {
            app.act(Action::NewsSeen { space, at: written() });
        }
    });
    let Some(there) = place() else { return rsx! { main { class: "social" } } };
    let edit = may(&there, Permission::NewsEdit, None);
    let name = there.space.name.clone();
    let next = app.last_in(space).and_then(|id| app.channels(space).into_iter().find(|badge| badge.channel.id == id)).map(|badge| badge.channel);
    let news = found().flatten();
    rsx! {
        main { class: "social news", "aria-label": "News",
            header {
                if (app.narrow)() { button { class: "plain", "aria-label": "Back to the channels", onclick: move |_| app.go(At::Space(space, None)), Icon { name: "back" } } }
                h2 { "News of {name}" }
                if edit && !editing() && matches!(news, Some(Ok(_))) {
                    button { class: "main", r#type: "button", onclick: move |_| editing.set(true), Icon { name: "pen" } if written() > 0 { "Edit" } else { "Write" } }
                }
            }
            div { class: "column",
                match news {
                    None => rsx! { Spinner {} },
                    Some(Err(why)) => rsx! { p { class: "quiet", "{why}" } },
                    Some(Ok(news)) if editing() => rsx! {
                        Editor { space, name, had: news.map(|news| news.text).unwrap_or_default(), onclose: move |()| { editing.set(false); again += 1; } }
                    },
                    Some(Ok(Some(SpaceNews { text, at, by }))) => rsx! {
                        article { class: "card", Text { text, edited: false, marks: None } p { class: "quiet", {format!("Updated {} by {}", when(at), words::short(&by))} } }
                        if let Some(next) = next {
                            button { class: "main", r#type: "button", onclick: move |_| app.go(At::Space(space, Some(next.id))), "Continue to #{next.name}" }
                        }
                    },
                    Some(Ok(None)) => rsx! {
                        p { class: "quiet", if edit { "No news yet. What you write here is the first thing everyone sees the next time they open {name}." } else { "{name} has no news right now." } }
                    },
                }
            }
        }
    }
}

#[component]
fn Editor(space: Id, name: String, had: String, onclose: EventHandler<()>) -> Element {
    let app = use_app();
    let (mut text, mut tell, mut busy) = (use_signal(|| had.clone()), use_signal(|| true), use_signal(|| false));
    let first = had.is_empty();
    let long = text.read().chars().count() > MAX_NEWS;
    let same = text.read().trim() == had;
    let save = move |event: FormEvent| async move {
        event.prevent_default();
        busy.set(true);
        if app.settle(Action::NewsWrite { space, text: text.peek().trim().into(), tell: tell() }).await {
            onclose.call(());
        }
        busy.set(false);
    };
    rsx! {
        form { onsubmit: save,
            textarea { class: "news-text", "aria-label": "News", rows: 14, placeholder: "What should everyone in {name} know? **Bold**, *italics* and links work.", initial_value: "{had}", oninput: move |event| text.set(event.value()) }
            if !first && !text.read().trim().is_empty() {
                Switch { label: "Show it to everyone again on their next visit", hint: "Leave this off for a small fix, so that nobody is shown the news twice.", on: tell(), onchange: move |on| tell.set(on) }
            }
            if long { p { class: "wrong", "At most {MAX_NEWS} characters." } }
            div { class: "row",
                button { class: "main", disabled: busy() || long || same, if !first && text.read().trim().is_empty() { "Remove the news" } else { "Save" } }
                button { class: "wide", r#type: "button", onclick: move |_| onclose.call(()), "Cancel" }
            }
        }
    }
}
