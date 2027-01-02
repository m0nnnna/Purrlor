//! A channel: its messages and the box to write in.
use std::rc::Rc;

use dioxus::prelude::*;
use purrlor_core::{Place, Shown, now, protocol::{Action, Channel, Code, Id, Kind, MAX_FILES, MAX_TEXT, Level, Message, Nsfw, Permission, Reported, hash_of}, text::{self, Block, Span}};
use serde_json::json;

use crate::{
    around::{Seen, Standing, Writers, seen, use_around}, call::{CallBar, Stage, use_calls}, code::{self, Hue}, commands::{self, Meant}, dms, embeds::{Embeds, Still}, emotes::{self, Drawn, Emotes, Picker, Suggestions}, everyone, files::{self, Files}, hooks, later::{Later, What},
    calendar::Told, marks::{self, Picking, Reactions}, mentions::{self, Marks, Offers}, nsfw::{self, Covers, Plate, Tag, Toggle, use_covers}, page::{self, use_page}, people::use_blocked, polls::{NewPoll, PollCard}, saved::{Kept, use_kept}, shell::sign, social::{To, visiting},
    state::{Ask, At, Found, Open, color, may, use_app, use_crowd}, threads::{self, ThreadList, ThreadPanel}, ui::{Dialog, Icon}, upload::{Chosen, use_uploads}, voice::Recorder, words,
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

/// What this person may do here, looked up once for all the rows: they draw again only when it changes.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Rights {
    pub me: String,
    pub react: bool,
    pub delete: bool,
}

/// What the parts of a channel's screen tell each other. A thread beside it has one of its own.
#[derive(Clone, Copy, PartialEq)]
pub struct Talk {
    pub space: Id,
    pub channel: Id,
    /// The message whose thread this is.
    pub thread: Option<Id>,
    /// It is a DM.
    pub dm: bool,
    pub reply: Signal<Option<Id>>,
    pub editing: Signal<Option<Id>>,
    /// The message whose buttons show.
    pub chosen: Signal<Option<Id>>,
    /// What was refused, to be written again: which message it was a change of, and what it said.
    pub back: Signal<Option<(Option<Id>, String)>>,
    /// Where in the channel the page is: from this number on,
    low: Signal<i64>,
    /// and up to before this one, or up to the newest.
    before: Signal<Option<i64>>,
    /// The first message after this number was new.
    pub mark: Signal<Option<i64>>,
    /// The first and last number drawn from the middle of the channel, while it is shown from there.
    was: CopyValue<Option<(i64, i64)>>,
    /// Where they left it when they were last here, if that was further up: the message on top, and how far it was from there.
    left: Option<(Id, i64)>,
}

thread_local! {
    /// Where channels were left, for as long as the app runs.
    static LEFT: std::cell::RefCell<std::collections::HashMap<Id, (Id, i64)>> = Default::default();
}

/// A message's number, from where a window around it goes, up to before what, and whether this device holds all from
/// there on.
type Window = (i64, i64, Option<i64>, bool);

fn around(store: &purrlor_core::Store, channel: Id, message: Id) -> Result<Option<Window>, purrlor_core::Broken> {
    let Some(there) = store.message(message)? else { return Ok(None) };
    let held = store.held(channel)?.unwrap_or_default();
    let low = store.step(channel, there.n, FIRST, true)?.unwrap_or(there.n);
    let last = store.step(channel, there.n, 2 * FIRST, false)?.unwrap_or(there.n);
    let more = store.step(channel, last, 1, false)?.is_some();
    let whole = held.start || (held.have > 0 && there.n >= held.low);
    Ok(Some((there.n, low, more.then_some(last + 1), whole)))
}

impl Talk {
    /// Of a thread. Its root and the channel's are both on the screen, so they can't be called the same.
    pub fn beside(mut self, thread: Id) -> Self {
        (self.thread, self.reply, self.editing, self.chosen, self.back, self.was) = (Some(thread), Signal::new(None), Signal::new(None), Signal::new(None), Signal::new(None), CopyValue::new(None));
        self
    }

    pub fn list(&self) -> String {
        if self.thread.is_some() { "thread-list".into() } else { format!("list-{}", self.channel) }
    }

    fn field(&self) -> String {
        format!("write-{}", self.thread.unwrap_or(self.channel))
    }

    pub fn row(&self, message: Id) -> String {
        format!("{}-{message}", if self.thread.is_some() { "t" } else { "m" })
    }

