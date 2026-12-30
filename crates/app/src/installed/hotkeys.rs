//! The call's keys in the desktop app. In a call, and only while keys are bound, they are watched everywhere,
//! so that they work with a game in front. Each press is compared with the bound keys where it is read, and
//! forgotten: only a bound action starting or ending goes further. Nothing is swallowed, and nothing is logged.
//!
//! Windows: low-level hooks. X11: XInput's raw events. Wayland lets no program watch keys, so there it is the
//! desktop's shortcut portal, where there is one. Where none of these can, the page listens, and the keys work
//! while Purrlor is in front. A press is only ever heard from one of the two.
#[cfg(target_os = "linux")]
mod portal;
#[cfg(windows)]
mod windows;
#[cfg(target_os = "linux")]
mod x11;

use dioxus::{document::eval, prelude::*};
use futures_channel::mpsc::{UnboundedSender, unbounded};
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::json;

use super::keys::{Action, Binding, Mods, Watcher, label};
use crate::{call::{Calls, use_calls}, ui::Switch};

/// What can hear keys beyond our own window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Reach {
    Everywhere,
    /// Through the desktop, which asks what each key is to be.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Portal,
    /// Only while Purrlor is in front.
    Front,
}

/// Which the system gives. Asked once; on Wayland the answer comes a little later.
pub static REACH: GlobalSignal<Reach> = Signal::global(|| if cfg!(windows) || cfg!(target_os = "linux") && !wayland() { Reach::Everywhere } else { Reach::Front });
/// Someone is choosing a key. No key does anything meanwhile.
static CHOOSING: GlobalSignal<bool> = Signal::global(|| false);

pub fn wayland() -> bool {
    std::env::var("XDG_SESSION_TYPE").is_ok_and(|kind| kind == "wayland") || std::env::var_os("WAYLAND_DISPLAY").is_some_and(|there| !there.is_empty())
}

/// Call once, at the start.
pub async fn find_reach() {
    #[cfg(target_os = "linux")]
    if wayland() && portal::there().await {
        *REACH.write() = Reach::Portal;
    }
}

/// What a source of keys says.
enum Heard {
    /// An action starts or ends.
    Action(Action, bool),
    /// Which actions it hears, once it knows.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Hears(Vec<Action>),
}

type Tell = UnboundedSender<Heard>;

/// Listens beyond our own window until what it gives back is dropped. `None` if it can't.
fn listen(bound: &[(Action, Binding)], tell: Tell) -> Option<Box<dyn std::any::Any>> {
    #[cfg(windows)]
    return windows::listen(Watcher::new(bound.to_vec()), tell).map(|held| Box::new(held) as Box<dyn std::any::Any>);
    #[cfg(target_os = "linux")]
    return match REACH() {
        Reach::Everywhere => x11::listen(Watcher::new(bound.to_vec()), tell).map(|held| Box::new(held) as Box<dyn std::any::Any>),
        Reach::Portal => Some(Box::new(portal::listen(bound, tell))),
        Reach::Front => None,
    };
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = (bound, tell);
        None
    }
}

/// What the keys of a call are bound to.
#[derive(Debug, Clone, PartialEq)]
pub struct Keys {
    /// Speak only while a key is held.
    pub talk: bool,
    pub talk_key: String,
    pub mute: String,
    pub deafen: String,
}

impl Keys {
    pub fn of(&self, action: Action) -> &str {
        match action {
            Action::Talk => &self.talk_key,
            Action::Mute => &self.mute,
            Action::Deafen => &self.deafen,
        }
    }

    fn put(&mut self, action: Action, key: String) {
        match action {
            Action::Talk => self.talk_key = key,
            Action::Mute => self.mute = key,
            Action::Deafen => self.deafen = key,
        }
    }

    /// What is to be listened for. With a key to hold, that opens the microphone, and the key for mute does nothing.
    fn bound(&self) -> Vec<(Action, Binding)> {
        [Action::Talk, Action::Mute, Action::Deafen].into_iter()
            .filter(|action| match action { Action::Talk => self.talk, Action::Mute => !self.talk, Action::Deafen => true })
            .filter_map(|action| Some((action, Binding::parse(self.of(action))?)))
            .collect()
    }

