//! A channel: its messages and the box to write in.
use dioxus::prelude::*;
use purrlor_core::{Place, Shown, now, protocol::{Action, Channel, Id, MAX_TEXT, Message, Permission}, text::{self, Block, Span}};
use serde_json::json;

use crate::{page::{self, use_page}, shell::icon, state::{Ask, At, Open, color, may, use_app, use_crowd}, ui::{Avatar, Icon}, words};

/// Drawn before a channel shows. The rest comes once it is on the screen.
const FIRST: usize = 14;
/// How many messages are added in one go: more makes a phone miss a frame.
const STEP: usize = 4;
/// As many as are kept in the page. What is far from view is taken away again.
const MOST: usize = 160;
/// Where a channel starts that has no messages here yet.
const NONE_YET: i64 = i64::MAX;
/// Messages of one person within this time are drawn as one.
const TOGETHER: i64 = 5 * 60 * 1000;

/// What the parts of a channel's screen tell each other.
#[derive(Clone, Copy, PartialEq)]
struct Talk {
    space: Id,
    channel: Id,
    reply: Signal<Option<Id>>,
    editing: Signal<Option<Id>>,
    /// The message whose buttons show.
    chosen: Signal<Option<Id>>,
    /// Where in the channel the page is: from this number on,
    low: Signal<i64>,
    /// and up to before this one, or up to the newest.
    before: Signal<Option<i64>>,
    /// The first message after this number was new.
    mark: Signal<Option<i64>>,
}

impl Talk {
    fn list(&self) -> String {
        format!("list-{}", self.channel)
    }

    fn field(&self) -> String {
        format!("write-{}", self.channel)
    }

    fn to_newest(mut self) {
        let app = use_app_now();
        let low = app.now().and_then(|client| client.store(|store| store.step(self.channel, i64::MAX, FIRST, true)).ok().flatten());
        if self.before.peek().is_some() {
            self.low.set(low.unwrap_or(NONE_YET));
            self.before.set(None);
        }
        page::call("bottom", &[json!(self.list())]);
    }

    /// Shows one message, if this device has it.
    fn show(mut self, message: Id) {
        let app = use_app_now();
        let found = app.now().and_then(|client| {
            client.store(|store| {
                let Some(there) = store.message(message)? else { return Ok(None) };
                let low = store.step(self.channel, there.n, FIRST, true)?.unwrap_or(there.n);
                let last = store.step(self.channel, there.n, 2 * FIRST, false)?.unwrap_or(there.n);
                let more = store.step(self.channel, last, 1, false)?.is_some();
                Ok::<_, purrlor_core::Broken>(Some((there.n, low, more.then_some(last + 1))))
            }).ok().flatten()
        });
        let Some((n, low, before)) = found else { return app.say("That message is further back. Scroll up to find it.") };
        let drawn = n >= *self.low.peek() && self.before.peek().is_none_or(|before| n < before);
        if !drawn {
            self.low.set(low);
            self.before.set(before);
        }
        page::call("show", &[json!(self.list()), json!(format!("m-{message}"))]);
    }
}

/// The same as `use_app`, from an event and not while drawing.
fn use_app_now() -> crate::state::App {
    consume_context()
}

