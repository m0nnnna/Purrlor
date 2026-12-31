//! Direct messages: the list of them, starting one, the people in one, and what opens them on this device.
use dioxus::prelude::*;
use purrlor_core::{Privacy, now, protocol::{Account, Action, Answer, Asking, Code, Id, Level, Query, Space}};
use serde_json::json;

use crate::{call::CallBar, host, page, people::use_blocked, social::{self, To}, state::{App, Ask, At, Open, use_app}, ui::{Avatar, Dialog, Field, Icon, Pick, Switch}, words};

/// What a DM is called: what its people named it, or else who they are.
pub fn title(space: &Space, me: Id) -> String {
    if !space.name.is_empty() {
        return space.name.clone();
    }
    let mut others: Vec<&str> = space.dm.iter().flat_map(|dm| &dm.people).filter(|person| person.id != me).map(|person| words::short(&person.name)).collect();
    others.sort_unstable();
    if others.is_empty() { "Only you".into() } else { others.join(", ") }
}

/// Whether it is the DM of two with somebody who is blocked.
pub fn shut(space: &Space, blocked: &std::collections::BTreeSet<String>) -> bool {
    space.dm.as_ref().is_some_and(|dm| dm.pair && dm.people.iter().any(|person| blocked.contains(&person.name)))
}

/// Whether this device can read DMs, and what else there is to do about it. With each new connection the server is
/// asked again. What was known stays until it has answered: a phone connects anew every time someone comes back
/// from another app, and what is open must not go away then.
pub fn use_privacy() -> Memo<Privacy> {
    let app = use_app();
    let mut last = use_hook(|| CopyValue::new(Privacy::default()));
    use_memo(move || {
        app.changed();
        let now = app.client.read().as_ref().map(|handle| handle.0.privacy()).unwrap_or_default();
        if now.known {
            last.set(now.clone());
        } else if last.peek().known {
            return Privacy { open: now.open, code: now.code, ..last.peek().clone() };
        }
        now
    })
}

/// The server has keys for this person that this device doesn't.
pub fn is_locked(privacy: &Privacy) -> bool {
    privacy.known && !privacy.open
}

/// Goes to the DM with these people, and starts it if there is none. False, and says why, if that can't be done.
pub async fn write_to(app: App, people: Vec<Id>) -> bool {
    let Some(client) = app.now() else { return false };
    // Two people have one DM. A group is a new one each time.
    let theirs = || match people[..] {
        [one] => client.store(|store| store.dms()).ok()?.into_iter().find(|(space, _)| space.dm.as_ref().is_some_and(|dm| dm.pair && dm.people.iter().any(|person| person.id == one))).map(|(space, badge)| (space.id, badge.channel.id)),
        _ => None,
    };
    let mut found = theirs();
    if found.is_none() {
        let (space, channel) = (Id::new(), Id::new());
        match client.settle(Action::DmStart { space, channel, people: people.clone() }).await {
            Ok(()) => {}
            Err(Code::NotFound) => {
                app.say_bad("They can't get direct messages yet. They have to open the new Purrlor once first.");
                return false;
            }
            Err(code) => {
                app.say_bad(words::why(code));
                return false;
            }
        }
        // If the other one started it at the same moment, it is theirs.
        found = app.when_there(|| if people.len() == 1 { theirs() } else { client.channels(space).ok()?.iter().any(|badge| badge.channel.id == channel).then_some((space, channel)) }).await;
    }
    if let Some((space, channel)) = found {
        app.go(At::Space(space, Some(channel)));
    }
    true
}

