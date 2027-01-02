//! A channel's threads: the one beside the chat, and the list of them.
use dioxus::prelude::*;
use purrlor_core::{Shown, protocol::{Answer, Id, Message, Query}};
use serde_json::json;

use crate::{
    chat::{Composer, Row, Talk, lines}, hooks, marks, page::{self, use_page}, people::use_blocked, state::{App, use_app, use_crowd}, ui::{Dialog, Icon}, words,
};

/// Whether there are threads and polls: in a DM only if the server knows of them there.
pub fn there(app: App, dm: bool) -> bool {
    !dm || {
        app.changed();
        app.now().is_some_and(|client| client.dm_threads())
    }
}

#[component]
pub fn ThreadPanel(space: Id, channel: Id, root: Id, name: String, slowmode: u32, allowed: bool, attach: bool, timeout: i64) -> Element {
    let app = use_app();
    let main = use_context::<Talk>();
    let talk = use_hook(|| main.beside(root));
    use_context_provider(|| talk);
    use_effect(move || {
        if let Some(client) = app.now() {
            let _ = client.open_thread(space, channel, root);
        }
    });
    use_drop(move || {
        if let Some(client) = app.now() {
            client.close_thread();
        }
    });
    let thread = use_memo(move || {
        app.changed();
        app.now().and_then(|client| client.thread().ok().flatten()).filter(|thread| thread.root == root)
    });
    let shown = use_memo(move || {
        let messages: Vec<Shown> = thread.read().as_ref().map(|thread| thread.messages.clone()).unwrap_or_default();
        lines(messages, false, (talk.mark)(), (app.dense)())
    });
    let close = move || {
        let mut open = app.thread;
        open.set(None);
    };
    use_page("keep", talk.list(), move |news| {
        if news["more"].as_str() == Some("older") && let Some(client) = app.now() {
            client.thread_more();
        }
    });
    // Someone was taken to an answer: it may be among older ones.
    use_effect(move || {
        app.changed();
        let Some(found) = (app.goto)().filter(|found| found.thread == Some(root)) else { return };
        let Some((there, more, asked)) = thread.read().as_ref().map(|thread| (thread.messages.iter().any(|shown| shown.message.id == found.message), thread.more, thread.asked)) else { return };
        let mut goto = app.goto;
        if there {
            goto.set(None);
            page::call("show", &[json!(talk.list()), json!(talk.row(found.message))]);
        } else if more && !asked {
            app.now().map(|client| client.thread_more());
        } else if !more && !asked && !shown.read().is_empty() {
            goto.set(None);
        }
    });
    let held = thread.read().clone();
    let about = held.as_ref().and_then(|thread| thread.about.clone());
    let gone = about.as_ref().is_some_and(|about| about.message.deleted);
    let more = held.as_ref().is_some_and(|thread| thread.more);
    let replies = about.as_ref().and_then(|about| about.message.marks.replies.as_ref()).map_or(shown.read().len() as i64, |replies| replies.count);
    rsx! {
        aside { class: "thread", "aria-label": "Thread",
            onkeydown: move |event| if event.key() == Key::Escape && talk.editing.peek().is_none() && talk.reply.peek().is_none() { close() },
            if (app.narrow)() {
                Back { onback: move |()| close() }
            }
            header {
                h2 { "Thread" span { class: "quiet", if !talk.dm { "#" } "{name}" } }
                button { class: "plain", r#type: "button", "aria-label": "Close the thread", onclick: move |_| close(), Icon { name: "close" } }
            }
            div { class: "timeline",
                div { id: talk.list(), class: "scroller", tabindex: "0", role: "log", "aria-label": "Messages in the thread", "data-first": "{!more}", "data-last": "true",
                    onmouseleave: move |_| { let mut chosen = talk.chosen; chosen.set(None); },
                    div { class: "rows",
                        if let Some(about) = about {
                            Row { key: "{about.message.id}", line: lines(vec![about.clone()], false, None, false).remove(0) }
                            div { class: "day", role: "separator", span { if replies == 1 { "1 reply" } else { "{replies} replies" } } }
                        } else {
                            div { class: "start", p { "Loading…" } }
                        }
                        if more {
                            button { class: "link older", r#type: "button", onclick: move |_| { let _ = app.now().map(|client| client.thread_more()); }, "Earlier replies" }
                        }
                        for line in shown() {
                            Row { key: "{line.shown.message.id}", line }
                        }
                    }
                }
            }
            if gone {
                p { class: "composer closed", "The message this thread began with was deleted, so nothing more can be added." }
            } else {
                Composer { space, channel, name: name.clone(), slowmode, allowed, attach, timeout }
            }
        }
    }
}

/// The back button closes what covers a phone's screen.
#[component]
fn Back(onback: EventHandler<()>) -> Element {
    use_page("backstep", String::new(), move |_| onback.call(()));
    rsx! {}
}

/// Those listed, and whether there are more, or why there is none.
type Listed = Option<Result<(Vec<Message>, bool), &'static str>>;

/// The threads of a channel, those last answered in first.
#[component]
pub fn ThreadList(space: Id, channel: Id, mark: Option<i64>, onclose: EventHandler<()>) -> Element {
    let app = use_app();
    let covers = crate::nsfw::use_covers();
    let crowd = use_crowd();
    let blocked = use_blocked();
    let mut all: Signal<Listed> = use_signal(|| None);
    let load = use_callback(move |before: Option<i64>| {
        spawn(async move {
            let Some(client) = app.now() else { return };
            match client.get(Query::Threads { space, channel, before }).await {
                Ok(Answer::Messages { messages, more }) => {
                    let mut now = if before.is_some() { all.peek().clone().and_then(Result::ok).map(|(had, _)| had).unwrap_or_default() } else { Vec::new() };
                    now.extend(messages);
                    all.set(Some(Ok((now, more))));
                }
                Err(code) => all.set(Some(Err(words::why(code)))),
                _ => {}
            }
        });
    });
    use_hook(|| load.call(None));
    // When what was last read was written.
    let read = mark.and_then(|mark| app.look(|store| store.messages(channel, Some(mark + 1), 1)).pop()).map(|shown| shown.message.at);
    let open = move |root: Id| {
        let mut thread = app.thread;
        thread.set(Some((channel, root)));
        onclose.call(());
    };
    rsx! {
        Dialog { title: "Threads", onclose,
            div { class: "body",
                match all() {
                    None => rsx! { p { class: "quiet", "Loading…" } },
                    Some(Err(why)) => rsx! { p { class: "wrong", "{why}" } },
                    Some(Ok((threads, more))) => rsx! {
                        if threads.is_empty() {
                            p { class: "quiet", "No active threads here yet." }
                        }
                        ul { class: "hits", "aria-label": "Threads",
                            for message in threads.clone() {
                                li { key: "{message.id}",
                                    button { r#type: "button", onclick: { let id = message.id; move |_| open(id) },
                                        if blocked.read().contains(&message.by) {
                                            span { class: "preview", "Message from someone you blocked" }
                                        } else {
                                            span { class: "head", hooks::From { by: message.by.clone(), hook: message.hook.clone(), small: true } b { {hooks::author(&crowd.read().1, &message)} } }
                                            span { class: "preview", {if message.deleted { "Deleted".into() } else { marks::line(&message, covers) }} }
                                        }
                                        if let Some(replies) = &message.marks.replies {
                                            small {
                                                if replies.count == 1 { "1 reply" } else { "{replies.count} replies" }
                                                ", last {words::ago(replies.at, purrlor_core::now())}"
                                                if read.is_some_and(|read| replies.at > read) {
                                                    b { class: "unseen", "New" }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        if more {
                            button { class: "wide", r#type: "button", onclick: move |_| load.call(threads.last().and_then(|message| message.marks.replies.as_ref()).map(|replies| replies.at)), "Older threads" }
                        }
                    },
                }
            }
        }
    }
}
