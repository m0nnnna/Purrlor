//! Videos: how they look in a feed and in a grid, the player, and putting one on WATCH or changing it.
use std::rc::Rc;

use dioxus::prelude::*;
use purrlor_core::{Status, now, protocol::{Action, Answer, Audience, Feed, File, Id, MAX_TEXT, MAX_TITLE, Permission, Person, Post, Query, Shows, Video, VideoChange}};
use serde_json::json;

use crate::{
    card::Menu, nsfw::{self, Toggle, Warn, use_covers}, files::{self, Picture}, page::{self, use_page}, social::{To, Who, allowed, audience_name, audiences, called, profile_of, use_social, with_waiting},
    state::{App, Ask, At, Open, use_app}, ui::{Dialog, Field, Icon, Pick}, upload::{Chosen, Sending, limit, use_uploads, use_uploads_checked}, words,
};

/// The videos a video can be.
pub const PLAYABLE: &str = "video/mp4,video/webm";
pub const PICTURES: &str = "image/png,image/jpeg,image/gif,image/webp";

pub fn is_playable(kind: &str) -> bool {
    matches!(kind, "video/mp4" | "video/webm")
}

/// Why a video that is fine may still not play: the web view of Linux leaves MP4 to a package of its own.
pub fn unplayable(kind: &str) -> &'static str {
    if cfg!(all(target_os = "linux", feature = "desktop")) && kind == "video/mp4" {
        "This video can't be played here. On Linux, MP4 needs the package gstreamer1.0-libav."
    } else {
        "This video can't be played here."
    }
}

/// `1:05`, `1:00:00`
pub fn running(seconds: u32) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes}:{seconds:02}") }
}

pub fn views(count: i64) -> String {
    if count == 1 { "1 view".into() } else { format!("{count} views") }
}

/// The picture of a video, with its length on it. Its room is there before it is.
#[component]
pub fn Thumb(video: Video, #[props(default)] covered: bool, #[props(default)] warning: String) -> Element {
    if covered {
        return rsx! {
            span { class: "thumb",
                span { class: "no-cover", Icon { name: "eye-off" } if warning.is_empty() { b { "NSFW" } } else { b { class: "words", "{warning}" } } }
                span { class: "running", "{running(video.duration)}" }
            }
        };
    }
    rsx! { ThumbAt { key: "{video.thumbnail.media}", file: video.thumbnail.clone(), duration: video.duration } }
}

#[component]
fn ThumbAt(file: File, duration: u32) -> Element {
    let src = files::use_src(file.media.clone());
    let under = use_hook(|| files::blurred(&file.blur)).map(|blur| format!("background-image:url({blur})")).unwrap_or_default();
    rsx! {
        span { class: "thumb", style: "{under}",
            if let Some(src) = src() {
                img { src: "{src}&size=thumb", alt: "", decoding: "async", loading: "lazy" }
            }
            span { class: "running", "{running(duration)}" }
        }
    }
}

/// A video in a feed of posts: it opens the video's own page.
#[component]
pub fn InPost(id: Id, video: Video, covered: bool, warning: String) -> Element {
    rsx! {
        To { at: At::Post(id), class: "video-link",
            Thumb { video: video.clone(), covered, warning }
            b { "{video.title}" }
        }
    }
}

