//! What a browser and a desktop do differently: where the app's copy is kept, how requests are signed in, and
//! what time it is here.
use purrlor_core::{Store, protocol::{Code, Failure, decode, encode}};
use serde_json::Value;

pub use here::*;

/// Reads what JSON says. By way of CBOR, which all of these are read from anyway: a browser would otherwise download
/// the code for each of them twice.
pub fn from_json<T: serde::de::DeserializeOwned>(value: &Value) -> Result<T, String> {
    decode(&encode(value))
}

/// What came of a request. No connection counts as the server being offline.
fn answered(status: u16, body: Value) -> Result<Value, Failure> {
    match status {
        200..=299 => Ok(body),
        0 => Err(Code::HomeOffline.into()),
        _ => Err(from_json(&body).unwrap_or(Code::ServerError.into())),
    }
}

/// A saved copy larger than this keeps only the newest messages.
const LARGE: usize = 16 * 1024 * 1024;
/// How much of what links show it keeps then, for each channel.
const SHOWN: i64 = 1024 * 1024;

fn restore(copy: &[u8]) -> Store {
    let mut store = Store::restore(copy).expect("a database in memory can be made");
    if copy.len() > LARGE {
        let _ = store.trim(200, SHOWN);
    }
    store
}

#[cfg(target_family = "wasm")]
mod here {
    use std::{cell::{Cell, RefCell}, rc::Rc, time::Duration};

    use data_encoding::BASE64;
    use futures_util::future::{Either, select};
    use purrlor_core::{Client, Options, Store, now, protocol::{Code, Failure}, sleep};
    use serde_json::{Value, json};
    use wasm_bindgen::prelude::*;

    use crate::page;

    /// The size of the pieces the copy is saved in.
    const PIECE: usize = 32 * 1024;

    #[wasm_bindgen]
    extern "C" {
        #[wasm_bindgen(js_namespace = purrlor, js_name = call)]
        async fn fetch(method: &str, path: &str, body: &str) -> JsValue;
        #[wasm_bindgen(js_namespace = purrlor)]
        async fn passkey(kind: &str, options: &str) -> JsValue;
        #[wasm_bindgen(js_namespace = purrlor)]
        fn passkeys() -> bool;
        #[wasm_bindgen(js_namespace = purrlor, js_name = oldSession)]
        fn old_session() -> String;
        #[wasm_bindgen(js_namespace = purrlor, js_name = oldTaken)]
        fn old_taken();
        #[wasm_bindgen(js_namespace = purrlor, js_name = isOld)]
        fn is_old() -> bool;
        #[wasm_bindgen(js_namespace = purrlor, js_name = oldChoices)]
        fn old_choices() -> String;
        #[wasm_bindgen(js_namespace = purrlor)]
        async fn load() -> js_sys::Uint8Array;
        #[wasm_bindgen(js_namespace = purrlor, catch)]
        async fn save(size: u32, numbers: Vec<u32>, pieces: js_sys::Array, count: u32) -> Result<JsValue, JsValue>;
        #[wasm_bindgen(js_namespace = purrlor)]
        async fn forget();
        #[wasm_bindgen(js_namespace = purrlor)]
        async fn pack(parts: &js_sys::Array, name: &str, url: &str, key: &[u8]) -> JsValue;
        #[wasm_bindgen(js_namespace = purrlor)]
        fn packed(parts: &js_sys::Array, name: &str, text: &str);
        #[wasm_bindgen(thread_local_v2, js_namespace = navigator, js_name = language)]
        static LANGUAGE: JsValue;
    }

    thread_local! {
        /// Whether this is the tab that writes the saved copy.
        static MINE: Cell<bool> = const { Cell::new(false) };
        /// What is saved, to find what has changed.
        static SAVED: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    }

    pub const WEB: bool = true;

    /// The app's own copy as it was left, and whether someone may be signed in.
    pub async fn open() -> (Store, bool) {
        let (mine, first) = futures_channel::oneshot::channel();
        wasm_bindgen_futures::spawn_local(claim(mine));
        let mine = first.await.unwrap_or_default();
        let copy = load().await.to_vec();
        let mut store = super::restore(&copy);
        MINE.set(mine);
        if mine {
            SAVED.set(copy);
        } else {
            // The other tab sends those.
            let _ = store.drop_outbox();
        }
        // Whether the cookie is still good only the server knows. With a copy that can wait.
        let known = matches!(store.account(), Ok(Some(_)));
        let out = !known && matches!(request("GET", "auth/me", None).await, Err(failure) if failure.code == Code::SignedOut);
        (store, !out)
    }

    /// Whether another tab has this browser's saved copy, and the groups of the DMs with it.
    pub fn is_second() -> bool {
        !MINE.get()
    }