#[component]
pub fn Dms(open: Option<Id>) -> Element {
    let app = use_app();
    // Each with whether it is to be quiet.
    // The one with somebody blocked isn't listed: it can still be got to from where they are unblocked.
    let blocked = use_blocked();
    let all = use_memo(move || app.look(|store| store.dms()?.into_iter().filter(|(space, _)| !shut(space, &blocked.read())).map(|(space, badge)| Ok((store.level(space.id)? == Some(Level::Nothing), space, badge))).collect::<Result<Vec<_>, _>>()));
    let me = app.account().map(|account| account.id).unwrap_or(Id(Default::default()));
    let privacy = use_privacy();
    rsx! {
        nav { class: "channels", "aria-label": "Direct messages",
            header {
                h2 { "Direct messages" }
                button { class: "plain", title: "New message", "aria-label": "New message", onclick: move |_| app.show(Open::NewDm), Icon { name: "pencil" } }
            }
            div { class: "list",
                ToDo { some: !all.read().is_empty() }
                for (quiet, space, badge) in all() {
                    div { key: "{space.id}", class: "channel dm", "data-on": if open == Some(space.id) { "true" }, "data-unread": if badge.counts.unread > 0 && !quiet { "true" }, "data-quiet": if quiet { "true" },
                        button { "aria-current": if open == Some(space.id) { "page" }, onclick: move |_| app.go(At::Space(space.id, Some(badge.channel.id))),
                            Face { space: space.clone(), me }
                            span { {title(&space, me)} }
                            if quiet {
                                small { class: "muted", title: "Nothing from here is notified", "aria-label": "Quiet", Icon { name: "bell-off" } }
                            } else if badge.counts.unread > 0 {
                                b { class: "badge", "aria-label": "{badge.counts.unread} unread", if badge.counts.unread > 99 { "99+" } else { "{badge.counts.unread}" } }
                            }
                        }
                    }
                }
                if all.read().is_empty() {
                    p { class: "quiet nobody", "You haven't written to anyone yet." }
                }
                if privacy.read().open && privacy.read().old {
                    button { class: "link", onclick: move |_| app.go(At::Old(None)), "Old messages" }
                }
            }
            CallBar {}
        }
    }
}

#[component]
fn Face(space: Space, me: Id) -> Element {
    let group = space.dm.as_ref().is_some_and(|dm| !dm.pair);
    let other = space.dm.iter().flat_map(|dm| &dm.people).find(|person| person.id != me).map(|person| person.name.clone());
    match other {
        Some(name) if !group => rsx! { Avatar { name, small: true } },
        _ => rsx! { b { class: "avatar small", style: "--hue:{words::hue(&space.id.to_string())}", "aria-hidden": "true", Icon { name: "people" } } },
    }
}

/// What someone should see to, above the list.
#[component]
fn ToDo(some: bool) -> Element {
    let app = use_app();
    let privacy = use_privacy();
    let (text, button) = match privacy() {
        privacy if is_locked(&privacy) => ("This device can't open your messages yet.", "Unlock them"),
        privacy if privacy.open && !privacy.asking.is_empty() => ("Another device of yours wants to open your messages.", "Look at it"),
        privacy if privacy.known && privacy.open && !privacy.backup && some => ("Without a recovery key, losing your devices means losing your messages.", "Make a recovery key"),
        _ => return rsx! {},
    };
    rsx! {
        div { class: "todo", role: "status", p { "{text}" } button { class: "link", onclick: move |_| app.show(Open::Keys), "{button}" } }
    }
}

/// Beside the list, on a screen with room for it, while none is open.
#[component]
pub fn NoDm() -> Element {
    let app = use_app();
    rsx! {
        main { class: "empty",
            h1 { "Direct messages" }
            p { "Only you and the people you write to can read them. The server can't." }
            button { class: "main", onclick: move |_| app.show(Open::NewDm), "Write to someone" }
        }
    }
}

/// Someone by their exact name, here or on another server. Says so if there is nobody.
async fn look_up(app: App, name: &str) -> Option<Account> {
    let client = app.now()?;
    match client.get(Query::Profile { name: name.into() }).await {
        Ok(Answer::Profile { profile, .. }) => Some(Account { id: profile.person.account, name: profile.person.name }),
        Ok(_) | Err(Code::NotFound) => {
            app.say_bad(format!("There is nobody called @{name}. Someone on another server is @name:server."));
            None
        }
        Err(code) => {
            app.say_bad(words::why(code));
            None
        }
    }
}

