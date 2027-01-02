//! The tray: Windows' notification area, and on Linux the status notifiers, spoken over D-Bus directly (no
//! library for it, and it can be told whether anyone shows them). A stock GNOME shows none without an extension.
use super::update::Status;

#[cfg(target_os = "linux")]
pub use linux::{start, update};
#[cfg(windows)]
pub use windows::{start, update};

#[cfg(not(any(target_os = "linux", windows)))]
pub fn start(_: fn(Heard)) {}
#[cfg(not(any(target_os = "linux", windows)))]
pub fn update(_: &Shown) {}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Choice {
    Open,
    Restart,
    StartOnLogin,
    Check,
    Quit,
}

#[cfg_attr(windows, allow(dead_code))]
#[derive(Debug, Clone, Copy)]
pub enum Heard {
    Chose(Choice),
    /// Whether anyone shows the tray.
    There(bool),
}

/// What the tray says.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Shown {
    pub server: String,
    pub unread: i64,
    pub start_on_login: bool,
    pub update: Status,
}

/// One line of the menu. Without a choice it is a line between.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub choice: Option<Choice>,
    pub label: String,
    pub checked: Option<bool>,
    pub enabled: bool,
}

pub fn menu(shown: &Shown) -> Vec<Item> {
    let item = |choice, label: String| Item { choice: Some(choice), label, checked: None, enabled: true };
    let line = || Item { choice: None, label: String::new(), checked: None, enabled: true };
    let mut menu = Vec::new();
    if let Status::Ready { version } = &shown.update {
        menu.extend([item(Choice::Restart, format!("Restart to update to {version}")), line()]);
    }
    let start = if cfg!(windows) { "Start with Windows" } else { "Start when you log in" };
    let check = match &shown.update {
        Status::Checking => "Checking for updates…".into(),
        Status::Downloading { version } => format!("Downloading {version}…"),
        _ => "Check for updates".into(),
    };
    let checks = !shown.update.busy() && !matches!(shown.update, Status::Ready { .. });
    menu.extend([
        item(Choice::Open, "Open Purrlor".into()),
        line(),
        Item { checked: Some(shown.start_on_login), ..item(Choice::StartOnLogin, start.into()) },
        Item { enabled: checks, ..item(Choice::Check, check) },
        line(),
        item(Choice::Quit, "Quit Purrlor".into()),
    ]);
    menu
}

pub fn words(shown: &Shown) -> String {
    let name = if shown.server.is_empty() { "Purrlor".to_owned() } else { format!("Purrlor — {}", shown.server) };
    if shown.unread > 0 { format!("{name} ({} unread)", shown.unread) } else { name }
}

const ICONS: [&[u8]; 2] = [include_bytes!("../../../deploy/desktop/icons/icon-32.png"), include_bytes!("../../../deploy/desktop/icons/icon-64.png")];

/// The icon as red, green, blue and alpha, with a dot when something is unread.
pub fn picture(large: bool, unread: bool) -> Option<(u32, Vec<u8>)> {
    let mut reader = png::Decoder::new(std::io::Cursor::new(ICONS[usize::from(large)])).read_info().ok()?;
    let mut pixels = vec![0; reader.output_buffer_size()?];
    let size = reader.next_frame(&mut pixels).ok()?.width;
    if unread {
        let (middle, radius) = (size as f32 * 0.74, size as f32 * 0.24);
        disc(&mut pixels, size, (middle, middle), radius + size as f32 * 0.07, [5, 6, 7]);
        disc(&mut pixels, size, (middle, middle), radius, [0xe5, 0x48, 0x4d]);
    }
    Some((size, pixels))
}

