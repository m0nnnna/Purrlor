//! A channel: its messages and the box to write in.
use std::rc::Rc;

use dioxus::prelude::*;
use purrlor_core::{Place, Shown, now, protocol::{Action, Channel, Id, Kind, MAX_FILES, MAX_TEXT, Level, Message, Permission}, text::{self, Block, Span}};
use serde_json::json;

use crate::{
    call::{CallBar, Stage, use_calls}, dms, embeds::Embeds, emotes::{self, Drawn, Emotes, Picker, Suggestions}, files::{self, Files},
    mentions::{self, Marks, Offers}, page::{self, use_page}, shell::icon, state::{Ask, At, Found, Open, color, may, use_app, use_crowd}, ui::{Avatar, Icon}, upload::use_uploads, words,
};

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
    /// It is a DM.
    dm: bool,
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
    /// The first and last number drawn from the middle of the channel, while it is shown from there.
    was: CopyValue<Option<(i64, i64)>>,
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
        let away = self.was.write().take().is_some();
        if let Some(client) = app.now().filter(|client| client.past(self.channel).ok().flatten().is_some()) {
            client.leave_past();
        }
        if away || self.before.peek().is_some() {
            self.low.set(low.unwrap_or(NONE_YET));
            self.before.set(None);
        }
        page::call("bottom", &[json!(self.list())]);
    }

    /// Shows one message. If this device doesn't hold that part of the channel, the server is asked for it.
    fn show(mut self, message: Id) {
        let app = use_app_now();
        let found = app.now().and_then(|client| {
            client.store(|store| {
                let Some(there) = store.message(message)? else { return Ok(None) };
                let held = store.held(self.channel)?.unwrap_or_default();
                let low = store.step(self.channel, there.n, FIRST, true)?.unwrap_or(there.n);
                let last = store.step(self.channel, there.n, 2 * FIRST, false)?.unwrap_or(there.n);
                let more = store.step(self.channel, last, 1, false)?.is_some();
                let whole = held.start || (held.have > 0 && there.n >= held.low);
                Ok::<_, purrlor_core::Broken>(Some((there.n, low, more.then_some(last + 1), whole)))
            }).ok().flatten()
        });
        let Some((n, low, before, whole)) = found else { return app.say("That message can't be opened here.") };
        let drawn = app.now().is_some_and(|client| client.past(self.channel).ok().flatten().is_some_and(|(all, _, _)| all.iter().any(|shown| shown.message.id == message)));
        if !drawn {
            if !whole {
                return self.go_to(Found { channel: self.channel, message, n, asked: false });
            }
            self.was.set(None);
            if let Some(client) = app.now() {
                client.leave_past();
            }
            if n < *self.low.peek() || self.before.peek().is_some_and(|before| n >= before) {
                self.low.set(low);
                self.before.set(before);
            }
        }
        page::call("show", &[json!(self.list()), json!(format!("m-{message}"))]);
    }

    fn go_to(self, found: Found) {
        let mut goto = use_app_now().goto;
        goto.set(Some(found));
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
            dm: app.look(|store| store.dm(space)).is_some(),
            reply: Signal::new(None),
            editing: Signal::new(None),
            chosen: Signal::new(None),
            low: Signal::new(first.unwrap_or(NONE_YET)),
            before: Signal::new(None),
            mark: Signal::new((counts.unread > 0).then_some(counts.read)),
            was: CopyValue::new(None),
        }
    });
    use_context_provider(|| talk);
    let emotes = use_memo(move || app.look(|store| store.emotes(space)));
    use_context_provider(|| Emotes(emotes));

    // The server sends a channel's messages for as long as it is open.
    use_effect(move || {
        if let Some(handle) = app.client.read().as_ref() {
            let _ = handle.0.open(space, channel);
        }
    });
    use_drop(move || {
        // Someone who went elsewhere before they got there isn't taken there later.
        let mut goto = app.goto;
        if goto.peek().is_some_and(|found| found.channel == channel) {
            goto.set(None);
        }
        if let Some(client) = app.now() {
            client.leave_past();
            let _ = client.close_channel(channel);
        }
    });
    let (Some(there), Some(badge)) = (place(), badge()) else { return rsx! { main { class: "chat" } } };
    let Channel { mut name, topic, kind, rules, slowmode, .. } = badge.channel.clone();
    let dm = there.space.dm.clone();
    if dm.is_some() {
        name = dms::title(&there.space, there.me.account);
    }
    let bell: &'static str = if badge.level == Level::Nothing { "bell-off" } else { "bell" };
    let mut members = app.members;
    let calls = use_calls();
    // On a phone there is room for the call or for the messages.
    let written = use_signal(|| !*app.narrow.peek());
    let voice = kind == Kind::Voice;
    rsx! {
        main { class: "chat", "aria-label": "{name}",
            // The lists, where the call is shown otherwise, aren't on the screen.
            if (app.narrow)() && !calls.is_in(channel) {
                CallBar {}
            }
            header {
                if (app.narrow)() {
                    button { class: "plain", "aria-label": if talk.dm { "Back to the list" } else { "Back to the channels" }, onclick: move |_| app.go(if talk.dm { At::Dms } else { At::Space(space, None) }), Icon { name: "back" } }
                }
                h2 { Icon { name: if talk.dm { "lock" } else { icon(&kind, &rules, space) } } span { "{name}" } }
                p { class: "topic", title: "{topic}", "{topic}" }
                // The server can't look through what it can't read.
                if !talk.dm {
                    button { class: "plain", title: "Search this channel", "aria-label": "Search this channel", onclick: move |_| app.show(Open::Search(space, Some(channel))), Icon { name: "search" } }
                }
                button { class: "plain", title: "Notifications", "aria-label": "Notifications", onclick: move |_| app.show(Open::Notify(space, channel)), Icon { name: bell } }
                if talk.dm {
                    button { class: "plain", title: "Who is in this", "aria-label": "Who is in this", onclick: move |_| app.show(Open::Dm(space)), Icon { name: "people" } }
                } else {
                    button { class: "plain", title: "Members", "aria-label": "Members", "aria-pressed": if members() { "true" } else { "false" }, onclick: move |_| members.toggle(), Icon { name: "people" } }
                }
            }
            if voice {
                Stage { space, channel, chat: written }
            }
            if talk.dm {
                dms::Changed { space }
            }
            if !voice || written() || !calls.is_in(channel) {
                Timeline { space, channel, name: name.clone() }
                Composer { space, channel, name: name.clone(), slowmode, allowed: may(&there, Permission::MessageSend, Some(&badge.channel)), attach: may(&there, Permission::MessageFiles, Some(&badge.channel)), timeout: there.me.timeout }
            }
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

    // The middle of the channel, when someone was taken there.
    let past = use_memo(move || {
        app.changed();
        app.now().and_then(|client| client.past(channel).ok().flatten()).filter(|(all, _, _)| !all.is_empty())
    });
    let mut was = talk.was;
    // What is held, and whether nothing comes before what is drawn.
    let all = use_memo(move || {
        let (low, before) = (low(), before());
        if let Some((all, _, _)) = past() {
            let numbers = || all.iter().map(|shown| shown.message.n).filter(|n| *n > 0);
            was.set(numbers().next().zip(numbers().next_back()));
            return all;
        }
        // It has just become one stretch with what is stored: the same rows stay.
        let left = *was.peek();
        app.look(|store| match left {
            Some((first, last)) => {
                let before = store.step(channel, last, 1, false)?.map(|_| last + 1);
                store.window(channel, first, before)
            }
            None => store.window(channel, low, before),
        })
    });
    // And then the window in the store is where the page is.
    use_effect(move || {
        if past().is_none() && let Some((first, last)) = was.write().take() {
            let next = app.now().and_then(|client| client.store(|store| store.step(channel, last, 1, false)).ok().flatten());
            low.set(first);
            before.set(next.map(|_| last + 1));
        }
    });
    // Someone was taken to a message.
    use_effect(move || {
        app.changed();
        let Some(found) = (app.goto)().filter(|found| found.channel == channel) else { return };
        let Some(client) = app.now() else { return };
        let mut goto = app.goto;
        if !found.asked {
            let whole = client.store(|store| {
                let held = store.held(channel)?.unwrap_or_default();
                Ok::<_, purrlor_core::Broken>(store.message(found.message)?.is_some() && (held.start || (held.have > 0 && found.n >= held.low)))
            });
            if whole.unwrap_or_default() {
                goto.set(None);
                talk.show(found.message);
            } else if client.jump(space, channel, found.n) {
                goto.set(Some(Found { asked: true, ..found }));
            }
        } else {
            match client.past(channel).ok().flatten() {
                Some((all, _, _)) if all.is_empty() => {}
                Some(_) => {
                    goto.set(None);
                    page::call("show", &[json!(talk.list()), json!(format!("m-{}", found.message))]);
                }
                None => {
                    goto.set(None);
                    talk.show(found.message);
                }
            }
        }
    });
    let known = use_memo(move || {
        if let Some((_, start, _)) = past() {
            return (true, start);
        }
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

    let ends = use_memo(move || past().map_or_else(|| before().is_none(), |(_, _, end)| end));
    let mut older = move || {
        let Some(client) = app.now() else { return };
        if past.peek().is_some() {
            client.past_more(true);
            return;
        }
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
        if past.peek().is_some() {
            client.past_more(false);
            return;
        }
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
        if pinned() && past().is_none() && before().is_none() && all.len() > MOST + 40 && let Some(first) = all.get(all.len() - MOST).filter(|first| first.message.n > 0) {
            low.set(first.message.n);
        }
    });

    // Read is what someone had in front of them.
    use_effect(move || {
        let counts = app.look(|store| store.channels(space)).into_iter().find(|badge| badge.channel.id == channel).map(|badge| badge.counts).unwrap_or_default();
        if (app.looking)() && pinned() && past().is_none() && before().is_none() && known().0 && counts.unread > 0 {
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
            div { id: talk.list(), class: "scroller", tabindex: "0", role: "log", "aria-label": "Messages in {name}", "data-first": "{first}", "data-last": "{ends}",
                onmouseleave: move |_| chosen.set(None),
                div { class: "rows",
                    if first {
                        if talk.dm {
                            div { class: "start", h3 { "{name}" } p { "This is where it starts. Only the people in it can read what is written here." } }
                        } else {
                            div { class: "start", h3 { "#{name}" } p { "This is where the channel starts." } }
                        }
                    } else if !loaded && shown.read().is_empty() {
                        div { class: "start", p { "Loading…" } }
                    }
                    for line in shown() {
                        Row { key: "{line.shown.message.id}", line }
                    }
                }
            }
            if !pinned() || !ends() {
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
    let Line { shown: Shown { message, sending, failed, pending, doubt }, follows, day, new } = line;
    let id = message.id;
    let closed = is_closed(&message);
    let by = use_hook(|| message.by.clone());
    let color = use_memo(move || crowd.read().0.get(&by).and_then(|member| color(&app.place(talk.space)?, member)));
    let editing = use_memo(move || *talk.editing.read() == Some(id));
    let on = use_memo(move || *talk.chosen.read() == Some(id));
    let mut chosen = talk.chosen;
    let account = crowd.read().0.get(&message.by).map(|member| member.account);
    let me = app.account().map(|account| account.name).unwrap_or_default();
    let mine = me == message.by;
    // What it mentions, with what that is drawn by.
    let marks = (!message.mentions.is_empty()).then(|| app.place(talk.space)).flatten().map(|place| Rc::new(Marks {
        mentions: message.mentions.clone(),
        roles: place.roles.iter().map(|role| (role.name.clone(), role.id)).collect(),
        me: me.clone(),
        mine: place.me.roles,
    }));
    let mentioned = !mine && !message.deleted && marks.as_ref().is_some_and(|marks| marks.mentions.is_for(&me, &marks.mine));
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
                "data-mentioned": if mentioned { "true" },
                onmouseover: move |_| if *chosen.peek() != Some(id) { chosen.set(Some(id)) },
                onclick: move |_| chosen.set(Some(id)),
                if let Some(reply) = message.reply {
                    Quoted { message: reply }
                }
                if !follows {
                    span { class: "face", Avatar { name: message.by.clone() } }
                    div { class: "head",
                        button { class: "name", title: "{message.by}", style: color().map(|color| format!("--name:{color}")), disabled: account.is_none(), onclick: move |_| if let Some(account) = account { app.show(if talk.dm { Open::Dm(talk.space) } else { Open::Member(talk.space, account) }) }, {words::short(&message.by)} }
                        time { {words::clock(message.at)} }
                    }
                } else {
                    time { class: "side", {words::clock(message.at)} }
                }
                if message.deleted {
                    p { class: "text gone", "Deleted" }
                } else if closed {
                    p { class: "text gone", "This device can't open this message." }
                } else if editing() {
                    Editor { message: message.clone() }
                } else {
                    if !message.text.is_empty() {
                        Text { text: message.text.clone(), edited: message.edited, marks }
                    }
                    if !message.files.is_empty() {
                        Files { files: message.files.clone() }
                    }
                    if !message.embeds.is_empty() {
                        Embeds { space: talk.space, channel: talk.channel, message: id, embeds: message.embeds.clone(), mine }
                    }
                }
                if doubt {
                    p { class: "failed", Icon { name: "warn" } "The key this was signed with isn't known to be {words::short(&message.by)}'s. It may be from someone else."
                        button { class: "link", onclick: move |_| app.show(Open::Dm(talk.space)), "Check it's them" }
                    }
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

/// Whether it is encrypted and this device couldn't open it.
fn is_closed(message: &Message) -> bool {
    message.secret.as_ref().is_some_and(|secret| !secret.is_open())
}

/// The message a reply is to, in one line.
#[component]
fn Quoted(message: Id) -> Element {
    let app = use_app();
    let talk = use_context::<Talk>();
    let found = use_memo(move || app.look(|store| store.message(message)));
    rsx! {
        button { class: "quoted", onclick: move |_| talk.show(message), Icon { name: "reply" }
            if let Some(message) = found().filter(is_closed) {
                b { {words::short(&message.by)} }
                span { "A message this device can't open" }
            } else if let Some(Message { by, text, deleted, files, .. }) = found() {
                b { {words::short(&by)} }
                span {
                    if deleted {
                        "Deleted"
                    } else if text.is_empty() {
                        {files::list(&files)}
                    } else {
                        {text::plain(&text).chars().take(120).collect::<String>()}
                    }
                }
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
    let emotes = use_context::<Emotes>().0;
    let mine = app.account().is_some_and(|account| account.name == message.by);
    let place = app.place(space);
    let there = app.channels(space).into_iter().find(|badge| badge.channel.id == channel).map(|badge| badge.channel);
    let can = |permission| place.as_ref().is_some_and(|place: &Place| may(place, permission, there.as_ref()));
    let closed = is_closed(&message);
    let ask = Ask { title: "Delete this message?".into(), text: "It is gone for everyone, and can't be brought back.".into(), yes: "Delete it".into(), action: Action::MessageDelete { space, channel, message: id } };
    rsx! {
        div { class: "tools", role: "toolbar", "aria-label": "This message",
            if can(Permission::MessageSend) {
                button { title: "Reply", "aria-label": "Reply", onclick: move |_| { reply.set(Some(id)); page::call("focus", &[json!(talk.field())]); }, Icon { name: "reply" } }
            }
            if !message.text.is_empty() {
                button { title: "Copy the text", "aria-label": "Copy the text", onclick: move |_| { page::call("copy", &[json!(text::without_emotes(&message.text, &emotes.peek()))]); app.say("Copied."); }, Icon { name: "copy" } }
            }
            if mine && !closed && can(Permission::MessageSend) {
                button { title: "Edit", "aria-label": "Edit", onclick: move |_| editing.set(Some(id)), Icon { name: "pencil" } }
            }
            if mine || can(Permission::MessageDelete) {
                button { class: "danger", title: "Delete", "aria-label": "Delete", onclick: move |_| app.show(Open::Ask(ask.clone())), Icon { name: "trash" } }
            }
        }
    }
}

#[component]
fn Text(text: String, edited: bool, marks: Option<Rc<Marks>>) -> Element {
    let blocks = text::parse(&text);
    let large = text::only_emotes(&blocks);
    let (last, ends_in_text) = (blocks.len().saturating_sub(1), matches!(blocks.last(), Some(Block::Text(_))));
    rsx! {
        div { class: if large { "text large" } else { "text" },
            for (at, block) in blocks.into_iter().enumerate() {
                match block {
                    Block::Text(spans) => rsx! { p { Spans { spans, marks: marks.clone() } if edited && at == last { small { " edited" } } } },
                    Block::Quote(spans) => rsx! { blockquote { Spans { spans, marks: marks.clone() } } },
                    Block::List(items) => rsx! { ul { for spans in items { li { Spans { spans, marks: marks.clone() } } } } },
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
fn Spans(spans: Vec<Span>, marks: Option<Rc<Marks>>) -> Element {
    rsx! {
        for span in spans {
            match span {
                Span::Text(text) => match &marks {
                    Some(marks) => rsx! {
                        for (piece, chip) in mentions::marked(&text, marks) {
                            match chip {
                                Some(mine) => rsx! { span { class: if mine { "mention me" } else { "mention" }, "{piece}" } },
                                None => rsx! { "{piece}" },
                            }
                        }
                    },
                    None => rsx! { "{text}" },
                },
                Span::Bold(spans) => rsx! { b { Spans { spans, marks: marks.clone() } } },
                Span::Italic(spans) => rsx! { i { Spans { spans, marks: marks.clone() } } },
                Span::Strike(spans) => rsx! { s { Spans { spans, marks: marks.clone() } } },
                Span::Spoiler(spans) => rsx! { Spoiler { spans, marks: marks.clone() } },
                Span::Code(text) => rsx! { code { "{text}" } },
                Span::Emote { name, hash } => rsx! { Drawn { name, hash } },
                Span::Link { to, text, .. } => rsx! { a { href: "{to}", title: "{to}", target: "_blank", rel: "noopener noreferrer nofollow", Spans { spans: text } } },
                Span::Break => rsx! { br {} },
            }
        }
    }
}

#[component]
fn Spoiler(spans: Vec<Span>, marks: Option<Rc<Marks>>) -> Element {
    let mut open = use_signal(|| false);
    if open() {
        return rsx! { span { class: "spoiler open", Spans { spans, marks } } };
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
    let emotes = use_context::<Emotes>().0;
    let first = use_hook(|| text::without_emotes(&message.text, &emotes.peek()));
    let (id, old, has_files) = (message.id, message.text.clone(), !message.files.is_empty());
    let field = format!("edit-{id}");
    let mut text = use_signal(|| first.clone());
    let save = use_callback(move |()| {
        let new = text::with_emotes(text.peek().trim(), &emotes.peek());
        if (!new.is_empty() || has_files) && new != old {
            app.act(Action::MessageEdit { space: talk.space, channel: talk.channel, message: id, text: new, secret: None });
        }
        editing.set(None);
        page::call("focus", &[json!(talk.field())]);
    });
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

/// The box to write in, or why there is none.
#[component]
fn Composer(space: Id, channel: Id, name: String, slowmode: u32, allowed: bool, attach: bool, timeout: i64) -> Element {
    let app = use_app();
    let talk = use_context::<Talk>();
    let privacy = dms::use_privacy();
    if !allowed {
        let until = (timeout > now()).then(|| words::moment(timeout, now()));
        return rsx! {
            p { class: "composer closed",
                if let Some(until) = until { "You are timed out until {until}. You can read." } else { "You can read here, but not write." }
            }
        };
    }
    if talk.dm && dms::is_locked(&privacy.read()) {
        return rsx! {
            p { class: "composer closed", "This device can't open your messages yet. " button { class: "link", onclick: move |_| app.show(Open::Keys), "Unlock them" } }
        };
    }
    // Apart from this, so that the page only gets to know the box once it is there.
    rsx! { Writing { space, channel, name, slowmode, attach } }
}

#[component]
fn Writing(space: Id, channel: Id, name: String, slowmode: u32, attach: bool) -> Element {
    let app = use_app();
    let talk = use_context::<Talk>();
    let (mut reply, mut editing, mut mark) = (talk.reply, talk.editing, talk.mark);
    let draft = format!("draft {channel}");
    let mut text = use_signal(|| app.note(&draft).unwrap_or_default());
    let field = talk.field();
    let emotes = use_context::<Emotes>().0;
    // Files dropped on or pasted into the box, or picked with the button.
    let form = format!("compose-{channel}");
    let mut files = use_uploads(form.clone(), MAX_FILES, talk.dm);
    use_effect(move || {
        if !attach && !files.read().is_empty() {
            files.write().clear();
            app.say_bad("You can't attach files here.");
        }
    });
    use_effect({
        let field = field.clone();
        move || page::call("fill", &[json!(field), json!(*text.peek())])
    });
    let send = use_callback({
        let (field, draft) = (field.clone(), draft.clone());
        move |()| {
            let now = text::with_emotes(text.peek().trim(), &emotes.peek());
            if files.peek().iter().any(|one| one.file.is_none()) {
                return app.say("Wait for the files, or remove them.");
            }
            let sent: Vec<_> = files.peek().iter().filter_map(|one| one.file.clone()).collect();
            if (now.is_empty() && sent.is_empty()) || now.chars().count() > MAX_TEXT {
                return;
            }
            app.act(Action::MessageSend { space, channel, message: Id::new(), text: now, reply: reply.take(), files: sent, secret: None });
            files.write().clear();
            text.set(String::new());
            app.set_note(&draft, "");
            page::call("fill", &[json!(field), json!("")]);
            mark.set(None);
            talk.to_newest();
        }
    });
    let left = MAX_TEXT as i64 - text.read().chars().count() as i64;
    let waiting = files.read().iter().any(|one| one.file.is_none());
    let nothing = text.read().trim().is_empty() && files.read().is_empty();
    let begun = text::emote_begun(&text.read()).map(str::to_owned);
    let crowd = use_crowd();
    let offers = move |text: &str| {
        let begun = text::mention_begun(text).filter(|_| !talk.dm)?.to_owned();
        let place = app.place(space)?;
        let channel = app.channels(space).into_iter().find(|badge| badge.channel.id == channel)?.channel;
        let me = app.account()?.name;
        let found = mentions::offers(&begun, &place, &channel, &crowd.peek(), &me);
        (!found.is_empty()).then_some((begun, found))
    };
    // Again when the members arrive.
    let offered = { let _ = crowd.read(); offers(&text.read()) };
    let place = if talk.dm { format!("Message {name}") } else { format!("Message #{name}") };
    rsx! {
        form { id: "{form}", class: "composer", "data-secret": if talk.dm { "true" }, onsubmit: move |event| { event.prevent_default(); send.call(()); },
            if let Some(message) = reply() {
                div { class: "replying", Quoted { message } button { class: "plain", r#type: "button", "aria-label": "Don't reply", onclick: move |_| reply.set(None), Icon { name: "close" } } }
            }
            if let Some(begun) = begun.clone() {
                Suggestions { field: field.clone(), begun }
            }
            if let Some((begun, found)) = offered {
                Offers { field: field.clone(), begun, found }
            }
            if !files.read().is_empty() {
                ul { class: "chosen", "aria-label": "Files to send",
                    for one in files() {
                        li { key: "{one.key}", "data-failed": if one.failed.is_some() { "true" },
                            span { class: "called", "{one.name}" }
                            if let Some(why) = &one.failed {
                                small { class: "wrong", role: "alert", "{why}" }
                            } else if one.file.is_some() {
                                small { {files::bytes(one.size)} }
                            } else {
                                progress { max: "{one.size}", value: "{one.sent}", "aria-label": "Sending {one.name}" }
                            }
                            button { class: "plain", r#type: "button", "aria-label": "Remove {one.name}",
                                onclick: move |_| {
                                    page::call("unpick", &[json!(one.key)]);
                                    files.write().retain(|there| there.key != one.key);
                                },
                                Icon { name: "close" }
                            }
                        }
                    }
                }
            }
            div { class: "box",
                if attach {
                    button { class: "tool", r#type: "button", title: "Attach files", "aria-label": "Attach files", "data-pick": "{form}", Icon { name: "attach" } }
                }
                textarea { id: "{field}", rows: 1, placeholder: "{place}", "aria-label": "{place}", autocomplete: "off",
                    oninput: {
                        let (field, draft) = (field.clone(), draft.clone());
                        move |event: FormEvent| {
                            app.set_note(&draft, &event.value());
                            text.set(event.value());
                            page::call("grow", &[json!(field)]);
                        }
                    },
                    onkeydown: {
                    let field = field.clone();
                    move |event: KeyboardEvent| {
                        let begun = text::emote_begun(&text.peek()).map(str::to_owned);
                        let first = begun.as_deref().and_then(|begun| emotes::matching(&emotes.peek(), begun).into_iter().next());
                        // Enter sends what is written after a bare @, or once a name is written out.
                        let person = offers(&text.peek()).filter(|(begun, found)| event.key() == Key::Tab || (!begun.is_empty() && !found.iter().any(|one| one.write.eq_ignore_ascii_case(begun))));
                        if let (true, Some(begun), Some(first)) = (event.key() == Key::Tab || done(&event, (app.narrow)()), &begun, first) {
                            event.prevent_default();
                            emotes::complete(&field, begun, &first.name);
                        } else if let (true, Some((begun, found))) = (event.key() == Key::Tab || done(&event, (app.narrow)()), person) {
                            event.prevent_default();
                            mentions::complete(&field, &begun, &found[0]);
                        } else if done(&event, (app.narrow)()) {
                            event.prevent_default();
                            send.call(());
                        } else if event.key() == Key::Escape {
                            reply.set(None);
                        } else if event.key() == Key::ArrowUp && text.peek().is_empty() {
                            // The last thing one wrote, to put right.
                            let mine = app.account().map(|account| account.name).unwrap_or_default();
                            let last = app.now().and_then(|client| client.messages(channel, None, 50).ok()).and_then(|all| all.into_iter().rev().find(|shown| shown.message.by == mine && shown.message.n > 0 && !shown.message.deleted && !is_closed(&shown.message)));
                            if let Some(last) = last {
                                event.prevent_default();
                                editing.set(Some(last.message.id));
                            }
                        }
                    }},
                }
                Picker { field: field.clone() }
                if left < 500 {
                    small { class: if left < 0 { "left over" } else { "left" }, "{left}" }
                }
                button { class: "send", "aria-label": "Send", disabled: nothing || waiting || left < 0, Icon { name: "send" } }
            }
            if slowmode > 0 {
                small { class: "slow", "Slowmode: one message every {words::length(i64::from(slowmode) * 1000)}. What you write sooner is sent when it can be." }
            }
        }
    }
}
