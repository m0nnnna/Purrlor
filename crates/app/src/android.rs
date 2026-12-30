//! The Android app: what differs there. Its Java (crates/deploy/android) and these screens talk through the page
//! (`web/android.js`), so nothing here needs JNI. Paths it gives the app come in environment variables, which
//! it sets before the library is loaded.
use std::{fs, path::PathBuf, sync::{Mutex, PoisonError}};

use dioxus::{mobile::{use_asset_handler, wry::http}, prelude::*};
use futures_channel::oneshot;
use purrlor_core::protocol::{Code, Failure, Id, Kind, Permission};
use serde_json::{Value, json};

use crate::{
    call::use_calls, golive::use_air, host, page::{self, use_page},
    phone::{News, Push, Share, place_of_link},
    state::{App, At, may, use_app}, ui::Dialog,
};

/// Puts an opened file where Android's own code can take it to Downloads. The answer is what to call the place.
pub fn save(name: &str, bytes: &[u8]) -> Option<PathBuf> {
    // A name from someone else says nothing about where.
    let name: String = name.chars().map(|letter| if letter.is_control() || "/\\:*?\"<>|".contains(letter) { '_' } else { letter }).collect();
    let name = Some(name.trim().trim_start_matches('.')).filter(|name| !name.is_empty()).unwrap_or("file").to_owned();
    let folder = cache().join("saving");
    fs::create_dir_all(&folder).ok()?;
    let path = folder.join(&name);
    fs::write(&path, bytes).ok()?;
    say(json!({ "do": "save", "path": path, "name": name }));
    Some(PathBuf::from("Downloads").join(name))
}

/// The server the app suggests: the one the app before this one used, or else the one it was built for.
pub fn server_before() -> String {
    std::env::var("PURRLOR_SERVER").unwrap_or_default()
}

/// What the list of devices calls this one.
pub fn app_name() -> String {
    format!("Android app on {}", std::env::var("PURRLOR_DEVICE").unwrap_or_else(|_| "a phone".into()))
}

fn cache() -> PathBuf {
    std::env::var_os("PURRLOR_CACHE").map_or_else(|| host::folder().join("cache"), PathBuf::from)
}

/// Asks the app to do something.
pub fn say(what: Value) {
    page::call("android", &[what]);
}

/// The fonts app.css names, which a browser fetches from the server. The page here is no server's.
const FONTS: [(&str, &[u8]); 6] = [
    ("chakra-petch-latin-400-normal.woff2", include_bytes!("../web/fonts/chakra-petch-latin-400-normal.woff2")),
    ("chakra-petch-latin-600-normal.woff2", include_bytes!("../web/fonts/chakra-petch-latin-600-normal.woff2")),
    ("chakra-petch-latin-ext-400-normal.woff2", include_bytes!("../web/fonts/chakra-petch-latin-ext-400-normal.woff2")),
    ("chakra-petch-latin-ext-600-normal.woff2", include_bytes!("../web/fonts/chakra-petch-latin-ext-600-normal.woff2")),
    ("michroma-latin-400-normal.woff2", include_bytes!("../web/fonts/michroma-latin-400-normal.woff2")),
    ("share-tech-mono-latin-400-normal.woff2", include_bytes!("../web/fonts/share-tech-mono-latin-400-normal.woff2")),
];

/// What the app has said that a screen is still to take.
#[derive(Clone, Copy)]
pub struct Phone {
    pub push: Signal<Push>,
    /// A place to go to, once there is a screen that can.
    pub open: Signal<Option<String>>,
    share: Signal<Option<Share>>,
    change: Signal<bool>,
}

pub fn use_phone() -> Phone {
    use_context()
}

impl Phone {
    /// Call once, in the outermost component.
    pub fn provide() {
        let phone = Self { push: use_signal(Push::default), open: use_signal(|| None), share: use_signal(|| None), change: use_signal(|| false) };
        use_context_provider(|| phone);
    }
}

// --- Signing in ------------------------------------------------------------------------------------------------

/// Waits for the browser to come back, while the sign-in screen is there.
static WAITING: Mutex<Option<oneshot::Sender<String>>> = Mutex::new(None);

fn waiting() -> std::sync::MutexGuard<'static, Option<oneshot::Sender<String>>> {
    WAITING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What is kept while the person is in the browser: Android may end the app meanwhile.
#[derive(serde::Serialize, serde::Deserialize)]
struct Begun {
    origin: String,
    verifier: String,
}

fn begun() -> PathBuf {
    host::folder().join("signing-in.json")
}

