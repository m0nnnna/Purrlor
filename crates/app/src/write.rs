//! The boxes that posts and comments are written and changed in.
use std::{collections::BTreeMap, rc::Rc};

use dioxus::prelude::*;
use purrlor_core::{protocol::{Action, Audience, File, Id, MAX_POST_FILES, MAX_TEXT, MAX_TITLE, Permission, Post, Remark, Shows, Tagged}, text};
use serde_json::{Value, json};

use crate::{
    chat::done, emotes::{Emotes, Picker}, later::{Later, What}, mentions, nsfw::{self, Toggle, Warn}, page, social::{allowed, audience_name, audiences, timed_out, use_social},
    state::{App, use_app}, suggest::{OFFERED, Suggestions, use_suggest}, tags::Tagger, ui::{Field, Icon, Pick}, upload::{Chosen, Sending, limit, use_uploads_checked},
    video::{ThumbChoice, is_playable, part, use_thumbnail},
};

/// What can go on WATCH: one video alone, whose length is known.
fn watchable(attached: &[Sending]) -> Option<Sending> {
    match attached {
        [one] if is_playable(&one.kind) && one.duration > 0.0 => Some(one.clone()),
        _ => None,
    }
}

/// What a video is called if nobody says: the first line of the post, or else its file without the ending.
fn title_of(text: &str, file: &str) -> String {
    let words = purrlor_core::protocol::text::plain_post(text);
    let named = || file.rsplit_once('.').map_or(file, |(name, _)| name).replace(['_', '-'], " ");
    let title = words.lines().map(str::trim).find(|line| !line.is_empty()).map_or_else(named, str::to_owned);
    let title: String = title.trim().chars().take(MAX_TITLE).collect();
    if title.is_empty() { "A video".into() } else { title }
}

/// Keys of the files a draft brought back. The page counts up from one.
const KEPT_KEY: u64 = 1 << 62;

/// The emotes of one Space, or of all of theirs, and those for everyone. Of two with one name the Space's is meant.
pub fn emotes_of(app: App, space: Option<Id>) -> Vec<purrlor_core::protocol::Emote> {
    let mut all = app.look(|store| {
        let spaces = match space {
            Some(space) => vec![space],
            None => store.spaces()?.into_iter().map(|space| space.id).collect(),
        };
        spaces.into_iter().try_fold(Vec::new(), |mut all, space| {
            all.extend(store.emotes(space)?);
            Ok(all)
        })
    });
    let names: std::collections::HashSet<String> = all.iter().map(|emote: &purrlor_core::protocol::Emote| emote.name.clone()).collect();
    all.extend(app.everyone.read().emotes.iter().filter(|emote| !names.contains(&emote.name)).cloned());
    all
}

