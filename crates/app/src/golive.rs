//! Going live: the window with what goes into OBS, streaming from this browser, and the bar that stays while that
//! goes on. A stream from here is carried by `web/live.js`; it goes on whatever is on the screen.
use std::{rc::Rc, time::Duration};

use dioxus::prelude::*;
use purrlor_core::{now, sleep, protocol::{Action, Answer, Audience, Id, MAX_TITLE, Muted, Query, StreamProblem, StreamSetup}};
use serde_json::{Value, json};

use crate::{
    call::use_calls, files::{self, Picture}, host, page::{self, use_page}, social::{Face, To, Who, called},
    state::{App, At, encoded, use_app}, ui::{Dialog, Field, Icon, Pick, Switch}, upload::use_uploads, video::{PICTURES, ThumbChoice, running, use_thumbnail}, words,
};

/// The web view of Linux has no WebRTC.
const CAN_SEND: bool = !cfg!(all(target_os = "linux", feature = "desktop"));

/// The element that uploads pictures of the stream.
const FRAME: &str = "air-frame";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// The system is asking for the camera or the screen.
    Asking,
    Preview,
    Starting,
    Live,
    /// The connection broke, and is being made again.
    Again,
}

#[derive(Clone, PartialEq)]
struct Camera {
    id: String,
    name: String,
}

/// Text out of what `live.js` says. Read by hand: it is smaller than deriving it.
fn word(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

#[derive(Clone, PartialEq)]
pub struct OnAir {
    pub stage: Stage,
    screen: bool,
    /// Whether the microphone is on. It is asked for when it first is.
    mic: bool,
    /// Whether the screen's own sound goes along. Without one there is nothing to switch.
    sound: Option<bool>,
    camera: String,
    cameras: Vec<Camera>,
    stream: Option<Id>,
    /// When that went live.
    since: i64,
    viewers: i64,
    /// For how many looks it has been on without the server having a stream.
    unseen: u32,
}

/// The picture that goes out, as the browser counts it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Health {
    wide: u64,
    high: u64,
    /// Pictures a second.
    rate: u64,
    kbps: u64,
}

impl Health {
    /// `1280×720 · 30 fps · 2.4 Mbps`
    fn words(self) -> String {
        if self.wide == 0 {
            return "No picture yet".into();
        }
        let speed = if self.kbps < 1000 { format!("{} kbps", self.kbps) } else { format!("{}.{} Mbps", self.kbps / 1000, self.kbps % 1000 / 100) };
        format!("{}×{} · {} fps · {speed}", self.wide, self.high, self.rate)
    }
}

#[derive(Clone, Copy, PartialEq)]
pub struct Air {
    pub now: Signal<Option<OnAir>>,
    /// Why the last try didn't work.
    failed: Signal<Option<String>>,
    /// Someone is asked whether to end it.
    asking: Signal<bool>,
    /// Apart from `now`, since it is another one every two seconds.
    health: Signal<Option<Health>>,
    /// The stream they have told their followers of.
    told: Signal<Option<Id>>,
}

pub fn use_air() -> Air {
    use_context()
}

fn send(what: &str, about: Value) {
    page::call("live", &[json!(what), about]);
}

/// What a problem of `stream.setup` means.
fn why_not(problem: StreamProblem) -> &'static str {
    match problem {
        StreamProblem::Full => "As many people are live as this server takes. Try again later.",
        StreamProblem::Resting => "The key rests after a stream was ended.",
        StreamProblem::TooFast => "It sent more than the server takes, so the stream was ended.",
        StreamProblem::Format => "The server can't pass on this picture format. H.264 always works.",
        StreamProblem::Offline => "The server can't reach what carries streams. Try again later.",
        StreamProblem::Unknown => "The stream couldn't be started.",
    }
}

/// Why the camera or screen wasn't to be had.
fn refused(what: &str, why: &str) -> &'static str {
    match (what, why) {
        ("screen", "NotAllowedError") => "No screen was shared.",
        ("screen", _) => "This browser can't share a screen.",
        (_, "NotAllowedError") if what == "mic" => "The microphone isn't allowed. Allow it, or stream without it.",
        (_, "NotAllowedError") => "The camera or microphone isn't allowed here. Allow it in the browser's settings.",
        (_, "NotFoundError") => "There is no such camera or microphone here.",
        _ => "The camera or microphone can't be used. Another program may have it.",
    }
}

