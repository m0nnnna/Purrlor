//! The call's keys: hold to talk, mute and deafen. A binding is modifiers and a key joined by `+`, such as
//! `Ctrl+Shift+KeyM`. The key is what `KeyboardEvent.code` calls it (a place on the keyboard, whatever is
//! printed there), or `Mouse4` and `Mouse5` for a mouse's side buttons. Empty is no key.
//!
//! What matches which is the same wherever the key is heard: in the page, or in another window.
use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Action {
    Talk,
    Mute,
    Deafen,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub code: String,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl Binding {
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts: Vec<&str> = text.split('+').collect();
        let code = parts.pop().filter(|code| !code.is_empty())?.to_owned();
        Some(Self { code, ctrl: parts.contains(&"Ctrl"), alt: parts.contains(&"Alt"), shift: parts.contains(&"Shift") })
    }

    fn plain(&self) -> bool {
        !(self.ctrl || self.alt || self.shift)
    }

    /// One without modifiers ignores them, so that holding Shift to run in a game doesn't stop someone from
    /// talking. One with modifiers needs exactly those.
    pub fn matches(&self, code: &str, mods: Mods) -> bool {
        self.code == code && (self.plain() || (self.ctrl, self.alt, self.shift) == (mods.ctrl, mods.alt, mods.shift))
    }

    /// Whether one press could be both.
    pub fn clashes(&self, other: &Self) -> bool {
        self.code == other.code && (self.plain() || other.plain() || self == other)
    }

    /// Whether pressing it in a text field writes something.
    pub fn types(&self) -> bool {
        self.plain() && (self.code.starts_with("Key") || self.code.starts_with("Digit") || self.code.starts_with("Numpad") || ["Space", "Enter", "Backspace", "Tab", "Minus", "Equal", "BracketLeft", "BracketRight", "Backslash", "Semicolon", "Quote", "Backquote", "Comma", "Period", "Slash", "IntlBackslash"].contains(&self.code.as_str()))
    }

    /// As the desktop's shortcut portal wants it. Mouse buttons can't be asked for there.
    #[cfg(any(feature = "desktop", test))]
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn trigger(&self) -> Option<String> {
        let key = match self.code.as_str() {
            code if code.len() == 4 && code.starts_with("Key") => code[3..].to_lowercase(),
            code if code.len() == 6 && code.starts_with("Digit") => code[5..].to_owned(),
            code if code.strip_prefix('F').is_some_and(|number| number.parse::<u8>().is_ok()) => code.to_owned(),
            "Space" => "space".into(),
            "Pause" => "Pause".into(),
            "ScrollLock" => "Scroll_Lock".into(),
            "Insert" | "Home" | "End" => self.code.clone(),
            "ControlRight" => "Control_R".into(),
            "ControlLeft" => "Control_L".into(),
            "Backquote" => "grave".into(),
            _ => return None,
        };
        let mods = [(self.ctrl, "CTRL+"), (self.alt, "ALT+"), (self.shift, "SHIFT+")];
        Some(mods.iter().filter(|(on, _)| *on).map(|(_, name)| *name).collect::<String>() + &key)
    }
}

/// `ControlRight` as `Right Ctrl`, `Ctrl+Shift+KeyM` as `Ctrl+Shift+M`.
pub fn label(binding: &str) -> String {
    let Some(parsed) = Binding::parse(binding) else { return "Not set".into() };
    let mods = [(parsed.ctrl, "Ctrl+"), (parsed.alt, "Alt+"), (parsed.shift, "Shift+")];
    let mods: String = mods.iter().filter(|(on, _)| *on).map(|(_, name)| *name).collect();
    mods + &key_name(&parsed.code)
}

fn key_name(code: &str) -> String {
    if let Some(rest) = code.strip_prefix("Key").or_else(|| code.strip_prefix("Digit")) {
        return rest.into();
    }
    if let Some(number) = code.strip_prefix("Mouse") {
        return format!("Mouse {number}");
    }
    if let Some(key) = code.strip_prefix("Numpad") {
        return format!("Num {key}");
    }
    for side in ["Right", "Left"] {
        if let Some(key) = code.strip_suffix(side).filter(|key| !key.is_empty() && *key != "Arrow") {
            return format!("{side} {}", if key == "Control" { "Ctrl" } else { key });
        }
    }
    code.into()
}

/// Which of the bound keys are down. Each press is compared and forgotten.
#[derive(Debug, Default)]
pub struct Watcher {
    bound: Vec<(Action, Binding)>,
    held: BTreeSet<Action>,
}

impl Watcher {
    pub fn new(bound: Vec<(Action, Binding)>) -> Self {
        Self { bound, held: BTreeSet::new() }
    }