    /// After signing in: the store in use goes on, since only this tab may have it.
    pub async fn open_again(client: Option<Rc<Client>>) -> (Store, bool) {
        let copy = client.and_then(|client| client.store(|store| store.copy()).ok()).unwrap_or_default();
        let mut store = super::restore(&copy);
        bring_choices(&mut store).await;
        (store, true)
    }

    /// What someone chose in the old app in this browser comes along once, where nothing is chosen here yet.
    async fn bring_choices(store: &mut Store) {
        if !matches!(store.note("old choices"), Ok(None)) {
            return;
        }
        let Ok(old) = serde_json::from_str::<OldChoices>(&old_choices()) else { return };
        let mut notes = old.notes;
        // Rooms and categories have other names here, which the server knows.
        let things: Vec<String> = old.nsfw.iter().cloned().chain(old.folded.iter().flat_map(|(space, inside)| std::iter::once(space.clone()).chain(inside.iter().map(move |one| format!("{space} category {one}"))))).take(MOST_BROUGHT).collect();
        if !things.is_empty() && let Ok(answer) = request("POST", "auth/brought", Some(json!({ "things": things }))).await {
            let mut ids = answer.as_array().into_iter().flatten().filter_map(Value::as_str);
            notes.extend(ids.by_ref().take(old.nsfw.len()).map(|channel| (format!("nsfw {channel}"), "yes".to_owned())));
            for (_, inside) in old.folded {
                let Some(space) = ids.next() else { break };
                notes.push((format!("folded {space}"), ids.by_ref().take(inside.len()).collect::<Vec<_>>().join(" ")));
            }
        }
        for (name, text) in notes {
            if matches!(store.note(&name), Ok(None)) {
                let _ = store.set_note(&name, &text);
            }
        }
        let _ = store.set_note("old choices", "taken");
    }

    /// As many rooms and categories come along.
    const MOST_BROUGHT: usize = 500;

    #[derive(serde::Deserialize)]
    struct OldChoices {
        notes: Vec<(String, String)>,
        nsfw: Vec<String>,
        folded: Vec<(String, Vec<String>)>,
    }

    async fn claim(first: futures_channel::oneshot::Sender<bool>) {
        let mut claim = page::Listening::new("claim", "");
        let mine = claim.next().await.is_some_and(|news| news["mine"] == true);
        let _ = first.send(mine);
        if !mine && claim.next().await.is_some() {
            // The other tab is gone. What it still had to send is ours now.
            let left = super::restore(&load().await.to_vec());
            WAITING.with_borrow_mut(|waiting| *waiting = Some(left));
            MINE.set(true);
        }
        // Held until the tab is closed.
        std::mem::forget(claim);
    }

    thread_local! {
        /// Counts the clients there have been: one that is no longer used must not save over the next.
        static USE: Cell<u32> = const { Cell::new(0) };
        static WAITING: RefCell<Option<Store>> = const { RefCell::new(None) };
        /// Whether what was noted last is to be saved at once.
        static SOON: Cell<bool> = const { Cell::new(false) };
        /// They signed out here. The page saves itself when it is left, and must not bring back what was just cleared.
        static OUT: Cell<bool> = const { Cell::new(false) };
    }

    /// What was just noted is a choice of theirs, and not one letter more in a draft.
    pub fn soon() {
        SOON.set(true);
    }

    pub fn options() -> Options {
        let location = web_sys::window().expect("a page").location();
        let part = |part: Result<String, JsValue>| part.unwrap_or_default();
        let scheme = if part(location.protocol()) == "https:" { "wss" } else { "ws" };
        let mut options = Options::new(format!("{scheme}://{}/api/v1/live", part(location.host())), "", app_name());
        options.token = None;
        options
    }

