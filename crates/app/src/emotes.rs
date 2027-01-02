//! A Space's own emotes: drawing them, choosing one, and looking after them.
use dioxus::prelude::*;
use purrlor_core::protocol::{Action, Emote, Id, MAX_EMOTE_NAME, MAX_EMOTE_SIZE, MAX_EMOTES, Used, hash_of, is_emote_name};
use serde_json::json;

use crate::{files::use_src, page::{self, use_page}, social::home, state::{App, use_app}, ui::{Field, Icon, Pick, Tabs}, upload::use_uploads};

/// The emotes of the Space on the screen.
#[derive(Clone, Copy)]
pub struct Emotes(pub Memo<Vec<Emote>>);

/// An emote by its file, which stays the same when it is renamed. One that was deleted is its name between
/// colons. It takes the same room before and after it has come.
#[component]
pub fn Drawn(name: String, hash: String) -> Element {
    let (app, emotes) = (use_app(), try_use_context::<Emotes>());
    let is_it = |emote: &&Emote| hash_of(&emote.media) == hash;
    let found = emotes.and_then(|emotes| emotes.0.read().iter().find(is_it).cloned()).or_else(|| app.everyone.read().emotes.iter().find(is_it).cloned());
    match found {
        Some(emote) => rsx! { Image { key: "{emote.media}", emote } },
        None => rsx! { Unknown { key: "{hash}", name, hash } },
    }
}

/// One that was deleted, or that someone has just begun to share.
#[component]
fn Unknown(name: String, hash: String) -> Element {
    let app = use_app();
    use_effect(move || crate::everyone::missing(app, &hash));
    rsx! { ":{name}:" }
}

#[component]
pub fn Image(emote: Emote) -> Element {
    let src = use_src(emote.media.clone());
    let name = format!(":{}:", emote.name);
    rsx! {
        span { class: "emote", title: "{name}",
            if let Some(src) = src() {
                img { src: "{src}", alt: "{name}", decoding: "async" }
            }
        }
    }
}

/// How many of those used lately are offered first.
const RECENT: usize = 14;

/// What this person used lately: emoji, and emotes as `:name:`.
fn recent(app: App) -> Vec<String> {
    app.note("emoji").unwrap_or_default().split_whitespace().map(str::to_owned).collect()
}

fn used(app: App, what: &str) {
    let mut all = recent(app);
    all.retain(|one| one != what);
    all.insert(0, what.to_owned());
    all.truncate(RECENT);
    app.set_note("emoji", &all.join(" "));
}

/// Where emotes come from, each with its own: the Spaces first, then this server, then the others.
fn by_source(app: App, all: Vec<Emote>) -> Vec<(String, Vec<Emote>)> {
    let spaces = app.look(|store| store.spaces()?.into_iter().map(|space| Ok((space.name, store.emotes(space.id)?))).collect::<Result<Vec<_>, purrlor_core::Broken>>());
    let (everyone, home) = (app.everyone.read(), home(app));
    let mut groups: Vec<(String, Vec<Emote>)> = spaces.iter().map(|(name, _)| (name.clone(), vec![])).collect();
    groups.push(("For everyone".into(), vec![]));
    let ours = groups.len() - 1;
    for emote in all {
        let at = spaces.iter().position(|(_, theirs)| theirs.iter().any(|one| one.id == emote.id)).unwrap_or_else(|| {
            let server = everyone.server(emote.id).filter(|server| *server != home).map(|server| format!("From {server}"));
            let Some(name) = server else { return ours };
            groups.iter().skip(ours).position(|(there, _)| *there == name).map_or_else(|| {
                groups.push((name, vec![]));
                groups.len() - 1
            }, |at| at + ours)
        });
        groups[at].1.push(emote);
    }
    groups.retain(|(_, emotes)| !emotes.is_empty());
    groups
}