/// Signs in with the system's browser, as the desktop app does. The browser comes back through a link only an app
/// on this phone can take, with a code that only we can use.
pub async fn sign_in(server: &str) -> Result<(), Failure> {
    let (origin, verifier, challenge) = host::begin_sign_in(server).await?;
    let ours = |_| Failure::from(Code::ServerError);
    fs::write(begun(), serde_json::to_vec(&Begun { origin: origin.clone(), verifier }).map_err(|_| Failure::from(Code::ServerError))?).map_err(ours)?;
    let (tell, told) = oneshot::channel();
    *waiting() = Some(tell);
    host::leave_for(&format!("{origin}/connect?challenge={challenge}&app=android"));
    match told.await {
        Ok(code) if !code.is_empty() => finish(&code).await,
        _ => Err(Code::HomeOffline.into()),
    }
}

/// Gives up on the browser.
pub fn stop_waiting() {
    if let Some(tell) = waiting().take() {
        let _ = tell.send(String::new());
    }
}

async fn finish(code: &str) -> Result<(), Failure> {
    let Some(Begun { origin, verifier }) = fs::read(begun()).ok().and_then(|text| serde_json::from_slice(&text).ok()) else { return Err(Code::HomeOffline.into()) };
    host::redeem(origin, code, &verifier).await?;
    let _ = fs::remove_file(begun());
    Ok(())
}

// --- What the app says -----------------------------------------------------------------------------------------

/// Listens to the app, for as long as it runs.
#[component]
pub fn Screen(onin: EventHandler<()>) -> Element {
    let app = use_app();
    let calls = use_calls();
    let air = use_air();
    let mut phone = use_phone();
    use_asset_handler("fonts", |request, answer| {
        let name = request.uri().path().rsplit('/').next().unwrap_or_default();
        answer.respond(match FONTS.iter().find(|(known, _)| *known == name) {
            Some((_, bytes)) => response(200, "font/woff2", bytes.to_vec(), None),
            None => response(404, "text/plain", Vec::new(), None),
        });
    });
    use_asset_handler("shared", |request, answer| answer.respond(shared_file(&request)));

    use_page("android", "", move |news| {
        let news: News = serde_json::from_value(news).unwrap_or_default();
        if let Some(path) = news.open {
            phone.open.set(Some(path));
        }
        if let Some(link) = news.link {
            match place_of_link(&link, &host::origin()) {
                Some(path) => phone.open.set(Some(path)),
                // Without a server there is nothing to compare with: the browser it is.
                None => say(json!({ "do": "open", "url": link })),
            }
        }
        if let Some(code) = news.code {
            let took = waiting().take().is_some_and(|tell| tell.send(code.clone()).is_ok());
            // The app was ended while they were in the browser.
            if !took && begun().exists() {
                spawn(async move {
                    match finish(&code).await {
                        Ok(()) => onin.call(()),
                        Err(_) => app.say_bad("Signing in didn't work. Try again."),
                    }
                });
            }
        }
        match news.call.as_deref() {
            Some("mute") => calls.toggle_mic(),
            Some("leave") if air.is_live() => air.end(app),
            Some("leave") => calls.leave(),
            _ => {}
        }
        if let Some(push) = news.push {
            phone.push.set(push);
        }
        if let Some(share) = news.share.filter(|share| !share.is_empty()) {
            phone.share.set(Some(share));
        }
        if news.change {
            phone.change.set(true);
        }
        if let Some(said) = news.said {
            if news.bad { app.say_bad(said) } else { app.say(said) }
        }
    });

    // A call, and a stream from here, go on in the background for as long as the app shows that they do.
    let in_call = use_memo(move || calls.now.read().is_some());
    let on = use_memo(move || in_call() || air.on_air());
    let muted = use_memo(move || in_call() && !calls.mic());
    let camera = use_memo(move || air.on_air() || calls.now.read().as_ref().is_some_and(|call| call.live.camera));
    use_effect(move || say(json!({ "do": "call", "on": on(), "muted": muted(), "camera": camera() })));

    let signed_in = app.account().is_some() && (app.at)() != At::Connect;
    rsx! {
        if signed_in && phone.share.read().is_some() {
            ShareTo {}
        }
        if signed_in && (phone.change)() {
            ChangeServer {}
        }
    }
}

fn response(status: u16, kind: &str, body: Vec<u8>, range: Option<String>) -> http::Response<Vec<u8>> {
    let mut built = http::Response::builder().status(status).header("content-type", kind).header("content-length", body.len()).header("x-content-type-options", "nosniff");
    if let Some(range) = range {
        built = built.header("content-range", range);
    }
    built.body(body).unwrap_or_default()
}

