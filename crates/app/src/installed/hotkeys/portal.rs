//! Wayland: the desktop portal's global shortcuts. The desktop asks the person which keys, shows that in its own
//! settings, and tells us when one of the actions starts and ends; we never see a key.
use std::{cell::RefCell, collections::HashMap, rc::Rc};

use gio::glib::{Variant, variant::{ObjectPath, ToVariant}};

use super::{Heard, Tell};
use crate::installed::keys::{Action, Binding};

const NAME: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
const SHORTCUTS: &str = "org.freedesktop.portal.GlobalShortcuts";

/// The entry of that name in a dictionary of the portal's.
fn entry(dictionary: &Variant, name: &str) -> Option<Variant> {
    dictionary.iter().find(|entry| entry.child_value(0).str() == Some(name)).and_then(|entry| entry.child_value(1).as_variant())
}

fn call(bus: &gio::DBusConnection, path: &str, interface: &str, method: &str, about: &Variant, then: impl FnOnce(Option<Variant>) + 'static) {
    bus.call(Some(NAME), path, interface, method, Some(about), None, gio::DBusCallFlags::NONE, 10_000, gio::Cancellable::NONE, |answered| then(answered.ok()));
}

fn session_bus(then: impl FnOnce(gio::DBusConnection) + 'static) {
    gio::bus_get(gio::BusType::Session, gio::Cancellable::NONE, |bus| {
        if let Ok(bus) = bus {
            bus.set_exit_on_close(false);
            then(bus);
        }
    });
}

/// Whether there is such a portal.
pub async fn there() -> bool {
    let (tell, told) = futures_channel::oneshot::channel();
    // What gio calls is outside Dioxus, so the answer is brought back to whoever asks.
    ask(move |there| {
        let _ = tell.send(there);
    });
    told.await.unwrap_or(false)
}

fn ask(answer: impl FnOnce(bool) + 'static) {
    session_bus(move |bus| {
        // Says who we are, where the portal asks. Older ones don't know the call.
        let who = ("net.meowops.purrlor", HashMap::<String, Variant>::new()).to_variant();
        let asked = bus.clone();
        call(&bus, PATH, "org.freedesktop.host.portal.Registry", "Register", &who, move |_| {
            call(&asked, PATH, "org.freedesktop.DBus.Properties", "Get", &(SHORTCUTS, "version").to_variant(), |version| {
                answer(version.is_some_and(|version| version.child_value(0).as_variant().and_then(|number| number.get::<u32>()).is_some()));
            });
        });
    });
}

#[derive(Default)]
struct Session {
    bus: Option<gio::DBusConnection>,
    path: Option<String>,
    signals: Vec<gio::SignalSubscriptionId>,
    ended: bool,
}

pub struct Listening(Rc<RefCell<Session>>);

fn id(action: Action) -> &'static str {
    match action {
        Action::Talk => "talk",
        Action::Mute => "mute",
        Action::Deafen => "deafen",
    }
}

fn action(id: &str) -> Option<Action> {
    [Action::Talk, Action::Mute, Action::Deafen].into_iter().find(|action| self::id(*action) == id)
}

/// Makes a request and waits for the portal's answer to it, which comes as a signal.
fn request(bus: &gio::DBusConnection, method: &str, token: &str, about: Variant, then: impl FnOnce(Variant) + 'static) {
    let Some(me) = bus.unique_name() else { return };
    let path = format!("{PATH}/request/{}/{token}", me.trim_start_matches(':').replace('.', "_"));
    let waiting = Rc::new(RefCell::new(None));
    let then = Rc::new(RefCell::new(Some(then)));
    // Before the call: the answer may come first.
    let subscription = bus.signal_subscribe(Some(NAME), Some("org.freedesktop.portal.Request"), Some("Response"), Some(&path), None, gio::DBusSignalFlags::NO_MATCH_RULE, {
        let (waiting, then) = (Answer(waiting.clone()), Answer(then.clone()));
        move |bus, _, _, _, _, about| {
            if let Some(subscription) = waiting.with(|waiting| waiting.take()) {
                bus.signal_unsubscribe(subscription);
            }
            let ok = about.try_child_value(0).and_then(|code| code.get::<u32>()) == Some(0);
            if let (true, Some(results), Some(then)) = (ok, about.try_child_value(1), then.with(Option::take)) {
                then(results);
            }
        }
    });
    *waiting.borrow_mut() = Some(subscription);
    // With no match rule of our own: the bus sends a signal meant for us anyway.
    call(bus, PATH, SHORTCUTS, method, &about, |_| {});
}

