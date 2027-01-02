//! A stream's page: the player while it is live, the replay once it is over, and the chat beside it.
use std::{rc::Rc, time::Duration};

use dioxus::prelude::*;
use purrlor_core::{Room, Status, now, sleep, protocol::{Action, Answer, Code, File, Id, Line, MAX_TITLE, Query, Replay, Reported, Stream, StreamPage}};
use serde_json::json;

use crate::{
    files, golive::use_air, host, live::{self, use_lives}, page::{self, use_page}, social::{self, Face, Who, called},
    state::{App, At, Open, Watching, use_app}, stream_chat::Chat, ui::{Dialog, Field, Icon}, video::running, words,
};

/// What `get stream` said, and when.
#[derive(Debug, PartialEq)]
struct Got {
    page: StreamPage,
    at: i64,
}

impl Got {
    /// Until when the addresses of the replay surely work.
    fn until(&self) -> i64 {
        self.at + 1000 * if self.page.files.seconds > 0 { self.page.files.seconds as i64 } else { 3600 }
    }
}

/// How often someone who isn't signed in asks how a live stream goes on: nothing is told to them.
const AGAIN: Duration = Duration::from_secs(6);

/// `visiting` is someone who isn't signed in.
async fn ask(app: App, addresses: files::Addresses, id: Id, visiting: bool) -> Result<Rc<Got>, Code> {
    let at = now();
    if visiting {
        let page = social::get::<StreamPage>(format!("public/streams/{id}")).await.map_err(|failure| failure.code)?;
        addresses.take(page.files.clone());
        crate::everyone::wear(app, &page.worn);
        return Ok(Rc::new(Got { page, at }));
    }
    let client = app.now().ok_or(Code::HomeOffline)?;
    match client.get(Query::Stream { stream: id }).await? {
        Answer::Stream(page) => {
            addresses.take(page.files.clone());
            Ok(Rc::new(Got { page: *page, at }))
        }
        _ => Err(Code::Unknown),
    }
}

/// What the video of a stream says when it can't be played at all.
fn unplayable() -> &'static str {
    if cfg!(all(target_os = "linux", feature = "desktop")) {
        "This stream can't be played here. On Linux, H.264 needs the package gstreamer1.0-libav."
    } else {
        "This stream can't be played here: the browser doesn't play its format."
    }
}

/// Where streams would be on a server without them.
#[component]
pub fn NotHere() -> Element {
    let app = use_app();
    let known = app.sure(None);
    rsx! {
        div { class: "feed", tabindex: "0", div { class: "column", div { class: "end",
            p { class: "nothing quiet", role: "status", if known { "There is nothing here." } else { "Loading…" } }
        } } }
    }
}