    fn to_newest(mut self) {
        if self.thread.is_some() {
            return page::call("bottom", &[json!(self.list())]);
        }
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
        if self.thread.is_some() {
            return page::call("show", &[json!(self.list()), json!(self.row(message))]);
        }
        let app = use_app_now();
        let found = app.now().and_then(|client| {
            client.store(|store| around(store, self.channel, message)).ok().flatten()
        });
        let Some((n, low, before, whole)) = found else { return app.say("That message can't be opened here.") };
        let drawn = app.now().is_some_and(|client| client.past(self.channel).ok().flatten().is_some_and(|(all, _, _)| all.iter().any(|shown| shown.message.id == message)));
        if !drawn {
            if !whole {
                return self.go_to(Found { channel: self.channel, message, n, thread: None, asked: false });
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
        page::call("show", &[json!(self.list()), json!(self.row(message))]);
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
        // Not when they are on their way to a message.
        let going = app.goto.peek().is_some_and(|found| found.channel == channel);
        let back = LEFT.with_borrow(|all| all.get(&channel).copied()).filter(|_| !going).and_then(|left| Some((left, app.now()?.store(|store| around(store, channel, left.0)).ok().flatten().filter(|found| found.3)?)));
        Talk {
            space, channel,
            thread: None,
            back: Signal::new(None),
            dm: app.look(|store| store.dm(space)).is_some(),
            reply: Signal::new(None),
            editing: Signal::new(None),
            chosen: Signal::new(None),
            low: Signal::new(back.map_or_else(|| first.unwrap_or(NONE_YET), |(_, (_, low, ..))| low)),
            before: Signal::new(back.and_then(|(_, (_, _, before, _))| before)),
            left: back.map(|(left, _)| left),
            mark: Signal::new((counts.unread > 0).then_some(counts.read)),
            was: CopyValue::new(None),
        }
    });
    use_context_provider(|| talk);
    let blocked = use_blocked();
    let emotes = use_memo(move || crate::write::emotes_of(app, Some(space)));
    use_context_provider(|| Emotes(emotes));
    use_context_provider(|| Still(Memo::new(move || badge.read().as_ref().is_some_and(|badge| badge.channel.no_players))));
    let rights = use_memo(move || {
        let there = app.channels(space).into_iter().find(|badge| badge.channel.id == channel).map(|badge| badge.channel);
        let place = app.place(space);
        let can = |permission| place.as_ref().is_some_and(|place: &Place| may(place, permission, there.as_ref()));
        Rights { me: app.account().map(|account| account.name).unwrap_or_default(), react: can(Permission::MessageReact), delete: can(Permission::MessageDelete) }
    });
    use_context_provider(|| rights);

    // The server sends a channel's messages for as long as it is open.
    use_effect(move || {
        if let Some(handle) = app.client.read().as_ref() {
            let _ = handle.0.open(space, channel);
        }
    });
    use_drop(move || {
        let mut thread = app.thread;
        if thread.peek().is_some_and(|(there, _)| there == channel) {
            thread.set(None);
        }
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
    let pins = use_memo(move || {
        app.changed();
        app.now().map_or(0, |client| client.pins(channel))
    });
    let (Some(there), Some(badge)) = (place(), badge()) else { return rsx! { main { class: "chat" } } };
    let Channel { mut name, topic, kind, slowmode, .. } = badge.channel.clone();
    let dm = there.space.dm.clone();
    if dm.is_some() {
        name = dms::title(&there.space, there.me.account);
    }
    let other = dm.as_ref().filter(|dm| dm.pair).and_then(|dm| dm.people.iter().find(|person| person.id != there.me.account)).map(|person| person.name.clone());
    let bell: &'static str = if badge.level == Level::Nothing { "bell-off" } else { "bell" };
    let mut members = app.members;
    let calls = use_calls();
    // On a phone there is room for the call or for the messages.
    let written = use_signal(|| !*app.narrow.peek());
    let voice = kind == Kind::Voice;
    let mut threads = use_signal(|| false);
    let thread = (app.thread)().filter(|(there, _)| *there == channel).map(|(_, root)| root);
    // A DM of two with someone who is blocked: nothing can be written there.
    let shut = dm.as_ref().filter(|dm| dm.pair).and_then(|dm| {
        dm.people.iter().find(|person| person.id != there.me.account && blocked.read().contains(&person.name)).cloned()
    });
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
                h2 { if talk.dm { Icon { name: "lock" } } else { {sign(&badge.channel, space)} } span { "{name}" } }
                if let Some(other) = other {
                    div { class: "topic", Standing { name: other } }
                } else {
                    p { class: "topic", title: "{topic}", "{topic}" }
                }
                // The server can't look through what it can't read.
                if !talk.dm {
                    button { class: "plain", title: "Search this channel", "aria-label": "Search this channel", onclick: move |_| app.show(Open::Search(space, Some(channel))), Icon { name: "search" } }
                }
                if threads::there(app, talk.dm) && kind != Kind::Voice {
                    button { class: "plain", title: "Threads", "aria-label": "Threads", onclick: move |_| threads.set(true), Icon { name: "thread" } }
                }
                button { class: if pins() > 0 { "plain counted" } else { "plain" }, title: "Pinned messages", "aria-label": "Pinned messages", onclick: move |_| app.show(Open::Pins(space, channel)), Icon { name: "pin" } if pins() > 0 { small { class: "how-many", "{pins}" } } }
                button { class: "plain", title: "Notifications here", "aria-label": "Notifications here", onclick: move |_| app.show(Open::Notify(space, channel)), Icon { name: bell } }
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
                Writers { channel }
                if let Some(person) = shut {
                    p { class: "composer closed", "You blocked {words::short(&person.name)}. " button { class: "link", onclick: move |_| app.act(Action::PersonBlock { account: person.id, blocked: false }), "Unblock" } }
                } else {
                    Composer { space, channel, name: name.clone(), slowmode, allowed: may(&there, Permission::MessageSend, Some(&badge.channel)), attach: may(&there, Permission::MessageFiles, Some(&badge.channel)), timeout: there.me.timeout }
                }
            }
        }
        if threads() {
            ThreadList { space, channel, mark: (talk.mark)(), onclose: move |()| threads.set(false) }
        }
        if let Some(root) = thread {
            // A list of one, for the key: each thread has its own state.
            for root in [root] {
                ThreadPanel { key: "{root}", space, channel, root, name: name.clone(), slowmode, allowed: may(&there, Permission::MessageSend, Some(&badge.channel)), attach: may(&there, Permission::MessageFiles, Some(&badge.channel)), timeout: there.me.timeout }
            }
        }
    }
}

/// A message and how it is drawn next to the ones around it.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub shown: Shown,
    /// Right after another by the same person, so without the name.
    follows: bool,
    /// The first of a day.
    day: Option<String>,
    /// The first new one.
    new: bool,
    /// Its thread has been answered in since they were last here.
    answered: bool,
    /// Whose reading ends here.
    seen: Vec<String>,
}

