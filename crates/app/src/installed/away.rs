//! Whether anyone is at the computer, whichever window they use. The system only says how long ago the last key or
//! mouse was touched and whether the screen is locked, never what it was. Where it doesn't say, the page goes by
//! what is touched in it.
use std::time::Duration;

use crate::state::Desk;

/// Nobody is there after this long, and nobody was lately after that.
const GONE: (Duration, Duration) = (Duration::from_secs(60), Duration::from_secs(5 * 60));

/// How often to ask, and how often once nobody is there: they should be seen to be back soon.
pub const ASK: (Duration, Duration) = (Duration::from_secs(15), Duration::from_secs(10));

fn desk(still: Duration, locked: bool) -> Desk {
    Desk { here: !locked && still < GONE.0, lately: !locked && still < GONE.1 }
}

/// How long ago Windows counted to `then`, in milliseconds. It starts over every 49 days, and a program that types for
/// someone may say a moment that is still to come.
#[cfg(any(windows, test))]
fn since(now: u32, then: u32) -> Duration {
    let past = now.wrapping_sub(then);
    Duration::from_millis(if past > i32::MAX as u32 { 0 } else { past.into() })
}

pub async fn look() -> Option<Desk> {
    let locked = system::locked().await;
    match system::still().await {
        Some(still) => Some(desk(still, locked)),
        None if locked => Some(desk(Duration::ZERO, true)),
        None => None,
    }
}

#[cfg(target_os = "linux")]
mod system {
    use std::{cell::OnceCell, time::Duration};

    use futures_channel::oneshot;
    use gio::glib::{Variant, VariantTy};
    use x11rb::{connection::Connection, protocol::screensaver::ConnectionExt as _, rust_connection::RustConnection};

    async fn ask(name: &str, path: &str, interface: &str, method: &str, answer: &str) -> Option<Variant> {
        let (tell, told) = oneshot::channel();
        gio::bus_get(gio::BusType::Session, gio::Cancellable::NONE, move |bus| {
            let _ = tell.send(bus.ok());
        });
        let bus = told.await.ok()??;
        // Losing the session's bus must not end the app.
        bus.set_exit_on_close(false);
        let (tell, told) = oneshot::channel();
        bus.call(Some(name), path, interface, method, None, VariantTy::new(answer).ok(), gio::DBusCallFlags::NO_AUTO_START, 2000, gio::Cancellable::NONE, move |answer| {
            let _ = tell.send(answer.ok());
        });
        told.await.ok()?
    }

    /// GNOME says on X11 and on Wayland, and most others on Wayland tell. The X server only hears of everything where
    /// there is no Wayland.
    pub async fn still() -> Option<Duration> {
        let gnome = ask("org.gnome.Mutter.IdleMonitor", "/org/gnome/Mutter/IdleMonitor/Core", "org.gnome.Mutter.IdleMonitor", "GetIdletime", "(t)").await;
        if let Some((still,)) = gnome.and_then(|answer| answer.get::<(u64,)>()) {
            return Some(Duration::from_millis(still));
        }
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            return super::wayland::still();
        }
        thread_local! {
            static X: OnceCell<Option<(RustConnection, u32)>> = const { OnceCell::new() };
        }
        X.with(|x| {
            let (connection, root) = x.get_or_init(|| {
                let (connection, screen) = x11rb::connect(None).ok()?;
                let root = connection.setup().roots.get(screen)?.root;
                Some((connection, root))
            }).as_ref()?;
            let said = connection.screensaver_query_info(*root).ok()?.reply().ok()?;
            Some(Duration::from_millis(said.ms_since_user_input.into()))
        })
    }

    pub async fn locked() -> bool {
        for (name, path) in [("org.gnome.ScreenSaver", "/org/gnome/ScreenSaver"), ("org.freedesktop.ScreenSaver", "/org/freedesktop/ScreenSaver")] {
            if let Some((locked,)) = ask(name, path, name, "GetActive", "(b)").await.and_then(|answer| answer.get::<(bool,)>()) {
                return locked;
            }
        }
        false
    }
}

/// Wayland doesn't answer how long it has been. It tells when nobody has touched anything for as long as one asks,
/// and when someone does again (`ext-idle-notify-v1`).
#[cfg(target_os = "linux")]
mod wayland {
    use std::{sync::{Once, atomic::{AtomicU8, Ordering::Relaxed}}, thread, time::Duration};

