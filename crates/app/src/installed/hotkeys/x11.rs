//! X11: XInput's raw events, which come whichever window has the focus and take nothing from it.
use std::{sync::Arc, thread::{self, JoinHandle}};

use x11rb::{
    connection::Connection,
    protocol::{Event, xinput::{self, ConnectionExt as _, XIEventMask}, xproto::{AtomEnum, ClientMessageEvent, ConnectionExt as _, CreateWindowAux, EventMask, WindowClass}},
    rust_connection::RustConnection,
};

use super::{Heard, Tell};
use crate::installed::keys::{Modifiers, Watcher, from_evdev};

pub struct Listening {
    connection: Arc<RustConnection>,
    /// A window of our own, only to be woken through.
    window: u32,
    thread: Option<JoinHandle<()>>,
}

pub fn listen(watcher: Watcher, tell: Tell) -> Option<Listening> {
    let (connection, screen) = x11rb::connect(None).ok()?;
    let root = connection.setup().roots.get(screen)?.root;
    connection.xinput_xi_query_version(2, 2).ok()?.reply().ok()?;
    let mask = XIEventMask::RAW_KEY_PRESS | XIEventMask::RAW_KEY_RELEASE | XIEventMask::RAW_BUTTON_PRESS | XIEventMask::RAW_BUTTON_RELEASE;
    let all_masters = xinput::DeviceId::from(xinput::Device::ALL_MASTER);
    connection.xinput_xi_select_events(root, &[xinput::EventMask { deviceid: all_masters, mask: vec![mask] }]).ok()?.check().ok()?;
    let window = connection.generate_id().ok()?;
    connection.create_window(0, window, root, 0, 0, 1, 1, 0, WindowClass::INPUT_ONLY, 0, &CreateWindowAux::new()).ok()?.check().ok()?;
    let connection = Arc::new(connection);
    let thread = thread::Builder::new().name("keys".into()).spawn({
        let connection = connection.clone();
        move || watch(&connection, watcher, &tell)
    });
    Some(Listening { connection, window, thread: Some(thread.ok()?) })
}

fn watch(connection: &RustConnection, mut watcher: Watcher, tell: &Tell) {
    let mut modifiers = Modifiers::default();
    loop {
        let (code, down) = match connection.wait_for_event() {
            // Keys are numbered 8 above Linux's own.
            Ok(Event::XinputRawKeyPress(event)) => (event.detail.checked_sub(8).and_then(from_evdev), true),
            Ok(Event::XinputRawKeyRelease(event)) => (event.detail.checked_sub(8).and_then(from_evdev), false),
            Ok(Event::XinputRawButtonPress(event)) => (button(event.detail), true),
            Ok(Event::XinputRawButtonRelease(event)) => (button(event.detail), false),
            Ok(Event::ClientMessage(_)) | Err(_) => return,
            Ok(_) => continue,
        };
        let Some(code) = code else { continue };
        let mods = modifiers.hear(code, down);
        for (action, down) in watcher.hear(code, mods, down) {
            if tell.unbounded_send(Heard::Action(action, down)).is_err() {
                return;
            }
        }
    }
}

/// X11 counts the wheel as buttons 4 to 7, so the side buttons are 8 and 9.
fn button(number: u32) -> Option<&'static str> {
    match number {
        8 => Some("Mouse4"),
        9 => Some("Mouse5"),
        _ => None,
    }
}

impl Drop for Listening {
    fn drop(&mut self) {
        let wake = ClientMessageEvent::new(32, self.window, AtomEnum::STRING, [0_u32; 5]);
        // With no mask it goes to whoever made the window: us.
        let sent = self.connection.send_event(false, self.window, EventMask::NO_EVENT, wake).is_ok() && self.connection.flush().is_ok();
        if let Some(thread) = self.thread.take().filter(|_| sent) {
            let _ = thread.join();
        }
    }
}