/// Every emoji, and the emotes and stickers of this Space. What is chosen is an emoji or `:name:`.
#[component]
pub fn Choices(id: String, onpick: EventHandler<String>, #[props(default)] onsticker: Option<EventHandler<Emote>>) -> Element {
    let app = use_app();
    let emotes = use_context::<Emotes>().0;
    let (small, large): (Vec<Emote>, Vec<Emote>) = (emotes.read().iter().filter(|emote| emote.used.as_emote()).cloned().collect(), emotes.read().iter().filter(|emote| emote.used.as_sticker()).cloned().collect());
    let at = use_signal(|| if app.note("emoji tab").as_deref() == Some("Emotes") { "Emotes" } else { "Emoji" });
    let mut tabs = vec!["Emoji"];
    tabs.extend((!small.is_empty()).then_some("Emotes"));
    tabs.extend((onsticker.is_some() && !large.is_empty()).then_some("Stickers"));
    let now = if tabs.contains(&at()) { at() } else { "Emoji" };
    let mut words = use_signal(String::new);
    let wanted = words().trim().trim_matches(':').to_lowercase();
    use_effect(move || app.set_note("emoji tab", at()));
    // Those of another Space aren't to be had here.
    let lately: Vec<(String, Option<Emote>)> = use_hook(|| recent(app)).into_iter().filter_map(|what| match what.strip_prefix(':').and_then(|rest| rest.strip_suffix(':')) {
        Some(name) => small.iter().find(|emote| emote.name == name).map(|emote| (what.clone(), Some(emote.clone()))),
        None => Some((what, None)),
    }).collect();
    let pick = use_callback(move |what: String| {
        used(app, &what);
        onpick.call(what);
    });
    rsx! {
        if tabs.len() > 1 {
            Tabs { names: tabs, at }
        }
        if !lately.is_empty() && now != "Stickers" && (now != "Emotes" || wanted.is_empty()) {
            div { class: "choices lately", role: "group", "aria-label": "Used lately",
                for (what, emote) in lately {
                    button { key: "{what}", r#type: "button", title: "{what}", "aria-label": "{what}", onclick: { let what = what.clone(); move |_| pick.call(what.clone()) },
                        if let Some(emote) = emote { Image { emote } } else { "{what}" }
                    }
                }
            }
        }
        match now {
            "Emotes" => rsx! {
                input { r#type: "search", placeholder: "Search emotes", "aria-label": "Search emotes", value: "{words}", oninput: move |event| words.set(event.value()) }
                Sourced { all: small.into_iter().filter(|emote| emote.name.to_lowercase().contains(&wanted)).collect::<Vec<_>>(), none: "No emotes match that.", label: "Emotes", onpick: move |emote: Emote| pick.call(format!(":{}:", emote.name)) }
            },
            "Stickers" => rsx! {
                Sourced { all: large, none: "", label: "Stickers", class: "stickers", onpick: move |emote| if let Some(onsticker) = onsticker { onsticker.call(emote) } }
            },
            _ => rsx! { AllEmoji { id, onpick: pick } },
        }
    }
}

/// Emotes or stickers to choose from, under where they come from if that is more than one place.
#[component]
fn Sourced(all: Vec<Emote>, none: &'static str, label: &'static str, #[props(default)] class: &'static str, onpick: EventHandler<Emote>) -> Element {
    let groups = by_source(use_app(), all);
    let named = groups.len() > 1;
    rsx! {
        div { class: "choices sourced {class}", role: "group", "aria-label": label,
            if groups.is_empty() {
                p { class: "quiet", "{none}" }
            }
            for (name, emotes) in groups {
                if named {
                    h4 { key: "{name}", "{name}" }
                }
                for emote in emotes {
                    button { key: "{emote.id}", r#type: "button", title: ":{emote.name}:", "aria-label": if class.is_empty() { "{emote.name}" } else { "Send {emote.name}" },
                        onclick: { let emote = emote.clone(); move |_| onpick.call(emote.clone()) },
                        Image { emote: emote.clone() }
                    }
                }
            }
        }
    }
}

/// The page draws them: there are almost two thousand.
#[component]
fn AllEmoji(id: String, onpick: Callback<String>) -> Element {
    let app = use_app();
    let id = format!("{id}-emoji");
    use_page("emoji", id.clone(), move |news| match news["emoji"].as_str() {
        Some(emoji) => onpick.call(emoji.to_owned()),
        None => app.say_bad("The emoji couldn't be fetched."),
    });
    rsx! { div { id, class: "emoji-box" } }
}

/// The button in the box that opens the emoji and emotes to choose from.
#[component]
pub fn Picker(field: String, #[props(default)] onsticker: Option<EventHandler<Emote>>) -> Element {
    let mut open = use_signal(|| false);
    let sticker = onsticker.map(|onsticker| EventHandler::new(move |emote| {
        open.set(false);
        onsticker.call(emote);
    }));
    rsx! {
        button { class: "tool", r#type: "button", "aria-label": "Emoji", title: "Emoji", "aria-expanded": if open() { "true" } else { "false" }, onclick: move |_| open.toggle(), Icon { name: "smile" } }
        if open() {
            div { class: "picker", role: "group", "aria-label": "Emoji and emotes", onkeydown: move |event| if event.key() == Key::Escape { event.stop_propagation(); open.set(false) },
                Choices { id: field.clone(), onsticker: sticker, onpick: move |what: String| {
                    open.set(false);
                    page::call("insert", &[json!(field), json!(if what.starts_with(':') { format!("{what} ") } else { what })]);
                } }
            }
        }
    }
}

/// Those whose name begins with what is written after a colon.
pub fn matching(emotes: &[Emote], begun: &str) -> Vec<Emote> {
    emotes.iter().filter(|emote| emote.used.as_emote() && emote.name.starts_with(begun)).take(8).cloned().collect()
}

/// Puts an emote's name in place of the part of it that was written.
pub fn complete(field: &str, begun: &str, name: &str) {
    page::call("insert", &[json!(field), json!(format!(":{name}: ")), json!(begun.len() + 1)]);
}

#[component]
pub fn Suggestions(field: String, begun: String) -> Element {
    let emotes = use_context::<Emotes>().0;
    let found = matching(&emotes.read(), &begun);
    if found.is_empty() {
        return rsx! {};
    }
    rsx! {
        div { class: "suggestions", role: "listbox", "aria-label": "Emotes",
            for emote in found {
                button { key: "{emote.id}", r#type: "button", role: "option",
                    onclick: {
                        let (field, begun, name) = (field.clone(), begun.clone(), emote.name.clone());
                        move |_| complete(&field, &begun, &name)
                    },
                    Image { emote: emote.clone() }
                    ":{emote.name}:"
                }
            }
        }
    }
}

/// A name from a file's, as an emote may be called.
fn name_of(file: &str) -> String {
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    stem.chars().map(|letter| if letter.is_ascii_alphanumeric() || "+-".contains(letter) { letter } else { '_' }).take(MAX_EMOTE_NAME).collect()
}

/// The tab in a Space's settings.
#[component]
pub fn EmoteSettings(space: Id) -> Element {
    let app = use_app();
    let emotes = use_memo(move || app.look(|store| store.emotes(space)));
    use_context_provider(|| Emotes(emotes));
    let make = use_callback(move |(emote, name, media, used): (Id, String, String, Used)| Action::EmoteAdd { space, emote, name, media, used });
    rsx! {
        p { class: "quiet", "Written as :name: in messages. {emotes.read().len()} of {MAX_EMOTES}. A picture of at most {MAX_EMOTE_SIZE / 1024} KB; a small square one looks best. A sticker is sent by itself, and drawn large." }
        Add { id: "emote-add-{space}", make }
        ul { class: "things",
            for emote in emotes() {
                One { key: "{emote.id}", space, emote }
            }
        }
    }
}

/// Chooses a picture, names it and adds it, as `make` says.
#[component]
pub fn Add(id: String, make: Callback<(Id, String, String, Used), Action>, #[props(default)] ondone: Option<EventHandler<()>>) -> Element {
    let app = use_app();
    let mut sending = use_uploads(id.clone(), 1, false);
    let mut name = use_signal(String::new);
    let mut use_as = use_signal(Used::default);
    use_effect(move || {
        if let Some(one) = sending.read().first() && name.peek().is_empty() {
            name.set(name_of(&one.name));
        }
    });
    let chosen = sending.read().first().cloned();
    let ready = chosen.as_ref().and_then(|one| one.file.clone());
    let add = move |event: FormEvent| async move {
        event.prevent_default();
        let Some(file) = sending.peek().first().and_then(|one| one.file.clone()) else { return };
        if app.settle(make.call((Id::new(), name.peek().trim().into(), file.media, use_as()))).await {
            sending.write().clear();
            name.set(String::new());
            if let Some(ondone) = ondone {
                ondone.call(());
            }
        }
    };
    // The one chosen before goes. The page opens the chooser.
    let choose = move |_| {
        for one in sending.write().drain(..) {
            page::call("unpick", &[json!(one.key)]);
        }
        name.set(String::new());
    };
    rsx! {
        form { id: "{id}", class: "drop", onsubmit: add,
            div { class: "row",
                button { class: "wide", r#type: "button", "data-pick": "{id}", "data-one": "true", "data-accept": "image/png,image/gif,image/jpeg,image/webp", onclick: choose, "Choose a picture" }
                if let Some(one) = &chosen {
                    span { class: "quiet",
                        if let Some(why) = &one.failed { span { class: "wrong", "{why}" } } else if one.file.is_some() { "{one.name}" } else { "Sending {one.name}…" }
                    }
                }
            }
            if ready.is_some() {
                Field { label: "Name", value: name, most: MAX_EMOTE_NAME as i64, hint: "Letters, digits, _, + and -." }
                UsedAs { used: use_as(), onpick: move |used| use_as.set(used) }
                button { class: "main", disabled: !is_emote_name(name().trim()), if use_as() == Used::Sticker { "Add the sticker" } else { "Add the emote" } }
            }
        }
    }
}

#[component]
fn UsedAs(used: Used, onpick: EventHandler<Used>) -> Element {
    const ALL: [(Used, &str, &str); 3] = [(Used::Emote, "emote", "An emote"), (Used::Sticker, "sticker", "A sticker"), (Used::Both, "both", "Both")];
    let at = ALL.iter().find(|one| one.0 == used).map_or("emote", |one| one.1);
    rsx! { Pick { label: "Used as", at, options: ALL.iter().map(|one| (one.1.to_owned(), one.2.to_owned())).collect::<Vec<_>>(), onpick: move |to: String| onpick.call(ALL.iter().find(|one| one.1 == to).map(|one| one.0).unwrap_or_default()) } }
}

#[component]
fn One(space: Id, emote: Emote) -> Element {
    let app = use_app();
    let mut renaming = use_signal(|| false);
    let name = use_signal(|| emote.name.clone());
    let mut use_as = use_signal(|| emote.used);
    let id = emote.id;
    let save = move |event: FormEvent| async move {
        event.prevent_default();
        if app.settle(Action::EmoteRename { space, emote: id, name: name.peek().trim().into(), used: Some(use_as()) }).await {
            renaming.set(false);
        }
    };
    rsx! {
        li {
            Image { key: "{emote.media}", emote: emote.clone() }
            if renaming() {
                form { class: "row rename", onsubmit: save,
                    Field { label: "New name", value: name, most: MAX_EMOTE_NAME as i64, focus: true }
                    UsedAs { used: use_as(), onpick: move |used| use_as.set(used) }
                    button { class: "link", "Save" }
                }
            } else {
                div { ":{emote.name}:" if emote.used != Used::Emote { small { if emote.used == Used::Sticker { " Sticker" } else { " Emote and sticker" } } } }
                button { class: "plain", title: "Change", "aria-label": "Change {emote.name}", onclick: move |_| renaming.set(true), Icon { name: "pencil" } }
            }
            button { class: "plain danger", title: "Delete", "aria-label": "Delete {emote.name}", onclick: move |_| app.act(Action::EmoteDelete { space, emote: id }), Icon { name: "trash" } }
        }
    }
}