/// gio asks for what a signal's closure holds to be sendable, but calls it on this thread only.
struct Answer<T>(Rc<RefCell<T>>);
impl<T> Answer<T> {
    fn with<R>(&self, work: impl FnOnce(&mut T) -> R) -> R {
        work(&mut self.0.borrow_mut())
    }
}

pub fn listen(bound: &[(Action, Binding)], tell: Tell) -> Listening {
    let session = Rc::new(RefCell::new(Session::default()));
    let held = session.clone();
    let shortcuts: Vec<(String, HashMap<String, Variant>)> = bound.iter().map(|(action, binding)| {
        let description = match action {
            Action::Talk => "Hold to talk",
            Action::Mute => "Mute or unmute",
            Action::Deafen => "Deafen or undeafen",
        };
        let mut about = HashMap::from([("description".to_owned(), description.to_variant())]);
        if let Some(trigger) = binding.trigger() {
            about.insert("preferred_trigger".to_owned(), trigger.to_variant());
        }
        (id(*action).to_owned(), about)
    }).collect();
    session_bus(move |bus| {
        let token = format!("purrlor{}", rand::random::<u32>());
        let about = (HashMap::from([("handle_token".to_owned(), token.to_variant()), ("session_handle_token".to_owned(), token.to_variant())]),).to_variant();
        let asked = bus.clone();
        request(&bus, "CreateSession", &token.clone(), about, move |results| {
            let found = entry(&results, "session_handle").and_then(|handle| handle.str().map(str::to_owned));
            let (Some(path), Ok(handle)) = (found.clone(), ObjectPath::try_from(found.unwrap_or_default())) else { return };
            {
                let mut session = session.borrow_mut();
                session.bus = Some(asked.clone());
                session.path = Some(path.clone());
            }
            if session.borrow().ended {
                return close(&asked, &path);
            }
            for (signal, down) in [("Activated", true), ("Deactivated", false)] {
                let (tell, ours) = (tell.clone(), path.clone());
                let subscription = asked.signal_subscribe(Some(NAME), Some(SHORTCUTS), Some(signal), Some(PATH), None, gio::DBusSignalFlags::NONE, move |_, _, _, _, _, about| {
                    let session = about.try_child_value(0).and_then(|session| session.str().map(str::to_owned));
                    let id = about.try_child_value(1).and_then(|id| id.str().map(str::to_owned));
                    if session.as_deref() == Some(ours.as_str()) && let Some(action) = id.as_deref().and_then(action) {
                        let _ = tell.unbounded_send(Heard::Action(action, down));
                    }
                });
                session.borrow_mut().signals.push(subscription);
            }
            let token = format!("purrlor{}", rand::random::<u32>());
            let options = HashMap::from([("handle_token".to_owned(), token.to_variant())]);
            let about = (handle, shortcuts, "", options).to_variant();
            let tell = tell.clone();
            request(&asked, "BindShortcuts", &token.clone(), about, move |results| {
                let bound = entry(&results, "shortcuts");
                let actions = bound.iter().flat_map(|bound| bound.iter()).filter_map(|one| action(one.child_value(0).str()?)).collect();
                let _ = tell.unbounded_send(Heard::Hears(actions));
            });
        });
    });
    Listening(held)
}

fn close(bus: &gio::DBusConnection, path: &str) {
    call(bus, path, "org.freedesktop.portal.Session", "Close", &().to_variant(), |_| {});
}

impl Drop for Listening {
    fn drop(&mut self) {
        let mut session = self.0.borrow_mut();
        session.ended = true;
        if let Some(bus) = session.bus.take() {
            std::mem::take(&mut session.signals).into_iter().for_each(|signal| bus.signal_unsubscribe(signal));
            if let Some(path) = session.path.take() {
                close(&bus, &path);
            }
        }
    }
}