/// People to pick from: those in this person's Spaces, and anyone else by their name.
#[component]
fn People(chosen: Signal<Vec<Account>>, except: Vec<Id>) -> Element {
    let app = use_app();
    let spaces = use_memo(move || app.look(|store| store.spaces()));
    let mut at = use_signal(|| app.note("last").and_then(|last| last.parse::<Id>().ok()));
    let here = use_memo(move || at().filter(|at| spaces.read().iter().any(|space| space.id == *at)).or_else(|| spaces.read().first().map(|space| space.id)));
    let members = use_memo(move || {
        app.changed();
        here().map(|space| app.crowd(space)).unwrap_or_default()
    });
    let mut search = use_signal(String::new);
    let mut chosen = chosen;
    let mut busy = use_signal(|| false);
    let wanted = search.read().trim().trim_start_matches('@').to_lowercase();
    let me = app.account().map(|account| account.id);
    let listed: Vec<Account> = members.read().0.values()
        .filter(|member| Some(member.account) != me && !except.contains(&member.account) && words::short(&member.name).contains(&wanted))
        .take(100).map(|member| Account { id: member.account, name: member.name.clone() }).collect();
    // Whoever was picked from another Space or by name stays in sight.
    let others: Vec<Account> = chosen.read().iter().filter(|person| listed.iter().all(|there| there.id != person.id)).cloned().collect();
    let exact = listed.iter().chain(&others).any(|person| social::handle(&person.name, &social::home(app)) == wanted);
    let left_out = except.clone();
    let find = move |event: FormEvent| {
        event.prevent_default();
        let (name, left_out) = (search.peek().trim().trim_start_matches('@').to_lowercase(), left_out.clone());
        async move {
            if name.is_empty() || busy() {
                return;
            }
            busy.set(true);
            if let Some(person) = look_up(app, &name).await {
                if Some(person.id) == me {
                    app.say("That's you.");
                } else if left_out.contains(&person.id) {
                    app.say("They are in it already.");
                } else {
                    if chosen.peek().iter().all(|there| there.id != person.id) {
                        chosen.write().push(person);
                    }
                    search.set(String::new());
                }
            }
            busy.set(false);
        }
    };
    let picked = chosen.read().iter().map(|person| words::short(&person.name).to_owned()).collect::<Vec<_>>().join(", ");
    rsx! {
        if spaces.read().len() > 1 {
            Pick { label: "People from", at: here().map(|space| space.to_string()).unwrap_or_default(), options: spaces.read().iter().map(|space| (space.id.to_string(), space.name.clone())).collect::<Vec<_>>(), onpick: move |to: String| at.set(to.parse().ok()) }
        }
        form { class: "find-person", onsubmit: find,
            input { r#type: "search", placeholder: "Someone's name", "aria-label": "Find someone", autocapitalize: "none", spellcheck: "false", maxlength: "320", value: "{search}", oninput: move |event| search.set(event.value()) }
            if !wanted.is_empty() && !exact {
                button { class: "wide", disabled: busy(), if busy() { "Looking…" } else { "Look for @{wanted}" } }
            }
        }
        div { class: "people",
            for person in others.into_iter().chain(listed.iter().cloned()) {
                Switch { key: "{person.id}", label: words::short(&person.name).to_owned(), on: chosen.read().iter().any(|there| there.id == person.id), onchange: move |on| {
                    let mut chosen = chosen.write();
                    chosen.retain(|there| there.id != person.id);
                    if on {
                        chosen.push(person.clone());
                    }
                } }
            }
            if listed.is_empty() && picked.is_empty() {
                p { class: "quiet", if wanted.is_empty() { "Type someone's name to write to them. You don't have to share a Space." } else { "Nobody in your Spaces by that name. Look for them on the whole server." } }
            }
        }
        if !picked.is_empty() {
            p { class: "quiet", role: "status", "To: {picked}" }
        }
    }
}

#[component]
pub fn NewDm() -> Element {
    let app = use_app();
    let chosen = use_signal(Vec::<Account>::new);
    let mut busy = use_signal(|| false);
    let start = move |_| async move {
        busy.set(true);
        let people = chosen.read().iter().map(|person| person.id).collect();
        if write_to(app, people).await {
            app.close();
        } else {
            busy.set(false);
        }
    };
    rsx! {
        Dialog { title: "New message", onclose: move |()| app.close(),
            div { class: "body",
                People { chosen, except: vec![] }
                if chosen.read().len() > 1 {
                    p { class: "quiet", "This makes a group. Up to 25 people fit in one." }
                }
                button { class: "main", disabled: busy() || chosen.read().is_empty(), onclick: start, "Write to them" }
            }
        }
    }
}

/// Who is in a DM, and how to be sure of them.
#[component]
pub fn DmPeople(space: Id) -> Element {
    let app = use_app();
    let place = use_memo(move || app.place(space));
    let mut checking = use_signal(|| None::<Id>);
    let digits = use_memo(move || {
        app.changed();
        checking().and_then(|person| app.client.read().as_ref().and_then(|handle| handle.0.compare(space, person)))
    });
    let name = use_signal(|| place.peek().as_ref().map(|place| place.space.name.clone()).unwrap_or_default());
    let (mut adding, chosen) = (use_signal(|| false), use_signal(Vec::<Account>::new));
    let Some((there, dm)) = place().and_then(|place| place.space.dm.clone().map(|dm| (place, dm))) else {
        return rsx! { Dialog { title: "Gone", onclose: move |()| app.close(), p { class: "body", "You aren't in this any more." } } };
    };
    let me = there.me.account;
    let rename = move |event: FormEvent| async move {
        event.prevent_default();
        if app.settle(Action::SpaceChange { space, name: Some(name().trim().into()), description: None, public: None }).await {
            app.say("Renamed for everyone in it.");
        }
    };
    let add = move |_| async move {
        let people = chosen.read().iter().map(|person| person.id).collect();
        if app.settle(Action::DmAdd { space, people }).await {
            app.close();
        }
    };
    let leave = Ask {
        title: "Leave this group?".into(),
        text: "You don't get what is written after this. The messages you have here go away too, and only someone in the group can add you again.".into(),
        yes: "Leave".into(),
        action: Action::SpaceLeave { space },
    };
    rsx! {
        Dialog { title: title(&there.space, me), onclose: move |()| app.close(),
            div { class: "body",
                p { class: "quiet", "Only these people can read what is written here." }
                ul { class: "things",
                    for person in dm.people.clone() {
                        li { key: "{person.id}",
                            Avatar { name: person.name.clone(), small: true }
                            To { at: At::Person(social::handle(&person.name, &social::home(app))), class: "who-wrote", b { {words::short(&person.name)} } small { "{person.name}" } }
                            if person.id == me {
                                small { "You" }
                            } else {
                                button { class: "link", "aria-expanded": if checking() == Some(person.id) { "true" } else { "false" }, onclick: move |_| checking.set(if checking() == Some(person.id) { None } else { Some(person.id) }), "Check it's them" }
                            }
                        }
                        if checking() == Some(person.id) {
                            li { key: "{person.id}-check", class: "check",
                                if let Some(digits) = digits() {
                                    code { class: "digits", "{digits}" }
                                    p { class: "quiet", "Read these numbers to each other, in person or on a call. {words::short(&person.name)} finds theirs in the same place. If they are the same, nobody is between you." }
                                } else {
                                    p { class: "quiet", "The numbers show once there is a connection and this device can open your messages." }
                                }
                            }
                        }
                    }
                }
                if !dm.pair {
                    if adding() {
                        People { chosen, except: dm.people.iter().map(|person| person.id).collect::<Vec<_>>() }
                        p { class: "quiet", "They can read what is written from now on, not what came before." }
                        button { class: "main", disabled: chosen.read().is_empty(), onclick: add, "Add them" }
                    } else {
                        button { class: "wide", onclick: move |_| adding.set(true), Icon { name: "invite" } "Add people" }
                    }
                    form { onsubmit: rename,
                        Field { label: "What the group is called", value: name, most: 100, hint: "The server can read this name. Without one, the people's names are shown." }
                        button { class: "wide", disabled: name().trim() == there.space.name, "Rename it" }
                    }
                    button { class: "link danger", onclick: move |_| app.show(Open::Ask(leave.clone())), "Leave this group" }
                }
            }
        }
    }
}

/// Above a DM's messages: someone in it has other keys than they had.
#[component]
pub fn Changed(space: Id) -> Element {
    let app = use_app();
    let changed = use_memo(move || app.look(|store| {
        let people = store.space(space)?.and_then(|space| space.dm).map(|dm| dm.people).unwrap_or_default();
        store.changed_keys(&people)
    }));
    let me = app.account().map(|account| account.id);
    rsx! {
        for person in changed().into_iter().filter(|person| Some(person.id) != me) {
            div { key: "{person.id}", class: "todo wide-one", role: "alert",
                p { b { {words::short(&person.name)} } " has new keys. That happens when someone loses all their devices and starts over. If you didn't expect it, check that it's them." }
                button { class: "link", onclick: move |_| app.show(Open::Dm(space)), "Check it's them" }
                button { class: "link", onclick: move |_| app.set(|store| store.keys_seen(person.id)), "OK" }
            }
        }
    }
}

/// The window for all of this person's own keys.
#[component]
pub fn KeysWindow() -> Element {
    let app = use_app();
    rsx! { Dialog { title: "Your message keys", onclose: move |()| app.close(), div { class: "body", Keys {} } } }
}

/// What opens the DMs: to unlock this device, to let another in, and the recovery key.
#[component]
pub fn Keys() -> Element {
    let privacy = use_privacy();
    let privacy = privacy();
    if !privacy.known {
        return rsx! { p { class: "quiet", "The server can't be reached, so nothing can be said about your keys now." } };
    }
    if !privacy.open {
        return rsx! { Unlock { backup: privacy.backup, code: privacy.code.clone() } };
    }
    rsx! {
        p { class: "quiet", "This device can open your direct messages." }
        for asking in privacy.asking.clone() {
            LetIn { key: "{asking.session}", asking }
        }
        Recover { backup: privacy.backup }
    }
}

#[component]
fn LetIn(asking: Asking) -> Element {
    let app = use_app();
    let code = use_signal(String::new);
    let Asking { session, at, .. } = asking;
    let give = move |event: FormEvent| {
        event.prevent_default();
        match app.now().is_some_and(|client| client.give(session, &code.peek())) {
            true => app.say("It can open your messages now."),
            false => app.say_bad("That isn't the code it shows."),
        }
    };
    rsx! {
        section { class: "codes",
            h3 { "{asking.app} wants to open your messages" }
            p { class: "quiet", "It asked {words::moment(at, now())}. If that wasn't you, don't type anything: sign it out under Devices in your settings, and change your password." }
            form { onsubmit: give,
                Field { label: "The code it shows", value: code, placeholder: "ABCDE-FGHJK" }
                button { class: "main", disabled: code.read().trim().is_empty(), "Let it in" }
            }
        }
    }
}

#[component]
fn Unlock(backup: bool, code: Option<String>) -> Element {
    let app = use_app();
    let written = use_signal(String::new);
    let mut sure = use_signal(|| false);
    let unlock = move |event: FormEvent| {
        event.prevent_default();
        match app.now().map(|client| client.recover(&written.peek())) {
            Some(Ok(true)) => app.say("Your messages are open on this device."),
            Some(Ok(false)) => app.say_bad("That isn't your recovery key. Check the words and their order."),
            _ => app.say_bad("This device has no room left to keep it."),
        }
    };
    let ask = move |_| {
        if app.now().is_none_or(|client| client.ask_devices().is_err()) {
            app.say_bad("This device has no room left to keep it.");
        }
    };
    let over = move |_| async move {
        let Some(client) = app.now() else { return };
        let Ok(Some(keys)) = client.start_over() else { return app.say_bad(words::why(Code::Unknown)) };
        // Kept here before the server knows of them.
        host::save_now(&client).await;
        // Words that were made for the old ones.
        let mut fresh = app.fresh;
        fresh.write().recovery = None;
        if app.ask("POST", "auth/keys/start-over", Some(json!(keys))).await.is_some() {
            app.say("You have new keys. Make a recovery key for them now.");
        }
    };
    rsx! {
        p { "Your direct messages are encrypted, and this device doesn't have the key yet." }
        if backup {
            form { onsubmit: unlock,
                Field { label: "Your recovery key", value: written, placeholder: "twelve words", hint: "The words you wrote down, in order." }
                button { class: "main", disabled: written.read().split_whitespace().count() < 12, "Open them" }
            }
            hr {}
        }
        h3 { "With another device of yours" }
        if let Some(code) = code {
            p { "Open Direct messages on a device that can read them. It says that this one is asking. Type this code there:" }
            code { class: "digits", "{code}" }
        } else {
            p { class: "quiet", "One that can already open your messages lets this one in." }
            button { class: "wide", onclick: ask, "Ask my other devices" }
        }
        hr {}
        h3 { "If you have neither" }
        if sure() {
            p { class: "wrong", "Your old messages can then never be opened again, on any device. The people you write to are told that your keys changed." }
            div { class: "row",
                button { class: "wide", onclick: move |_| sure.set(false), "Cancel" }
                button { class: "main danger", onclick: over, "Lose them and start over" }
            }
        } else {
            button { class: "link danger", onclick: move |_| sure.set(true), "Start over with new keys" }
        }
    }
}

/// The recovery key: twelve words, shown once. One of them is asked for, so that nobody clicks past it.
#[component]
fn Recover(backup: bool) -> Element {
    let app = use_app();
    let mut fresh = app.fresh;
    let made = use_memo(move || fresh.read().recovery.clone());
    let mut asked = use_signal(|| None::<usize>);
    let mut answer = use_signal(String::new);
    let make = move |_| {
        // The browser may otherwise clear what this device keeps when it runs out of room.
        page::call("persist", &[]);
        let Some(new) = app.now().and_then(|client| client.new_recovery()) else { return app.say_bad(words::why(Code::Unknown)) };
        fresh.write().recovery = Some((new.words.split(' ').map(str::to_owned).collect(), json!({ "sealed": new.sealed, "identity": new.identity })));
        asked.set(None);
        answer.set(String::new());
    };
    let check = move |event: FormEvent| async move {
        event.prevent_default();
        let (Some((words, body)), Some(at)) = (made(), asked()) else { return };
        if !answer.peek().trim().eq_ignore_ascii_case(&words[at]) {
            return app.say_bad("That isn't the word. Check what you wrote down.");
        }
        if app.ask("POST", "auth/keys/backup", Some(body)).await.is_some() {
            fresh.write().recovery = None;
            app.say("Your recovery key works from now on.");
        }
    };
    rsx! {
        h3 { "Recovery key" }
        if let Some((words, _)) = made() {
            section { class: "codes",
                if let Some(at) = asked() {
                    form { onsubmit: check,
                        Field { label: "What is word {at + 1}?", value: answer, focus: true }
                        div { class: "row",
                            button { class: "wide", r#type: "button", onclick: move |_| asked.set(None), "Show the words again" }
                            button { class: "main", disabled: answer.read().trim().is_empty(), "Turn it on" }
                        }
                    }
                } else {
                    p { "Write these twelve words down, in order, and keep them away from this device. They open your messages if you lose all your devices. Nobody can give them to you again." }
                    ol { class: "words", for word in words.clone() { li { code { "{word}" } } } }
                    div { class: "row",
                        button { class: "wide", onclick: move |_| { page::call("copy", &[json!(words.join(" "))]); app.say("Copied."); }, Icon { name: "copy" } "Copy them" }
                        button { class: "main", onclick: move |_| asked.set(Some((now() % 12) as usize)), "I have written them down" }
                    }
                    button { class: "link", onclick: move |_| fresh.write().recovery = None, "Don't use these" }
                }
            }
        } else if backup {
            p { class: "quiet", "You have one. With it and your account, someone can read all your direct messages, so keep it to yourself." }
            button { class: "wide", onclick: make, "Make a new one" }
            p { class: "quiet", "A new one takes the place of the old one." }
        } else {
            p { "You have none. If you lose all your devices, nobody can open your direct messages again, not even the server's owner." }
            button { class: "main", onclick: make, Icon { name: "key" } "Make a recovery key" }
        }
    }
}
