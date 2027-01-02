//! Files as screens show them. A file is fetched by a signed address that the server makes for someone who may
//! see it; a picture keeps its room from the first frame, so that nothing moves when it comes.
use std::collections::{BTreeSet, HashMap};

use data_encoding::BASE64;
use dioxus::prelude::*;
use purrlor_core::{Status, now, protocol::{Answer, File, Id, Query, Shows, is_carried}};
use serde_json::json;

use crate::{host, page::{self, use_page}, state::{App, Open, use_app}, tags::InPicture, ui::{Dialog, Icon}, voice::Player};

/// The addresses there are, and those being asked for.
#[derive(Clone, Copy)]
pub struct Addresses {
    /// By file: its address, and until when it surely works.
    got: Signal<HashMap<String, (String, i64)>>,
    wanted: CopyValue<BTreeSet<String>>,
    asking: CopyValue<bool>,
}

/// An address with less than this left is asked for again when something new shows it.
const FRESH: i64 = 5 * 60 * 1000;

pub fn provide_addresses() {
    let got = use_signal(HashMap::new);
    let wanted = use_hook(|| CopyValue::new(BTreeSet::new()));
    let asking = use_hook(|| CopyValue::new(false));
    use_context_provider(|| Addresses { got, wanted, asking });
}

impl Addresses {
    /// Addresses that came with an answer, so that nobody asks for them again.
    pub fn take(mut self, answer: purrlor_core::protocol::Addresses) {
        let until = now() + answer.seconds as i64 * 1000;
        let origin = host::origin();
        let new = |got: &HashMap<String, (String, i64)>| answer.addresses.iter().any(|address| got.get(&address.media).is_none_or(|(_, had)| *had <= now() + FRESH));
        // One that works stays: a picture on the screen needn't be fetched again.
        if new(&self.got.peek()) {
            let mut got = self.got.write();
            for address in answer.addresses {
                if got.get(&address.media).is_none_or(|(_, had)| *had <= now() + FRESH) {
                    got.insert(address.media.clone(), (format!("{origin}/media/{}?{}", address.media, address.query), until));
                }
            }
        }
    }

    /// Asks for an address again, and says where the file is now once the server has.
    pub async fn again(mut self, app: App, media: &str) -> Option<(String, i64)> {
        let client = app.now()?;
        let Ok(Answer::Media { addresses, seconds }) = client.get(Query::Media { media: vec![media.into()] }).await else { return None };
        let address = addresses.into_iter().find(|address| address.media == media)?;
        let found = (format!("{}/media/{}?{}", host::origin(), address.media, address.query), now() + seconds as i64 * 1000);
        self.got.write().insert(address.media, found.clone());
        Some(found)
    }

    /// Where a file is as last heard, and until when.
    pub fn known(&self, media: &str) -> Option<(String, i64)> {
        self.got.read().get(media).cloned()
    }

    pub fn want(mut self, app: App, media: String) {
        self.wanted.write().insert(media);
        if *self.asking.peek() {
            return;
        }
        self.asking.set(true);
        dioxus::core::spawn_forever(async move {
            loop {
                // A moment, so that everything on a screen is asked for at once.
                purrlor_core::sleep(std::time::Duration::from_millis(10)).await;
                let some: Vec<String> = self.wanted.peek().iter().take(100).cloned().collect();
                if some.is_empty() {
                    break;
                }
                self.wanted.write().retain(|media| !some.contains(media));
                let Some(client) = app.now() else { break };
                let Ok(Answer::Media { addresses, seconds }) = client.get(Query::Media { media: some }).await else { continue };
                let until = now() + seconds as i64 * 1000;
                let origin = host::origin();
                let mut got = self.got.write();
                for address in addresses {
                    let url = format!("{origin}/media/{}?{}", address.media, address.query);
                    got.insert(address.media, (url, until));
                }
            }
            self.asking.set(false);
        });
    }
}