    /// What the list of devices calls this one.
    pub fn app_name() -> String {
        let agent = web_sys::window().and_then(|window| window.navigator().user_agent().ok()).unwrap_or_default();
        let find = |names: &[(&str, &'static str)]| names.iter().find(|(part, _)| agent.contains(part)).map_or("", |(_, name)| *name);
        let browser = find(&[("Firefox/", "Firefox"), ("Edg", "Edge"), ("OPR/", "Opera"), ("Chrome/", "Chrome"), ("Safari/", "Safari")]);
        let system = find(&[("Android", "Android"), ("iPhone", "iPhone"), ("iPad", "iPad"), ("Windows", "Windows"), ("Mac OS", "Mac"), ("Linux", "Linux")]);
        match (browser, system) {
            ("", _) => "Browser".into(),
            (browser, "") => browser.into(),
            (browser, system) => format!("{browser} on {system}"),
        }
    }

    /// The server's address, for links to it.
    pub fn origin() -> String {
        web_sys::window().and_then(|window| window.location().origin().ok()).unwrap_or_default()
    }

    /// The name a player is told it is shown on.
    pub fn host_name() -> String {
        web_sys::window().and_then(|window| window.location().hostname().ok()).unwrap_or_default()
    }

    pub fn path() -> String {
        web_sys::window().and_then(|window| window.location().pathname().ok()).unwrap_or_default()
    }

    pub fn search() -> String {
        web_sys::window().and_then(|window| window.location().search().ok()).unwrap_or_default()
    }

    pub fn leave_for(address: &str) {
        let _ = web_sys::window().map(|window| window.location().assign(address));
    }

    pub fn reload() {
        let _ = web_sys::window().map(|window| window.location().reload());
    }

    pub async fn request(method: &str, path: &str, body: Option<Value>) -> Result<Value, Failure> {
        let answer = fetch(method, path, &body.map(|body| body.to_string()).unwrap_or_default()).await;
        let mut answer: Value = answer.as_string().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
        super::answered(answer["status"].as_u64().unwrap_or(0) as u16, answer["body"].take())
    }

    /// Signs in whoever is signed in to the old Purrlor in this browser. Only once: later, they may have left on purpose.
    pub async fn from_old() -> bool {
        let token = old_session();
        if token.is_empty() {
            return false;
        }
        match request("POST", "auth/moved", Some(json!({ "token": token, "app": app_name() }))).await {
            Ok(answer) => {
                old_taken();
                answer["ticket"].is_null()
            }
            Err(failure) => {
                // It says no, rather than nothing.
                if failure.code == Code::SignedOut {
                    old_taken();
                }
                false
            }
        }
    }

    /// Whether anyone is signed in to the old Purrlor in this browser.
    pub fn has_old() -> bool {
        is_old()
    }

    pub fn has_passkeys() -> bool {
        passkeys()
    }

    /// Asks the device for a passkey: `create` or `get`. `Ok(None)` if the person changed their mind, and
    /// `Err` if the device has one of theirs already.
    pub async fn ask_passkey(kind: &str, options: &Value) -> Result<Option<Value>, ()> {
        match passkey(kind, &options.to_string()).await.as_string().as_deref() {
            Some("have") => Err(()),
            Some(text) => Ok(serde_json::from_str(text).ok()),
            None => Ok(None),
        }
    }

    /// Keeps the saved copy up to date, for as long as this client is in use.
    pub async fn keep_saved(client: Rc<Client>) {
        let mut changed = client.changed();
        let this = USE.get() + 1;
        USE.set(this);
        OUT.set(false);
        wasm_bindgen_futures::spawn_local(share_keys(client.clone(), this));
        loop {
            sleep(Duration::from_millis(100)).await;
            if USE.get() != this {
                return;
            }
            save_now(&client).await;
            // A draft changes with every letter, so that waits a little, unless something else comes.
            let calm = async {
                for _ in 0..10 {
                    if SOON.take() {
                        break;
                    }
                    sleep(Duration::from_millis(100)).await;
                }
            };
            let gone = match select(Box::pin(changed.changed()), Box::pin(client.noted())).await {
                Either::Left((changed, _)) => changed.is_err(),
                Either::Right(((), waiting)) => matches!(select(waiting, Box::pin(calm)).await, Either::Left((Err(_), _))),
            };
            if gone {
                return;
            }
        }
    }

    /// From here on nothing is saved.
    fn part() {
        USE.set(USE.get() + 1);
        OUT.set(true);
        SAVED.take();
    }

    /// All tabs are one device, so what opens the DMs in one goes to the others: a tab that is opened later, or
    /// all of them once the recovery key was entered in one.
    async fn share_keys(client: Rc<Client>, this: u32) {
        let mut tabs = page::Listening::new("tabs", "");
        let mut changed = client.changed();
        let (mut said, mut asked) = (None, -1000);
        let say = |shared: &[u8]| page::call("tellTabs", &[json!({ "keys": BASE64.encode(shared) })]);
        while USE.get() == this {
            changed.borrow_and_update();
            let shared = client.share();
            if shared.is_some() && shared != said {
                shared.iter().for_each(|shared| say(shared));
                said = shared;
            }
            if client.wants_share() && now() >= asked + 1000 {
                asked = now();
                page::call("tellTabs", &[json!({ "want": true })]);
            }
            let news = select(Box::pin(tabs.next()), Box::pin(changed.changed())).await;
            match news {
                Either::Left((Some(news), _)) if news["out"] == true => {
                    part();
                    if MINE.get() {
                        forget().await;
                    }
                    return reload();
                }
                Either::Left((Some(news), _)) if news["want"] == true => said.iter().for_each(|shared| say(shared)),
                Either::Left((Some(news), _)) => {
                    if let Some(shared) = news["keys"].as_str().and_then(|keys| BASE64.decode(keys.as_bytes()).ok()) {
                        let _ = client.take_share(&shared);
                    }
                }
                Either::Right((Ok(()), _)) => {}
                _ => return,
            }
        }
    }

    pub async fn save_now(client: &Client) {
        if OUT.get() {
            return;
        }
        if let Some(left) = WAITING.with_borrow_mut(Option::take) {
            let _ = client.adopt(&left);
        }
        let unsent = client.unsent().unwrap_or(0) > 0;
        if !MINE.get() {
            // Closing this tab would lose them: only the other one has a saved copy.
            return page::call("hold", &[json!(unsent)]);
        }
        let waited = client.waits_for_saving();
        let Ok(copy) = client.store(|store| store.copy()) else { return };
        let before = SAVED.take();
        let same = |at: usize| before.get(at..(at + PIECE).min(copy.len())) == Some(&copy[at..(at + PIECE).min(copy.len())]) && before.len().min(at + PIECE) == copy.len().min(at + PIECE);
        let touched: Vec<usize> = (0..copy.len()).step_by(PIECE).filter(|at| !same(*at)).collect();
        if touched.is_empty() && before.len() == copy.len() {
            SAVED.set(before);
            let _ = waited && client.saved(true).is_ok();
            return;
        }
        let pieces: js_sys::Array = touched.iter().map(|at| JsValue::from(js_sys::Uint8Array::from(&copy[*at..(at + PIECE).min(copy.len())]))).collect();
        let numbers = touched.iter().map(|at| (at / PIECE) as u32).collect();
        match save(copy.len() as u32, numbers, pieces, copy.len().div_ceil(PIECE) as u32).await {
            Ok(_) => SAVED.set(copy),
            // Not known what is there now, so all of it goes next time.
            Err(_) => SAVED.set(Vec::new()),
        }
        // Also if it couldn't be: a browser that keeps nothing can still have DMs, with a recovery key.
        if waited {
            let _ = client.saved(true);
        }
    }

    /// Has the browser download something of the server's.
    pub fn fetch_file(path: &str, name: &str) {
        crate::page::call("download", &[path.into(), name.into()]);
    }

    /// Has the browser save a text as a file. It says itself where.
    pub fn save_text(name: &str, text: &str) -> Option<String> {
        crate::page::call("saveText", &[name.into(), text.into()]);
        None
    }

    /// A ZIP file of encrypted files, opened, with a text beside them. The page makes it: it can keep more than we can.
    pub struct Pack {
        name: String,
        text: String,
        parts: js_sys::Array,
    }

    impl Pack {
        pub fn new(name: &str, text: &str) -> Option<Self> {
            Some(Self { name: name.into(), text: text.into(), parts: js_sys::Array::new() })
        }

        /// False if it couldn't be had.
        pub async fn add(&mut self, name: &str, url: &str, key: &[u8]) -> bool {
            pack(&self.parts, name, url, key).await == true
        }

        /// The browser says itself where it is.
        pub fn save(self) -> Option<Option<String>> {
            packed(&self.parts, &self.name, &self.text);
            Some(None)
        }
    }

    /// Leaves nothing of the person on this device. Only the server can take the cookie away, so not without it.
    pub async fn sign_out(_: Option<Rc<Client>>) -> bool {
        if matches!(request("POST", "auth/logout", None).await, Err(failure) if failure.code == Code::HomeOffline) {
            return false;
        }
        part();
        // The other tabs too: without a connection they wouldn't know, and would save it all again.
        page::call("tellTabs", &[json!({ "out": true })]);
        forget().await;
        true
    }

    /// The language someone reads, such as `en-GB`.
    pub fn language() -> String {
        LANGUAGE.with(JsValue::as_string).unwrap_or_default()
    }

    /// How far this place is from UTC at a moment, in milliseconds.
    pub fn offset(at: i64) -> i64 {
        -(js_sys::Date::new(&JsValue::from_f64(at as f64)).get_timezone_offset() as i64) * 60_000
    }
}

#[cfg(not(target_family = "wasm"))]
mod here {
    use std::{env, fs, io::Write, path::PathBuf, rc::Rc, sync::{Mutex, PoisonError}, time::Duration};

    use data_encoding::BASE64URL_NOPAD;
    use purrlor_core::{Client, Options, Store, protocol::{Code, Failure}};
    use serde::{Deserialize, Serialize};
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};
    #[cfg(not(target_os = "android"))]
    use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpListener, time::timeout};

