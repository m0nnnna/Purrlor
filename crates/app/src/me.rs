//! Someone's own settings: how they sign in, their devices and how the app looks.
use dioxus::prelude::*;
use purrlor_core::now;
use serde_json::{Value, json};

use crate::{people::BlockedList, call::VoiceSettings, dms::{Keys, use_privacy}, host, look::Look, manage::Part, notify::NotifySettings, old::Bring, page, sign_in::Gate, social::{self, To}, state::{At, Open, use_app}, ui::{Dialog, Field, Icon, Tabs}, words, yours::YourData};

#[component]
pub fn Me() -> Element {
    let app = use_app();
    let at = use_signal(|| "Signing in");
    // Who runs the server is told what is reported to it.
    let admin = use_resource(move || async move { host::request("GET", "auth/me", None).await.ok().is_some_and(|me| me["admin"] == true) });
    let name = use_memo(move || app.account().map(|account| account.name).unwrap_or_default());
    let mut sure = use_signal(|| false);
    let unsent = app.now().and_then(|client| client.unsent().ok()).unwrap_or(0);
    let privacy = use_privacy();
    let no_key = use_memo(move || privacy().open && !privacy().backup && !app.look(|store| store.dms()).is_empty());
    let leave = move |_| async move {
        if (unsent > 0 || no_key()) && !sure() {
            return sure.set(true);
        }
        // Not in this window's own time: it goes away once the server says who is signed out.
        dioxus::core::spawn_forever(async move {
            if host::sign_out(app.now()).await {
                crate::system::forget(false);
                host::reload();
            } else {
                app.say_bad("The server can't be reached, so you can't be signed out now.");
            }
        });
    };
    rsx! {
        Dialog { title: "You", wide: true, onclose: move |()| app.close(),
            div { class: "settings",
                Tabs { names: tabs(), at }
                div { class: "body",
                    p { class: "quiet", "Signed in as {name}" }
                    To { at: At::Person(social::handle(&name(), &social::home(app))), class: "link", "Your profile" }
                    if admin() == Some(true) {
                        To { at: At::Manage(Part::Overview), class: "link", "Server admin" }
                    }
                    button { class: "link", r#type: "button", onclick: move |_| app.show(Open::Welcome), "Show me around" }
                    match at() {
                        "Devices" => rsx! { Devices {} },
                        "Messages" => rsx! { Keys {} if privacy().open { Bring {} } },
                        "Look" => rsx! { Look {} },
                        "Notifications" => rsx! { NotifySettings {} },
                        "Calls" => rsx! { VoiceSettings {} },
                        "Emotes" => rsx! { crate::everyone::SharedEmotes {} },
                        "Blocked" => rsx! { BlockedList {} },
                        "Your data" => rsx! { YourData {} },
                        "Desktop" => desktop_settings(),
                        "Install" => install(),
                        _ => rsx! { Security {} },
                    }
                    hr {}
                    if sure() {
                        if unsent > 0 {
                            p { class: "wrong", role: "alert", "Not everything you did has been sent yet. If you sign out now, that is lost." }
                        }
                        if no_key() {
                            p { class: "wrong", role: "alert", "You have no recovery key. If no other device of yours is signed in, your direct messages can never be opened again. Make one under Messages first." }
                        }
                    }
                    button { class: "wide danger", onclick: leave, if sure() { "Sign out anyway" } else { "Sign out" } }
                }
            }
        }
    }
}

fn tabs() -> Vec<&'static str> {
    let mut names = vec!["Signing in", "Devices", "Messages", "Notifications", "Calls", "Emotes", "Look", "Blocked", "Your data"];
    if cfg!(feature = "desktop") {
        names.push("Desktop");
    }
    if cfg!(target_family = "wasm") {
        names.push("Install");
    }
    names
}

fn install() -> Element {
    #[cfg(target_family = "wasm")]
    return rsx! { crate::web_app::Install {} };
    #[cfg(not(target_family = "wasm"))]
    rsx! {}
}

fn desktop_settings() -> Element {
    #[cfg(feature = "desktop")]
    return rsx! { crate::installed::Settings {} };
    #[cfg(not(feature = "desktop"))]
    rsx! {}
}

/// When a server only lets people in with a second step, and they have none yet.
#[component]
pub fn SetUp(ondone: EventHandler<()>) -> Element {
    let mut had = use_signal(|| false);
    rsx! {
        Gate { title: "Add a second step",
            p { "This server asks everyone for more than a password. Add a passkey or an authenticator app to go on." }
            Security { onsecond: move |has| had.set(has) }
            button { class: "main", disabled: !had(), onclick: move |_| ondone.call(()), "Go on" }
        }
    }
}

