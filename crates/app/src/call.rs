//! Calls: which one someone is in, what they send to it, and the screens for it.
//!
//! Something else carries the sound and pictures: `web/call.js` in a browser and on Windows, `call_linux.rs` on
//! Linux. Both are told what to do in the same words and answer with the same news, and nothing here knows which
//! of them it is.
use std::{collections::BTreeMap, time::Duration};

use dioxus::prelude::*;
use purrlor_core::{Status, protocol::{Action, Answer, Channel, Code, Id, InCall, Kind, Member, Permission, Query}, sleep};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[cfg(all(target_os = "linux", feature = "desktop"))]
use crate::call_linux::{send, use_devices, use_news};
#[cfg(feature = "desktop")]
use crate::installed::{hotkeys::{KeySettings, Keys}, keys::{Action as Which, label}};
use crate::{people, page::{self, use_page}, state::{use_crowd, App, At, may, use_app}, ui::{Avatar, Dialog, Icon, Pick, Switch}, words};

/// How often a call that broke off is joined again before giving up, each time after a longer wait.
const TRIES: u32 = 6;
/// The microphone stays open this long after the key is let go: the end of a word comes later than one thinks.
const TAIL: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, Copy, PartialEq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    #[default]
    Joining,
    On,
    /// The connection broke, and is being made again.
    Again,
}

/// Someone in the call, as those who carry it know them.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Person {
    pub id: Id,
    pub speaking: bool,
    pub muted: bool,
    pub camera: bool,
    pub screen: bool,
    /// Their connection is bad.
    pub weak: bool,
}

/// How a call is going.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
pub struct Live {
    pub state: State,
    /// What this device sends.
    pub mic: bool,
    pub camera: bool,
    pub screen: bool,
    /// The browser plays nothing until someone clicks.
    pub silent: bool,
    /// Whether it can share a screen: phones can't.
    pub shares: bool,
    pub people: Vec<Person>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    /// Which try this is, so that late news of another isn't taken for this one's.
    run: u32,
    pub space: Id,
    pub channel: Id,
    pub live: Live,
}

/// A screen or a window that can be shared.
#[derive(Debug, Clone, PartialEq, Deserialize)]
struct Source {
    id: String,
    name: String,
    window: bool,
}

/// What someone chose on this device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Chosen {
    /// The microphone is on when they join.
    mic: bool,
    /// Devices by the ID the system gives them. Empty is whichever the system uses.
    input: String,
    output: String,
    camera: String,
    /// Speak only while a key is held.
    talk: bool,
    key: String,
    /// The desktop app's keys for mute and deafen.
    #[cfg(feature = "desktop")]
    mute: String,
    #[cfg(feature = "desktop")]
    deafen: String,
    /// All of the computer's sound goes with a shared screen.
    sound: bool,
    /// How loud people are here, in percent, where that isn't 100.
    volumes: BTreeMap<Id, u8>,
}

