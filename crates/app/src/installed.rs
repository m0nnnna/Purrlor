//! What the desktop app is as a program of this computer: one copy, its window, the tray, starting at sign-in,
//! keys that work everywhere (`hotkeys`), and updates. `settings.json` beside the data holds what was chosen.
mod autostart;
mod away;
mod menu;
mod settings;
mod single;
mod tray;
mod update;

use std::{path::PathBuf, sync::{Mutex, PoisonError}, time::Duration};

use data_encoding::BASE64;
use dioxus::{
    desktop::{LogicalPosition, LogicalSize, WindowBuilder, WindowCloseBehaviour, WindowEvent, tao::{event::Event, window::Fullscreen}, use_window, use_wry_event_handler},
    document::eval,
    prelude::*,
};
use futures_channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use futures_util::StreamExt;
use purrlor_core::{protocol::Notice, sleep};

use self::{settings::{Bounds, Settings as Saved, zoomed}, single::Message, tray::{Choice, Heard, Shown}, update::{Kind, STATUS, Status}};
use crate::{desktop, host, state::{At, use_app}, ui::Switch};

/// What something outside the screens asks of them.
enum Command {
    Asked(Message),
    Tray(Heard),
    /// The picture at this address is to go with the downloads.
    Picture(String),
}

static COMMANDS: Mutex<Option<UnboundedSender<Command>>> = Mutex::new(None);
/// Waiting until the screens are there.
static WAITING: Mutex<Option<UnboundedReceiver<Command>>> = Mutex::new(None);
static ONLY: Mutex<Option<single::Only>> = Mutex::new(None);
/// Started with `--tray`: hidden until asked for.
static HIDDEN: Mutex<bool> = Mutex::new(false);

fn lock<T>(what: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether anyone shows the tray.
static TRAY_THERE: GlobalSignal<bool> = Signal::global(|| false);

/// What the screens ask for goes the same way as what the tray does.
fn choose(choice: Choice) {
    command(Command::Tray(Heard::Chose(choice)));
}

fn command(command: Command) {
    if let Some(to) = lock(&COMMANDS).as_ref() {
        let _ = to.unbounded_send(command);
    }
}

fn settings_file() -> PathBuf {
    host::folder().join("settings.json")
}

fn read_settings() -> Saved {
    let ours = settings_file();
    let mut places = vec![ours.as_path()];
    // The app before this one kept its own elsewhere on Linux. On Windows it is the same file.
    let before = std::env::var_os("PURRLOR_DATA").is_none().then(|| std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))).flatten();
    let before = before.map(|config| config.join("Purrlor").join("settings.json"));
    if let Some(before) = before.as_deref().filter(|_| !cfg!(windows)) {
        places.push(before);
    }
    Saved::read(&places)
}

/// What the file holds. Change it with `change`.
static SETTINGS: GlobalSignal<Saved> = Signal::global(read_settings);

fn change(with: impl FnOnce(&mut Saved)) {
    let mut settings = SETTINGS.write();
    with(&mut settings);
    settings.save(&settings_file());
}

/// The server the app before this one used, to start the sign-in with.
pub fn server_before() -> String {
    read_settings().server.map(|server| server.trim_start_matches("https://").trim_end_matches('/').to_owned()).unwrap_or_default()
}