/// Where to fetch a file from, once the server has said. Put `&size=thumb` after it for the small copy.
pub fn use_src(media: String) -> Memo<Option<String>> {
    let app = use_app();
    let addresses = use_context::<Addresses>();
    let mut wanted = use_signal(|| media.clone());
    // The same place on the screen can come to show another file, whose address may be known already.
    if *wanted.peek() != media {
        wanted.set(media);
    }
    use_effect(move || {
        let media = wanted.read().clone();
        // Also when a connection comes back.
        let online = (app.status)() == Status::Online;
        let fresh = addresses.got.peek().get(&media).is_some_and(|(_, until)| *until > now() + FRESH);
        if online && !fresh && !media.is_empty() && !is_carried(&media) {
            addresses.want(app, media);
        }
    });
    use_memo(move || {
        let wanted = wanted.read();
        if is_carried(&wanted) { Some(wanted.clone()) } else { addresses.got.read().get(&*wanted).map(|(url, _)| url.clone()) }
    })
}

/// Opens an encrypted file in the page once it is on the screen, and says where it can be shown from. `None` if it
/// can't be: it is gone, or it isn't what the message says it is.
#[component]
fn Unlock(file: File, url: String, onopen: EventHandler<Option<String>>) -> Element {
    let about = json!({ "url": url, "key": file.key.as_ref().map(|key| key.to_vec()), "kind": if file.shown_as() == Shows::Nothing { "application/octet-stream" } else { &file.kind } });
    use_page("unlock", about.to_string(), move |news| onopen.call(news["src"].as_str().map(str::to_owned)));
    rsx! {}
}

/// Where to show a file from, and what has to be drawn somewhere for it to be found. In a DM the file is fetched
/// and opened as soon as `wanted`. The last is whether that failed.
fn use_file(file: &File, wanted: bool) -> (Option<String>, Element, bool) {
    let address = use_src(file.media.clone());
    let mut opened = use_signal(|| None::<Option<String>>);
    if file.key.is_none() {
        return (address(), rsx! {}, false);
    }
    let file = file.clone();
    let open = rsx! {
        if wanted && let Some(url) = address() {
            // Its address changes from time to time, and the one it was opened by does.
            Unlock { key: "{file.media}", file, url, onopen: move |src| opened.set(Some(src)) }
        }
    };
    (opened().flatten(), open, opened() == Some(None))
}

/// Saves an encrypted file: the browser and the desktop app each in their way.
#[component]
fn Save(file: File, children: Element, #[props(default = "download")] class: &'static str) -> Element {
    let app = use_app();
    let name = if file.name.is_empty() { "file".to_owned() } else { file.name.clone() };
    let again = name.clone();
    let mut wanted = use_signal(|| false);
    // Where the opened file is, for a moment after it was saved.
    #[cfg_attr(not(target_family = "wasm"), allow(unused_mut))]
    let mut ready = use_signal(|| None::<String>);
    let address = use_src(file.media.clone());
    #[cfg(target_family = "wasm")]
    let work = {
        let name = name.clone();
        rsx! {
            if wanted() && let Some(url) = address() {
                Unlock { file, url, onopen: move |src: Option<String>| {
                    match &src {
                        Some(src) => page::call("download", &[json!(src), json!(name)]),
                        None => app.say_bad("That file can't be opened."),
                    }
                    let opened = src.is_some();
                    ready.set(src);
                    // The browser reads it from here, so it stays a moment.
                    spawn(async move {
                        if opened {
                            purrlor_core::sleep(std::time::Duration::from_secs(10)).await;
                        }
                        ready.set(None);
                        wanted.set(false);
                    });
                } }
            }
        }
    };
    #[cfg(not(target_family = "wasm"))]
    let work = {
        let (name, key) = (name.clone(), file.key.as_ref().map(|key| key.to_vec()).unwrap_or_default());
        use_effect(move || {
            if let (true, Some(url)) = (wanted(), address()) {
                let (name, key) = (name.clone(), key.clone());
                spawn(async move {
                    match host::save_secret(&url, &key, &name).await {
                        Some(path) => app.say(format!("Saved as {}", path.display())),
                        None => app.say_bad("That file can't be opened."),
                    }
                    wanted.set(false);
                });
            }
        });
        rsx! {}
    };
    rsx! {
        button { class, r#type: "button", "aria-label": "Save {name}", disabled: wanted() && ready.read().is_none(),
            onclick: move |_| match ready() {
                Some(src) => page::call("download", &[json!(src), json!(again)]),
                None => wanted.set(true),
            },
            {children}
        }
        {work}
    }
}