    pub const WEB: bool = false;

    /// Which server, and what proves who we are.
    #[derive(Clone, Serialize, Deserialize)]
    struct Session {
        origin: String,
        token: String,
    }

    static SESSION: Mutex<Option<Session>> = Mutex::new(None);

    fn session() -> Option<Session> {
        SESSION.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub fn folder() -> PathBuf {
        let set = |name: &str| env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
        let folder = set("PURRLOR_DATA").or_else(|| set("LOCALAPPDATA").map(|there| there.join("Purrlor"))).or_else(|| set("XDG_DATA_HOME").map(|there| there.join("purrlor")));
        folder.or_else(|| set("HOME").map(|home| home.join(".local/share/purrlor"))).unwrap_or_else(|| "purrlor".into())
    }

    pub async fn open() -> (Store, bool) {
        let folder = folder();
        let _ = fs::create_dir_all(&folder);
        // Their messages are in there.
        #[cfg(unix)]
        let _ = fs::set_permissions(&folder, std::os::unix::fs::PermissionsExt::from_mode(0o700));
        let session = fs::read(folder.join("session.json")).ok().and_then(|text| serde_json::from_slice(&text).ok());
        let signed_in = session.is_some();
        *SESSION.lock().unwrap_or_else(PoisonError::into_inner) = session;
        let store = Store::open(&folder.join("store.sqlite")).unwrap_or_else(|error| {
            eprintln!("the app's database can't be opened, so nothing is kept: {error}");
            super::restore(&[])
        });
        (store, signed_in)
    }

    pub fn is_second() -> bool {
        false
    }

    /// Opens a file of a DM and puts it with this person's downloads. The answer is where.
    pub async fn save_secret(url: &str, key: &[u8], name: &str) -> Option<PathBuf> {
        let whole = open_secret(url, key).await?;
        // Android has its own way into Downloads, which the app takes.
        #[cfg(target_os = "android")]
        return crate::android::save(name, &whole);
        #[cfg(not(target_os = "android"))]
        return into_downloads(name, &whole);
    }

    async fn open_secret(url: &str, key: &[u8]) -> Option<Vec<u8>> {
        use aes_gcm::{Aes256Gcm, KeyInit, aead::Aead};
        let bytes = http().get(url).send().await.ok()?.error_for_status().ok()?.bytes().await.ok()?;
        let (&1, rest) = bytes.split_first()? else { return None };
        let (nonce, body) = rest.split_at_checked(12)?;
        let nonce: &[u8; 12] = nonce.try_into().ok()?;
        Aes256Gcm::new_from_slice(key).ok()?.decrypt(nonce.into(), body).ok()
    }

    /// A ZIP file of encrypted files, opened, with a text beside them.
    pub struct Pack {
        name: String,
        /// The ZIP file so far. Nothing in it is made smaller: pictures and videos are already.
        body: Vec<u8>,
        /// What goes at its end: where in it each one is.
        list: Vec<u8>,
        count: u16,
    }

    impl Pack {
        pub fn new(name: &str, text: &str) -> Option<Self> {
            let mut pack = Self { name: name.into(), body: Vec::new(), list: Vec::new(), count: 0 };
            pack.put("messages.json", text.as_bytes()).then_some(pack)
        }

        /// False if it couldn't be had, or there is no room for more.
        pub async fn add(&mut self, name: &str, url: &str, key: &[u8]) -> bool {
            match open_secret(url, key).await {
                Some(whole) => self.put(name, &whole),
                None => false,
            }
        }

        pub(super) fn put(&mut self, name: &str, whole: &[u8]) -> bool {
            // A plain ZIP file counts no further.
            let (Ok(at), Ok(size), Ok(long), Some(count)) = (u32::try_from(self.body.len()), u32::try_from(whole.len()), u16::try_from(name.len()), self.count.checked_add(1)) else { return false };
            if at.checked_add(size).is_none_or(|end| end > u32::MAX - 100_000_000) {
                return false;
            }
            // Made for 2.0, named in UTF-8, as it is, and from 1980: when it was sent is in the text.
            let about = [&[20, 0, 0, 8, 0, 0, 0, 0, 33, 0][..], &crc(whole).to_le_bytes(), &size.to_le_bytes(), &size.to_le_bytes(), &long.to_le_bytes(), &[0, 0]].concat();
            self.body.extend([b"PK\x03\x04", &about[..], name.as_bytes(), whole].concat());
            self.list.extend([b"PK\x01\x02\x14\0", &about[..], &[0; 10], &at.to_le_bytes(), name.as_bytes()].concat());
            self.count = count;
            true
        }

        pub(super) fn whole(self) -> Vec<u8> {
            let (at, size, count) = (self.body.len() as u32, self.list.len() as u32, self.count.to_le_bytes());
            [&self.body[..], &self.list, b"PK\x05\x06\0\0\0\0", &count, &count, &size.to_le_bytes(), &at.to_le_bytes(), &[0, 0]].concat()
        }

        /// Puts it with this person's downloads, and says where.
        pub fn save(self) -> Option<Option<String>> {
            let name = self.name.clone();
            #[cfg(target_os = "android")]
            let path = crate::android::save(&name, &self.whole());
            #[cfg(not(target_os = "android"))]
            let path = into_downloads(&name, &self.whole());
            path.map(|path| Some(path.display().to_string()))
        }
    }

    /// The sum a ZIP file has of each thing in it.
    fn crc(bytes: &[u8]) -> u32 {
        const TABLE: [u32; 256] = {
            let mut table = [0; 256];
            let mut at = 0;
            while at < 256 {
                let (mut one, mut bit) = (at as u32, 0);
                while bit < 8 {
                    one = if one & 1 == 1 { (one >> 1) ^ 0xedb8_8320 } else { one >> 1 };
                    bit += 1;
                }
                table[at] = one;
                at += 1;
            }
            table
        };
        !bytes.iter().fold(!0, |sum, byte| (sum >> 8) ^ TABLE[usize::from((sum as u8) ^ byte)])
    }

    /// With this person's downloads, under this name or one like it. The answer is where.
    #[cfg(not(target_os = "android"))]
    pub fn into_downloads(name: &str, whole: &[u8]) -> Option<PathBuf> {
        #[cfg(target_os = "linux")]
        let downloads = gio::glib::user_special_dir(gio::glib::UserDirectory::Downloads);
        #[cfg(not(target_os = "linux"))]
        let downloads = env::var_os("USERPROFILE").map(|home| PathBuf::from(home).join("Downloads"));
        let folder = downloads.filter(|there| there.is_dir()).or_else(|| env::var_os("HOME").map(PathBuf::from))?;
        // A name from someone else says nothing about where, and takes no other file's place.
        let name: String = name.chars().map(|letter| if letter.is_control() || "/\\:*?\"<>|".contains(letter) { '_' } else { letter }).collect();
        let name = Some(name.trim().trim_start_matches('.')).filter(|name| !name.is_empty()).unwrap_or("file").to_owned();
        put(&folder, &name, |file| file.write_all(whole))
    }

    /// A new file in there, with this name or a number after it if there is one already. None is left half written.
    #[cfg(not(target_os = "android"))]
    pub(super) fn put(folder: &std::path::Path, name: &str, write: impl FnOnce(&mut fs::File) -> std::io::Result<()>) -> Option<PathBuf> {
        let (stem, end) = name.rsplit_once('.').map_or((name, String::new()), |(stem, end)| (stem, format!(".{end}")));
        for count in 0..1000 {
            let path = folder.join(if count == 0 { name.to_owned() } else { format!("{stem} ({count}){end}") });
            match fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(mut file) => {
                    let written = write(&mut file);
                    drop(file);
                    if written.is_err() {
                        let _ = fs::remove_file(&path);
                    }
                    return written.ok().map(|()| path);
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(_) => return None,
            }
        }
        None
    }

    pub async fn open_again(_: Option<Rc<Client>>) -> (Store, bool) {
        open().await
    }

    pub fn options() -> Options {
        let session = session().unwrap_or(Session { origin: String::new(), token: String::new() });
        Options::new(format!("{}/api/v1/live", session.origin.replacen("http", "ws", 1)), session.token, app_name())
    }

    pub fn app_name() -> String {
        #[cfg(target_os = "android")]
        return crate::android::app_name();
        #[cfg(not(target_os = "android"))]
        format!("Desktop app on {}", if cfg!(windows) { "Windows" } else { "Linux" })
    }

    pub fn origin() -> String {
        session().map(|session| session.origin).unwrap_or_default()
    }

    /// The name a player is told it is shown on.
    pub fn host_name() -> String {
        let origin = origin();
        let host = origin.split_once("://").map_or("", |(_, host)| host);
        host.split([':', '/']).next().unwrap_or_default().to_owned()
    }

    pub fn path() -> String {
        "/".into()
    }

    pub fn search() -> String {
        String::new()
    }

    pub fn leave_for(address: &str) {
        #[cfg(target_os = "android")]
        crate::android::say(json!({ "do": "open", "url": address }));
        // It waits for a moment to see whether that worked, which the window shouldn't.
        #[cfg(not(target_os = "android"))]
        {
            let address = address.to_owned();
            let _ = std::thread::Builder::new().name("browser".into()).spawn(move || open::that_detached(address));
        }
    }

    pub fn reload() {}

    /// The old Purrlor kept nothing where this app could find it.
    pub fn has_old() -> bool {
        false
    }

    pub async fn request(method: &str, path: &str, body: Option<Value>) -> Result<Value, Failure> {
        let Session { origin, token } = session().ok_or(Code::SignedOut)?;
        send(&origin, method, path, body, &token).await
    }

    async fn send(origin: &str, method: &str, path: &str, body: Option<Value>, token: &str) -> Result<Value, Failure> {
        let method = method.parse().unwrap_or(reqwest::Method::GET);
        let mut request = http().request(method, format!("{origin}/api/v1/{path}")).timeout(Duration::from_secs(20));
        if !token.is_empty() {
            request = request.bearer_auth(token);
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        let Ok(answer) = request.send().await else { return super::answered(0, Value::Null) };
        let status = answer.status().as_u16();
        super::answered(status, answer.json().await.unwrap_or_default())
    }

    #[cfg(not(target_os = "android"))]
    fn http() -> reqwest::Client {
        reqwest::Client::new()
    }

    /// With the certificates that are compiled in: see Cargo.toml.
    #[cfg(target_os = "android")]
    fn http() -> reqwest::Client {
        use std::sync::{Arc, LazyLock};
        static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
            let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
            let roots: rustls::RootCertStore = webpki_roots::TLS_SERVER_ROOTS.iter().cloned().collect();
            let tls = rustls::ClientConfig::builder_with_provider(provider).with_safe_default_protocol_versions().map(|builder| builder.with_root_certificates(roots).with_no_client_auth());
            tls.ok().and_then(|tls| reqwest::Client::builder().tls_backend_preconfigured(tls).build().ok()).unwrap_or_default()
        });
        CLIENT.clone()
    }