/// Call before there is a window. `None` if this copy is not to run: another does, and has been told what was
/// asked for.
pub fn start() -> Option<()> {
    // What the system's media controls call it.
    #[cfg(target_os = "linux")]
    gio::glib::set_application_name("Purrlor");
    let args: Vec<String> = std::env::args().skip(1).collect();
    let tray = args.iter().any(|arg| arg == "--tray");
    let quit = args.iter().any(|arg| arg == "--quit");
    let link = args.iter().find(|arg| !arg.starts_with('-')).cloned();
    let folder = host::folder();
    let _ = std::fs::create_dir_all(&folder);
    #[cfg(unix)]
    let _ = std::fs::set_permissions(&folder, std::os::unix::fs::PermissionsExt::from_mode(0o700));
    #[cfg(windows)]
    if dioxus::desktop::wry::webview_version().is_err() {
        no_web_view();
        return None;
    }
    let (to, from) = unbounded();
    *lock(&COMMANDS) = Some(to);
    *lock(&WAITING) = Some(from);
    match single::claim(&folder, |message| command(Command::Asked(message))) {
        Ok(Some(only)) => *lock(&ONLY) = Some(only),
        Ok(None) => {
            let message = match link {
                _ if quit => Some(Message::Quit),
                Some(link) => Some(Message::Open(link)),
                None => (!tray).then_some(Message::Show),
            };
            #[cfg(windows)]
            // SAFETY: lets the running copy bring its window to the front, as the one just started may.
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(windows_sys::Win32::UI::WindowsAndMessaging::ASFW_ANY);
            }
            if let Some(message) = message && !single::tell(&folder, &message) {
                eprintln!("Purrlor runs already, and doesn't answer.");
            }
            return None;
        }
        // Better two copies than none.
        Err(error) => eprintln!("can't tell whether Purrlor runs already: {error}"),
    }
    if quit {
        return None;
    }
    if let Some(link) = link {
        command(Command::Asked(Message::Open(link)));
    }
    *lock(&HIDDEN) = tray;
    Some(())
}

/// Windows 10 doesn't always have what the window is drawn with. The installer fetches it; a copy put here
/// some other way can only say so.
#[cfg(windows)]
fn no_web_view() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let text = wide("Purrlor needs the Microsoft Edge WebView2 Runtime, which isn't on this computer.\n\nInstall it from https://developer.microsoft.com/microsoft-edge/webview2/ and start Purrlor again.");
    // SAFETY: both are texts that end in a zero and live through the call.
    unsafe {
        MessageBoxW(std::ptr::null_mut(), text.as_ptr(), wide("Purrlor").as_ptr(), MB_OK | MB_ICONERROR);
    }
}

/// The window as it was left.
pub fn window(window: WindowBuilder) -> WindowBuilder {
    let settings = read_settings();
    // Always made hidden, and shown once the screens are there (`Desktop`). Dioxus draws a window that started
    // out visible only on the page's next frame, and a page in a hidden window has none: closed to the tray,
    // everything in here would stop, being asked to show itself included.
    let mut window = window.with_visible(false).with_maximized(settings.maximized);
    if let Some(Bounds { x, y, width, height }) = settings.bounds {
        window = window.with_inner_size(LogicalSize::new(width, height)).with_position(LogicalPosition::new(x, y));
    }
    window
}

/// How the close button starts out, before the screens are there to say.
pub fn close_behaviour() -> WindowCloseBehaviour {
    if read_settings().close_to_tray { WindowCloseBehaviour::WindowHides } else { WindowCloseBehaviour::WindowCloses }
}

/// Where the web view keeps what is its own.
pub fn web_folder() -> PathBuf {
    host::folder().join("web")
}

/// Whether enough of a window's top lies on a screen to take hold of. Screens are their place and size.
fn on_screen(window: Bounds, screens: &[Bounds]) -> bool {
    screens.iter().any(|screen| {
        let across = (window.x + window.width).min(screen.x + screen.width) - window.x.max(screen.x);
        across >= 100.0 && window.y >= screen.y - 10.0 && window.y <= screen.y + screen.height - 40.0
    })
}

/// Before the process ends.
fn leaving() {
    #[cfg(target_os = "linux")]
    crate::call_linux::goodbye();
    // A downloaded update installs on the way out where that is quiet.
    if Kind::of_this_copy().is_some_and(Kind::quiet) && matches!(*STATUS.peek(), Status::Ready { .. }) {
        update::install(false, false);
    }
}

fn notice(title: String, body: &str) {
    desktop::show(&Notice { title, body: body.to_owned(), url: String::new(), tag: "desktop".into(), message: None, quiet: false });
}

const MEND: &str = r#"
const narrow = matchMedia('(max-width: 1000px)');
let cramped = narrow.matches;
const mend = () => requestAnimationFrame(() => {
  for (const field of document.querySelectorAll('textarea[style*=height]')) {
    field.style.height = 'auto';
    field.style.height = `${field.scrollHeight}px`;
  }
  if (cramped && !narrow.matches) dioxus.send(true);
  cramped = false;
});
addEventListener('resize', mend);
addEventListener('focus', mend);
await dioxus.recv();
"#;

