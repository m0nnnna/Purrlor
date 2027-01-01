//! Taking along everything that is one's own, and closing the account.
use std::{collections::BTreeSet, time::Duration};

use dioxus::prelude::*;
use purrlor_core::protocol::{File, Id};
use serde_json::{Value, json};

use crate::{dms, host, page, state::{App, At, use_app}, ui::Switch};

/// How long a DM's older messages may take to come before it is given up.
const PATIENCE: Duration = Duration::from_secs(20);

#[component]
pub fn YourData() -> Element {
    let app = use_app();
    let mut files = use_signal(|| true);
    let mut making = use_signal(|| false);
    let mut reports = use_signal(move || app.note("reports").as_deref() != Some("off"));
    let mut reading = use_signal(|| None::<String>);
    let has_dms = use_memo(move || !app.look(|store| store.dms()).is_empty());
    let all = move |_| async move {
        making.set(true);
        let ready = app.ask("POST", "auth/data", Some(json!({ "files": files() }))).await;
        making.set(false);
        if let Some(path) = ready.as_ref().and_then(|ready| ready["path"].as_str()) {
            host::fetch_file(path, "purrlor-data.zip");
            app.say("Your data is being downloaded.");
        }
    };
    let direct = move |_| async move {
        reading.set(Some(String::new()));
        let found = messages(app, reading).await;
        reading.set(None);
        match found {
            Ok((said, closed)) => {
                if let Some(at) = host::save_text("purrlor-direct-messages.json", &serde_json::to_string_pretty(&said).unwrap_or_default()) {
                    app.say(format!("Saved as {at}"));
                }
                if closed > 0 {
                    app.say_bad(format!("This device can't open {}, so what you wrote there may be missing.", if closed == 1 { "one message".into() } else { format!("{closed} messages") }));
                }
            }
            Err(()) => app.say_bad("Not all of your messages could be fetched. Try again in a moment."),
        }
    };
    rsx! {
        h3 { "Download your data" }
        p { class: "quiet", "Your profile, posts, comments and everything you wrote in Spaces here, in one ZIP file. What others wrote isn't in it." }
        Switch { label: "With the files you sent", hint: "Pictures and videos can make it large.", on: files(), onchange: move |on| files.set(on) }
        button { class: "wide", r#type: "button", disabled: making(), onclick: all, "Download my data" }
        if has_dms() {
            p { class: "quiet", "Direct messages are encrypted, and only your devices can read them. This device puts together what you wrote in them, without files." }
            button { class: "wide", r#type: "button", disabled: reading.read().is_some(), onclick: direct,
                if let Some(who) = reading() { if who.is_empty() { "Reading…" } else { "Reading {who}…" } } else { "Download my direct messages" }
            }
        }
        if cfg!(target_family = "wasm") {
            h3 { "When something breaks" }
            Switch { label: "Tell this server about errors", hint: "The error, the kind of page and the version, so whoever runs the server can have it fixed. Never who you are or what you wrote. For this device.", on: reports(), onchange: move |on: bool| {
                reports.set(on);
                app.set_note("reports", if on { "" } else { "off" });
                page::call("reports", &[on.into()]);
            } }
        }
        h3 { "Delete your account" }
        Closing {}
    }
}

/// Everything this person wrote in their DMs, oldest first, and how many messages there this device can't open.
async fn messages(app: App, mut reading: Signal<Option<String>>) -> Result<(Value, usize), ()> {
    let client = app.now().ok_or(())?;
    let me = client.account().ok().flatten().ok_or(())?;
    let dms = client.store(|store| store.dms()).map_err(drop)?;
    let (mut talks, mut read) = (Vec::new(), BTreeSet::new());
    for (space, badge) in dms {
        let (name, channel) = (dms::title(app, &space, me.id), badge.channel.id);
        reading.set(Some(name.clone()));
        client.open(space.id, channel).map_err(drop)?;
        let mut changed = client.changed();
        let whole = async {
            loop {
                if client.store(|store| store.held(channel)).ok().flatten().is_some_and(|held| held.start) {
                    return true;
                }
                if client.older(space.id, channel).is_err() || purrlor_core::within(PATIENCE, changed.changed()).await.is_none_or(|news| news.is_err()) {
                    return false;
                }
            }
        }.await;
        let said = client.messages(channel, None, usize::MAX >> 1).map_err(drop)?;
        // The one behind this window stays open.
        if !matches!(*app.at.peek(), At::Space(_, Some(there)) if there == channel) {
            let _ = client.close_channel(channel);
        }
        if !whole {
            return Err(());
        }
        read.insert(channel);
        let files = |files: &[File]| -> Vec<Value> { files.iter().map(|file| json!({ "name": file.name, "type": file.kind, "size": file.size })).collect() };
        let mine: Vec<Value> = said.iter().map(|shown| &shown.message).filter(|message| message.by == me.name && !message.deleted && message.n > 0)
            .map(|message| json!({ "id": message.id, "at": message.at, "text": message.text, "edited": message.edited, "reply_to": message.reply, "files": files(&message.files) })).collect();
        let with: Vec<&str> = space.dm.iter().flat_map(|dm| &dm.people).map(|person| person.name.as_str()).collect();
        talks.push(json!({ "name": name, "with": with, "messages": mine }));
    }
    let closed = client.store(|store| store.closed()).map_err(drop)?.into_iter().filter(|(_, channel, _): &(Id, Id, _)| read.contains(channel)).count();
    Ok((json!({ "account": me.name, "conversations": talks }), closed))
}

/// The end of an account, behind a second look at what that means.
#[component]
fn Closing() -> Element {
    let app = use_app();
    let (mut sure, mut posts, mut busy) = (use_signal(|| false), use_signal(|| true), use_signal(|| false));
    let admin = use_resource(move || async move { host::request("GET", "auth/me", None).await.ok().is_some_and(|me| me["admin"] == true) });
    let own = use_memo(move || {
        let me = app.account().map(|account| account.id);
        app.look(|store| store.spaces()).into_iter().filter(|space| space.dm.is_none() && Some(space.owner) == me).map(|space| space.name).collect::<Vec<_>>()
    });
    let close = move |_| {
        let posts = posts();
        busy.set(true);
        // Not in this window's own time: it goes away once they are signed out.
        dioxus::core::spawn_forever(async move {
            if app.ask("POST", "auth/close", Some(json!({ "posts": posts }))).await.is_some() {
                host::sign_out(app.now()).await;
                crate::system::forget(false);
                host::reload();
            } else if let Ok(mut busy) = busy.try_write() {
                *busy = false;
            }
        });
    };
    if !sure() {
        return rsx! {
            p { class: "quiet", "Closes your account for good. You're asked once more first." }
            button { class: "wide danger", r#type: "button", onclick: move |_| sure.set(true), "Delete my account…" }
        };
    }
    rsx! {
        p { class: "wrong", role: "alert", "This can't be undone, and nobody can ever use your name again. Your profile and page are emptied, and you leave every Space and conversation. Messages and comments you wrote stay where they are. If there are some you don't want to leave behind, delete those first." }
        if !own.read().is_empty() {
            p { class: "wrong", "You own {own.read().join(\", \")}. Without you, nobody can look after it: give it to someone else first, or delete it." }
        }
        if admin() == Some(true) {
            p { class: "quiet", "You're an admin of this server. If you're the only one, make someone else an admin first." }
        }
        Switch { label: "Delete everything I posted too", hint: "Posts, videos, stories, and what others said about them.", on: posts(), onchange: move |on| posts.set(on) }
        div { class: "row",
            button { class: "wide", r#type: "button", disabled: busy(), onclick: move |_| sure.set(false), "Keep it" }
            button { class: "wide danger", r#type: "button", disabled: busy(), onclick: close, if busy() { "Deleting…" } else { "Delete it for good" } }
        }
    }
}