    pub fn has_passkeys() -> bool {
        false
    }

    /// The desktop app has the browser do this.
    pub async fn ask_passkey(_: &str, _: &Value) -> Result<Option<Value>, ()> {
        Ok(None)
    }

    pub async fn keep_saved(_: Rc<Client>) {}
    pub fn soon() {}
    pub async fn save_now(_: &Client) {}

    /// What is at an address, and what it is said to be.
    #[cfg(feature = "desktop")]
    pub async fn fetch(address: &str) -> Option<(String, Vec<u8>)> {
        let answer = http().get(address).timeout(Duration::from_secs(60)).send().await.ok()?.error_for_status().ok()?;
        let kind = answer.headers().get("content-type")?.to_str().ok()?.to_owned();
        Some((kind, answer.bytes().await.ok()?.to_vec()))
    }

    /// Has the system's browser download something of the server's.
    pub fn fetch_file(path: &str, _: &str) {
        leave_for(&format!("{}{path}", origin()));
    }

    /// Puts a text with this person's downloads. The answer is where.
    pub fn save_text(name: &str, text: &str) -> Option<String> {
        #[cfg(target_os = "android")]
        let path = crate::android::save(name, text.as_bytes());
        #[cfg(not(target_os = "android"))]
        let path = into_downloads(name, text.as_bytes());
        path.map(|path| path.display().to_string())
    }

