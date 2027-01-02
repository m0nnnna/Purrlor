//! What is on in a Space: the list and the month, planning something, who comes, and taking it along as a file.
use dioxus::prelude::*;
use purrlor_core::protocol::{Action, Answer, CalendarEvent, Coming, Id, Kind, MAX_EVENT_PLACE, MAX_EVENT_TEXT, MAX_EVENT_TITLE, Party, Permission, Plan, Query, playable};
use serde_json::json;

use crate::{call::use_calls, host, marks, page, state::{App, Ask, At, Open, may, use_app}, ui::{Dialog, Field, Icon, Pick}, words};

const MINUTE: i64 = 60_000;
const DAY: i64 = 24 * 60 * MINUTE;
/// How many titles a day of the month has room for.
const PER_DAY: usize = 2;

/// The time now, again and again: each second when `quick`, and else often enough for minutes.
pub fn use_clock(quick: bool) -> Signal<i64> {
    let mut clock = use_signal(purrlor_core::now);
    let mut quick_now = use_signal(|| quick);
    if *quick_now.peek() != quick {
        quick_now.set(quick);
    }
    use_future(move || async move {
        loop {
            purrlor_core::sleep(std::time::Duration::from_secs(if *quick_now.peek() { 1 } else { 15 })).await;
            clock.set(purrlor_core::now());
        }
    });
    clock
}

/// `2d 3h`, `3h 4m`, `12m 5s` or `5s`.
fn until(ms: i64) -> String {
    let seconds = (ms + 999) / 1000;
    let (days, hours, minutes) = (seconds / 86_400, seconds / 3600 % 24, seconds / 60 % 60);
    match (days, hours, minutes) {
        (0, 0, 0) => format!("{seconds}s"),
        (0, 0, _) => format!("{minutes}m {}s", seconds % 60),
        (0, ..) => format!("{hours}h {minutes}m"),
        _ => format!("{days}d {hours}h"),
    }
}

/// `Tomorrow at 20:00 to 22:00`
fn when(plan: &Plan, now: i64) -> String {
    let begins = words::moment(plan.start, now);
    match plan.end {
        Some(end) if words::day(end) == words::day(plan.start) => format!("{begins} to {}", words::clock(end)),
        Some(end) => format!("{begins} to {}", words::moment(end, now)),
        None => begins,
    }
}

fn party_name(party: &Party) -> &'static str {
    if party.listen { "Listening party" } else { "Watch party" }
}

/// Where it is, in words. Nobody is told the name of a channel they can't see.
fn place(app: App, space: Id, plan: &Plan) -> String {
    match plan.channel {
        Some(channel) => app.channels(space).into_iter().find(|badge| badge.channel.id == channel).map_or_else(|| "In a channel you can't see".into(), |badge| format!("#{}", badge.channel.name)),
        None => plan.place.clone(),
    }
}

