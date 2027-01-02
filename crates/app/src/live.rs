//! Who is live, and replays: the Live tab of WATCH, the part of a profile, and their cards. A stream's own page is
//! `stream.rs`, and going live is `golive.rs`.
//!
//! The server pushes no news of who is live, so the list is asked for when it is opened, when the connection or
//! the browser tab comes back, and once a minute while WATCH is being looked at. Nothing moves by itself: what is
//! new waits behind a button.
use std::{rc::Rc, time::Duration};

use dioxus::prelude::*;
use purrlor_core::{Status, now, sleep, protocol::{Answer, Code, Id, Query, Stream, StreamNow}};
use serde_json::json;

use crate::{
    files, page, social::{To, Who, called},
    state::{App, At, use_app}, ui::Icon, video::running, words,
};

/// How often the list is asked for while it is on the screen, in milliseconds.
const EVERY: i64 = 60_000;
/// Opening it again, or coming back to the browser tab, doesn't ask again this soon.
const SOON: i64 = 10_000;

/// Whether the server has live streams. Nothing about them shows until it has said so.
pub fn on(app: App) -> bool {
    app.changed();
    app.now().is_some_and(|client| client.streams())
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Lists {
    pub live: Vec<Stream>,
    pub ended: Vec<Stream>,
    pub more: bool,
    /// When it was asked for.
    pub at: i64,
}

impl Lists {
    fn all(&self) -> impl Iterator<Item = &Stream> {
        self.live.iter().chain(&self.ended)
    }

    /// What is on the screen as a newer answer has it, with everything in its place, and how many streams that
    /// answer has that aren't shown.
    fn topped(&self, new: &Self) -> (Self, usize) {
        let find = |stream: &Stream| new.all().find(|there| there.id == stream.id).cloned();
        // One that ended and has no replay yet is in neither list.
        let live = self.live.iter().map(|stream| find(stream).unwrap_or_else(|| Stream { now: StreamNow::default(), ..stream.clone() })).collect();
        let ended = self.ended.iter().map(|stream| find(stream).unwrap_or_else(|| stream.clone())).collect();
        let top = self.all().map(|stream| stream.n).max().unwrap_or(0);
        let fresh = new.all().filter(|stream| (stream.now.live || stream.n > top) && !self.all().any(|there| there.id == stream.id)).count();
        (Self { live, ended, more: self.more, at: new.at }, fresh)
    }

    fn without(&self, id: Id) -> Self {
        let keep = |all: &[Stream]| all.iter().filter(|stream| stream.id != id).cloned().collect();
        Self { live: keep(&self.live), ended: keep(&self.ended), more: self.more, at: self.at }
    }
}

/// One page of the list, and what opens its pictures.
async fn ask(app: App, addresses: files::Addresses, by: Option<Id>, before: Option<i64>) -> Result<Lists, Code> {
    let client = app.now().ok_or(Code::HomeOffline)?;
    let at = now();
    match client.get(Query::Streams { by, before }).await? {
        Answer::Streams { live, ended, more, files } => {
            addresses.take(files);
            Ok(Lists { live, ended, more, at })
        }
        _ => Err(Code::Unknown),
    }
}

#[derive(Clone, Copy)]
pub struct Lives {
    /// The newest answer.
    latest: Signal<Option<Rc<Lists>>>,
    /// What the Live tab shows.
    shown: Signal<Option<Rc<Lists>>>,
    failed: Signal<Option<Code>>,
    asked: CopyValue<i64>,
}

/// Call once, above every screen that shows streams.
pub fn provide() {
    let lives = Lives { latest: use_signal(|| None), shown: use_signal(|| None), failed: use_signal(|| None), asked: use_hook(|| CopyValue::new(0)) };
    use_context_provider(|| lives);
}

pub fn use_lives() -> Lives {
    use_context()
}

impl Lives {
    /// Asks for the newest, unless that was done less than `least` milliseconds ago.
    fn ask(mut self, app: App, addresses: files::Addresses, least: i64) {
        if now() - *self.asked.peek() < least {
            return;
        }
        self.asked.set(now());
        dioxus::core::spawn_forever(async move {
            match ask(app, addresses, None, None).await {
                Ok(lists) => {
                    self.latest.set(Some(Rc::new(lists)));
                    self.failed.set(None);
                }
                Err(code) => self.failed.set(Some(code)),
            }
        });
    }

    pub fn latest(&self) -> Option<Rc<Lists>> {
        self.latest.read().clone()
    }

    /// One that was deleted.
    pub fn forget(mut self, id: Id) {
        for list in [&mut self.latest, &mut self.shown] {
            let without = list.peek().as_ref().map(|there| Rc::new(there.without(id)));
            list.set(without);
        }
    }
}

/// Keeps the list new while WATCH or the home page is on the screen.
#[component]
pub fn Refresh() -> Element {
    let app = use_app();
    let lives = use_lives();
    let addresses = use_context::<files::Addresses>();
    let mut offline = use_hook(|| CopyValue::new(false));
    use_effect(move || {
        if (app.status)() != Status::Online {
            offline.set(true);
        } else if (app.looking)() {
            let back = *offline.peek();
            offline.set(false);
            lives.ask(app, addresses, if back { 0 } else { SOON });
        }
    });
    use_future(move || async move {
        loop {
            sleep(Duration::from_millis(EVERY as u64)).await;
            if *app.status.peek() == Status::Online && *app.looking.peek() {
                lives.ask(app, addresses, EVERY - 1000);
            }
        }
    });
    rsx! {}
}

/// "Live", and how many are.
#[component]
pub fn TabName() -> Element {
    let lives = use_lives();
    let count = lives.latest.read().as_ref().map_or(0, |lists| lists.live.iter().filter(|stream| stream.now.live).count());
    rsx! {
        "Live"
        // Its room is there before the number.
        span { class: "live-count", if count > 0 { " {count}" } }
    }
}

// --- Words --------------------------------------------------------------------------------------------------

/// What a stream is called: its title, or something that says whose and when.
pub fn title_of(stream: &Stream, today: i64) -> String {
    if !stream.title.is_empty() {
        stream.title.clone()
    } else if stream.now.live {
        format!("{} is live", called(&stream.by))
    } else {
        let day = words::day_name(words::day(stream.at), today);
        format!("Stream of {}", if day == "Today" || day == "Yesterday" { day.to_lowercase() } else { day })
    }
}

pub fn watching(viewers: i64) -> String {
    match viewers {
        0 => "Nobody watching".into(),
        many => format!("{many} watching"),
    }
}

/// How long a replay is still there.
pub fn stays(seconds: u64) -> String {
    format!("The replay stays for {}", words::length(seconds.saturating_mul(1000) as i64))
}

/// The line under the writer's name. `since` is when the server said this.
fn line(stream: &Stream, since: i64, now: i64) -> String {
    if stream.now.live {
        let away = if stream.now.away { " · connection lost" } else { "" };
        return format!("{}{away}", watching(stream.now.viewers));
    }
    match stream.seconds.filter(|_| stream.replay.is_some()) {
        Some(seconds) => {
            let left = seconds.saturating_sub(((now - since) / 1000).max(0) as u64);
            format!("{} · stays {}", words::ago(stream.at, now), words::length(left as i64 * 1000))
        }
        None => "Over".into(),
    }
}

// --- Cards --------------------------------------------------------------------------------------------------

#[component]
fn Cover(media: String) -> Element {
    let src = files::use_src(media);
    rsx! {
        if let Some(src) = src() {
            img { src: "{src}&size=thumb", alt: "", decoding: "async", loading: "lazy" }
        }
    }
}

/// `since` is when the server said how it is.
#[component]
pub fn StreamCard(stream: Stream, since: i64) -> Element {
    let at = At::Live(stream.id);
    let title = title_of(&stream, words::day(now()));
    rsx! {
        article { class: "video-card stream-card", "aria-label": "{title}",
            To { at: at.clone(), hidden: true,
                span { class: "thumb",
                    match &stream.cover {
                        Some(cover) => rsx! { Cover { key: "{cover.media}", media: cover.media.clone() } },
                        None => rsx! { span { class: "no-cover", Icon { name: "live" } } },
                    }
                    if stream.now.live {
                        span { class: "on-air", "LIVE" }
                    } else if let Some(seconds) = stream.replay {
                        span { class: "running", "{running(seconds)}" }
                    }
                }
            }
            div { class: "words",
                h3 { To { at, "{title}" } }
                Who { person: stream.by.clone() }
                p { class: "quiet", "{line(&stream, since, now())}" }
            }
        }
    }
}

#[component]
fn Grid(streams: Vec<Stream>, since: i64) -> Element {
    rsx! {
        div { class: "grid",
            for stream in streams {
                StreamCard { key: "{stream.id}", stream, since }
            }
        }
    }
}

/// The button for the next page of replays, which is put after those in `list`.
#[component]
fn More(list: Signal<Option<Rc<Lists>>>, #[props(default)] by: Option<Id>) -> Element {
    let app = use_app();
    let addresses = use_context::<files::Addresses>();
    let mut list = list;
    let mut busy = use_signal(|| false);
    if !list.read().as_ref().is_some_and(|list| list.more) {
        return rsx! {};
    }
    rsx! {
        div { class: "end",
            button { class: "wide", r#type: "button", disabled: busy(),
                onclick: move |_| async move {
                    busy.set(true);
                    let before = list.peek().as_ref().and_then(|list| list.ended.last().map(|stream| stream.n));
                    match ask(app, addresses, by, before).await {
                        Ok(next) => {
                            let now = list.peek().clone();
                            if let Some(now) = now {
                                let mut ended = now.ended.clone();
                                ended.extend(next.ended.into_iter().filter(|stream| !now.ended.iter().any(|there| there.id == stream.id)));
                                list.set(Some(Rc::new(Lists { ended, more: next.more, ..(*now).clone() })));
                            }
                        }
                        Err(code) => app.say_bad(words::why(code)),
                    }
                    busy.set(false);
                },
                "Show more"
            }
        }
    }
}

// --- The Live tab -------------------------------------------------------------------------------------------

#[component]
pub fn LiveTab() -> Element {
    let app = use_app();
    let lives = use_lives();
    let (latest, mut shown) = (lives.latest, lives.shown);
    let mut fresh = use_signal(|| 0_usize);
    // One that was left a while ago isn't what someone was just reading.
    let opened = use_hook(|| {
        let now = now();
        if shown.peek().as_ref().is_some_and(|shown| now - shown.at > EVERY) {
            shown.set(None);
        }
        now
    });
    use_effect(move || {
        let Some(new) = latest() else { return };
        let old = shown.peek().clone();
        match old {
            Some(old) => {
                let (next, many) = old.topped(&new);
                if next != *old {
                    shown.set(Some(Rc::new(next)));
                }
                fresh.set(many);
            }
            None if new.at > opened - EVERY => shown.set(Some(new)),
            None => {}
        }
    });
    let addresses = use_context::<files::Addresses>();
    use_hook(|| {
        if *app.status.peek() == Status::Online {
            lives.ask(app, addresses, SOON);
        }
    });
    let online = (app.status)() == Status::Online;
    let take = move |_| {
        shown.set(latest.peek().clone());
        fresh.set(0);
        page::call("top", &[json!("live-list")]);
    };
    rsx! {
        div { class: "feed-wrap",
            div { id: "live-list", class: "feed", tabindex: "0", role: "region", "aria-label": "Live streams",
                div { class: "column watch",
                    match shown() {
                        Some(lists) => rsx! {
                            section { "aria-label": "Live now",
                                h3 { class: "list-head", "Live now" }
                                if lists.live.is_empty() {
                                    p { class: "nothing quiet", "Nobody is live." }
                                }
                                Grid { streams: lists.live.clone(), since: lists.at }
                            }
                            section { "aria-label": "Past streams",
                                h3 { class: "list-head", "Past streams" }
                                if lists.ended.is_empty() {
                                    p { class: "nothing quiet", "No replays yet." }
                                }
                                Grid { streams: lists.ended.clone(), since: lists.at }
                                More { list: shown }
                            }
                        },
                        None => rsx! {
                            div { class: "end",
                                if let Some(code) = (lives.failed)() {
                                    p { class: "wrong", "{words::why(code)}" }
                                } else if online {
                                    p { class: "quiet", role: "status", "Loading…" }
                                } else {
                                    p { class: "quiet", role: "status", "You're offline. This shows once you're back." }
                                }
                            }
                        },
                    }
                }
            }
            if fresh() > 0 {
                button { class: "fresh", r#type: "button", onclick: take,
                    Icon { name: "up" }
                    if fresh() == 1 { "1 new stream" } else { "{fresh} new streams" }
                }
            }
        }
    }
}

// --- On a profile -------------------------------------------------------------------------------------------

/// One person's streams, asked for when their profile is opened and when the connection comes back.
pub fn use_theirs(account: Memo<Option<Id>>) -> Signal<Option<Rc<Lists>>> {
    let app = use_app();
    let addresses = use_context::<files::Addresses>();
    let mut list = use_signal(|| None);
    let streams = use_memo(move || on(app));
    use_effect(move || {
        let (Some(account), true, Status::Online) = (account(), streams(), (app.status)()) else { return };
        spawn(async move {
            if let Ok(lists) = ask(app, addresses, Some(account), None).await {
                list.set(Some(Rc::new(lists)));
            }
        });
    });
    list
}

/// At the top of their profile while they are live.
#[component]
pub fn LiveNow(list: Signal<Option<Rc<Lists>>>) -> Element {
    let Some(lists) = list().filter(|lists| !lists.live.is_empty()) else { return rsx! {} };
    rsx! {
        section { "aria-label": "Live now", Grid { streams: lists.live.clone(), since: lists.at } }
    }
}

/// Under their videos.
#[component]
pub fn Past(list: Signal<Option<Rc<Lists>>>, account: Id) -> Element {
    let Some(lists) = list().filter(|lists| !lists.ended.is_empty()) else { return rsx! {} };
    rsx! {
        section { "aria-label": "Past streams",
            h3 { class: "list-head", "Past streams" }
            Grid { streams: lists.ended.clone(), since: lists.at }
            More { list, by: account }
        }
    }
}

#[cfg(test)]
mod tests {
    use purrlor_core::protocol::Person;

    use super::*;

    fn stream(n: i64, live: bool) -> Stream {
        let by = Person { account: Id::new(), name: "@mochi:x".into(), display: "Mochi".into(), avatar: None, color: None };
        Stream { id: Id::new(), n, at: 0, by, title: String::new(), cover: None, now: StreamNow { live, away: false, viewers: 0 }, replay: (!live).then_some(90), seconds: (!live).then_some(3 * 24 * 3600) }
    }

    #[test]
    fn what_is_new_waits_and_nothing_else_moves() {
        let (old_live, ending, old_past) = (stream(3, true), stream(4, true), stream(2, false));
        let shown = Lists { live: vec![ending.clone(), old_live.clone()], ended: vec![old_past.clone()], more: true, at: 1 };
        let mut watched = old_live.clone();
        watched.now.viewers = 5;
        // One is new, one has ended without a replay yet, and a replay of long ago isn't on this page any more.
        let new = Lists { live: vec![stream(6, true), watched.clone()], ended: vec![stream(1, false)], more: false, at: 2 };
        let (next, fresh) = shown.topped(&new);
        assert_eq!(fresh, 1);
        assert_eq!(next.live.iter().map(|stream| (stream.n, stream.now.live)).collect::<Vec<_>>(), [(4, false), (3, true)]);
        assert_eq!((next.live[1].now.viewers, &next.ended, next.more, next.at), (5, &vec![old_past], true, 2));
        assert_eq!(next.without(ending.id).live.len(), 1);
    }

    #[test]
    fn streams_are_called_something() {
        let mut one = stream(1, true);
        assert_eq!(title_of(&one, 0), "Mochi is live");
        one.now.live = false;
        // A noon in spring, so that no time zone makes it another year.
        one.at = 100 * 86_400_000 + 43_200_000;
        let day = words::day(one.at);
        assert_eq!(title_of(&one, day), "Stream of today");
        assert_eq!(title_of(&one, day + 1), "Stream of yesterday");
        assert!(title_of(&one, day + 9).ends_with("1970"));
        one.title = "Naps".into();
        assert_eq!(title_of(&one, 0), "Naps");
    }

    #[test]
    fn the_line_under_a_card() {
        let mut live = stream(1, true);
        assert_eq!(line(&live, 0, 0), "Nobody watching");
        (live.now.viewers, live.now.away) = (2, true);
        assert_eq!(line(&live, 0, 0), "2 watching · connection lost");
        // A day after the server said it, there is a day less.
        let past = stream(1, false);
        assert_eq!(line(&past, 0, 24 * 3_600_000), "1 day ago · stays 2 days");
        assert_eq!(line(&Stream { replay: None, ..past }, 0, 0), "Over");
        assert_eq!(stays(7200), "The replay stays for 2 hours");
    }
}
