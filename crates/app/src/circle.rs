//! Who follows someone, and whom they follow.
use dioxus::prelude::*;
use purrlor_core::protocol::{Answer, Code, Person, Query};

use crate::{files, people::FollowButton, social::{Face, Who, called}, state::use_app, ui::Dialog, words};

/// As many come at once.
const PAGE: usize = 100;

#[component]
pub fn Circle(person: Person, following: bool) -> Element {
    let app = use_app();
    let addresses = use_context::<files::Addresses>();
    let mut all = use_signal(Vec::<Person>::new);
    let (mut more, mut busy, mut failed) = (use_signal(|| false), use_signal(|| true), use_signal(|| None::<Code>));
    let account = person.account;
    let load = use_callback(move |()| {
        busy.set(true);
        spawn(async move {
            let after = all.peek().last().map(|person| person.account);
            let answer = match app.now() {
                Some(client) => client.get(Query::Circle { account, following, after }).await,
                None => Err(Code::HomeOffline),
            };
            match answer {
                Ok(Answer::People { people, files }) => {
                    addresses.take(files);
                    more.set(people.len() >= PAGE);
                    all.write().extend(people);
                    failed.set(None);
                }
                Ok(_) => failed.set(Some(Code::Unknown)),
                Err(code) => failed.set(Some(code)),
            }
            busy.set(false);
        });
    });
    use_hook(|| load.call(()));
    let me = app.account().map(|account| account.id);
    let own = me == Some(account);
    let name = called(&person);
    rsx! {
        Dialog { title: if !following { format!("Followers of {name}") } else if own { "You follow".into() } else { format!("{name} follows") }, onclose: move |()| app.close(),
            div { class: "body social-window",
                if all.read().is_empty() && !busy() && failed().is_none() {
                    p { class: "quiet", if !following { "No followers yet." } else if own { "You aren't following anyone yet." } else { "{name} isn't following anyone yet." } }
                }
                ul { class: "things",
                    for person in all() {
                        li { key: "{person.account}",
                            Face { person: person.clone(), small: true }
                            Who { person: person.clone() }
                            if me != Some(person.account) {
                                FollowButton { person }
                            }
                        }
                    }
                }
                if let Some(code) = failed() {
                    p { class: "wrong", {words::why(code)} }
                }
                if busy() {
                    p { class: "quiet", role: "status", "Loading…" }
                } else if more() || failed().is_some() {
                    button { class: "wide", r#type: "button", onclick: move |_| load.call(()), if more() { "Show more" } else { "Try again" } }
                }
            }
        }
    }
}