/// Keeps all of the above going. Put it in the outermost component, where calls are known.
#[component]
pub fn Desktop() -> Element {
    let app = use_app();
    let window = use_window();
    // Moved or resized since it was last written down.
    let mut moved = use_hook(|| CopyValue::new(false));

    let remember = use_callback({
        let window = window.clone();
        move |()| {
            let window = &window.window;
            if !window.is_visible() || window.is_minimized() {
                return;
            }
            let (maximized, scale) = (window.is_maximized(), window.scale_factor());
            let Ok(at) = window.outer_position() else { return };
            let (at, size) = (at.to_logical::<f64>(scale), window.inner_size().to_logical::<f64>(scale));
            change(|settings| {
                settings.maximized = maximized;
                // Maximized, the size it goes back to stays.
                if !maximized {
                    settings.bounds = Some(Bounds { x: at.x, y: at.y, width: size.width, height: size.height });
                }
            });
            moved.set(false);
        }
    });
    let show = use_callback(move |()| {
        *lock(&HIDDEN) = false;
        desktop::come_forward();
    });
    let quit = use_callback({
        let window = window.clone();
        move |()| {
            remember(());
            leaving();
            window.set_close_behavior(WindowCloseBehaviour::WindowCloses);
            window.close();
        }
    });
    let restart = use_callback(move |()| {
        if update::install(true, false) {
            quit(());
        } else {
            notice("Couldn’t update Purrlor".into(), "The downloaded update didn’t check out. Purrlor will try again later.");
        }
    });
    let start_on_login = use_callback(move |on: bool| {
        change(|settings| settings.start_on_login = on);
        if let Err(error) = autostart::set(on) {
            app.say_bad("Starting at sign-in couldn't be changed.");
            eprintln!("start at sign-in: {error}");
        }
    });
    use_hook({
        let window = window.clone();
        move || {
            if !*lock(&HIDDEN) {
                window.window.set_visible(true);
                window.window.set_focus();
            }
            menu::attach(&window, |address| command(Command::Picture(address)));
            tray::start(|heard| command(Command::Tray(heard)));
            spawn(crate::hotkeys::find_reach());
            // The screen it was on may be gone.
            let screens: Vec<Bounds> = window.window.available_monitors().map(|screen| {
                let (at, size) = (screen.position().to_logical::<f64>(screen.scale_factor()), screen.size().to_logical::<f64>(screen.scale_factor()));
                Bounds { x: at.x, y: at.y, width: size.width, height: size.height }
            }).collect();
            if let Some(bounds) = SETTINGS.peek().bounds && !screens.is_empty() && !on_screen(bounds, &screens) {
                let first = screens[0];
                window.window.set_outer_position(LogicalPosition::new(first.x + 40.0, first.y + 40.0));
            }
            // It points at wherever this copy is installed now.
            if SETTINGS.peek().start_on_login && Kind::of_this_copy().is_some() {
                let _ = autostart::set(true);
            }
        }
    });

    use_future(move || async move {
        desktop::start().await;
        let Some(mut commands) = lock(&WAITING).take() else { return };
        while let Some(command) = commands.next().await {
            match command {
                Command::Asked(Message::Show) | Command::Tray(Heard::Chose(Choice::Open)) => show(()),
                Command::Asked(Message::Quit) | Command::Tray(Heard::Chose(Choice::Quit)) => quit(()),
                Command::Asked(Message::Open(link)) => {
                    show(());
                    // Our own server's addresses and paths of the app. Anything else only brings it forward.
                    let origin = host::origin();
                    let path = link.strip_prefix(&origin).filter(|_| !origin.is_empty()).unwrap_or(&link);
                    let at = At::read(path);
                    if path.starts_with('/') && at != At::Home {
                        app.close();
                        app.go(at);
                    }
                }
                Command::Tray(Heard::Chose(Choice::Restart)) => restart(()),
                Command::Tray(Heard::Chose(Choice::Check)) => {
                    spawn(update::check());
                }
                Command::Tray(Heard::Chose(Choice::StartOnLogin)) => {
                    let on = !SETTINGS.peek().start_on_login;
                    start_on_login(on);
                }
                Command::Picture(address) => {
                    spawn(async move {
                        match picture(&address).await {
                            Some(path) => app.say(format!("Saved as {}", path.display())),
                            None => app.say_bad("The picture couldn't be saved."),
                        }
                    });
                }
                Command::Tray(Heard::There(there)) => *TRAY_THERE.write() = there,
            }
        }
    });

    // Windows says what was chosen through Dioxus.
    #[cfg(windows)]
    dioxus::desktop::use_tray_menu_event_handler(|event| {
        let chosen = [Choice::Open, Choice::Restart, Choice::StartOnLogin, Choice::Check, Choice::Quit].into_iter().find(|choice| event.id().0 == format!("{choice:?}"));
        if let Some(choice) = chosen {
            command(Command::Tray(Heard::Chose(choice)));
        }
    });

    use_wry_event_handler(move |event, _| {
        let Event::WindowEvent { event, .. } = event else { return };
        match event {
            WindowEvent::Moved(_) | WindowEvent::Resized(_) => moved.set(true),
            // This comes before the window is closed or hidden.
            WindowEvent::CloseRequested => {
                remember(());
                if !SETTINGS.peek().close_to_tray {
                    leaving();
                } else if !SETTINGS.peek().tray_hint_shown {
                    change(|settings| settings.tray_hint_shown = true);
                    notice("Purrlor is still running".into(), match (*TRAY_THERE.peek(), cfg!(windows)) {
                        (true, true) => "It stays in the tray so you keep getting notifications. Right-click the tray icon to quit.",
                        (true, false) => "It stays in the top bar so you keep getting notifications. Open its menu there to quit.",
                        (false, _) => "It stays running so you keep getting notifications. Open Purrlor again to bring it back; to quit, press Ctrl+Q in it.",
                    });
                }
            }
            _ => {}
        }
    });
    use_future(move || async move {
        loop {
            sleep(Duration::from_secs(1)).await;
            if *moved.peek() {
                remember(());
            }
        }
    });
    // Only when this one setting changes: quitting sets the behaviour too, and writes the window's place down.
    let to_tray = use_memo(|| SETTINGS.read().close_to_tray);
    use_effect({
        let window = window.clone();
        move || window.set_close_behavior(if to_tray() { WindowCloseBehaviour::WindowHides } else { WindowCloseBehaviour::WindowCloses })
    });

    let unread = use_memo(move || app.waiting());
    use_effect(move || {
        // The server's name is known once signed in.
        app.changed();
        let shown = Shown { server: host::host_name(), unread: unread(), start_on_login: SETTINGS.read().start_on_login, update: STATUS.read().clone() };
        tray::update(&shown);
    });
    use_effect({
        let window = window.clone();
        move || badge(&window.window, unread())
    });

    // An update that was downloaded before, and then every few hours.
    let mut told = use_hook(|| CopyValue::new(false));
    use_effect(move || {
        if let Status::Ready { version } = &*STATUS.read() && !*told.peek() {
            told.set(true);
            let body = if Kind::of_this_copy().is_some_and(Kind::quiet) { "Restart Purrlor to update, or it updates next time you quit it." } else { "Restart Purrlor to update; it asks for your password to install it." };
            notice(format!("Purrlor {version} is ready"), body);
        }
    });
    use_future(move || async move {
        if let Some(version) = update::load_downloaded() {
            // Signing in with an update waiting: install it before anyone uses Purrlor.
            let at_sign_in = *lock(&HIDDEN) && Kind::of_this_copy().is_some_and(Kind::quiet) && !update::tried(&version);
            *STATUS.write() = Status::Ready { version };
            if at_sign_in && update::install(true, true) {
                return quit(());
            }
        }
        // A build from source checks only when asked.
        if cfg!(debug_assertions) && !cfg!(feature = "test-updates") {
            return;
        }
        let mut wait = update::first_check();
        loop {
            sleep(wait).await;
            wait = Duration::from_secs(6 * 60 * 60);
            if SETTINGS.peek().auto_update {
                update::check().await;
            }
        }
    });

    // Started in the tray, the page was laid out in a window without a size: fields that grow with their text
    // measured themselves in it, and there seemed to be no room for the list of members.
    let mut members = app.members;
    use_future(move || async move {
        let mut page = eval(MEND);
        while page.recv::<bool>().await.is_ok() {
            members.set(app.note("members").is_none());
        }
    });

    let zoom = use_memo(|| SETTINGS.read().zoom);
    use_effect({
        let window = window.clone();
        move || {
            let _ = window.webview.zoom(zoom());
        }
    });
    use_future({
        let window = window.clone();
        move || {
            let window = window.clone();
            async move {
                let mut page = eval(KEYS);
                while let Ok(key) = page.recv::<String>().await {
                    match key.as_str() {
                        "+" => resize(1),
                        "-" => resize(-1),
                        "0" => resize(0),
                        _ => window.window.set_fullscreen(if window.window.fullscreen().is_some() { None } else { Some(Fullscreen::Borderless(None)) }),
                    }
                }
            }
        }
    });

    let mut desk = app.desk;
    use_future(move || async move {
        loop {
            let now = away::look().await;
            if *desk.peek() != now {
                desk.set(now);
            }
            sleep(if now.is_some_and(|now| !now.here) { away::ASK.1 } else { away::ASK.0 }).await;
        }
    });

    // Ctrl+Q quits, as it did, on Linux.
    use_future(move || async move {
        if !cfg!(target_os = "linux") {
            return;
        }
        let mut page = eval("addEventListener('keydown', (event) => { if (event.ctrlKey && !event.altKey && !event.shiftKey && event.code === 'KeyQ') { event.preventDefault(); dioxus.send(true); } }, true); await dioxus.recv();");
        while page.recv::<bool>().await.is_ok() {
            quit(());
        }
    });

    rsx! {}
}

