//! A channel's webhooks: addresses at which something that isn't a person writes into it.
use dioxus::prelude::*;
use purrlor_core::{new_secret, protocol::{Action, Answer, Channel, Hook, Id, MAX_HOOK_NAME, MAX_WEBHOOKS, Message, Query, Space, Webhook}};
use serde_json::json;

use crate::{host, page, people, social::Portrait, state::{Ask, Crowd, Open, use_app}, ui::{Avatar, Field, Icon}, upload::use_uploads, words};

/// Who a message is from: a person, as they are called here, or what a webhook called itself.
pub fn author(crowd: &Crowd, message: &Message) -> String {
    message.hook.as_ref().map_or_else(|| people::called(crowd, &message.by), |hook| hook.name.clone())
}

/// The picture of who a message is from.
#[component]
pub fn From(by: String, hook: Option<Box<Hook>>, #[props(default)] small: bool) -> Element {
    match hook {
        None => rsx! { Avatar { name: by, small } },
        Some(hook) => match hook.icon {
            Some(media) => rsx! { Portrait { key: "{media}", media, name: hook.name, small } },
            None => rsx! { Badge { name: hook.name, small } },
        },
    }
}

/// What has no picture. It isn't asked whether someone of that name has one.
#[component]
fn Badge(name: String, #[props(default)] small: bool) -> Element {
    rsx! { span { class: if small { "avatar small" } else { "avatar" }, style: "--hue:{words::hue(&name)}", "aria-hidden": "true", {words::initials(&name)} } }
}

/// The tab in a channel's settings.
#[component]
pub fn Webhooks(space: Space, channel: Channel) -> Element {
    let app = use_app();
    let (at, channel) = (space.id, channel.id);
    let mut again = use_signal(|| 0);
    let found = use_resource(move || async move {
        again.read();
        Some(app.now()?.get(Query::Webhooks { space: at, channel }).await)
    });
    let id = format!("webhook-add-{channel}");
    let mut sending = use_uploads(id.clone(), 1, false);
    let mut name = use_signal(String::new);
    // Shown once: nobody but who made it ever has the secret.
    let mut made = use_signal(|| None::<String>);
    let server = space.server.clone();
    let add = move |event: FormEvent| {
        event.prevent_default();
        let origin = server.as_ref().map_or_else(host::origin, |server| format!("https://{server}"));
        async move {
            let (secret, token) = new_secret();
            let webhook = Id::new();
            let icon = sending.peek().first().and_then(|one| one.file.clone()).map(|file| file.media);
            if app.settle(Action::WebhookCreate { space: at, channel, webhook, name: name.peek().trim().into(), icon, token: token.into() }).await {
                made.set(Some(format!("{origin}/api/v1/webhooks/{webhook}/{secret}")));
                sending.write().clear();
                name.set(String::new());
                again += 1;
            }
        }
    };
    let choose = move |_| {
        for one in sending.write().drain(..) {
            page::call("unpick", &[json!(one.key)]);
        }
    };
    let chosen = sending.read().first().cloned();
    let waiting = chosen.as_ref().is_some_and(|one| one.file.is_none() && one.failed.is_none());
    let all = match found().flatten() {
        Some(Ok(Answer::Webhooks { webhooks })) => Some(webhooks),
        _ => None,
    };
    let full = all.as_ref().is_some_and(|all| all.len() as i64 >= MAX_WEBHOOKS);
    rsx! {
        p { class: "quiet", "With a webhook another program, such as GitHub or a monitor, can post here: one request to its address is one message. It takes what Discord takes, " code { "{{\"content\": \"…\", \"username\": \"…\"}}" } ", and what Slack takes, " code { "{{\"text\": \"…\"}}" } ". Such messages are marked APP and ring nobody." }
        if let Some(address) = made() {
            div { class: "made-hook", role: "status",
                p { b { "Copy this address now. It isn't shown again." } " Whoever has it can post here." }
                code { class: "address", "{address}" }
                button { class: "main", r#type: "button", onclick: move |_| { page::call("copy", &[json!(address)]); app.say("Copied."); }, Icon { name: "copy" } "Copy the address" }
            }
        }
        match found().flatten() {
            None => rsx! { p { class: "quiet", "Loading…" } },
            Some(Err(code)) => rsx! { p { class: "wrong", {words::why(code)} } },
            Some(Ok(_)) => rsx! {},
        }
        ul { class: "things",
            for hook in all.unwrap_or_default() {
                One { key: "{hook.id}", space: at, channel, hook, onchange: move |()| again += 1 }
            }
        }
        if full {
            p { class: "quiet", "A channel can have {MAX_WEBHOOKS}." }
        } else {
            form { id: "{id}", class: "drop", onsubmit: add,
                Field { label: "A new webhook's name", value: name, most: MAX_HOOK_NAME as i64, placeholder: "GitHub, Deploys, Uptime…" }
                div { class: "row",
                    button { class: "wide", r#type: "button", "data-pick": "{id}", "data-one": "true", "data-accept": "image/png,image/gif,image/jpeg,image/webp", onclick: choose, "Choose a picture (optional)" }
                    if let Some(one) = &chosen {
                        span { class: "quiet",
                            if let Some(why) = &one.failed { span { class: "wrong", "{why}" } } else if one.file.is_some() { "{one.name}" } else { "Sending {one.name}…" }
                        }
                    }
                }
                button { class: "main", disabled: name.read().trim().is_empty() || waiting, "Make the webhook" }
            }
        }
    }
}

#[component]
fn One(space: Id, channel: Id, hook: Webhook, onchange: EventHandler<()>) -> Element {
    let app = use_app();
    let id = hook.id;
    let element = format!("webhook-{id}");
    let mut sending = use_uploads(element.clone(), 1, false);
    let icon = move |icon: String| async move {
        if app.settle(Action::WebhookChange { space, channel, webhook: id, name: None, icon: Some(icon) }).await {
            onchange.call(());
        }
    };
    // As soon as it is here it is the webhook's.
    use_effect(move || {
        let Some(file) = sending.read().first().and_then(|one| one.file.clone()) else { return };
        sending.write().clear();
        spawn(icon(file.media));
    });
    let delete = {
        let name = hook.name.clone();
        move |_| app.show(Open::Ask(Ask { title: format!("Delete {name}?"), text: "Its address stops working at once. What it posted stays.".into(), yes: "Delete the webhook".into(), action: Action::WebhookDelete { space, channel, webhook: id } }))
    };
    let failed = sending.read().first().and_then(|one| one.failed.clone());
    rsx! {
        li { id: "{element}", class: "hook",
            match hook.icon.clone() {
                Some(media) => rsx! { Portrait { key: "{media}", media, name: hook.name.clone(), small: false } },
                None => rsx! { Badge { name: hook.name.clone() } },
            }
            span { class: "grow", b { "{hook.name}" } if !hook.by.is_empty() { small { "made by {words::short(&hook.by)}" } } if let Some(why) = failed { small { class: "wrong", "{why}" } } }
            button { class: "link", r#type: "button", "data-pick": "{element}", "data-one": "true", "data-accept": "image/png,image/gif,image/jpeg,image/webp", "aria-label": "Choose a picture for {hook.name}", if hook.icon.is_some() { "Change picture" } else { "Add picture" } }
            if hook.icon.is_some() {
                button { class: "link", r#type: "button", "aria-label": "Take the picture of {hook.name} away", onclick: move |_| icon(String::new()), "No picture" }
            }
            button { class: "link danger", r#type: "button", "aria-label": "Delete {hook.name}", onclick: delete, "Delete" }
        }
    }
}