    /// Binds a key. Whatever else one press of it would also do loses it, except the key to talk, which a call
    /// with one can't be without: then nothing changes and this says why.
    pub fn bind(&mut self, action: Action, key: String) -> Result<(), &'static str> {
        let new = Binding::parse(&key);
        for other in [Action::Talk, Action::Mute, Action::Deafen] {
            if other == action || !new.as_ref().zip(Binding::parse(self.of(other))).is_some_and(|(new, old)| new.clashes(&old)) {
                continue;
            }
            if other == Action::Talk && self.talk {
                return Err("That is the key you hold to talk.");
            }
            if other != Action::Talk {
                self.put(other, String::new());
            }
        }
        self.put(action, key);
        Ok(())
    }
}

/// Listens for the keys of the call someone is in. Put it where calls are known.
#[component]
pub fn CallKeys() -> Element {
    let calls = use_calls();
    let bound = use_memo(move || if calls.now.read().is_some() && !CHOOSING() { calls.keys().bound() } else { Vec::new() });
    // Where the system can listen has to be known first.
    let reach = REACH();
    rsx! {
        // Another set of keys is another listener.
        for (bound, reach) in Some((bound(), reach)).filter(|(bound, _)| !bound.is_empty()) {
            Listening { key: "{bound:?}{reach:?}", bound }
        }
    }
}

/// What the page says of a key, while Purrlor is in front.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Pressed {
    code: String,
    down: bool,
    ctrl: bool,
    alt: bool,
    shift: bool,
    /// The window lost the focus: nothing held is let go of here any more.
    away: bool,
    typing: Option<bool>,
}

/// Sends the bound keys, and keeps a mouse's side buttons from going back and forward.
const PAGE: &str = r#"
const codes = new Set(await dioxus.recv());
const typing = () => !!document.activeElement?.closest?.('input, textarea, select, [contenteditable]');
const say = (code, event, down) => codes.has(code) && dioxus.send({ code, down, ctrl: event.ctrlKey, alt: event.altKey, shift: event.shiftKey });
const key = (event) => { if (!event.repeat) say(event.code, event, event.type === 'keydown'); };
const mouse = (event) => {
  const code = event.button === 3 ? 'Mouse4' : event.button === 4 ? 'Mouse5' : '';
  if (!codes.has(code)) return;
  event.preventDefault();
  if (event.type !== 'auxclick') say(code, event, event.type === 'mousedown');
};
const away = () => dioxus.send({ away: true });
const focus = () => setTimeout(() => dioxus.send({ typing: typing() }));
const on = [['keydown', key], ['keyup', key], ['mousedown', mouse], ['mouseup', mouse], ['auxclick', mouse], ['focusin', focus], ['focusout', focus]];
for (const [what, then] of on) addEventListener(what, then, true);
addEventListener('blur', away);
focus();
await dioxus.recv();
for (const [what, then] of on) removeEventListener(what, then, true);
removeEventListener('blur', away);
"#;