#[component]
pub fn Chat(space: Id, channel: Id) -> Element {
    let app = use_app();
    let place = use_memo(move || app.place(space));
    let badge = use_memo(move || app.channels(space).into_iter().find(|badge| badge.channel.id == channel));
    let talk = use_hook(|| {
        let first = app.now().and_then(|client| client.store(|store| store.step(channel, i64::MAX, FIRST, true)).ok().flatten());
        let counts = badge.peek().as_ref().map(|badge| badge.counts).unwrap_or_default();
        Talk {
            space, channel,
            reply: Signal::new(None),
            editing: Signal::new(None),
            chosen: Signal::new(None),
            low: Signal::new(first.unwrap_or(NONE_YET)),
            before: Signal::new(None),
            mark: Signal::new((counts.unread > 0).then_some(counts.read)),
        }
    });
    use_context_provider(|| talk);

    // The server sends a channel's messages for as long as it is open.
    use_effect(move || {
        if let Some(handle) = app.client.read().as_ref() {
            let _ = handle.0.open(space, channel);
        }
    });
    use_drop(move || {
        if let Some(client) = app.now() {
            let _ = client.close_channel(channel);
        }
    });
    use_effect(move || {
        let name = badge.read().as_ref().map(|badge| format!("#{} · Purrlor", badge.channel.name));
        page::call("title", &[json!(name.unwrap_or("Purrlor".into()))]);
    });

    let (Some(there), Some(badge)) = (place(), badge()) else { return rsx! { main { class: "chat" } } };
    let Channel { name, topic, kind, rules, slowmode, .. } = badge.channel.clone();
    let mut members = app.members;
    rsx! {
        main { class: "chat", "aria-label": "{name}",
            header {
                if (app.narrow)() {
                    button { class: "plain", "aria-label": "Back to the channels", onclick: move |_| app.go(At::Space(space, None)), Icon { name: "back" } }
                }
                h2 { Icon { name: icon(&kind, &rules, space) } "{name}" }
                p { class: "topic", title: "{topic}", "{topic}" }
                button { class: "plain", title: "Members", "aria-label": "Members", "aria-pressed": if members() { "true" } else { "false" }, onclick: move |_| members.toggle(), Icon { name: "people" } }
            }
            Timeline { space, channel, name: name.clone() }
            Composer { space, channel, name: name.clone(), slowmode, allowed: may(&there, Permission::MessageSend, Some(&badge.channel)), timeout: there.me.timeout }
        }
    }
}

/// A message and how it is drawn next to the ones around it.
#[derive(Debug, Clone, PartialEq)]
struct Line {
    shown: Shown,
    /// Right after another by the same person, so without the name.
    follows: bool,
    /// The first of a day.
    day: Option<String>,
    /// The first new one.
    new: bool,
}

fn lines(all: Vec<Shown>, first: bool, mark: Option<i64>) -> Vec<Line> {
    let today = words::day(now());
    let mut lines: Vec<Line> = Vec::with_capacity(all.len());
    for shown in all {
        let message = &shown.message;
        let before = lines.last().map(|line| &line.shown.message);
        let day = words::day(message.at);
        let new_day = before.map_or(first, |before| words::day(before.at) != day);
        // What isn't sent yet has no number, and is one's own.
        let new = mark.is_some_and(|mark| message.n > mark && before.is_some_and(|before| before.n <= mark && before.n > 0));
        let near = before.is_some_and(|before| before.by == message.by && !before.deleted && (0..TOGETHER).contains(&(message.at - before.at)));
        let follows = near && !new_day && !new && message.reply.is_none();
        lines.push(Line { follows, day: new_day.then(|| words::day_name(day, today)), new, shown });
    }
    lines
}

