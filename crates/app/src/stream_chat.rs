//! The chat of the stream on the screen, from the core's `Room`. Only some of its lines are in the page: the
//! newest while someone follows along, and a stretch around where they are once they have scrolled up. `page.js`
//! (`keep`, which the message list uses too) holds the page still and says when an end is near.
use std::{rc::Rc, time::Duration};

use dioxus::prelude::*;
use purrlor_core::{Room, now, sleep, protocol::{Action, Code, Id, Line, MAX_LINE}};
use serde_json::json;

use crate::{
    card::Menu, page::{self, use_page}, social::{To, called, profile_of},
    state::{App, use_app}, ui::Icon, words,
};

/// Lines that are drawn more, or less, at a time.
const STEP: usize = 60;
/// The most that are in the page at once.
const MOST: usize = 240;

/// Which of the lines are drawn: the last `size` of them, or those from number `start` on.
fn window(numbers: impl ExactSizeIterator<Item = i64>, start: Option<i64>, size: usize) -> (usize, usize) {
    let many = numbers.len();
    match start {
        None => (many.saturating_sub(size), many),
        Some(start) => {
            let from = numbers.take_while(|n| *n < start).count();
            (from, (from + MOST).min(many))
        }
    }
}

/// Why something done in a chat didn't work.
fn why(code: Code) -> &'static str {
    match code {
        Code::HomeOffline => "The server can't be reached. Try again.",
        Code::Conflict => "The stream is over.",
        Code::Forbidden => "You aren't allowed to do that here.",
        code => words::why(code),
    }
}

/// Does something in the chat now, and says if it can't be done. It goes on if the line it was done to goes.
fn now_or_never(app: App, action: Action) {
    let Some(client) = app.now() else { return };
    dioxus::core::spawn_forever(async move {
        if let Err(code) = client.act_now(action).await {
            app.say_bad(why(code));
        }
    });
}

