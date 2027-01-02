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
use crate::call_linux::{send, use_devices, use_news, use_test};
use crate::{card::Menu, hotkeys::{KeySettings, Keys}, keys::{Action as Which, label}, people, page::{self, use_page}, state::{use_crowd, App, At, may, use_app}, together::{self, Film, StartParty, StartTogether, Together, Word}, ui::{Avatar, Dialog, Icon, Pick, Switch}, words};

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
    /// The screen they share has sound.
    #[serde(default)]
    pub sound: bool,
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
    mute: String,
    deafen: String,
    /// All of the computer's sound goes with a shared screen.
    sound: bool,
    /// A sound when people come and go, and when one is in and out oneself.
    cues: bool,
    /// What is taken out of the microphone's sound, and whether it is made evenly loud.
    echo: bool,
    noise: bool,
    gain: bool,
    /// How loud everyone is together, in percent, and what is watched and listened to together.
    loud: u8,
    film: u8,
    music: u8,
    /// How loud people are here, in percent, where that isn't 100.
    volumes: BTreeMap<Id, u8>,
    /// And the screens they share.
    screens: BTreeMap<Id, u8>,
}

impl Default for Chosen {
    fn default() -> Self {
        Self { mic: true, input: String::new(), output: String::new(), camera: String::new(), talk: false, key: "ControlRight".into(), mute: String::new(), deafen: String::new(), sound: false, cues: true, echo: true, noise: true, gain: true, loud: 100, film: 100, music: 60, volumes: BTreeMap::new(), screens: BTreeMap::new() }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub struct Calls {
    app: App,
    pub now: Signal<Option<Call>>,
    pub deaf: Signal<bool>,
    chosen: Signal<Chosen>,
    /// What everyone in the call watches or listens to.
    pub together: Together,
    /// The key to talk is held.
    held: Signal<bool>,
    /// The screens and windows to choose from, where the system has no window of its own for that.
    sources: Signal<Vec<Source>>,
    /// A browser streams from here or is in a call, not both.
    air: crate::golive::Air,
    run: CopyValue<u32>,
    tries: CopyValue<u32>,
    /// They were told by a sound that they are in, and not yet that they are out.
    inside: CopyValue<bool>,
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

/// How loud the microphone is, for as long as the component is there.
#[cfg(not(all(target_os = "linux", feature = "desktop")))]
fn use_test(chosen: &Chosen, hear: bool, on: impl FnMut(Value) + 'static) {
    use_page("test", json!({ "chosen": chosen, "hear": hear }).to_string(), on);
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
            together: Together::new(),
            held: use_signal(|| false),
            sources: use_signal(Vec::new),
            run: use_hook(|| CopyValue::new(0)),
            tries: use_hook(|| CopyValue::new(0)),
            inside: use_hook(|| CopyValue::new(false)),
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
            self.inside.set(false);
            self.together.forget();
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
                    let loud = |of: &BTreeMap<Id, u8>| of.iter().map(|(id, percent)| (*id, f64::from(*percent) / 100.0)).collect::<BTreeMap<_, _>>();
                    send("join", json!({ "call": run, "channel": channel, "address": address, "token": token, "deaf": *self.deaf.peek(), "volumes": loud(&chosen.volumes), "screens": loud(&chosen.screens), "chosen": chosen }));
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

    /// A short sound, also for who is deafened: that is about what others say.
    fn cue(&self, what: &str) {
        let chosen = self.chosen.peek();
        if chosen.cues {
            send("cue", json!({ "what": what, "output": chosen.output }));
        }
    }

    /// Says by a sound that they are in the call, or out of it, once each.
    fn told_inside(mut self, inside: bool) {
        if self.inside.replace(inside) != inside {
            self.cue(if inside { "on" } else { "off" });
        }
    }

    pub fn leave(mut self) {
        self.told_inside(false);
        self.now.set(None);
        self.together.forget();
        self.held.set(false);
        send("leave", Value::Null);
    }

    /// The call ended, and not because they left it.
    fn over(mut self, why: &str) {
        let Some(call) = self.now.peek().clone() else { return };
        self.told_inside(false);
        let tried = *self.tries.peek();
        if why == "lost" && tried < TRIES {
            self.tries.set(tried + 1);
            let state = if call.live.state == State::Joining { State::Joining } else { State::Again };
            return self.enter(call.space, call.channel, Duration::from_secs(1 << tried), Live { state, ..Live::default() });
        }
        self.now.set(None);
        self.together.forget();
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
            let me = self.me();
            if live.state == State::On && !came {
                let more = |now: &Live, then: &Live| now.people.iter().map(|person| person.id).filter(|id| Some(*id) != me && !then.people.iter().any(|there| there.id == *id)).collect::<Vec<_>>();
                let new = more(&live, &before.live);
                new.iter().for_each(|id| self.together.greet(self, *id));
                // One sound for however many.
                if !new.is_empty() {
                    self.cue("join");
                }
                if !more(&before.live, &live).is_empty() {
                    self.cue("leave");
                }
            }
            if live != before.live {
                self.now.set(Some(Call { live, ..before }));
            }
            if came {
                self.tries.set(0);
                self.told_inside(true);
                // Those who are there tell whoever comes. Whoever was only away for a moment may not seem new to them.
                self.say(None, &Word::Ask);
                // With a key to hold, the microphone is made ready before the first word.
                if self.may_speak() && (self.open() || self.chosen.peek().talk && self.mic()) {
                    send("microphone", json!(self.open()));
                }
            }
        } else if let Ok(sources) = Vec::deserialize(&news["sources"]) {
            self.sources.set(sources);
        } else if let Some(text) = news["said"].as_str() {
            self.together.hear(self, news["who"].as_str().unwrap_or_default(), text);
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

    /// As `may_speak`, and a component that asks is drawn again when it changes.
    pub fn may_speak_now(&self) -> bool {
        self.now.read().as_ref().is_some_and(|call| allowed(self.app, call.space, call.channel, Permission::VoiceSpeak))
    }

    /// Who they are in the Space of the call.
    pub fn me(&self) -> Option<Id> {
        let space = self.now.peek().as_ref()?.space;
        self.app.place(space).map(|place| place.me.account)
    }

    /// Tells the apps of everyone in the call something, or those of one person.
    pub fn say(&self, to: Option<&str>, word: &Word) {
        if self.may_speak() && let Ok(text) = serde_json::to_string(word) {
            send("say", json!({ "to": to, "text": text }));
        }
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
    pub fn let_go(mut self) {
        self.held.set(false);
        self.set_open();
    }

    pub fn keys(&self) -> Keys {
        let chosen = self.chosen.read();
        Keys { talk: chosen.talk, talk_key: chosen.key.clone(), mute: chosen.mute.clone(), deafen: chosen.deafen.clone() }
    }

    pub fn set_talk(self, on: bool) {
        self.change(|chosen| chosen.talk = on);
        self.set_open();
    }

    /// An empty key takes the binding away. Says why if the key can't be had.
    pub fn bind(self, action: Which, key: String) -> Result<(), &'static str> {
        let mut keys = self.keys();
        keys.bind(action, key)?;
        self.change(|chosen| (chosen.key, chosen.mute, chosen.deafen) = (keys.talk_key, keys.mute, keys.deafen));
        Ok(())
    }

    /// How loud what plays together is here, in percent.
    pub fn media_volume(&self, listen: bool) -> u8 {
        let chosen = self.chosen.read();
        if listen { chosen.music } else { chosen.film }
    }

    pub fn set_media_volume(self, listen: bool, percent: u8) {
        self.change(|chosen| *(if listen { &mut chosen.music } else { &mut chosen.film }) = percent);
    }

    /// How loud someone is here, or the screen they share.
    pub fn volume(&self, account: Id, screen: bool) -> u8 {
        let chosen = self.chosen.read();
        if screen { &chosen.screens } else { &chosen.volumes }.get(&account).copied().unwrap_or(100)
    }

    fn set_volume(self, account: Id, screen: bool, percent: u8) {
        self.change(|chosen| {
            let of = if screen { &mut chosen.screens } else { &mut chosen.volumes };
            if percent == 100 { of.remove(&account) } else { of.insert(account, percent) };
        });
        send("volume", json!({ "who": account, "screen": screen, "loud": f64::from(percent) / 100.0 }));
    }
}

/// Why a microphone, camera or screen couldn't be used.
fn refused(what: &str, why: &str) -> String {
    let what = match what {
        "mic" => "microphone",
        "speaker" => "speaker",
        "camera" => "camera",
        "window" => return "The browser opened no window. Allow this page to open some, and try again.".into(),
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
    // What others see of them: whether they are muted, deafened or share a screen, also those who aren't in the call. The server has it
    // from here, and is told when what it says is something else. An older one doesn't know it, and that is all right.
    let call = use_memo(move || calls.now.read().as_ref().filter(|call| call.live.state == State::On).map(|call| (call.space, call.channel)));
    let untold = use_memo(move || {
        let (space, channel) = call().filter(|_| (app.status)() == Status::Online)?;
        let me = app.place(space)?.me.account;
        let said = app.look(|store| store.calls(space)).into_iter().find(|person| person.account == me && person.channel == channel)?;
        let now = (!calls.mic() || muted(), (calls.deaf)(), calls.now.read().as_ref().is_some_and(|call| call.live.screen));
        ((said.muted, said.deaf, said.screen) != now).then_some((space, channel, now))
    });
    use_effect(move || {
        let Some(news) = untold() else { return };
        spawn(async move {
            // Whoever changes their mind at once said nothing.
            sleep(Duration::from_millis(300)).await;
            let Some(client) = app.now().filter(|_| *untold.peek() == Some(news)) else { return };
            let (space, channel, (muted, deaf, screen)) = news;
            let _ = client.act_now(Action::VoiceState { space, channel, muted, deaf, screen }).await;
        });
    });
    use_drop(move || {
        if calls.now.peek().is_some() {
            calls.leave();
        }
    });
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
                        span { class: "called", {people::called(&crowd.read(), &person.name)} }
                        if person.muted { Quiet { what: "Muted", icon: "mic-off" } }
                        if person.deaf { Quiet { what: "Deafened", icon: "deaf" } }
                        if person.screen { Quiet { what: "Shares a screen", icon: "screen" } }
                    }
                }
            }
        }
    }
}