#[component]
fn Timeline(space: Id, channel: Id, name: String) -> Element {
    let app = use_app();
    let talk = use_context::<Talk>();
    let (mut low, mut before, mut mark, mut chosen) = (talk.low, talk.before, talk.mark, talk.chosen);
    let mut pinned = use_signal(|| true);
    // The page wants older messages that aren't here yet.
    let mut wants = use_signal(|| false);

    // What is held, and whether nothing comes before what is drawn.
    let all = use_memo(move || app.look(|store| store.window(channel, low(), before())));
    let known = use_memo(move || {
        let from = all.read().iter().map(|shown| shown.message.n).find(|n| *n > 0).unwrap_or(i64::MAX);
        app.look(|store| {
            let held = store.held(channel)?.unwrap_or_default();
            Ok((held.have > 0, held.start && store.step(channel, from, 1, true)?.is_none()))
        })
    });
    let shown = use_memo(move || lines(all(), known().1, mark()));

    // The first ones have come.
    use_effect(move || {
        if low() == NONE_YET && let Some(n) = app.look(|store| store.step(channel, i64::MAX, FIRST, true)) {
            low.set(n);
        }
    });

    let mut older = move || {
        let Some(client) = app.now() else { return };
        let numbers: Vec<i64> = all.peek().iter().map(|shown| shown.message.n).filter(|n| *n > 0).collect();
        let from = numbers.first().copied().unwrap_or(i64::MAX);
        match client.store(|store| store.step(channel, from, STEP, true)) {
            Ok(Some(n)) => {
                wants.set(false);
                if numbers.len() + STEP > MOST {
                    before.set(Some(numbers[numbers.len() - STEP]));
                }
                low.set(n);
            }
            _ => {
                if !*wants.peek() {
                    wants.set(true);
                }
                let _ = client.older(space, channel);
            }
        }
    };
    let mut newer = move || {
        let Some(client) = app.now() else { return };
        let numbers: Vec<i64> = all.peek().iter().map(|shown| shown.message.n).filter(|n| *n > 0).collect();
        let from = numbers.last().copied().unwrap_or(0);
        let next = client.store(|store| {
            let Some(n) = store.step(channel, from, STEP, false)? else { return Ok(None) };
            Ok::<_, purrlor_core::Broken>(store.step(channel, n, 1, false)?.map(|_| n + 1))
        });
        if numbers.len() + STEP > MOST {
            low.set(numbers[STEP]);
        }
        before.set(next.unwrap_or_default());
    };
    use_page("keep", talk.list(), move |news| {
        if let Some(now) = news["pinned"].as_bool() {
            pinned.set(now);
        }
        match news["more"].as_str() {
            Some("older") => older(),
            Some("newer") => newer(),
            _ => {}
        }
    });
    // They have come, or there is a connection now to ask on.
    use_effect(move || {
        app.changed();
        if wants() && !known().1 {
            older();
        }
    });
    // A long talk while someone watches would fill the page.
    use_effect(move || {
        let all = all.read();
        if pinned() && before().is_none() && all.len() > MOST + 40 && let Some(first) = all.get(all.len() - MOST).filter(|first| first.message.n > 0) {
            low.set(first.message.n);
        }
    });

    // Read is what someone had in front of them.
    use_effect(move || {
        let counts = app.look(|store| store.channels(space)).into_iter().find(|badge| badge.channel.id == channel).map(|badge| badge.counts).unwrap_or_default();
        if (app.looking)() && pinned() && before().is_none() && known().0 && counts.unread > 0 {
            app.act(Action::Read { space, channel, n: counts.last });
        }
    });
    // Back at the page: the line goes to where they left off.
    let mut looked = use_signal(|| true);
    use_effect(move || {
        let looking = (app.looking)();
        if looking != *looked.peek() {
            looked.set(looking);
            let counts = app.now().and_then(|client| client.channels(space).ok()).and_then(|all| all.into_iter().find(|badge| badge.channel.id == channel)).map(|badge| badge.counts).unwrap_or_default();
            if looking && counts.unread > 0 {
                mark.set(Some(counts.read));
            }
        }
    });

    let (loaded, first) = known();
    rsx! {
        div { class: "timeline",
            div { id: talk.list(), class: "scroller", tabindex: "0", role: "log", "aria-label": "Messages in {name}", "data-first": "{first}", "data-last": "{before().is_none()}",
                onmouseleave: move |_| chosen.set(None),
                div { class: "rows",
                    if first {
                        div { class: "start", h3 { "#{name}" } p { "This is where the channel starts." } }
                    } else if !loaded && shown.read().is_empty() {
                        div { class: "start", p { "Loading…" } }
                    }
                    for line in shown() {
                        Row { key: "{line.shown.message.id}", line }
                    }
                }
            }
            if !pinned() || before().is_some() {
                button { class: "jump", onclick: move |_| talk.to_newest(), Icon { name: "down" } "To the newest" }
            }
        }
    }
}