pub fn lines(all: Vec<Shown>, first: bool, mark: Option<i64>, dense: bool) -> Vec<Line> {
    let today = words::day(now());
    // Threads aren't read one by one: what was answered after the last message they read is new.
    let read = mark.and_then(|mark| all.iter().rev().find(|shown| shown.message.n > 0 && shown.message.n <= mark).map(|shown| shown.message.at));
    let mut lines: Vec<Line> = Vec::with_capacity(all.len());
    for shown in all {
        let message = &shown.message;
        let before = lines.last().map(|line| &line.shown.message);
        let day = words::day(message.at);
        let new_day = before.map_or(first, |before| words::day(before.at) != day);
        // What isn't sent yet has no number, and is one's own.
        let new = mark.is_some_and(|mark| message.n > mark && before.is_some_and(|before| before.n <= mark && before.n > 0));
        let near = before.is_some_and(|before| before.by == message.by && before.hook == message.hook && !before.deleted && (dense || (0..TOGETHER).contains(&(message.at - before.at))));
        let follows = near && !new_day && !new && message.reply.is_none();
        let answered = message.marks.replies.as_ref().is_some_and(|replies| read.is_some_and(|read| replies.at > read));
        lines.push(Line { follows, day: new_day.then(|| words::day_name(day, today)), new, answered, seen: Vec::new(), shown });
    }
    lines
}