fn disc(pixels: &mut [u8], size: u32, middle: (f32, f32), radius: f32, color: [u8; 3]) {
    for (at, pixel) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x, y) = ((at as u32 % size) as f32 + 0.5, (at as u32 / size) as f32 + 0.5);
        if (x - middle.0).hypot(y - middle.1) <= radius {
            pixel.copy_from_slice(&[color[0], color[1], color[2], 255]);
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::{collections::HashMap, sync::{Mutex, PoisonError}};

    use gio::glib::{Variant, VariantTy, variant::{ObjectPath, ToVariant}};

    use super::{Choice, Heard, Item, Shown, menu, picture, words};

    const ITEM: &str = "/StatusNotifierItem";
    const MENU: &str = "/MenuBar";
    const ITEM_NAME: &str = "org.kde.StatusNotifierItem";
    const MENU_NAME: &str = "com.canonical.dbusmenu";
    const WATCHER: &str = "org.kde.StatusNotifierWatcher";
    const WHOLE: &str = r#"<node>
  <interface name="org.kde.StatusNotifierItem">
    <property name="Category" type="s" access="read"/><property name="Id" type="s" access="read"/>
    <property name="Title" type="s" access="read"/><property name="Status" type="s" access="read"/>
    <property name="WindowId" type="i" access="read"/><property name="IconName" type="s" access="read"/>
    <property name="IconPixmap" type="a(iiay)" access="read"/><property name="ToolTip" type="(sa(iiay)ss)" access="read"/>
    <property name="ItemIsMenu" type="b" access="read"/><property name="Menu" type="o" access="read"/>
    <method name="Activate"><arg name="x" type="i" direction="in"/><arg name="y" type="i" direction="in"/></method>
    <method name="SecondaryActivate"><arg name="x" type="i" direction="in"/><arg name="y" type="i" direction="in"/></method>
    <method name="ContextMenu"><arg name="x" type="i" direction="in"/><arg name="y" type="i" direction="in"/></method>
    <method name="Scroll"><arg name="delta" type="i" direction="in"/><arg name="orientation" type="s" direction="in"/></method>
    <signal name="NewIcon"/><signal name="NewToolTip"/>
  </interface>
  <interface name="com.canonical.dbusmenu">
    <property name="Version" type="u" access="read"/><property name="Status" type="s" access="read"/>
    <property name="TextDirection" type="s" access="read"/><property name="IconThemePath" type="as" access="read"/>
    <method name="GetLayout"><arg type="i" direction="in"/><arg type="i" direction="in"/><arg type="as" direction="in"/><arg type="u" direction="out"/><arg type="(ia{sv}av)" direction="out"/></method>
    <method name="GetGroupProperties"><arg type="ai" direction="in"/><arg type="as" direction="in"/><arg type="a(ia{sv})" direction="out"/></method>
    <method name="GetProperty"><arg type="i" direction="in"/><arg type="s" direction="in"/><arg type="v" direction="out"/></method>
    <method name="Event"><arg type="i" direction="in"/><arg type="s" direction="in"/><arg type="v" direction="in"/><arg type="u" direction="in"/></method>
    <method name="EventGroup"><arg type="a(isvu)" direction="in"/><arg type="ai" direction="out"/></method>
    <method name="AboutToShow"><arg type="i" direction="in"/><arg type="b" direction="out"/></method>
    <method name="AboutToShowGroup"><arg type="ai" direction="in"/><arg type="ai" direction="out"/><arg type="ai" direction="out"/></method>
    <signal name="LayoutUpdated"><arg type="u"/><arg type="i"/></signal>
  </interface>
</node>"#;

    struct Here {
        bus: Option<gio::DBusConnection>,
        shown: Shown,
        revision: u32,
        heard: Option<fn(Heard)>,
    }

    static HERE: Mutex<Here> = Mutex::new(Here { bus: None, shown: Shown { server: String::new(), unread: 0, start_on_login: false, update: super::Status::Idle }, revision: 1, heard: None });

    fn here() -> std::sync::MutexGuard<'static, Here> {
        HERE.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn hear(news: Heard) {
        let heard = here().heard;
        if let Some(heard) = heard {
            heard(news);
        }
    }

    /// Call on the thread of the window, once. `heard` is told of it all.
    pub fn start(heard: fn(Heard)) {
        here().heard = Some(heard);
        gio::bus_get(gio::BusType::Session, gio::Cancellable::NONE, |bus| {
            let Ok(bus) = bus else { return };
            bus.set_exit_on_close(false);
            let Ok(node) = gio::DBusNodeInfo::for_xml(WHOLE) else { return };
            let (Some(item), Some(list)) = (node.lookup_interface(ITEM_NAME), node.lookup_interface(MENU_NAME)) else { return };
            let registered = bus.register_object(ITEM, &item, |_, _, _, _, method, _, answer| {
                // A click on the icon, where the desktop says so.
                if method == "Activate" || method == "SecondaryActivate" {
                    hear(Heard::Chose(Choice::Open));
                }
                answer.return_value(None);
            }, |_, _, _, _, name| item_property(name), |_, _, _, _, _, _| false);
            let listed = bus.register_object(MENU, &list, |_, _, _, _, method, about, answer| answer.return_value(Some(&menu_call(method, &about)).filter(|reply| reply.n_children() > 0 || method == "Event")), |_, _, _, _, name| menu_property(name), |_, _, _, _, _, _| false);
            if registered.is_err() || listed.is_err() {
                return;
            }
            here().bus = Some(bus);
            gio::bus_watch_name(gio::BusType::Session, WATCHER, gio::BusNameWatcherFlags::NONE, |bus, _, _| register(&bus), |_, _| hear(Heard::There(false)));
        });
    }

    /// Asks whoever shows trays to show this one.
    fn register(bus: &gio::DBusConnection) {
        let asked = bus.clone();
        bus.call(Some(WATCHER), "/StatusNotifierWatcher", WATCHER, "RegisterStatusNotifierItem", Some(&(ITEM,).to_variant()), None, gio::DBusCallFlags::NONE, 5000, gio::Cancellable::NONE, move |registered| {
            if registered.is_err() {
                return hear(Heard::There(false));
            }
            // A watcher may have nobody who draws.
            let about = (WATCHER, "IsStatusNotifierHostRegistered").to_variant();
            asked.call(Some(WATCHER), "/StatusNotifierWatcher", "org.freedesktop.DBus.Properties", "Get", Some(&about), VariantTy::new("(v)").ok(), gio::DBusCallFlags::NONE, 5000, gio::Cancellable::NONE, |answer| {
                let host = answer.ok().and_then(|answer| answer.child_value(0).as_variant()?.get::<bool>());
                hear(Heard::There(host != Some(false)));
            });
        });
    }

    fn pixmaps(unread: bool) -> Vec<(i32, i32, Vec<u8>)> {
        [false, true].into_iter().filter_map(|large| picture(large, unread)).map(|(size, mut pixels)| {
            // Alpha first, as the protocol wants it.
            pixels.as_chunks_mut::<4>().0.iter_mut().for_each(|pixel| pixel.rotate_right(1));
            (size as i32, size as i32, pixels)
        }).collect()
    }

    fn item_property(name: &str) -> Variant {
        let shown = here().shown.clone();
        match name {
            "Category" => "Communications".to_variant(),
            "Id" => "purrlor".to_variant(),
            "Title" => "Purrlor".to_variant(),
            "Status" => "Active".to_variant(),
            "WindowId" => 0_i32.to_variant(),
            "IconPixmap" => pixmaps(shown.unread > 0).to_variant(),
            "ToolTip" => (String::new(), Vec::<(i32, i32, Vec<u8>)>::new(), words(&shown), String::new()).to_variant(),
            "ItemIsMenu" => false.to_variant(),
            "Menu" => ObjectPath::try_from(MENU.to_owned()).map_or_else(|_| "".to_variant(), |path| path.to_variant()),
            _ => "".to_variant(),
        }
    }

    fn menu_property(name: &str) -> Variant {
        match name {
            "Version" => 3_u32.to_variant(),
            "Status" => "normal".to_variant(),
            "TextDirection" => "ltr".to_variant(),
            _ => Vec::<String>::new().to_variant(),
        }
    }

    /// The items are numbered from 1, in order. 0 is the menu itself.
    fn properties(item: &Item) -> HashMap<String, Variant> {
        let mut all = HashMap::new();
        if item.choice.is_none() {
            all.insert("type".to_owned(), "separator".to_variant());
            return all;
        }
        // An underscore marks a letter as a shortcut.
        all.insert("label".to_owned(), item.label.replace('_', "__").to_variant());
        all.insert("enabled".to_owned(), item.enabled.to_variant());
        if let Some(checked) = item.checked {
            all.insert("toggle-type".to_owned(), "checkmark".to_variant());
            all.insert("toggle-state".to_owned(), i32::from(checked).to_variant());
        }
        all
    }

    fn entry(id: i32, items: &[Item]) -> HashMap<String, Variant> {
        let at = usize::try_from(id).ok().and_then(|id| id.checked_sub(1));
        match at.and_then(|at| items.get(at)) {
            Some(item) => properties(item),
            None if id == 0 => HashMap::from([("children-display".to_owned(), "submenu".to_variant())]),
            None => HashMap::new(),
        }
    }

    fn click(id: i32, what: &str) {
        if what != "clicked" {
            return;
        }
        let items = menu(&here().shown);
        let item = usize::try_from(id).ok().and_then(|id| id.checked_sub(1)).and_then(|at| items.get(at));
        if let Some(choice) = item.filter(|item| item.enabled).and_then(|item| item.choice) {
            hear(Heard::Chose(choice));
        }
    }

    /// The answer to a call of the menu. An empty tuple where there is nothing to say.
    fn menu_call(method: &str, about: &Variant) -> Variant {
        let (shown, revision) = {
            let here = here();
            (here.shown.clone(), here.revision)
        };
        let items = menu(&shown);
        let first = || about.try_child_value(0).and_then(|value| value.get::<i32>()).unwrap_or(0);
        let ids = || about.try_child_value(0).and_then(|value| value.get::<Vec<i32>>()).unwrap_or_default();
        match method {
            "GetLayout" => {
                let under = first();
                let child = |at: usize| (at as i32 + 1, properties(&items[at]), Vec::<Variant>::new()).to_variant();
                let children: Vec<Variant> = if under == 0 { (0..items.len()).map(child).collect() } else { Vec::new() };
                (revision, (under, entry(under, &items), children)).to_variant()
            }
            "GetGroupProperties" => {
                let asked = ids();
                let asked = if asked.is_empty() { (0..=items.len() as i32).collect() } else { asked };
                (asked.into_iter().map(|id| (id, entry(id, &items))).collect::<Vec<_>>(),).to_variant()
            }
            "GetProperty" => {
                let name = about.try_child_value(1).and_then(|value| value.get::<String>()).unwrap_or_default();
                (entry(first(), &items).remove(&name).unwrap_or_else(|| "".to_variant()),).to_variant()
            }
            "Event" => {
                click(first(), &about.try_child_value(1).and_then(|value| value.get::<String>()).unwrap_or_default());
                ().to_variant()
            }
            "EventGroup" => {
                if let Some(events) = about.try_child_value(0) {
                    for event in events.iter() {
                        if let (Some(id), Some(what)) = (event.child_value(0).get::<i32>(), event.child_value(1).get::<String>()) {
                            click(id, &what);
                        }
                    }
                }
                (Vec::<i32>::new(),).to_variant()
            }
            "AboutToShow" => (false,).to_variant(),
            "AboutToShowGroup" => (Vec::<i32>::new(), Vec::<i32>::new()).to_variant(),
            _ => ().to_variant(),
        }
    }

    pub fn update(shown: &Shown) {
        let (bus, revision, before) = {
            let mut here = here();
            if here.shown == *shown {
                return;
            }
            let before = std::mem::replace(&mut here.shown, shown.clone());
            here.revision += 1;
            (here.bus.clone(), here.revision, before)
        };
        let Some(bus) = bus else { return };
        let signal = |path: &str, interface: &str, name: &str, about: Option<&Variant>| drop(bus.emit_signal(None, path, interface, name, about));
        if (before.unread > 0) != (shown.unread > 0) {
            signal(ITEM, ITEM_NAME, "NewIcon", None);
        }
        signal(ITEM, ITEM_NAME, "NewToolTip", None);
        signal(MENU, MENU_NAME, "LayoutUpdated", Some(&(revision, 0_i32).to_variant()));
    }
}