#[component]
fn Row(line: Line) -> Element {
    let talk = use_context::<Talk>();
    let app = use_app();
    let crowd = use_crowd();
    let Line { shown: Shown { message, sending, failed, pending }, follows, day, new } = line;
    let id = message.id;
    let by = use_hook(|| message.by.clone());
    let color = use_memo(move || crowd.read().0.get(&by).and_then(|member| color(&app.place(talk.space)?, member)));
    let editing = use_memo(move || *talk.editing.read() == Some(id));
    let on = use_memo(move || *talk.chosen.read() == Some(id));
    let mut chosen = talk.chosen;
    let account = crowd.read().0.get(&message.by).map(|member| member.account);
    let retry = move |_| drop(pending.zip(app.now()).map(|(seq, client)| client.retry(seq)));
    let discard = move |_| drop(pending.zip(app.now()).map(|(seq, client)| client.drop_unsent(seq)));
    rsx! {
        div { class: "line",
            if let Some(day) = day {
                div { class: "day", role: "separator", span { "{day}" } }
            }
            if new {
                div { class: "new", role: "separator", span { "New" } }
            }
            div {
                id: "m-{id}",
                class: if follows { "row follows" } else { "row" },
                "data-sending": if sending { "true" },
                "data-failed": if failed.is_some() { "true" },
                "data-on": if on() { "true" },
                onmouseover: move |_| if *chosen.peek() != Some(id) { chosen.set(Some(id)) },
                onclick: move |_| chosen.set(Some(id)),
                if let Some(reply) = message.reply {
                    Quoted { message: reply }
                }
                if !follows {
                    span { class: "face", Avatar { name: message.by.clone() } }
                    div { class: "head",
                        button { class: "name", title: "{message.by}", style: color().map(|color| format!("--name:{color}")), disabled: account.is_none(), onclick: move |_| if let Some(account) = account { app.show(Open::Member(talk.space, account)) }, {words::short(&message.by)} }
                        time { {words::clock(message.at)} }
                    }
                } else {
                    time { class: "side", {words::clock(message.at)} }
                }
                if message.deleted {
                    p { class: "text gone", "Deleted" }
                } else if editing() {
                    Editor { message: message.clone() }
                } else {
                    Text { text: message.text.clone(), edited: message.edited }
                }
                if let Some(code) = failed {
                    p { class: "failed", role: "alert", Icon { name: "warn" } "Not sent. {words::why(code)}"
                        button { class: "link", onclick: retry, "Try again" }
                        button { class: "link", onclick: discard, "Drop it" }
                    }
                }
                if on() && !message.deleted && message.n > 0 && !editing() {
                    Tools { message: message.clone() }
                }
            }
        }
    }
}

/// The message a reply is to, in one line.
#[component]
fn Quoted(message: Id) -> Element {
    let app = use_app();
    let talk = use_context::<Talk>();
    let found = use_memo(move || app.look(|store| store.message(message)));
    rsx! {
        button { class: "quoted", onclick: move |_| talk.show(message), Icon { name: "reply" }
            if let Some(Message { by, text, deleted, .. }) = found() {
                b { {words::short(&by)} }
                span { if deleted { "Deleted" } else { {text::plain(&text).chars().take(120).collect::<String>()} } }
            } else {
                span { "An earlier message" }
            }
        }
    }
}

/// What can be done with a message.
#[component]
fn Tools(message: Message) -> Element {
    let app = use_app();
    let talk = use_context::<Talk>();
    let (mut reply, mut editing) = (talk.reply, talk.editing);
    let Talk { space, channel, .. } = talk;
    let id = message.id;
    let mine = app.account().is_some_and(|account| account.name == message.by);
    let place = app.place(space);
    let there = app.channels(space).into_iter().find(|badge| badge.channel.id == channel).map(|badge| badge.channel);
    let can = |permission| place.as_ref().is_some_and(|place: &Place| may(place, permission, there.as_ref()));
    let ask = Ask { title: "Delete this message?".into(), text: "It is gone for everyone, and can't be brought back.".into(), yes: "Delete it".into(), action: Action::MessageDelete { space, channel, message: id } };
    rsx! {
        div { class: "tools", role: "toolbar", "aria-label": "This message",
            if can(Permission::MessageSend) {
                button { title: "Reply", "aria-label": "Reply", onclick: move |_| { reply.set(Some(id)); page::call("focus", &[json!(talk.field())]); }, Icon { name: "reply" } }
            }
            button { title: "Copy the text", "aria-label": "Copy the text", onclick: move |_| { page::call("copy", &[json!(message.text)]); app.say("Copied."); }, Icon { name: "copy" } }
            if mine && can(Permission::MessageSend) {
                button { title: "Edit", "aria-label": "Edit", onclick: move |_| editing.set(Some(id)), Icon { name: "pencil" } }
            }
            if mine || can(Permission::MessageDelete) {
                button { class: "danger", title: "Delete", "aria-label": "Delete", onclick: move |_| app.show(Open::Ask(ask.clone())), Icon { name: "trash" } }
            }
        }
    }
}

