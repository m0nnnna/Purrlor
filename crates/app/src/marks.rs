//! What others do to a message: reactions under it, and the list of a channel's pins.
use std::collections::BTreeSet;

use dioxus::prelude::*;
use purrlor_core::{protocol::{Action, Answer, Id, Message, Permission, Query, Reaction, hash_of}, text};

use crate::{
    around::There, chat::Rights, emotes::{Drawn, Emotes}, files, hooks, nsfw::{Covers, use_covers}, people::{self, use_blocked}, shell::when, social::{To, handle, home}, state::{App, At, Found, may, use_app, use_crowd}, ui::{Dialog, Icon}, words,
};

/// The first three are in a message's tools, and all of them where one is added.
pub const QUICK: [&str; 12] = ["👍", "❤️", "😂", "👎", "😮", "😢", "🎉", "🔥", "👀", "✅", "❌", "🤔"];

/// Who did something, in words. `names` are the others, and `mine` says this person did too.
pub fn said(names: &[String], mine: bool) -> String {
    let mut all: Vec<&str> = mine.then_some("You").into_iter().collect();
    all.extend(names.iter().map(String::as_str));
    match all[..] {
        [] => String::new(),
        [one] => one.into(),
        [one, other] => format!("{one} and {other}"),
        [one, other, third] => format!("{one}, {other} and {third}"),
        [one, other, ref rest @ ..] => format!("{one}, {other} and {} others", rest.len()),
    }
}

/// A reaction as it is drawn: an emoji, or an emote of the Space.
#[component]
fn What(what: String) -> Element {
    let emotes = use_context::<Emotes>().0;
    let name = what.strip_prefix(':').and_then(|rest| rest.strip_suffix(':'));
    let hash = name.and_then(|name| emotes.read().iter().find(|emote| emote.name == name).map(|emote| hash_of(&emote.media).to_owned()));
    match (name, hash) {
        (Some(name), Some(hash)) => rsx! { Drawn { name: name.to_owned(), hash } },
        _ => rsx! { "{what}" },
    }
}

/// The reactions of one, without those of anyone blocked: what, whether this person's is among them, how many, and
/// the others' names.
fn counted(reactions: &[Reaction], me: &str, blocked: &BTreeSet<String>, called: impl Fn(&str) -> String) -> Vec<(String, bool, usize, Vec<String>)> {
    reactions.iter().filter_map(|Reaction { what, by }| {
        let by: Vec<&String> = by.iter().filter(|name| !blocked.contains(*name)).collect();
        let mine = by.iter().any(|name| *name == me);
        let others = by.iter().filter(|name| **name != me).map(|name| called(name)).collect();
        (!by.is_empty()).then(|| (what.clone(), mine, by.len(), others))
    }).collect()
}