    /// Leaves nothing of the person on this device.
    pub async fn sign_out(client: Option<Rc<Client>>) -> bool {
        let _ = request("POST", "auth/logout", None).await;
        if let Some(client) = client {
            let _ = client.store(Store::erase);
        }
        *SESSION.lock().unwrap_or_else(PoisonError::into_inner) = None;
        let _ = fs::remove_file(folder().join("session.json"));
        true
    }

    /// Where a server is that someone typed the name or the address of.
    pub fn address(server: &str) -> String {
        let server = server.trim().trim_end_matches('/');
        // A phone's keyboard likes to begin with a capital.
        match server.split_once("://") {
            Some((kind, rest)) if ["https", "http"].iter().any(|known| kind.eq_ignore_ascii_case(known)) => format!("{}://{rest}", kind.to_ascii_lowercase()),
            _ => format!("https://{server}"),
        }
    }

    /// The first half of signing in from an app: the server there is one, and what only we know.
    pub async fn begin_sign_in(server: &str) -> Result<(String, String, String), Failure> {
        let origin = address(server);
        send(&origin, "GET", "server", None, "").await?;
        let verifier = BASE64URL_NOPAD.encode(&rand::random::<[u8; 32]>());
        let challenge = BASE64URL_NOPAD.encode(&Sha256::digest(verifier.as_bytes()));
        Ok((origin, verifier, challenge))
    }