#[component]
fn Text(text: String, edited: bool) -> Element {
    let blocks = text::parse(&text);
    let (last, ends_in_text) = (blocks.len().saturating_sub(1), matches!(blocks.last(), Some(Block::Text(_))));
    rsx! {
        div { class: "text",
            for (at, block) in blocks.into_iter().enumerate() {
                match block {
                    Block::Text(spans) => rsx! { p { Spans { spans } if edited && at == last { small { " edited" } } } },
                    Block::Quote(spans) => rsx! { blockquote { Spans { spans } } },
                    Block::List(items) => rsx! { ul { for spans in items { li { Spans { spans } } } } },
                    Block::Code { text, .. } => rsx! { pre { code { "{text}" } } },
                }
            }
            if edited && !ends_in_text {
                small { "edited" }
            }
        }
    }
}

#[component]
fn Spans(spans: Vec<Span>) -> Element {
    rsx! {
        for span in spans {
            match span {
                Span::Text(text) => rsx! { "{text}" },
                Span::Bold(spans) => rsx! { b { Spans { spans } } },
                Span::Italic(spans) => rsx! { i { Spans { spans } } },
                Span::Strike(spans) => rsx! { s { Spans { spans } } },
                Span::Spoiler(spans) => rsx! { Spoiler { spans } },
                Span::Code(text) => rsx! { code { "{text}" } },
                Span::Link { to, text } => rsx! { a { href: "{to}", title: "{to}", target: "_blank", rel: "noopener noreferrer nofollow", Spans { spans: text } } },
                Span::Break => rsx! { br {} },
            }
        }
    }
}

#[component]
fn Spoiler(spans: Vec<Span>) -> Element {
    let mut open = use_signal(|| false);
    if open() {
        return rsx! { span { class: "spoiler open", Spans { spans } } };
    }
    // What is hidden isn't in the page either, so a screen reader doesn't give it away.
    rsx! { button { class: "spoiler", "aria-label": "Show the spoiler", onclick: move |_| open.set(true), "spoiler" } }
}

/// Whether this key press means "done": Enter, but not while an input method is still making a letter of it.
fn done(event: &KeyboardEvent, narrow: bool) -> bool {
    event.key() == Key::Enter && !event.modifiers().shift() && !event.is_composing() && !narrow
}

#[component]
fn Editor(message: Message) -> Element {
    let app = use_app();
    let talk = use_context::<Talk>();
    let mut editing = talk.editing;
    let (id, old) = (message.id, message.text.clone());
    let field = format!("edit-{id}");
    let mut text = use_signal(|| message.text.clone());
    let save = use_callback(move |()| {
        let new = text.peek().trim().to_owned();
        if !new.is_empty() && new != old {
            app.act(Action::MessageEdit { space: talk.space, channel: talk.channel, message: id, text: new });
        }
        editing.set(None);
        page::call("focus", &[json!(talk.field())]);
    });
    let first = message.text.clone();
    use_effect({
        let field = field.clone();
        move || page::call("fill", &[json!(field), json!(first)])
    });
    rsx! {
        div { class: "editor",
            textarea { id: "{field}", rows: 1, maxlength: MAX_TEXT as i64, "aria-label": "Edit the message",
                oninput: {
                    let field = field.clone();
                    move |event: FormEvent| { text.set(event.value()); page::call("grow", &[json!(field)]); }
                },
                onkeydown: move |event| {
                    if done(&event, (app.narrow)()) {
                        event.prevent_default();
                        save.call(());
                    } else if event.key() == Key::Escape {
                        editing.set(None);
                    }
                },
            }
            div { class: "row",
                button { class: "link", onclick: move |_| editing.set(None), "Cancel" }
                button { class: "link", onclick: move |_| save.call(()), "Save" }
            }
        }
    }
}