#[component]
fn Listening(bound: Vec<(Action, Binding)>) -> Element {
    let calls = use_calls();
    let bound = use_hook(|| bound);
    // What is held, to let go of when this ends.
    let mut held = use_hook(|| CopyValue::new(Vec::<Action>::new()));
    let act = use_callback(move |(action, down): (Action, bool)| {
        // A desktop may repeat a shortcut while it is held: that is still one press.
        if down && held.peek().contains(&action) {
            return;
        }
        held.with_mut(|held| {
            held.retain(|there| *there != action);
            if down {
                held.push(action);
            }
        });
        match action {
            Action::Talk => calls.hold(down),
            Action::Mute if down => calls.toggle_mic(),
            Action::Deafen if down => calls.toggle_deaf(),
            _ => {}
        }
    });
    use_drop(move || {
        if held.peek().contains(&Action::Talk) {
            calls.let_go();
        }
    });

    // Which the system hears. The page takes the rest.
    let mut system = use_hook(|| CopyValue::new(Vec::<Action>::new()));
    let source = use_hook(|| {
        let (tell, mut heard) = unbounded();
        let source = listen(&bound, tell);
        if source.is_some() && REACH() == Reach::Everywhere {
            system.set(bound.iter().map(|(action, _)| *action).collect());
        }
        spawn(async move {
            while let Some(heard) = heard.next().await {
                match heard {
                    Heard::Action(action, down) => act((action, down)),
                    Heard::Hears(actions) => system.set(actions),
                }
            }
        });
        std::rc::Rc::new(source)
    });
    let _ = &source;

    let page = use_hook(|| {
        let page = eval(PAGE);
        let _ = page.send(json!(bound.iter().map(|(_, binding)| &binding.code).collect::<Vec<_>>()));
        page
    });
    use_future({
        let bound = bound.clone();
        move || {
            let (mut page, mut watcher, mut typing) = (page, Watcher::new(bound.clone()), false);
            async move {
                while let Ok(pressed) = page.recv::<Pressed>().await {
                    if let Some(now) = pressed.typing {
                        typing = now;
                        continue;
                    }
                    let changes = if pressed.away {
                        watcher.release()
                    } else {
                        watcher.hear(&pressed.code, Mods { ctrl: pressed.ctrl, alt: pressed.alt, shift: pressed.shift }, pressed.down)
                    };
                    for (action, down) in changes {
                        // A letter typed into a field is a letter, unless it is what someone holds to talk.
                        let letter = typing && down && action != Action::Talk && watcher.binding(action).is_some_and(Binding::types);
                        if !system.peek().contains(&action) && !letter {
                            act((action, down));
                        }
                    }
                }
            }
        }
    });
    use_drop(move || {
        let _ = page.send(json!(null));
    });
    rsx! {}
}

/// The next key or side button, whatever it would do otherwise. A modifier alone is a key, such as Right Ctrl;
/// with `combos` it waits for the key it goes with.
const CHOOSE: &str = r#"
const combos = await dioxus.recv();
const modifier = /^(Control|Alt|Shift|Meta)/;
const whole = (event) => modifier.test(event.code) ? event.code : [event.ctrlKey && 'Ctrl', event.altKey && 'Alt', event.shiftKey && 'Shift', event.code].filter(Boolean).join('+');
let done = false;
const finish = (binding) => {
  if (done) return;
  done = true;
  for (const [what, then] of on) removeEventListener(what, then, true);
  dioxus.send(binding);
};
const stop = (event) => { event.preventDefault(); event.stopImmediatePropagation(); };
const down = (event) => {
  stop(event);
  if (event.code === 'Escape') return finish(null);
  if (combos && modifier.test(event.code)) return;
  finish(combos ? whole(event) : event.code);
};
const up = (event) => { stop(event); if (combos && modifier.test(event.code)) finish(event.code); };
const mouse = (event) => {
  const code = event.button === 3 ? 'Mouse4' : event.button === 4 ? 'Mouse5' : '';
  if (!code) return;
  stop(event);
  if (event.type === 'mousedown') finish(code);
};
const on = [['keydown', down], ['keyup', up], ['mousedown', mouse], ['mouseup', mouse], ['auxclick', mouse]];
for (const [what, then] of on) addEventListener(what, then, true);
dioxus.recv().then(() => finish(null));
"#;