impl Default for Chosen {
    fn default() -> Self {
        Self { mic: true, input: String::new(), output: String::new(), camera: String::new(), talk: false, key: "ControlRight".into(), #[cfg(feature = "desktop")] mute: String::new(), #[cfg(feature = "desktop")] deafen: String::new(), sound: false, volumes: BTreeMap::new() }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub struct Calls {
    app: App,
    pub now: Signal<Option<Call>>,
    pub deaf: Signal<bool>,
    chosen: Signal<Chosen>,
    /// The key to talk is held.
    held: Signal<bool>,
    /// The screens and windows to choose from, where the system has no window of its own for that.
    sources: Signal<Vec<Source>>,
    /// A browser streams from here or is in a call, not both.
    air: crate::golive::Air,
    run: CopyValue<u32>,
    tries: CopyValue<u32>,
}

pub fn use_calls() -> Calls {
    use_context()
}

#[cfg(not(all(target_os = "linux", feature = "desktop")))]
fn send(what: &str, about: Value) {
    page::call("voice", &[json!(what), about]);
}

#[cfg(not(all(target_os = "linux", feature = "desktop")))]
fn use_news(on: impl FnMut(Value) + 'static) {
    use_page("calls", "", on);
}

#[cfg(not(all(target_os = "linux", feature = "desktop")))]
fn use_devices(on: impl FnMut(Value) + 'static) {
    use_page("devices", "", on);
}

impl Calls {
    /// Call once, in the outermost component: a call goes on whatever is on the screen.
    pub fn provide(app: App, air: crate::golive::Air) {
        let calls = Self {
            app,
            air,
            now: use_signal(|| None),
            deaf: use_signal(|| false),
            chosen: use_signal(Chosen::default),
            held: use_signal(|| false),
            sources: use_signal(Vec::new),
            run: use_hook(|| CopyValue::new(0)),
            tries: use_hook(|| CopyValue::new(0)),
        };
        use_context_provider(|| calls);
    }

    pub fn is_in(&self, channel: Id) -> bool {
        self.now.read().as_ref().is_some_and(|call| call.channel == channel)
    }

    /// Whether they want to be heard. With a key to hold that says nothing about now.
    pub fn mic(&self) -> bool {
        self.chosen.read().mic && !(self.deaf)()
    }

    /// The microphone they chose, or nothing.
    pub fn input(&self) -> String {
        self.chosen.peek().input.clone()
    }

    fn change(mut self, change: impl FnOnce(&mut Chosen)) {
        change(&mut self.chosen.write());
        self.app.set_note("voice", &json!(*self.chosen.peek()).to_string());
    }

    pub fn join(mut self, space: Id, channel: Id) {
        if self.air.is_live() {
            return self.app.say("You're live from this browser. End the stream before joining a call.");
        }
        self.air.drop_preview();
        if !self.now.peek().as_ref().is_some_and(|call| call.channel == channel) {
            self.tries.set(0);
            self.enter(space, channel, Duration::ZERO, Live::default());
        }
    }

    /// Asks the server for the way in, and goes. Whatever call there was ends once this one starts.
    fn enter(mut self, space: Id, channel: Id, wait: Duration, live: Live) {
        let run = *self.run.peek() + 1;
        self.run.set(run);
        self.now.set(Some(Call { run, space, channel, live }));
        let current = move || self.now.peek().as_ref().is_some_and(|call| call.run == run);
        // Not in the time of what was clicked: that may go away.
        dioxus::core::spawn_forever(async move {
            sleep(wait).await;
            let Some(client) = self.app.now().filter(|_| current()) else { return };
            let answer = client.get(Query::Voice { space, channel }).await;
            if !current() {
                return;
            }
            match answer {
                Ok(Answer::Voice { address, token }) => {
                    let chosen = self.chosen.peek().clone();
                    let volumes: BTreeMap<Id, f64> = chosen.volumes.iter().map(|(id, percent)| (*id, f64::from(*percent) / 100.0)).collect();
                    send("join", json!({ "call": run, "channel": channel, "address": address, "token": token, "deaf": *self.deaf.peek(), "volumes": volumes, "chosen": chosen }));
                }
                Err(Code::HomeOffline) => self.over("lost"),
                Err(code) => {
                    self.leave();
                    self.app.say_bad(words::why(code));
                }
                Ok(_) => self.leave(),
            }
        });
    }

    pub fn leave(mut self) {
        self.now.set(None);
        self.held.set(false);
        send("leave", Value::Null);
    }

    /// The call ended, and not because they left it.
    fn over(mut self, why: &str) {
        let Some(call) = self.now.peek().clone() else { return };
        let tried = *self.tries.peek();
        if why == "lost" && tried < TRIES {
            self.tries.set(tried + 1);
            let state = if call.live.state == State::Joining { State::Joining } else { State::Again };
            return self.enter(call.space, call.channel, Duration::from_secs(1 << tried), Live { state, ..Live::default() });
        }
        self.now.set(None);
        self.held.set(false);
        match why {
            "elsewhere" => self.app.say("You joined the call on another device, so it ended here."),
            "removed" => self.app.say("You were taken out of the call."),
            "gone" => self.app.say("The call is over: its channel is gone."),
            "old" => self.app.say_bad("Reload this page to join the call. The server's settings have changed since you opened it."),
            _ => self.app.say_bad("The call can't be reached. Try again in a while."),
        }
    }

    fn hear(mut self, news: &Value) {
        let Some(before) = self.now.peek().clone().filter(|call| news["call"] == call.run) else { return };
        if let Ok(live) = Live::deserialize(&news["live"]) {
            let came = live.state == State::On && before.live.state != State::On;
            if live != before.live {
                self.now.set(Some(Call { live, ..before }));
            }
            if came {
                self.tries.set(0);
                // With a key to hold, the microphone is made ready before the first word.
                if self.may_speak() && (self.open() || self.chosen.peek().talk && self.mic()) {
                    send("microphone", json!(self.open()));
                }
            }
        } else if let Ok(sources) = Vec::deserialize(&news["sources"]) {
            self.sources.set(sources);
        } else if let Some(why) = news["over"].as_str() {
            self.over(why);
        } else if let Some(what) = news["no"].as_str() {
            if what == "mic" {
                self.change(|chosen| chosen.mic = false);
            }
            self.app.say_bad(refused(what, news["why"].as_str().unwrap_or_default()));
        }
    }

    /// Whether the microphone should be open at this moment.
    fn open(&self) -> bool {
        let chosen = self.chosen.peek();
        chosen.mic && !*self.deaf.peek() && (!chosen.talk || *self.held.peek())
    }

    fn may_speak(&self) -> bool {
        self.now.peek().as_ref().is_some_and(|call| allowed(self.app, call.space, call.channel, Permission::VoiceSpeak))
    }

    fn set_open(&self) {
        if self.now.peek().is_some() && self.may_speak() {
            send("microphone", json!(self.open()));
        }
    }

    /// Someone who is deafened and wants to speak wants to hear as well.
    pub fn toggle_mic(mut self) {
        let on = !self.mic();
        self.change(|chosen| chosen.mic = on);
        if on && *self.deaf.peek() {
            self.deaf.set(false);
            send("deafen", json!(false));
        }
        self.set_open();
    }

    /// Hears nobody, and isn't heard either: nobody should speak without knowing they get no answer.
    pub fn toggle_deaf(mut self) {
        let deaf = !*self.deaf.peek();
        self.deaf.set(deaf);
        send("deafen", json!(deaf));
        self.set_open();
    }

    pub fn hold(mut self, now: bool) {
        if now {
            self.held.set(true);
            return self.set_open();
        }
        // Not ended with whoever heard the key: the microphone would stay open.
        dioxus::core::spawn_forever(async move {
            // Held again meanwhile, it stays open.
            let before = *self.run.peek();
            self.held.set(false);
            sleep(TAIL).await;
            if !*self.held.peek() && *self.run.peek() == before {
                self.set_open();
            }
        });
    }

    /// The key to talk is let go of at once, when nothing listens for it any more.
    #[cfg(feature = "desktop")]
    pub fn let_go(mut self) {
        self.held.set(false);
        self.set_open();
    }

    #[cfg(feature = "desktop")]
    pub fn keys(&self) -> Keys {
        let chosen = self.chosen.read();
        Keys { talk: chosen.talk, talk_key: chosen.key.clone(), mute: chosen.mute.clone(), deafen: chosen.deafen.clone() }
    }

    #[cfg(feature = "desktop")]
    pub fn set_talk(self, on: bool) {
        self.change(|chosen| chosen.talk = on);
        self.set_open();
    }

    /// An empty key takes the binding away. Says why if the key can't be had.
    #[cfg(feature = "desktop")]
    pub fn bind(self, action: Which, key: String) -> Result<(), &'static str> {
        let mut keys = self.keys();
        keys.bind(action, key)?;
        self.change(|chosen| (chosen.key, chosen.mute, chosen.deafen) = (keys.talk_key, keys.mute, keys.deafen));
        Ok(())
    }

    pub fn volume(&self, account: Id) -> u8 {
        self.chosen.read().volumes.get(&account).copied().unwrap_or(100)
    }

    fn set_volume(self, account: Id, percent: u8) {
        self.change(|chosen| {
            if percent == 100 { chosen.volumes.remove(&account) } else { chosen.volumes.insert(account, percent) };
        });
        send("volume", json!({ "who": account, "loud": f64::from(percent) / 100.0 }));
    }
}

/// Why a microphone, camera or screen couldn't be used.
fn refused(what: &str, why: &str) -> String {
    let what = match what {
        "mic" => "microphone",
        "speaker" => "speaker",
        "camera" => "camera",
        _ => "screen",
    };
    match why {
        "denied" => format!("Purrlor isn't allowed to use the {what}. You can change that in the {} settings.", if crate::host::WEB { "browser's" } else { "system's" }),
        "none" => format!("There is no {what} to use."),
        "busy" => format!("The {what} is in use by something else."),
        _ => format!("The {what} couldn't be used."),
    }
}

fn channel_of(app: App, space: Id, channel: Id) -> Option<Channel> {
    app.channels(space).into_iter().map(|badge| badge.channel).find(|there| there.id == channel)
}

/// Whether they may do something in a voice channel now. A moderator's mute goes before any role.
fn allowed(app: App, space: Id, channel: Id, permission: Permission) -> bool {
    let (Some(place), Some(channel)) = (app.place(space), channel_of(app, space, channel)) else { return false };
    may(&place, permission, Some(&channel)) && !(permission == Permission::VoiceSpeak && place.me.muted)
}

/// What goes on for as long as someone is signed in.
pub fn use_voice() {
    let (app, calls) = (use_app(), use_calls());
    use_hook(|| {
        let mut chosen = calls.chosen;
        chosen.set(app.note("voice").and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default());
    });
    use_news(move |news| calls.hear(&news));
    // A moderator took them to another channel. Only the device that is in the call goes.
    use_effect(move || {
        app.changed();
        let Some((space, channel)) = app.now().and_then(|client| client.moved()) else { return };
        let Some(before) = calls.now.peek().as_ref().map(|call| call.channel) else { return };
        calls.join(space, channel);
        if matches!(*app.at.peek(), At::Space(_, Some(at)) if at == before) {
            app.go(At::Space(space, Some(channel)));
        }
    });
    // Muted by a moderator, or without leave to speak: whoever may again says so themself.
    let muted = use_memo(move || calls.now.read().as_ref().is_some_and(|call| !allowed(app, call.space, call.channel, Permission::VoiceSpeak)));
    use_effect(move || {
        if muted() && calls.chosen.peek().mic {
            calls.change(|chosen| chosen.mic = false);
        }
    });
    use_drop(move || {
        if calls.now.peek().is_some() {
            calls.leave();
        }
    });
}

/// Listens for the key to talk, while there is someone to talk to. The desktop app has keys of its own
/// (`installed/hotkeys.rs`), which work whatever window is in front.
#[component]
pub fn TalkKey() -> Element {
    #[cfg(not(feature = "desktop"))]
    {
        let calls = use_calls();
        let code = use_memo(move || calls.now.read().is_some().then(|| calls.chosen.read().clone()).filter(|chosen| chosen.talk).map(|chosen| chosen.key));
        rsx! {
            for code in code() {
                Held { key: "{code}", code }
            }
        }
    }
    #[cfg(feature = "desktop")]
    rsx! {}
}

#[cfg(not(feature = "desktop"))]
#[component]
fn Held(code: String) -> Element {
    let calls = use_calls();
    use_page("talk", code, move |news| calls.hold(news["held"] == true));
    rsx! {}
}

/// Asks which screen or window to share. Browsers and Wayland ask themselves.
#[component]
pub fn ChooseSource() -> Element {
    let Calls { now, mut sources, .. } = use_calls();
    if sources.read().is_empty() || now.read().is_none() {
        return rsx! {};
    }
    rsx! {
        Dialog { title: "Share a screen", onclose: move |()| sources.set(vec![]),
            div { class: "body",
                for windows in [false, true] {
                    if sources.read().iter().any(|source| source.window == windows) {
                        p { class: "quiet", if windows { "A window" } else { "A screen" } }
                        for source in sources().into_iter().filter(|source| source.window == windows) {
                            button { key: "{source.id}", class: "wide", title: "{source.name}",
                                onclick: move |_| {
                                    sources.set(vec![]);
                                    send("source", json!(source.id));
                                },
                                "{source.name}"
                            }
                        }
                    }
                }
            }
        }
    }
}

/// `ControlRight` as `Right Ctrl`, and `KeyV` as `V`.
fn key_name(code: &str) -> String {
    #[cfg(feature = "desktop")]
    return label(code);
    #[cfg(not(feature = "desktop"))]
    spaced(code)
}

/// `ControlRight` to `Right Control`.
#[cfg(not(feature = "desktop"))]
fn spaced(code: &str) -> String {
    if let Some(letter) = code.strip_prefix("Key").or_else(|| code.strip_prefix("Digit")) {
        return letter.into();
    }
    for (side, name) in [("Right", "Right "), ("Left", "Left ")] {
        if let Some(key) = code.strip_suffix(side).filter(|key| !key.is_empty() && *key != "Arrow") {
            return format!("{name}{}", if key == "Control" { "Ctrl" } else { key });
        }
    }
    code.into()
}

/// Those in the calls of a Space. Without a connection nobody knows.
fn use_there(space: Id) -> Memo<Vec<InCall>> {
    let app = use_app();
    use_memo(move || if (app.status)() == Status::Online { app.look(|store| store.calls(space)) } else { vec![] })
}

/// Who is in a voice channel, under its name in the list.
#[component]
pub fn Inside(space: Id, channel: Id) -> Element {
    let (app, calls, there) = (use_app(), use_calls(), use_there(space));
    let people = use_memo(move || there().into_iter().filter(|person| person.channel == channel).collect::<Vec<_>>());
    let speaking = use_memo(move || {
        let now = calls.now.read();
        now.iter().filter(|call| call.channel == channel).flat_map(|call| &call.live.people).filter(|person| person.speaking).map(|person| person.id).collect::<Vec<_>>()
    });
    let crowd = use_crowd();
    if people.read().is_empty() {
        return rsx! {};
    }
    rsx! {
        ul { class: "inside-call",
            for person in people() {
                li { key: "{person.account}",
                    button { class: "member", title: "{person.name}", "data-speaking": if speaking.read().contains(&person.account) { "true" }, onclick: move |_| app.show(crate::state::Open::Member(space, person.account)),
                        Avatar { name: person.name.clone(), small: true }
                        span { {people::called(&crowd.read(), &person.name)} }
                    }
                }
            }
        }
    }
}

/// The call someone is in, wherever in the app they are.
#[component]
pub fn CallBar() -> Element {
    let (app, calls) = (use_app(), use_calls());
    let call = use_memo(move || calls.now.read().as_ref().map(|call| (call.space, call.channel, call.live.state, call.live.silent)));
    let Some((space, channel, state, silent)) = call() else { return rsx! {} };
    let name = channel_of(app, space, channel).map(|channel| channel.name).unwrap_or_default();
    let of = app.place(space).map(|place| place.space.name).unwrap_or_default();
    rsx! {
        section { class: "callbar", "aria-label": "Your call",
            button { class: "where", title: "To the call", onclick: move |_| app.go(At::Space(space, Some(channel))),
                b { "data-state": "{state:?}", match state { State::Joining => "Joining…", State::On => "In a call", State::Again => "Connecting again…" } }
                small { "{name} · {of}" }
            }
            Mic {}
            Deafen {}
            button { class: "plain danger", title: "Leave the call", "aria-label": "Leave the call", onclick: move |_| calls.leave(), Icon { name: "hang-up" } }
            if silent {
                button { class: "wide", onclick: move |_| send("listen", Value::Null), "Turn the sound on" }
            }
        }
    }
}

#[component]
fn Mic() -> Element {
    let (app, calls) = (use_app(), use_calls());
    let call = use_memo(move || calls.now.read().as_ref().map(|call| (call.space, call.channel)));
    let speak = call().is_some_and(|(space, channel)| allowed(app, space, channel, Permission::VoiceSpeak));
    let muted = call().and_then(|(space, _)| app.place(space)).is_some_and(|place| place.me.muted);
    let on = calls.mic() && speak;
    let chosen = calls.chosen.read();
    let label = match (speak, on) {
        (false, _) if muted => "A moderator muted you".into(),
        (false, _) => "You may not speak here".into(),
        (true, true) if chosen.talk => format!("Mute (hold {} to talk)", key_name(&chosen.key)),
        (true, true) => "Mute".into(),
        (true, false) => "Unmute".to_owned(),
    };
    let icon = if on { "mic" } else { "mic-off" };
    rsx! {
        button { class: "plain", "data-off": if !on { "true" }, disabled: !speak, title: "{label}", "aria-label": "{label}", onclick: move |_| calls.toggle_mic(), Icon { name: icon } }
    }
}

#[component]
fn Deafen() -> Element {
    let calls = use_calls();
    let deaf = (calls.deaf)();
    let (label, icon) = if deaf { ("Hear the call again", "deaf") } else { ("Deafen: hear nobody", "headphones") };
    rsx! {
        button { class: "plain", "data-off": if deaf { "true" }, title: "{label}", "aria-label": "{label}", onclick: move |_| calls.toggle_deaf(), Icon { name: icon } }
    }
}

/// One picture of the call: someone's camera or their name, or a screen.
#[derive(Debug, Clone, PartialEq)]
struct Shot {
    person: Person,
    name: String,
    screen: bool,
    me: bool,
}

/// The call in a voice channel, above its messages.
#[component]
pub fn Stage(space: Id, channel: Id, chat: Signal<bool>) -> Element {
    let (app, calls, there) = (use_app(), use_calls(), use_there(space));
    let mut chat = chat;
    // Which one, or that they are all to be the same size.
    let mut large = use_signal(|| None::<Option<(Id, bool)>>);
    let live = use_memo(move || calls.now.read().as_ref().filter(|call| call.channel == channel).map(|call| call.live.clone()));
    let me = use_memo(move || app.place(space).map(|place| place.me.account));
    let names = use_memo(move || there().into_iter().filter(|person| person.channel == channel).map(|person| (person.account, person.name)).collect::<BTreeMap<_, _>>());
    let voice = use_memo(move || {
        app.changed();
        app.now().is_some_and(|client| client.voice())
    });

    let Some(live) = live() else {
        let mine = me().is_some_and(|me| names.read().contains_key(&me));
        let may_join = allowed(app, space, channel, Permission::VoiceJoin);
        return rsx! {
            section { class: "stage waiting", "aria-label": "The call",
                div { class: "faces", for (account, name) in names() { span { key: "{account}", title: "{name}", Avatar { name: name.clone() } } } }
                p {
                    match names.read().len() {
                        0 => "Nobody is here yet.".to_owned(),
                        _ if mine => "You are in this call on another device.".into(),
                        1 => format!("{} is here.", words::short(names.read().values().next().map_or("", |name| name))),
                        count => format!("{count} people are here."),
                    }
                }
                if (app.status)() != Status::Online {
                    p { class: "quiet", "You can join once there is a connection." }
                } else if !voice() {
                    p { class: "quiet", "This server has no calls set up. You can still write here." }
                } else if !may_join {
                    p { class: "quiet", "You may not join calls here." }
                } else {
                    button { class: "main", onclick: move |_| calls.join(space, channel), Icon { name: "volume" } if mine { "Join here instead" } else { "Join the call" } }
                }
            }
        };
    };

    let mut shots: Vec<Shot> = Vec::new();
    for person in &live.people {
        let mine = me() == Some(person.id);
        let name = names.read().get(&person.id).cloned().or_else(|| app.account().filter(|_| mine).map(|account| account.name)).unwrap_or_default();
        if person.screen {
            shots.push(Shot { person: person.clone(), name: name.clone(), screen: true, me: mine });
        }
        shots.push(Shot { person: person.clone(), name, screen: false, me: mine });
    }
    // What someone chose to see large, or else a screen that is shown to them.
    let is = |shot: &Shot, which: (Id, bool)| (shot.person.id, shot.screen) == which;
    let big = match large() {
        Some(None) => None,
        Some(Some(which)) if shots.iter().any(|shot| is(shot, which)) => Some(which),
        _ => shots.iter().find(|shot| shot.screen && !shot.me).map(|shot| (shot.person.id, true)),
    };
    let across = (1..).find(|across| across * across >= shots.len()).unwrap_or(1);
    let can = |permission| allowed(app, space, channel, permission);
    let joined = live.state == State::On;
    let camera = if live.camera { "Turn the camera off" } else { "Turn the camera on" };
    let screen = if live.screen { "Stop sharing" } else { "Share a screen" };
    rsx! {
        section { class: "stage", "aria-label": "The call", "data-alone": if !chat() { "true" },
            if live.people.is_empty() {
                p { class: "joining", role: "status", if live.state == State::Again { "The connection broke. Joining again…" } else { "Joining…" } }
            }
            div { class: "tiles", "data-large": if big.is_some() { "true" }, style: "--across:{across}",
                for shot in shots {
                    Tile {
                        key: "{shot.person.id}{shot.screen}",
                        big: big.is_some_and(|which| is(&shot, which)),
                        onpick: {
                            let which = (shot.person.id, shot.screen);
                            move |()| large.set(Some((big != Some(which)).then_some(which)))
                        },
                        shot,
                    }
                }
            }
            div { class: "controls",
                Mic {}
                Deafen {}
                if can(Permission::VoiceVideo) {
                    Sends { what: "camera", on: live.camera, ready: joined, label: camera }
                }
                if live.shares && can(Permission::VoiceScreen) {
                    Sends { what: "screen", on: live.screen, ready: joined, label: screen }
                }
                button { class: "plain", title: "Messages", "aria-label": "Messages", "aria-pressed": if chat() { "true" } else { "false" }, onclick: move |_| chat.toggle(), Icon { name: "chat" } }
                button { class: "leave", onclick: move |_| calls.leave(), Icon { name: "hang-up" } "Leave" }
            }
        }
    }
}

/// The camera or the screen, on or off.
#[component]
fn Sends(what: &'static str, on: bool, ready: bool, label: &'static str) -> Element {
    let calls = use_calls();
    rsx! {
        button { class: "plain", "aria-pressed": if on { "true" } else { "false" }, disabled: !ready, title: label, "aria-label": label,
            onclick: move |_| send(what, json!({ "on": !on, "all": calls.chosen.peek().sound })),
            Icon { name: what }
        }
    }
}

#[component]
fn Tile(shot: Shot, big: bool, onpick: EventHandler<()>) -> Element {
    let Shot { person, name, screen, me } = shot;
    let id = use_hook(|| format!("tile-{}", Id::new()));
    let crowd = use_crowd();
    let short = if me { "You".to_owned() } else { people::called(&crowd.read(), &name) };
    let label = if screen && me { "Your screen".into() } else if screen { format!("{short}'s screen") } else { short.clone() };
    let whole = id.clone();
    rsx! {
        div { id: "{id}", class: "tile", "data-big": if big { "true" }, "data-speaking": if person.speaking && !screen { "true" }, "data-screen": if screen { "true" },
            if screen || person.camera {
                Shown { key: "{person.id}{screen}", who: person.id, screen, mirrored: me && !screen }
            } else {
                Avatar { name: name.clone() }
            }
            button { class: "pick", "aria-label": if big { "Show everyone the same size" } else { "Show {label} large" }, "aria-pressed": if big { "true" } else { "false" }, onclick: move |_| onpick.call(()) }
            footer {
                if person.muted && !screen {
                    span { title: "Muted", "aria-label": "Muted", Icon { name: "mic-off" } }
                }
                span { "{label}" }
                if person.weak && !screen {
                    span { title: "Their connection is bad", "aria-label": "Their connection is bad", Icon { name: "warn" } }
                }
            }
            if big {
                button { class: "plain whole", title: "The whole screen", "aria-label": "The whole screen", onclick: move |_| page::call("whole", &[json!(whole)]), Icon { name: "whole" } }
            }
        }
    }
}

/// A picture that moves. Whatever carries the call puts it into this element.
#[component]
fn Shown(who: Id, screen: bool, mirrored: bool) -> Element {
    let id = use_hook(|| format!("shown-{}", Id::new()));
    #[cfg(all(target_os = "linux", feature = "desktop"))]
    {
        use crate::call_linux::{no_tile, tile};
        let (here, gone) = (id.clone(), id.clone());
        use_page("tile", id.clone(), move |size| tile(&here, who.to_string(), screen, &size));
        use_drop(move || no_tile(gone));
        rsx! { canvas { id: "{id}", "data-mirrored": if mirrored { "true" } } }
    }
    #[cfg(not(all(target_os = "linux", feature = "desktop")))]
    use_page("tile", id.clone(), |_| {});
    #[cfg(not(all(target_os = "linux", feature = "desktop")))]
    rsx! { video { id: "{id}", "data-who": "{who}", "data-what": if screen { "screen_share" } else { "camera" }, "data-mirrored": if mirrored { "true" }, autoplay: true, muted: true, "playsinline": "true", "disablepictureinpicture": "true" } }
}

/// What can be done about someone in a call, in the window about them.
#[component]
pub fn VoiceOf(space: Id, member: Member, me: bool, above: bool) -> Element {
    let (app, calls, there) = (use_app(), use_calls(), use_there(space));
    let account = member.account;
    let Some(place) = app.place(space) else { return rsx! {} };
    let channels: Vec<Channel> = app.channels(space).into_iter().map(|badge| badge.channel).filter(|channel| channel.kind == Kind::Voice).collect();
    let at = there().into_iter().find(|person| person.account == account).map(|person| person.channel);
    let here = at.and_then(|at| channels.iter().find(|channel| channel.id == at));
    let with_me = !me && calls.now.read().as_ref().is_some_and(|call| call.live.people.iter().any(|person| person.id == account));
    let mute = above && may(&place, Permission::VoiceMute, None);
    let movable = above && here.is_some_and(|here| may(&place, Permission::VoiceMove, Some(here)));
    if !with_me && !mute && !movable {
        return rsx! {};
    }
    let go = move |to: String| {
        let channel = to.parse().ok();
        if channel != at {
            spawn(async move { app.settle(Action::VoiceMove { space, account, channel }).await; });
        }
    };
    let places: Vec<(String, String)> = channels.iter().filter(|channel| Some(channel.id) == at || may(&place, Permission::VoiceMove, Some(channel))).map(|channel| (channel.id.to_string(), channel.name.clone())).collect();
    rsx! {
        fieldset { class: "picks apart",
            legend { "Calls" }
            if with_me {
                label { class: "field inline",
                    span { "How loud they are for you" }
                    input { r#type: "range", min: "0", max: "100", step: "5", initial_value: "{calls.volume(account)}", oninput: move |event| calls.set_volume(account, event.value().parse().unwrap_or(100)) }
                }
            }
            if mute {
                Switch { label: "Muted by a moderator", hint: "Nobody hears them in this Space's calls, until you turn it off.", on: member.muted, onchange: move |muted| { spawn(async move { app.settle(Action::VoiceMute { space, account, muted }).await; }); } }
            }
            if movable && let Some(at) = at {
                Pick { label: "In the call of", inline: true, at: at.to_string(), options: places, onpick: go }
                button { class: "wide", onclick: move |_| async move { app.settle(Action::VoiceMove { space, account, channel: None }).await; }, "Take them out of the call" }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
struct Device {
    id: String,
    name: String,
}

/// What there is to speak into, hear with and look into.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
struct Devices {
    inputs: Vec<Device>,
    outputs: Vec<Device>,
    cameras: Vec<Device>,
    /// The browser says there are some, but not which.
    hidden: bool,
    can: bool,
}

/// Which devices, and whether to hold a key.
#[component]
pub fn VoiceSettings() -> Element {
    let calls = use_calls();
    let mut found = use_signal(|| None::<Devices>);
    let asking = use_signal(|| false);
    use_devices(move |news| found.set(Devices::deserialize(&news).ok()));
    let chosen = (calls.chosen)();
    let options = |all: Vec<Device>, now: &str| {
        let mut options = vec![(String::new(), "Whichever the system uses".to_owned())];
        options.extend(all.into_iter().map(|device| (device.id, device.name)));
        if !options.iter().any(|(id, _)| id == now) {
            options.push((now.to_owned(), "One that isn't there now".into()));
        }
        options
    };
    let pick = move |change: fn(&mut Chosen, String)| move |id: String| {
        calls.change(|chosen| change(chosen, id));
        send("choose", json!(*calls.chosen.peek()));
    };
    rsx! {
        if let Some(Devices { inputs, outputs, cameras, hidden, can }) = found() {
            if !can {
                p { class: "quiet", "This browser gives pages no microphone or camera here. That takes an address that starts with https." }
            } else if hidden {
                p { class: "quiet", "The browser only names your devices to pages that may use them." }
                button { class: "wide", onclick: move |_| send("names", Value::Null), "Allow the microphone" }
            } else {
                Pick { label: "Microphone", at: chosen.input.clone(), options: options(inputs, &chosen.input), onpick: pick(|chosen, id| chosen.input = id) }
                if !outputs.is_empty() {
                    Pick { label: "Speaker or headphones", at: chosen.output.clone(), options: options(outputs, &chosen.output), onpick: pick(|chosen, id| chosen.output = id) }
                }
                Pick { label: "Camera", at: chosen.camera.clone(), options: options(cameras, &chosen.camera), onpick: pick(|chosen, id| chosen.camera = id) }
            }
        } else {
            p { class: "quiet", "Looking for your devices…" }
        }
        {key_settings(calls, &chosen, asking)}
        // The Linux app can't take the call itself out of that sound, and everyone would hear themselves.
        if !cfg!(target_os = "linux") {
            Switch { label: "Share the computer's sound with a screen", hint: "Everyone hears whatever plays here, other calls included. Without it, only a shared tab brings its own sound.", on: chosen.sound, onchange: move |on| calls.change(|chosen| chosen.sound = on) }
        }
    }
}

#[cfg(feature = "desktop")]
fn key_settings(_: Calls, _: &Chosen, _: Signal<bool>) -> Element {
    rsx! { KeySettings {} }
}

#[cfg(not(feature = "desktop"))]
fn key_settings(calls: Calls, chosen: &Chosen, mut asking: Signal<bool>) -> Element {
    rsx! {
        Switch { label: "Hold a key to talk", hint: "You are only heard while you hold it. It works while Purrlor is the window in front.", on: chosen.talk, onchange: move |on| { calls.change(|chosen| chosen.talk = on); calls.set_open(); } }
        if chosen.talk {
            div { class: "row",
                p { "The key is " b { {key_name(&chosen.key)} } }
                button { class: "wide", onclick: move |_| asking.set(true), if asking() { "Press a key…" } else { "Change the key" } }
            }
            if asking() {
                NextKey { onkey: move |key: String| {
                    asking.set(false);
                    if !key.is_empty() {
                        calls.change(|chosen| chosen.key = key);
                    }
                } }
            }
        }
    }
}

#[cfg(not(feature = "desktop"))]
#[component]
fn NextKey(onkey: EventHandler<String>) -> Element {
    use_page("press", "", move |news| onkey.call(news["key"].as_str().unwrap_or_default().to_owned()));
    rsx! {}
}