#[component]
fn Composer(space: Id, channel: Id, name: String, slowmode: u32, allowed: bool, timeout: i64) -> Element {
    let app = use_app();
    let talk = use_context::<Talk>();
    let (mut reply, mut editing, mut mark) = (talk.reply, talk.editing, talk.mark);
    let draft = format!("draft {channel}");
    let mut text = use_signal(|| app.note(&draft).unwrap_or_default());
    let field = talk.field();
    use_effect({
        let field = field.clone();
        move || page::call("fill", &[json!(field), json!(*text.peek())])
    });
    let send = use_callback({
        let (field, draft) = (field.clone(), draft.clone());
        move |()| {
            let now = text.peek().trim().to_owned();
            if now.is_empty() || now.chars().count() > MAX_TEXT {
                return;
            }
            app.act(Action::MessageSend { space, channel, message: Id::new(), text: now, reply: reply.take() });
            text.set(String::new());
            app.set_note(&draft, "");
            page::call("fill", &[json!(field), json!("")]);
            mark.set(None);
            talk.to_newest();
        }
    });
    let left = MAX_TEXT as i64 - text.read().chars().count() as i64;
    if !allowed {
        let until = (timeout > now()).then(|| words::moment(timeout, now()));
        return rsx! {
            p { class: "composer closed",
                if let Some(until) = until { "You are timed out until {until}. You can read." } else { "You can read here, but not write." }
            }
        };
    }
    rsx! {
        form { class: "composer", onsubmit: move |event| { event.prevent_default(); send.call(()); },
            if let Some(message) = reply() {
                div { class: "replying", Quoted { message } button { class: "plain", r#type: "button", "aria-label": "Don't reply", onclick: move |_| reply.set(None), Icon { name: "close" } } }
            }
            div { class: "box",
                textarea { id: "{field}", rows: 1, placeholder: "Message #{name}", "aria-label": "Message #{name}", autocomplete: "off",
                    oninput: {
                        let (field, draft) = (field.clone(), draft.clone());
                        move |event: FormEvent| {
                            app.set_note(&draft, &event.value());
                            text.set(event.value());
                            page::call("grow", &[json!(field)]);
                        }
                    },
                    onkeydown: move |event| {
                        if done(&event, (app.narrow)()) {
                            event.prevent_default();
                            send.call(());
                        } else if event.key() == Key::Escape {
                            reply.set(None);
                        } else if event.key() == Key::ArrowUp && text.peek().is_empty() {
                            // The last thing one wrote, to put right.
                            let mine = app.account().map(|account| account.name).unwrap_or_default();
                            let last = app.now().and_then(|client| client.messages(channel, None, 50).ok()).and_then(|all| all.into_iter().rev().find(|shown| shown.message.by == mine && shown.message.n > 0 && !shown.message.deleted));
                            if let Some(last) = last {
                                event.prevent_default();
                                editing.set(Some(last.message.id));
                            }
                        }
                    },
                }
                if left < 500 {
                    small { class: if left < 0 { "left over" } else { "left" }, "{left}" }
                }
                button { class: "send", "aria-label": "Send", disabled: text.read().trim().is_empty() || left < 0, Icon { name: "send" } }
            }
            if slowmode > 0 {
                small { class: "slow", "Slowmode: one message every {words::length(i64::from(slowmode) * 1000)}. What you write sooner is sent when it can be." }
            }
        }
    }
}
