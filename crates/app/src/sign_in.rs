//! Getting in: a password or passkey and the second step, a new account, and letting the desktop app in.
use dioxus::prelude::*;
use purrlor_core::protocol::Code;
use serde_json::{Value, json};

#[cfg(target_family = "wasm")]
use crate::terms::Terms;
use crate::{host, state::{At, use_app}, terms::Agreed, ui::{Field, Icon}, words};

/// The frame around all of these.
#[component]
pub fn Gate(title: String, children: Element, beside: Option<Element>) -> Element {
    let class = if beside.is_some() { "gate entry" } else { "gate" };
    rsx! {
        main { class,
            div { class: "card",
                p { class: "mark", "Purrlor" }
                h1 { "{title}" }
                {children}
            }
            {beside}
        }
    }
}

#[cfg(target_family = "wasm")]
fn why(code: Code) -> &'static str {
    match code {
        Code::SignedOut => "The name or password isn't right.",
        other => words::why(other),
    }
}

#[cfg(target_family = "wasm")]
/// The browser's sign-in. `onin` is called once there is a session.
#[component]
pub fn SignIn(onin: EventHandler<()>, #[props(default)] making: bool, onback: Option<EventHandler<()>>) -> Element {
    let mut making = use_signal(|| making);
    let (name, mut password) = (use_signal(String::new), use_signal(String::new));
    let mut wrong = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut terms = use_signal(|| false);
    // What the second step can be, and the ticket for it.
    let mut second = use_signal(|| None::<(Vec<String>, String)>);
    let server = use_resource(|| async { host::request("GET", "server", None).await.unwrap_or_default() });
    let about = server().unwrap_or_default();
    let (domain, open) = (about["domain"].as_str().unwrap_or_default().to_owned(), about["sign_up"] == true);
    // What this server wants to know besides a name and a password.
    let (with_code, with_email) = (about["sign_up_code"] == true, about["sign_up_email"] == true);
    let (code, email) = (use_signal(String::new), use_signal(String::new));
    // An account that is made once the code in a mail is here.
    let mut confirming = use_signal(|| None::<String>);

    let passkey = move |ticket: Option<String>| async move {
        busy.set(true);
        wrong.set(String::new());
        match with_passkey(ticket).await {
            Ok(true) => onin.call(()),
            Ok(false) => {}
            Err(text) => wrong.set(text),
        }
        busy.set(false);
    };
    let submit = move |event: FormEvent| async move {
        event.prevent_default();
        if busy() {
            return;
        }
        busy.set(true);
        wrong.set(String::new());
        let path = if making() { "auth/sign-up" } else { "auth/login" };
        let mut asked = json!({ "name": name(), "password": password(), "app": host::app_name() });
        if making() {
            (asked["code"], asked["email"]) = (code().into(), email().into());
        }
        match host::request("POST", path, Some(asked)).await {
            Ok(answer) if answer["confirm"].is_string() => confirming.set(answer["confirm"].as_str().map(str::to_owned)),
            Ok(answer) => {
                password.set(String::new());
                match answer["ticket"].as_str() {
                    Some(ticket) => {
                        let steps = answer["second"].as_array().map(|steps| steps.iter().filter_map(|step| step.as_str().map(str::to_owned)).collect()).unwrap_or_default();
                        second.set(Some((steps, ticket.into())));
                    }
                    None => onin.call(()),
                }
            }
            Err(failure) => wrong.set(match (failure.code, making()) {
                (Code::Conflict, true) => "That name is taken.".into(),
                (Code::SignedOut, true) => "That sign-up code isn't right.".into(),
                (Code::HomeOffline, true) if with_email => "The mail with your code couldn't be sent. Try again in a while.".into(),
                (Code::BadRequest, true) if with_email && !email().contains('@') => "That isn't an email address.".into(),
                (Code::BadRequest, true) => "Use 2 to 32 letters, digits, dots, dashes or underscores for the name, and at least 8 characters for the password.".into(),
                (Code::SlowDown, _) => words::failure(&failure),
                (code, _) => why(code).into(),
            }),
        }
        busy.set(false);
    };

    let mut plain = use_signal(|| false);
    if let Some((steps, ticket)) = second() {
        return rsx! { Second { steps, ticket, onin, onback: move |()| second.set(None) } };
    }
    if let Some(ticket) = confirming() {
        return rsx! { ConfirmEmail { ticket, email: email(), onin, onback: move |()| confirming.set(None) } };
    }
    // Whoever comes from reading has seen them. They wait until the form is there.
    let newest = (!making() && onback.is_none()).then(|| rsx! { if server().is_some() { crate::visitor::Newest {} } });
    let shown_as = if making() && plain() { "text" } else { "password" };
    let password_kind = if making() { "new-password" } else { "current-password" };
    rsx! {
        Gate { title: if making() { "Make an account" } else { "Sign in" }, beside: newest,
            form { onsubmit: submit,
                Field { label: "Name", value: name, autocomplete: "username", focus: true, hint: if domain.is_empty() { String::new() } else { format!("on {domain}") } }
                Field { label: "Password", value: password, kind: shown_as, autocomplete: password_kind }
                if making() {
                    // One that was mistyped can't be found out later, and nobody can mail another.
                    label { class: "check", input { r#type: "checkbox", checked: plain(), onchange: move |event| plain.set(event.checked()) } "Show what I typed" }
                }
                if making() && with_email {
                    Field { label: "Email address", value: email, kind: "email", autocomplete: "email", hint: "You get a code there. Only the people who run this server can see the address." }
                }
                if making() && with_code {
                    Field { label: "Sign-up code", value: code, most: 100, hint: "From the people who run this server." }
                }
                if !wrong().is_empty() {
                    p { class: "wrong", role: "alert", "{wrong}" }
                }
                button { class: "main", disabled: busy(), if making() { "Make account" } else { "Sign in" } }
            }
            if !making() && host::has_passkeys() {
                button { class: "wide", r#type: "button", disabled: busy(), onclick: move |_| passkey(None), Icon { name: "key" } "Use a passkey" }
            }
            if open {
                button { class: "link", r#type: "button", onclick: move |_| { wrong.set(String::new()); making.toggle(); },
                    if making() { "I have an account" } else { "Make an account" }
                }
            }
            button { class: "link", r#type: "button", onclick: move |_| crate::page::call("lookAround", &[json!(true)]), "Take a look around without one" }
            if let Some(onback) = onback {
                button { class: "link", r#type: "button", onclick: move |_| onback.call(()), "Back to reading" }
            }
            Agreed { lead: if making() { "By making an account you agree to this server's" } else { "By signing in you agree to this server's" }, onread: move |()| terms.set(true) }
        }
        if terms() {
            Terms { onclose: move |()| terms.set(false) }
        }
    }
}

/// The code from the mail, which makes the account.
#[cfg(target_family = "wasm")]
#[component]
fn ConfirmEmail(ticket: String, email: String, onin: EventHandler<()>, onback: EventHandler<()>) -> Element {
    let code = use_signal(String::new);
    let mut wrong = use_signal(String::new);
    let ticket = use_signal(|| ticket);
    // Too late, or wrong too often.
    let mut over = use_signal(|| false);
    let submit = move |event: FormEvent| async move {
        event.prevent_default();
        match host::request("POST", "auth/sign-up/confirm", Some(json!({ "confirm": ticket(), "code": code(), "app": host::app_name() }))).await {
            Ok(_) => onin.call(()),
            Err(failure) => {
                over.set(failure.code == Code::NotFound);
                wrong.set(match failure.code {
                    Code::SignedOut => "That code isn't right.".into(),
                    Code::NotFound => "That code isn't good any more. Start again to get another.".into(),
                    Code::Conflict => "That name or address was taken meanwhile. Start again with another.".into(),
                    _ => words::failure(&failure),
                });
            }
        }
    };
    rsx! {
        Gate { title: "Look at your mail",
            p { "A mail with a code is on its way to " b { "{email}" } ". If it isn't there in a few minutes, look among the spam." }
            form { onsubmit: submit,
                Field { label: "Code from the mail", value: code, autocomplete: "one-time-code", numeric: true, focus: true }
                if !wrong().is_empty() {
                    p { class: "wrong", role: "alert", "{wrong}" }
                }
                button { class: "main", disabled: over() || code().trim().is_empty(), "Make account" }
            }
            button { class: "link", r#type: "button", onclick: move |_| onback.call(()), "Start again" }
        }
    }
}

#[cfg(target_family = "wasm")]
/// `Ok(false)` if the person changed their mind.
async fn with_passkey(ticket: Option<String>) -> Result<bool, String> {
    let said = |failure| words::failure(&failure);
    let start = host::request("POST", "auth/passkey/start", Some(json!({ "ticket": ticket }))).await.map_err(said)?;
    let Ok(Some(credential)) = host::ask_passkey("get", &start["options"]).await else { return Ok(false) };
    let body = json!({ "ticket": start["ticket"], "credential": credential, "app": host::app_name() });
    match host::request("POST", "auth/passkey/finish", Some(body)).await {
        Ok(_) => Ok(true),
        Err(failure) if failure.code == Code::SignedOut => Err("This server doesn't know that passkey.".into()),
        Err(failure) => Err(said(failure)),
    }
}

#[cfg(target_family = "wasm")]
#[component]
fn Second(steps: Vec<String>, ticket: String, onin: EventHandler<()>, onback: EventHandler<()>) -> Element {
    let has = |step: &str| steps.iter().any(|there| there == step);
    let (codes, passkeys) = (has("totp"), has("passkey") && host::has_passkeys());
    let mut code = use_signal(String::new);
    let mut recovery = use_signal(|| !codes && !passkeys);
    let mut wrong = use_signal(String::new);
    let ticket = use_signal(|| ticket);
    let failed = move |failure: purrlor_core::protocol::Failure| {
        // The time for the second step ran out.
        if failure.code == Code::BadRequest || failure.code == Code::NotFound {
            onback.call(());
        }
        wrong.set(if failure.code == Code::SignedOut { "That code isn't right.".into() } else { words::failure(&failure) });
    };
    let submit = move |event: FormEvent| {
        event.prevent_default();
        let mut failed = failed;
        async move {
            match host::request("POST", "auth/second", Some(json!({ "ticket": ticket(), "code": code().trim(), "app": host::app_name() }))).await {
                Ok(_) => onin.call(()),
                Err(failure) => failed(failure),
            }
        }
    };
    let passkey = move |_| async move {
        wrong.set(String::new());
        match with_passkey(Some(ticket())).await {
            Ok(true) => onin.call(()),
            Ok(false) => {}
            Err(text) => wrong.set(text),
        }
    };
    rsx! {
        Gate { title: "One more step",
            if passkeys && !recovery() {
                button { class: "main", r#type: "button", onclick: passkey, Icon { name: "key" } "Use your passkey" }
            }
            if codes || recovery() {
                form { onsubmit: submit,
                    if recovery() {
                        Field { label: "Recovery code", value: code, focus: true, hint: "Each one works once." }
                    } else {
                        Field { label: "Code from your authenticator app", value: code, autocomplete: "one-time-code", numeric: true, focus: true }
                    }
                    button { class: if passkeys && !recovery() { "wide" } else { "main" }, disabled: code().trim().is_empty(), "Continue" }
                }
            }
            if !wrong().is_empty() {
                p { class: "wrong", role: "alert", "{wrong}" }
            }
            if has("recovery") && (codes || passkeys) {
                button { class: "link", r#type: "button", onclick: move |_| { code.set(String::new()); wrong.set(String::new()); recovery.toggle(); },
                    if recovery() { "Use the other way" } else { "Use a recovery code" }
                }
            }
            button { class: "link", r#type: "button", onclick: move |_| onback.call(()), "Start again" }
        }
    }
}

/// The desktop app's sign-in, which happens in the browser.
#[cfg(not(target_family = "wasm"))]
#[component]
pub fn PickServer(onin: EventHandler<()>) -> Element {
    let server = use_signal(server_before);
    let mut waiting = use_signal(|| false);
    let mut wrong = use_signal(String::new);
    let submit = move |event: FormEvent| async move {
        event.prevent_default();
        if waiting() {
            return;
        }
        waiting.set(true);
        wrong.set(String::new());
        match host::sign_in(&server()).await {
            Ok(()) => onin.call(()),
            Err(failure) if failure.code == Code::HomeOffline => wrong.set("No Purrlor server answers there, or nobody confirmed in the browser.".into()),
            Err(failure) => wrong.set(words::failure(&failure)),
        }
        waiting.set(false);
    };
    rsx! {
        Gate { title: "Which server?",
            form { onsubmit: submit,
                Field { label: "Server address", value: server, placeholder: "purr.example", focus: true, hint: "You sign in with your browser, so passkeys and saved passwords work." }
                if waiting() {
                    p { role: "status", "Waiting for your browser…" }
                    {give_up()}
                }
                if !wrong().is_empty() {
                    p { class: "wrong", role: "alert", "{wrong}" }
                }
                button { class: "main", disabled: waiting() || server().trim().is_empty(), "Open the browser" }
            }
            // The page to sign in or up on has them too. Here it isn't known yet whether a server answers there.
            if !server().trim().is_empty() {
                Agreed { lead: "By signing in you agree to that server's", onread: move |()| host::leave_for(&format!("{}/terms.html", host::address(&server()))) }
            }
        }
    }
}

/// On a phone the browser may be left without an answer, and nothing times out soon.
#[cfg(not(target_family = "wasm"))]
fn give_up() -> Element {
    #[cfg(target_os = "android")]
    return rsx! { button { class: "link", r#type: "button", onclick: move |_| crate::android::stop_waiting(), "Cancel" } };
    #[cfg(not(target_os = "android"))]
    rsx! {}
}

/// The server the app before this one used.
#[cfg(not(target_family = "wasm"))]
fn server_before() -> String {
    #[cfg(feature = "desktop")]
    return crate::installed::server_before();
    #[cfg(target_os = "android")]
    return crate::android::server_before();
    #[cfg(not(any(feature = "desktop", target_os = "android")))]
    String::new()
}

/// The browser's half of that: whether to let the app on this computer in.
#[component]
pub fn Connect() -> Element {
    let app = use_app();
    let asked = use_hook(host::search);
    let part = |name: &str| asked.trim_start_matches('?').split('&').find_map(|pair| pair.strip_prefix(name)?.strip_prefix('=')).unwrap_or_default().to_owned();
    let (challenge, port, done) = (part("challenge"), part("port").parse::<u16>().ok(), part("done") == "1");
    // The phone's app takes the code from a link, the desktop's from itself.
    let phone = part("app") == "android";
    // The way back, to press if the browser didn't take it by itself.
    let mut back = use_signal(|| None::<String>);
    let name = app.account().map(|account| account.name).unwrap_or_default();
    if done {
        return rsx! { Gate { title: "The app is signed in", p { "You can close this page." } } };
    }
    if let Some(back) = back() {
        return rsx! { Gate { title: "Back to the app", a { class: "main", href: "{back}", "Open Purrlor" } p { class: "quiet", "If nothing happens, start again from the app." } } };
    }
    if challenge.is_empty() || (port.is_none() && !phone) {
        return rsx! { Gate { title: "Nothing to connect", p { "Start from the app." } button { class: "wide", onclick: move |_| app.move_to(At::Home), "Open Purrlor" } } };
    }
    let allow = move |_| {
        let challenge = challenge.clone();
        async move {
            let Some(answer) = app.ask("POST", "auth/app/code", Some(json!({ "challenge": challenge }))).await else { return };
            if let Some(code) = answer["code"].as_str() {
                // Always this device: a link can't send the code anywhere else. The app's link is one only an
                // app can take, and the code is no use without what that app kept to itself.
                let to = match port {
                    Some(port) if !phone => format!("http://127.0.0.1:{port}/?code={code}"),
                    _ => format!("net.meowops.purrlor://signed-in?code={code}"),
                };
                if phone {
                    back.set(Some(to.clone()));
                }
                host::leave_for(&to);
            }
        }
    };
    rsx! {
        Gate { title: if phone { "Let the Android app in?" } else { "Let the desktop app in?" },
            p { "The Purrlor app on this " {if phone { "phone" } else { "computer" }} " will be signed in as " b { "{name}" } "." }
            p { class: "quiet", "Only go on if you just started this from the app yourself." }
            button { class: "main", onclick: allow, "Let it in" }
            button { class: "link", onclick: move |_| app.move_to(At::Home), "Cancel" }
        }
    }
}

/// Confirms it's them, for changes to how they sign in.
#[component]
pub fn Confirm() -> Element {
    let app = use_app();
    let me = use_resource(|| async { host::request("GET", "auth/me", None).await.unwrap_or_default() });
    let steps: Vec<Value> = me().and_then(|me| me["second"].as_array().cloned()).unwrap_or_default();
    let has = |step: &str| steps.iter().any(|there| there == step);
    let (loaded, codes, passkeys) = (me().is_some(), has("totp") || has("recovery"), has("passkey") && host::has_passkeys());
    let text = use_signal(String::new);
    let mut wrong = use_signal(String::new);
    let finish = move |sure: bool| {
        if let Some(waiting) = app.confirming.peek().as_ref().and_then(|waiting| waiting.take()) {
            let _ = waiting.send(sure);
        }
    };
    let with_second = !steps.is_empty();
    let submit = move |event: FormEvent| async move {
        event.prevent_default();
        let body = if with_second { json!({ "code": text().trim() }) } else { json!({ "password": text() }) };
        match host::request("POST", "auth/step-up", Some(body)).await {
            Ok(_) => finish(true),
            Err(failure) if failure.code == Code::SignedOut => wrong.set("That isn't right.".into()),
            Err(failure) => wrong.set(words::failure(&failure)),
        }
    };
    let passkey = move |_| async move {
        let Ok(start) = host::request("POST", "auth/step-up/passkey", None).await else { return wrong.set("That didn't work.".into()) };
        let Ok(Some(credential)) = host::ask_passkey("get", &start["options"]).await else { return };
        match host::request("POST", "auth/step-up", Some(json!({ "ticket": start["ticket"], "credential": credential }))).await {
            Ok(_) => finish(true),
            Err(failure) => wrong.set(words::failure(&failure)),
        }
    };
    rsx! {
        crate::ui::Dialog { title: "Confirm it's you", onclose: move |()| finish(false),
            div { class: "body",
                if loaded {
                    if passkeys {
                        button { class: "main", r#type: "button", onclick: passkey, Icon { name: "key" } "Use your passkey" }
                    }
                    if !with_second || codes {
                        form { onsubmit: submit,
                            if with_second {
                                Field { label: "Authenticator or recovery code", value: text, autocomplete: "one-time-code", focus: true }
                            } else {
                                Field { label: "Your password", value: text, kind: "password", autocomplete: "current-password", focus: true }
                            }
                            button { class: if passkeys { "wide" } else { "main" }, disabled: text().is_empty(), "Continue" }
                        }
                    }
                }
                if !wrong().is_empty() {
                    p { class: "wrong", role: "alert", "{wrong}" }
                }
            }
        }
    }
}