/// The picture itself, where the page shows the server's small copy of it.
fn whole(address: &str) -> String {
    address.replace("&size=thumb", "")
}

/// Puts a picture with the downloads. Those of DMs are only in the page.
async fn picture(address: &str) -> Option<PathBuf> {
    let (kind, whole) = if address.starts_with("http") {
        host::fetch(&whole(address)).await?
    } else {
        let mut page = eval("const blob = await (await fetch(await dioxus.recv())).blob(); const reader = new FileReader(); reader.onload = () => dioxus.send([blob.type, reader.result.split(',')[1] ?? '']); reader.readAsDataURL(blob); await dioxus.recv();");
        page.send(address).ok()?;
        let (kind, whole) = page.recv::<(String, String)>().await.ok()?;
        (kind, BASE64.decode(whole.as_bytes()).ok()?)
    };
    let end = match kind.split(';').next()? {
        "image/jpeg" => "jpg",
        "image/svg+xml" => "svg",
        kind => kind.strip_prefix("image/").filter(|end| end.bytes().all(|letter| letter.is_ascii_alphanumeric()))?,
    };
    host::into_downloads(&format!("Purrlor picture.{end}"), &whole)
}

/// How large everything is drawn, with Ctrl and +, − and 0 or the wheel, and the whole screen with F11.
const KEYS: &str = r"
let last = 0;
addEventListener('keydown', (event) => {
  const held = (event.ctrlKey || event.metaKey) && !event.altKey;
  const key = event.key === 'F11' ? 'F11' : held && { '+': '+', '=': '+', '-': '-', 0: '0' }[event.key];
  if (!key || event.defaultPrevented) return;
  event.preventDefault();
  dioxus.send(key);
});
addEventListener('wheel', (event) => {
  if (!event.ctrlKey || event.defaultPrevented) return;
  event.preventDefault();
  if (!event.deltaY || event.timeStamp - last < 60) return;
  last = event.timeStamp;
  dioxus.send(event.deltaY < 0 ? '+' : '-');
}, { passive: false });
await dioxus.recv();
";