/// How large a picture or a video is drawn: its own shape, within a box. Unknown sizes get a plain one.
pub fn fitted(file: &File, most_wide: u32, most_high: u32) -> (u32, u32) {
    let (wide, high) = if file.width == 0 || file.height == 0 { (320, 240) } else { (file.width, file.height) };
    let scale = (f64::from(most_wide) / f64::from(wide)).min(f64::from(most_high) / f64::from(high)).min(1.0);
    let side = |length: u32| ((f64::from(length) * scale).round() as u32).max(24);
    (side(wide), side(high))
}

/// A blurhash as a picture of a few pixels, which the page stretches over the room the real one takes.
pub fn blurred(hash: &str) -> Option<String> {
    const LETTERS: &str = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz#$%*+,-.:;=?@[]^_{|}~";
    let digits: Vec<u32> = hash.chars().map(|letter| LETTERS.find(letter).map(|at| at as u32)).collect::<Option<_>>()?;
    let number = |from: usize, to: usize| digits.get(from..to).map(|part| part.iter().fold(0, |all, digit| all * 83 + digit));
    let size = number(0, 1)?;
    let (across, down) = (size % 9 + 1, size / 9 + 1);
    if digits.len() != 4 + 2 * (across * down) as usize {
        return None;
    }
    let linear = |value: u32| {
        let value = f64::from(value) / 255.0;
        if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
    };
    let srgb = |value: f64| {
        let value = value.clamp(0.0, 1.0);
        let value = if value <= 0.003_130_8 { value * 12.92 } else { 1.055 * value.powf(1.0 / 2.4) - 0.055 };
        (value * 255.0 + 0.5) as u8
    };
    let most = f64::from(number(1, 2)? + 1) / 166.0;
    let first = number(2, 6)?;
    let mut waves = vec![[linear(first >> 16), linear((first >> 8) & 255), linear(first & 255)]];
    for at in 1..(across * down) as usize {
        let value = number(4 + at * 2, 6 + at * 2)?;
        waves.push([value / 361, value / 19 % 19, value % 19].map(|part| {
            let part = (f64::from(part) - 9.0) / 9.0;
            part.signum() * part * part * most
        }));
    }
    const SIDE: u32 = 8;
    let mut pixels = Vec::with_capacity((SIDE * SIDE * 3) as usize);
    // A BMP goes from the bottom row up, blue first.
    for y in (0..SIDE).rev() {
        for x in 0..SIDE {
            let mut color = [0.0; 3];
            for (at, wave) in waves.iter().enumerate() {
                let (i, j) = (at as u32 % across, at as u32 / across);
                let turn = |place: u32, count: u32| (std::f64::consts::PI * f64::from(place * count) / f64::from(SIDE)).cos();
                let weight = turn(x, i) * turn(y, j);
                color.iter_mut().zip(wave).for_each(|(sum, part)| *sum += part * weight);
            }
            pixels.extend([srgb(color[2]), srgb(color[1]), srgb(color[0])]);
        }
    }
    let mut file = Vec::with_capacity(54 + pixels.len());
    file.extend(b"BM");
    for number in [54 + pixels.len() as u32, 0, 54, 40, SIDE, SIDE] {
        file.extend(number.to_le_bytes());
    }
    file.extend([1, 0, 24, 0]);
    file.extend([0; 24]);
    file.extend(pixels);
    Some(format!("data:image/bmp;base64,{}", BASE64.encode(&file)))
}