#[component]
fn Row(action: Action, label_: &'static str, clearable: bool) -> Element {
    let calls = use_calls();
    let mut choosing = use_signal(|| false);
    let mut wrong = use_signal(|| "");
    let key = calls.keys().of(action).to_owned();
    let mut asked = use_hook(|| CopyValue::new(None));
    let stop = move || {
        if let Some(page) = asked.write().take() {
            let page: dioxus::document::Eval = page;
            let _ = page.send(json!(null));
        }
        choosing.set(false);
        *CHOOSING.write() = false;
    };
    let choose = {
        let mut stop = stop;
        move |_| {
            if choosing() {
                return stop();
            }
            wrong.set("");
            choosing.set(true);
            *CHOOSING.write() = true;
            let mut page = eval(CHOOSE);
            // Holding to talk is one key; the others can be with modifiers, so as not to go off while typing.
            let _ = page.send(json!(action != Action::Talk));
            asked.set(Some(page));
            spawn(async move {
                if let Ok(Some(key)) = page.recv::<Option<String>>().await {
                    wrong.set(calls.bind(action, key).err().unwrap_or_default());
                }
                asked.set(None);
                choosing.set(false);
                *CHOOSING.write() = false;
            });
        }
    };
    // Leaving the screen in the middle of choosing mustn't leave every key asleep.
    use_drop(move || {
        if *choosing.peek() {
            let mut stop = stop;
            stop();
        }
    });
    rsx! {
        div { class: "row keybind",
            p { "{label_}" }
            kbd { if choosing() { "Press a key…" } else { {label(&key)} } }
            button { class: "wide", r#type: "button", "aria-label": "{label_}: change the key", onclick: choose, if choosing() { "Cancel" } else { "Change" } }
            if clearable && !key.is_empty() && !choosing() {
                button { class: "wide", r#type: "button", "aria-label": "{label_}: no key", onclick: move |_| { wrong.set(calls.bind(action, String::new()).err().unwrap_or_default()); }, "Clear" }
            }
        }
        if !wrong().is_empty() {
            p { class: "wrong", role: "alert", "{wrong}" }
        }
    }
}

/// Settings → Calls: holding to talk and the keys.
#[component]
pub fn KeySettings() -> Element {
    let calls: Calls = use_calls();
    let keys = calls.keys();
    let how = match REACH() {
        Reach::Everywhere if cfg!(windows) => "These work while you're in a call, even when Purrlor isn't the window in front, like in a game. Purrlor only notices the keys set here. Over a program that runs as administrator they don't. A mouse's side buttons work as well.",
        Reach::Everywhere => "These work while you're in a call, even when Purrlor isn't the window in front, like in a game. Purrlor only notices the keys set here. A mouse's side buttons work as well.",
        Reach::Portal => "Wayland lets no program watch the keyboard, so your desktop does it: when you join a call it may ask you which keys to use, and yours may differ from these there. A mouse's buttons only work while Purrlor is in front.",
        Reach::Front => "This desktop lets no program watch the keyboard, so these only work while Purrlor is the window in front. A mouse's side buttons work as well.",
    };
    rsx! {
        h3 { "Keys" }
        Switch { label: "Hold a key to talk", hint: "You are only heard while you hold it.", on: keys.talk, onchange: move |on| calls.set_talk(on) }
        if keys.talk {
            Row { action: Action::Talk, label_: "Hold to talk", clearable: false }
        }
        Row { action: Action::Mute, label_: "Mute / unmute", clearable: true }
        Row { action: Action::Deafen, label_: "Deafen / undeafen", clearable: true }
        p { class: "quiet", "{how}" }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys() -> Keys {
        Keys { talk: true, talk_key: "ControlRight".into(), mute: "Ctrl+KeyM".into(), deafen: String::new() }
    }

    #[test]
    fn with_a_key_to_talk_mute_has_none() {
        let actions = |keys: &Keys| keys.bound().into_iter().map(|(action, _)| action).collect::<Vec<_>>();
        assert_eq!(actions(&keys()), [Action::Talk]);
        assert_eq!(actions(&Keys { talk: false, ..keys() }), [Action::Mute]);
        assert_eq!(actions(&Keys { talk: false, mute: String::new(), ..keys() }), []);
    }

    #[test]
    fn one_key_does_one_thing() {
        let mut keys = keys();
        assert!(keys.bind(Action::Deafen, "ControlRight".into()).is_err(), "it is the key to talk");
        assert_eq!(keys.bind(Action::Deafen, "Ctrl+KeyM".into()), Ok(()));
        assert_eq!((keys.mute.as_str(), keys.deafen.as_str()), ("", "Ctrl+KeyM"));
        assert_eq!(keys.bind(Action::Mute, "Alt+KeyM".into()), Ok(()));
        assert_eq!(keys.deafen, "Ctrl+KeyM", "other modifiers are another press");
        assert!(keys.bind(Action::Talk, "KeyM".into()).is_ok());
        assert_eq!((keys.mute.as_str(), keys.deafen.as_str()), ("", ""));
    }
}
