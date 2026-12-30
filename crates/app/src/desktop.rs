//! The desktop system's notifications, while the app runs: the freedesktop service on Linux, and toasts on
//! Windows. Nothing here waits for the system, and a system without them is no more than a switch that is off.
use std::sync::{Mutex, PoisonError};

use futures_channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};

/// Where to say what was clicked.
static CLICKED: Mutex<Option<UnboundedSender<String>>> = Mutex::new(None);

/// The addresses of notifications that get clicked, from now on.
pub fn clicks() -> UnboundedReceiver<String> {
    let (to, from) = unbounded();
    *CLICKED.lock().unwrap_or_else(PoisonError::into_inner) = Some(to);
    from
}

fn clicked(url: &str) {
    if let Some(to) = CLICKED.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
        let _ = to.unbounded_send(url.to_owned());
    }
}

/// Brings the window to whoever clicked a notification.
pub fn come_forward() {
    #[cfg(feature = "desktop")]
    {
        let window = &dioxus::desktop::window().window;
        window.set_visible(true);
        window.set_minimized(false);
        window.set_focus();
    }
}

pub use system::{close, close_all, show, start};
#[cfg(all(target_os = "linux", feature = "desktop"))]
pub use system::launcher_count;

#[cfg(target_os = "linux")]
mod system {
    use std::{cell::RefCell, collections::HashMap};

    use gio::{glib::{Variant, VariantTy, variant::ToVariant}};
    use purrlor_core::protocol::Notice;

    const NAME: &str = "org.freedesktop.Notifications";
    const PATH: &str = "/org/freedesktop/Notifications";
    /// How long the service gets to answer.
    const PATIENCE: i32 = 5000;

    #[derive(Default)]
    struct Here {
        bus: Option<gio::DBusConnection>,
        /// The service reads tags in the text, so ours must not look like any.
        markup: bool,
        /// The notification shown for each tag, which the next one takes the place of.
        ids: HashMap<String, u32>,
        /// Where each one leads.
        urls: HashMap<u32, String>,
    }

    thread_local! {
        /// Everything here happens on the screens' own thread.
        static HERE: RefCell<Here> = RefCell::default();
    }

    fn call(bus: &gio::DBusConnection, method: &str, about: Option<&Variant>, answer: &str, then: impl FnOnce(Option<Variant>) + 'static) {
        let answer = VariantTy::new(answer).ok();
        bus.call(Some(NAME), PATH, NAME, method, about, answer, gio::DBusCallFlags::NONE, PATIENCE, gio::Cancellable::NONE, |answered| then(answered.ok()));
    }

    /// Whether there is a service to show them.
    pub async fn start() -> bool {
        if HERE.with_borrow(|here| here.bus.is_some()) {
            return true;
        }
        let (tell, told) = futures_channel::oneshot::channel();
        gio::bus_get(gio::BusType::Session, gio::Cancellable::NONE, move |bus| {
            let Ok(bus) = bus else {
                let _ = tell.send(false);
                return;
            };
            // Losing the session's bus must not end the app.
            bus.set_exit_on_close(false);
            let asked = bus.clone();
            call(&asked, "GetCapabilities", None, "(as)", move |answer| {
                let Some((can,)) = answer.and_then(|answer| answer.get::<(Vec<String>,)>()) else {
                    let _ = tell.send(false);
                    return;
                };
                HERE.with_borrow_mut(|here| {
                    // Asked twice at once: once is enough to listen.
                    if here.bus.is_none() {
                        listen(&bus);
                    }
                    here.markup = can.iter().any(|one| one == "body-markup");
                    here.bus = Some(bus);
                });
                let _ = tell.send(true);
            });
        });
        told.await.unwrap_or(false)
    }