/// `muted` is for how long they can't write, or 0 for good, as of `asked`. `again` asks for the page anew.
#[component]
pub fn Chat(stream: Id, streamer: Id, moderator: bool, muted: Option<u64>, asked: i64, live: bool, room: Memo<Option<Rc<Room>>>, again: Callback<()>, sign_in: Option<EventHandler<()>>) -> Element {
    let app = use_app();
    let list = use_hook(|| format!("chat-{}", Id::new()));
    let mut start = use_signal(|| None::<i64>);
    let mut size = use_signal(|| STEP);
    let mut pinned = use_signal(|| true);
    // The newest line there was when they scrolled up.
    let mut seen = use_signal(|| 0_i64);
    let mut fetching = use_signal(|| false);
    let me = use_memo(move || app.account().map(|account| account.id));

    let room_now = room();
    let lines: &[Line] = room_now.as_ref().map_or(&[], |room| &room.lines);
    let (from, to) = window(lines.iter().map(|line| line.n), start(), size());
    let shown = lines[from..to].to_vec();
    let newest = lines.last().map_or(0, |line| line.n);
    let older_there = room_now.as_ref().is_some_and(|room| room.more);

    use_page("keep", list.clone(), move |news| {
        let Some(room) = room.peek().clone() else { return };
        let lines = &room.lines;
        let (from, to) = window(lines.iter().map(|line| line.n), *start.peek(), *size.peek());
        if let Some(now) = news["pinned"].as_bool() && now != *pinned.peek() {
            pinned.set(now);
            if now {
                start.set(None);
            } else {
                // What they are reading stays where it is while more comes.
                seen.set(lines.last().map_or(0, |line| line.n));
                start.set(lines.get(from).map(|line| line.n));
            }
        }
        match news["more"].as_str() {
            Some("older") if from > 0 => {
                if start.peek().is_none() {
                    let next = (*size.peek() + STEP).min(MOST);
                    size.set(next);
                } else {
                    start.set(lines.get(from.saturating_sub(STEP)).map(|line| line.n));
                }
            }
            Some("newer") if to < lines.len() => start.set(lines.get((from + STEP).min(lines.len() - 1)).map(|line| line.n)),
            _ => {}
        }
    });
    let older = move |_| {
        spawn(async move {
            let Some(client) = app.now() else { return };
            fetching.set(true);
            match client.older_lines().await {
                Ok(()) => {
                    // From the top of what has come.
                    let first = client.room().and_then(|room| room.lines.first().map(|line| line.n));
                    start.set(first);
                }
                Err(code) => app.say_bad(why(code)),
            }
            fetching.set(false);
        });
    };
    let to_newest = use_callback({
        let list = list.clone();
        move |()| {
            start.set(None);
            page::call("bottom", &[json!(list)]);
        }
    });
    let waiting = !pinned() && newest > seen();
    rsx! {
        section { class: "stream-chat", "aria-label": "Chat",
            div { class: "timeline",
                div { id: "{list}", class: "scroller", tabindex: "0", "data-first": if from == 0 { "true" } else { "false" }, "data-last": if to == lines.len() { "true" } else { "false" },
                    div { class: "rows", role: "log", "aria-label": "What people say", "aria-relevant": "additions",
                        if from == 0 && older_there {
                            button { class: "link older", r#type: "button", disabled: fetching(), onclick: older, "Show earlier messages" }
                        }
                        if lines.is_empty() {
                            p { class: "quiet nothing", if live { "Nobody has said anything yet." } else { "Nothing was said." } }
                        }
                        for line in shown {
                            Said { key: "{line.id}", mine: me() == Some(line.by.account), streamers: line.by.account == streamer, line, stream, moderator, again }
                        }
                    }
                }
                if waiting {
                    button { class: "jump", r#type: "button", onclick: move |_| to_newest.call(()), Icon { name: "down" } "New messages" }
                }
            }
            if !live {
                p { class: "composer closed", "The stream is over. Nobody can write any more." }
            } else if let Some(sign_in) = sign_in {
                p { class: "composer closed", button { class: "link", r#type: "button", onclick: move |_| sign_in.call(()), "Sign in" } " to write here." }
            } else if let Some(seconds) = muted {
                for key in [asked] {
                    Muted { key: "{key}", seconds, asked, again }
                }
            } else {
                Writing { stream, sent: to_newest, again }
            }
        }
    }
}

#[component]
fn Said(line: Line, mine: bool, streamers: bool, stream: Id, moderator: bool, again: Callback<()>) -> Element {
    let blocked = crate::people::use_blocked();
    let app = use_app();
    let person = line.by.clone();
    let (id, account) = (line.id, person.account);
    // The streamer can't be muted, and nobody mutes themselves.
    let mutable = moderator && !mine && !streamers;
    let mute = move |minutes: Option<u32>| now_or_never(app, Action::StreamMute { stream, account, minutes });
    let own = crate::faces::use_own_color(&person);
    let color = if own.is_empty() { format!("--name:hsl({} 65% var(--shade))", words::hue(&person.name)) } else { own };
    if blocked.read().contains(&line.by.name) {
        return rsx! {};
    }
    rsx! {
        div { class: "said", "data-n": "{line.n}",
            p {
                To { at: profile_of(app, &person), class: "name", b { style: "{color}", title: "{person.name}", {called(&person)} } }
                " "
                {crate::everyone::badges(app, &person.name)}
                if line.deleted {
                    span { class: "gone", "Deleted" }
                } else {
                    span { "{line.text}" }
                }
            }
            if !line.deleted && (mine || moderator) {
                Menu { label: "Options for this message", icon: "more",
                    button { class: "danger", r#type: "button", onclick: move |_| now_or_never(app, Action::StreamUnsay { stream, line: id }), "Delete" }
                    if mutable {
                        p { class: "quiet", "Muting also removes what they wrote here." }
                        button { r#type: "button", onclick: move |_| mute(Some(10)), "Mute for 10 minutes" }
                        button { r#type: "button", onclick: move |_| mute(Some(24 * 60)), "Mute for a day" }
                        button { r#type: "button", onclick: move |_| mute(None), "Mute for good" }
                    }
                }
            }
        }
    }
}

#[component]
fn Muted(seconds: u64, asked: i64, again: Callback<()>) -> Element {
    // Asked again when it is over.
    use_future(move || async move {
        if seconds > 0 {
            sleep(Duration::from_millis((asked + seconds as i64 * 1000 - now()).max(1000) as u64)).await;
            loop {
                again.call(());
                // Still here: there was no answer.
                sleep(Duration::from_secs(30)).await;
            }
        }
    });
    let text = if seconds == 0 { "You can't write in this streamer's chats.".to_owned() } else { format!("You can't write here for {}.", words::length(seconds as i64 * 1000)) };
    rsx! { p { class: "composer closed", "{text}" } }
}

#[component]
fn Writing(stream: Id, sent: Callback<()>, again: Callback<()>) -> Element {
    let app = use_app();
    let field = use_hook(|| format!("say-{}", Id::new()));
    let mut text = use_signal(String::new);
    let mut sending = use_signal(|| false);
    let mut failed = use_signal(|| None::<Code>);
    // What didn't get through, and its ID: tried again it is the same line, and never there twice.
    let mut unsure = use_hook(|| CopyValue::new(None::<(String, Id)>));
    let send = use_callback({
        let field = field.clone();
        move |()| {
            let written = text.peek().clone();
            let said = written.trim().to_owned();
            let Some(client) = app.now().filter(|_| !said.is_empty() && !*sending.peek()) else { return };
            let line = unsure.peek().as_ref().filter(|(was, _)| *was == said).map_or_else(Id::new, |(_, id)| *id);
            unsure.set(Some((said.clone(), line)));
            sending.set(true);
            let field = field.clone();
            spawn(async move {
                let done = client.act_now(Action::StreamSay { stream, line, text: said }).await;
                sending.set(false);
                match done {
                    Ok(()) => {
                        unsure.set(None);
                        failed.set(None);
                        // What they have typed since stays.
                        let left = text.peek().strip_prefix(&written).unwrap_or(&text.peek()).to_owned();
                        page::call("put", &[json!(field), json!(left)]);
                        text.set(left);
                        sent.call(());
                    }
                    Err(code) => {
                        failed.set(Some(code));
                        if code == Code::Forbidden {
                            again.call(());
                        }
                    }
                }
            });
        }
    });
    rsx! {
        form { class: "composer", onsubmit: move |event| { event.prevent_default(); send.call(()); },
            if let Some(code) = failed() {
                p { class: "wrong", role: "alert", "Not sent. {why(code)}" }
            }
            div { class: "box",
                input { id: "{field}", r#type: "text", maxlength: MAX_LINE as i64, placeholder: "Say something", "aria-label": "Say something", autocomplete: "off", enterkeyhint: "send",
                    oninput: move |event| text.set(event.value()),
                }
                button { class: "send", "aria-label": "Send", disabled: sending() || text.read().trim().is_empty(), Icon { name: "send" } }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_some_lines_are_drawn() {
        let numbers = |many: i64| (0..many).map(|n| n * 2);
        let of = |many: i64, start, size| window(numbers(many).collect::<Vec<_>>().into_iter(), start, size);
        assert_eq!(of(1000, None, STEP), (1000 - STEP, 1000));
        assert_eq!(of(10, None, STEP), (0, 10));
        // Scrolled up, what is above the first one stays out and newer ones are added below, up to a point.
        assert_eq!(of(1000, Some(200), STEP), (100, 100 + MOST));
        assert_eq!(of(130, Some(201), STEP), (101, 130));
        // Its line is gone from what is held.
        assert_eq!(of(10, Some(-5), STEP), (0, 10));
    }
}