fn resize(by: i32) {
    let now = SETTINGS.peek().zoom;
    if zoomed(now, by) != now {
        change(|settings| settings.zoom = zoomed(now, by));
    }
}

/// The count on the app's button in the taskbar (Windows) or the dock (Ubuntu and others).
fn badge(window: &dioxus::desktop::tao::window::Window, unread: i64) {
    #[cfg(windows)]
    {
        use dioxus::desktop::tao::{platform::windows::WindowExtWindows, window::Icon};
        let icon = (unread > 0).then(|| tray::count_badge(unread)).and_then(|(size, pixels)| Icon::from_rgba(pixels, size, size).ok());
        window.set_overlay_icon(icon.as_ref());
    }
    #[cfg(target_os = "linux")]
    {
        let _ = window;
        desktop::launcher_count(unread);
    }
}

/// Settings → Desktop.
#[component]
pub fn Settings() -> Element {
    let settings = SETTINGS.read().clone();
    let status = STATUS.read().clone();
    let automatic = Kind::of_this_copy().is_some();
    let ready = matches!(status, Status::Ready { .. });
    let page = match &status {
        Status::Failed { page: Some(page), .. } => Some(page.clone()),
        _ => None,
    };
    let start = if cfg!(windows) { "Start Purrlor with Windows (in the tray)" } else { "Start Purrlor when you log in (in the tray)" };
    rsx! {
        Switch { label: start, on: settings.start_on_login, onchange: move |_| choose(Choice::StartOnLogin) }
        Switch { label: "Closing the window keeps Purrlor running in the tray", hint: "So you keep getting notifications and stay in voice. Off, the close button quits Purrlor.", on: settings.close_to_tray, onchange: move |on| change(|settings| settings.close_to_tray = on) }
        if !TRAY_THERE() {
            p { class: "quiet", "This desktop shows no tray icon. A closed Purrlor comes back when you open it again, and Quit below ends it." }
        }
        div { class: "row zoom", role: "group", "aria-label": "Size of everything",
            span { "Size of everything" }
            button { r#type: "button", "aria-label": "Smaller", title: "Ctrl and −", onclick: move |_| resize(-1), "−" }
            output { "{(settings.zoom * 100.0).round()} %" }
            button { r#type: "button", "aria-label": "Larger", title: "Ctrl and +", onclick: move |_| resize(1), "+" }
            if settings.zoom != 1.0 {
                button { class: "link", r#type: "button", title: "Ctrl and 0", onclick: move |_| resize(0), "As it was" }
            }
        }
        h3 { "Updates" }
        if automatic {
            Switch { label: "Download updates automatically", on: settings.auto_update, onchange: move |on| change(|settings| settings.auto_update = on) }
        }
        p { class: "quiet", role: "status", {status.words()} }
        if let Some(page) = page {
            button { class: "link", r#type: "button", onclick: move |_| host::leave_for(&page), "Release page" }
        }
        if ready {
            button { class: "main", r#type: "button", onclick: move |_| choose(Choice::Restart), "Restart to update" }
        } else {
            button { class: "wide", r#type: "button", disabled: status.busy(), onclick: move |_| async move { update::check().await }, "Check for updates" }
        }
        h3 { "Server" }
        p { "Signed in to " b { {host::host_name()} } "." }
        p { class: "quiet", "To use another server, sign out below and give its address when asked." }
        h3 { "Purrlor" }
        button { class: "wide", r#type: "button", onclick: move |_| choose(Choice::Quit), "Quit Purrlor" }
    }
}

/// Shows over the screens while an update waits.
#[component]
pub fn UpdatePill() -> Element {
    let Status::Ready { version } = STATUS.read().clone() else { return rsx! {} };
    rsx! {
        p { class: "offline update", role: "status",
            button { class: "link", r#type: "button", onclick: move |_| choose(Choice::Restart), "Restart to update to {version}" }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_saved_as_it_is_and_not_its_small_copy() {
        assert_eq!(whole("https://purr.example/media/a/b?until=5&sig=c&size=thumb"), "https://purr.example/media/a/b?until=5&sig=c");
        assert_eq!(whole("https://purr.example/media/a/b?until=5&sig=c"), "https://purr.example/media/a/b?until=5&sig=c");
    }

    #[test]
    fn a_window_off_every_screen_is_found() {
        let screen = Bounds { x: 0.0, y: 0.0, width: 1920.0, height: 1080.0 };
        let at = |x, y| Bounds { x, y, width: 900.0, height: 600.0 };
        assert!(on_screen(at(100.0, 100.0), &[screen]));
        assert!(on_screen(at(-700.0, 0.0), &[screen]), "enough of it shows");
        assert!(!on_screen(at(-880.0, 0.0), &[screen]));
        assert!(!on_screen(at(2000.0, 100.0), &[screen]));
        assert!(!on_screen(at(100.0, -200.0), &[screen]), "its top is out of reach");
        assert!(on_screen(at(2000.0, 100.0), &[screen, Bounds { x: 1920.0, ..screen }]));
    }
}
