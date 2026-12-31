//! Telling moderators about something, what they see of it, and the words a Space doesn't allow.
use dioxus::prelude::*;
use purrlor_core::{Status, protocol::{Action, Answer, Feed, Id, MAX_REASON, MAX_WORD, MAX_WORDS, Outcome, Permission, Query, Report, Reported}};

use crate::{marks, shell::when, social::{self, To}, state::{App, At, may, use_app}, ui::{Avatar, Dialog, Icon}, words};

/// The window that asks why.
#[component]
pub fn ReportWindow(about: Reported, what: String, text: Option<String>) -> Element {
    let app = use_app();
    let mut reason = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let dm = text.is_some();
    let send = move |event: FormEvent| {
        let text = text.clone();
        async move {
            event.prevent_default();
            busy.set(true);
            if app.settle(Action::ReportCreate { report: Id::new(), about, reason: reason.peek().trim().into(), text: text.unwrap_or_default() }).await {
                app.say("Reported. Thank you.");
                // Last: what a window does ends with it.
                app.close();
            } else {
                busy.set(false);
            }
        }
    };
    rsx! {
        Dialog { title: "Report", onclose: move |()| app.close(),
            form { class: "body", onsubmit: send,
                p { "You are reporting {what}." }
                if dm {
                    p { class: "quiet", "The server can't read your DMs, so what it says is sent along for the people who run your server to read." }
                } else {
                    p { class: "quiet", "Those who look after it are told. The person you report isn't." }
                }
                div { class: "field",
                    label { r#for: "report-reason", "Why? (you can leave this empty)" }
                    textarea { id: "report-reason", rows: 3, maxlength: MAX_REASON as i64, "data-focus": "true", oninput: move |event| reason.set(event.value()) }
                }
                button { class: "main", disabled: busy(), "Send report" }
            }
        }
    }
}

/// What a report is about, in a word.
fn thing(about: &Reported) -> &'static str {
    match about {
        Reported::Message { .. } => "message",
        Reported::Post { .. } => "post",
        Reported::Comment { .. } => "comment",
        Reported::Story { .. } => "story",
        Reported::Stream { .. } => "stream",
        Reported::Person { .. } => "profile",
        Reported::Unknown => "thing",
    }
}

fn outcome(outcome: Outcome, about: &Reported) -> String {
    match outcome {
        Outcome::Deleted => format!("The {} was deleted", thing(about)),
        Outcome::Removed => "The author was removed from the Space".into(),
        Outcome::Banned => "The author was banned from the Space".into(),
        Outcome::Nsfw => format!("The {} was marked as NSFW", thing(about)),
        Outcome::Hidden => format!("The {} was hidden", thing(about)),
        Outcome::Dismissed | Outcome::Unknown => "Dismissed".into(),
    }
}

/// Where a report leads, if this person can go there.
fn there(app: App, report: &Report) -> Option<At> {
    match report.about {
        Reported::Message { space, channel, .. } => app.place(space).map(|_| At::Space(space, Some(channel))),
        Reported::Post { post } | Reported::Comment { post, .. } => Some(At::Post(post)),
        Reported::Stream { stream } => Some(At::Live(stream)),
        Reported::Person { .. } | Reported::Story { .. } => Some(At::Person(social::handle(&report.author.name, &social::home(app)))),
        Reported::Unknown => None,
    }
}

/// What takes away what was reported, if this person may.
fn delete(app: App, about: &Reported) -> Option<Action> {
    match *about {
        Reported::Message { space, channel, message } => {
            let channel_is = app.channels(space).into_iter().find(|badge| badge.channel.id == channel)?.channel;
            app.place(space).filter(|place| may(place, Permission::MessageDelete, Some(&channel_is))).map(|_| Action::MessageDelete { space, channel, message })
        }
        // The server says no to whoever may not.
        Reported::Post { post } => Some(Action::PostDelete { post }),
        Reported::Comment { post, comment } => Some(Action::CommentDelete { post, comment }),
        Reported::Story { story } => Some(Action::StoryDelete { story }),
        Reported::Stream { stream } => Some(Action::StreamDelete { stream }),
        Reported::Person { .. } | Reported::Unknown => None,
    }
}

/// What else can be done with it, short of deleting it.
fn milder(about: &Reported) -> Vec<(&'static str, Action, Outcome)> {
    let mut all = Vec::new();
    if matches!(about, Reported::Message { .. } | Reported::Post { .. } | Reported::Comment { .. }) {
        all.push(("Mark as NSFW", Action::NsfwMark { about: *about, nsfw: true }, Outcome::Nsfw));
    }
    if let Reported::Post { post } = *about {
        all.push(("Hide post", Action::PostHide { post, hidden: true }, Outcome::Hidden));
    }
    all
}

/// A list from the server, and whether there is more of it, or why there is none.
type Listed = Option<Result<(Vec<Report>, bool), &'static str>>;

/// What a moderator chose to do, waiting for a yes.
#[derive(Debug, Clone, PartialEq)]
struct Sure {
    title: String,
    yes: &'static str,
    report: Id,
    action: Action,
    outcome: Outcome,
}

