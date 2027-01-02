//! Who liked a post or a comment.
use dioxus::prelude::*;
use purrlor_core::protocol::{Answer, Code, Id, LIKERS, Query};

use crate::{files, people::FollowButton, social::{Face, Who}, state::use_app, ui::Dialog, words};

#[component]
pub fn LikedBy(post: Id, comment: Option<Id>) -> Element {
    let app = use_app();
    let addresses = use_context::<files::Addresses>();
    let found = use_resource(move || async move {
        match app.now().ok_or(Code::HomeOffline)?.get(Query::Likes { post, comment }).await? {
            Answer::People { people, files } => {
                addresses.take(files);
                Ok(people)
            }
            _ => Err(Code::Unknown),
        }
    });
    let me = app.account().map(|account| account.id);
    rsx! {
        Dialog { title: "Liked by", onclose: move |()| app.close(),
            div { class: "body social-window",
                match found() {
                    None => rsx! { p { class: "quiet", role: "status", "Loading…" } },
                    Some(Err(code)) => rsx! { p { class: "wrong", {words::why(code)} } },
                    Some(Ok(people)) => rsx! {
                        if people.is_empty() {
                            p { class: "quiet", "Nobody you can see likes it." }
                        }
                        ul { class: "things",
                            for person in people.iter().cloned() {
                                li { key: "{person.account}",
                                    Face { person: person.clone(), small: true }
                                    Who { person: person.clone() }
                                    if me != Some(person.account) {
                                        FollowButton { person }
                                    }
                                }
                            }
                        }
                        if people.len() >= LIKERS {
                            p { class: "quiet", "These are the latest {LIKERS}." }
                        }
                    },
                }
            }
        }
    }
}
