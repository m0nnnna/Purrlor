//! The messages one has saved to find again.
use std::collections::{BTreeMap, BTreeSet};

use dioxus::prelude::*;
use purrlor_core::protocol::{Action, Answer, Id, Query, Saved};

use crate::{dms, hooks, marks, nsfw::use_covers, people::use_blocked, shell::when, state::use_app, ui::Dialog, words};

/// Which ones are saved, for the buttons of a message.
#[derive(Clone, Copy)]
pub struct Kept(Memo<BTreeSet<Id>>);

impl Kept {
    pub fn has(self, message: Id) -> bool {
        self.0.read().contains(&message)
    }
}

pub fn provide_kept() {
    let app = use_app();
    let kept = use_memo(move || app.look(|store| store.saved()).into_iter().collect());
    use_context_provider(|| Kept(kept));
}

pub fn use_kept() -> Kept {
    use_context()
}

#[component]
pub fn SavedMessages(#[props(default)] reminders: bool) -> Element {
    let (app, covers, blocked) = (use_app(), use_covers(), use_blocked());
    let mut all = use_signal(Vec::<Saved>::new);
    let mut gone = use_signal(BTreeSet::<Id>::new);
    // `None` while it asks.
    let mut more = use_signal(|| None::<bool>);
    let mut wrong = use_signal(|| None);
    let fetch = move |before: Option<Id>| async move {
        let Some(client) = app.now() else { return };
        more.set(None);
        match client.get(if reminders { Query::Reminders {} } else { Query::Saved { before } }).await {
            Ok(Answer::Saved { saved, more: further }) => {
                let lost: Vec<Saved> = saved.iter().filter(|one| one.message.is_none()).cloned().collect();
                all.write().extend(saved);
                more.set(Some(further));
                // Of a Space on another server not everything is kept on this one.
                for one in lost.into_iter().filter(|one| app.place(one.space).is_some_and(|place| place.space.server.is_some())) {
                    if let Ok(Answer::Messages { mut messages, .. }) = client.get(Query::Message { space: one.space, channel: one.channel, message: one.id }).await
                        && let Some(there) = all.write().iter_mut().find(|there| there.id == one.id)
                    {
                        there.message = messages.pop();
                    }
                }
            }
            Ok(_) => more.set(Some(false)),
            Err(code) => {
                wrong.set(Some(words::why(code)));
                more.set(Some(false));
            }
        }
    };
    use_future(move || fetch(None));
    let mut names = BTreeMap::new();
    // Each is called what its own Space calls them.
    let mut called = BTreeMap::new();
    let rows: Vec<(_, _, _)> = all.read().iter().filter(|one| !gone.read().contains(&one.id)).map(|one| {
        // What this device holds is opened, which the server's copy of a DM isn't.
        let message = app.look(|store| store.message(one.id)).or_else(|| one.message.clone()).filter(|message| !message.deleted);
        let name = names.entry((one.space, one.channel)).or_insert_with(|| {
            let Some(place) = app.place(one.space) else { return "Somewhere you aren't any more".to_owned() };
            if place.space.dm.is_some() {
                return app.account().map_or_else(String::new, |me| dms::title(app, &place.space, me.id));
            }
            let channel = app.channels(one.space).into_iter().find(|badge| badge.channel.id == one.channel).map(|badge| badge.channel.name);
            channel.map_or_else(|| place.space.name.clone(), |channel| format!("#{channel} in {}", place.space.name))
        });
        let message = message.map(|message| {
            let author = hooks::author(called.entry(one.space).or_insert_with(|| app.called_in(one.space)), &message);
            (message, author)
        });
        (one.clone(), message, name.clone())
    }).collect();
    rsx! {
        Dialog { title: if reminders { "Reminders" } else { "Saved messages" }, onclose: move |()| app.close(),
            div { class: "body",
                if let Some(wrong) = wrong() { p { class: "wrong", role: "alert", {wrong} } }
                if rows.is_empty() && more() == Some(false) && wrong().is_none() {
                    p { class: "quiet", if reminders { "No reminders. Choose “Remind me” on a message to come back to it later. Only you can see this list." } else { "Nothing saved yet. Choose “Save” on a message to find it here again. Only you can see this list." } }
                }
                ul { class: "hits", "aria-label": if reminders { "Reminders" } else { "Saved messages" },
                    for (one, message, place) in rows {
                        li { key: "{one.id}",
                            match message {
                                Some((message, _)) if blocked.read().contains(&message.by) => rsx! { span { class: "quiet", "Message from someone you blocked" } },
                                Some((message, author)) => rsx! {
                                    button { r#type: "button",
                                        onclick: { let message = message.clone(); move |_| marks::go_to(app, one.space, one.channel, &message) },
                                        span { class: "head", hooks::From { by: message.by.clone(), hook: message.hook.clone(), small: true } b { "{author}" } time { {when(message.at)} } }
                                        span { class: "where", "{place}" if reminders { ", {when(one.at)}" } }
                                        span { class: "preview", {marks::line(&message, covers)} }
                                    }
                                },
                                None => rsx! { span { class: "quiet", "{place}: this message isn't there any more." } },
                            }
                            button { class: "link", r#type: "button", "aria-label": "Remove the one from {place} from the list",
                                onclick: move |_| { app.act(if reminders { Action::ReminderDrop { message: one.id } } else { Action::MessageSave { space: one.space, channel: one.channel, message: one.id, saved: false } }); gone.write().insert(one.id); },
                                if reminders { "Cancel" } else { "Remove" }
                            }
                        }
                    }
                }
                match more() {
                    None => rsx! { p { class: "quiet", "Loading…" } },
                    Some(true) => rsx! { button { class: "wide", r#type: "button", onclick: move |_| fetch(all.peek().last().map(|one| one.id)), "Show more" } },
                    Some(false) => rsx! {},
                }
            }
        }
    }
}