#[component]
pub fn StreamScreen(id: Id, sign_in: Option<EventHandler<()>>) -> Element {
    let app = use_app();
    let visiting = sign_in.is_some();
    let addresses = use_context::<files::Addresses>();
    let mut got = use_signal(|| None::<Rc<Got>>);
    let mut failed = use_signal(|| None::<Code>);
    // `enter` says that this is the first time, so the chat starts from what comes.
    let load = use_callback(move |enter: bool| {
        spawn(async move {
            match ask(app, addresses, id, visiting).await {
                Ok(new) => {
                    if enter && let Some(client) = app.now() {
                        client.enter(Some(&new.page));
                    }
                    got.set(Some(new));
                    failed.set(None);
                }
                Err(code) => failed.set(Some(code)),
            }
        });
    });
    let missing = use_memo(move || got.read().is_none());
    use_effect(move || {
        if (visiting || (app.status)() == Status::Online) && missing() {
            load.call(true);
        }
    });
    use_future(move || async move {
        if !visiting {
            return;
        }
        loop {
            sleep(AGAIN).await;
            if *app.looking.peek() && got.peek().as_ref().is_some_and(|got| got.page.stream.now.live) {
                load.call(false);
            }
        }
    });
    use_drop(move || {
        if let Some(client) = app.now().filter(|client| client.room().is_some_and(|room| room.stream == id)) {
            client.enter(None);
        }
    });
    // The chat and how it stands, as the server goes on telling.
    let room = use_memo(move || {
        app.changed();
        if visiting {
            return got.read().as_ref().map(|got| Rc::new(Room::of(&got.page)));
        }
        got.read().as_ref()?;
        app.now().and_then(|client| client.room()).filter(|room| room.stream == id).map(Rc::new)
    });
    let gone = room.read().as_ref().is_some_and(|room| room.gone) || failed() == Some(Code::NotFound);
    let again = use_callback(move |()| load.call(false));
    if gone && visiting {
        return rsx! { div { class: "feed", tabindex: "0", div { class: "column", social::Closed { sign_in } } } };
    }
    let Some(got) = got().filter(|_| !gone) else {
        return rsx! {
            div { class: "feed", tabindex: "0", div { class: "column", div { class: "end",
                if gone {
                    p { class: "nothing quiet", "This stream is gone. Replays are kept for a few days." }
                } else if let Some(code) = failed() {
                    p { class: "wrong", "{words::why(code)}" }
                    button { class: "wide", r#type: "button", onclick: move |_| load.call(true), "Try again" }
                } else if visiting || (app.status)() == Status::Online {
                    p { class: "quiet", role: "status", "Loading…" }
                } else {
                    p { class: "quiet", role: "status", "You're offline. This shows once you're back." }
                }
            } } }
        };
    };
    rsx! { Shown { id, got, room, again, sign_in } }
}

#[component]
fn Shown(id: Id, got: Rc<Got>, room: Memo<Option<Rc<Room>>>, again: Callback<()>, sign_in: Option<EventHandler<()>>) -> Element {
    let app = use_app();
    let mut stream = got.page.stream.clone();
    if let Some(room) = room() {
        stream.title.clone_from(&room.title);
        stream.now = room.now.clone();
    }
    let live = stream.now.live;
    // Once someone watches the replay it stays, and one that comes while they are here waits for them.
    let mut replaying = use_signal(|| !got.page.stream.now.live);
    let title = live::title_of(&stream, words::day(now()));
    let account = app.account().map(|account| account.id);
    let own = account == Some(stream.by.account);
    let replay = got.page.replay.clone();
    rsx! {
        div { class: "live-page",
            div { class: "live-main",
                if live {
                    if let Some(path) = got.page.watch.clone() {
                        LivePlayer { key: "{id}", id, path, name: called(&stream.by), title: title.clone(), away: stream.now.away, full: got.page.full, own, cover: stream.cover.clone() }
                    } else {
                        // It went live again, or the page is from before: there is no address yet.
                        Again { again }
                    }
                } else if replaying() && !replay.is_empty() {
                    Replays { id, parts: replay, until: got.until(), title: title.clone(), cover: stream.cover.clone(), again }
                } else {
                    Over { ready: !replay.is_empty(), watch: move |()| replaying.set(true), again }
                }
                About { id, stream: stream.clone(), title, own, moderator: got.page.moderator }
            }
            Chat { stream: id, streamer: stream.by.account, moderator: got.page.moderator, muted: got.page.muted, asked: got.at, live, room, again, sign_in }
        }
    }
}

#[component]
fn Again(again: Callback<()>) -> Element {
    use_future(move || async move {
        for attempt in 0..=u32::MAX {
            sleep(Duration::from_secs(pause(attempt))).await;
            again.call(());
        }
    });
    rsx! { div { class: "watch-player", div { class: "no-picture", p { "Loading…" } } } }
}

/// It is over. The replay takes a moment, so it is asked for a few times, and then only when someone wants.
#[component]
fn Over(ready: bool, watch: EventHandler<()>, again: Callback<()>) -> Element {
    let mut gave_up = use_signal(|| false);
    let mut round = use_signal(|| 0);
    // As it is now, not as it was when the waiting began.
    let mut there = use_hook(|| CopyValue::new(ready));
    there.set(ready);
    use_resource(move || async move {
        let _ = round();
        for seconds in [2, 4, 8, 16, 30] {
            sleep(Duration::from_secs(seconds)).await;
            if *there.peek() {
                return;
            }
            again.call(());
        }
        gave_up.set(true);
    });
    rsx! {
        div { class: "watch-player", div { class: "no-picture", role: "status",
            p { "The stream is over." }
            if ready {
                button { class: "main", r#type: "button", onclick: move |_| watch.call(()), Icon { name: "play" } "Watch the replay" }
            } else if gave_up() {
                p { class: "quiet", "There is no replay yet." }
                button { class: "wide", r#type: "button", onclick: move |_| { gave_up.set(false); round += 1; }, "Look again" }
            } else {
                p { class: "quiet", "The replay is being made…" }
            }
        } }
    }
}

// --- Live ---------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
enum State {
    Loading,
    Playing,
    /// The server has no room for another viewer.
    Full,
    Stuck,
    /// The browser can't play what it sends.
    Codec,
    /// The player itself couldn't be fetched.
    Missing,
}

/// How long to wait before the `attempt`th try, from 0.
fn pause(attempt: u32) -> u64 {
    [2, 4, 8, 16, 30, 60][attempt.min(5) as usize]
}

/// The player. `path` is the playlist as `get stream` gave it.
#[component]
fn LivePlayer(id: Id, path: String, name: String, title: String, away: bool, full: bool, own: bool, cover: Option<File>) -> Element {
    let app = use_app();
    let addresses = use_context::<files::Addresses>();
    let visiting = social::visiting();
    let element = use_hook(|| format!("live-{}", Id::new()));
    let mut state = use_signal(|| if full { State::Full } else { State::Loading });
    let mut behind = use_signal(|| false);
    // One's own stream starts without sound: with a microphone on it would howl.
    let mut muted = use_signal(|| own);
    let mut ready = use_hook(|| CopyValue::new(false));
    let mut tries = use_hook(|| CopyValue::new(0_u32));
    // They only listen: then the picture isn't even fetched, where it comes apart from the sound.
    let mut listening = use_signal(|| false);
    let mut silent = use_signal(|| false);
    // Only the newest of what waits to try again does.
    let mut turn = use_hook(|| CopyValue::new(0_u64));
    // The address, and when it was got: it stands for a day.
    let mut address = use_hook(|| CopyValue::new((path, now())));
    let mut was_away = use_hook(|| CopyValue::new(away));
    let player = use_callback({
        let element = element.clone();
        move |what: &'static str| {
            let url = format!("{}{}", host::origin(), address.peek().0);
            page::call("live", &[json!("player"), json!(what), json!(element), json!(url), json!(*listening.peek())]);
        }
    });
    let source = use_callback(move |()| {
        turn += 1;
        if *ready.peek() && !*was_away.peek() {
            player.call("source");
        }
    });
    let retry = use_callback(move |code: u64| {
        let attempt = *tries.peek();
        tries.set(attempt + 1);
        turn += 1;
        let this = *turn.peek();
        spawn(async move {
            sleep(Duration::from_secs(pause(attempt))).await;
            if *turn.peek() != this {
                return;
            }
            // Full only needs patience. Anything else may be an address that has run out.
            let old = now() - address.peek().1 > 23 * 3_600_000 || (code != 503 && attempt > 0);
            if old && let Ok(got) = ask(app, addresses, id, visiting).await && let Some(watch) = got.page.watch.clone() {
                address.set((watch, now()));
            }
            if *turn.peek() == this {
                source.call(());
            }
        });
    });
    use_effect(use_reactive!(|away| {
        if away == *was_away.peek() {
            return;
        }
        was_away.set(away);
        if away {
            turn += 1;
            player.call("hold");
        } else {
            tries.set(0);
            source.call(());
        }
    }));
    let about = use_hook(|| json!({ "id": element, "muted": own }).to_string());
    use_page("play", about, move |news| {
        if news["ready"] == true {
            ready.set(true);
            source.call(());
        } else if news["playing"] == true {
            tries.set(0);
            state.set(State::Playing);
        } else if let Some(code) = news["stuck"].as_u64() {
            // While they are away there is nothing to get, and news comes when they are back.
            if !*was_away.peek() {
                state.set(if code == 503 { State::Full } else { State::Stuck });
                retry.call(code);
            }
        } else if let Some(now) = news["behind"].as_bool() {
            behind.set(now);
        } else if let Some(now) = news["muted"].as_bool() {
            muted.set(now);
        } else if news["silent"] == true {
            silent.set(true);
        } else if news["codec"] == true {
            turn += 1;
            state.set(State::Codec);
        } else if news["unfetched"] == true {
            state.set(State::Missing);
        }
    });
    let poster = use_poster(cover);
    let (unmute, newest) = (element.clone(), element.clone());
    let note = if away {
        Some(format!("{name} lost the connection. The stream goes on if they come back."))
    } else {
        match state() {
            State::Full => Some("The server has no room for more viewers. The chat works, and the picture is tried again now and then.".into()),
            State::Stuck => Some("The stream can't be reached. Trying again…".into()),
            State::Codec => Some(unplayable().into()),
            State::Missing => Some("The player couldn't be fetched. Reload to try again.".into()),
            State::Loading | State::Playing => None,
        }
    };
    rsx! {
        div { class: "watch-player",
            video { id: "{element}", controls: true, "data-listening": if listening() { "true" }, "playsinline": "true", poster: poster().map(|src| format!("{src}&size=thumb")), "aria-label": "{title}" }
            if listening() {
                div { class: "only-sound", role: "status",
                    Icon { name: "headphones" }
                    p { if silent() { "This stream has no sound." } else { "Listening only. The picture is off to save data." } }
                }
            }
            button { class: "listen", r#type: "button", "aria-pressed": if listening() { "true" } else { "false" },
                onclick: move |_| {
                    silent.set(false);
                    listening.toggle();
                    tries.set(0);
                    source.call(());
                },
                if listening() { "Show the picture" } else { "Only the sound" }
            }
            if muted() && state() == State::Playing {
                button { class: "sound-on", r#type: "button", onclick: move |_| { muted.set(false); page::call("sound", &[json!(unmute)]); }, Icon { name: "muted" } "Turn the sound on" }
            }
            if let Some(note) = note {
                p { class: "live-note", role: "status", "{note}" }
            } else if behind() {
                button { class: "to-live", r#type: "button", onclick: move |_| { behind.set(false); page::call("live", &[json!("player"), json!("newest"), json!(newest)]); }, "Go to live" }
            }
        }
    }
}

fn use_poster(cover: Option<File>) -> Memo<Option<String>> {
    let media = cover.map(|cover| cover.media).unwrap_or_default();
    let app = use_app();
    let addresses = use_context::<files::Addresses>();
    let wanted = use_hook(|| media.clone());
    use_effect({
        let wanted = wanted.clone();
        move || {
            if !wanted.is_empty() && (app.status)() == Status::Online && addresses.known(&wanted).is_none() {
                addresses.want(app, wanted.clone());
            }
        }
    });
    use_memo(move || addresses.known(&wanted).map(|(url, _)| url))
}

// --- The replay ---------------------------------------------------------------------------------------------

/// The parts of a replay, one after the other, in the player of videos. An address runs out, and the page says
/// when it wants a new one.
#[component]
fn Replays(id: Id, parts: Vec<Replay>, until: i64, title: String, cover: Option<File>, again: Callback<()>) -> Element {
    let element = use_hook(|| format!("replay-{id}"));
    let mut part = use_signal(|| 0_usize);
    let mut muted = use_signal(|| false);
    let mut broken = use_signal(|| false);
    let mut ready = use_hook(|| CopyValue::new(false));
    let paths: Vec<String> = parts.iter().map(|part| part.path.clone()).collect();
    let mut now_there = use_hook(|| CopyValue::new((paths.clone(), until)));
    if now_there.peek().0 != paths {
        now_there.set((paths.clone(), until));
    }
    let give = use_callback({
        let element = element.clone();
        move |from: Option<f64>| {
            let (paths, until) = now_there.peek().clone();
            if let Some(path) = paths.get(*part.peek()) {
                page::call("source", &[json!(element), json!(format!("{}{path}", host::origin())), json!(until), json!(from)]);
            }
        }
    });
    let play = use_callback(move |at: usize| {
        part.set(at);
        give.call(Some(0.0));
    });
    // New addresses: the player goes on at the same second.
    use_effect(use_reactive!(|paths, until| {
        let _ = (paths, until);
        if *ready.peek() {
            give.call(None);
        }
    }));
    let many = parts.len();
    use_page("player", element.clone(), move |news| {
        if news["ready"] == true {
            ready.set(true);
            give.call(None);
        } else if news["again"] == true {
            again.call(());
        } else if news["ended"] == true && *part.peek() + 1 < many {
            let next = *part.peek() + 1;
            play.call(next);
        } else if let Some(now) = news["muted"].as_bool() {
            muted.set(now);
        } else if news["broken"] == true {
            broken.set(true);
        }
    });
    let poster = use_poster(cover);
    let unmute = element.clone();
    let file = |at: usize| files::escaped(&if many == 1 { format!("{title}.mp4") } else { format!("{title} {}.mp4", at + 1) });
    rsx! {
        div { class: "watch-player",
            video { id: "{element}", controls: true, preload: "auto", "playsinline": "true", poster: poster().map(|src| format!("{src}&size=thumb")), "aria-label": "{title}" }
            if muted() {
                button { class: "sound-on", r#type: "button", onclick: move |_| { muted.set(false); page::call("sound", &[json!(unmute)]); }, Icon { name: "muted" } "Turn the sound on" }
            }
        }
        if broken() {
            p { class: "wrong", role: "alert", "{unplayable()}" }
        }
        ul { class: "parts-list", "aria-label": "The replay",
            for (at, one) in parts.iter().enumerate() {
                li { key: "{at}",
                    if many > 1 {
                        button { class: "wide", r#type: "button", "aria-pressed": if part() == at { "true" } else { "false" }, onclick: move |_| play.call(at), "Part {at + 1} · {running(one.seconds)}" }
                    }
                    a { class: "link", href: "{host::origin()}{one.path}?name={file(at)}", download: true, target: "_blank", rel: "noopener noreferrer",
                        "aria-label": if many > 1 { "Save part {at + 1}" } else { "Save the replay" },
                        Icon { name: "download" }
                        "Save ({files::bytes(one.size)})"
                    }
                }
            }
        }
    }
}

// --- About it, and what can be done -------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
enum Asking {
    End,
    Delete,
}

#[component]
fn About(id: Id, stream: Stream, title: String, own: bool, moderator: bool) -> Element {
    let app = use_app();
    let lives = use_lives();
    let air = use_air();
    let visiting = social::visiting();
    let mut asking = use_signal(|| None::<Asking>);
    let mut renaming = use_signal(|| false);
    let mut busy = use_signal(|| false);
    let live = stream.now.live;
    let about = if live {
        format!("{} · started {}", live::watching(stream.now.viewers), words::ago(stream.at, now()))
    } else {
        let stays = stream.seconds.filter(|_| stream.replay.is_some()).map(|seconds| format!(" · {}", live::stays(seconds))).unwrap_or_default();
        format!("{}{stays}", words::ago(stream.at, now()))
    };
    let yes = move |_| async move {
        let Some(what) = *asking.peek() else { return };
        let Some(client) = app.now() else { return };
        busy.set(true);
        let done = match what {
            Asking::End if air.is_sending(id) => {
                air.end(app);
                Ok(())
            }
            Asking::End => client.act_now(Action::StreamEnd { stream: id }).await,
            Asking::Delete => client.act_now(Action::StreamDelete { stream: id }).await,
        };
        busy.set(false);
        match done {
            Ok(()) => {
                asking.set(None);
                if what == Asking::Delete {
                    lives.forget(id);
                    app.move_to(At::Watch(Watching::Live));
                }
            }
            Err(Code::Conflict) if what == Asking::Delete => app.say_bad("The replay is still being made. Try again in a moment."),
            Err(code) => app.say_bad(words::why(code)),
        }
    };
    rsx! {
        div { class: "live-about",
            h1 { class: "video-title", "{title}" }
            div { class: "live-by",
                Face { person: stream.by.clone(), small: true }
                Who { person: stream.by.clone() }
            }
            p { class: "quiet live-numbers", "{about}" }
            div { class: "row",
                if own && live {
                    button { class: "wide", r#type: "button", onclick: { let title = stream.title.clone(); move |_| app.show(Open::ShareStream(id, title.clone())) }, Icon { name: "copy" } "Share" }
                } else {
                    button { class: "wide", r#type: "button", title: "Copy or share the link", onclick: { let title = title.clone(); move |_| { let title = title.clone(); async move { app.hand_on(&At::Live(id), &title).await; } } }, Icon { name: "copy" } "Share" }
                }
                if own && !live {
                    SaveChat { stream: stream.clone() }
                }
            }
            if moderator {
                div { class: "row",
                    if own {
                        button { class: "wide", r#type: "button", "aria-expanded": if renaming() { "true" } else { "false" }, onclick: move |_| renaming.toggle(), "Change the title" }
                    }
                    if live {
                        button { class: "wide danger", r#type: "button", onclick: move |_| asking.set(Some(Asking::End)), "End the stream" }
                    } else {
                        button { class: "wide danger", r#type: "button", onclick: move |_| asking.set(Some(Asking::Delete)), "Delete" }
                    }
                }
            }
            if !own && !visiting {
                button { class: "link", r#type: "button", onclick: { let what = format!("a stream of {}", crate::social::called(&stream.by)); move |_| app.show(Open::Report(Reported::Stream { stream: id }, what.clone(), None)) }, "Report" }
            }
            if renaming() && own {
                Rename { id, title: stream.title.clone(), done: move |()| renaming.set(false) }
            }
        }
        if let Some(what) = asking() {
            Dialog { title: if what == Asking::End { "End the stream?" } else { "Delete this stream?" }, onclose: move |()| asking.set(None),
                div { class: "body",
                    p {
                        match what {
                            Asking::End if own => "OBS is cut off, and the stream key rests for an hour. “Go live” can make it work again.",
                            Asking::End => "Their OBS is cut off, and their stream key rests for an hour.",
                            Asking::Delete => "Its replay and chat go with it, and can't be brought back.",
                        }
                    }
                    div { class: "row",
                        button { class: "wide", r#type: "button", "data-focus": "true", onclick: move |_| asking.set(None), "Cancel" }
                        button { class: "main danger", r#type: "button", disabled: busy(), onclick: yes, if what == Asking::End { "End it" } else { "Delete it" } }
                    }
                }
            }
        }
    }
}

/// What was said, one line for each: when, who and what.
fn log_of(lines: &[Line]) -> String {
    lines.iter().filter(|line| !line.deleted).map(|line| {
        let (time, day) = words::clock_face(line.at);
        format!("{} {time}  {} ({}): {}\n", day.split(' ').next().unwrap_or_default(), called(&line.by), line.by.name, line.text.replace('\n', " "))
    }).collect()
}

/// The streamer keeps the chat, which goes with the replay.
#[component]
fn SaveChat(stream: Stream) -> Element {
    let app = use_app();
    let mut busy = use_signal(|| false);
    let id = stream.id;
    let name = live::title_of(&stream, words::day(now()));
    let save = move |_| {
        let name = name.clone();
        async move {
            let Some(client) = app.now() else { return };
            busy.set(true);
            let mut all: Vec<Line> = vec![];
            let mut before = i64::MAX;
            let wrong = loop {
                match client.get(Query::StreamLines { stream: id, before }).await {
                    Ok(Answer::StreamLines { lines, more, .. }) => {
                        before = lines.first().map_or(0, |line| line.n);
                        let go_on = more && !lines.is_empty();
                        all.splice(0..0, lines);
                        if !go_on {
                            break None;
                        }
                    }
                    Ok(_) => break Some(Code::Unknown),
                    Err(code) => break Some(code),
                }
            };
            busy.set(false);
            if let Some(code) = wrong {
                return app.say_bad(words::why(code));
            }
            let log = log_of(&all);
            if log.is_empty() {
                return app.say("Nobody wrote anything.");
            }
            if let Some(there) = host::save_text(&format!("{name} - chat.txt"), &log) {
                app.say(format!("Saved as {there}."));
            }
        }
    };
    rsx! { button { class: "wide", r#type: "button", disabled: busy(), onclick: save, Icon { name: "download" } "Save the chat" } }
}

#[component]
fn Rename(id: Id, title: String, done: EventHandler<()>) -> Element {
    let app = use_app();
    let new = use_signal(|| title.clone());
    let save = move |event: FormEvent| async move {
        event.prevent_default();
        let Some(client) = app.now() else { return };
        match client.act_now(Action::StreamSet { stream: Some(id), title: Some(new.peek().trim().to_owned()), cover: None }).await {
            Ok(()) => done.call(()),
            Err(code) => app.say_bad(words::why(code)),
        }
    };
    rsx! {
        form { class: "row rename", onsubmit: save,
            Field { label: "Title", value: new, most: MAX_TITLE as i64 }
            button { class: "wide", "Save" }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chat_as_text_has_what_is_still_there() {
        let by = purrlor_core::protocol::Person { account: Id::new(), name: "@mochi:x".into(), display: "Mochi".into(), avatar: None, color: None };
        let line = |n, text: &str| Line { id: Id::new(), n, changed: n, at: 100 * 86_400_000 + 43_200_000, by: by.clone(), text: text.into(), deleted: text.is_empty() };
        let log = log_of(&[line(1, "Hi\nthere"), line(2, ""), line(3, "Bye")]);
        assert_eq!(log.lines().count(), 2);
        assert!(log.starts_with("1970.04.1") && log.contains(":00  Mochi (@mochi:x): Hi there\n") && log.ends_with("Bye\n"), "{log}");
    }

    #[test]
    fn it_waits_longer_each_time() {
        assert_eq!([0, 1, 4, 5, 500].map(pause), [2, 4, 30, 60, 60]);
    }
}