async fn setup(app: App, addresses: files::Addresses) -> Option<Rc<StreamSetup>> {
    match app.now()?.get(Query::StreamSetup {}).await {
        Ok(Answer::StreamSetup(setup)) => {
            addresses.take(setup.files.clone());
            Some(Rc::new(*setup))
        }
        _ => None,
    }
}

impl Air {
    /// Call once, in the outermost component.
    pub fn provide() -> Self {
        let air = Self { now: use_signal(|| None), failed: use_signal(|| None), asking: use_signal(|| false), health: use_signal(|| None), told: use_signal(|| None) };
        use_context_provider(|| air);
        air
    }

    /// Whether something is being sent from here.
    pub fn is_live(&self) -> bool {
        self.now.peek().as_ref().is_some_and(|air| !matches!(air.stage, Stage::Asking | Stage::Preview))
    }

    /// The same, for what is to change when it does.
    #[cfg(target_os = "android")]
    pub fn on_air(&self) -> bool {
        self.now.read().as_ref().is_some_and(|air| !matches!(air.stage, Stage::Asking | Stage::Preview))
    }

    /// Whether what is sent from here is this stream.
    pub fn is_sending(&self, stream: Id) -> bool {
        self.is_live() && self.now.peek().as_ref().is_some_and(|air| air.stream == Some(stream))
    }

    /// Lets go of a camera that nobody is streaming with yet.
    pub fn drop_preview(self) {
        if self.now.peek().is_some() && !self.is_live() {
            self.stop();
        }
    }

    fn stop(mut self) {
        send("stop", Value::Null);
        self.now.set(None);
        self.asking.set(false);
    }

    /// Ends the stream, after they have said so.
    pub fn end(self, app: App) {
        let known = self.now.peek().as_ref().and_then(|air| air.stream);
        // The camera goes off at once, whatever the server says.
        self.stop();
        let Some(client) = app.now() else { return };
        dioxus::core::spawn_forever(async move {
            let mut stream = known;
            if stream.is_none() {
                let me = app.account().map(|account| account.id);
                if let Ok(Answer::Streams { live, .. }) = client.get(Query::Streams { by: me, before: None }).await {
                    stream = live.first().map(|stream| stream.id);
                }
            }
            if let Some(stream) = stream && client.act_now(Action::StreamEnd { stream }).await.is_err() {
                app.say_bad("The server couldn't be told. The stream ends by itself within two minutes.");
            }
        });
    }

    fn capture(mut self, screen: bool, mic: bool) {
        self.failed.set(None);
        self.now.set(Some(OnAir { stage: Stage::Asking, screen, mic: false, sound: None, camera: String::new(), cameras: Vec::new(), stream: None, since: 0, viewers: 0, unseen: 0 }));
        send("capture", json!({ "screen": screen, "mic": mic }));
    }

    fn change(mut self, work: impl FnOnce(&mut OnAir)) {
        if let Some(air) = self.now.write().as_mut() {
            work(air);
        }
    }

    fn mic(self) {
        let Some(on) = self.now.peek().as_ref().map(|air| air.mic) else { return };
        self.change(|air| air.mic = !on);
        send("mic", json!(!on));
    }

    fn sound(self) {
        let Some(on) = self.now.peek().as_ref().and_then(|air| air.sound) else { return };
        self.change(|air| air.sound = Some(!on));
        send("sound", json!(!on));
    }

