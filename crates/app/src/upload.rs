//! Files on their way up. The page holds them and sends them (`page.js`, `attach`); this knows how far each
//! is and asks the server where each may go.
use dioxus::prelude::*;
use purrlor_core::protocol::{Answer, ByteBuf, Code, File, Id, MAX_FILES, Query, Shows, Voice};
use serde_json::{Value, json};

use crate::{host, page::{self, use_page}, state::{App, use_app}, ui::{Dialog, Icon}, video::is_playable, words};

#[derive(Debug, Clone, PartialEq)]
pub struct Sending {
    pub key: u64,
    pub name: String,
    pub size: u64,
    pub sent: u64,
    /// A video's shape, as the page found it.
    claim: (u32, u32),
    /// Its type, and for a video its length in seconds: 0 if the page couldn't say.
    pub kind: String,
    pub duration: f64,
    /// It was recorded here.
    pub voice: Option<Voice>,
    /// In a DM: what it was before it was encrypted, and what opens it. That goes into the message.
    pub closed: Option<File>,
    pub file: Option<File>,
    pub failed: Option<String>,
}

impl Sending {
    /// The server or the page won't have it, however often it is tried.
    pub fn is_refused(&self) -> bool {
        [Code::TooLarge, Code::BadRequest, Code::Forbidden].iter().any(|code| self.failed.as_deref() == Some(why(*code)))
    }

    /// One that was sent before, such as the file of a draft.
    pub fn kept(key: u64, file: File) -> Self {
        Self { key, name: file.name.clone(), size: file.size, sent: file.size, claim: (0, 0), kind: file.kind.clone(), duration: 0.0, voice: file.voice.clone(), closed: None, file: Some(file), failed: None }
    }
}

/// The files that are waiting to be sent with what is written. With `covers` a picture or a video can be covered for
/// those who get it.
#[component]
pub fn Chosen(files: Signal<Vec<Sending>>, ontag: Option<EventHandler<u64>>, #[props(default)] covers: bool) -> Element {
    let mut files = files;
    if files.read().is_empty() {
        return rsx! {};
    }
    rsx! {
        ul { class: "chosen", "aria-label": "Files to send",
            for one in files() {
                li { key: "{one.key}", "data-failed": if one.failed.is_some() { "true" },
                    span { class: "called", "{one.name}" }
                    if let Some(why) = &one.failed {
                        small { class: "wrong", role: "alert", "{why}" }
                    } else if one.file.is_some() {
                        small { {crate::files::bytes(one.size)} }
                    } else {
                        progress { max: "{one.size}", value: "{one.sent}", "aria-label": "Sending {one.name}" }
                    }
                    if let (Some(ontag), Some(file)) = (ontag, one.file.as_ref().filter(|file| file.shown_as() == Shows::Picture)) {
                        button { class: "link", r#type: "button", "aria-label": "Tag people in {one.name}", onclick: move |_| ontag.call(one.key), if file.people.is_empty() { "Tag people" } else { "{file.people.len()} tagged" } }
                    }
                    if let Some(file) = one.file.as_ref().filter(|file| covers && matches!(file.shown_as(), Shows::Picture | Shows::Video)) {
                        button { class: "plain", r#type: "button", "aria-pressed": if file.spoiler { "true" } else { "false" }, "aria-label": "Mark {one.name} as spoiler",
                            title: if file.spoiler { "Sent as a spoiler, covered until someone wants to see it. Press to undo" } else { "Mark as spoiler: covered until someone wants to see it" },
                            onclick: move |_| change(files, one.key, |one| one.file = one.file.take().map(|file| File { spoiler: !file.spoiler, ..file })),
                            Icon { name: "eye-off" }
                        }
                    }
                    button { class: "plain", r#type: "button", "aria-label": "Remove {one.name}",
                        onclick: move |_| {
                            page::call("unpick", &[json!(one.key)]);
                            files.write().retain(|there| there.key != one.key);
                        },
                        Icon { name: "close" }
                    }
                }
            }
        }
    }
}

fn why(code: Code) -> &'static str {
    match code {
        Code::TooLarge => "Too large for this server.",
        Code::BadRequest => "That kind of picture can't be taken, or it is damaged.",
        code => words::why(code),
    }
}

