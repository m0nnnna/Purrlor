//! Sending a message on to another channel or DM. It goes as something they say themselves, with its files.
use std::collections::{BTreeMap, BTreeSet};

use dioxus::prelude::*;
use purrlor_core::{text, protocol::{Action, Channel, File, Id, Kind, MAX_FILES, Message, Permission}};
use serde_json::json;

use crate::{dms, files::Addresses, page::{self, use_page}, people::use_blocked, state::{App, may, use_app}, ui::{Dialog, Icon}, upload::use_uploads, write::emotes_of};

/// Where it can go: a Space or all DMs by name, with what to call each place.
type Places = Vec<(String, Vec<Place>)>;

#[derive(Debug, Clone, PartialEq)]
struct Place {
    space: Id,
    channel: Id,
    name: String,
    dm: bool,
}

fn places(app: App, files: bool, blocked: &BTreeSet<String>) -> Places {
    let me = app.account().map(|account| account.id).unwrap_or_default();
    let (mut all, mut direct) = (Places::new(), Vec::new());
    for space in app.look(|store| store.spaces()).into_iter().chain(app.look(|store| store.listed_dms()).into_iter().map(|(space, ..)| space)) {
        let Some(place) = app.place(space.id) else { continue };
        let fits = |channel: &Channel| channel.kind == Kind::Text && may(&place, Permission::MessageSend, Some(channel)) && (!files || may(&place, Permission::MessageFiles, Some(channel)));
        let dm = space.dm.is_some();
        let found = app.channels(space.id).into_iter().map(|badge| badge.channel).filter(fits);
        let found = found.map(|channel| Place { space: space.id, channel: channel.id, name: if dm { dms::title(app, &space, me) } else { channel.name }, dm });
        if !dm {
            all.push((space.name.clone(), found.collect()));
        } else if !dms::shut(&space, blocked) {
            direct.extend(found);
        }
    }
    all.push(("Direct messages".into(), direct));
    all.retain(|(_, places)| !places.is_empty());
    all
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Went {
    /// Its files are being brought over.
    Going,
    Sent,
    Failed,
}

/// The window to choose where to.
#[component]
pub fn Forward(message: Message, from: Id) -> Element {
    let app = use_app();
    let blocked = use_blocked();
    let mut find = use_signal(String::new);
    let mut went = use_signal(BTreeMap::<Id, Went>::new);
    let with_files = !message.files.is_empty();
    let all = use_memo(move || places(app, with_files, &blocked.read()));
    let wanted = find.read().trim().to_lowercase();
    let mut some = all();
    for (group, places) in &mut some {
        let whole = group.to_lowercase().contains(&wanted);
        places.retain(|place| whole || place.name.to_lowercase().contains(&wanted));
    }
    some.retain(|(_, places)| !places.is_empty());
    // What a DM's files are encrypted with stays in the DM, and what is in a DM is never sent as it is.
    let same = use_callback({
        let files = message.files.clone();
        move |dm: bool| files.iter().all(|file| file.key.is_some() == dm)
    });
    let send = use_callback({
        let message = message.clone();
        move |(to, files): (Place, Vec<File>)| {
            let text = if to.space == from { message.text.clone() } else {
                let plain = text::without_emotes(&message.text, &emotes_of(app, Some(from)));
                text::with_emotes(&plain, &emotes_of(app, Some(to.space)))
            };
            // In a DM only files can be covered.
            let files = if to.dm && message.marks.nsfw { files.into_iter().map(|file| file.covered(true)).collect() } else { files };
            app.act(Action::MessageSend { space: to.space, channel: to.channel, message: Id::new(), text, reply: None, thread: None, poll: None, files, secret: None, nsfw: message.marks.nsfw && !to.dm });
            went.write().insert(to.channel, Went::Sent);
        }
    });
    rsx! {
        Dialog { title: "Forward to", onclose: move |()| app.close(),
            div { class: "body forward",
                input { r#type: "search", "aria-label": "Find a channel or a person", placeholder: "Find a channel or a person", "data-focus": "true", oninput: move |event| find.set(event.value()) }
                if some.is_empty() {
                    p { class: "quiet", "There is nothing by that name where you may write." }
                }
                for (group, places) in some {
                    section { key: "{group}",
                        h3 { "{group}" }
                        for place in places {
                            Row { key: "{place.channel}", place: place.clone(), went: went.read().get(&place.channel).copied(),
                                ongo: {
                                    let files = message.files.clone();
                                    move |()| if same.call(place.dm) {
                                        send.call((place.clone(), files.clone()));
                                    } else {
                                        went.write().insert(place.channel, Went::Going);
                                    }
                                }
                            }
                        }
                    }
                }
                for place in all.read().iter().flat_map(|(_, places)| places).filter(|place| went.read().get(&place.channel) == Some(&Went::Going)) {
                    Carry { key: "{place.channel}", files: message.files.clone(), dm: place.dm,
                        ondone: {
                            let place = place.clone();
                            move |files: Option<Vec<File>>| match files {
                                Some(files) => send.call((place.clone(), files)),
                                None => drop(went.write().insert(place.channel, Went::Failed)),
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn Row(place: Place, went: Option<Went>, ongo: EventHandler<()>) -> Element {
    let icon = if place.dm { "chat" } else { "hash" };
    let name = if place.dm { place.name.clone() } else { format!("#{}", place.name) };
    rsx! {
        button { r#type: "button", disabled: matches!(went, Some(Went::Going | Went::Sent)), "aria-label": format!("Forward to {name}"), onclick: move |_| ongo.call(()),
            Icon { name: icon }
            span { class: "cut", "{place.name}" }
            small { role: "status",
                match went {
                    None => "Forward",
                    Some(Went::Going) => "Sending…",
                    Some(Went::Sent) => "Sent",
                    Some(Went::Failed) => "Not sent. Try again",
                }
            }
        }
    }
}

/// Brings files from a DM out of it, or into one: the page fetches them, opens them and sends them anew.
#[component]
fn Carry(files: Vec<File>, dm: bool, ondone: EventHandler<Option<Vec<File>>>) -> Element {
    let app = use_app();
    let addresses = use_context::<Addresses>();
    let id = use_hook(|| format!("carry-{}", Id::new()));
    let sending = use_uploads(id.clone(), MAX_FILES, dm);
    let (many, spoilers) = (files.len(), files.iter().map(|file| file.spoiler).collect::<Vec<_>>());
    let mut over = use_signal(|| false);
    let mut done = move |files| if !over.replace(true) {
        ondone.call(files);
    };
    use_page("carrying", id.clone(), move |_| done(None));
    use_hook({
        let id = id.clone();
        move || spawn(async move {
            let mut all = Vec::new();
            for file in &files {
                let Some((url, _)) = addresses.again(app, &file.media).await else { return done(None) };
                all.push(json!({ "url": url, "key": file.key.as_ref().map(|key| key.to_vec()), "kind": file.kind, "name": file.name, "voice": file.voice }));
            }
            page::call("carry", &[json!(id), json!(all)]);
        })
    });
    use_effect(move || {
        let sending = sending.read();
        if sending.iter().any(|one| one.failed.is_some()) {
            done(None);
        } else if sending.len() == many && sending.iter().all(|one| one.file.is_some()) {
            // What was covered stays covered.
            done(Some(sending.iter().zip(&spoilers).filter_map(|(one, spoiler)| Some(one.file.clone()?.covered(*spoiler))).collect()));
        }
    });
    rsx! { div { id: "{id}", hidden: true, "data-secret": if dm { "true" }, "data-only": "true" } }
}
