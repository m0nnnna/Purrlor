//! Files as screens show them. A file is fetched by a signed address that the server makes for someone who may
//! see it; a picture keeps its room from the first frame, so that nothing moves when it comes.
use std::collections::{BTreeSet, HashMap};

use data_encoding::BASE64;
use dioxus::prelude::*;
use purrlor_core::{Status, now, protocol::{Answer, File, Query, Shows}};

use crate::{host, state::{App, Open, use_app}, ui::{Dialog, Icon}};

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
    fn want(mut self, app: App, media: String) {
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
    let mut wanted = use_hook(|| CopyValue::new(media.clone()));
    if *wanted.peek() != media {
        wanted.set(media);
    }
    use_effect(move || {
        let media = wanted.read().clone();
        // Also when a connection comes back.
        let online = (app.status)() == Status::Online;
        let fresh = addresses.got.peek().get(&media).is_some_and(|(_, until)| *until > now() + FRESH);
        if online && !fresh {
            addresses.want(app, media);
        }
    });
    use_memo(move || addresses.got.read().get(&*wanted.read()).map(|(url, _)| url.clone()))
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
fn escaped(name: &str) -> String {
    name.bytes().map(|byte| if byte.is_ascii_alphanumeric() || b".-_".contains(&byte) { char::from(byte).to_string() } else { format!("%{byte:02X}") }).collect()
}

/// A picture, with its room kept and a blur until it is there. `size` is added to the address.
#[component]
pub fn Picture(file: File, wide: u32, high: u32, #[props(default = "&size=thumb")] size: &'static str) -> Element {
    let src = use_src(file.media.clone());
    let blur = use_hook(|| blurred(&file.blur));
    let under = blur.map(|blur| format!("background-image:url({blur});")).unwrap_or_default();
    let name = if file.name.is_empty() { "Picture" } else { &file.name };
    rsx! {
        span { class: "picture", style: "width:{wide}px;aspect-ratio:{wide}/{high};{under}",
            if let Some(src) = src() {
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
                Shown { key: "{at}-{file.media}", file }
            }
        }
    }
}

#[component]
fn Shown(file: File) -> Element {
    let app = use_app();
    let src = use_src(file.media.clone());
    let name = if file.name.is_empty() { "file".to_owned() } else { file.name.clone() };
    match file.shown_as() {
        Shows::Picture => {
            let (wide, high) = fitted(&file, 420, 320);
            let open = file.clone();
            rsx! {
                button { class: "view", r#type: "button", "aria-label": "Look at {name}", onclick: move |_| app.show(Open::View(open.clone())), Picture { file, wide, high } }
            }
        }
        Shows::Video => {
            let (wide, high) = fitted(&file, 420, 320);
            rsx! {
                video { class: "video", style: "width:{wide}px;aspect-ratio:{wide}/{high}", src: src(), controls: true, preload: "metadata", "playsinline": "true", "aria-label": "{name}" }
            }
        }
        Shows::Audio => rsx! {
            div { class: "sound", span { "{name}" } audio { src: src(), controls: true, preload: "none", "aria-label": "{name}" } }
        },
        Shows::Nothing => rsx! {
            a { class: "download", href: src().map(|src| format!("{src}&name={}", escaped(&name))), download: "{name}", target: "_blank", rel: "noopener noreferrer",
                Icon { name: "file" }
                span { b { "{name}" } small { {bytes(file.size)} } }
                Icon { name: "download" }
            }
        },
    }
}

/// A picture as large as the window has room for.
#[component]
pub fn Viewer(file: File) -> Element {
    let app = use_app();
    let src = use_src(file.media.clone());
    let name = if file.name.is_empty() { "Picture".to_owned() } else { file.name.clone() };
    let size = format!("{} x {}, {}", file.width, file.height, bytes(file.size));
    rsx! {
        Dialog { title: name.clone(), wide: true, onclose: move |()| app.close(),
            div { class: "viewer",
                if let Some(src) = src() {
                    img { src: "{src}", alt: "{name}" }
                }
                p { class: "quiet",
                    "{size}"
                    if let Some(src) = src() {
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
    files.iter().map(|file| if file.name.is_empty() { "file" } else { &file.name }).collect::<Vec<_>>().join(", ")
}