/// Changes the one with this key, if it is still there.
fn change(mut list: Signal<Vec<Sending>>, key: u64, work: impl FnOnce(&mut Sending)) {
    if let Some(one) = list.write().iter_mut().find(|one| one.key == key) {
        work(one);
    }
}

async fn start(app: App, list: Signal<Vec<Sending>>, key: u64, size: u64, claim: (u32, u32)) {
    let upload = Id::new();
    let Some(client) = app.now() else { return };
    match client.get(Query::Upload { upload, size }).await {
        Ok(Answer::Upload { query }) => {
            let (width, height) = claim;
            let url = format!("{}/api/v1/media?upload={upload}&size={size}&width={width}&height={height}&{query}", host::origin());
            page::call("upload", &[json!(key), json!(url)]);
        }
        Err(code) => change(list, key, |one| one.failed = Some(why(code).into())),
        _ => {}
    }
}

/// What the page says of a file it encrypted.
#[derive(serde::Deserialize)]
struct Closed {
    kind: String,
    size: u64,
    #[serde(default)]
    width: u32,
    #[serde(default)]
    height: u32,
    /// Its size as it is sent.
    sealed: u64,
    key: ByteBuf,
}

/// Takes the files that are dropped on or pasted into the element with this ID, or picked for it. If the element
/// has `data-secret`, the page encrypts them first.
pub fn use_uploads(element: String, most: usize, secret: bool) -> Signal<Vec<Sending>> {
    use_uploads_checked(element, most, secret, false, |_, _, _| None)
}

/// A picture that someone is choosing a part of, as the page calls it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cropping {
    pub key: u64,
    /// An animation: a part of it is a still picture.
    pub moves: bool,
}

/// For one picture of a certain shape. If the element has `data-crop`, it waits here until a part is chosen.
pub fn use_uploads_cropped(element: String, most: usize) -> (Signal<Vec<Sending>>, Signal<Option<Cropping>>) {
    let cropping = use_signal(|| None);
    (uploads(element, most, false, false, |_, _, _| None, Some(cropping)), cropping)
}