/// Text, files and the buttons under them. `space` is whose members and emotes are offered. `onsend` says whether
/// it took what was written.
#[component]
pub fn Writer(
    id: String,
    /// The name the draft is kept under.
    draft: String,
    label: String,
    most: usize,
    attach: bool,
    space: Option<Id>,
    #[props(default)] enter: bool,
    #[props(default)] focus: bool,
    /// It can be sent with nothing in it.
    #[props(default)] empty: bool,
    button: &'static str,
    onsend: Callback<(String, Vec<File>), bool>,
    /// A video of the post may be as large as a video of WATCH.
    #[props(default)]
    videos: bool,
    /// Links in it will show what they lead to.
    #[props(default)]
    links: bool,
    /// Told what is attached.
    onfiles: Option<EventHandler<Vec<Sending>>>,
    children: Element,
) -> Element {
    let app = use_app();
    let social = use_social();
    let kept: Value = use_hook(|| app.note(&draft).and_then(|note| serde_json::from_str(&note).ok()).unwrap_or_default());
    let first = use_hook(|| kept["text"].as_str().unwrap_or_default().to_owned());
    let mut text = use_signal(|| first.clone());
    let mut bare = use_signal(Vec::<String>::new);
    let field = format!("{id}-text");
    let emotes = use_memo(use_reactive!(|space| emotes_of(app, space)));
    use_context_provider(|| Emotes(emotes));
    let mut files = use_uploads_checked(id.clone(), MAX_POST_FILES, false, videos, |_, _, _| None);
    use_hook(|| {
        let had: Vec<File> = crate::host::from_json(&kept["files"]).unwrap_or_default();
        files.write().extend(had.into_iter().enumerate().map(|(at, file)| Sending::kept(KEPT_KEY + at as u64, file)));
    });
    let keep = use_callback({
        let draft = draft.clone();
        move |()| {
            let sent: Vec<File> = files.peek().iter().filter_map(|one| one.file.clone()).collect();
            let all = if text.peek().is_empty() && sent.is_empty() { String::new() } else { json!({ "text": *text.peek(), "files": sent }).to_string() };
            app.set_note(&draft, &all);
        }
    });
    use_effect(move || {
        // Posts and comments show pictures and videos, and nothing else.
        let wrong = |one: &Sending| one.file.as_ref().is_some_and(|file| !matches!(file.shown_as(), Shows::Picture | Shows::Video));
        if files.read().iter().any(wrong) {
            files.write().retain(|one| !wrong(one));
            app.say_bad("Only pictures and videos can go with it.");
        }
        if let Some(onfiles) = onfiles {
            onfiles.call(files.read().clone());
        }
        keep.call(());
    });
    use_effect({
        let field = field.clone();
        move || if focus { page::opened(&field) } else { page::call("grow", &[json!(field)]) }
    });
    // Whom one may mean: the Space's people, or else those they follow and those of all their Spaces. Each by full name, with
    // what the Space calls them, and with all of it what they are called.
    let around = move || {
        let crowd = space.map(|space| app.crowd(space)).unwrap_or_default();
        let called = if space.is_some() { crowd.1.clone() } else { app.names() };
        let mut names: BTreeMap<String, String> = crowd.0.values().map(|member| (member.name.clone(), member.nick.clone())).collect();
        if let (None, Some(client)) = (space, app.now()) {
            // Outside of a Space nobody is called what one of them calls them.
            let spaces = client.store(|store| store.spaces()).unwrap_or_default();
            names.extend(spaces.into_iter().flat_map(|space| client.members(space.id)).map(|member| (member.name, String::new())));
            names.extend(social.follows.read().iter().flat_map(|follows| &follows.people).map(|person| (person.name.clone(), String::new())));
        }
        (names, called)
    };
    let find = move |begun: &str, me: &str| {
        app.changed();
        let (names, called) = around();
        mentions::people(begun, names.iter().filter(|(name, _)| *name != me).map(|(name, nick)| (name.as_str(), nick.as_str())), &called, OFFERED)
    };
    let send = use_callback({
        let field = field.clone();
        move |()| {
            if files.peek().iter().any(|one| one.file.is_none()) {
                return app.say("Wait for the files, or remove them.");
            }
            let mut now = text.peek().trim().to_owned();
            if now.contains('@') {
                let (names, called) = around();
                now = text::with_people(&now, names.iter().map(|(name, nick)| (name.as_str(), nick.as_str())), &called, &[]);
            }
            let now = text::without_embeds(&text::with_emotes(&now, &emotes.peek()), &bare.peek());
            let sent: Vec<File> = files.peek().iter().filter_map(|one| one.file.clone()).collect();
            if (now.is_empty() && sent.is_empty() && !empty) || now.chars().count() > most || !onsend.call((now, sent)) {
                return;
            }
            files.write().clear();
            bare.write().clear();
            text.set(String::new());
            keep.call(());
            page::call("put", &[json!(field), json!("")]);
            page::call("grow", &[json!(field)]);
        }
    });

    // Whom they follow is only asked for once someone writes an `@` where that helps.
    let addresses = use_context::<crate::files::Addresses>();
    use_effect(move || {
        if space.is_none() && text.read().contains('@') {
            social.load_follows(app, addresses);
        }
    });
    let mut tagging = use_signal(|| None::<u64>);
    let suggest = use_suggest(&field, text, move |begun| find(begun, &app.account().map(|me| me.name).unwrap_or_default()), |_| vec![]);

    let left = most as i64 - text.read().chars().count() as i64;
    let waiting = files.read().iter().any(|one| one.file.is_none());
    let nothing = text.read().trim().is_empty() && files.read().is_empty() && !empty;
    rsx! {
        form { id: "{id}", class: "writer", onsubmit: move |event| { event.prevent_default(); send.call(()); },
            div { class: "box",
                textarea { id: "{field}", rows: 1, placeholder: "{label}", "aria-label": "{label}", "aria-keyshortcuts": if field.starts_with("post-") { "N" }, autocomplete: "off", initial_value: "{first}", "aria-activedescendant": suggest.active(),
                    oninput: {
                        let field = field.clone();
                        move |event: FormEvent| {
                            suggest.input(event.value());
                            keep.call(());
                            page::call("grow", &[json!(field)]);
                        }
                    },
                    onkeydown: move |event: KeyboardEvent| {
                        if suggest.key(&event, (app.narrow)()) {
                            return;
                        }
                        // In a post Enter is a new line, and Ctrl+Enter sends it.
                        if done(&event, (app.narrow)()) && (enter || event.modifiers().ctrl() || event.modifiers().meta()) {
                            event.prevent_default();
                            send.call(());
                        }
                    },
                }
                Picker { field: field.clone() }
            }
            Suggestions { of: suggest }
            if links && text.read().contains("://") {
                Later { what: What::InPost(text, bare) }
            }
            Chosen { files, ontag: move |key| { social.load_follows(app, addresses); tagging.set(Some(key)); } }
            div { class: "under",
                if attach {
                    button { class: "tool", r#type: "button", title: "Add pictures or videos", "aria-label": "Add pictures or videos", "data-pick": "{id}", "data-accept": "image/png,image/jpeg,image/gif,image/webp,video/mp4,video/webm,video/ogg", Icon { name: "attach" } }
                }
                {children}
                if left < 500 {
                    small { class: if left < 0 { "left over" } else { "left" }, "{left}" }
                }
                button { class: "main", disabled: nothing || waiting || left < 0, "{button}" }
            }
        }
        if let Some((key, file)) = tagging().and_then(|key| Some((key, files.read().iter().find(|one| one.key == key)?.file.clone()?))) {
            Tagger { key: "{key}", file, offers: move |begun: String| find(&begun, ""), onclose: move |()| tagging.set(None),
                onchange: move |people: Vec<Tagged>| if let Some(file) = files.write().iter_mut().find(|one| one.key == key).and_then(|one| one.file.as_mut()) {
                    file.people = people;
                },
            }
        }
    }
}

/// The box for a new post. In a Space's feed it posts there, and `repost` or `remark` is shown inside it.
#[component]
pub fn Compose(#[props(default)] space: Option<Id>, repost: Option<Rc<Post>>, remark: Option<Rc<Remark>>, onsent: Option<EventHandler<()>>) -> Element {
    let app = use_app();
    let social = use_social();
    let of = remark.as_ref().map(|remark| (remark.post, remark.comment.id));
    let original = repost.as_ref().map(|post| (post.id, post.audience)).or(remark.as_ref().map(|remark| (remark.comment.id, remark.audience)));
    let open = repost.as_ref().is_some_and(|post| post.open.is_some()) || remark.as_ref().is_some_and(|remark| remark.open);
    let mut options = audiences(app);
    if let Some((_, audience)) = original {
        options.retain(|to| to.may_repost_open(audience, open));
    }
    let mut chosen = use_signal(|| {
        match (space, original) {
            (Some(space), _) => Audience::Space(space),
            (_, Some((_, Audience::Space(space)))) => Audience::Space(space),
            _ => app.note("audience").and_then(|note| note.parse().ok()).unwrap_or(Audience::Public),
        }
    });
    // For a Space they have left, or one where a repost can't go, it falls to fewer people and never to more.
    let next = if chosen() == Audience::Public || (open && matches!(chosen(), Audience::Space(_))) { Audience::SignedIn } else { Audience::OnlyMe };
    let audience = [chosen(), next, Audience::OnlyMe].into_iter().find(|to| options.contains(to)).or(options.first().copied()).unwrap_or(Audience::OnlyMe);
    // One video alone can go on WATCH too, which asks for a title and nothing else.
    let mut attached = use_signal(Vec::<Sending>::new);
    // What was chosen the last time is so again.
    let mut watched = use_signal(|| app.note("watch too").is_some_and(|note| !note.is_empty()));
    let mut marked = use_signal(|| false);
    let id = match (space, original) {
        (_, Some((post, _))) => format!("repost-{post}"),
        (Some(space), _) => format!("post-in-{space}"),
        _ => "post-new".into(),
    };
    // Kept with the text, or what was begun with a warning could go out without it.
    let kept = use_hook(|| format!("draft warning {id}"));
    let mut warning = use_signal(|| app.note(&kept).filter(|warning| !warning.is_empty()));
    use_effect(move || {
        let now = warning.read().clone().unwrap_or_default();
        if app.note(&kept).unwrap_or_default() != now {
            app.set_note(&kept, &now);
        }
    });
    let mut title = use_signal(String::new);
    let thumb = use_hook(|| format!("watch-thumb-{}", Id::new()));
    let mut thumbnail = use_thumbnail(thumb.clone());
    let one = original.is_none().then(|| watchable(&attached.read())).flatten();
    let mut stilled = use_hook(|| CopyValue::new(None::<u64>));
    use_effect({
        let thumb = thumb.clone();
        move || {
            let video = watchable(&attached.read()).filter(|_| watched()).map(|one| (one.key, one.duration));
            // Another video has another picture.
            if *stilled.peek() != video.map(|(key, _)| key) {
                stilled.set(video.map(|(key, _)| key));
                for one in thumbnail.peek().iter() {
                    page::call("unpick", &[json!(one.key)]);
                }
                if !thumbnail.peek().is_empty() {
                    thumbnail.write().clear();
                }
                if let Some((key, duration)) = video {
                    page::call("still", &[json!(key), json!(thumb), json!(duration)]);
                }
            }
        }
    });
    let send = use_callback(move |(text, files): (String, Vec<File>)| {
        if !files.is_empty() && !allowed(app, audience, Permission::MessageFiles) {
            app.say_bad("You can't attach files there.");
            return false;
        }
        if nsfw::lacks(app, warning.peek().as_deref()) {
            return false;
        }
        let one = watchable(&attached.peek()).filter(|_| *watched.peek());
        let video = match one {
            Some(one) => {
                let named = Some(title.peek().trim().to_owned()).filter(|title| !title.is_empty()).unwrap_or_else(|| title_of(&text, &one.name));
                let Some(picture) = thumbnail.peek().last().and_then(|one| one.file.clone()) else {
                    app.say("Wait for its picture, or choose one.");
                    return false;
                };
                Some(part(&named, &one, picture))
            }
            None if files.iter().any(|file| file.size > limit(app, false)) => {
                app.say_bad("That video is too large for a post. Put it on WATCH too, which takes larger ones.");
                return false;
            }
            None => None,
        };
        let (post, nsfw, warning) = (Id::new(), marked.replace(false), nsfw::warned(warning.replace(None).as_deref()));
        social.act(app, match of {
            Some((of, comment)) => Action::CommentRepost { post, of, comment, audience, text, files, nsfw, warning },
            None => Action::PostCreate { post, audience, text, files, repost: original.map(|(post, _)| post), video, nsfw, warning },
        });
        title.set(String::new());
        if let Some(onsent) = onsent {
            onsent.call(());
        }
        true
    });
    if let Some(space) = space {
        if let Some(until) = timed_out(app, Audience::Space(space)) {
            return rsx! { p { class: "quiet closed", "{until}" } };
        }
        if !allowed(app, Audience::Space(space), Permission::PostCreate) {
            return rsx! { p { class: "quiet closed", "You can read here, but not post." } };
        }
    }
    let attach = allowed(app, audience, Permission::MessageFiles);
    let names: Vec<(String, String)> = options.iter().map(|to| (to.to_string(), audience_name(app, *to))).collect();
    let inside = match audience {
        Audience::Space(space) => Some(space),
        _ => None,
    };
    rsx! {
        Writer {
            id: id.clone(), draft: format!("draft {id}"), label: if original.is_some() { "Add your words" } else { "Write a post" }, most: MAX_TEXT, attach, space: inside,
            focus: original.is_some(), button: "Post", onsend: send, videos: original.is_none(), links: true,
            onfiles: move |now: Vec<Sending>| {
                if *attached.peek() != now {
                    if watchable(&now).is_none() && !title.peek().is_empty() {
                        title.set(String::new());
                    }
                    attached.set(now);
                }
            },
            Toggle { on: marked }
            Warn { text: warning }
            if audience == Audience::Public && original.is_none() {
                p { class: "quiet reach", "Anyone on the web can see this, even without signing in." }
            }
            if audience == Audience::SignedIn && original.is_none() {
                p { class: "quiet reach", "For everyone with an account, here or on another Purrlor server. Not for the rest of the web." }
            }
            if inside.is_some_and(|space| app.place(space).is_some_and(|there| there.space.open)) {
                p { class: "quiet reach", "This Space shows its posts to everyone with an account, here or on another Purrlor server." }
            }
            div { id: "{thumb}", class: "on-watch",
                if one.is_some() {
                    label { class: "check",
                        input { r#type: "checkbox", checked: watched(), onchange: move |event| { watched.set(event.checked()); app.set_note("watch too", if event.checked() { "on" } else { "" }); } }
                        "Put it on WATCH too"
                    }
                    if watched() {
                        Field { label: "Title", value: title, most: MAX_TITLE as i64, placeholder: "The first line of your post, or the file’s name" }
                        ThumbChoice { element: thumb.clone(), list: thumbnail }
                    }
                }
            }
            if space.is_none() {
                Pick {
                    label: "Who sees it", inline: true, at: audience.to_string(), options: names,
                    onpick: move |to: String| {
                        app.set_note("audience", &to);
                        let Ok(to) = to.parse();
                        chosen.set(to);
                    },
                }
                if audience == Audience::Followers {
                    small { class: "hint", "Anyone can follow you without asking, so this isn't private." }
                }
            }
        }
    }
}

/// A post or a comment being changed, and whether it is marked if that can be changed too.
#[component]
pub fn Edit(id: String, text: String, most: usize, empty: bool, mark: Option<Signal<bool>>, #[props(default)] warning: Option<Signal<Option<String>>>, onsave: EventHandler<String>, oncancel: EventHandler<()>) -> Element {
    let app = use_app();
    let emotes = use_memo(move || emotes_of(app, None));
    let first = use_hook(|| text::without_emotes(&text, &emotes.peek()));
    let mut now = use_signal(|| first.clone());
    let save = use_callback(move |()| {
        let new = text::with_emotes(now.peek().trim(), &emotes.peek());
        if (new.is_empty() && !empty) || new.chars().count() > most {
            return app.say("That is too short or too long.");
        }
        onsave.call(new);
    });
    use_effect({
        let id = id.clone();
        move || page::opened(&id)
    });
    rsx! {
        div { class: "editor",
            textarea { id: "{id}", rows: 1, "aria-label": "Change the text", initial_value: "{first}",
                oninput: {
                    let id = id.clone();
                    move |event: FormEvent| { now.set(event.value()); page::call("grow", &[json!(id)]); }
                },
                onkeydown: move |event| {
                    if event.key() == Key::Escape {
                        oncancel.call(());
                    } else if event.key() == Key::Enter && (event.modifiers().ctrl() || event.modifiers().meta()) {
                        event.prevent_default();
                        save.call(());
                    }
                },
            }
            div { class: "row",
                if let Some(mark) = mark {
                    Toggle { on: mark }
                }
                if let Some(text) = warning {
                    Warn { text }
                }
                button { class: "link", r#type: "button", onclick: move |_| oncancel.call(()), "Cancel" }
                button { class: "link", r#type: "button", onclick: move |_| save.call(()), "Save" }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::title_of;

    #[test]
    fn a_video_has_a_title() {
        assert_eq!(title_of("\n# A **nap**\nand more", "a.mp4"), "A nap");
        assert_eq!((title_of("", "my_long-nap.v2.mp4"), title_of(" ", ".mp4")), ("my long nap.v2".into(), "A video".into()));
        assert_eq!(title_of(&"é".repeat(500), "").chars().count(), super::MAX_TITLE);
    }
}