/// The passwords, passkeys and codes. All of these ask to confirm it's them.
#[component]
fn Security(#[props(default)] onsecond: Option<EventHandler<bool>>) -> Element {
    let app = use_app();
    let mut again = use_signal(|| 0_u32);
    let me = use_resource(move || async move {
        again.read();
        let me = host::request("GET", "auth/me", None).await.ok()?;
        if let Some(tell) = onsecond {
            tell.call(me["second"].as_array().is_some_and(|steps| !steps.is_empty()));
        }
        Some(me)
    });
    // Shown once: the server only keeps a hash of them.
    let mut fresh = app.fresh;
    let codes = use_memo(move || fresh.read().codes.clone());
    let adding = use_memo(move || fresh.read().authenticator.clone());
    let (mut password, mut code) = (use_signal(String::new), use_signal(String::new));
    let mut changed = move |answer: &Value| {
        if let Some(new) = answer["recovery_codes"].as_array() {
            fresh.write().codes = new.iter().filter_map(|code| code.as_str().map(str::to_owned)).collect();
        }
        again += 1;
    };
    let new_password = move |event: FormEvent| async move {
        event.prevent_default();
        if app.ask("POST", "auth/password", Some(json!({ "password": password() }))).await.is_some() {
            password.set(String::new());
            app.say("The password is changed. Your other devices are signed out.");
        }
    };
    let add_passkey = move |_| async move {
        let Some(start) = app.ask("POST", "auth/passkeys/start", None).await else { return };
        let credential = match host::ask_passkey("create", &start["options"]).await {
            Ok(Some(credential)) => credential,
            Ok(None) => return,
            Err(()) => return app.say_bad("This device already has a passkey for this account."),
        };
        if let Some(answer) = app.ask("POST", "auth/passkeys/finish", Some(json!({ "ticket": start["ticket"], "credential": credential, "name": host::app_name() }))).await {
            changed(&answer);
        }
    };
    let add_authenticator = move |_| async move {
        let Some(start) = app.ask("POST", "auth/authenticator/start", None).await else { return };
        let part = |name: &str| start[name].as_str().unwrap_or_default().to_owned();
        code.set(String::new());
        fresh.write().authenticator = Some((part("ticket"), part("secret"), part("address")));
    };
    let finish_authenticator = move |event: FormEvent| async move {
        event.prevent_default();
        let Some((ticket, ..)) = adding() else { return };
        let digits: String = code().chars().filter(char::is_ascii_digit).collect();
        match host::request("POST", "auth/authenticator/finish", Some(json!({ "ticket": ticket, "code": digits }))).await {
            Ok(answer) => {
                fresh.write().authenticator = None;
                changed(&answer);
            }
            Err(failure) if failure.code == purrlor_core::protocol::Code::SignedOut => app.say_bad("That code isn't right. Check that your phone's clock is."),
            Err(failure) => app.say_bad(words::failure(&failure)),
        }
    };
    let remove = move |path: String| {
        spawn(async move {
            if let Some(answer) = app.ask("DELETE", &path, None).await {
                changed(&answer);
            }
        });
    };
    let new_codes = move |_| async move {
        if let Some(answer) = app.ask("POST", "auth/recovery-codes", None).await {
            changed(&answer);
        }
    };

    let Some(loaded) = me() else { return rsx! { p { class: "quiet", "Loading…" } } };
    let Some(me) = loaded else { return rsx! { p { class: "wrong", "The server can't be reached, so this can't be changed now." } } };
    let has = |step: &str| me["second"].as_array().is_some_and(|steps| steps.iter().any(|there| there == step));
    let passkeys = me["passkeys"].as_array().cloned().unwrap_or_default();
    let left = me["recovery_codes_left"].as_i64().unwrap_or(0);
    rsx! {
        if !codes.read().is_empty() {
            section { class: "codes",
                h3 { "Your recovery codes" }
                p { "Keep them somewhere safe, away from this device. Each gets you in once if you lose your other step. They aren't shown again." }
                ol { for code in codes() { li { key: "{code}", code { "{code}" } } } }
                div { class: "row",
                    button { class: "wide", onclick: move |_| { page::call("copy", &[json!(codes().join("\n"))]); app.say("Copied."); }, Icon { name: "copy" } "Copy them" }
                    button { class: "main", onclick: move |_| fresh.write().codes = vec![], "I have kept them" }
                }
            }
        }
        h3 { "Passkeys" }
        p { class: "quiet", "Sign in with your fingerprint, face or a security key, without a password." }
        ul { class: "things",
            for key in passkeys {
                li { key: "{key[\"id\"]}",
                    div { b { {key["name"].as_str().unwrap_or("Passkey")} } small { if let Some(used) = key["used"].as_i64() { "Last used: {words::moment(used, now())}" } else { "Not used yet" } } }
                    button { class: "plain danger", "aria-label": "Remove this passkey", title: "Remove it", onclick: move |_| remove(format!("auth/passkeys/{}", key["id"].as_str().unwrap_or_default())), Icon { name: "trash" } }
                }
            }
        }
        if host::has_passkeys() {
            button { class: "wide", onclick: add_passkey, Icon { name: "key" } "Add a passkey" }
        } else {
            p { class: "quiet", if host::WEB { "This browser can't make passkeys." } else { "Add passkeys in your browser, at {host::origin()}." } }
        }
        h3 { "Authenticator app" }
        if has("totp") {
            div { class: "row", p { "On" } button { class: "wide danger", onclick: move |_| remove("auth/authenticator".into()), "Turn it off" } }
        } else if let Some((_, secret, address)) = adding() {
            form { onsubmit: finish_authenticator,
                p { "Scan this with the app, then enter the code it shows." }
                Code { text: address }
                p { class: "quiet", "Or enter this key: " code { "{secret}" } }
                Field { label: "Code", value: code, autocomplete: "one-time-code", numeric: true }
                div { class: "row",
                    button { class: "wide", r#type: "button", onclick: move |_| fresh.write().authenticator = None, "Not now" }
                    button { class: "main", disabled: code.read().trim().is_empty(), "Turn it on" }
                }
            }
        } else {
            button { class: "wide", onclick: add_authenticator, "Add an authenticator app" }
        }
        if has("recovery") || left > 0 || has("totp") || has("passkey") {
            h3 { "Recovery codes" }
            div { class: "row", p { "{left} left" } button { class: "wide", onclick: new_codes, "Make new ones" } }
        }
        if onsecond.is_none() {
            h3 { "Password" }
            form { onsubmit: new_password,
                Field { label: "New password", value: password, kind: "password", autocomplete: "new-password", hint: "At least 8 characters. Your other devices are signed out." }
                button { class: "wide", disabled: password.read().chars().count() < 8, "Change it" }
            }
        }
    }
}

/// A code to scan, drawn as squares on white so that every camera reads it.
#[component]
fn Code(text: String) -> Element {
    let Ok(code) = qrcode::QrCode::new(text.as_bytes()) else { return rsx! {} };
    let width = code.width();
    let dark: String = code.to_colors().iter().enumerate().filter(|(_, color)| **color == qrcode::Color::Dark).map(|(at, _)| format!("M{} {}h1v1h-1z", at % width + 4, at / width + 4)).collect();
    rsx! {
        svg { class: "qr", view_box: "0 0 {width + 8} {width + 8}", role: "img", "aria-label": "Code to scan with an authenticator app", "shape-rendering": "crispEdges",
            rect { width: "100%", height: "100%", fill: "#fff" }
            path { d: "{dark}", fill: "#000" }
        }
    }
}

/// What one of one's devices is called, and a form to call it something else.
#[component]
fn DeviceName(id: String, by: String, name: String, when: String, onnamed: EventHandler<()>) -> Element {
    let app = use_app();
    let mut new = use_signal(|| None::<String>);
    let about = if name.is_empty() { when } else { format!("{by}. {when}") };
    let shown = if name.is_empty() { by.clone() } else { name.clone() };
    let field = format!("device-{id}");
    let Some(now) = new() else {
        return rsx! {
            div { b { "{shown}" } small { "{about}" } }
            button { class: "link", r#type: "button", "aria-label": "Rename {shown}", onclick: move |_| { new.set(Some(name.clone())); page::opened(&field); }, "Rename" }
        };
    };
    let save = move |event: FormEvent| {
        event.prevent_default();
        let (path, name) = (format!("auth/sessions/{id}"), new.peek().clone().unwrap_or_default());
        async move {
            if app.ask("PUT", &path, Some(json!({ "name": name.trim() }))).await.is_some() {
                new.set(None);
                onnamed.call(());
            }
        }
    };
    rsx! {
        form { class: "renaming", onsubmit: save,
            input { id: "{field}", maxlength: "60", placeholder: "{by}", "aria-label": "Name of this device", value: "{now}", oninput: move |event| new.set(Some(event.value())) }
            button { class: "wide", "Save" }
            button { class: "link", r#type: "button", onclick: move |_| new.set(None), "Cancel" }
        }
    }
}

#[component]
fn Devices() -> Element {
    let app = use_app();
    let mut again = use_signal(|| 0_u32);
    let sessions = use_resource(move || async move {
        again.read();
        host::request("GET", "auth/sessions", None).await.ok()
    });
    let Some(loaded) = sessions() else { return rsx! { p { class: "quiet", "Loading…" } } };
    let Some(Value::Array(all)) = loaded else { return rsx! { p { class: "wrong", "The server can't be reached." } } };
    rsx! {
        ul { class: "things",
            for device in all {
                li { key: "{device[\"id\"]}",
                    DeviceName { id: device["id"].as_str().unwrap_or_default().to_owned(), by: device["app"].as_str().unwrap_or("Unknown").to_owned(), name: device["name"].as_str().unwrap_or_default().to_owned(),
                        when: if device["this"] == true { "This device".to_owned() } else { format!("Last used: {}", words::moment(device["used"].as_i64().unwrap_or(0), now())) },
                        onnamed: move |()| again += 1,
                    }
                    if device["this"] != true {
                        button { class: "link danger", onclick: move |_| {
                            let path = format!("auth/sessions/{}", device["id"].as_str().unwrap_or_default());
                            async move {
                                app.ask("DELETE", &path, None).await;
                                again += 1;
                            }
                        }, "Sign out" }
                    }
                }
            }
        }
    }
}
