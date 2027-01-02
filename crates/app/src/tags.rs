//! Who is in a picture: saying it before the picture is posted, and looking at it after.
use dioxus::prelude::*;
use purrlor_core::protocol::{File, MAX_TAGGED, TAG_SCALE, Tagged};

use crate::{files::{Picture, fitted}, mentions::Offer, page::{self, use_page}, social::{To, handle, home}, state::{At, use_app}, ui::{Dialog, Icon}};

fn place(one: &Tagged) -> String {
    let part = |at: u16| f64::from(at) * 100.0 / f64::from(TAG_SCALE);
    format!("left:{}%;top:{}%", part(one.x), part(one.y))
}

/// Puts someone at a place. Whoever is in the picture already moves there.
fn put(people: &mut Vec<Tagged>, name: String, (x, y): (u16, u16)) {
    if let Some(one) = people.iter_mut().find(|one| one.name == name) {
        (one.x, one.y) = (x, y);
    } else if people.len() < MAX_TAGGED {
        people.push(Tagged { name, x, y });
    }
}

/// The names on a picture that is posted. They only show when someone asks, so that the picture isn't covered.
#[component]
pub fn InPicture(people: Vec<Tagged>) -> Element {
    let app = use_app();
    let mut shown = use_signal(|| false);
    let home = home(app);
    let count = people.len();
    let who = if count == 1 { "1 person".to_owned() } else { format!("{count} people") };
    rsx! {
        button { class: "who-is-in", r#type: "button", title: if shown() { "Hide who is in it" } else { "Show who is in it" }, "aria-pressed": if shown() { "true" } else { "false" }, "aria-label": "{who} tagged. Show who",
            onclick: move |_| shown.toggle(),
            Icon { name: "people" }
            "{count}"
        }
        if shown() {
            for one in people {
                span { key: "{one.name}", class: "tag-at", style: place(&one),
                    To { at: At::Person(handle(&one.name, &home)), {handle(&one.name, &home)} }
                }
            }
        }
    }
}

/// The window to say it in: press where someone is, then pick who. `offers` finds people by what was begun.
#[component]
pub fn Tagger(file: File, offers: Callback<String, Vec<Offer>>, onchange: EventHandler<Vec<Tagged>>, onclose: EventHandler<()>) -> Element {
    let app = use_app();
    let id = use_hook(|| format!("tagger-{}", purrlor_core::protocol::Id::new()));
    let mut people = use_signal(|| file.people.clone());
    let mut spot = use_signal(|| None::<(u16, u16)>);
    let mut search = use_signal(String::new);
    let full = people.read().len() >= MAX_TAGGED;
    let field = format!("{id}-who");
    let mut ask = {
        let field = field.clone();
        move |at| {
            spot.set(Some(at));
            search.set(String::new());
            page::call("focus", &[field.clone().into()]);
        }
    };
    use_page("spot", id.clone(), {
        let mut ask = ask.clone();
        move |news: serde_json::Value| {
            let part = |name: &str| (news[name].as_f64().unwrap_or(0.5).clamp(0.0, 1.0) * f64::from(TAG_SCALE)).round() as u16;
            if people.peek().len() < MAX_TAGGED {
                ask((part("x"), part("y")));
            }
        }
    });
    let home = home(app);
    let choose = {
        let home = home.clone();
        move |who: &str| {
            let Some(at) = spot.take() else { return };
            let name = if who.contains(':') || home.is_empty() { format!("@{who}") } else { format!("@{who}:{home}") };
            put(&mut people.write(), name, at);
            onchange.call(people.peek().clone());
        }
    };
    let found: Vec<Offer> = spot().map(|_| offers.call(search.read().trim().trim_start_matches('@').to_owned())).unwrap_or_default();
    let (wide, high) = fitted(&file, 720, 480);
    rsx! {
        Dialog { title: "Who is in it", wide: true, onclose: move |()| if spot.peek().is_some() { spot.set(None) } else { onclose.call(()) },
            div { class: "body tagger",
                p { class: "quiet",
                    if full { "That's as many as one picture takes ({MAX_TAGGED})." } else { "Press where someone is in the picture, then pick who it is. They are told that you tagged them." }
                }
                div { class: "tagged", id: "{id}",
                    Picture { file: file.clone(), wide, high, size: "" }
                    for one in people() {
                        span { key: "{one.name}", class: "tag-at", style: place(&one),
                            {handle(&one.name, &home)}
                            button { r#type: "button", "aria-label": "Remove {handle(&one.name, &home)}", title: "Remove",
                                onclick: {
                                    let name = one.name.clone();
                                    move |_| {
                                        people.write().retain(|there| there.name != name);
                                        onchange.call(people.peek().clone());
                                    }
                                },
                                Icon { name: "close" }
                            }
                        }
                    }
                    if let Some((x, y)) = spot() {
                        i { class: "tag-spot", style: place(&Tagged { name: String::new(), x, y }), "aria-hidden": "true" }
                    }
                }
                if spot().is_some() {
                    div { class: "field",
                        label { r#for: "{field}", "Who is this?" }
                        input { id: "{field}", autocomplete: "off", value: "{search}", oninput: move |event| search.set(event.value()),
                            onkeydown: {
                                let first = found.first().map(|one| one.write.clone());
                                let mut choose = choose.clone();
                                move |event: KeyboardEvent| if event.key() == Key::Enter {
                                    event.prevent_default();
                                    if let Some(first) = &first {
                                        choose(first);
                                    }
                                }
                            },
                        }
                    }
                    if found.is_empty() {
                        p { class: "quiet", "Nobody by that name here." }
                    }
                    div { class: "row",
                        for one in found.clone() {
                            button { key: "{one.write}", class: "wide", r#type: "button", onclick: { let mut choose = choose.clone(); move |_| choose(&one.write) }, if one.called.is_empty() { "@{one.write}" } else { "{one.called} " small { "{one.about}" } } }
                        }
                    }
                }
                div { class: "row",
                    if !full && spot().is_none() {
                        button { class: "wide", r#type: "button", onclick: move |_| ask((TAG_SCALE / 2, TAG_SCALE / 2)), "Tag someone…" }
                    }
                    button { class: "main", r#type: "button", onclick: move |_| onclose.call(()), "Done" }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn someone_is_in_a_picture_once() {
        let mut people = vec![];
        put(&mut people, "@a:x".into(), (1, 2));
        put(&mut people, "@a:x".into(), (5000, 2500));
        assert_eq!(people, [Tagged { name: "@a:x".into(), x: 5000, y: 2500 }]);
        assert_eq!(place(&people[0]), "left:50%;top:25%");
        (0..30).for_each(|n| put(&mut people, format!("@{n}:x"), (0, 0)));
        assert_eq!(people.len(), MAX_TAGGED);
    }
}