#[component]
pub fn Reactions(space: Id, channel: Id, message: Id, reactions: Vec<Reaction>, onadd: EventHandler<()>) -> Element {
    let app = use_app();
    let crowd = use_crowd();
    let blocked = use_blocked();
    let mut who = use_signal(|| false);
    let Rights { me, react, .. } = use_context::<Memo<Rights>>()();
    let all = counted(&reactions, &me, &blocked.read(), |name| people::called(&crowd.read(), name));
    if all.is_empty() {
        return rsx! {};
    }
    rsx! {
        div { class: "reactions", role: "group", "aria-label": "Reactions",
            for (what, mine, count, others) in all.clone() {
                button {
                    key: "{what}", r#type: "button", class: "reaction", "aria-pressed": if mine { "true" } else { "false" },
                    title: "{said(&others, mine)} reacted with {what}",
                    "aria-label": format!("{} reacted with {what}. {}", said(&others, mine), if mine { "Remove your reaction" } else { "React too" }),
                    // One's own can always be taken back.
                    disabled: !react && !mine,
                    onclick: { let what = what.clone(); move |_| app.act(Action::MessageReact { space, channel, message, what: what.clone(), on: !mine }) },
                    What { what: what.clone() }
                    span { "{count}" }
                }
            }
            button { r#type: "button", class: "reaction more", title: "See who reacted", "aria-label": "See who reacted", onclick: move |_| who.set(true), Icon { name: "people" } }
            if react {
                button { r#type: "button", class: "reaction more", title: "Add reaction", "aria-label": "Add another reaction", onclick: move |_| onadd.call(()), Icon { name: "smile" } }
            }
        }
        if who() {
            Dialog { title: "Reactions", onclose: move |()| who.set(false),
                div { class: "body",
                    ul { class: "things",
                        for Reaction { what, by } in reactions {
                            li { key: "{what}",
                                span { class: "what", What { what: what.clone() } }
                                div { class: "who-did",
                                    for name in by.into_iter().filter(|name| !blocked.read().contains(name)) {
                                        To { key: "{name}", at: At::Person(handle(&name, &home(app))), class: "person", onclick: move |()| who.set(false),
                                            There { name: name.clone(), small: true }
                                            if name == me { "You" } else { {people::called(&crowd.read(), &name)} }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Choosing a reaction.
#[component]
pub fn Picking(space: Id, channel: Id, message: Id, onclose: EventHandler<()>) -> Element {
    let app = use_app();
    let pick = use_callback(move |what: String| {
        app.act(Action::MessageReact { space, channel, message, what, on: true });
        onclose.call(());
    });
    rsx! {
        Dialog { title: "Add reaction", onclose,
            div { class: "body",
                div { class: "choices", role: "group", "aria-label": "Emoji",
                    for what in QUICK {
                        button { key: "{what}", r#type: "button", "aria-label": "{what}", onclick: move |_| pick.call(what.into()), "{what}" }
                    }
                }
                crate::emotes::Choices { id: "react-{message}", onpick: pick }
            }
        }
    }
}

/// What a message said before, and says now.
#[component]
pub fn Versions(space: Id, channel: Id, message: Id) -> Element {
    let app = use_app();
    // Of a DM only this device knows, as far as it saw it.
    let dm = app.place(space).is_some_and(|place| place.space.dm.is_some());
    let found = use_resource(move || async move {
        let client = app.now()?;
        Some(if dm { Ok(client.store(|store| store.versions(message)).unwrap_or_default()) } else {
            client.get(Query::Versions { space, channel, message }).await.map(|answer| if let Answer::Versions { versions } = answer { versions } else { vec![] })
        })
    });
    rsx! {
        Dialog { title: "What it said before", onclose: move |()| app.close(),
            div { class: "body",
                match found().flatten() {
                    None => rsx! { p { class: "quiet", "Loading…" } },
                    Some(Err(code)) => rsx! { p { class: "wrong", {words::why(code)} } },
                    Some(Ok(all)) => {
                        let last = all.len().saturating_sub(1);
                        rsx! {
                            if last == 0 { p { class: "quiet", if dm { "This device didn't see what it said before." } else { "What it said before wasn't kept." } } }
                            ol { class: "versions",
                                for (number, version) in all.into_iter().enumerate() {
                                    li { key: "{number}",
                                        small { b { if number == last { "Now" } else if number == 0 { "First" } else { "Edit {number}" } } if version.at > 0 { " {when(version.at)}" } }
                                        crate::chat::Text { text: version.text, edited: false, marks: None }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// To a message from a list of them: the channel, and its thread if it is in one.
pub fn go_to(app: App, space: Id, channel: Id, message: &Message) {
    let mut goto = app.goto;
    goto.set(Some(Found { channel, message: message.id, n: message.n, thread: message.thread, asked: false }));
    app.close();
    app.go(At::Space(space, Some(channel)));
}

/// To a message of which only the ID is known, if it is still there.
pub fn find(app: App, space: Id, channel: Id, message: Id) {
    dioxus::core::spawn_forever(async move {
        let Some(client) = app.now() else { return };
        let found = match client.store(|store| store.message(message)).ok().flatten() {
            Some(found) => Some(found),
            None => match client.get(Query::Message { space, channel, message }).await {
                Ok(Answer::Messages { mut messages, .. }) => messages.pop(),
                _ => None,
            },
        };
        match found.filter(|found| !found.deleted) {
            Some(found) => go_to(app, space, channel, &found),
            None => app.say("That message isn't there any more."),
        }
    });
}

/// Goes on to the message of a link that is to one: `/s/<space>/<channel>/<message>`.
pub fn linked(app: App, path: &str) {
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    if let ["s", space, channel, message] = parts[..] && let (Ok(space), Ok(channel), Ok(message)) = (space.parse(), channel.parse(), message.parse()) {
        find(app, space, channel, message);
    }
}

/// One line of what a message says, for a list of them.
pub fn line(message: &Message, covers: Covers) -> String {
    if covers.over(message.id, message.marks.nsfw, false) {
        "NSFW".into()
    } else if message.secret.as_ref().is_some_and(|secret| !secret.is_open()) {
        "A message this device can't open".into()
    } else if message.text.is_empty() {
        files::list(&message.files)
    } else {
        text::plain(&message.text).chars().take(200).collect()
    }
}

/// A channel's pinned messages.
#[component]
pub fn Pins(space: Id, channel: Id) -> Element {
    let covers = use_covers();
    let app = use_app();
    let crowd = use_crowd();
    let blocked = use_blocked();
    let found = use_resource(move || async move { Some(app.now()?.get(Query::Pins { space, channel }).await) });
    // Unpinned here, before the list is read again.
    let mut gone = use_signal(Vec::<Id>::new);
    let there = app.channels(space).into_iter().find(|badge| badge.channel.id == channel).map(|badge| badge.channel);
    let may_pin = app.place(space).is_some_and(|place| may(&place, Permission::MessagePin, there.as_ref()));
    let body = match found().flatten() {
        None => rsx! { p { class: "quiet", "Loading…" } },
        Some(Err(code)) => rsx! { p { class: "wrong", {words::why(code)} } },
        Some(Ok(Answer::Messages { messages, .. })) => {
            let messages: Vec<Message> = messages.into_iter().filter(|message| !gone.read().contains(&message.id))
                // What this device holds is opened, which the server's copy of a DM isn't.
                .map(|message| app.look(|store| store.message(message.id)).unwrap_or(message))
                .filter(|message| !message.deleted).collect();
            rsx! {
                if messages.is_empty() {
                    p { class: "quiet", "No pinned messages yet." }
                }
                ul { class: "hits", "aria-label": "Pinned messages",
                    for message in messages {
                        li { key: "{message.id}",
                            if blocked.read().contains(&message.by) {
                                span { class: "quiet", "Message from someone you blocked" }
                            } else {
                                button { r#type: "button",
                                    onclick: { let message = message.clone(); move |_| go_to(app, space, channel, &message) },
                                    span { class: "head", hooks::From { by: message.by.clone(), hook: message.hook.clone(), small: true } b { {hooks::author(&crowd.read().1, &message)} } time { {when(message.at)} } }
                                    span { class: "preview", {line(&message, covers)} }
                                }
                            }
                            if may_pin {
                                button { class: "link", r#type: "button", "aria-label": "Unpin the message of {hooks::author(&crowd.read().1, &message)}",
                                    onclick: { let id = message.id; move |_| { app.act(Action::MessagePin { space, channel, message: id, pinned: false }); gone.write().push(id); } },
                                    "Unpin"
                                }
                            }
                        }
                    }
                }
            }
        }
        Some(Ok(_)) => rsx! {},
    };
    rsx! {
        Dialog { title: "Pinned messages", onclose: move |()| app.close(), div { class: "body", {body} } }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_reacted() {
        let names = |all: &[&str]| all.iter().map(|one| (*one).to_owned()).collect::<Vec<_>>();
        assert_eq!(said(&names(&["Luna"]), false), "Luna");
        assert_eq!(said(&[], true), "You");
        assert_eq!(said(&names(&["Luna"]), true), "You and Luna");
        assert_eq!(said(&names(&["Luna", "Tofu"]), true), "You, Luna and Tofu");
        assert_eq!(said(&names(&["Luna", "Tofu", "Biscuit", "Miso"]), true), "You, Luna and 3 others");
    }

    #[test]
    fn those_blocked_are_left_out_of_reactions() {
        let reactions = [
            Reaction { what: "❤️".into(), by: vec!["@tofu:a".into(), "@me:a".into()] },
            Reaction { what: "👀".into(), by: vec!["@tofu:a".into()] },
        ];
        let blocked = BTreeSet::from(["@tofu:a".to_owned()]);
        let all = counted(&reactions, "@me:a", &blocked, str::to_owned);
        assert_eq!(all, [("❤️".to_owned(), true, 1, vec![])]);
    }
}
