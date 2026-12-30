//! A Space's own emotes: drawing them, choosing one, and looking after them.
use dioxus::prelude::*;
use purrlor_core::protocol::{Action, Emote, Id, MAX_EMOTE_SIZE, MAX_EMOTES, hash_of};
use serde_json::json;

use crate::{files::use_src, page, state::use_app, ui::{Field, Icon}, upload::use_uploads};

/// The emotes of the Space on the screen.
#[derive(Clone, Copy)]
pub struct Emotes(pub Memo<Vec<Emote>>);

/// An emote by its file, which stays the same when it is renamed. One that was deleted is its name between
/// colons. It takes the same room before and after it has come.
#[component]
pub fn Drawn(name: String, hash: String) -> Element {
    let emotes = try_use_context::<Emotes>();
    let found = emotes.and_then(|emotes| emotes.0.read().iter().find(|emote| hash_of(&emote.media) == hash).cloned());
    match found {
        Some(emote) => rsx! { Image { key: "{emote.media}", emote } },
        None => rsx! { ":{name}:" },
    }
}

/// The picture itself, for a button that chooses it.
pub fn emote_image(emote: Emote) -> Element {
    rsx! { Image { key: "{emote.media}", emote } }
}

#[component]
fn Image(emote: Emote) -> Element {
    let src = use_src(emote.media.clone());
    let name = format!(":{}:", emote.name);
    rsx! {
        span { class: "emote", title: "{name}",
            if let Some(src) = src() {
                img { src: "{src}", alt: "{name}" }
            }
        }
    }
}

/// The button in the box that opens the emotes to choose from.
#[component]
pub fn Picker(field: String) -> Element {
    let emotes = use_context::<Emotes>().0;
    let mut open = use_signal(|| false);
    if emotes.read().is_empty() {
        return rsx! {};
    }
    rsx! {
        button { class: "tool", r#type: "button", "aria-label": "Emotes", title: "Emotes", "aria-expanded": if open() { "true" } else { "false" }, onclick: move |_| open.toggle(), Icon { name: "smile" } }
        if open() {
            div { class: "picker", role: "group", "aria-label": "Emotes", onkeydown: move |event| if event.key() == Key::Escape { open.set(false) },
                for emote in emotes() {
                    button { key: "{emote.id}", r#type: "button", title: ":{emote.name}:", "aria-label": "{emote.name}",
                        onclick: {
                            let (field, name) = (field.clone(), emote.name.clone());
                            move |_| {
                                open.set(false);
                                page::call("insert", &[json!(field), json!(format!(":{name}: "))]);
                            }
                        },
                        Image { emote: emote.clone() }
                    }
                }
            }
        }
    }
}

/// Those whose name begins with what is written after a colon.
pub fn matching(emotes: &[Emote], begun: &str) -> Vec<Emote> {
    emotes.iter().filter(|emote| emote.name.starts_with(begun)).take(8).cloned().collect()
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
    stem.to_lowercase().chars().map(|letter| if letter.is_ascii_alphanumeric() { letter } else { '_' }).take(32).collect()
}

/// The tab in a Space's settings.
#[component]
pub fn EmoteSettings(space: Id) -> Element {
    let app = use_app();
    let emotes = use_memo(move || app.look(|store| store.emotes(space)));
    use_context_provider(|| Emotes(emotes));
    let id = format!("emote-add-{space}");
    let mut sending = use_uploads(id.clone(), 1, false);
    let mut name = use_signal(String::new);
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
        if app.settle(Action::EmoteAdd { space, emote: Id::new(), name: name.peek().trim().into(), media: file.media }).await {
            sending.write().clear();
            name.set(String::new());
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
        p { class: "quiet", "Written as :name: in messages. {emotes.read().len()} of {MAX_EMOTES}. A picture of at most {MAX_EMOTE_SIZE / 1024} KB; a small square one looks best." }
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
                Field { label: "Name", value: name, most: 32, hint: "Small letters, digits and _." }
                button { class: "main", disabled: name().trim().len() < 2, "Add the emote" }
            }
        }
        ul { class: "things",
            for emote in emotes() {
                One { key: "{emote.id}", space, emote }
            }
        }
    }
}

#[component]
fn One(space: Id, emote: Emote) -> Element {
    let app = use_app();
    let mut renaming = use_signal(|| false);
    let name = use_signal(|| emote.name.clone());
    let id = emote.id;
    let save = move |event: FormEvent| async move {
        event.prevent_default();
        if app.settle(Action::EmoteRename { space, emote: id, name: name.peek().trim().into() }).await {
            renaming.set(false);
        }
    };
    rsx! {
        li {
            Image { key: "{emote.media}", emote: emote.clone() }
            if renaming() {
                form { class: "row rename", onsubmit: save,
                    Field { label: "New name", value: name, most: 32, focus: true }
                    button { class: "link", "Save" }
                }
            } else {
                div { ":{emote.name}:" }
                button { class: "plain", title: "Rename", "aria-label": "Rename {emote.name}", onclick: move |_| renaming.set(true), Icon { name: "pencil" } }
            }
            button { class: "plain danger", title: "Delete", "aria-label": "Delete {emote.name}", onclick: move |_| app.act(Action::EmoteDelete { space, emote: id }), Icon { name: "trash" } }
        }
    }
}