    /// What a key or button going down or up means: which actions start or end. A key that repeats starts once.
    pub fn hear(&mut self, code: &str, mods: Mods, down: bool) -> Vec<(Action, bool)> {
        let mut changed = Vec::new();
        for (action, binding) in &self.bound {
            let now = if down { binding.matches(code, mods) && self.held.insert(*action) } else { binding.code == code && self.held.remove(action) };
            if now {
                changed.push((*action, down));
            }
        }
        changed
    }

    /// Everything is let go: nothing can be released once nothing listens.
    pub fn release(&mut self) -> Vec<(Action, bool)> {
        std::mem::take(&mut self.held).into_iter().map(|action| (action, false)).collect()
    }

    pub fn binding(&self, action: Action) -> Option<&Binding> {
        self.bound.iter().find(|(bound, _)| *bound == action).map(|(_, binding)| binding)
    }
}

/// The modifiers that are down, from the keys themselves.
#[cfg(any(feature = "desktop", test))]
#[derive(Debug, Default)]
pub struct Modifiers(BTreeSet<&'static str>);

#[cfg(any(feature = "desktop", test))]
impl Modifiers {
    pub fn hear(&mut self, code: &'static str, down: bool) -> Mods {
        if ["ControlLeft", "ControlRight", "AltLeft", "AltRight", "ShiftLeft", "ShiftRight"].contains(&code) {
            if down { self.0.insert(code) } else { self.0.remove(code) };
        }
        let any = |name: &str| self.0.iter().any(|held| held.starts_with(name));
        Mods { ctrl: any("Control"), alt: any("Alt"), shift: any("Shift") }
    }
}

/// Keys 1 to 88, which the scan codes of a PC and Linux's own numbers agree on.
#[cfg(any(feature = "desktop", test))]
const COMMON: [&str; 89] = [
    "", "Escape", "Digit1", "Digit2", "Digit3", "Digit4", "Digit5", "Digit6", "Digit7", "Digit8", "Digit9", "Digit0", "Minus", "Equal", "Backspace", "Tab",
    "KeyQ", "KeyW", "KeyE", "KeyR", "KeyT", "KeyY", "KeyU", "KeyI", "KeyO", "KeyP", "BracketLeft", "BracketRight", "Enter", "ControlLeft", "KeyA", "KeyS",
    "KeyD", "KeyF", "KeyG", "KeyH", "KeyJ", "KeyK", "KeyL", "Semicolon", "Quote", "Backquote", "ShiftLeft", "Backslash", "KeyZ", "KeyX", "KeyC", "KeyV",
    "KeyB", "KeyN", "KeyM", "Comma", "Period", "Slash", "ShiftRight", "NumpadMultiply", "AltLeft", "Space", "CapsLock", "F1", "F2", "F3", "F4", "F5",
    "F6", "F7", "F8", "F9", "F10", "NumLock", "ScrollLock", "Numpad7", "Numpad8", "Numpad9", "NumpadSubtract", "Numpad4", "Numpad5", "Numpad6", "NumpadAdd", "Numpad1",
    "Numpad2", "Numpad3", "Numpad0", "NumpadDecimal", "", "", "IntlBackslash", "F11", "F12",
];
#[cfg(any(feature = "desktop", test))]
const FUNCTION: [&str; 12] = ["F13", "F14", "F15", "F16", "F17", "F18", "F19", "F20", "F21", "F22", "F23", "F24"];

/// Linux's number of a key (an X11 keycode less 8).
#[cfg(any(feature = "desktop", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn from_evdev(number: u32) -> Option<&'static str> {
    let code = match number {
        0..=88 => COMMON[number as usize],
        96 => "NumpadEnter",
        97 => "ControlRight",
        98 => "NumpadDivide",
        99 => "PrintScreen",
        100 => "AltRight",
        102 => "Home",
        103 => "ArrowUp",
        104 => "PageUp",
        105 => "ArrowLeft",
        106 => "ArrowRight",
        107 => "End",
        108 => "ArrowDown",
        109 => "PageDown",
        110 => "Insert",
        111 => "Delete",
        119 => "Pause",
        125 => "MetaLeft",
        126 => "MetaRight",
        127 => "ContextMenu",
        183..=194 => FUNCTION[(number - 183) as usize],
        _ => "",
    };
    (!code.is_empty()).then_some(code)
}

