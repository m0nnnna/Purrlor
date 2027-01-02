//! What a server's admins see and set: how things are, what is on, the people, other servers, and what the admins
//! did. The server checks all of it again, and asks for a confirmation before anything changes.
mod everyone;
mod health;
pub use everyone::Emotes;

use dioxus::prelude::*;
use purrlor_core::{now, protocol::Id};
use serde_json::{Value, json};

use crate::{host, page, shell::when, state::{App, At, Open, use_app}, ui::{Avatar, Dialog, Field, Icon, Pick, Switch}, words};

/// The parts of it, which are also in the page's address.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Part {
    #[default]
    Overview,
    Features,
    People,
    Servers,
    Emotes,
    Badges,
    Bugs,
    Files,
    Health,
    Log,
}

impl Part {
    const ALL: [Self; 10] = [Self::Overview, Self::Features, Self::People, Self::Servers, Self::Emotes, Self::Badges, Self::Bugs, Self::Files, Self::Health, Self::Log];

    pub fn read(text: &str) -> Self {
        Self::ALL.into_iter().find(|part| part.address() == text).unwrap_or_default()
    }

    pub fn address(self) -> &'static str {
        match self {
            Self::Overview => "overview",
            Self::Features => "features",
            Self::People => "people",
            Self::Servers => "servers",
            Self::Emotes => "emotes",
            Self::Badges => "badges",
            Self::Bugs => "bugs",
            Self::Files => "files",
            Self::Health => "health",
            Self::Log => "log",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Features => "Features",
            Self::People => "People",
            Self::Servers => "Servers",
            Self::Emotes => "Emotes",
            Self::Badges => "Badges",
            Self::Bugs => "Bug reports",
            Self::Files => "Files",
            Self::Health => "Errors",
            Self::Log => "Log",
        }
    }
}

fn text<'a>(of: &'a Value, what: &str) -> &'a str {
    of[what].as_str().unwrap_or_default()
}

fn list(of: &Value, what: &str) -> Vec<Value> {
    of[what].as_array().cloned().unwrap_or_default()
}

fn on(of: &Value, what: &str) -> bool {
    of[what] == true
}

/// `1.4 GB`, counted as drives are sold.
fn size(bytes: i64) -> String {
    let bytes = bytes as f64;
    if bytes >= 1e9 { format!("{:.1} GB", bytes / 1e9) } else { format!("{:.1} MB", bytes / 1e6) }
}

fn copy(app: App, what: &str) {
    page::call("copy", &[json!(what)]);
    app.say("Copied.");
}

/// What was asked of the server: nothing yet, an answer, or why there is none.
type Asked = Option<Result<Value, String>>;

async fn get(path: &str) -> Result<Value, String> {
    host::request("GET", path, None).await.map_err(|failure| words::failure(&failure))
}

const WHY: &str = "Why? It goes into the log. (you can leave this empty)";

/// Something that wants a yes first, and may want to know why.
#[derive(Debug, Clone, PartialEq)]
struct Sure {
    title: String,
    about: &'static str,
    yes: &'static str,
    method: &'static str,
    path: String,
    body: Value,
    /// What the field is called that one can write something in.
    reason: Option<&'static str>,
    danger: bool,
}