/// That someone in a call is muted or deafened, or shares a screen.
#[component]
fn Quiet(what: &'static str, icon: &'static str) -> Element {
    rsx! { span { class: "quiet-one", role: "img", title: what, "aria-label": what, Icon { name: icon } } }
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
        (true, true) if chosen.talk => format!("Mute (hold {} to talk)", label(&chosen.key)),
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
    /// They hear nobody.
    deaf: bool,
}

/// The call in a voice channel, above its messages.
#[component]
pub fn Stage(space: Id, channel: Id, chat: Signal<bool>) -> Element {
    let (app, calls, there) = (use_app(), use_calls(), use_there(space));
    let mut chat = chat;
    let crowd = use_crowd();
    // Which one, or that they are all to be the same size.
    let mut large = use_signal(|| None::<Option<(Id, bool)>>);
    let mut asking = use_signal(|| false);
    let live = use_memo(move || calls.now.read().as_ref().filter(|call| call.channel == channel).map(|call| call.live.clone()));
    let me = use_memo(move || app.place(space).map(|place| place.me.account));
    let names = use_memo(move || there().into_iter().filter(|person| person.channel == channel).map(|person| (person.account, person.name)).collect::<BTreeMap<_, _>>());
    let deaf = use_memo(move || there().into_iter().filter(|person| person.deaf).map(|person| person.account).collect::<Vec<_>>());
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
                        1 => format!("{} is here.", people::called(&crowd.read(), names.read().values().next().map_or("", |name| name))),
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
            shots.push(Shot { person: person.clone(), name: name.clone(), screen: true, me: mine, deaf: false });
        }
        shots.push(Shot { person: person.clone(), name, screen: false, me: mine, deaf: if mine { (calls.deaf)() } else { deaf.read().contains(&person.id) } });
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
    let all = calls.chosen.read().sound;
    let camera = if live.camera { "Turn the camera off" } else { "Turn the camera on" };
    let screen = if live.screen { "Stop sharing" } else { "Share a screen" };
    // A shared screen goes before what is watched: there is room for one large picture.
    let shared = live.people.iter().any(|person| person.screen);
    let film = !shared && together::is_film(calls);
    rsx! {
        section { class: "stage", "aria-label": "The call", "data-alone": if !chat() { "true" },
            if live.people.is_empty() {
                p { class: "joining", role: "status", if live.state == State::Again { "The connection broke. Joining again…" } else { "Joining…" } }
            }
            if film { Film {} }
            StartParty { space, channel }
            div { class: "tiles", "data-beside": if film { "true" }, "data-large": if big.is_some() { "true" }, style: "--across:{across}",
                for shot in shots {
                    Tile {
                        key: "{shot.person.id}{shot.screen}",
                        big: big.is_some_and(|which| is(&shot, which)),
                        onpick: {
                            let which = (shot.person.id, shot.screen);
                            move |()| large.set(Some((big != Some(which)).then_some(which)))
                        },
                        shares: live.shares,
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
                    // The Linux app can't take the call itself out of that sound, and everyone would hear themselves.
                    if !live.screen && !cfg!(target_os = "linux") {
                        Menu { label: "How to share", icon: "up",
                            button { r#type: "button", role: "switch", "aria-checked": if all { "true" } else { "false" }, onclick: move |_| calls.change(|chosen| chosen.sound = !all), if all { "✓ " } "Share the computer's sound too" }
                        }
                    }
                }
                if can(Permission::VoiceSpeak) {
                    button { class: "plain", disabled: !joined, title: "Play something together", "aria-label": "Play something together", onclick: move |_| asking.set(true), Icon { name: "play" } }
                }
                button { class: "plain", title: "Messages", "aria-label": "Messages", "aria-pressed": if chat() { "true" } else { "false" }, onclick: move |_| chat.toggle(), Icon { name: "chat" } }
                button { class: "leave", onclick: move |_| calls.leave(), Icon { name: "hang-up" } "Leave" }
            }
            if asking() { StartTogether { onclose: move |()| asking.set(false) } }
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
fn Tile(shot: Shot, big: bool, shares: bool, onpick: EventHandler<()>) -> Element {
    let Shot { person, name, screen, me, deaf } = shot;
    let calls = use_calls();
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
                    Quiet { what: "Muted", icon: "mic-off" }
                }
                if deaf {
                    Quiet { what: "Deafened", icon: "deaf" }
                }
                span { "{label}" }
                if person.weak && !screen {
                    span { title: "Their connection is bad", "aria-label": "Their connection is bad", Icon { name: "warn" } }
                }
            }
            // A phone has no other windows, and the web view of the Windows app opens none.
            if screen && !me && shares && (crate::host::WEB || cfg!(all(target_os = "linux", feature = "desktop"))) {
                button { class: "plain apart-window", title: "In a window of its own", "aria-label": "In a window of its own", onclick: move |_| send("apart", json!(person.id)), Icon { name: "forward" } }
            }
            if !screen && !me {
                label { class: "loud person", title: "How loud {label} is for you",
                    Icon { name: "volume" }
                    input { r#type: "range", "aria-label": "How loud {label} is for you", min: "0", max: "100", step: "5", initial_value: "{calls.volume(person.id, false)}", oninput: move |event| calls.set_volume(person.id, false, event.value().parse().unwrap_or(100)) }
                }
            }
            if screen && !me && person.sound {
                label { class: "loud", title: "How loud this screen is for you",
                    Icon { name: "volume" }
                    input { r#type: "range", "aria-label": "How loud {label} is for you", min: "0", max: "100", step: "5", initial_value: "{calls.volume(person.id, true)}", oninput: move |event| calls.set_volume(person.id, true, event.value().parse().unwrap_or(100)) }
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
                    input { r#type: "range", min: "0", max: "100", step: "5", initial_value: "{calls.volume(account, false)}", oninput: move |event| calls.set_volume(account, false, event.value().parse().unwrap_or(100)) }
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

/// Changes how the call sounds, in this one too.
fn tune(calls: Calls, change: impl FnOnce(&mut Chosen)) {
    calls.change(change);
    send("choose", json!(*calls.chosen.peek()));
}

/// Shows how loud the microphone is, and lets them hear themselves as others would.
#[component]
fn MicTest() -> Element {
    let calls = use_calls();
    let (mut on, mut hear) = (use_signal(|| false), use_signal(|| false));
    let about = use_memo(move || {
        let Chosen { input, output, echo, noise, gain, .. } = calls.chosen.read().clone();
        format!("{input} {output} {echo} {noise} {gain}")
    });
    rsx! {
        div { class: "row mic-test",
            button { class: "wide", r#type: "button", "aria-pressed": if on() { "true" } else { "false" }, onclick: move |_| { on.toggle(); hear.set(false); }, if on() { "Stop the test" } else { "Test the microphone" } }
            if on() {
                // Other choices are another test.
                for key in [format!("{} {}", about(), hear())] {
                    Level { key: "{key}", hear: hear() }
                }
            }
        }
        if on() {
            Switch { label: "Hear myself", hint: "Use headphones, or it may howl.", on: hear(), onchange: move |now| hear.set(now) }
        }
    }
}

#[component]
fn Level(hear: bool) -> Element {
    let calls = use_calls();
    let mut level = use_signal(|| 0.0_f64);
    let mut wrong = use_signal(String::new);
    use_test(&calls.chosen.peek(), hear, move |news| match news["no"].as_str() {
        Some(why) => wrong.set(refused("mic", why)),
        None => level.set(news["level"].as_f64().unwrap_or(0.0).clamp(0.0, 1.0)),
    });
    let percent = (level() * 100.0).round();
    rsx! {
        if wrong().is_empty() {
            span { class: "level", role: "meter", "aria-label": "How loud you are", "aria-valuemin": "0", "aria-valuemax": "100", "aria-valuenow": "{percent}", i { style: "width:{percent}%" } }
        } else {
            p { class: "wrong", role: "alert", "{wrong}" }
        }
    }
}

/// Which devices, and whether to hold a key.
#[component]
pub fn VoiceSettings() -> Element {
    let calls = use_calls();
    let mut found = use_signal(|| None::<Devices>);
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
        if found().is_some_and(|found| found.can && !found.hidden) {
            MicTest {}
        }
        button { class: "wide", r#type: "button", onclick: move |_| send("cue", json!({ "what": "test", "output": calls.chosen.peek().output })), "Play a test sound" }
        label { class: "field inline",
            span { "How loud everyone is" }
            input { r#type: "range", min: "0", max: "100", step: "5", initial_value: "{chosen.loud}", oninput: move |event| tune(calls, |chosen| chosen.loud = event.value().parse().unwrap_or(100)) }
        }
        Switch { label: "Take out noise", hint: "Fans, keys and the like. Turn it off to play music into the microphone.", on: chosen.noise, onchange: move |on| tune(calls, |chosen| chosen.noise = on) }
        Switch { label: "Take out echo", hint: "So that others don't hear themselves through your speakers. With headphones it isn't needed.", on: chosen.echo, onchange: move |on| tune(calls, |chosen| chosen.echo = on) }
        Switch { label: "Keep my voice evenly loud", on: chosen.gain, onchange: move |on| tune(calls, |chosen| chosen.gain = on) }
        KeySettings {}
        Switch { label: "A sound when people come and go", hint: "And when you are in a call, or cut off from it.", on: chosen.cues, onchange: move |on| calls.change(|chosen| chosen.cues = on) }
        // As beside the button that shares.
        if !cfg!(target_os = "linux") {
            Switch { label: "Share the computer's sound with a screen", hint: "Everyone hears whatever plays here, other calls included. Without it, only a shared tab brings its own sound.", on: chosen.sound, onchange: move |on| calls.change(|chosen| chosen.sound = on) }
        }
    }
}