#[component]
pub fn Reports(space: Option<Id>) -> Element {
    let app = use_app();
    let mut done = use_signal(|| false);
    let mut all: Signal<Listed> = use_signal(|| None);
    let mut sure = use_signal(|| None::<Sure>);
    // Counts up with every list asked for, so that a slow one can't come over a newer one.
    let mut asked = use_signal(|| 0_u32);
    let load = use_callback(move |before: Option<Id>| {
        asked += 1;
        let (this, shown) = (*asked.peek(), *done.peek());
        spawn(async move {
            let Some(client) = app.now() else { return };
            let answer = client.get(Query::Reports { space, done: shown, before }).await;
            if this != *asked.peek() {
                return;
            }
            match answer {
                Ok(Answer::Reports { reports, more }) => {
                    let mut now = if before.is_some() { all.peek().clone().and_then(Result::ok).map(|(had, _)| had).unwrap_or_default() } else { Vec::new() };
                    now.extend(reports);
                    all.set(Some(Ok((now, more))));
                }
                Err(code) => all.set(Some(Err(words::why(code)))),
                _ => {}
            }
        });
    });
    // Also once there is a connection again, and when another tab is chosen.
    use_effect(move || {
        done();
        if (app.status)() == Status::Online {
            load.call(None);
        }
    });
    let close = use_callback(move |(report, how): (Id, Outcome)| {
        spawn(async move {
            if app.settle(Action::ReportClose { space, report, outcome: how }).await {
                load.call(None);
            }
        });
    });
    let yes = move |_| async move {
        let Some(chosen) = sure.write().take() else { return };
        if app.settle(chosen.action).await {
            close.call((chosen.report, chosen.outcome));
        }
    };
    let place = space.and_then(|space| app.place(space));
    let named = place.as_ref().map(|place| place.space.name.clone());
    let can = move |permission| place.as_ref().is_some_and(|place| may(place, permission, None));
    let (kick, ban) = (can(Permission::MemberKick), can(Permission::MemberBan));
    let go = move |report: &Report| {
        let Reported::Message { space, channel, message } = report.about else {
            return if let Some(at) = there(app, report) { app.go(at) };
        };
        spawn(async move {
            let Some(client) = app.now() else { return };
            let found = match client.store(|store| store.message(message)).ok().flatten() {
                Some(found) => Some(found),
                None => match client.get(Query::Message { space, channel, message }).await {
                    Ok(Answer::Messages { mut messages, .. }) => messages.pop(),
                    _ => None,
                },
            };
            match found.filter(|found| !found.deleted) {
                Some(found) => marks::go_to(app, space, channel, &found),
                None => app.say("That message isn't there any more."),
            }
        });
    };
    rsx! {
        main { class: "social reports", "aria-label": "Reports",
            header {
                if (app.narrow)() {
                    button { class: "plain", "aria-label": "Back", onclick: move |_| app.back(space.map_or(At::Feed(Feed::Home), |space| At::Space(space, None))), Icon { name: "back" } }
                }
                h2 { if let Some(name) = named { "Reports in {name}" } else { "Reports to this server" } }
            }
            div { class: "column",
                div { class: "row", role: "group", "aria-label": "Which reports",
                    for (which, name) in [(false, "Open"), (true, "Resolved")] {
                        button { key: "{name}", class: "wide", r#type: "button", "aria-pressed": if done() == which { "true" } else { "false" }, onclick: move |_| if *done.peek() != which { all.set(None); done.set(which); }, "{name}" }
                    }
                }
                To { at: At::Feed(Feed::Hidden), class: "link", "Hidden posts" }
                match all() {
                    None => rsx! { p { class: "quiet", role: "status", "Loading…" } },
                    Some(Err(why)) => rsx! { p { class: "wrong", "{why}" } },
                    Some(Ok((reports, more))) => rsx! {
                        if reports.is_empty() {
                            p { class: "quiet", if done() { "Nothing has been resolved yet." } else { "Nothing to review." } }
                        }
                        ul { class: "reported", "aria-label": "Reports",
                            for report in reports.clone() {
                                li { key: "{report.id}",
                                    p { class: "head", Avatar { name: report.author.name.clone(), small: true } b { {words::short(&report.author.name)} } span { "{report.place}" } time { {when(report.at)} } }
                                    if !report.text.is_empty() {
                                        blockquote { "{report.text}" }
                                    }
                                    if report.is_hearsay() {
                                        p { class: "quiet", "The server can't read DMs: this is what the one who reported it says it said." }
                                    }
                                    p { b { {words::short(&report.by)} } if report.reason.is_empty() { ": no reason given" } else { ": {report.reason}" } }
                                    if let Some(closed) = &report.done {
                                        p { class: "quiet", "{outcome(closed.outcome, &report.about)} by {words::short(&closed.by)}, {when(closed.at)}." }
                                    }
                                    div { class: "row",
                                        if there(app, &report).is_some() {
                                            button { class: "link", r#type: "button", onclick: { let report = report.clone(); move |_| go(&report) },
                                                "Go to "
                                                {thing(&report.about)}
                                            }
                                        }
                                        To { at: At::Person(social::handle(&report.author.name, &social::home(app))), class: "link", "Their profile" }
                                        if report.done.is_none() {
                                            for (name, action, how) in milder(&report.about).into_iter().filter(|_| !report.is_hearsay()) {
                                                button { key: "{name}", class: "link", r#type: "button",
                                                    onclick: { let id = report.id; move |_| { let action = action.clone(); async move { if app.settle(action).await { close.call((id, how)); } } } },
                                                    "{name}"
                                                }
                                            }
                                            if let Some(action) = delete(app, &report.about) {
                                                button { class: "link danger", r#type: "button",
                                                    onclick: { let (what, id, action) = (thing(&report.about), report.id, action.clone()); move |_| sure.set(Some(Sure { title: format!("Delete this {what}?"), yes: "Delete it", report: id, action: action.clone(), outcome: Outcome::Deleted })) },
                                                    "Delete {thing(&report.about)}"
                                                }
                                            }
                                            if let Some(space) = space {
                                                if kick {
                                                    button { class: "link danger", r#type: "button",
                                                        onclick: { let (id, account, name) = (report.id, report.author.id, words::short(&report.author.name).to_owned()); move |_| sure.set(Some(Sure { title: format!("Remove {name} from this Space?"), yes: "Remove them", report: id, action: Action::MemberKick { space, account, reason: "A report".into() }, outcome: Outcome::Removed })) },
                                                        "Remove author"
                                                    }
                                                }
                                                if ban {
                                                    button { class: "link danger", r#type: "button",
                                                        onclick: { let (id, account, name) = (report.id, report.author.id, words::short(&report.author.name).to_owned()); move |_| sure.set(Some(Sure { title: format!("Ban {name} from this Space?"), yes: "Ban them", report: id, action: Action::MemberBan { space, account, reason: "A report".into() }, outcome: Outcome::Banned })) },
                                                        "Ban author"
                                                    }
                                                }
                                            }
                                            button { class: "link", r#type: "button", onclick: { let id = report.id; move |_| close.call((id, Outcome::Dismissed)) }, "Dismiss" }
                                        }
                                    }
                                }
                            }
                        }
                        if more {
                            button { class: "wide", r#type: "button", onclick: move |_| load.call(reports.last().map(|report| report.id)), "Older reports" }
                        }
                    },
                }
            }
            if let Some(chosen) = sure() {
                Dialog { title: chosen.title.clone(), onclose: move |()| sure.set(None),
                    div { class: "body",
                        div { class: "row",
                            button { class: "wide", r#type: "button", "data-focus": "true", onclick: move |_| sure.set(None), "Cancel" }
                            button { class: "main danger", r#type: "button", onclick: yes, "{chosen.yes}" }
                        }
                    }
                }
            }
        }
    }
}

/// The words of a list written one to a line.
fn lines(text: &str) -> Vec<String> {
    text.lines().map(str::trim).filter(|line| !line.is_empty()).map(str::to_owned).collect()
}

/// The tab in a Space's settings.
#[component]
pub fn Words(space: Id) -> Element {
    let app = use_app();
    let found = use_resource(move || async move { Some(app.now()?.get(Query::Words { space }).await) });
    match found().flatten() {
        None => rsx! { p { class: "quiet", "Loading…" } },
        Some(Ok(Answer::Words { words })) => rsx! { WordList { space, had: words.join("\n") } },
        Some(Err(code)) => rsx! { p { class: "wrong", {words::why(code)} } },
        Some(Ok(_)) => rsx! {},
    }
}

#[component]
fn WordList(space: Id, had: String) -> Element {
    let app = use_app();
    let mut text = use_signal(|| had.clone());
    let save = move |event: FormEvent| async move {
        event.prevent_default();
        let words = lines(&text.peek());
        if words.len() > MAX_WORDS || words.iter().any(|word| word.chars().count() > MAX_WORD) {
            return app.say_bad(format!("At most {MAX_WORDS} words or phrases, of {MAX_WORD} characters each."));
        }
        if app.settle(Action::SpaceWords { space, words }).await {
            app.say("Saved.");
        }
    };
    rsx! {
        p { class: "quiet", "Words or phrases this Space doesn't allow, one per line. Messages, polls, posts, comments and nicknames with one are refused. Whole words only, ignoring capitals and accents. Those who may delete messages may say them." }
        form { onsubmit: save,
            div { class: "field",
                label { r#for: "blocked-words", "Blocked words" }
                textarea { id: "blocked-words", rows: 10, spellcheck: "false", autocapitalize: "none", initial_value: "{had}", oninput: move |event| text.set(event.value()) }
            }
            button { class: "main", "Save" }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_word_to_a_line() {
        assert_eq!(super::lines(" fleas \n\n wet cat\r\n"), ["fleas", "wet cat"]);
    }
}