pub fn bytes(size: u64) -> String {
    match size {
        0..1024 => format!("{size} B"),
        1024..1_048_576 => format!("{} KB", size.div_ceil(1024)),
        _ => format!("{:.1} MB", size as f64 / 1_048_576.0),
    }
}

/// A name as it goes into an address.
pub fn escaped(name: &str) -> String {
    name.bytes().map(|byte| if byte.is_ascii_alphanumeric() || b".-_".contains(&byte) { char::from(byte).to_string() } else { format!("%{byte:02X}") }).collect()
}

/// A picture, with its room kept and a blur until it is there. `size` is added to the address.
#[component]
pub fn Picture(file: File, wide: u32, high: u32, #[props(default = "&size=thumb")] size: &'static str) -> Element {
    let (src, open, failed) = use_file(&file, true);
    // The server makes no small copies of what it can't read.
    let size = if file.key.is_some() || is_carried(&file.media) { "" } else { size };
    let blur = use_hook(|| blurred(&file.blur));
    let under = blur.map(|blur| format!("background-image:url({blur});")).unwrap_or_default();
    let name = if file.name.is_empty() { "Picture" } else { &file.name };
    rsx! {
        span { class: "picture", style: "width:{wide}px;aspect-ratio:{wide}/{high};{under}",
            {open}
            if failed {
                small { class: "cannot", "This picture can't be opened." }
            }
            if let Some(src) = src {
                img { src: "{src}{size}", alt: "{name}", width: "{wide}", height: "{high}", decoding: "async", loading: "lazy" }
            }
        }
    }
}

/// The files of a message.
#[component]
pub fn Files(files: Vec<File>) -> Element {
    rsx! {
        div { class: "files",
            for (at, file) in files.into_iter().enumerate() {
                if file.spoiler {
                    Covered { key: "{at}-{file.media}", file }
                } else {
                    Shown { key: "{at}-{file.media}", file }
                }
            }
        }
    }
}

/// A picture or a video that whoever sent it covered. Nothing of it is fetched before someone wants to see it, and
/// nobody is told that they did.
#[component]
fn Covered(file: File) -> Element {
    let mut wanted = use_signal(|| false);
    if wanted() {
        return rsx! { Shown { file } };
    }
    let (wide, high) = fitted(&file, 420, 320);
    let under = blurred(&file.blur).map(|blur| format!("background-image:url({blur})")).unwrap_or_default();
    rsx! {
        button { class: "picture spoils", r#type: "button", style: "width:{wide}px;aspect-ratio:{wide}/{high};{under}", onclick: move |_| wanted.set(true),
            span { Icon { name: "eye-off" } b { "Spoiler" } "Show" }
        }
    }
}

/// Saves what plays there.
#[component]
fn Keep(file: File, src: Option<String>) -> Element {
    if file.key.is_some() {
        return rsx! { Save { file, class: "keep", Icon { name: "download" } } };
    }
    let name = if file.name.is_empty() { "file".to_owned() } else { file.name };
    rsx! {
        a { class: "keep", title: "Save {name}", "aria-label": "Save {name}", href: src.map(|src| format!("{src}&name={}", escaped(&name))), download: "{name}", target: "_blank", rel: "noopener noreferrer", Icon { name: "download" } }
    }
}