#[cfg(windows)]
mod windows {
    use std::cell::RefCell;

    use dioxus::desktop::trayicon::{Icon, TrayIcon, TrayIconBuilder, menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem}};

    use super::{Heard, Shown, menu, picture, words};

    thread_local! {
        static TRAY: RefCell<Option<TrayIcon>> = const { RefCell::new(None) };
    }

    /// Call on the thread of the window, once. What is chosen comes through Dioxus's own events.
    pub fn start(heard: fn(Heard)) {
        let built = TrayIconBuilder::new().with_tooltip("Purrlor").with_menu_on_left_click(false);
        let built = match picture(false, false).and_then(|(size, pixels)| Icon::from_rgba(pixels, size, size).ok()) {
            Some(icon) => built.with_icon(icon),
            None => built,
        };
        let tray = built.build().ok();
        heard(Heard::There(tray.is_some()));
        TRAY.set(tray);
    }

    pub fn update(shown: &Shown) {
        TRAY.with_borrow(|tray| {
            let Some(tray) = tray else { return };
            let list = Menu::new();
            for item in menu(shown) {
                let Some(choice) = item.choice else {
                    let _ = list.append(&PredefinedMenuItem::separator());
                    continue;
                };
                // The choice is its ID.
                let id = format!("{choice:?}");
                let _ = match item.checked {
                    Some(checked) => list.append(&CheckMenuItem::with_id(id, &item.label, item.enabled, checked, None)),
                    None => list.append(&MenuItem::with_id(id, &item.label, item.enabled, None)),
                };
            }
            tray.set_menu(Some(Box::new(list)));
            let _ = tray.set_tooltip(Some(words(shown)));
            if let Some(icon) = picture(false, shown.unread > 0).and_then(|(size, pixels)| Icon::from_rgba(pixels, size, size).ok()) {
                let _ = tray.set_icon(Some(icon));
            }
        });
    }
}