    fn listen(bus: &gio::DBusConnection) {
        // Held for as long as the app runs.
        let _ = bus.signal_subscribe(Some(NAME), Some(NAME), None, Some(PATH), None, gio::DBusSignalFlags::NONE, |_, _, _, _, signal, about| match signal {
            "ActionInvoked" => {
                if let Some((id, _)) = about.get::<(u32, String)>() && let Some(url) = HERE.with_borrow(|here| here.urls.get(&id).cloned()) {
                    super::clicked(&url);
                }
            }
            "NotificationClosed" => {
                if let Some((id, _)) = about.get::<(u32, u32)>() {
                    HERE.with_borrow_mut(|here| {
                        here.urls.remove(&id);
                        here.ids.retain(|_, shown| *shown != id);
                    });
                }
            }
            _ => {}
        });
    }

    /// The count on the app's icon in the dock, which Ubuntu's and others show.
    #[cfg(feature = "desktop")]
    pub fn launcher_count(count: i64) {
        let Some(bus) = HERE.with_borrow(|here| here.bus.clone()) else { return };
        let about = ("application://purrlor.desktop", HashMap::from([("count".to_owned(), count.to_variant()), ("count-visible".to_owned(), (count > 0).to_variant())])).to_variant();
        let _ = bus.emit_signal(None, "/net/meowops/purrlor", "com.canonical.Unity.LauncherEntry", "Update", Some(&about));
    }

    pub fn show(notice: &Notice) {
        let Some((bus, markup, before)) = HERE.with_borrow(|here| here.bus.clone().map(|bus| (bus, here.markup, here.ids.get(&notice.tag).copied()))) else { return };
        let body = if markup { notice.body.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;") } else { notice.body.clone() };
        let hints = HashMap::from([("category".to_owned(), "im.received".to_variant()), ("desktop-entry".to_owned(), "purrlor".to_variant()), ("suppress-sound".to_owned(), notice.quiet.to_variant())]);
        let about = ("Purrlor", before.unwrap_or(0), "", notice.title.as_str(), body.as_str(), vec!["default", "Open"], hints, -1_i32).to_variant();
        let (tag, url) = (notice.tag.clone(), notice.url.clone());
        call(&bus, "Notify", Some(&about), "(u)", move |answer| {
            if let Some((id,)) = answer.and_then(|answer| answer.get::<(u32,)>()) {
                HERE.with_borrow_mut(|here| {
                    here.ids.insert(tag, id);
                    here.urls.insert(id, url);
                });
            }
        });
    }

    fn take_away(here: &mut Here, id: u32) {
        here.urls.remove(&id);
        if let Some(bus) = &here.bus {
            call(bus, "CloseNotification", Some(&(id,).to_variant()), "()", |_| {});
        }
    }

    pub fn close(tags: &[String]) {
        HERE.with_borrow_mut(|here| {
            for tag in tags {
                if let Some(id) = here.ids.remove(tag) {
                    take_away(here, id);
                }
            }
        });
    }

    pub fn close_all() {
        let tags: Vec<String> = HERE.with_borrow(|here| here.ids.keys().cloned().collect());
        close(&tags);
    }
}

#[cfg(windows)]
mod system {
    use purrlor_core::protocol::Notice;
    use tauri_winrt_notification::Toast;

    /// What Windows knows the app by.
    const APP: &str = "Purrlor";

    /// Windows shows nothing from an app it has no name for.
    pub async fn start() -> bool {
        let key = windows_registry::CURRENT_USER.create(format!("Software\\Classes\\AppUserModelId\\{APP}"));
        key.and_then(|key| key.set_string("DisplayName", APP)).is_ok()
    }

    pub fn show(notice: &Notice) {
        let url = notice.url.clone();
        let mut toast = Toast::new(APP).title(&notice.title).text1(&notice.body).on_activated(move |_| {
            super::clicked(&url);
            Ok(())
        });
        if notice.quiet {
            toast = toast.sound(None);
        }
        if let Err(error) = toast.show() {
            eprintln!("a notification couldn't be shown: {error}");
        }
    }

    /// Toasts go by themselves, and the person clears what is left of them.
    pub fn close(_: &[String]) {}
    pub fn close_all() {}
}

#[cfg(not(any(target_os = "linux", windows)))]
mod system {
    use purrlor_core::protocol::Notice;

    pub async fn start() -> bool {
        false
    }
    pub fn show(_: &Notice) {}
    pub fn close(_: &[String]) {}
    pub fn close_all() {}
}