    /// The second half: the code the browser came back with, for a session.
    pub async fn redeem(origin: String, code: &str, verifier: &str) -> Result<(), Failure> {
        let answer = send(&origin, "POST", "auth/app/token", Some(json!({ "code": code, "verifier": verifier, "app": app_name() })), "").await?;
        let token = answer["session"].as_str().ok_or(Code::ServerError)?.to_owned();
        let session = Session { origin, token };
        keep(&session).map_err(|_| Failure::from(Code::ServerError))?;
        *SESSION.lock().unwrap_or_else(PoisonError::into_inner) = Some(session);
        Ok(())
    }

    /// Signs in with the system's browser, where passkeys and saved passwords are: it asks there whether to let
    /// this app in, and sends a code back here that only we can use.
    #[cfg(not(target_os = "android"))]
    pub async fn sign_in(server: &str) -> Result<(), Failure> {
        let (origin, verifier, challenge) = begin_sign_in(server).await?;
        let ours = |_| Failure::from(Code::ServerError);
        let listener = TcpListener::bind("127.0.0.1:0").await.map_err(ours)?;
        let port = listener.local_addr().map_err(ours)?.port();
        leave_for(&format!("{origin}/connect?challenge={challenge}&port={port}"));
        let code = timeout(Duration::from_secs(300), code_from(&listener, &origin)).await.map_err(|_| Failure::from(Code::HomeOffline))?;
        redeem(origin, &code, &verifier).await
    }