    use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, globals::{GlobalListContents, registry_queue_init}, protocol::{wl_registry::WlRegistry, wl_seat::WlSeat}};
    use wayland_protocols::ext::idle_notify::v1::client::{ext_idle_notification_v1::{Event, ExtIdleNotificationV1}, ext_idle_notifier_v1::ExtIdleNotifierV1};

    /// Nothing was heard, or how many of the two times have passed.
    const UNKNOWN: u8 = u8::MAX;
    static PASSED: AtomicU8 = AtomicU8::new(UNKNOWN);
    static START: Once = Once::new();

    pub fn still() -> Option<Duration> {
        START.call_once(|| {
            let _ = thread::Builder::new().name("away".into()).spawn(|| {
                listen();
                PASSED.store(UNKNOWN, Relaxed);
            });
        });
        match PASSED.load(Relaxed) {
            0 => Some(Duration::ZERO),
            1 => Some(super::GONE.0),
            2 => Some(super::GONE.1),
            _ => None,
        }
    }

    struct Listening;

    fn listen() -> Option<()> {
        let connection = Connection::connect_to_env().ok()?;
        let (globals, mut queue) = registry_queue_init::<Listening>(&connection).ok()?;
        let handle = queue.handle();
        let seat: WlSeat = globals.bind(&handle, 1..=1, ()).ok()?;
        let notifier: ExtIdleNotifierV1 = globals.bind(&handle, 1..=2, ()).ok()?;
        for (at, long) in [(1_u8, super::GONE.0), (2, super::GONE.1)] {
            // The newer one goes by what is touched alone, also while a video keeps the screen on.
            if notifier.version() >= 2 { notifier.get_input_idle_notification(long.as_millis() as u32, &seat, &handle, at) } else { notifier.get_idle_notification(long.as_millis() as u32, &seat, &handle, at) };
        }
        queue.roundtrip(&mut Listening).ok()?;
        PASSED.store(0, Relaxed);
        loop {
            queue.blocking_dispatch(&mut Listening).ok()?;
        }
    }

    impl Dispatch<ExtIdleNotificationV1, u8> for Listening {
        fn event(_: &mut Self, _: &ExtIdleNotificationV1, event: Event, at: &u8, _: &Connection, _: &QueueHandle<Self>) {
            match event {
                Event::Idled => PASSED.store(*at, Relaxed),
                Event::Resumed => PASSED.store(0, Relaxed),
                _ => {}
            }
        }
    }

    impl Dispatch<WlRegistry, GlobalListContents> for Listening {
        fn event(_: &mut Self, _: &WlRegistry, _: <WlRegistry as Proxy>::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
    }

    impl Dispatch<WlSeat, ()> for Listening {
        fn event(_: &mut Self, _: &WlSeat, _: <WlSeat as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
    }

    impl Dispatch<ExtIdleNotifierV1, ()> for Listening {
        fn event(_: &mut Self, _: &ExtIdleNotifierV1, _: <ExtIdleNotifierV1 as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
    }
}

#[cfg(windows)]
mod system {
    use std::time::Duration;

    use windows_sys::Win32::{
        System::{StationsAndDesktops::{CloseDesktop, DESKTOP_SWITCHDESKTOP, OpenInputDesktop}, SystemInformation::GetTickCount},
        UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
    };

    pub async fn still() -> Option<Duration> {
        let mut last = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
        // SAFETY: it fills in the struct, whose size it is told.
        let (said, now) = unsafe { (GetLastInputInfo(&mut last), GetTickCount()) };
        (said != 0).then(|| super::since(now, last.dwTime))
    }

    /// The desktop with the lock screen isn't ours to open.
    pub async fn locked() -> bool {
        // SAFETY: what was opened is closed again.
        unsafe {
            let desktop = OpenInputDesktop(0, 0, DESKTOP_SWITCHDESKTOP);
            if desktop.is_null() {
                return true;
            }
            CloseDesktop(desktop);
        }
        false
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod system {
    use std::time::Duration;

    pub async fn still() -> Option<Duration> {
        None
    }

    pub async fn locked() -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What this computer says: `cargo test --features desktop what_it_says -- --ignored --nocapture`.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "depends on the computer"]
    fn what_it_says() {
        for _ in 0..3 {
            println!("{:?}", gio::glib::MainContext::default().block_on(look()));
            std::thread::sleep(Duration::from_secs(1));
        }
    }

    #[test]
    fn windows_counts_over_and_ahead() {
        assert_eq!(since(5000, 2000), Duration::from_secs(3));
        assert_eq!(since(1000, u32::MAX - 999), Duration::from_secs(2));
        assert_eq!(since(2000, 2016), Duration::ZERO);
    }

    #[test]
    fn a_locked_computer_has_nobody_at_it() {
        let after = |seconds: u64, locked| desk(Duration::from_secs(seconds), locked);
        assert_eq!(after(20, false), Desk { here: true, lately: true });
        assert_eq!(after(90, false), Desk { here: false, lately: true });
        assert_eq!(after(301, false), Desk { here: false, lately: false });
        assert_eq!(after(0, true), Desk { here: false, lately: false });
    }
}
