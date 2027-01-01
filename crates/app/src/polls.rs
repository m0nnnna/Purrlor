//! Polls: making one, and voting on one in a channel.
use dioxus::prelude::*;
use purrlor_core::protocol::{Action, Id, MAX_OPTION, MAX_OPTIONS, MAX_TEXT, Poll};

use crate::{chat::Rights, people::{self, use_blocked}, state::{Ask, Open, use_app, use_crowd}, ui::{Dialog, Field, Icon, Switch}, words};

/// How many chose each option, how many people chose anything, and whether results are shown: hidden ones only
/// once the poll has ended.
fn tally(poll: &Poll) -> (Vec<usize>, usize, bool) {
    let counts = (0..poll.options.len()).map(|at| poll.votes.get(at).map_or(0, Vec::len)).collect();
    let mut voters: Vec<&String> = poll.votes.iter().flatten().collect();
    voters.sort_unstable();
    voters.dedup();
    (counts, voters.len(), !poll.hidden || poll.ended)
}

fn percent(count: usize, voters: usize) -> usize {
    (count * 100 + voters / 2).checked_div(voters).unwrap_or(0)
}

#[component]
pub fn PollCard(space: Id, channel: Id, message: Id, question: String, poll: Poll, mine: bool) -> Element {
    let app = use_app();
    let crowd = use_crowd();
    let blocked = use_blocked();
    // What is ticked and not yet sent, where several can be chosen.
    let mut ticked = use_signal(|| None::<Vec<u32>>);
    let mut who = use_signal(|| false);
    let Rights { me, react, delete } = use_context::<Memo<Rights>>()();
    let vote = react && !poll.ended;
    let end = !poll.ended && (mine || delete);
    let had = poll.of(&me);
    let chosen = ticked().unwrap_or_else(|| had.clone());
    let (counts, voters, shown) = tally(&poll);
    let several = poll.most > 1;
    let ask = Ask { title: "End this poll?".into(), text: "Nobody can vote after that, and it can't be opened again.".into(), yes: "End poll".into(), action: Action::PollEnd { space, channel, message } };
    let options = poll.options.clone();
    let most = poll.most as usize;
    rsx! {
        div { class: "poll", role: "group", "aria-label": "Poll: {question}",
            p { class: "question", b { "{question}" } if poll.ended { small { "Ended" } } }
            ul {
                for (at, option) in (0..).zip(options) {
                    li { key: "{at}",
                        button {
                            r#type: "button", class: "option", "aria-pressed": if chosen.contains(&at) { "true" } else { "false" }, disabled: !vote,
                            onclick: { let had = had.clone(); move |_| {
                                if several {
                                    let mut picks = ticked.peek().clone().unwrap_or_else(|| had_now(app, space, channel, message, &had));
                                    match picks.iter().position(|one| *one == at) {
                                        Some(there) => drop(picks.remove(there)),
                                        None if picks.len() < most => picks.push(at),
                                        None => return app.say(format!("You can pick up to {most}.")),
                                    }
                                    ticked.set(Some(picks));
                                } else {
                                    let again = had_now(app, space, channel, message, &had) == [at];
                                    app.act(Action::PollVote { space, channel, message, options: if again { vec![] } else { vec![at] } });
                                }
                            } },
                            span { class: "label", "{option}" }
                            if shown {
                                span { class: "tally", "{counts[at as usize]} · {percent(counts[at as usize], voters)}%" }
                                span { class: "share", "aria-hidden": "true", i { style: "width:{percent(counts[at as usize], voters)}%" } }
                            }
                        }
                    }
                }
            }
            if several && vote {
                button { class: "wide", r#type: "button", disabled: ticked().is_none_or(|picks| same(&picks, &poll.of(&me))),
                    onclick: move |_| if let Some(options) = ticked.write().take() { app.act(Action::PollVote { space, channel, message, options }) },
                    if poll.of(&me).is_empty() { "Vote" } else { "Change vote" }
                }
            }
            p { class: "foot",
                span { if voters == 1 { "1 person voted" } else { "{voters} people voted" } }
                if !shown {
                    span { "Votes hidden until the poll ends" }
                }
                if several && !poll.ended {
                    span { "Pick up to {poll.most}" }
                }
                if shown && voters > 0 {
                    button { class: "link", r#type: "button", onclick: move |_| who.set(true), "Who voted" }
                }
                if end {
                    button { class: "link", r#type: "button", onclick: move |_| app.show(Open::Ask(ask.clone())), "End poll" }
                }
            }
        }
        if who() {
            Dialog { title: "Who voted", onclose: move |()| who.set(false),
                div { class: "body",
                    ul { class: "things",
                        for (at, option) in poll.options.iter().enumerate() {
                            li { key: "{at}", div {
                                b { "{option}" }
                                small { {poll.votes.get(at).into_iter().flatten().filter(|name| !blocked.read().contains(*name)).map(|name| people::called(&crowd.read(), name)).collect::<Vec<_>>().join(", ")} }
                            } }
                        }
                    }
                }
            }
        }
    }
}

/// What this person has chosen now, also what is still on its way. `shown` is what the poll on the screen says, for
/// one that isn't stored here.
fn had_now(app: crate::state::App, space: Id, channel: Id, message: Id, shown: &[u32]) -> Vec<u32> {
    let Some(client) = app.now() else { return vec![] };
    let me = app.account().map(|account| account.name).unwrap_or_default();
    let stored = client.store(|store| store.message(message)).ok().flatten().and_then(|message| message.marks.poll).map_or_else(|| shown.to_vec(), |poll| poll.of(&me));
    let waiting = client.store(|store| store.outbox()).unwrap_or_default();
    waiting.into_iter().rev().find_map(|pending| match pending.action {
        Action::PollVote { space: there, channel: of, message: id, options } if (there, of, id) == (space, channel, message) && pending.failed.is_none() => Some(options),
        _ => None,
    }).unwrap_or(stored)
}

fn same(one: &[u32], other: &[u32]) -> bool {
    one.len() == other.len() && one.iter().all(|at| other.contains(at))
}

/// The window for a new poll.
#[component]
pub fn NewPoll(space: Id, channel: Id, onclose: EventHandler<()>) -> Element {
    let app = use_app();
    let question = use_signal(String::new);
    // Each with a key of its own, so that taking one out moves no other's text.
    let mut answers = use_signal(|| vec![(0_u32, String::new()), (1, String::new())]);
    let mut next = use_signal(|| 2_u32);
    let mut hidden = use_signal(|| false);
    let mut several = use_signal(|| false);
    let mut most = use_signal(|| 2_u32);
    let mut wrong = use_signal(|| None::<String>);
    let mut busy = use_signal(|| false);
    let make = move |event: FormEvent| async move {
        event.prevent_default();
        let options: Vec<String> = answers.peek().iter().map(|(_, text)| text.trim().to_owned()).filter(|text| !text.is_empty()).collect();
        let text = question.peek().trim().to_owned();
        if text.is_empty() {
            return wrong.set(Some("Add a question".into()));
        }
        if options.len() < 2 {
            return wrong.set(Some("Add at least 2 answers".into()));
        }
        let most = if several() { most().clamp(2, options.len() as u32) } else { 1 };
        let poll = Poll { options, most, hidden: hidden(), ended: false, votes: vec![] };
        let Some(client) = app.now() else { return };
        busy.set(true);
        // Waited for, so that nothing written here is lost if it is refused.
        match client.settle_saying(Action::MessageSend { space, channel, message: Id::new(), text, reply: None, thread: None, poll: Some(Box::new(poll)), files: vec![], secret: None, nsfw: false }).await {
            Ok(()) => onclose.call(()),
            Err((code, word)) => {
                busy.set(false);
                wrong.set(Some(words::refused(code, word.as_deref())));
            }
        }
    };
    let count = answers.read().len();
    let dm = app.place(space).is_some_and(|place| place.space.dm.is_some());
    rsx! {
        Dialog { title: "Create poll", onclose,
            form { class: "body", onsubmit: make,
                Field { label: "Question", value: question, most: MAX_TEXT as i64, placeholder: "What should we get for the office cats?", focus: true }
                fieldset { class: "picks",
                    legend { "Answers" }
                    for (at, (key, text)) in answers.peek().clone().into_iter().enumerate() {
                        div { key: "{key}", class: "row answer",
                            input { r#type: "text", initial_value: "{text}", maxlength: MAX_OPTION as i64, "aria-label": "Answer {at + 1}", placeholder: "Answer {at + 1}",
                                oninput: move |event| if let Some(one) = answers.write().iter_mut().find(|one| one.0 == key) { one.1 = event.value(); },
                            }
                            if count > 2 {
                                button { class: "plain", r#type: "button", "aria-label": "Remove answer {at + 1}", onclick: move |_| answers.write().retain(|one| one.0 != key), Icon { name: "close" } }
                            }
                        }
                    }
                    if count < MAX_OPTIONS {
                        button { class: "link", r#type: "button", onclick: move |_| { answers.write().push((next(), String::new())); next += 1; }, Icon { name: "plus" } "Add answer" }
                    }
                    small { "{count} of up to {MAX_OPTIONS} answers" }
                }
                Switch { label: "Hide votes until the poll ends", on: hidden(), onchange: move |on| hidden.set(on) }
                Switch { label: "Allow multiple answers", on: several(), onchange: move |on| several.set(on) }
                if several() {
                    div { class: "field",
                        label { r#for: "poll-most", "Up to how many answers" }
                        input { id: "poll-most", r#type: "number", min: "2", max: "{count}", initial_value: "{most.peek()}", oninput: move |event| most.set(event.value().parse().unwrap_or(2)) }
                    }
                }
                if dm {
                    p { class: "quiet", "The server can't read the question or the answers. It does see who picks which number." }
                }
                if let Some(wrong) = wrong() {
                    p { class: "wrong", role: "alert", "{wrong}" }
                }
                button { class: "main", disabled: busy(), "Create poll" }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_results_show_once_it_ended() {
        let mut poll = Poll { options: vec!["bed".into(), "box".into()], most: 2, hidden: true, ended: false, votes: vec![vec!["a".into(), "b".into()], vec!["a".into()]] };
        assert_eq!(tally(&poll), (vec![2, 1], 2, false));
        poll.ended = true;
        assert!(tally(&poll).2);
        assert_eq!((percent(1, 2), percent(1, 3), percent(0, 0)), (50, 33, 0));
        assert!(same(&[1, 0], &[0, 1]) && !same(&[0], &[0, 1]));
    }
}