/// A PC keyboard's scan code, and whether it is one of the extra keys, as Windows says them.
#[cfg(any(feature = "desktop", test))]
#[cfg_attr(not(windows), allow(dead_code))]
pub fn from_scan(scan: u32, extended: bool) -> Option<&'static str> {
    let code = match (scan, extended) {
        // The keyboard adds a Shift of its own around some keys.
        (0x2a | 0x36, true) => "",
        (0x45, false) => "Pause",
        (0x45, true) => "NumLock",
        (0..=88, false) => COMMON[scan as usize],
        (100..=110, false) => FUNCTION[(scan - 100) as usize],
        (118, false) => "F24",
        (0x1c, true) => "NumpadEnter",
        (0x1d, true) => "ControlRight",
        (0x35, true) => "NumpadDivide",
        (0x37, true) => "PrintScreen",
        (0x38, true) => "AltRight",
        (0x47, true) => "Home",
        (0x48, true) => "ArrowUp",
        (0x49, true) => "PageUp",
        (0x4b, true) => "ArrowLeft",
        (0x4d, true) => "ArrowRight",
        (0x4f, true) => "End",
        (0x50, true) => "ArrowDown",
        (0x51, true) => "PageDown",
        (0x52, true) => "Insert",
        (0x53, true) => "Delete",
        (0x5b, true) => "MetaLeft",
        (0x5c, true) => "MetaRight",
        (0x5d, true) => "ContextMenu",
        _ => "",
    };
    (!code.is_empty()).then_some(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binding(text: &str) -> Binding {
        Binding::parse(text).expect("a binding")
    }
    const NONE: Mods = Mods { ctrl: false, alt: false, shift: false };

    #[test]
    fn modifiers_count_only_where_a_binding_has_them() {
        let shift = Mods { shift: true, ..NONE };
        let both = Mods { ctrl: true, shift: true, ..NONE };
        assert!(binding("KeyV").matches("KeyV", shift), "a plain key ignores them");
        assert!(binding("Ctrl+Shift+KeyM").matches("KeyM", both));
        assert!(!binding("Ctrl+Shift+KeyM").matches("KeyM", shift));
        assert!(!binding("Ctrl+KeyM").matches("KeyM", both), "exactly those");
        assert!(!binding("KeyV").matches("KeyB", NONE));
        assert!(Binding::parse("").is_none() && Binding::parse("Ctrl+").is_none());
    }

    #[test]
    fn one_press_is_one_action_until_let_go() {
        let mut watcher = Watcher::new(vec![(Action::Talk, binding("ControlRight")), (Action::Mute, binding("Ctrl+KeyM"))]);
        assert_eq!(watcher.hear("ControlRight", NONE, true), [(Action::Talk, true)]);
        assert_eq!(watcher.hear("ControlRight", NONE, true), [], "a key that repeats");
        assert_eq!(watcher.hear("KeyM", Mods { ctrl: true, ..NONE }, true), [(Action::Mute, true)]);
        assert_eq!(watcher.hear("KeyM", NONE, false), [(Action::Mute, false)], "also without the modifier by then");
        assert_eq!(watcher.hear("KeyM", NONE, false), []);
        assert_eq!(watcher.release(), [(Action::Talk, false)]);
        assert_eq!(watcher.hear("ControlRight", NONE, false), []);
    }

    #[test]
    fn keys_are_numbered_alike() {
        assert_eq!(from_evdev(97), Some("ControlRight"));
        assert_eq!(from_evdev(50), Some("KeyM"));
        assert_eq!(from_scan(0x1d, true), Some("ControlRight"));
        assert_eq!(from_scan(0x32, false), Some("KeyM"));
        assert_eq!(from_scan(0x2a, true), None);
        assert_eq!(from_evdev(0), None);
    }

    #[test]
    fn held_modifiers_come_from_the_keys() {
        let mut held = Modifiers::default();
        held.hear("ControlLeft", true);
        assert!(held.hear("ControlRight", true).ctrl);
        assert!(held.hear("ControlLeft", false).ctrl, "the other one is still down");
        assert!(!held.hear("ControlRight", false).ctrl);
    }

    #[test]
    fn names_clashes_and_triggers() {
        assert_eq!(label("ControlRight"), "Right Ctrl");
        assert_eq!(label("Ctrl+Shift+KeyM"), "Ctrl+Shift+M");
        assert_eq!(label("Mouse4"), "Mouse 4");
        assert_eq!(label(""), "Not set");
        assert!(binding("KeyM").clashes(&binding("Ctrl+KeyM")));
        assert!(!binding("Ctrl+KeyM").clashes(&binding("Alt+KeyM")));
        assert_eq!(binding("Ctrl+Shift+KeyM").trigger().as_deref(), Some("CTRL+SHIFT+m"));
        assert_eq!(binding("Mouse4").trigger(), None);
    }
}