    #[cfg(target_os = "android")]
    pub use crate::android::sign_in;

    /// Waits for the browser to come by with the code.
    #[cfg(not(target_os = "android"))]
    async fn code_from(listener: &TcpListener, origin: &str) -> String {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else { continue };
            let mut read = vec![0; 4096];
            let Ok(Ok(length)) = timeout(Duration::from_secs(5), socket.read(&mut read)).await else { continue };
            let asked = String::from_utf8_lossy(&read[..length]).into_owned();
            let code = asked.strip_prefix("GET /?code=").and_then(|rest| rest.split([' ', '&']).next()).filter(|code| !code.is_empty());
            let (status, more) = if code.is_some() { ("302 Found", format!("Location: {origin}/connect?done=1\r\n")) } else { ("404 Not Found", String::new()) };
            let _ = socket.write_all(format!("HTTP/1.1 {status}\r\n{more}Content-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()).await;
            if let Some(code) = code {
                return code.to_owned();
            }
        }
    }

    /// Only this person's own programs can read it.
    fn keep(session: &Session) -> std::io::Result<()> {
        let path = folder().join("session.json");
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options.open(path)?.write_all(&serde_json::to_vec(session)?)
    }

    pub fn language() -> String {
        ["LC_ALL", "LC_TIME", "LANG"].into_iter().find_map(|name| env::var(name).ok().filter(|value| !value.is_empty())).unwrap_or_default()
    }

    pub fn offset(at: i64) -> i64 {
        use chrono::{Local, Offset, TimeZone};
        Local.timestamp_millis_opt(at).single().map_or(0, |there| i64::from(there.offset().fix().local_minus_utc()) * 1000)
    }
}

#[cfg(all(test, not(any(target_family = "wasm", target_os = "android"))))]
mod tests {
    use std::{fs, io::{Error, Write}};

    use super::here::{Pack, address, put};

    #[test]
    fn files_go_into_a_zip_file() {
        let mut pack = Pack::new("all.zip", "123456789").expect("a new one");
        assert!(pack.put("files/1 é", b"meow"));
        let whole = pack.whole();
        assert_eq!((&whole[..4], &whole[14..18]), (&b"PK\x03\x04"[..], &0xcbf4_3926_u32.to_le_bytes()[..]), "the sum everyone checks with");
        let end = &whole[whole.len() - 22..];
        let at = u32::from_le_bytes(end[16..20].try_into().expect("four")) as usize;
        assert_eq!((&end[..4], end[10], &whole[at..at + 4]), (&b"PK\x05\x06"[..], 2, &b"PK\x01\x02"[..]));
        assert!(whole.windows(14).any(|part| part == "files/1 émeow".as_bytes()));
    }

    #[test]
    fn a_file_takes_no_other_ones_place_and_is_whole_or_not_there() {
        let folder = std::env::temp_dir().join(format!("purrlor-downloads-{}", std::process::id()));
        fs::create_dir_all(&folder).expect("a folder for tests");
        let save = || put(&folder, "cat.png", |file| file.write_all(b"meow"));
        assert_eq!((save(), save()), (Some(folder.join("cat.png")), Some(folder.join("cat (1).png"))));
        // A disk that is full.
        assert_eq!(put(&folder, "cat.png", |file| file.write_all(b"me").and(Err(Error::other("full")))), None);
        assert_eq!(fs::read_dir(&folder).expect("a folder for tests").count(), 2);
        assert_eq!(put(&folder.join("gone"), "cat.png", |_| Ok(())), None);
        fs::remove_dir_all(&folder).expect("a folder for tests");
    }

    #[test]
    fn a_server_is_found_however_it_is_typed() {
        let same = |typed: &str| assert_eq!(address(typed), "https://purr.example", "{typed}");
        ["purr.example", " https://purr.example/ ", "Https://purr.example", "HTTPS://purr.example"].into_iter().for_each(same);
        assert_eq!(address("Http://localhost:8080"), "http://localhost:8080");
    }
}