/// One event, with what can be done about it.
#[component]
pub fn EventCard(space: Id, event: CalendarEvent, #[props(default)] told: bool) -> Element {
    let app = use_app();
    let calls = use_calls();
    let CalendarEvent { id, plan, going, interested, mine, by } = event.clone();
    let now = use_clock((0..60 * MINUTE).contains(&(plan.start - purrlor_core::now())))();
    let mut who = use_signal(|| false);
    let (live, over) = (plan.is_live(now), plan.over() <= now);
    let manage = app.place(space).is_some_and(|place| may(&place, Permission::EventManage, None));
    let there = plan.channel.filter(|channel| app.channels(space).iter().any(|badge| badge.channel.id == *channel));
    let answer = move |coming: Coming| move |_| app.act(Action::EventAnswer { space, event: id, coming: (mine != Some(coming)).then_some(coming) });
    let counts = [(going, "going"), (interested, "interested")].into_iter().filter(|(count, _)| *count > 0).map(|(count, what)| format!("{count} {what}")).collect::<Vec<_>>().join(" · ");
    let at = place(app, space, &plan);
    let save = { let event = event.clone(); move |_| save(app, space, &plan_name(&event.plan.title), std::slice::from_ref(&event)) };
    let cancel = Ask { title: "Cancel this event?".into(), text: format!("“{}” is taken off the calendar for everyone.", plan.title), yes: "Cancel event".into(), action: Action::EventDelete { space, event: id } };
    let near = (!live && (0..DAY).contains(&(plan.start - now))).then(|| until(plan.start - now));
    let (begins, icon) = (when(&plan, now), if plan.channel.is_some() { "hash" } else { "pin" });
    let maker = app.called_in(space).name(&by).into_owned();
    rsx! {
        article { class: "event", "aria-label": "{plan.title}", "data-live": if live { "true" }, "data-over": if over { "true" },
            div { class: "head",
                h3 { "{plan.title}" }
                if let Some(party) = &plan.party { span { class: "app-tag", {party_name(party)} } }
                if live { span { class: "app-tag live", "On now" } }
                if let Some(near) = near { span { class: "countdown", role: "timer", "in {near}" } }
            }
            p { class: "when", Icon { name: "clock" } time { "{begins}" } }
            if !at.is_empty() {
                p { class: "when", Icon { name: icon }
                    if let Some(channel) = there { button { class: "link", r#type: "button", onclick: move |_| app.go(At::Space(space, Some(channel))), "{at}" } } else { span { "{at}" } }
                }
            }
            if let Some(party) = &plan.party {
                p { class: "when", Icon { name: "play" } a { href: "{party.url}", target: "_blank", rel: "noopener noreferrer", "{party.url}" } }
            }
            if !plan.text.is_empty() { p { class: "about", "{plan.text}" } }
            div { class: "row",
                if !over {
                    button { class: "chip", r#type: "button", "aria-pressed": if mine == Some(Coming::Going) { "true" } else { "false" }, onclick: answer(Coming::Going), "Going" }
                    button { class: "chip", r#type: "button", "aria-pressed": if mine == Some(Coming::Interested) { "true" } else { "false" }, onclick: answer(Coming::Interested), "Interested" }
                }
                if !counts.is_empty() { button { class: "link", r#type: "button", title: "Who comes", onclick: move |_| who.set(true), "{counts}" } }
                if let Some(channel) = there.filter(|_| live && plan.party.is_some()) {
                    button { class: "main", r#type: "button", onclick: move |_| { app.go(At::Space(space, Some(channel))); calls.join(space, channel); }, "Join now" }
                }
            }
            if told {
                button { class: "link", r#type: "button", onclick: move |_| app.go(At::Events(space)), "Show the calendar" }
            } else {
                div { class: "links",
                    if !over { button { class: "link", r#type: "button", onclick: save, "Add to my calendar" } }
                    if manage {
                        button { class: "link", r#type: "button", onclick: move |_| app.show(Open::Event(space, Some(id))), "Edit" }
                        button { class: "link", r#type: "button", onclick: move |_| app.show(Open::Ask(cancel.clone())), "Cancel event" }
                    }
                    small { "By {maker}" }
                }
            }
        }
        if who() { Attending { space, event: id, onclose: move |()| who.set(false) } }
    }
}

/// Who comes, from the server.
#[component]
fn Attending(space: Id, event: Id, onclose: EventHandler<()>) -> Element {
    let app = use_app();
    let all = use_resource(move || async move {
        match app.now()?.get(Query::Attending { space, event }).await {
            Ok(Answer::Attending { going, interested }) => Some([("Going", going), ("Interested", interested)]),
            Err(code) => { app.say_bad(words::why(code)); None }
            _ => None,
        }
    });
    let called = app.called_in(space);
    rsx! {
        Dialog { title: "Who comes", onclose,
            div { class: "body",
                match all() {
                    Some(Some(all)) => rsx! {
                        for (what, people) in all {
                            if !people.is_empty() {
                                h3 { "{what}" }
                                p { {people.iter().map(|one| called.name(&one.name).into_owned()).collect::<Vec<_>>().join(", ")} }
                            }
                        }
                    },
                    Some(None) => rsx! {},
                    None => rsx! { p { class: "quiet", "Loading…" } },
                }
            }
        }
    }
}

/// A message that tells of an event shows it as it is now.
#[component]
pub fn Told(space: Id, event: Id, children: Element) -> Element {
    let app = use_app();
    let event = use_memo(move || app.look(|store| store.event(event)));
    match event() {
        Some(event) => rsx! { EventCard { space, event, told: true } },
        // Cancelled, or long over.
        None => children,
    }
}

/// A Space's calendar.
#[component]
pub fn Events(space: Id) -> Element {
    let app = use_app();
    let all = use_memo(move || app.look(|store| store.calendar(space)));
    let now = use_clock(false)();
    let (mut month, mut parties) = (use_signal(|| app.note("calendar").as_deref() == Some("month")), use_signal(|| false));
    let place = app.place(space);
    let manage = place.as_ref().is_some_and(|place| may(place, Permission::EventManage, None));
    let name = place.map(|place| place.space.name).unwrap_or_default();
    let shown: Vec<CalendarEvent> = all().into_iter().filter(|event| !parties() || event.plan.party.is_some()).collect();
    let (next, mut past): (Vec<_>, Vec<_>) = shown.iter().cloned().partition(|event| event.plan.over() > now);
    past.reverse();
    let export = { let next = next.clone(); move |_| save(app, space, "events", &next) };
    let mut turn = move |to: bool| { month.set(to); app.set_note("calendar", if to { "month" } else { "list" }); };
    rsx! {
        main { class: "social events", "aria-label": "Events",
            header {
                if (app.narrow)() { button { class: "plain", "aria-label": "Back", onclick: move |_| app.back(At::Space(space, None)), Icon { name: "back" } } }
                h2 { "Events in {name}" }
                if manage { button { class: "main", r#type: "button", onclick: move |_| app.show(Open::Event(space, None)), Icon { name: "plus" } "New event" } }
            }
            div { class: "column",
                div { class: "row showing",
                    div { class: "places", role: "group", "aria-label": "How to show it",
                        button { r#type: "button", "aria-pressed": if month() { "false" } else { "true" }, onclick: move |_| turn(false), "List" }
                        button { r#type: "button", "aria-pressed": if month() { "true" } else { "false" }, onclick: move |_| turn(true), "Month" }
                    }
                    button { class: "chip", r#type: "button", "aria-pressed": if parties() { "true" } else { "false" }, onclick: move |_| parties.toggle(), "Watch parties" }
                    if !next.is_empty() { button { class: "link", r#type: "button", title: "All that is coming up, for another calendar", onclick: export, Icon { name: "download" } "Export" } }
                }
                if month() {
                    Month { space, events: shown, now }
                } else {
                    if next.is_empty() { p { class: "quiet", if parties() { "No watch parties coming up." } else { "Nothing is planned yet." } } }
                    for event in next { EventCard { key: "{event.id}", space, event } }
                    if !past.is_empty() {
                        details { summary { "Past events" }
                            for event in past { EventCard { key: "{event.id}", space, event } }
                        }
                    }
                }
            }
        }
    }
}

/// The days a month is drawn with, whole weeks of them: the first day, and how many.
fn grid(year: i64, month: usize, first: i64) -> (i64, i64) {
    let begin = words::civil(year, month, 1);
    let next = if month == 11 { words::civil(year + 1, 0, 1) } else { words::civil(year, month + 1, 1) };
    let before = (words::weekday(begin) - first).rem_euclid(7);
    (begin - before, (before + next - begin + 6) / 7 * 7)
}

#[component]
fn Month(space: Id, events: Vec<CalendarEvent>, now: i64) -> Element {
    let today = words::day(now);
    let mut picked = use_signal(|| today);
    let mut at = use_signal(|| { let (year, month, _) = words::date(today); (year, month) });
    let first = use_hook(|| words::week_begins(&host::language()));
    let (year, month) = at();
    let (from, count) = grid(year, month, first);
    let on = |day: i64| events.iter().filter(move |event| {
        // One that ends at midnight isn't on the next day.
        (words::day(event.plan.start)..=words::day((event.plan.over() - 1).max(event.plan.start))).contains(&day)
    });
    let mut turn = move |by: i64| {
        let months = year * 12 + month as i64 + by;
        at.set((months.div_euclid(12), months.rem_euclid(12) as usize));
    };
    let chosen: Vec<CalendarEvent> = on(picked()).cloned().collect();
    rsx! {
        div { class: "month",
            header {
                button { class: "plain", r#type: "button", "aria-label": "Previous month", onclick: move |_| turn(-1), Icon { name: "back" } }
                h3 { "aria-live": "polite", "{words::MONTHS[month]} {year}" }
                button { class: "plain next", r#type: "button", "aria-label": "Next month", onclick: move |_| turn(1), Icon { name: "back" } }
                button { class: "chip", r#type: "button", onclick: move |_| { let (year, month, _) = words::date(today); at.set((year, month)); picked.set(today); }, "Today" }
            }
            div { class: "days",
                for day in 0..7 { b { key: "{day}", "aria-hidden": "true", {&words::weekday_name(first + day)[..3]} } }
                for day in from..from + count {
                    {
                        let there: Vec<&CalendarEvent> = on(day).collect();
                        let label = format!("{}{}", words::day_name(day, today), match there.len() { 0 => String::new(), 1 => ", 1 event".into(), many => format!(", {many} events") });
                        let (_, of, number) = words::date(day);
                        rsx! {
                            button { key: "{day}", class: "day-box", r#type: "button", "aria-label": "{label}", "aria-pressed": if picked() == day { "true" } else { "false" }, "data-other": if of != month { "true" }, "data-today": if day == today { "true" }, onclick: move |_| picked.set(day),
                                i { "{number}" }
                                for event in there.iter().take(PER_DAY) { span { key: "{event.id}", "{event.plan.title}" } }
                                if there.len() > PER_DAY { small { "+{there.len() - PER_DAY} more" } }
                            }
                        }
                    }
                }
            }
        }
        h3 { {words::day_name(picked(), today)} }
        if chosen.is_empty() { p { class: "quiet", "Nothing on this day." } }
        for event in chosen { EventCard { key: "{event.id}", space, event } }
    }
}

/// Planning something, or changing what was planned.
#[component]
pub fn EventWindow(space: Id, event: Option<Id>) -> Element {
    let app = use_app();
    let was = use_hook(|| event.and_then(|event| app.look(|store| store.event(event))).map(|event| event.plan));
    let old = was.clone().unwrap_or_else(|| {
        let hour = 60 * MINUTE;
        Plan { title: String::new(), text: String::new(), start: (purrlor_core::now() / hour + 2) * hour, end: None, channel: None, place: String::new(), party: None }
    });
    let title = use_signal(|| old.title.clone());
    let mut text = use_signal(|| old.text.clone());
    let (start, end) = (use_signal(|| words::local(old.start)), use_signal(|| old.end.map(words::local).unwrap_or_default()));
    let mut channel = use_signal(|| old.channel);
    let other = use_signal(|| old.place.clone());
    let mut party = use_signal(|| match &old.party { None => "", Some(party) if party.listen => "listen", Some(_) => "watch" });
    let url = use_signal(|| old.party.as_ref().map(|party| party.url.clone()).unwrap_or_default());
    // `None` until they choose: as where it is.
    let mut tell = use_signal(|| None::<Option<Id>>);
    let (mut wrong, mut busy) = (use_signal(|| None::<String>), use_signal(|| false));
    let whole = app.place(space);
    let channels: Vec<_> = app.channels(space).into_iter().map(|badge| badge.channel).filter(|channel| channel.kind != Kind::Category).collect();
    let voice = channel().is_some_and(|id| channels.iter().any(|channel| channel.id == id && channel.kind == Kind::Voice));
    let sends: Vec<_> = channels.iter().filter(|channel| whole.as_ref().is_some_and(|place| may(place, Permission::MessageSend, Some(channel)))).cloned().collect();
    let telling = tell().unwrap_or_else(|| channel().filter(|id| sends.iter().any(|there| there.id == *id)));
    let new = event.is_none();
    let make = move |submitted: FormEvent| async move {
        submitted.prevent_default();
        let Some(begins) = words::from_local(&start.peek()) else { return wrong.set(Some("When does it start?".into())) };
        let ends = if end.peek().is_empty() { None } else { words::from_local(&end.peek()) };
        if title.peek().trim().is_empty() {
            return wrong.set(Some("Give it a title.".into()));
        }
        if ends.is_some_and(|ends| ends <= begins) {
            return wrong.set(Some("The end has to be after the start.".into()));
        }
        let party = (voice && !party.peek().is_empty()).then(|| Party { url: url.peek().trim().to_owned(), listen: *party.peek() == "listen" });
        if party.as_ref().is_some_and(|party| playable(&party.url).is_none()) {
            return wrong.set(Some("That link can't be played together. Use one from YouTube, or one straight to a video or music file.".into()));
        }
        let plan = Box::new(Plan {
            title: title.peek().trim().into(), text: text.peek().trim().into(), start: begins, end: ends, channel: *channel.peek(),
            place: if channel.peek().is_some() { String::new() } else { other.peek().trim().into() }, party,
        });
        let action = match event {
            Some(event) => Action::EventChange { space, event, plan },
            None => Action::EventCreate { space, event: Id::new(), plan, tell: telling },
        };
        let Some(client) = app.now() else { return };
        busy.set(true);
        match client.settle_saying(action).await {
            Ok(()) => app.close(),
            Err((code, word)) => {
                busy.set(false);
                wrong.set(Some(words::refused(code, word.as_deref())));
            }
        }
    };
    use_effect(|| page::call("grow", &[json!("event-text")]));
    let id_of = |value: String| value.parse::<Id>().ok();
    rsx! {
        Dialog { title: if new { "New event" } else { "Change event" }, onclose: move |()| app.close(),
            form { class: "body", onsubmit: make,
                Field { label: "Title", value: title, most: MAX_EVENT_TITLE as i64, focus: true }
                div { class: "pair",
                    Field { label: "Starts", value: start, kind: "datetime-local" }
                    Field { label: "Ends (optional)", value: end, kind: "datetime-local" }
                }
                Pick { label: "Where", at: channel().map(|id| id.to_string()).unwrap_or_default(), onpick: move |value| channel.set(id_of(value)),
                    options: std::iter::once((String::new(), "Somewhere else".to_owned())).chain(channels.iter().map(|channel| (channel.id.to_string(), format!("#{}", channel.name)))).collect::<Vec<_>>() }
                if channel().is_none() { Field { label: "Place or link (optional)", value: other, most: MAX_EVENT_PLACE as i64 } }
                if voice {
                    Pick { label: "Play something together", at: party(), onpick: move |value: String| party.set(match value.as_str() { "watch" => "watch", "listen" => "listen", _ => "" }),
                        options: [("", "No"), ("watch", "Watch together (video in the call)"), ("listen", "Listen together (a small player)")].map(|(value, name)| (value.to_owned(), name.to_owned())).to_vec() }
                    if !party().is_empty() { Field { label: "Link to play", value: url, most: 2000, placeholder: "https://youtu.be/…" } }
                }
                div { class: "field",
                    label { r#for: "event-text", "What is it about? (optional)" }
                    textarea { id: "event-text", rows: 3, maxlength: MAX_EVENT_TEXT as i64, initial_value: "{text.peek()}", oninput: move |event| text.set(event.value()) }
                }
                if new && !sends.is_empty() {
                    Pick { label: "Announce in a channel (optional)", at: telling.map(|id| id.to_string()).unwrap_or_default(), onpick: move |value| tell.set(Some(id_of(value))),
                        options: std::iter::once((String::new(), "Don't announce it".to_owned())).chain(sends.iter().map(|channel| (channel.id.to_string(), format!("#{}", channel.name)))).collect::<Vec<_>>() }
                    small { "Posts a quiet notice there that doesn't notify anyone." }
                }
                if let Some(wrong) = wrong() { p { class: "wrong", role: "alert", "{wrong}" } }
                button { class: "main", disabled: busy(), if new { "Create event" } else { "Save" } }
            }
        }
    }
}

// --- As a file for other calendars ----------------------------------------------------------------------------

fn plan_name(title: &str) -> String {
    let name: String = title.to_lowercase().split(|letter: char| !letter.is_alphanumeric()).filter(|part| !part.is_empty()).collect::<Vec<_>>().join("-");
    if name.is_empty() { "event".into() } else { name.chars().take(60).collect() }
}

fn save(app: App, space: Id, name: &str, events: &[CalendarEvent]) {
    let of = app.place(space).map(|place| place.space.name).unwrap_or_default();
    let file = ics(&of, space, purrlor_core::now(), events.iter().map(|event| {
        let at = place(app, space, &event.plan);
        (event, if event.plan.channel.is_some() { format!("{at} in {of}") } else { at })
    }));
    if let Some(said) = host::save_text(&format!("{name}.ics"), &file) {
        app.say(said);
    }
}

/// What is planned as an iCalendar file (RFC 5545), each with where it is.
fn ics<'a>(name: &str, space: Id, now: i64, events: impl Iterator<Item = (&'a CalendarEvent, String)>) -> String {
    let plain = |text: &str| text.replace('\\', "\\\\").replace(';', "\\;").replace(',', "\\,").replace("\r\n", "\\n").replace(['\n', '\r'], "\\n");
    let stamp = |at: i64| {
        let (year, month, day) = words::date(at.div_euclid(DAY));
        let seconds = at.rem_euclid(DAY) / 1000;
        format!("{year:04}{:02}{day:02}T{:02}{:02}{:02}Z", month + 1, seconds / 3600, seconds / 60 % 60, seconds % 60)
    };
    let mut lines: Vec<String> = ["BEGIN:VCALENDAR", "VERSION:2.0", "PRODID:-//Purrlor//Calendar//EN", "CALSCALE:GREGORIAN"].map(str::to_owned).to_vec();
    lines.push(format!("X-WR-CALNAME:{}", plain(name)));
    for (CalendarEvent { id, plan, .. }, place) in events {
        lines.extend(["BEGIN:VEVENT".into(), format!("UID:{id}@{space}"), format!("DTSTAMP:{}", stamp(now)), format!("DTSTART:{}", stamp(plan.start)), format!("DTEND:{}", stamp(plan.over())), format!("SUMMARY:{}", plain(&plan.title))]);
        let about: Vec<&str> = [plan.text.as_str(), plan.party.as_ref().map_or("", |party| &party.url)].into_iter().filter(|text| !text.is_empty()).collect();
        lines.extend((!about.is_empty()).then(|| format!("DESCRIPTION:{}", plain(&about.join("\n\n")))));
        lines.extend((!place.is_empty()).then(|| format!("LOCATION:{}", plain(&place))));
        lines.push("END:VEVENT".into());
    }
    lines.push("END:VCALENDAR".into());
    lines.iter().map(|line| folded(line)).collect()
}

/// A line of at most 75 bytes, and its rest on lines that begin with a space.
fn folded(line: &str) -> String {
    let (mut out, mut room) = (String::new(), 75);
    for letter in line.chars() {
        if letter.len_utf8() > room {
            out.push_str("\r\n ");
            room = 74;
        }
        room -= letter.len_utf8();
        out.push(letter);
    }
    out + "\r\n"
}

// --- Reminding --------------------------------------------------------------------------------------------------

/// When to be reminded, and what that is called.
fn times(now: i64) -> [(&'static str, i64); 4] {
    let morning = (words::day(now) + 1) * DAY + 9 * 60 * MINUTE;
    [("In 20 minutes", now + 20 * MINUTE), ("In 1 hour", now + 60 * MINUTE), ("In 3 hours", now + 180 * MINUTE), ("Tomorrow at 9:00", words::from_here(morning))]
}

#[component]
pub fn RemindWindow(space: Id, channel: Id, message: Id) -> Element {
    let app = use_app();
    let set = app.look(|store| store.reminders()).into_iter().find(|one| one.message == message);
    let now = purrlor_core::now();
    rsx! {
        Dialog { title: "Remind me", onclose: move |()| app.close(),
            div { class: "body choices",
                if let Some(set) = &set { p { class: "quiet", "Set for {words::moment(set.at, now)}." } }
                for (name, at) in times(now) {
                    button { key: "{name}", class: "wide", r#type: "button", onclick: move |_| {
                        app.act(Action::ReminderSet(purrlor_core::protocol::Reminder { message, space, channel, at }));
                        app.say(format!("You'll be reminded: {}.", words::moment(at, now)));
                        app.close();
                    }, "{name}" }
                }
                if set.is_some() { button { class: "link", r#type: "button", onclick: move |_| { app.act(Action::ReminderDrop { message }); app.close(); }, "Don't remind me" } }
            }
        }
    }
}

/// Something to be told of now.
#[derive(Debug, Clone, PartialEq)]
enum Due {
    Message { space: Id, channel: Id, message: Id, text: String },
    Event { space: Id, event: Box<CalendarEvent>, begins: bool },
}

/// One that has been on for longer than this isn't told of.
const LATE: i64 = 10 * MINUTE;

/// What is due, in a corner over everything until it is dealt with. The device works it out, so it needs no
/// connection and no notifications.
#[component]
pub fn DueCards() -> Element {
    let app = use_app();
    let calls = use_calls();
    let clock = use_clock(false);
    let mut seen = use_signal(|| app.note("events seen").unwrap_or_default());
    let due = use_memo(move || {
        let now = clock();
        let (reminders, going) = app.look(|store| Ok((store.reminders()?, store.going(now)?)));
        let messages = reminders.into_iter().filter(|one| one.at <= now).map(|one| {
            let text = app.look(|store| store.message(one.message)).filter(|message| !message.deleted).map(|message| message.text).unwrap_or_default();
            Due::Message { space: one.space, channel: one.channel, message: one.message, text: purrlor_core::protocol::text::plain(&text).chars().take(160).collect() }
        });
        let events = going.into_iter().filter(|(_, event)| event.plan.start - purrlor_core::protocol::EVENT_SOON <= now && now - event.plan.start < LATE).map(|(space, event)| {
            let begins = event.plan.start <= now;
            Due::Event { space, event: Box::new(event), begins }
        });
        let seen = seen.read();
        messages.chain(events.filter(|due| !seen.split(' ').any(|one| one == key(due)))).take(4).collect::<Vec<_>>()
    });
    let mut hide = move |due: &Due| {
        match due {
            Due::Message { message, .. } => app.act(Action::ReminderDrop { message: *message }),
            Due::Event { .. } => {
                let now = format!("{} {}", key(due), seen.peek());
                let now = now.split(' ').take(20).collect::<Vec<_>>().join(" ");
                app.set_note("events seen", &now);
                seen.set(now);
            }
        }
    };
    if due.read().is_empty() {
        return rsx! {};
    }
    rsx! {
        div { class: "due", role: "status", "aria-live": "polite",
            for one in due() {
                div { key: "{key(&one)}", class: "card",
                    match &one {
                        Due::Message { text, .. } => rsx! { b { "Reminder" } p { if text.is_empty() { "A message you wanted to come back to" } else { "{text}" } } },
                        Due::Event { event, begins, .. } => rsx! { b { "{event.plan.title}" } p { if *begins { "It begins now" } else { "Starts at {words::clock(event.plan.start)}" } } },
                    }
                    div { class: "row",
                        button { class: "main", r#type: "button", onclick: { let one = one.clone(); move |_| {
                            hide(&one);
                            app.close();
                            match &one {
                                Due::Message { space, channel, message, .. } => marks::find(app, *space, *channel, *message),
                                Due::Event { space, event, begins } => match event.plan.channel.filter(|_| *begins && event.plan.party.is_some()) {
                                    Some(channel) => { app.go(At::Space(*space, Some(channel))); calls.join(*space, channel); }
                                    None => app.go(At::Events(*space)),
                                },
                            }
                        } }, if matches!(&one, Due::Event { event, begins: true, .. } if event.plan.party.is_some()) { "Join now" } else { "Open" } }
                        button { class: "link", r#type: "button", onclick: { let one = one.clone(); move |_| hide(&one) }, "Dismiss" }
                    }
                }
            }
        }
    }
}

/// What tells one from another. An event is told of twice, and its time may change.
fn key(due: &Due) -> String {
    match due {
        Due::Message { message, .. } => message.to_string(),
        Due::Event { event, begins, .. } => format!("{}-{}-{}", event.id, event.plan.start, u8::from(*begins && event.plan.party.is_some())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_month_is_whole_weeks() {
        // December 2026 begins on a Tuesday.
        let (from, count) = grid(2026, 11, 0);
        assert_eq!((words::date(from), count), ((2026, 10, 30), 35));
        let (from, count) = grid(2026, 11, 6);
        assert_eq!((words::date(from), count), ((2026, 10, 29), 35));
        assert_eq!(grid(2027, 1, 0).1, 28, "February 2027 is four weeks from Monday on");
    }

    #[test]
    fn how_long_until() {
        assert_eq!([5_000, 725_000, 3 * 3_600_000 + 240_000, 51 * 3_600_000].map(until), ["5s", "12m 5s", "3h 4m", "2d 3h"]);
    }

    #[test]
    fn as_a_file() {
        let plan = Plan { title: "Tea; cake, \\ more".into(), text: "One\nTwo".into(), start: 1_798_761_600_000, end: None, channel: None, place: String::new(), party: None };
        let (space, id) = (Id::new(), Id::new());
        let file = ics("Cats", space, 0, [(&CalendarEvent { id, plan, by: String::new(), going: 0, interested: 0, mine: None }, "Café".to_owned())].into_iter());
        assert!(file.contains("\r\nSUMMARY:Tea\\; cake\\, \\\\ more\r\nDESCRIPTION:One\\nTwo\r\nLOCATION:Café\r\nEND:VEVENT\r\n"), "{file}");
        assert!(file.contains("DTSTART:20270101T000000Z\r\nDTEND:20270101T010000Z"), "{file}");
        assert!(file.replace("\r\n ", "").contains(&format!("UID:{id}@{space}")));
        let long = folded(&"é".repeat(80));
        assert!(long.split("\r\n").all(|line| line.len() <= 75) && long.replace("\r\n ", "").trim_end() == "é".repeat(80));
        assert_eq!((plan_name("Cat Café: night!"), plan_name("!!")), ("cat-café-night".into(), "event".into()));
    }
}