/// The count on the taskbar button (Windows), as red with white numbers.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn count_badge(unread: i64) -> (u32, Vec<u8>) {
    const SIZE: u32 = 32;
    // The digits, three wide and five high.
    const DIGITS: [u16; 11] = [0o75557, 0o26227, 0o71747, 0o71717, 0o55711, 0o74717, 0o74757, 0o71111, 0o75757, 0o75717, 0o02720];
    let mut pixels = vec![0; (SIZE * SIZE * 4) as usize];
    disc(&mut pixels, SIZE, (16.0, 16.0), 15.5, [0xe5, 0x48, 0x4d]);
    let text: Vec<usize> = if unread > 99 { vec![9, 9, 10] } else { unread.max(1).to_string().bytes().map(|digit| usize::from(digit - b'0')).collect() };
    let scale: u32 = if text.len() > 2 { 2 } else { 4 };
    let width = scale * (text.len() as u32 * 4 - 1);
    for (place, digit) in text.iter().enumerate() {
        for row in 0..5 {
            for column in 0..3 {
                if DIGITS[*digit] >> (14 - row * 3 - column) & 1 == 1 {
                    let (left, top) = ((SIZE - width) / 2 + scale * (place as u32 * 4 + column), (SIZE - 5 * scale) / 2 + scale * row);
                    for y in top..top + scale {
                        for x in left..left + scale {
                            let at = ((y * SIZE + x) * 4) as usize;
                            pixels[at..at + 4].copy_from_slice(&[255; 4]);
                        }
                    }
                }
            }
        }
    }
    (SIZE, pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_offers_a_restart_only_when_an_update_is_ready() {
        let mut shown = Shown { server: "purr.example".into(), unread: 2, start_on_login: true, ..Shown::default() };
        let labels = |shown: &Shown| menu(shown).into_iter().map(|item| item.label).collect::<Vec<_>>();
        assert_eq!(labels(&shown)[0], "Open Purrlor");
        assert_eq!(words(&shown), "Purrlor — purr.example (2 unread)");
        shown.update = Status::Ready { version: "3.1.0".into() };
        assert_eq!(labels(&shown)[0], "Restart to update to 3.1.0");
        assert!(menu(&shown).iter().any(|item| item.choice == Some(Choice::Check) && !item.enabled));
    }

    #[test]
    fn the_icon_has_a_dot_when_unread() {
        let (size, plain) = picture(false, false).expect("an icon");
        let (_, dotted) = picture(false, true).expect("an icon");
        assert_eq!((size, plain.len()), (32, 32 * 32 * 4));
        assert_ne!(plain, dotted);
        for unread in [1, 42, 1000] {
            assert_eq!(count_badge(unread).1.len(), 32 * 32 * 4);
        }
    }
}