/// The window to choose that part in: `ratio` is its width by its height, and it is sent at most `width` wide.
#[component]
pub fn Crop(cropping: Signal<Option<Cropping>>, ratio: f64, width: u32) -> Element {
    let mut cropping = cropping;
    let Some(Cropping { key, moves }) = cropping() else { return rsx! {} };
    let id = format!("crop-{key}");
    use_page("crop", id.clone(), |_| {});
    // The page takes a moment to cut it out. The window stays until then, or one could go on without the picture.
    let mut cutting = use_signal(|| false);
    let mut cut = move |most: u32| {
        cutting.set(true);
        page::call("cropped", &[json!(key), json!(most)]);
    };
    rsx! {
        Dialog { title: "Choose the part to show", onclose: move |()| { page::call("unpick", &[json!(key)]); cropping.set(None); },
            div { id: "{id}", class: "body crop", "data-key": "{key}", "data-ratio": "{ratio}",
                canvas { tabindex: "0", role: "img", "aria-label": "Your picture. Drag it, or move it with the arrow keys. Plus and minus make it larger and smaller.", "data-focus": "true" }
                div { class: "row",
                    label { r#for: "{id}-zoom", "Size" }
                    input { id: "{id}-zoom", r#type: "range", min: "1", max: "8", step: "0.01", initial_value: "1" }
                    button { class: "wide", r#type: "button", "data-turn": "true", "Turn" }
                }
                if moves {
                    p { class: "quiet", "This picture moves. A part of it will stand still; as it is, it goes on moving." }
                }
                div { class: "row",
                    button { class: "link", r#type: "button", disabled: cutting(), onclick: move |_| cut(0), "Use it as it is" }
                    button { class: "main", r#type: "button", disabled: cutting(), onclick: move |_| cut(width), "Use this part" }
                }
            }
        }
    }
}

/// The most bytes a file may have here, or the file of a video. Nothing was said by a server that wasn't reached yet.
pub fn limit(app: App, video: bool) -> u64 {
    app.note(if video { "video limit" } else { "upload limit" }).and_then(|note| note.parse().ok()).filter(|most| *most > 0).unwrap_or(u64::MAX)
}

/// The same, but `refuse` says why a file isn't taken at all, from its size and what the page found out about it.
/// With `videos` an MP4 or WebM may be as large as a video of WATCH.
pub fn use_uploads_checked(element: String, most: usize, secret: bool, videos: bool, refuse: impl Fn(App, u64, &Value) -> Option<&'static str> + 'static) -> Signal<Vec<Sending>> {
    uploads(element, most, secret, videos, refuse, None)
}

fn uploads(element: String, most: usize, secret: bool, videos: bool, refuse: impl Fn(App, u64, &Value) -> Option<&'static str> + 'static, cropping: Option<Signal<Option<Cropping>>>) -> Signal<Vec<Sending>> {
    let app = use_app();
    let mut list: Signal<Vec<Sending>> = use_signal(Vec::new);
    use_page("attach", element, move |news| {
        if let Some(key) = news["crop"].as_u64() {
            if let Some(mut cropping) = cropping {
                // Another one was dropped meanwhile.
                if let Some(before) = cropping.replace(Some(Cropping { key, moves: news["moves"].as_bool().unwrap_or(false) })) {
                    page::call("unpick", &[json!(before.key)]);
                }
            }
            return;
        }
        if let Some(added) = news["add"].as_array() {
            // The part they chose is here, so its window can go.
            if let Some(mut cropping) = cropping.filter(|cropping| cropping.peek().is_some()) {
                cropping.set(None);
            }
            for one in added {
                let Some(key) = one["key"].as_u64() else { continue };
                if list.peek().len() >= most.min(MAX_FILES) {
                    app.say_bad(format!("At most {} at a time.", most.min(MAX_FILES)));
                    page::call("unpick", &[json!(key)]);
                    continue;
                }
                let size = one["size"].as_u64().unwrap_or(0);
                let name = one["name"].as_str().unwrap_or("").to_owned();
                if size == 0 {
                    app.say_bad(format!("{name} is empty."));
                    continue;
                }
                if let Some(why) = refuse(app, size, one) {
                    app.say_bad(why);
                    page::call("unpick", &[json!(key)]);
                    continue;
                }
                let side = |name: &str| one[name].as_u64().and_then(|side| u32::try_from(side).ok()).unwrap_or(0);
                let claim = (side("width"), side("height"));
                let kind = one["type"].as_str().unwrap_or("").to_owned();
                let duration = one["duration"].as_f64().unwrap_or(0.0);
                // It stays in the list, saying why it doesn't go.
                let large = size > limit(app, videos && is_playable(&kind));
                let failed = large.then(|| why(Code::TooLarge).to_owned());
                list.write().push(Sending { key, name, size, sent: 0, claim, kind, duration, voice: crate::host::from_json(&one["voice"]).ok(), closed: None, file: None, failed });
                // An encrypted one goes once the page is done with it.
                if !secret && !large {
                    spawn(start(app, list, key, size, claim));
                }
            }
            return;
        }
        let Some(key) = news["key"].as_u64() else { return };
        if news["closed"].is_object() {
            let Ok(Closed { kind, size, width, height, sealed, key: opens }) = crate::host::from_json(&news["closed"]) else { return };
            // One that is too large already says so.
            if list.peek().iter().any(|one| one.key == key && one.failed.is_some()) {
                return page::call("unpick", &[json!(key)]);
            }
            let shape = list.peek().iter().find(|one| one.key == key).map(|one| one.claim);
            let (width, height) = if width > 0 { (width, height) } else { shape.unwrap_or_default() };
            let file = File { kind, size, width, height, key: Some(opens), ..File::default() };
            change(list, key, |one| (one.size, one.closed) = (sealed, Some(file)));
            // The server is told nothing about its shape.
            spawn(start(app, list, key, sealed, (0, 0)));
        } else if let Some(sent) = news["sent"].as_u64() {
            change(list, key, |one| one.sent = sent);
        } else if news["done"].is_object() {
            let file: Option<File> = crate::host::from_json(&news["done"]).ok();
            change(list, key, |one| {
                one.file = file.map(|file| match one.closed.take() {
                    Some(closed) => File { media: file.media, name: one.name.clone(), ..closed },
                    None => File { name: one.name.clone(), ..file },
                }.spoken(one.voice.take()));
            });
        } else if news["failed"].is_string() {
            let code: Code = crate::host::from_json(&news["failed"]).unwrap_or(Code::ServerError);
            change(list, key, |one| one.failed = Some(why(code).into()));
        }
    });
    list
}