/// A video in a grid. `manage` is for one's own on one's profile.
#[component]
pub fn Tile(post: Rc<Post>, #[props(default)] manage: bool) -> Element {
    let app = use_app();
    let social = use_social();
    let waiting = (social.queue)();
    let Some(post) = with_waiting(&post, &waiting.waiting) else { return rsx! {} };
    let Some(video) = post.video.as_deref().cloned() else { return rsx! {} };
    let covered = use_covers().over(post.id, post.nsfw, app.account().is_some_and(|account| account.id == post.by.account));
    let at = At::Post(post.id);
    let ask = Ask { title: "Delete this video?".into(), text: "It is gone for everyone, with its comments, and can't be brought back.".into(), yes: "Delete it".into(), action: Action::PostDelete { post: post.id } };
    let edit = post.clone();
    rsx! {
        article { class: "video-card", "aria-label": "{video.title}",
            To { at: at.clone(), hidden: true, Thumb { video: video.clone(), covered, warning: post.warning.clone() } }
            div { class: "words",
                h3 { To { at, "{video.title}" } }
                Who { person: post.by.clone() }
                p { class: "quiet", "{views(video.views)} · {words::ago(post.at, now())}" }
            }
            if manage {
                Menu { label: "More", icon: "more",
                    button { r#type: "button", onclick: move |_| app.show(Open::EditVideo(edit.clone())), "Edit" }
                    button { class: "danger", r#type: "button", onclick: move |_| app.show(Open::Ask(ask.clone())), "Delete" }
                }
            }
        }
    }
}

// --- Playing ------------------------------------------------------------------------------------------------

/// The player of a video's page. The page sets where the video is (`page.js`, `player`): an address runs out, and
/// a new one must not start it over, so it is never drawn from here.
#[component]
pub fn Player(post: Id, video: Video, file: File) -> Element {
    let app = use_app();
    let addresses = use_context::<files::Addresses>();
    let id = use_hook(|| format!("player-{}", Id::new()));
    let poster = files::use_src(video.thumbnail.media.clone());
    let mut muted = use_signal(|| false);
    let mut broken = use_signal(|| false);
    let fetch = use_callback({
        let (id, media) = (id.clone(), file.media.clone());
        move |first: bool| {
            let (id, media) = (id.clone(), media.clone());
            spawn(async move {
                // The one there is will do, the first time.
                if first && let Some((url, until)) = addresses.known(&media).filter(|(_, until)| *until > now() + 5 * 60 * 1000) {
                    return page::call("source", &[json!(id), json!(url), json!(until)]);
                }
                let mut tries = 0;
                loop {
                    if let Some((url, until)) = addresses.again(app, &media).await {
                        return page::call("source", &[json!(id), json!(url), json!(until)]);
                    }
                    // Without a connection it waits for one.
                    if *app.status.peek() == Status::Online {
                        tries += 1;
                        if tries > 2 {
                            return broken.set(true);
                        }
                    }
                    purrlor_core::sleep(std::time::Duration::from_secs(3)).await;
                }
            });
        }
    });
    use_page("player", id.clone(), move |news| {
        if news["ready"] == true {
            fetch.call(true);
        } else if news["again"] == true {
            fetch.call(false);
        } else if news["seen"] == true {
            app.act(Action::PostView { post });
        } else if let Some(now) = news["muted"].as_bool() {
            muted.set(now);
        } else if news["broken"] == true {
            broken.set(true);
        }
    });
    let shape = if file.width > 0 && file.height > 0 { format!("aspect-ratio:{}/{}", file.width, file.height) } else { String::new() };
    let unmute = id.clone();
    rsx! {
        div { class: "watch-player",
            video { id: "{id}", style: "{shape}", controls: true, preload: "auto", "playsinline": "true", poster: poster().map(|src| format!("{src}&size=thumb")), "aria-label": "{video.title}" }
            if muted() {
                button { class: "sound-on", r#type: "button", onclick: move |_| { muted.set(false); page::call("sound", &[json!(unmute)]); }, Icon { name: "muted" } "Turn the sound on" }
            }
        }
        if broken() {
            p { class: "wrong", role: "alert", "{unplayable(&file.kind)}" }
        }
    }
}

/// Other videos of the same person.
#[component]
pub fn MoreFrom(person: Person, but: Id) -> Element {
    let app = use_app();
    let addresses = use_context::<files::Addresses>();
    let account = person.account;
    let found = use_resource(move || async move {
        if (app.status)() != Status::Online {
            return Vec::new();
        }
        match app.now() {
            Some(client) => match client.get(Query::Feed { feed: Feed::Person(account), before: None, files: false, videos: true, mine: false }).await {
                Ok(Answer::Feed { posts, files, .. }) => {
                    addresses.take(files);
                    posts.into_iter().filter(|post| post.id != but).take(6).map(Rc::new).collect()
                }
                _ => Vec::new(),
            },
            None => Vec::new(),
        }
    });
    let posts = found().unwrap_or_default();
    rsx! {
        if !posts.is_empty() {
            section { class: "more-from", "aria-label": "More videos from {called(&person)}",
                h3 { "More from " To { at: profile_of(app, &person), "{called(&person)}" } }
                div { class: "grid",
                    for post in posts {
                        Tile { key: "{post.id}", post }
                    }
                }
            }
        }
    }
}

// --- Putting one on WATCH -----------------------------------------------------------------------------------

/// A title as the server takes it: one line. Tabs and the like come along with what is pasted.
fn line(title: &str) -> String {
    title.chars().map(|letter| if letter.is_control() { ' ' } else { letter }).collect::<String>().trim().into()
}

/// What a video post says about its video.
pub fn part(title: &str, video: &Sending, thumbnail: File) -> Box<Video> {
    Box::new(Video { title: line(title), duration: video.duration.round().clamp(1.0, f64::from(u32::MAX)) as u32, thumbnail, views: 0 })
}

/// Why a file isn't taken as a video.
fn refused(app: App, size: u64, one: &serde_json::Value) -> Option<&'static str> {
    let kind = one["type"].as_str().unwrap_or("");
    if !is_playable(kind) {
        Some("Choose an MP4 or WebM video.")
    } else if size > limit(app, true) {
        Some("That video is too large for this server.")
    } else if one["width"].as_u64().unwrap_or(0) == 0 || one["duration"].as_f64().unwrap_or(0.0) <= 0.0 {
        Some(unplayable(kind))
    } else {
        None
    }
}

/// The pictures someone picked for a video, or the one the page took from it. One they picked counts for more.
fn thumbnail_of(list: &[Sending]) -> Option<usize> {
    list.iter().rposition(|one| one.name != "thumbnail.jpg").or_else(|| list.len().checked_sub(1))
}

/// The uploader of a video's picture: only one stays.
pub fn use_thumbnail(element: String) -> Signal<Vec<Sending>> {
    let app = use_app();
    let mut list = use_uploads(element, 3, false);
    use_effect(move || {
        let all = list.read().clone();
        if all.iter().any(|one| one.file.as_ref().is_some_and(|file| file.shown_as() != Shows::Picture)) {
            list.write().retain(|one| one.file.as_ref().is_none_or(|file| file.shown_as() == Shows::Picture));
            app.say_bad("That isn't a picture.");
            return;
        }
        if all.len() < 2 {
            return;
        }
        let Some(keep) = thumbnail_of(&all).map(|at| all[at].key) else { return };
        for one in all.iter().filter(|one| one.key != keep) {
            page::call("unpick", &[json!(one.key)]);
        }
        list.write().retain(|one| one.key == keep);
    });
    list
}

/// The picture a video will have, and a button for another one.
#[component]
pub fn ThumbChoice(element: String, list: Signal<Vec<Sending>>) -> Element {
    let one = list.read().last().cloned();
    rsx! {
        div { class: "row thumb-choice",
            match one.as_ref().and_then(|one| one.file.clone()) {
                Some(file) => rsx! { Picture { key: "{file.media}", file, wide: 160, high: 90 } },
                None => rsx! { span { class: "thumb waiting", role: "status", if let Some(why) = one.as_ref().and_then(|one| one.failed.clone()) { "{why}" } else if one.is_some() { "Sending…" } else { "No picture yet" } } },
            }
            button { class: "link", r#type: "button", "data-pick": "{element}", "data-accept": PICTURES, "data-one": "true", "Choose another picture" }
        }
    }
}

/// Says that changes aren't saved, when someone wants to leave a window that has some.
#[component]
fn Leaving(id: &'static str, onstay: EventHandler<()>) -> Element {
    let app = use_app();
    rsx! {
        div { id: "{id}", class: "row leaving", role: "alertdialog", "aria-label": "This isn't saved",
            span { "This isn't saved." }
            button { class: "wide", r#type: "button", onclick: move |_| onstay.call(()), "Keep editing" }
            button { class: "link danger", r#type: "button", onclick: move |_| app.close(), "Throw it away" }
        }
    }
}

/// A textarea that is filled once, and then only listened to.
#[component]
fn Description(id: &'static str, value: Signal<String>, label: &'static str) -> Element {
    let mut value = value;
    let first = use_hook(|| value.peek().clone());
    rsx! {
        div { class: "field",
            label { r#for: "{id}", "{label}" }
            textarea { id: "{id}", rows: 4, maxlength: MAX_TEXT as i64, initial_value: "{first}", oninput: move |event| value.set(event.value()) }
        }
    }
}

/// What a video is called by its file: without the ending and what stands for spaces.
pub fn title_of(file: &str) -> String {
    let name = file.rsplit_once('.').map_or(file, |(name, _)| name).replace('_', " ");
    name.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(MAX_TITLE).collect()
}

#[component]
pub fn Upload() -> Element {
    let app = use_app();
    let social = use_social();
    let title = use_signal(String::new);
    let text = use_signal(String::new);
    let mut chosen = use_signal(|| app.note("audience").and_then(|note| note.parse().ok()).unwrap_or(Audience::Public));
    let video = use_uploads_checked("upload-video".into(), 1, false, true, refused);
    let thumbnail = use_thumbnail("upload-thumb".into());
    // A picture is taken from a new video by itself.
    let mut stilled = use_hook(|| CopyValue::new(None::<u64>));
    let mut named = use_hook(|| CopyValue::new(String::new()));
    use_effect(move || {
        let Some((key, duration)) = video.read().first().map(|one| (one.key, one.duration)) else { return };
        if *stilled.peek() != Some(key) {
            stilled.set(Some(key));
            // What the file is called will do, until they write something better.
            let mut title = title;
            if title.peek().trim().is_empty() || *title.peek() == *named.peek() {
                let name = title_of(&video.peek()[0].name);
                named.set(name.clone());
                title.set(name);
            }
            page::call("still", &[json!(key), json!("upload-thumb"), json!(duration)]);
        }
    });
    let marked = use_signal(|| false);
    let warning = use_signal(|| None::<String>);
    let mut leaving = use_signal(|| false);
    let mut leave = move |()| {
        if (title.peek().is_empty() || *title.peek() == *named.peek()) && text.peek().is_empty() && video.peek().is_empty() {
            return app.close();
        }
        leaving.set(true);
        page::call("enter", &[json!("upload-leaving")]);
    };
    let options: Vec<Audience> = audiences(app).into_iter().filter(|to| allowed(app, *to, Permission::MessageFiles)).collect();
    let audience = [chosen(), Audience::OnlyMe].into_iter().find(|to| options.contains(to)).unwrap_or(Audience::OnlyMe);
    let names: Vec<(String, String)> = options.iter().map(|to| (to.to_string(), audience_name(app, *to))).collect();
    let file = video.read().first().and_then(|one| one.file.clone());
    let picture = thumbnail.read().last().and_then(|one| one.file.clone());
    let ready = file.is_some() && picture.is_some() && !title.read().trim().is_empty();
    let empty = video.read().is_empty();
    rsx! {
        Dialog { title: "Put a video on WATCH", wide: true, onclose: leave,
            div { class: "body social-window",
                if leaving() {
                    Leaving { id: "upload-leaving", onstay: move |()| leaving.set(false) }
                }
                form { class: "video-form",
                    onsubmit: move |event| {
                        event.prevent_default();
                        let (Some(one), Some(picture)) = (video.peek().first().cloned(), thumbnail.peek().last().and_then(|one| one.file.clone())) else { return };
                        let Some(file) = one.file.clone() else { return };
                        if title.peek().trim().is_empty() || nsfw::lacks(app, warning.peek().as_deref()) {
                            return;
                        }
                        social.act(app, Action::PostCreate { post: Id::new(), audience, text: text.peek().trim().to_owned(), files: vec![file], repost: None, video: Some(part(&title.peek(), &one, picture)), nsfw: *marked.peek(), warning: nsfw::warned(warning.peek().as_deref()) });
                        app.close();
                        app.say(if *app.status.peek() == Status::Online { "Added." } else { "It is added when you're back." });
                    },
                    div { id: "upload-video", class: "choose drop",
                        if empty {
                            button { class: "wide", r#type: "button", "data-pick": "upload-video", "data-accept": PLAYABLE, "data-one": "true", Icon { name: "upload" } "Choose an MP4 or WebM" }
                        }
                        Chosen { files: video }
                    }
                    Field { label: "Title", value: title, most: MAX_TITLE as i64, focus: true }
                    Description { id: "upload-about", value: text, label: "Description" }
                    div { class: "row covers", Toggle { on: marked } Warn { text: warning } }
                    div { id: "upload-thumb",
                        if !empty {
                            ThumbChoice { element: "upload-thumb", list: thumbnail }
                        }
                    }
                    Pick {
                        label: "Who sees it", inline: true, at: audience.to_string(), options: names,
                        onpick: move |to: String| {
                            app.set_note("audience", &to);
                            let Ok(to) = to.parse();
                            chosen.set(to);
                        },
                    }
                    div { class: "row",
                        button { class: "link", r#type: "button", onclick: move |_| leave(()), "Cancel" }
                        button { class: "main", disabled: !ready, "Post" }
                    }
                }
            }
        }
    }
}

#[component]
pub fn Edit(post: Rc<Post>) -> Element {
    let app = use_app();
    let social = use_social();
    let Some(video) = post.video.as_deref().cloned() else { return rsx! {} };
    let title = use_signal(|| video.title.clone());
    let text = use_signal(|| post.text.clone());
    let thumbnail = use_thumbnail("edit-thumb".into());
    // What a moderator marked stays so.
    let may_mark = !post.nsfw_forced;
    let (was, warned) = nsfw::cover_of(&post);
    let marked = use_signal(|| was);
    let warning = use_signal(|| warned.clone());
    let changed = {
        let (old_title, old_text) = (video.title.clone(), post.text.clone());
        move || *title.peek() != old_title || *text.peek() != old_text || *marked.peek() != was || *warning.peek() != warned || !thumbnail.peek().is_empty()
    };
    let mut leaving = use_signal(|| false);
    let dirty = changed.clone();
    let leave = use_callback(move |()| {
        if !dirty() {
            return app.close();
        }
        leaving.set(true);
        page::call("enter", &[json!("edit-leaving")]);
    });
    let (id, old_title, old_text) = (post.id, video.title.clone(), post.text.clone());
    let shown = video.thumbnail.clone();
    let waiting = thumbnail.read().iter().any(|one| one.file.is_none());
    rsx! {
        Dialog { title: "Change the video", wide: true, onclose: move |()| leave.call(()),
            div { class: "body social-window",
                if leaving() {
                    Leaving { id: "edit-leaving", onstay: move |()| leaving.set(false) }
                }
                form { class: "video-form",
                    onsubmit: move |event| {
                        event.prevent_default();
                        let (new_title, new_text) = (line(&title.peek()), text.peek().trim().to_owned());
                        if new_title.is_empty() {
                            return app.say("It needs a title.");
                        }
                        if nsfw::lacks(app, warning.peek().as_deref()) {
                            return;
                        }
                        let changes = nsfw::recover(&post, *marked.peek(), warning.peek().as_deref());
                        changes.into_iter().for_each(|change| social.act(app, change));
                        let thumbnail = thumbnail.peek().last().and_then(|one| one.file.clone());
                        if new_title != old_title || new_text != old_text || thumbnail.is_some() {
                            let change = VideoChange { title: (new_title != old_title).then_some(new_title), thumbnail };
                            social.act(app, Action::PostEdit { post: id, text: new_text, video: Some(Box::new(change)) });
                        }
                        app.close();
                    },
                    Field { label: "Title", value: title, most: MAX_TITLE as i64, focus: true }
                    Description { id: "edit-about", value: text, label: "Description" }
                    div { class: "row covers",
                        if may_mark {
                            Toggle { on: marked }
                        }
                        Warn { text: warning }
                    }
                    div { id: "edit-thumb",
                        if thumbnail.read().is_empty() {
                            div { class: "row thumb-choice",
                                Picture { file: shown, wide: 160, high: 90 }
                                button { class: "link", r#type: "button", "data-pick": "edit-thumb", "data-accept": PICTURES, "data-one": "true", "Choose another picture" }
                            }
                        } else {
                            ThumbChoice { element: "edit-thumb", list: thumbnail }
                        }
                    }
                    div { class: "row",
                        button { class: "link", r#type: "button", onclick: move |_| leave.call(()), "Cancel" }
                        button { class: "main", disabled: waiting, "Save" }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_of_videos() {
        assert_eq!([0, 65, 3600, 36_610].map(running), ["0:00", "1:05", "1:00:00", "10:10:10"]);
        assert_eq!(line("\tA\tcat \n"), "A cat");
        assert_eq!([title_of("my_cat__2026.final.mp4"), title_of(".mp4")], ["my cat 2026.final", ""]);
        assert_eq!([views(0), views(1), views(2)], ["0 views", "1 view", "2 views"]);
    }
}