#[component]
fn Certain(sure: Signal<Option<Sure>>, ondone: EventHandler<Value>) -> Element {
    let app = use_app();
    let mut sure = sure;
    let mut reason = use_signal(String::new);
    let mut busy = use_signal(|| false);
    // What was written for one thing isn't said of the next.
    use_effect(move || {
        sure.read();
        reason.set(String::new());
    });
    let go = move |event: FormEvent| async move {
        event.prevent_default();
        let Some(chosen) = sure.peek().clone() else { return };
        let mut body = chosen.body;
        if chosen.reason.is_some() {
            body["reason"] = json!(reason.peek().trim());
        }
        busy.set(true);
        let answer = app.ask(chosen.method, &chosen.path, (!body.is_null()).then_some(body)).await;
        busy.set(false);
        if let Some(answer) = answer {
            // First: the window goes with what it was about, and this with the window.
            ondone.call(answer);
            sure.set(None);
        }
    };
    let Some(chosen) = sure() else { return rsx! {} };
    rsx! {
        Dialog { title: chosen.title, onclose: move |()| sure.set(None),
            form { class: "body", onsubmit: go,
                p { {chosen.about} }
                if let Some(label) = chosen.reason {
                    Field { label, value: reason, most: 500 }
                }
                div { class: "row",
                    button { class: "wide", r#type: "button", "data-focus": "true", onclick: move |_| sure.set(None), "Cancel" }
                    button { class: if chosen.danger { "main danger" } else { "main" }, disabled: busy(), {chosen.yes} }
                }
            }
        }
    }
}

#[component]
pub fn Manage(part: Part) -> Element {
    let app = use_app();
    rsx! {
        main { class: "social manage", "aria-label": "Server admin",
            header {
                if (app.narrow)() {
                    button { class: "plain", "aria-label": "Back", onclick: move |_| app.back(At::Home), Icon { name: "back" } }
                }
                h2 { "Server admin" }
            }
            nav { class: "places", "aria-label": "Server admin",
                for one in Part::ALL {
                    button { key: "{one.address()}", r#type: "button", "aria-current": if one == part { "page" }, onclick: move |_| app.go(At::Manage(one)), {one.name()} }
                }
                button { r#type: "button", onclick: move |_| app.go(At::Reports(None)), "Reports" }
            }
            div { class: "feed",
                div { class: "column",
                    match part {
                        Part::Overview => rsx! { Overview {} },
                        Part::Features => rsx! { Features {} },
                        Part::People => rsx! { People {} },
                        Part::Servers => rsx! { Servers {} },
                        Part::Emotes => rsx! { everyone::Emotes {} },
                        Part::Badges => rsx! { everyone::Badges {} },
                        Part::Bugs => rsx! { everyone::Bugs {} },
                        Part::Files => rsx! { health::Files {} },
                        Part::Health => rsx! { health::Health {} },
                        Part::Log => rsx! { Log {} },
                    }
                }
            }
        }
    }
}

/// While there is no answer, or none came.
fn waiting(asked: &Asked) -> Element {
    match asked {
        Some(Err(why)) => rsx! { p { class: "wrong", role: "alert", "{why}" } },
        _ => rsx! { p { class: "quiet", role: "status", "Loading…" } },
    }
}

#[component]
fn Overview() -> Element {
    let app = use_app();
    let all = use_resource(move || async move { get("admin/overview").await });
    let sample = use_resource(move || async move { host::request("GET", "terms", None).await.is_ok_and(|terms| terms["sample"] == true) });
    let Some(Ok(all)) = all() else { return waiting(&all()) };
    let count = |what: &str| all["counts"][what].as_i64().unwrap_or(0);
    let runs = |feature: &str, answers: &str| match (on(&all["settings"], feature), &all[answers]) {
        (_, Value::Null) => "Not installed",
        (false, _) => "Off",
        (true, Value::Bool(true)) => "On",
        (true, _) => "On, but its program doesn't answer",
    };
    let facts = [
        ("Connected now", all["connected"].to_string()), ("People", count("people").to_string()), ("Admins", count("admins").to_string()), ("Spaces", count("spaces").to_string()),
        ("Messages", count("messages").to_string()), ("Files", format!("{}, {}", count("files"), size(count("size")))), ("Database", size(count("database"))),
    ];
    let states = [("Calls", runs("calls", "calls_answer")), ("Live streams", runs("streams", "streams_answer")), ("Making accounts", if on(&all["settings"], "sign_up") { "Open to anyone" } else { "Closed" })];
    rsx! {
        h3 { {text(&all, "domain")} }
        dl { class: "facts",
            for (name, value) in facts {
                div { key: "{name}", dt { "{name}" } dd { "{value}" } }
            }
        }
        h3 { "What is on" }
        ul { class: "things",
            for (name, state) in states {
                li { key: "{name}", div { "{name}" small { "{state}" } } button { class: "link", r#type: "button", onclick: move |_| app.go(At::Manage(Part::Features)), "Change" } }
            }
            li { div { "Terms of Service" small { if sample() == Some(true) { "Still the sample. Write your own in custom/terms.html on the server" } else { "In custom/terms.html on the server" } } } button { class: "link", r#type: "button", onclick: move |_| app.show(Open::Terms), "Read" } }
        }
    }
}

/// What someone typed for a number, if it is one that fits.
fn number(text: &str, least: u32, most: u32) -> Option<u32> {
    text.trim().parse().ok().filter(|number| (least..=most).contains(number))
}

#[component]
fn Features() -> Element {
    let mut again = use_signal(|| 0_u32);
    let all = use_resource(move || async move {
        again.read();
        get("admin/overview").await
    });
    let Some(Ok(now)) = all() else { return waiting(&all()) };
    // A new key with every answer, so that what is shown is what the server has: a switch that was refused goes back.
    let key = format!("{}-{now}", again());
    rsx! {
        for key in [key] {
            Set { key: "{key}", now: now.clone(), onchange: move |()| again += 1 }
        }
    }
}

#[component]
fn Set(now: Value, onchange: EventHandler<()>) -> Element {
    let app = use_app();
    let had = now["settings"].clone();
    let shown = |what: &str| had[what].as_str().map_or_else(|| had[what].to_string(), str::to_owned);
    let (upload, video) = (use_signal(|| shown("upload_mb")), use_signal(|| shown("video_mb")));
    let (address, kbps, most) = (use_signal(|| shown("stream_address")), use_signal(|| shown("stream_kbps")), use_signal(|| shown("streams_most")));
    let (uplink, hours, room) = (use_signal(|| shown("uplink_mbps")), use_signal(|| shown("replay_hours")), use_signal(|| shown("replays_gb")));
    let projects = use_signal(|| shown("bug_projects"));
    let (videos, longest) = (use_signal(|| shown("videos_most")), use_signal(|| shown("stream_hours")));
    let (mut code, mut server) = (use_signal(|| shown("sign_up_code")), use_signal(|| shown("mail_server")));
    let (user, password, from) = (use_signal(|| shown("mail_user")), use_signal(|| shown("mail_password")), use_signal(|| shown("mail_from")));
    let to = use_signal(String::new);
    let with_mail = !text(&had, "mail_server").is_empty();
    let change = use_callback(move |new: Value| {
        spawn(async move {
            if app.ask("PATCH", "admin/settings", Some(new)).await.is_some() {
                app.say("Saved.");
            }
            onchange.call(());
        });
    });
    let second = move |who: String| async move {
        if app.ask("PUT", "auth/admin/settings", Some(json!({ "second_step_for": who }))).await.is_some() {
            app.say("Saved.");
        }
        onchange.call(());
    };
    let mail = move |event: FormEvent| {
        event.prevent_default();
        let there = server.peek().trim().to_owned();
        // Most people write only the name of it.
        let there = if there.is_empty() || there.contains("://") { there } else { format!("smtp://{there}") };
        server.set(there.clone());
        change.call(json!({ "mail_server": there, "mail_user": user.peek().trim(), "mail_password": *password.peek(), "mail_from": from.peek().trim() }));
    };
    let try_mail = move |event: FormEvent| async move {
        event.prevent_default();
        if let Some(answer) = app.ask("POST", "admin/mail", Some(json!({ "to": to.peek().trim() }))).await {
            match answer["trouble"].as_str() {
                Some(why) => app.say_bad(format!("It couldn't be sent: {why}")),
                None => app.say("It is sent. Look whether it arrives."),
            }
        }
    };
    let files = move |event: FormEvent| {
        event.prevent_default();
        match (number(&upload.peek(), 1, 4096), number(&video.peek(), 1, 4096), number(&videos.peek(), 1, 100_000)) {
            (Some(upload), Some(video), Some(videos)) => change.call(json!({ "upload_mb": upload, "video_mb": video, "videos_most": videos })),
            _ => app.say_bad("Sizes are whole numbers from 1 to 4096, and videos from 1 to 100000."),
        }
    };
    let streams = move |event: FormEvent| {
        event.prevent_default();
        let numbers = (number(&kbps.peek(), 500, 100_000), number(&most.peek(), 1, 100), number(&uplink.peek(), 1, 100_000), number(&hours.peek(), 0, 8760), number(&room.peek(), 0, 100_000), number(&longest.peek(), 1, 720));
        let (Some(kbps), Some(most), Some(uplink), Some(hours), Some(room), Some(longest)) = numbers else {
            return app.say_bad("One of these isn't a whole number in the range that is given.");
        };
        change.call(json!({ "stream_address": address.peek().trim(), "stream_kbps": kbps, "streams_most": most, "uplink_mbps": uplink, "replay_hours": hours, "replays_gb": room, "stream_hours": longest }));
    };
    let hint = |answers: &Value, program: &str, on: bool| match answers {
        Value::Null => format!("{program} isn't installed beside this server. Run its installer again to add it."),
        Value::Bool(false) if on => format!("It is on, but {program} doesn't answer. Look at the server's log."),
        _ => String::new(),
    };
    let (calls, live) = (on(&had, "calls"), on(&had, "streams"));
    let (calls_there, live_there) = (!now["calls_answer"].is_null(), !now["streams_answer"].is_null());
    let steps = [("nobody", "Nobody has to"), ("admins", "Admins"), ("everyone", "Everyone")].map(|(who, name)| (who.to_owned(), name.to_owned())).to_vec();
    rsx! {
        section { "aria-label": "Joining",
            h3 { "Joining" }
            Switch { label: "Anyone can make an account", hint: "When this is off, only admins make accounts, under People.", on: on(&had, "sign_up"), onchange: move |on| change.call(json!({ "sign_up": on })) }
            if on(&had, "sign_up") {
                form { onsubmit: move |event: FormEvent| { event.prevent_default(); change.call(json!({ "sign_up_code": code.peek().trim() })); },
                    Field { label: "Sign-up code", value: code, most: 100, hint: "Whoever makes an account has to know it. Leave it empty to ask for none." }
                    div { class: "row",
                        button { class: "wide", "Save" }
                        button { class: "link", r#type: "button", onclick: move |_| code.set(Id::new().to_string().chars().rev().filter(char::is_ascii_alphanumeric).take(12).collect()), "Make one up" }
                    }
                }
                Switch { label: "Confirm an email address first", hint: if with_mail { "People get a code by mail, and the account is made once they type it in." } else { "This needs a mail server: set one below." }, on: on(&had, "sign_up_email"), disabled: !with_mail, onchange: move |on| change.call(json!({ "sign_up_email": on })) }
            }
            Pick { label: "Who has to use a second step to sign in", options: steps, at: text(&now, "second_step_for").to_owned(), inline: true, onpick: second }
        }
        section { "aria-label": "Mail",
            h3 { "Mail" }
            form { onsubmit: mail,
                Field { label: "Mail server", value: server, most: 300, placeholder: "smtp://mail.example:587", hint: "What sends the codes that confirm addresses. smtps:// is encrypted from the start, smtp:// once both agree on it. Leave it empty to send no mail." }
                div { class: "pair",
                    Field { label: "Username there", value: user, most: 300 }
                    Field { label: "Password there", value: password, kind: "password", autocomplete: "new-password", most: 1000 }
                }
                Field { label: "Sent from", value: from, most: 254, placeholder: "purrlor@example.com" }
                button { class: "wide", "Save" }
            }
            if with_mail {
                form { onsubmit: try_mail,
                    Field { label: "Send a test to", value: to, kind: "email", most: 254 }
                    button { class: "wide", disabled: to().trim().is_empty(), "Send a test" }
                }
            }
        }
        section { "aria-label": "Files",
            h3 { "Files" }
            form { onsubmit: files,
                div { class: "pair",
                    Field { label: "Largest file, in MB", value: upload, numeric: true }
                    Field { label: "Largest video, in MB", value: video, numeric: true }
                }
                Field { label: "Videos one person can have", value: videos, numeric: true }
                p { class: "quiet", "If nginx or something else is in front of the server, it has to let files of this size through too." }
                button { class: "wide", "Save" }
            }
        }
        section { "aria-label": "Links",
            h3 { "Links" }
            Switch { label: "Show what links lead to", hint: "This server looks at each link that people send, for its title and picture. Off, it asks no other site anything, and links stay as they are typed. What is shown already stays.", on: on(&had, "previews"), onchange: move |on| change.call(json!({ "previews": on })) }
        }
        section { "aria-label": "Bug reports",
            h3 { "Bug reports" }
            form { onsubmit: move |event: FormEvent| { event.prevent_default(); change.call(json!({ "bug_projects": projects.peek().trim() })); },
                Field { label: "What people can report bugs of", value: projects, most: 1000, hint: "Names with commas between them, such as purrlor, website. People write !bug purrlor and what is wrong. Leave it empty to take no reports." }
                button { class: "wide", "Save" }
            }
        }
        section { "aria-label": "Calls",
            h3 { "Calls" }
            Switch { label: "Voice, cameras and screens", hint: hint(&now["calls_answer"], "LiveKit", calls), on: calls, disabled: !calls_there, onchange: move |on| change.call(json!({ "calls": on })) }
        }
        section { "aria-label": "Live streams",
            h3 { "Live streams" }
            Switch { label: "People can go live", hint: hint(&now["streams_answer"], "MediaMTX", live), on: live, disabled: !live_there, onchange: move |on| change.call(json!({ "streams": on })) }
            if live_there {
                form { onsubmit: streams,
                    Field { label: "Address for OBS", value: address, hint: "What people put into OBS as the server. It has to lead straight to this machine, port 1935: nginx doesn't pass it on. It ends in /live." }
                    div { class: "pair",
                        Field { label: "Streams at once (1 to 100)", value: most, numeric: true }
                        Field { label: "Most kbps for one stream", value: kbps, numeric: true }
                    }
                    Field { label: "Longest stream, in hours (1 to 720)", value: longest, numeric: true }
                    Field { label: "This server's upload speed, in Mbps", value: uplink, numeric: true, hint: "Viewers stop being let in before streams use more than 70% of it." }
                    div { class: "pair",
                        Field { label: "Keep replays for this many hours", value: hours, numeric: true, hint: "0 keeps none." }
                        Field { label: "Most room for replays, in GB", value: room, numeric: true }
                    }
                    button { class: "wide", "Save" }
                }
            }
        }
    }
}

#[component]
fn People() -> Element {
    let app = use_app();
    let find = use_signal(String::new);
    let (mut all, mut more, mut wrong) = (use_signal(Vec::<Value>::new), use_signal(|| false), use_signal(|| None::<String>));
    let mut asked = use_signal(|| 0_u32);
    let mut sure = use_signal(|| None::<Sure>);
    // Someone's new password, shown once.
    let mut handed = use_signal(|| None::<(String, String)>);
    let (name, mut admin) = (use_signal(String::new), use_signal(|| false));
    let load = use_callback(move |after: Option<String>| {
        asked += 1;
        let this = *asked.peek();
        let words: String = find.peek().trim().bytes().map(|byte| format!("%{byte:02X}")).collect();
        spawn(async move {
            let answer = get(&format!("admin/people?find={words}&after={}", after.clone().unwrap_or_default())).await;
            if this != *asked.peek() {
                return;
            }
            match answer {
                Ok(answer) => {
                    let mut now = if after.is_some() { all.peek().clone() } else { Vec::new() };
                    now.extend(list(&answer, "people"));
                    all.set(now);
                    more.set(on(&answer, "more"));
                    wrong.set(None);
                }
                Err(why) => wrong.set(Some(why)),
            }
        });
    });
    // With every letter.
    use_effect(move || {
        find.read();
        load.call(None);
    });
    let make = move |event: FormEvent| async move {
        event.prevent_default();
        let mut name = name;
        if let Some(made) = app.ask("POST", "admin/people", Some(json!({ "name": name.peek().trim(), "admin": *admin.peek() }))).await {
            handed.set(Some((text(&made, "name").into(), text(&made, "password").into())));
            name.set(String::new());
            admin.set(false);
            load.call(None);
        }
    };
    let me = app.account().map(|account| words::short(&account.name).trim_start_matches('@').to_owned()).unwrap_or_default();
    let done = move |answer: Value| {
        let about = sure.peek().as_ref().and_then(|sure| sure.path.split('/').nth(2).map(str::to_owned)).unwrap_or_default();
        if let Some(password) = answer["password"].as_str() {
            handed.set(Some((about, password.to_owned())));
        } else {
            app.say(answer["left"].as_str().filter(|left| !left.is_empty()).unwrap_or("Done."));
        }
        load.call(None);
    };
    rsx! {
        if let Some((name, password)) = handed() {
            div { class: "codes", role: "status",
                p { "The new password of " b { "{name}" } ". Hand it on to them: it isn't shown again." }
                code { "{password}" }
                div { class: "row",
                    button { class: "wide", r#type: "button", onclick: move |_| copy(app, &password), Icon { name: "copy" } "Copy" }
                    button { class: "link", r#type: "button", onclick: move |_| handed.set(None), "Done" }
                }
            }
        }
        section { "aria-label": "Everyone",
            h3 { "Everyone" }
            Field { label: "Find someone", value: find }
            if let Some(why) = wrong() {
                p { class: "wrong", role: "alert", "{why}" }
            }
            ul { class: "things people", "aria-label": "People",
                for person in all() {
                    Someone { key: "{text(&person, \"name\")}", own: text(&person, "name") == me, person: person.clone(), onask: move |ask| sure.set(Some(ask)) }
                }
            }
            if all.read().is_empty() && wrong.read().is_none() {
                p { class: "quiet", "Nobody." }
            }
            if more() {
                button { class: "wide", r#type: "button", onclick: move |_| load.call(all.peek().last().map(|last| text(last, "name").to_owned())), "More people" }
            }
        }
        section { "aria-label": "Make an account",
            h3 { "Make an account" }
            form { onsubmit: make,
                Field { label: "Username", value: name, most: 32, hint: "a to z, 0 to 9, dots, dashes and underscores. You get a password to hand on." }
                Switch { label: "Make them an admin", on: admin(), onchange: move |on| admin.set(on) }
                button { class: "wide", "Make the account" }
            }
        }
        Certain { sure, ondone: done }
    }
}

#[component]
fn Someone(person: Value, own: bool, onask: EventHandler<Sure>) -> Element {
    let mut open = use_signal(|| false);
    let name = text(&person, "name").to_owned();
    let (admin, gone, hidden) = (on(&person, "admin"), on(&person, "gone"), on(&person, "hidden"));
    let shut = on(&person, "shut");
    let mut about = Vec::new();
    if gone {
        about.push("deactivated".to_owned());
    } else {
        if admin {
            about.push("admin".into());
        }
        if on(&person, "has_second") {
            about.push("second step".into());
        }
        about.push(person["seen"].as_i64().map_or("not signed in".into(), |seen| format!("last here {}", words::ago(seen, now()))));
    }
    if hidden {
        about.push("page hidden".into());
    } else if shut {
        about.push("page not for visitors".into());
    }
    let since = when(person["made"].as_i64().unwrap_or(0));
    let ask = {
        let name = name.clone();
        move |what: &'static str, title: &str, about: &'static str, yes: &'static str, danger: bool| {
            onask.call(Sure { title: title.replace("{}", &name), about, yes, method: "POST", path: format!("admin/people/{name}/{what}"), body: json!({}), reason: Some(if what == "email" { "New address (leave it empty to take it out)" } else { WHY }), danger });
        }
    };
    let entry = move |what: &'static str, label: &'static str, title: &'static str, about: &'static str, danger: bool| {
        let ask = ask.clone();
        rsx! { button { class: if danger { "link danger" } else { "link" }, r#type: "button", onclick: move |_| ask(what, title, about, label, danger), "{label}" } }
    };
    rsx! {
        li {
            Avatar { name: name.clone(), small: true }
            div {
                b { "{name}" }
                if !text(&person, "display").is_empty() {
                    " "
                    span { class: "quiet", {text(&person, "display")} }
                }
                small { title: "Joined {since}", {about.join(", ")} }
                if open() && !text(&person, "email").is_empty() {
                    small { {text(&person, "email")} }
                }
                if open() {
                    div { class: "row",
                        if !gone && !own {
                            {entry("password", "New password", "A new password for {}?", "They are signed out everywhere, and you get the new password to hand on.", false)}
                            if on(&person, "has_second") {
                                {entry("second", "Remove second step", "Remove the second steps of {}?", "For someone who lost theirs. They are signed out everywhere, and their password still works.", false)}
                            }
                            if admin {
                                {entry("not-admin", "No longer admin", "{} is no longer an admin?", "They can't see or change anything here any more.", false)}
                            } else {
                                {entry("admin", "Make admin", "Make {} an admin?", "They can do everything here that you can, also to you.", false)}
                            }
                        }
                        if !gone && !own {
                            {entry("email", "Email address", "The email address of {}", "For the case that they lost the one they signed up with. Nothing is sent there.", false)}
                        }
                        if hidden {
                            {entry("unhide", "Show page", "Show the page of {} again?", "Everyone sees it again, and people who aren't signed in do if they have it switched on.", false)}
                        } else if !gone {
                            if shut {
                                {entry("on", "Page for visitors again", "Let visitors see the page of {} again?", "Their own switch decides again whether people who aren't signed in see it.", false)}
                            } else {
                                {entry("off", "Page not for visitors", "Keep the page of {} from visitors?", "People who aren't signed in don't see it, whatever its owner's switch says. Everyone who is signed in does, and their public posts stay public.", false)}
                            }
                            {entry("hide", "Hide page", "Hide the page of {}?", "Nobody else sees it, only a plain profile, and nothing of theirs is shown to people who aren't signed in. Their profile tells them.", false)}
                        }
                        if !gone && !own {
                            {entry("deactivate", "Deactivate", "Deactivate {} for good?", "They can't sign in again and leave every Space. What they wrote stays. This can't be undone.", true)}
                        }
                    }
                }
            }
            button { class: "plain", r#type: "button", title: "What you can do", "aria-label": "What you can do with {name}", "aria-expanded": if open() { "true" } else { "false" }, onclick: move |_| open.toggle(), Icon { name: "more" } }
        }
    }
}

/// What a server is asked to compare before it is approved.
#[derive(Debug, Clone, PartialEq)]
struct Met {
    domain: String,
    fingerprint: String,
    address: String,
}

#[component]
fn Servers() -> Element {
    let app = use_app();
    let mut again = use_signal(|| 0_u32);
    let all = use_resource(move || async move {
        again.read();
        get("admin/servers").await
    });
    let mut sure = use_signal(|| None::<Sure>);
    let (mut address, mut relay, mut met) = (use_signal(String::new), use_signal(String::new), use_signal(|| None::<Met>));
    // What an answer says is wrong with the other server.
    let fine = move |answer: Option<Value>| -> Option<Value> {
        let answer = answer?;
        match answer["trouble"].as_str() {
            Some(why) => {
                app.say_bad(why);
                None
            }
            None => Some(answer),
        }
    };
    let look = move |event: FormEvent| async move {
        event.prevent_default();
        let there = address.peek().trim().to_owned();
        if let Some(answer) = fine(app.ask("POST", "admin/servers/ask", Some(json!({ "address": there }))).await) {
            met.set(Some(Met { domain: text(&answer, "domain").into(), fingerprint: text(&answer, "fingerprint").into(), address: there }));
        }
    };
    let approve = move |_| async move {
        let Some(chosen) = met.peek().clone() else { return };
        if fine(app.ask("POST", "admin/servers", Some(json!({ "address": chosen.address, "fingerprint": chosen.fingerprint }))).await).is_some() {
            app.say(format!("{} is approved. Its admin has to approve this server too.", chosen.domain));
            met.set(None);
            address.set(String::new());
            again += 1;
        }
    };
    let change = use_callback(move |(method, path, body): (&'static str, String, Value)| {
        spawn(async move {
            app.ask(method, &path, Some(body)).await;
            again += 1;
        });
    });
    let add_relay = move |event: FormEvent| async move {
        event.prevent_default();
        if let Some(answer) = fine(app.ask("POST", "admin/relays", Some(json!({ "domain": relay.peek().trim() }))).await) {
            match answer["wrong"].as_str() {
                Some(why) => app.say_bad(format!("It is used from now on, but: {why}. It is asked again by itself.")),
                None => app.say("Saved."),
            }
            relay.set(String::new());
            again += 1;
        }
    };
    let Some(Ok(all)) = all() else { return waiting(&all()) };
    let own = all["own"].clone();
    let print = text(&own, "fingerprint").to_owned();
    let open = [("off", "Not a relay"), ("on", "A relay for anyone"), ("ask", "A relay for those let in")].map(|(how, name)| (how.to_owned(), name.to_owned())).to_vec();
    rsx! {
        section { "aria-label": "This server",
            h3 { "This server" }
            p { b { {text(&own, "domain")} } " at " {text(&own, "origin")} }
            p { class: "quiet", "Its key, which the admin of another server compares before approving it:" }
            div { class: "row", code { class: "print", "{print}" } button { class: "plain", r#type: "button", "aria-label": "Copy the key", onclick: move |_| copy(app, &print), Icon { name: "copy" } } }
        }
        section { "aria-label": "Servers it knows",
            h3 { "Servers it knows" }
            if list(&all, "servers").is_empty() {
                p { class: "quiet", "None yet. Approve one below, or use a relay." }
            }
            ul { class: "things",
                for peer in list(&all, "servers") {
                    {
                        let domain = text(&peer, "domain").to_owned();
                        let (path, gone) = (format!("admin/servers/{domain}"), domain.clone());
                        let how = peer["relay"].as_str().map_or("approved here".into(), |relay| format!("through the relay {relay}"));
                        let state = if on(&peer, "up") { "connected".into() } else { peer["quiet"].as_i64().map_or("not heard of yet".into(), |hours| match hours { 0 => "not connected, heard of within the hour".into(), hours => format!("not connected for {hours} hours") }) };
                        let shares = match (on(&peer, "everyone"), on(&peer, "theirs")) { (true, false) => ". Its admin doesn't share theirs yet", (false, true) => ". Its admin would like to share public posts", _ => "" };
                        rsx! {
                            li { key: "{domain}",
                                div {
                                    b { "{domain}" }
                                    small { "{state}, {how}{shares}" }
                                    Switch { label: "Share everyone's public posts", on: on(&peer, "everyone"), onchange: move |on| change.call(("PUT", path.clone(), json!({ "everyone": on }))) }
                                }
                                button { class: "link danger", r#type: "button",
                                    onclick: move |_| sure.set(Some(Sure { title: format!("Remove {gone}?"), about: "Its people leave the Spaces here, copies of its Spaces and posts are deleted, and no relay brings it back.", yes: "Remove", method: "DELETE", path: format!("admin/servers/{gone}"), body: Value::Null, reason: None, danger: true })),
                                    "Remove"
                                }
                            }
                        }
                    }
                }
            }
            if let Some(found) = met() {
                div { class: "codes",
                    p { b { {found.domain.clone()} } " says that this is its key. Ask its admin whether that is so, some other way than over that server." }
                    code { class: "print", {found.fingerprint.clone()} }
                    div { class: "row",
                        button { class: "main", r#type: "button", onclick: approve, "It is the same: approve it" }
                        button { class: "wide", r#type: "button", onclick: move |_| met.set(None), "Cancel" }
                    }
                }
            } else {
                form { onsubmit: look,
                    Field { label: "Another server's address", value: address, placeholder: "purr.example" }
                    button { class: "wide", "Look it up" }
                }
            }
        }
        section { "aria-label": "Relays",
            h3 { "Relays" }
            p { class: "quiet", "Through a relay, servers find each other by themselves." }
            ul { class: "things",
                for used in list(&all, "relays") {
                    {
                        let domain = text(&used, "domain").to_owned();
                        let trouble = text(&used, "trouble").to_owned();
                        let heard = used["minutes"].as_i64().map_or("hasn't answered yet".into(), |minutes| format!("answered {}", words::ago(now() - minutes * 60_000, now())));
                        rsx! {
                            li { key: "{domain}",
                                div { b { "{domain}" } small { "{heard}" if !trouble.is_empty() { ". {trouble}" } } }
                                button { class: "link danger", r#type: "button",
                                    onclick: { let domain = domain.clone(); move |_| sure.set(Some(Sure { title: format!("Stop using {domain}?"), about: "The servers it brought stay until you remove them.", yes: "Stop using it", method: "DELETE", path: format!("admin/relays/{domain}"), body: Value::Null, reason: None, danger: false })) },
                                    "Stop using"
                                }
                            }
                        }
                    }
                }
            }
            form { onsubmit: add_relay,
                Field { label: "Use a relay", value: relay, placeholder: "purr.example" }
                button { class: "wide", "Use it" }
            }
            Pick { label: "This server is", options: open, at: text(&all, "open").to_owned(), inline: true, onpick: move |how: String| change.call(("PUT", "admin/relay".into(), json!({ "open": how }))) }
            ul { class: "things", "aria-label": "Servers that use this one as a relay",
                for node in list(&all, "nodes") {
                    {
                        let domain = text(&node, "domain").to_owned();
                        let (said, next, label) = match text(&node, "state") {
                            "waiting" => ("waits to be let in", "listed", "Let in"),
                            "blocked" => ("banned", "free", "End the ban"),
                            _ => ("uses this one as its relay", "blocked", "Ban"),
                        };
                        rsx! {
                            li { key: "{domain}",
                                div { b { "{domain}" } small { "{said}" } }
                                button { class: if next == "blocked" { "link danger" } else { "link" }, r#type: "button", onclick: move |_| change.call(("PUT", format!("admin/relay/{domain}"), json!({ "state": next }))), "{label}" }
                            }
                        }
                    }
                }
            }
        }
        Certain { sure, ondone: move |_| { again += 1; app.say("Done."); } }
    }
}

#[component]
fn Log() -> Element {
    let (mut all, mut more, mut wrong) = (use_signal(|| None::<Vec<Value>>), use_signal(|| false), use_signal(|| None::<String>));
    let load = use_callback(move |before: Option<i64>| {
        spawn(async move {
            match get(&before.map_or("admin/audit".into(), |before| format!("admin/audit?before={before}"))).await {
                Ok(answer) => {
                    let mut now = all.peek().clone().filter(|_| before.is_some()).unwrap_or_default();
                    now.extend(list(&answer, "lines"));
                    all.set(Some(now));
                    more.set(on(&answer, "more"));
                }
                Err(why) => wrong.set(Some(why)),
            }
        });
    });
    use_hook(move || load.call(None));
    let Some(lines) = all() else { return waiting(&wrong().map(Err)) };
    rsx! {
        h3 { "What the admins did" }
        if lines.is_empty() {
            p { class: "quiet", "Nothing yet." }
        }
        ul { class: "things", "aria-label": "Log",
            for line in lines.clone() {
                li { key: "{line[\"id\"]}",
                    div {
                        b { {line["by"].as_str().unwrap_or("Command line")} }
                        ": "
                        {text(&line, "action")}
                        if let Some(about) = line["about"].as_str() {
                            ", "
                            b { "{about}" }
                        }
                        small { {when(line["at"].as_i64().unwrap_or(0))} if !text(&line, "reason").is_empty() { ": " {text(&line, "reason")} } }
                    }
                }
            }
        }
        if more() {
            button { class: "wide", r#type: "button", onclick: move |_| load.call(lines.last().and_then(|line| line["id"].as_i64())), "Older" }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_of_the_parts() {
        for part in Part::ALL {
            assert_eq!(Part::read(part.address()), part);
        }
        assert_eq!(Part::read("else"), Part::Overview);
    }

    #[test]
    fn numbers_as_people_type_them() {
        assert_eq!((number(" 50 ", 1, 100), number("0", 1, 100), number("1.5", 1, 100), number("", 0, 100)), (Some(50), None, None, None));
        assert_eq!((size(7_650_000_000), size(1_200_000)), ("7.7 GB".into(), "1.2 MB".into()));
    }
}