    fn hear(mut self, app: App, addresses: files::Addresses, news: &Value) {
        let live = self.is_live();
        let captured = &news["captured"];
        if let Some(health) = news.get("health") {
            let count = |name: &str| health[name].as_u64().unwrap_or(0);
            self.health.set(health.is_object().then(|| Health { wide: count("wide"), high: count("high"), rate: count("rate"), kbps: count("kbps") }));
        } else if let Some(has) = news["sound"].as_bool() {
            // Another screen, as loud as the one before.
            self.change(|air| air.sound = has.then(|| air.sound.unwrap_or(true)));
        } else if captured.is_object() {
            self.change(|air| {
                air.stage = Stage::Preview;
                air.screen = captured["screen"] == true;
                air.mic = captured["mic"] == true;
                air.sound = (captured["sound"] == true).then_some(true);
                air.camera = word(&captured["camera"]);
                air.cameras = captured["cameras"].as_array().into_iter().flatten().map(|camera| Camera { id: word(&camera["id"]), name: word(&camera["name"]) }).collect();
            });
        } else if let Some(what) = news["no"].as_str() {
            let why = refused(what, news["why"].as_str().unwrap_or_default());
            // Another camera that can't be had leaves the one in use.
            if live || self.now.peek().as_ref().is_some_and(|air| air.stage == Stage::Preview) {
                if news["mic"] == false {
                    self.change(|air| air.mic = false);
                }
                if let Some(old) = news["camera"].as_str() {
                    self.change(|air| air.camera = old.to_owned());
                }
                app.say_bad(why);
            } else {
                self.now.set(None);
                self.failed.set(Some(why.into()));
            }
        } else if let Some(state) = news["state"].as_str() {
            self.change(|air| air.stage = if state == "on" { Stage::Live } else { Stage::Again });
        } else if news["failed"].is_u64() {
            self.change(|air| air.stage = Stage::Preview);
            spawn(async move {
                let problem = setup(app, addresses).await.and_then(|setup| setup.problem);
                self.failed.set(Some(problem.map_or("It couldn't be started. Try again.", why_not).into()));
            });
        } else if let Some(why) = news["over"].as_str() {
            self.now.set(None);
            self.asking.set(false);
            if news["on"] == true {
                app.say_bad(match why {
                    "lost" => "The connection was lost for too long, so the stream has ended.",
                    "screen" => "Sharing stopped. Start again within two minutes and the stream goes on.",
                    _ => "The camera stopped. Start again within two minutes and the stream goes on.",
                });
            }
        } else if news["unfetched"] == true {
            self.now.set(None);
            self.failed.set(Some("That couldn't be fetched. Reload to try again.".into()));
        }
    }
}

/// What goes on for as long as someone is signed in: hearing how a stream from here goes.
pub fn use_air_keeper() {
    let (app, air) = (use_app(), use_air());
    let addresses = use_context::<files::Addresses>();
    use_page("onair", "", move |news| air.hear(app, addresses, &news));
    use_future(move || async move {
        let mut air = air;
        loop {
            sleep(Duration::from_secs(if air.now.peek().as_ref().is_some_and(|air| air.stream.is_none()) { 2 } else { 5 })).await;
            if !air.is_live() {
                continue;
            }
            let Some(client) = app.now() else { continue };
            let me = app.account().map(|account| account.id);
            let Ok(Answer::Streams { live, .. }) = client.get(Query::Streams { by: me, before: None }).await else { continue };
            if !air.is_live() {
                continue;
            }
            if let Some(stream) = live.first() {
                air.change(|air| (air.stream, air.since, air.viewers, air.unseen) = (Some(stream.id), stream.at, stream.now.viewers, 0));
                continue;
            }
            // Not there: ended from elsewhere, or never let in.
            air.change(|air| air.unseen += 1);
            let (had, unseen) = air.now.peek().as_ref().map_or((false, 0), |air| (air.stream.is_some(), air.unseen));
            let Some(setup) = setup(app, addresses).await else { continue };
            let why = if setup.resting.is_some() {
                Some(if setup.by_admin { "An admin ended your stream." } else { "Your stream was ended." })
            } else if had {
                Some("The stream has ended.")
            } else if unseen >= 8 {
                Some(setup.problem.map_or("The stream didn't start. Try again.", why_not))
            } else {
                None
            };
            if let Some(why) = why && air.is_live() {
                air.stop();
                air.failed.set(Some(why.into()));
                app.say_bad(why);
            }
        }
    });
    use_drop(move || {
        if air.now.peek().is_some() {
            air.stop();
        }
    });
}