#[component]
fn Shown(file: File) -> Element {
    let app = use_app();
    let name = if file.name.is_empty() { "file".to_owned() } else { file.name.clone() };
    // A video in a DM has to come whole before any of it plays, so only when someone wants it.
    let mut wanted = use_signal(|| false);
    let played = matches!(file.shown_as(), Shows::Video | Shows::Audio);
    let (src, open, failed) = use_file(&file, played && wanted());
    if let Some(voice) = file.voice.clone().filter(|_| played) {
        return rsx! {
            {open}
            Player { file, voice, src, failed, onwant: move |()| wanted.set(true) }
        };
    }
    if file.key.is_some() && ((played && src.is_none()) || file.shown_as() == Shows::Nothing) {
        let shape = if file.shown_as() == Shows::Video { let (wide, high) = fitted(&file, 420, 320); format!("width:{wide}px;aspect-ratio:{wide}/{high}") } else { String::new() };
        return if played {
            rsx! {
                {open}
                div { class: "kept",
                    button { class: "download later", style: "{shape}", r#type: "button", disabled: wanted() && !failed, "aria-label": "Play {name}", onclick: move |_| wanted.set(true),
                        Icon { name: "play" }
                        span { b { "{name}" } small { if failed { "This can't be opened." } else if wanted() { "Fetching it…" } else { {bytes(file.size)} } } }
                    }
                    Keep { file, src: None }
                }
            }
        } else {
            rsx! {
                Save { file: file.clone(),
                    Icon { name: "file" }
                    span { b { "{name}" } small { {bytes(file.size)} } }
                    Icon { name: "download" }
                }
            }
        };
    }
    let secret = file.key.is_some();
    match file.shown_as() {
        Shows::Picture => {
            let (wide, high) = fitted(&file, 420, 320);
            let open = file.clone();
            rsx! {
                div { class: "tagged",
                    button { class: "view", r#type: "button", "aria-label": "Look at {name}", onclick: move |_| app.show(Open::View(open.clone())), Picture { file: file.clone(), wide, high } }
                    if !file.people.is_empty() {
                        InPicture { people: file.people }
                    }
                }
            }
        }
        Shows::Video => {
            let (wide, high) = fitted(&file, 420, 320);
            rsx! {
                {open}
                div { class: "kept",
                    video { class: "video", style: "width:{wide}px;aspect-ratio:{wide}/{high}", src: src.clone(), controls: true, autoplay: secret, preload: "metadata", "playsinline": "true", "aria-label": "{name}" }
                    Keep { file, src: src.clone() }
                }
            }
        }
        Shows::Audio => rsx! {
            div { class: "sound kept", span { "{name}" } {open} audio { src: src.clone(), controls: true, autoplay: secret, preload: "none", "aria-label": "{name}" }
                Keep { file, src: src.clone() }
            }
        },
        Shows::Nothing => rsx! {
            a { class: "download", href: src.map(|src| format!("{src}&name={}", escaped(&name))), download: "{name}", target: "_blank", rel: "noopener noreferrer",
                Icon { name: "file" }
                span { b { "{name}" } small { {bytes(file.size)} } }
                Icon { name: "download" }
            }
        },
    }
}

/// A picture as large as the window has room for, and closer with the wheel, two fingers or a double click.
#[component]
pub fn Viewer(file: File) -> Element {
    let app = use_app();
    let (src, open, failed) = use_file(&file, true);
    let closer = use_hook(|| format!("closer-{}", Id::new()));
    use_page("zoom", closer.clone(), |_| {});
    let secret = file.key.is_some();
    let name = if file.name.is_empty() { "Picture".to_owned() } else { file.name.clone() };
    let size = format!("{} x {}, {}", file.width, file.height, bytes(file.size));
    rsx! {
        Dialog { title: name.clone(), wide: true, onclose: move |()| app.close(),
            div { class: "viewer",
                {open}
                if failed {
                    p { class: "wrong", "This picture can't be opened." }
                }
                div { id: "{closer}", class: "closer",
                    if let Some(src) = src.clone() {
                        img { src: "{src}", alt: "{name}", draggable: false }
                    }
                }
                p { class: "quiet",
                    "{size}"
                    if secret {
                        " · "
                        Save { file: file.clone(), class: "link", "Save" }
                    } else if let Some(src) = src {
                        " · "
                        a { href: "{src}&name={escaped(&name)}", download: "{name}", target: "_blank", rel: "noopener noreferrer", "Save" }
                    }
                }
            }
        }
    }
}

/// What a file is called in a line, such as a search result.
pub fn list(files: &[File]) -> String {
    files.iter().map(|file| if file.voice.is_some() { "Voice message" } else if file.name.is_empty() { "file" } else { &file.name }).collect::<Vec<_>>().join(", ")
}