/// How much of a shared file is handed to the page at once. A video needn't fit in memory twice.
const PIECE: u64 = 4 * 1024 * 1024;

/// `/shared/<id>?at=<byte>`: a piece of a file that was shared into the app.
fn shared_file(request: &http::Request<Vec<u8>>) -> http::Response<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let id = request.uri().path().rsplit('/').next().unwrap_or_default();
    let at: u64 = request.uri().query().and_then(|query| query.strip_prefix("at=")).and_then(|at| at.parse().ok()).unwrap_or(0);
    // Only the numbers the app gives them, so that no path leads elsewhere.
    let read = || {
        let mut file = fs::File::open(cache().join("shared").join(id)).ok().filter(|_| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit() || byte == b'-'))?;
        file.seek(SeekFrom::Start(at)).ok()?;
        let mut piece = Vec::new();
        file.take(PIECE).read_to_end(&mut piece).ok()?;
        Some(piece)
    };
    match read() {
        Some(piece) => response(200, "application/octet-stream", piece, None),
        None => response(404, "text/plain", Vec::new(), None),
    }
}

// --- Sharing into the app --------------------------------------------------------------------------------------

/// Where something that was shared can go.
#[derive(Clone, PartialEq)]
struct Target {
    at: At,
    name: String,
    /// The box's own id, and its text field's.
    form: String,
    field: String,
}

fn targets(app: App) -> Vec<Target> {
    let me = app.account().map(|account| account.id).unwrap_or(Id(Default::default()));
    let talk = |space: Id, channel: Id, name: String| Target { at: At::Space(space, Some(channel)), name, form: format!("compose-{channel}"), field: format!("write-{channel}") };
    let mut found = vec![Target { at: At::Feed(purrlor_core::protocol::Feed::Home), name: "A new post".into(), form: "post-new".into(), field: "post-new-text".into() }];
    let dms = app.look(|store| store.dms());
    found.extend(dms.into_iter().map(|(space, badge)| talk(space.id, badge.channel.id, crate::dms::title(&space, me))));
    for space in app.look(|store| store.spaces()) {
        let Some(place) = app.place(space.id) else { continue };
        for badge in app.channels(space.id) {
            if badge.channel.kind == Kind::Text && may(&place, Permission::MessageSend, Some(&badge.channel)) {
                found.push(talk(space.id, badge.channel.id, format!("#{} · {}", badge.channel.name, space.name)));
            }
        }
    }
    found
}

#[component]
fn ShareTo() -> Element {
    let app = use_app();
    let phone = use_phone();
    let mut share = phone.share;
    let Some(what) = share() else { return rsx! {} };
    let count = what.files.len();
    let pick = use_callback(move |target: Target| {
        let Some(what) = share.write().take() else { return };
        app.close();
        app.go(target.at);
        page::call("sharePut", &[json!({ "form": target.form, "field": target.field, "text": what.words(), "files": what.files })]);
    });
    rsx! {
        Dialog { title: "Share to", onclose: move |()| share.set(None),
            div { class: "body",
                if !what.words().is_empty() {
                    p { class: "quiet shared-words", {what.words()} }
                }
                if count > 0 {
                    p { class: "quiet", if count == 1 { "1 file" } else { "{count} files" } }
                }
                ul { class: "things",
                    for target in targets(app) {
                        li { key: "{target.form}",
                            button { class: "wide", r#type: "button", onclick: { let target = target.clone(); move |_| pick.call(target.clone()) }, "{target.name}" }
                        }
                    }
                }
            }
        }
    }
}

/// One server at a time: another one means signing out of this one.
#[component]
fn ChangeServer() -> Element {
    let app = use_app();
    let phone = use_phone();
    let mut change = phone.change;
    let unsent = app.now().and_then(|client| client.unsent().ok()).unwrap_or(0);
    let server = host::host_name();
    let leave = move |_| {
        change.set(false);
        dioxus::core::spawn_forever(async move {
            if host::sign_out(app.now()).await {
                crate::system::forget(false);
            }
        });
    };
    rsx! {
        Dialog { title: "Change server", onclose: move |()| change.set(false),
            div { class: "body",
                p { "You are signed in to " b { "{server}" } ". To use another server, sign out of this one first." }
                if unsent > 0 {
                    p { class: "wrong", role: "alert", "Not everything you did has been sent yet. If you sign out now, that is lost." }
                }
                button { class: "wide danger", r#type: "button", onclick: leave, "Sign out" }
            }
        }
    }
}