/// That someone is live from here, wherever in the app they are.
#[component]
pub fn AirBar() -> Element {
    let air = use_air();
    let Air { now, mut asking, .. } = air;
    let Some(on) = now().filter(|air| !matches!(air.stage, Stage::Asking | Stage::Preview)) else { return rsx! {} };
    let title = match on.stage {
        Stage::Again => "Connecting again…",
        Stage::Starting => "Going live…",
        _ => "You're live",
    };
    let watching = crate::live::watching(on.viewers);
    let glyph: &'static str = if on.mic { "mic" } else { "mic-off" };
    rsx! {
        section { class: "airbar", "aria-label": "Your stream",
            b { role: "status", "{title}" }
            if let Some(stream) = on.stream {
                Frames { key: "{stream}", stream }
                To { at: At::Live(stream), class: "where", "{watching}" }
            } else {
                span { class: "where" }
            }
            button { class: "plain", r#type: "button", "data-off": if !on.mic { "true" }, title: if on.mic { "Mute" } else { "Unmute" }, "aria-label": if on.mic { "Mute the stream" } else { "Unmute the stream" }, onclick: move |_| air.mic(), Icon { name: glyph } }
            button { class: "end-stream", r#type: "button", onclick: move |_| asking.set(true), "End" }
        }
    }
}

/// Without a picture of one's own choosing, cards and link previews have one of the stream itself, which is made anew
/// every minute.
#[component]
fn Frames(stream: Id) -> Element {
    let (app, air) = (use_app(), use_air());
    let addresses = use_context::<files::Addresses>();
    let files = use_uploads(FRAME.into(), 1, false);
    let chosen = move || async move { setup(app, addresses).await.is_none_or(|setup| setup.cover.is_some()) };
    use_future(move || async move {
        let mut wait = 3;
        loop {
            sleep(Duration::from_secs(wait)).await;
            let on = air.now.peek().as_ref().is_some_and(|air| air.stage == Stage::Live);
            wait = if on { 60 } else { 3 };
            if on && !chosen().await {
                send("frame", json!(FRAME));
            }
        }
    });
    use_effect(move || {
        let Some((key, file)) = files.read().iter().find(|one| one.file.is_some() || one.failed.is_some()).map(|one| (one.key, one.file.clone())) else { return };
        let mut files = files;
        files.write().clear();
        page::call("unpick", &[json!(key)]);
        // One that didn't arrive is made up for by the next.
        if let Some((client, file)) = app.now().zip(file) {
            spawn(async move {
                if !chosen().await {
                    let _ = client.act_now(Action::StreamSet { stream: Some(stream), title: None, cover: Some(file.media) }).await;
                }
            });
        }
    });
    rsx! { div { id: FRAME, hidden: true } }
}

#[component]
pub fn EndAsk() -> Element {
    let (app, air) = (use_app(), use_air());
    let mut asking = air.asking;
    if !asking() {
        return rsx! {};
    }
    rsx! {
        Dialog { title: "End the stream?", onclose: move |()| asking.set(false),
            div { class: "body",
                p { "Your camera and microphone stop. OBS is cut off too, and your stream key rests for an hour." }
                div { class: "row",
                    button { class: "wide", r#type: "button", "data-focus": "true", onclick: move |_| asking.set(false), "Cancel" }
                    button { class: "main danger", r#type: "button", onclick: move |_| air.end(app), "End it" }
                }
            }
        }
    }
}

// --- The window ---------------------------------------------------------------------------------------------

#[component]
pub fn GoLive() -> Element {
    let (app, air) = (use_app(), use_air());
    let addresses = use_context::<files::Addresses>();
    let mut got = use_signal(|| None::<Rc<StreamSetup>>);
    let mut title = use_signal(String::new);
    let mut browser = use_signal(|| CAN_SEND && air.now.peek().is_some());
    let load = use_callback(move |()| {
        spawn(async move {
            if let Some(new) = setup(app, addresses).await {
                if got.peek().is_none() {
                    title.set(new.title.clone());
                }
                got.set(Some(new));
            }
        });
    });
    // OBS starts without a word to this app, so it is looked for while this is open.
    use_future(move || async move {
        loop {
            load.call(());
            sleep(Duration::from_secs(3)).await;
        }
    });
    // Fetched now, so that asking for a screen comes right after the click.
    use_hook(move || {
        if CAN_SEND && air.now.peek().is_none() {
            send("stop", Value::Null);
        }
    });
    use_drop(move || {
        air.drop_preview();
        // Why it didn't work was read by now.
        let mut failed = air.failed;
        failed.set(None);
    });
    rsx! {
        Dialog { title: "Go live", wide: true, onclose: move |()| app.close(),
            div { class: "body social-window golive",
                if let Some(setup) = got() {
                    Status { setup: setup.clone(), load }
                    p { class: "quiet", "Anyone on the web can watch your stream and read its chat, also without an account." }
                    Details { setup: setup.clone(), title, load }
                    if CAN_SEND {
                        div { class: "places", role: "group", "aria-label": "How to stream",
                            button { r#type: "button", "aria-pressed": if !browser() { "true" } else { "false" }, onclick: move |_| browser.set(false), "With OBS" }
                            button { r#type: "button", "aria-pressed": if browser() { "true" } else { "false" }, onclick: move |_| browser.set(true), "From this browser" }
                        }
                    } else {
                        p { class: "quiet", "Stream with OBS. This app's window can't send a camera or screen; for that, open Purrlor in a browser." }
                    }
                    if browser() {
                        Browser { setup: setup.clone(), title }
                    } else {
                        Obs { setup: setup.clone(), load }
                    }
                    Quiet {}
                } else {
                    p { class: "quiet", role: "status", "Loading…" }
                }
            }
        }
    }
}

/// Whether they are live, why not, and what can be done.
#[component]
fn Status(setup: Rc<StreamSetup>, load: Callback<()>) -> Element {
    let app = use_app();
    let ready = move |_| async move {
        let Some(client) = app.now() else { return };
        match client.act_now(Action::StreamReady {}).await {
            Ok(()) => load.call(()),
            Err(code) => app.say_bad(words::why(code)),
        }
    };
    let resting = setup.resting.map(|seconds| words::length(seconds as i64 * 1000));
    rsx! {
        if let Some(stream) = setup.live {
            div { class: "notice live-now", role: "status",
                b { "You're live." }
                To { at: At::Live(stream), class: "wide", "Open your stream" }
            }
            TellOthers { stream, title: setup.title.clone() }
        }
        if let Some(left) = resting {
            div { class: "notice", role: "status",
                if setup.by_admin {
                    p { "An admin ended your stream. Your stream key rests for {left}, and only waiting helps." }
                } else {
                    p { "Your stream key rests for {left}, since the stream was ended from an app." }
                    button { class: "wide", r#type: "button", onclick: ready, "Make the key work again" }
                    small { "Stop OBS first if it is still trying. Just after a stream it takes ten seconds more." }
                }
            }
        } else if let Some(problem) = setup.problem.filter(|_| setup.live.is_none()) {
            p { class: "notice wrong", role: "alert", "{why_not(problem)}" }
        }
    }
}

/// The title and picture.
#[component]
fn Details(setup: Rc<StreamSetup>, title: Signal<String>, load: Callback<()>) -> Element {
    let app = use_app();
    let thumbnail = use_thumbnail("live-thumb".into());
    let mut busy = use_signal(|| false);
    let chosen = thumbnail.read().last().and_then(|one| one.file.clone());
    let sending = thumbnail.read().iter().any(|one| one.file.is_none() && one.failed.is_none());
    let changed = title.read().trim() != setup.title || chosen.is_some();
    let set = use_callback(move |(new_title, cover): (Option<String>, Option<String>)| {
        let mut thumbnail = thumbnail;
        spawn(async move {
            let Some(client) = app.now() else { return };
            busy.set(true);
            match client.act_now(Action::StreamSet { stream: None, title: new_title, cover }).await {
                Ok(()) => {
                    for one in thumbnail.peek().iter() {
                        page::call("unpick", &[json!(one.key)]);
                    }
                    thumbnail.write().clear();
                    load.call(());
                    app.say("Saved.");
                }
                Err(code) => app.say_bad(words::why(code)),
            }
            busy.set(false);
        });
    });
    rsx! {
        form { class: "video-form",
            onsubmit: move |event| {
                event.prevent_default();
                let cover = thumbnail.peek().last().and_then(|one| one.file.as_ref().map(|file| file.media.clone()));
                set.call((Some(title.peek().trim().to_owned()), cover));
            },
            Field { label: "Title", value: title, most: MAX_TITLE as i64, hint: "For your next stream, and the one that is live." }
            div { id: "live-thumb",
                if setup.cover.is_none() && thumbnail.read().is_empty() && CAN_SEND {
                    p { class: "quiet", "From this browser, a stream without one shows a picture of itself, renewed every minute." }
                }
                if thumbnail.read().is_empty() {
                    div { class: "row thumb-choice",
                        match &setup.cover {
                            Some(cover) => rsx! { Picture { key: "{cover.media}", file: cover.clone(), wide: 160, high: 90 } },
                            None => rsx! { span { class: "thumb waiting", "No picture" } },
                        }
                        button { class: "link", r#type: "button", "data-pick": "live-thumb", "data-accept": PICTURES, "data-one": "true", "Choose a picture" }
                        if setup.cover.is_some() {
                            button { class: "link danger", r#type: "button", onclick: move |_| set.call((None, Some(String::new()))), "Remove it" }
                        }
                    }
                } else {
                    ThumbChoice { element: "live-thumb", list: thumbnail }
                }
            }
            div { class: "row",
                button { class: "wide", disabled: !changed || sending || busy(), "Save" }
            }
        }
    }
}

fn copy(app: App, text: &str) {
    page::call("copy", &[json!(text)]);
    app.say("Copied.");
}

#[component]
fn Obs(setup: Rc<StreamSetup>, load: Callback<()>) -> Element {
    let app = use_app();
    let mut shown = use_signal(|| false);
    let mut sure = use_signal(|| false);
    let new_key = move |_| async move {
        let Some(client) = app.now() else { return };
        match client.act_now(Action::StreamKey { key: Id::new() }).await {
            Ok(()) => {
                sure.set(false);
                load.call(());
                app.say("New key. Put it into OBS.");
            }
            Err(code) => app.say_bad(words::why(code)),
        }
    };
    let (address, key) = (setup.address.clone(), setup.key.clone());
    rsx! {
        div { class: "obs",
            div { class: "field",
                label { r#for: "obs-server", "Server" }
                div { class: "row",
                    input { id: "obs-server", readonly: true, value: "{setup.address}", spellcheck: "false" }
                    button { class: "wide", r#type: "button", "aria-label": "Copy the server", onclick: move |_| copy(app, &address), "Copy" }
                }
            }
            div { class: "field",
                label { r#for: "obs-key", "Stream key" }
                div { class: "row",
                    input { id: "obs-key", r#type: if shown() { "text" } else { "password" }, readonly: true, value: "{setup.key}", spellcheck: "false", autocomplete: "off" }
                    button { class: "wide", r#type: "button", "aria-pressed": if shown() { "true" } else { "false" }, "aria-label": if shown() { "Hide the key" } else { "Show the key" }, onclick: move |_| shown.toggle(), if shown() { "Hide" } else { "Show" } }
                    button { class: "wide", r#type: "button", "aria-label": "Copy the key", onclick: move |_| copy(app, &key), "Copy" }
                }
                small { "Whoever has it can stream as you." }
            }
            if sure() {
                div { class: "notice",
                    p { "OBS stops working until it has the new key, also if you're live now." }
                    div { class: "row",
                        button { class: "wide", r#type: "button", onclick: move |_| sure.set(false), "Cancel" }
                        button { class: "main danger", r#type: "button", onclick: new_key, "Make a new key" }
                    }
                }
            } else {
                button { class: "link", r#type: "button", onclick: move |_| sure.set(true), "New key" }
            }
            ul { class: "quiet obs-settings",
                li { "In OBS, under Stream: service “Custom”, with the server and key from here (RTMP)." }
                li { "Under Output: H.264, keyframe interval 2 s, at most {setup.bitrate} Kbps with the sound." }
                li { "Start streaming. After a few seconds it shows here that you're live." }
            }
        }
    }
}

#[component]
fn Browser(setup: Rc<StreamSetup>, title: Signal<String>) -> Element {
    let (app, air, calls) = (use_app(), use_air(), use_calls());
    let mut mic = use_signal(|| false);
    let on = (air.now)();
    if calls.now.read().is_some() {
        return rsx! { p { class: "quiet", "You're in a call. Leave it first: this browser can't be in a call and live at once." } };
    }
    let start = {
        let setup = setup.clone();
        move |_| {
            let setup = setup.clone();
            async move {
                // What they typed and didn't save counts too.
                let typed = title.peek().trim().to_owned();
                if typed != setup.title && let Some(client) = app.now() && client.act_now(Action::StreamSet { stream: None, title: Some(typed), cover: None }).await.is_err() {
                    app.say_bad("The title couldn't be saved.");
                }
                // They may have closed it, or left, meanwhile.
                if air.now.peek().as_ref().is_some_and(|air| air.stage == Stage::Preview) {
                    air.change(|air| (air.stage, air.stream, air.unseen) = (Stage::Starting, None, 0));
                    let mut failed = air.failed;
                    failed.set(None);
                    send("send", json!({ "whip": format!("{}{}", host::origin(), setup.whip), "bearer": setup.bearer, "kbps": setup.bitrate }));
                }
            }
        }
    };
    let failed = (air.failed)();
    rsx! {
        div { class: "from-here",
            if let Some(why) = failed {
                p { class: "wrong", role: "alert", "{why}" }
            }
            match on {
                None => rsx! {
                    Switch { label: "With the microphone", on: mic(), onchange: move |now| mic.set(now) }
                    div { class: "row",
                        button { class: "wide", r#type: "button", onclick: move |_| air.capture(false, *mic.peek()), Icon { name: "camera" } "Camera" }
                        button { class: "wide", r#type: "button", onclick: move |_| air.capture(true, *mic.peek()), Icon { name: "screen" } "Screen" }
                    }
                    p { class: "quiet", "You see a preview first. Nothing is sent until you go live." }
                },
                Some(on) if on.stage == Stage::Asking => rsx! {
                    p { class: "quiet", role: "status", "Waiting for the browser…" }
                    button { class: "link", r#type: "button", onclick: move |_| air.drop_preview(), "Cancel" }
                },
                Some(on) => rsx! {
                    Preview {}
                    if on.cameras.len() > 1 {
                        Pick { label: "Camera", inline: true, at: on.camera.clone(), options: on.cameras.iter().map(|camera| (camera.id.clone(), camera.name.clone())).collect::<Vec<_>>(),
                            onpick: move |id: String| {
                                air.change(|air| air.camera.clone_from(&id));
                                send("camera", json!(id));
                            },
                        }
                    }
                    if on.stage != Stage::Preview {
                        Numbers { since: on.since, viewers: on.viewers }
                    }
                    Switch { label: "Microphone", on: on.mic, onchange: move |_| air.mic() }
                    if let Some(open) = on.sound {
                        Switch { label: "Sound of the screen", on: open, onchange: move |_| air.sound() }
                    }
                    if on.screen {
                        button { class: "wide", r#type: "button", onclick: move |_| send("screen", Value::Null), Icon { name: "screen" } "Share another screen" }
                    }
                    if on.stage == Stage::Preview {
                        div { class: "row",
                            button { class: "link", r#type: "button", onclick: move |_| air.drop_preview(), "Cancel" }
                            button { class: "main", r#type: "button", disabled: setup.resting.is_some(), onclick: start, "Go live" }
                        }
                    } else {
                        p { class: "quiet", role: "status",
                            match on.stage {
                                Stage::Starting => "Going live…",
                                Stage::Again => "The connection broke. Trying again…",
                                _ => "You're live. You can close this window: the stream goes on.",
                            }
                        }
                        div { class: "row",
                            // Above, once the window knows of it too.
                            if let Some(stream) = on.stream.filter(|_| setup.live.is_none()) {
                                To { at: At::Live(stream), class: "wide", "Open your stream" }
                            }
                            button { class: "wide danger", r#type: "button", onclick: move |_| { let mut asking = air.asking; asking.set(true); }, "End the stream" }
                        }
                    }
                },
            }
        }
    }
}

/// How the picture goes, for how long it has, and who watches.
#[component]
fn Numbers(since: i64, viewers: i64) -> Element {
    let air = use_air();
    let mut at = use_signal(now);
    use_future(move || async move {
        loop {
            sleep(Duration::from_secs(1)).await;
            at.set(now());
        }
    });
    let passed = if since == 0 { 0 } else { u32::try_from((at() - since) / 1000).unwrap_or(0) };
    rsx! {
        dl { class: "on-air-numbers",
            div { dt { "Picture" } dd { {(air.health)().map_or("No picture yet".into(), Health::words)} } }
            div { dt { "Time" } dd { {running(passed)} } }
            div { dt { "Watching" } dd { "{viewers}" } }
        }
    }
}

/// Where else people can be told of a stream: what opens there has the words in it, to be looked over.
fn elsewhere(link: &str, said: &str) -> [(&'static str, String); 4] {
    let (at, said_there) = (encoded(link), encoded(said));
    [
        ("X", format!("https://x.com/intent/post?text={said_there}&url={at}")),
        ("Bluesky", format!("https://bsky.app/intent/compose?text={}", encoded(&format!("{said} {link}")))),
        ("Reddit", format!("https://www.reddit.com/submit?url={at}&title={said_there}")),
        ("Facebook", format!("https://www.facebook.com/sharer/sharer.php?u={at}")),
    ]
}

/// Ways to tell people of one's stream while it is live.
#[component]
pub fn TellOthers(stream: Id, title: String) -> Element {
    let (app, air) = (use_app(), use_air());
    let mut told = air.told;
    let mut busy = use_signal(|| false);
    let link = format!("{}{}", host::origin(), At::Live(stream).path());
    let said = if title.trim().is_empty() { "I'm live now".to_owned() } else { format!("Live now: {}", title.trim()) };
    let post = {
        let text = format!("{said}\n{link}");
        move |_| {
            let text = text.clone();
            async move {
                busy.set(true);
                if app.settle(Action::PostCreate { post: Id::new(), audience: Audience::Public, text, files: vec![], warning: String::new(), repost: None, video: None, nsfw: false }).await {
                    told.set(Some(stream));
                }
                busy.set(false);
            }
        }
    };
    let posted = told() == Some(stream);
    let named = said.clone();
    rsx! {
        div { class: "tell-others",
            div { class: "field",
                label { r#for: "stream-link", "The link to your stream" }
                div { class: "row",
                    input { id: "stream-link", readonly: true, value: "{link}" }
                    button { class: "wide", r#type: "button", onclick: move |_| { let named = named.clone(); async move { app.hand_on(&At::Live(stream), &named).await; } }, Icon { name: "copy" } "Share" }
                }
            }
            div { class: "row",
                button { class: "wide", r#type: "button", disabled: posted || busy(), onclick: post, if posted { "Posted" } else { "Post to your feed" } }
                for (site, address) in elsewhere(&link, &said) {
                    a { key: "{site}", class: "wide", href: "{address}", target: "_blank", rel: "noreferrer noopener", "{site}" }
                }
            }
        }
    }
}

/// The same as a window of its own, from the stream's page.
#[component]
pub fn ShareStream(stream: Id, title: String) -> Element {
    let app = use_app();
    rsx! {
        Dialog { title: "Share your stream", onclose: move |()| app.close(),
            div { class: "body social-window golive", TellOthers { stream, title } }
        }
    }
}

/// What the camera or screen sends.
#[component]
fn Preview() -> Element {
    let id = use_hook(|| format!("preview-{}", Id::new()));
    use_effect({
        let id = id.clone();
        move || send("show", json!(id))
    });
    rsx! { video { id: "{id}", class: "preview", autoplay: true, muted: true, "playsinline": "true", "data-who": "me", "aria-label": "What you send" } }
}

/// Those one has muted in one's chats.
#[component]
fn Quiet() -> Element {
    let app = use_app();
    let addresses = use_context::<files::Addresses>();
    let mut people = use_signal(Vec::<Muted>::new);
    let load = use_callback(move |()| {
        spawn(async move {
            let Some(client) = app.now() else { return };
            if let Ok(Answer::StreamMuted { people: new, files }) = client.get(Query::StreamMuted {}).await {
                addresses.take(files);
                people.set(new);
            }
        });
    });
    use_hook(move || load.call(()));
    if people.read().is_empty() {
        return rsx! {};
    }
    rsx! {
        section { "aria-label": "Muted in your chats",
            h3 { "Muted in your chats" }
            ul { class: "things",
                for muted in people() {
                    li { key: "{muted.person.account}",
                        Face { person: muted.person.clone(), small: true }
                        div {
                            Who { person: muted.person.clone() }
                            small { if let Some(seconds) = muted.seconds { "For {words::length(seconds as i64 * 1000)} more" } else { "For good" } }
                        }
                        button { class: "link", r#type: "button", "aria-label": "Unmute {called(&muted.person)}",
                            onclick: {
                                let account = muted.person.account;
                                move |_| async move {
                                    let (Some(client), Some(me)) = (app.now(), app.account()) else { return };
                                    match client.act_now(Action::StreamUnmute { streamer: me.id, account }).await {
                                        Ok(()) => load.call(()),
                                        Err(code) => app.say_bad(words::why(code)),
                                    }
                                }
                            },
                            "Unmute"
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_numbers_in_words() {
        let health = Health { wide: 1280, high: 720, rate: 30, kbps: 2450 };
        assert_eq!(health.words(), "1280×720 · 30 fps · 2.4 Mbps");
        assert_eq!(Health { kbps: 640, ..health }.words(), "1280×720 · 30 fps · 640 kbps");
        assert_eq!(Health { wide: 0, ..health }.words(), "No picture yet");
    }

    #[test]
    fn what_opens_elsewhere_holds_one_link() {
        let all = elsewhere("https://purr.example/live/1", "Live now: cats & dogs");
        assert_eq!(all[0].1, "https://x.com/intent/post?text=Live%20now%3A%20cats%20%26%20dogs&url=https%3A%2F%2Fpurr%2Eexample%2Flive%2F1");
        assert!(all.iter().all(|(_, address)| address.matches("https://").count() == 1 && !address.contains(' ')));
    }
}
