//! What goes wrong and how fast things are, and files that nobody is given any more.
use dioxus::prelude::*;
use serde_json::{Value, json};

use crate::{shell::when, state::use_app, ui::{Field, Icon}};

use super::{Certain, Sure, WHY, everyone::use_asked, list, on, size, text, waiting};

#[component]
pub fn Health() -> Element {
    let (all, mut again) = use_asked(|| "admin/health".into());
    let mut sure = use_signal(|| None::<Sure>);
    let Some(Ok(all)) = all() else { return waiting(&all()) };
    let errors = list(&all, "errors");
    rsx! {
        section { "aria-label": "Errors",
            h3 { "Errors" }
            p { class: "quiet", "What went wrong in the server and in people's browsers, the newest first. Nothing here says who it happened to." }
            if errors.is_empty() {
                p { class: "quiet", "Nothing went wrong." }
            }
            ul { class: "things errors",
                for one in errors.iter() {
                    li { key: "{text(one, \"key\")}",
                        div {
                            b { if text(one, "source") == "web" { "In a browser" } else { "In the server" } }
                            ": "
                            {text(one, "message")}
                            small {
                                {match one["count"].as_i64() { Some(many @ 2..) => format!("{many} times, last "), _ => "Once, ".into() }}
                                {when(one["last"].as_i64().unwrap_or(0))}
                                if !text(one, "place").is_empty() { ", on " {text(one, "place")} }
                                if !text(one, "reference").is_empty() { ", reference " {text(one, "reference")} }
                            }
                            if !text(one, "stack").trim().is_empty() {
                                details { summary { "Where in the code" } pre { {text(one, "stack")} } }
                            }
                        }
                    }
                }
            }
            div { class: "row",
                button { r#type: "button", class: "wide", onclick: move |_| again += 1, "Look again" }
                if !errors.is_empty() {
                    button { r#type: "button", class: "wide", onclick: move |_| sure.set(Some(Sure {
                        title: "Forget these errors?".into(), about: "What still goes wrong shows up here again.", yes: "Forget them",
                        method: "DELETE", path: "admin/errors".into(), body: Value::Null, reason: None, danger: false,
                    })), "Forget them" }
                }
            }
        }
        section { "aria-label": "How much it does",
            h3 { "How much it does" }
            pre { class: "numbers", tabindex: "0", {text(&all, "numbers")} }
        }
        Certain { sure, ondone: move |_| again += 1 }
    }
}

#[component]
pub fn Files() -> Element {
    let app = use_app();
    let (all, mut again) = use_asked(|| "admin/files".into());
    let mut sure = use_signal(|| None::<Sure>);
    let (mut file, mut person, mut album) = (use_signal(String::new), use_signal(String::new), use_signal(String::new));
    let Some(Ok(all)) = all() else { return waiting(&all()) };
    let files = list(&all, "files");
    let kept = files.iter().any(|one| !on(one, "deleted"));
    let take = move |event: FormEvent| {
        event.prevent_default();
        let (file, person, album) = (file.peek().trim().to_owned(), person.peek().trim().to_owned(), album.peek().trim().to_owned());
        let title = match (file.is_empty(), person.is_empty(), album.is_empty()) {
            (false, ..) => "Take this file down?".to_owned(),
            (_, false, true) => format!("Take down everything {person} shows to everyone?"),
            (_, false, false) => format!("Take down the album {album} of {person}?"),
            _ => return app.say_bad("Say which file, or whose."),
        };
        let body = if file.is_empty() { json!({ "person": person, "album": album }) } else { json!({ "file": file }) };
        sure.set(Some(Sure {
            title, about: "Nobody is given it any more, wherever it was used, and it can't be uploaded again. You can undo this until you delete it for good.", yes: "Take down",
            method: "POST", path: "admin/files".into(), body, reason: Some(WHY), danger: true,
        }));
    };
    rsx! {
        section { "aria-label": "Take files down",
            h3 { "Take files down" }
            p { class: "quiet", "For something that may not be here at all, whoever posted it. Copy the address of the picture, video or sound. Or take down what someone shows to everyone: the files of their page, their public posts and their streams." }
            form { class: "body", onsubmit: take,
                Field { label: "Address of the file", value: file, most: 2000 }
                Field { label: "Or whose files", value: person, most: 200 }
                Field { label: "Only this album of theirs (you can leave this empty)", value: album, most: 200 }
                button { class: "main danger", "Take down" }
            }
        }
        section { "aria-label": "Taken down",
            h3 { "Taken down" }
            if files.is_empty() {
                p { class: "quiet", "No file is taken down." }
            }
            ul { class: "things",
                for one in files {
                    {
                        let hash = text(&one, "hash").to_owned();
                        let (short, path) = (hash.chars().take(12).collect::<String>(), format!("admin/files/{hash}"));
                        rsx! {
                            li { key: "{hash}",
                                div {
                                    code { title: "{hash}", "{short}…" }
                                    if let Some(bytes) = one["size"].as_i64() { " " {size(bytes)} }
                                    if on(&one, "deleted") { ", deleted for good" }
                                    small { {when(one["at"].as_i64().unwrap_or(0))} ", by " {one["by"].as_str().unwrap_or("the command line")} if !text(&one, "reason").is_empty() { ": " {text(&one, "reason")} } }
                                }
                                button { class: "link", r#type: "button", onclick: move |_| {
                                    let path = path.clone();
                                    async move {
                                        if app.ask("DELETE", &path, None).await.is_some() {
                                            again += 1;
                                        }
                                    }
                                }, if on(&one, "deleted") { "Allow it again" } else { "Give it back" } }
                            }
                        }
                    }
                }
            }
            if kept {
                button { class: "wide danger", r#type: "button", onclick: move |_| sure.set(Some(Sure {
                    title: "Delete what is taken down?".into(), about: "The files are gone for good then, and can't be given back.", yes: "Delete for good",
                    method: "DELETE", path: "admin/files".into(), body: Value::Null, reason: None, danger: true,
                })), Icon { name: "trash" } "Delete these for good" }
            }
        }
        Certain { sure, ondone: move |_| {
            file.set(String::new());
            person.set(String::new());
            album.set(String::new());
            again += 1;
        } }
    }
}