#[component]
fn Timeline(space: Id, channel: Id, name: String) -> Element {
    let app = use_app();
    let talk = use_context::<Talk>();
    let (mut low, mut before, mut mark, mut chosen) = (talk.low, talk.before, talk.mark, talk.chosen);
    let mut pinned = use_signal(|| talk.left.is_none());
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
        // One in a thread is shown there.
        if let Some(root) = found.thread {
            let mut thread = app.thread;
            if *thread.peek() != Some((channel, root)) {
                thread.set(Some((channel, root)));
            }
            return;
        }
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
                    page::call("show", &[json!(talk.list()), json!(talk.row(found.message))]);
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
    let ends = use_memo(move || past().map_or_else(|| before().is_none(), |(_, _, end)| end));
    let around = use_around();
    let reads = use_memo(move || around.reads(app, channel));
    let shown = use_memo(move || {
        let mut lines = lines(all(), known().1, mark(), (app.dense)());
        let numbers: Vec<(i64, &str)> = lines.iter().map(|line| &line.shown.message).filter(|message| message.n > 0).map(|message| (message.n, message.by.as_str())).collect();
        // From the middle of a channel nobody can tell who is further on.
        let mut seen = if ends() { seen(&numbers, &reads.read()) } else { Default::default() };
        lines.iter_mut().for_each(|line| line.seen = seen.remove(&line.shown.message.n).unwrap_or_default());
        lines
    });

    // What was around the place they had left is gone: there was too much news to fill the gap.
    use_effect(move || {
        if before().is_some() && past().is_none() && known().0 && all.read().is_empty() {
            before.set(None);
            low.set(NONE_YET);
        }
    });
    // The first ones have come.
    use_effect(move || {
        if low() == NONE_YET && let Some(n) = app.look(|store| store.step(channel, i64::MAX, FIRST, true)) {
            low.set(n);
        }
    });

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
            if now {
                LEFT.with_borrow_mut(|all| all.remove(&channel));
            }
        }
        // In the middle of a channel, where only the server knows what is around it, it isn't noted.
        if let Some(message) = news["left"].as_str().and_then(|id| id.parse().ok()) && past.peek().is_none() {
            LEFT.with_borrow_mut(|all| all.insert(channel, (message, news["off"].as_i64().unwrap_or_default())));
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
                "data-left": if let Some((message, _)) = talk.left { "{talk.row(message)}" }, "data-off": if let Some((_, off)) = talk.left { "{off}" },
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
pub fn Row(line: Line) -> Element {
    let talk = use_context::<Talk>();
    let app = use_app();
    let crowd = use_crowd();
    let blocked = use_blocked();
    let covers = use_covers();
    let Line { shown: Shown { message, sending, failed, pending, doubt }, follows, day, new, answered, seen } = line;
    let id = message.id;
    let closed = is_closed(&message);
    let by = use_hook(|| message.by.clone());
    let faces = use_context::<crate::faces::Faces>();
    // That of a role goes before one's own.
    let color = use_memo({
        let by = by.clone();
        move || crowd.read().0.get(&by).and_then(|member| color(&app.place(talk.space)?, member)).map_or_else(|| faces.color(app, &by), |color| format!("--name:{color}"))
    });
    let hidden = use_memo(move || blocked.read().contains(&by));
    // Seen all the same, until the row goes.
    let mut revealed = use_signal(|| false);
    let editing = use_memo(move || *talk.editing.read() == Some(id));
    let on = use_memo(move || *talk.chosen.read() == Some(id));
    let mut adding = use_signal(|| false);
    let sheet = use_signal(|| false);
    let mut chosen = talk.chosen;
    let account = crowd.read().0.get(&message.by).map(|member| member.account);
    let called = hooks::author(&crowd.read(), &message);
    let me = app.account().map(|account| account.name).unwrap_or_default();
    let mine = me == message.by;
    let row = talk.row(id);
    let follows = follows && !(hidden() && revealed());
    if hidden() && !revealed() {
        // Nothing of it is in the page.
        return rsx! {
            div { class: "line",
                if let Some(day) = day {
                    div { class: "day", role: "separator", span { "{day}" } }
                }
                if new {
                    div { class: "new", role: "separator", span { "New" } }
                }
                div { id: "{row}", class: "row blocked",
                    p { "Message from someone you blocked " button { class: "link", onclick: move |_| revealed.set(true), "Show" } }
                }
            }
        };
    }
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
    let why = failed.map(|code| words::refused(code, pending.zip(app.now()).and_then(|(seq, client)| client.refused_word(seq)).as_deref()));
    // What was refused for a word can be had back to be put right.
    let had = (failed == Some(Code::BlockedWord) && !message.text.is_empty() && message.marks.poll.is_none()).then(|| (message.text.clone(), (message.n > 0).then_some(id)));
    let poll = message.marks.poll.clone();
    let root = talk.thread == Some(id);
    let replies = message.marks.replies.filter(|_| talk.thread.is_none());
    let reactions = message.marks.reactions.clone();
    let pinned = message.marks.pinned;
    let marked = message.marks.nsfw;
    let covered = covers.over(id, marked, mine);
    rsx! {
        div { class: "line",
            if let Some(day) = day {
                div { class: "day", role: "separator", span { "{day}" } }
            }
            if new {
                div { class: "new", role: "separator", span { "New" } }
            }
            div {
                id: "{row}",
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
                    span { class: "face", hooks::From { by: message.by.clone(), hook: message.hook.clone() } }
                    div { class: "head",
                        button { class: "name", title: "{message.by}", style: "{color}", disabled: account.is_none(), onclick: move |_| if let Some(account) = account { app.show(if talk.dm { Open::Dm(talk.space) } else { Open::Member(talk.space, account) }) }, "{called}" }
                        {everyone::badges(app, &message.by)}
                        if message.hook.is_some() { span { class: "app-tag", "APP" } }
                        time { title: words::whole(message.at), {words::clock(message.at)} }
                    }
                } else {
                    time { class: "side", title: words::whole(message.at), {words::clock(message.at)} }
                }
                if pinned && !message.deleted {
                    p { class: "pinned", Icon { name: "pin" } "Pinned" }
                }
                if message.deleted {
                    p { class: "text gone", "Deleted" }
                } else if closed {
                    p { class: "text gone", "This device can't open this message." }
                } else if editing() {
                    Editor { message: message.clone() }
                } else if covered {
                    Plate { id }
                } else {
                    if marked || covers.is_mine(id) {
                        p { class: "tagged", Tag { id, marked, own: mine } }
                    }
                    if let Some(poll) = poll {
                        PollCard { space: talk.space, channel: talk.channel, message: id, question: message.text.clone(), poll, mine }
                    } else if let Some(event) = message.marks.event {
                        Told { space: talk.space, event, Text { text: message.text.clone(), edited: message.edited, marks } }
                    } else if !message.text.is_empty() {
                        {
                            let words = long(&message.text);
                            let text = rsx! { Text { text: message.text.clone(), edited: message.edited, marks, who: called.clone(), onedited: move |()| app.show(Open::Versions(talk.space, talk.channel, id)) } };
                            match words { Some(words) => rsx! { Folding { words, {text} } }, None => text }
                        }
                    }
                    if !message.files.is_empty() {
                        Files { files: message.files.clone() }
                    }
                    if !message.embeds.is_empty() {
                        Embeds { of: id, embeds: message.embeds.clone(), onremove: (mine && message.secret.is_none()).then(|| EventHandler::new(move |url| app.act(Action::MessageUnembed { space: talk.space, channel: talk.channel, message: id, url }))) }
                    }
                }
                if !reactions.is_empty() && !message.deleted {
                    Reactions { space: talk.space, channel: talk.channel, message: id, reactions, onadd: move |()| adding.set(true) }
                }
                if let Some(replies) = replies {
                    button { class: "replies", r#type: "button", onclick: move |_| { let mut thread = app.thread; thread.set(Some((talk.channel, id))); },
                        Icon { name: "thread" }
                        b { if replies.count == 1 { "1 reply" } else { "{replies.count} replies" } }
                        span { "Last {words::ago(replies.at, now())}" }
                        if answered {
                            small { "New" }
                        }
                    }
                }
                if doubt {
                    p { class: "failed", Icon { name: "warn" } "The key this was signed with isn't known to be {words::short(&message.by)}'s. It may be from someone else."
                        button { class: "link", onclick: move |_| app.show(Open::Dm(talk.space)), "Check it's them" }
                    }
                }
                if let Some(why) = why {
                    p { class: "failed", role: "alert", Icon { name: "warn" } "Not sent. {why}"
                        if let Some((text, of)) = had {
                            button { class: "link", onclick: move |_| {
                                let mut back = talk.back;
                                back.set(Some((of, text.clone())));
                                drop(pending.zip(app.now()).map(|(seq, client)| client.drop_unsent(seq)));
                                if of.is_some() {
                                    let mut editing = talk.editing;
                                    editing.set(of);
                                }
                            }, "Change it" }
                        } else {
                            button { class: "link", onclick: retry, "Try again" }
                        }
                        button { class: "link", onclick: discard, "Drop it" }
                    }
                }
                if !seen.is_empty() {
                    Seen { names: seen }
                }
                if on() && !message.deleted && message.n > 0 && !editing() {
                    Tools { message: message.clone(), root, adding, sheet }
                }
                if adding() {
                    Picking { space: talk.space, channel: talk.channel, message: id, onclose: move |()| adding.set(false) }
                }
                if sheet() {
                    Sheet { message: message.clone(), root, adding, sheet }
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
pub fn Quoted(message: Id) -> Element {
    let app = use_app();
    let talk = use_context::<Talk>();
    let found = use_memo(move || app.look(|store| store.message(message)));
    let blocked = use_blocked();
    let crowd = use_crowd();
    let hidden = found.read().as_ref().is_some_and(|message| blocked.read().contains(&message.by));
    let covers = use_covers();
    let covered = found.read().as_ref().is_some_and(|message| covers.over(message.id, message.marks.nsfw, false));
    rsx! {
        button { class: "quoted", r#type: "button", onclick: move |_| talk.show(message), Icon { name: "reply" }
            if hidden {
                span { "A message from someone you blocked" }
            } else if let Some(message) = found().filter(is_closed) {
                b { {hooks::author(&crowd.read(), &message)} }
                span { "A message this device can't open" }
            } else if let Some(message) = found() {
                b { {hooks::author(&crowd.read(), &message)} }
                span {
                    if message.deleted {
                        "Deleted"
                    } else if covered {
                        "NSFW"
                    } else if message.text.is_empty() {
                        {files::list(&message.files)}
                    } else {
                        {text::plain(&message.text).chars().take(120).collect::<String>()}
                    }
                }
            } else {
                span { "An earlier message" }
            }
        }
    }
}

/// One thing that can be done with a message.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Deed {
    React,
    Reply,
    Thread,
    Pin,
    Copy,
    Forward,
    /// On this person's own list, or off it.
    Save,
    Remind,
    Edit,
    Nsfw,
    /// A moderator's word on top of the author's, who can't take it back then.
    Insist,
    /// That taken back, which leaves the author's.
    Leave,
    /// Covered for this person only.
    NsfwMine,
    Delete,
    Report,
}

impl Deed {
    fn icon(self) -> &'static str {
        match self {
            Self::React => "smile",
            Self::Reply => "reply",
            Self::Thread => "thread",
            Self::Pin => "pin",
            Self::Copy => "copy",
            Self::Forward => "forward",
            Self::Save => "bookmark",
            Self::Remind => "clock",
            Self::Edit => "pencil",
            Self::Nsfw | Self::NsfwMine | Self::Leave => "eye-off",
            Self::Insist => "lock",
            Self::Delete => "trash",
            Self::Report => "flag",
        }
    }

    fn name(self, message: &Message, covers: Covers, kept: Kept) -> &'static str {
        match self {
            Self::Nsfw if message.marks.nsfw => "Not NSFW",
            Self::Nsfw => "Mark as NSFW",
            Self::Insist => nsfw::INSIST,
            Self::Leave => nsfw::LEAVE,
            Self::NsfwMine if covers.is_mine(message.id) => "Not NSFW for me",
            Self::NsfwMine => "Mark as NSFW for me",
            Self::React => "Add reaction",
            Self::Reply => "Reply",
            Self::Thread => "Reply in thread",
            Self::Pin if message.marks.pinned => "Unpin",
            Self::Pin => "Pin",
            Self::Copy => "Copy the text",
            Self::Forward => "Forward",
            Self::Save if kept.has(message.id) => "Take off your saved ones",
            Self::Save => "Save",
            Self::Remind => "Remind me",
            Self::Edit => "Edit",
            Self::Delete => "Delete",
            Self::Report => "Report",
        }
    }
}

/// What this person may do with it.
fn deeds(app: crate::state::App, covers: Covers, talk: Talk, message: &Message, root: bool) -> Vec<Deed> {
    let mine = app.account().is_some_and(|account| account.name == message.by);
    let place = app.place(talk.space);
    let there = app.channels(talk.space).into_iter().find(|badge| badge.channel.id == talk.channel).map(|badge| badge.channel);
    let can = |permission| place.as_ref().is_some_and(|place: &Place| may(place, permission, there.as_ref()));
    let send = can(Permission::MessageSend);
    let moderates = !talk.dm && can(Permission::MessageDelete);
    let marks = !talk.dm && (moderates || (mine && !message.marks.nsfw_forced));
    let says = Nsfw::of(message.marks.nsfw, message.marks.nsfw_forced, message.marks.nsfw_own);
    let leaves = nsfw::leaves(says, mine);
    let all = [
        (Deed::React, can(Permission::MessageReact)),
        (Deed::Reply, send && !root),
        (Deed::Thread, send && threads::there(app, talk.dm) && talk.thread.is_none() && message.marks.poll.is_none()),
        (Deed::Pin, can(Permission::MessagePin)),
        (Deed::Copy, !message.text.is_empty()),
        (Deed::Forward, !is_closed(message) && message.marks.poll.is_none()),
        (Deed::Save, true),
        (Deed::Remind, true),
        (Deed::Edit, mine && send && !is_closed(message) && message.marks.poll.is_none()),
        (Deed::Nsfw, marks && !leaves),
        (Deed::Insist, moderates && nsfw::may_insist(says, mine)),
        (Deed::Leave, moderates && leaves),
        (Deed::NsfwMine, covers.is_mine(message.id) || !(marks || mine || message.marks.nsfw)),
        (Deed::Delete, mine || can(Permission::MessageDelete)),
        // There is nobody to report.
        (Deed::Report, !mine && message.hook.is_none()),
    ];
    all.into_iter().filter_map(|(deed, may)| may.then_some(deed)).collect()
}

#[derive(Clone, Copy)]
struct Doing {
    app: crate::state::App,
    talk: Talk,
    emotes: Memo<Vec<purrlor_core::protocol::Emote>>,
    crowd: Memo<crate::state::Crowd>,
    covers: Covers,
    kept: Kept,
}

fn use_doing() -> Doing {
    Doing { app: use_app(), talk: use_context(), emotes: use_context::<Emotes>().0, crowd: use_crowd(), covers: use_covers(), kept: use_kept() }
}

impl Doing {
    fn act(self, deed: Deed, message: &Message, mut adding: Signal<bool>) {
        let Self { app, talk, emotes, crowd, covers, kept } = self;
        let (mut reply, mut editing) = (talk.reply, talk.editing);
        let Talk { space, channel, .. } = talk;
        let id = message.id;
        match deed {
            Deed::React => adding.set(true),
            Deed::Reply => {
                reply.set(Some(id));
                page::call("focus", &[json!(talk.field())]);
            }
            Deed::Thread => {
                let mut thread = app.thread;
                thread.set(Some((channel, id)));
            }
            Deed::Pin => app.act(Action::MessagePin { space, channel, message: id, pinned: !message.marks.pinned }),
            Deed::Copy => {
                page::call("copy", &[json!(text::without_emotes(&message.text, &emotes.peek()))]);
                app.say("Copied.");
            }
            Deed::Save => app.act(Action::MessageSave { space, channel, message: id, saved: !kept.has(id) }),
            Deed::Remind => app.show(Open::Remind(space, channel, id)),
            Deed::Forward => app.show(Open::Forward(Box::new(message.clone()), space)),
            Deed::Edit => editing.set(Some(id)),
            Deed::Nsfw | Deed::Leave => {
                covers.close(id);
                app.act(Action::NsfwMark { about: Reported::Message { space, channel, message: id }, nsfw: !message.marks.nsfw });
            }
            Deed::Insist => app.act(Action::NsfwMark { about: Reported::Message { space, channel, message: id }, nsfw: true }),
            Deed::NsfwMine => {
                covers.close(id);
                app.act(Action::NsfwMine { id, nsfw: !covers.is_mine(id) });
            }
            Deed::Delete => app.show(Open::Ask(Ask { title: "Delete this message?".into(), text: "It is gone for everyone, and can't be brought back.".into(), yes: "Delete it".into(), action: Action::MessageDelete { space, channel, message: id } })),
            // The server can't read a DM, so what it said goes with the report.
            Deed::Report => app.show(Open::Report(
                Reported::Message { space, channel, message: id },
                format!("a message from {}", hooks::author(&crowd.peek(), message)),
                talk.dm.then(|| [message.text.clone(), files::list(&message.files)].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n")),
            )),
        }
    }
}

/// What can be done with a message. A phone has room for a few, and the rest is behind one button.
#[component]
fn Tools(message: Message, root: bool, adding: Signal<bool>, sheet: Signal<bool>) -> Element {
    let doing = use_doing();
    let Doing { app, talk, covers, .. } = doing;
    let narrow = (app.narrow)();
    let mut sheet = sheet;
    let all = deeds(app, covers, talk, &message, root);
    let react = all.contains(&Deed::React);
    let shown: Vec<Deed> = all.iter().copied().filter(|deed| !narrow || matches!(deed, Deed::React | Deed::Reply)).collect();
    let id = message.id;
    let Talk { space, channel, .. } = talk;
    rsx! {
        div { class: "tools", role: "toolbar", "aria-label": "This message",
            if react {
                for what in marks::QUICK.iter().copied().take(3) {
                    button { key: "{what}", class: "quick", r#type: "button", title: "React with {what}", "aria-label": "React with {what}", onclick: move |_| app.act(Action::MessageReact { space, channel, message: id, what: what.into(), on: true }), "{what}" }
                }
            }
            for deed in shown {
                button { key: "{deed:?}", class: if deed == Deed::Delete { "danger" }, r#type: "button", title: deed.name(&message, covers, doing.kept), "aria-label": deed.name(&message, covers, doing.kept),
                    onclick: {
                        let message = message.clone();
                        move |_| doing.act(deed, &message, adding)
                    },
                    Icon { name: deed.icon() }
                }
            }
            if narrow {
                button { r#type: "button", title: "More", "aria-label": "More", onclick: move |_| sheet.set(true), Icon { name: "more" } }
            }
        }
    }
}

/// All that can be done with a message, by name: a phone's.
#[component]
fn Sheet(message: Message, root: bool, adding: Signal<bool>, sheet: Signal<bool>) -> Element {
    let doing = use_doing();
    let mut sheet = sheet;
    let all = deeds(doing.app, doing.covers, doing.talk, &message, root);
    rsx! {
        Dialog { title: "This message", onclose: move |()| sheet.set(false),
            div { class: "body sheet",
                for deed in all {
                    button { key: "{deed:?}", class: if deed == Deed::Delete { "wide danger" } else { "wide" }, r#type: "button",
                        onclick: {
                            let message = message.clone();
                            move |_| {
                                doing.act(deed, &message, adding);
                                // Last: what a window does ends with it.
                                sheet.set(false);
                            }
                        },
                        Icon { name: deed.icon() } {deed.name(&message, doing.covers, doing.kept)}
                    }
                }
            }
        }
    }
}

/// How many words a message has that is folded for its length: over 200 of them, or over 15 lines. Its text says so, and
/// nothing is measured, so the list doesn't pay for it.
fn long(text: &str) -> Option<usize> {
    let long = text.bytes().filter(|byte| *byte == b'\n').count() >= 15 || (text.len() > 400 && text.split_whitespace().nth(200).is_some());
    long.then(|| text.split_whitespace().count())
}

/// A message's text. A long one shows its beginning until someone wants the rest, so that it doesn't bury the others.
/// `keep` in the page holds the list still meanwhile.
#[component]
fn Folding(words: usize, children: Element) -> Element {
    let mut open = use_signal(|| false);
    let words = if words >= 1000 { format!("{},{:03}", words / 1000, words % 1000) } else { words.to_string() };
    rsx! {
        div { class: "fold", "data-folded": if !open() { "true" }, {children} }
        button { class: "link unfold", r#type: "button", "aria-expanded": open(), onclick: move |_| open.toggle(), if open() { "Show less" } else if words == "1" { "Show more (1 word)" } else { "Show more ({words} words)" } }
    }
}

/// Text as it is formatted, in a message or a post.
#[component]
pub fn Text(
    text: String, edited: bool, marks: Option<Rc<Marks>>, #[props(default)] tags: bool,
    /// Who says it, for what begins with `/me`.
    #[props(default)] who: Option<String>,
    /// Shows what it said before.
    #[props(default)] onedited: Option<EventHandler<()>>,
) -> Element {
    use_context_provider(|| Tags(tags));
    let (said, who) = match text::doing(&text).filter(|_| who.is_some()) {
        Some(doing) => (doing, who),
        None => (&text[..], None),
    };
    let blocks = text::parse(said);
    let large = text::only_emotes(&blocks);
    // One that is a sticker and stands alone.
    let sticker = large && match &blocks[..] {
        [Block::Text(spans)] => match &spans[..] {
            [Span::Emote { hash, .. }] => try_use_context::<Emotes>().is_some_and(|emotes| emotes.0.read().iter().any(|emote| emote.used.as_sticker() && hash_of(&emote.media) == hash)),
            _ => false,
        },
        _ => false,
    };
    let class = if sticker { "text large sticker" } else if large { "text large" } else if who.is_some() { "text doing" } else { "text" };
    let edited_mark = edited.then(|| match onedited {
        Some(onedited) => rsx! { " " button { class: "edited", r#type: "button", title: "What it said before", onclick: move |_| onedited.call(()), "edited" } },
        None => rsx! { small { " edited" } },
    });
    let (last, ends_in_text) = (blocks.len().saturating_sub(1), matches!(blocks.last(), Some(Block::Text(_))));
    rsx! {
        div { class,
            for (at, block) in blocks.into_iter().enumerate() {
                match block {
                    Block::Text(spans) => rsx! { p { if at == 0 && let Some(who) = &who { b { "{who} " } } Spans { spans, marks: marks.clone() } if at == last { {edited_mark.clone()} } } },
                    Block::Quote(spans) => rsx! { blockquote { Spans { spans, marks: marks.clone() } } },
                    Block::List(items) => rsx! { ul { for spans in items { li { Spans { spans, marks: marks.clone() } } } } },
                    Block::Code { language, text } => rsx! {
                        pre { code {
                            match code::colored(&language, &text) {
                                Some(pieces) => rsx! { for (hue, piece) in pieces { if hue == Hue::Plain { "{piece}" } else { span { class: hue.class(), "{piece}" } } } },
                                None => rsx! { "{text}" },
                            }
                        } }
                    },
                }
            }
            if !ends_in_text {
                {edited_mark}
            }
        }
    }
}

/// Hashtags in this text lead somewhere. Only in posts and what is said about them.
#[derive(Clone, Copy)]
struct Tags(bool);

/// Words without marks, in which there may be hashtags.
#[component]
fn Plain(text: String) -> Element {
    if !use_context::<Tags>().0 || !text.contains('#') || visiting() {
        return rsx! { "{text}" };
    }
    rsx! {
        for (piece, tag) in text::tagged(&text) {
            match tag {
                Some(tag) => rsx! { To { at: At::Found(format!("#{tag}")), class: "hashtag", "{piece}" } },
                None => rsx! { "{piece}" },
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
                                None => rsx! { Plain { text: piece } },
                            }
                        }
                    },
                    None => rsx! { Plain { text } },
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
pub fn done(event: &KeyboardEvent, narrow: bool) -> bool {
    event.key() == Key::Enter && !event.modifiers().shift() && !event.is_composing() && !narrow
}

#[component]
fn Editor(message: Message) -> Element {
    let app = use_app();
    let talk = use_context::<Talk>();
    let mut editing = talk.editing;
    let emotes = use_context::<Emotes>().0;
    let mut back = talk.back;
    let first = use_hook(|| {
        let had = back.peek().clone().filter(|(of, _)| *of == Some(message.id));
        if had.is_some() {
            back.set(None);
        }
        text::without_emotes(had.as_ref().map_or(&message.text, |(_, text)| text), &emotes.peek())
    });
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
        move || page::opened(&field)
    });
    rsx! {
        div { class: "editor",
            textarea { id: "{field}", rows: 1, maxlength: MAX_TEXT as i64, "aria-label": "Edit the message", initial_value: "{first}",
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
pub fn Composer(space: Id, channel: Id, name: String, slowmode: u32, allowed: bool, attach: bool, timeout: i64) -> Element {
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
    let draft = format!("draft {}", talk.thread.unwrap_or(channel));
    let first = use_hook(|| app.note(&draft).unwrap_or_default());
    let mut text = use_signal(|| first.clone());
    let field = talk.field();
    let emotes = use_context::<Emotes>().0;
    // Files dropped on or pasted into the box, or picked with the button.
    let form = format!("compose-{}", talk.thread.unwrap_or(channel));
    let mut polling = use_signal(|| false);
    let mut nsfw = use_signal(|| false);
    let mut recording = use_signal(|| false);
    // Links that are to have no preview.
    let mut bare = use_signal(Vec::<String>::new);
    // What was refused comes back to the box, behind what has been written since.
    use_effect({
        let (field, draft) = (field.clone(), draft.clone());
        let mut back = talk.back;
        move || {
            if let Some((None, had)) = back() {
                let had = text::without_emotes(&had, &emotes.peek());
                let now = if text.peek().is_empty() { had } else { format!("{}\n{had}", text.peek()) };
                page::call("fill", &[json!(field), json!(now)]);
                page::call("focus", &[json!(field)]);
                app.set_note(&draft, &now);
                text.set(now);
                back.set(None);
            }
        }
    });
    // Others are told, but not of what is written in a thread they may not have open.
    let writes = move |on| if let (None, Some(client)) = (talk.thread, app.now()) {
        client.write(space, channel, on);
    };
    let mut files = use_uploads(form.clone(), MAX_FILES, talk.dm);
    use_effect(move || {
        if !attach && !files.read().is_empty() {
            files.write().clear();
            app.say_bad("You can't attach files here.");
        }
    });
    use_effect({
        let field = field.clone();
        move || page::opened(&field)
    });
    let at = commands::Place { app, space, channel, dm: talk.dm };
    let mut clear = {
        let (field, draft) = (field.clone(), draft.clone());
        move || {
            text.set(String::new());
            app.set_note(&draft, "");
            writes(false);
            page::call("fill", &[json!(field), json!("")]);
        }
    };
    // A sticker is a message of its own, and leaves what is being written where it is.
    let sticker = move |emote: purrlor_core::protocol::Emote| {
        let text = format!("<:{}:{}>", emote.name, hash_of(&emote.media));
        app.act(Action::MessageSend { space, channel, message: Id::new(), text, reply: reply.take(), thread: talk.thread, poll: None, files: vec![], secret: None, nsfw: false });
        mark.set(None);
        talk.to_newest();
    };
    // A message swiped to the right is replied to.
    use_page("swipe", form.clone(), {
        let field = field.clone();
        move |news| if let Some(id) = news["message"].as_str().and_then(|id| id.parse::<Id>().ok()).filter(|id| Some(*id) != talk.thread) {
            reply.set(Some(id));
            page::call("focus", &[json!(field)]);
        }
    });
    let send = use_callback({
        move |()| {
            // What is written with files is never a command.
            let written = text.peek().trim().to_owned();
            let said = match commands::read(at, &written) {
                Meant::Say(said) => said,
                _ if !files.peek().is_empty() => written,
                Meant::Wrong(why) => return app.say_bad(why),
                Meant::Do(name, rest) => {
                    commands::run(at, name, rest);
                    clear();
                    return;
                }
            };
            let now = text::without_embeds(&text::with_emotes(&said, &emotes.peek()), &bare.peek());
            if files.peek().iter().any(|one| one.file.is_none()) {
                return app.say("Wait for the files, or remove them.");
            }
            let sent: Vec<_> = files.peek().iter().filter_map(|one| one.file.clone()).collect();
            if now.is_empty() && sent.is_empty() {
                return;
            }
            if now.chars().count() > MAX_TEXT {
                return app.say("That is a little too long. Each link without a preview takes two more letters.");
            }
            bare.write().clear();
            app.act(Action::MessageSend { space, channel, message: Id::new(), text: now, reply: reply.take(), thread: talk.thread, poll: None, files: sent, secret: None, nsfw: nsfw.replace(false) });
            files.write().clear();
            clear();
            mark.set(None);
            talk.to_newest();
        }
    });
    use_drop(move || writes(false));
    let left = MAX_TEXT as i64 - text.read().chars().count() as i64;
    let waiting = files.read().iter().any(|one| one.file.is_none());
    let nothing = text.read().trim().is_empty() && files.read().is_empty();
    let begun = text::emote_begun(&text.read()).map(str::to_owned);
    let orders = commands::matching(at, &text.read());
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
    let place = if talk.thread.is_some() { "Reply in the thread".into() } else if talk.dm { format!("Message {name}") } else { format!("Message #{name}") };
    let coverable = !talk.dm && (nsfw() || !files.read().is_empty());
    rsx! {
        form { id: "{form}", class: "composer", "data-secret": if talk.dm { "true" }, onsubmit: move |event| { event.prevent_default(); send.call(()); },
            if let Some(message) = reply() {
                div { class: "replying", Quoted { message } button { class: "plain", r#type: "button", "aria-label": "Don't reply", onclick: move |_| reply.set(None), Icon { name: "close" } } }
            }
            if let Some(begun) = begun.clone() {
                Suggestions { field: field.clone(), begun }
            }
            if !orders.is_empty() {
                commands::Offers { field: field.clone(), begun: text.read().chars().count(), found: commands::places(&orders) }
            }
            if let Some((begun, found)) = offered {
                Offers { field: field.clone(), begun, found }
            }
            Chosen { files, covers: true }
            if text.read().contains("://") {
                Later { what: What::Ahead((!talk.dm).then_some(space), text, bare) }
            }
            // Beside the words there is no room for it on a phone.
            if coverable && (app.narrow)() {
                div { class: "row cover", Toggle { on: nsfw } }
            }
            if recording() {
                Recorder { space, channel, thread: talk.thread, reply, dm: talk.dm, onend: move |()| recording.set(false) }
            }
            div { class: "box", hidden: recording(),
                if attach {
                    button { class: "tool", r#type: "button", title: "Attach files", "aria-label": "Attach files", "data-pick": "{form}", Icon { name: "attach" } }
                }
                textarea { id: "{field}", rows: 1, placeholder: "{place}", "aria-label": "{place}", autocomplete: "off", initial_value: "{first}",
                    oninput: {
                        let (field, draft) = (field.clone(), draft.clone());
                        move |event: FormEvent| {
                            app.set_note(&draft, &event.value());
                            writes(!event.value().trim().is_empty());
                            text.set(event.value());
                            page::call("grow", &[json!(field)]);
                        }
                    },
                    onkeydown: {
                    let field = field.clone();
                    move |event: KeyboardEvent| {
                        let written = text.peek().clone();
                        // Enter sends one that is written out.
                        let order = commands::matching(at, &written).into_iter().next().filter(|order| event.key() == Key::Tab || written[1..] != *order.name);
                        if let Some(order) = order.filter(|_| event.key() == Key::Tab || done(&event, (app.narrow)())) {
                            event.prevent_default();
                            return commands::complete(&field, written.chars().count(), order.name);
                        }
                        let begun = text::emote_begun(&written).map(str::to_owned);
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
                            let all = app.now().and_then(|client| match talk.thread {
                                Some(_) => client.thread().ok().flatten().map(|thread| thread.messages),
                                None => client.messages(channel, None, 50).ok(),
                            });
                            let last = all.and_then(|all| all.into_iter().rev().find(|shown| shown.message.by == mine && shown.message.n > 0 && !shown.message.deleted && shown.message.marks.poll.is_none() && !is_closed(&shown.message)));
                            if let Some(last) = last {
                                event.prevent_default();
                                editing.set(Some(last.message.id));
                            }
                        }
                    }},
                }
                if coverable && !(app.narrow)() {
                    Toggle { on: nsfw }
                }
                if threads::there(app, talk.dm) && talk.thread.is_none() {
                    button { class: "tool", r#type: "button", title: "Create a poll", "aria-label": "Create a poll", onclick: move |_| polling.set(true), Icon { name: "poll" } }
                }
                Picker { field: field.clone(), onsticker: sticker }
                if left < 500 {
                    small { class: if left < 0 { "left over" } else { "left" }, "{left}" }
                }
                if attach && nothing {
                    button { class: "tool", r#type: "button", title: "Record a voice message", "aria-label": "Record a voice message", onclick: move |_| recording.set(true), Icon { name: "mic" } }
                }
                button { class: "send", "aria-label": "Send", disabled: nothing || waiting || left < 0, Icon { name: "send" } }
            }
            if slowmode > 0 {
                small { class: "slow", "Slowmode: one message every {words::length(i64::from(slowmode) * 1000)}. What you write sooner is sent when it can be." }
            }
        }
        if polling() {
            NewPoll { space, channel, onclose: move |()| polling.set(false) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::long;

    #[test]
    fn what_is_long_is_said_by_its_words() {
        assert_eq!(long("Hello there"), None);
        assert_eq!((long(&"cat ".repeat(200)), long(&"cat ".repeat(201))), (None, Some(201)));
        assert_eq!((long(&["a"; 15].join("\n")), long(&["a"; 16].join("\n"))), (None, Some(16)));
    }
}
