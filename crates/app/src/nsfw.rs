//! What is not safe for work: covered until someone presses to see it, whoever marked it.
use std::{collections::BTreeSet, rc::Rc};

use dioxus::prelude::*;
use purrlor_core::protocol::{Audience, Id, Kind, Nsfw, Permission, Post};

use crate::{host, social::{self, allowed}, state::{App, At, use_app}, ui::Icon};

/// What stays covered here, and what was uncovered since the app started. By number, so that a list that draws
/// something again covers nothing that was opened.
#[derive(Clone, Copy)]
pub struct Covers {
    /// Covered by this person, for themselves.
    mine: Memo<BTreeSet<Id>>,
    shown: Signal<BTreeSet<Id>>,
    /// Whether they run this server.
    pub admin: Signal<bool>,
}

impl Covers {
    pub fn is_mine(self, id: Id) -> bool {
        self.mine.read().contains(&id)
    }

    /// Whether this isn't to be seen now. One's own is never covered by what others say of it.
    pub fn over(self, id: Id, marked: bool, own: bool) -> bool {
        ((marked && !own) || self.is_mine(id)) && !self.shown.read().contains(&id)
    }

    pub fn open(mut self, id: Id) {
        self.shown.write().insert(id);
    }

    /// Covered again, also when it is marked anew.
    pub fn close(mut self, id: Id) {
        if self.shown.peek().contains(&id) {
            self.shown.write().remove(&id);
        }
    }

    pub async fn ask_admin(mut self) {
        if let Ok(me) = host::request("GET", "auth/me", None).await {
            self.admin.set(me["admin"] == true);
        }
    }
}

/// Call once, above everything that can be covered.
pub fn provide() {
    let app = use_app();
    let covers = Covers {
        mine: use_memo(move || app.look(|store| store.nsfw_mine()).into_iter().collect()),
        shown: use_signal(BTreeSet::new),
        admin: use_signal(|| false),
    };
    use_context_provider(|| covers);
    use_effect(move || {
        if !social::is_visiting() && (app.status)() == purrlor_core::Status::Online {
            spawn(covers.ask_admin());
        }
    });
}

pub fn use_covers() -> Covers {
    use_context()
}

/// Whether this person keeps order where a post is: in its Space, or on the server.
pub fn keeps_order(app: App, covers: Covers, post: &Post) -> bool {
    match post.audience {
        Audience::Space(_) => allowed(app, post.audience, Permission::MessageDelete),
        _ => (covers.admin)(),
    }
}

/// What a moderator presses on something that its author has marked.
pub const INSIST: &str = "Keep it NSFW";

/// And once they have, which leaves what the author said.
pub const LEAVE: &str = "Let the author unmark it";

/// Whether a moderator can add their word to the author's.
pub fn may_insist(says: Nsfw, mine: bool) -> bool {
    says.author && !says.moderator && !mine
}

/// Whether taking it back leaves the author's word, which the menu says then.
pub fn leaves(says: Nsfw, mine: bool) -> bool {
    says.author && says.moderator && !mine
}

/// What the button that marks it, or takes that back, is called.
pub fn mark_name(says: Nsfw, mine: bool) -> &'static str {
    match says {
        _ if leaves(says, mine) => LEAVE,
        Nsfw { author: false, moderator: false } => "Mark as NSFW",
        _ => "Not NSFW",
    }
}

/// Whether a post is at home on this server. An admin deletes only here, and marks and hides anything for this
/// server.
pub fn is_ours(app: App, post: &Rc<Post>) -> bool {
    !social::handle(&post.by.name, &social::home(app)).contains(':')
}

/// In the place of what is covered.
/// A channel that is marked: whoever opens it first on this device is asked before anything of it shows.
#[component]
pub fn Door(space: Id, channel: Id, children: Element) -> Element {
    let app = use_app();
    let mut open = use_signal(|| app.note(&format!("nsfw {channel}")).is_some());
    let there = use_memo(move || app.channels(space).into_iter().map(|badge| badge.channel).find(|there| there.id == channel));
    let Some(there) = there().filter(|there| there.nsfw && !open()) else { return children };
    let enter = move |_| {
        app.set_note(&format!("nsfw {channel}"), "yes");
        open.set(true);
    };
    let leave = move |_| {
        // Back to a channel that may be shown, or on a phone to the list.
        let other = app.channels(space).into_iter().map(|badge| badge.channel).find(|other| other.kind == Kind::Text && !other.nsfw);
        app.go(match other.filter(|_| !*app.narrow.peek()) {
            Some(other) => At::Space(space, Some(other.id)),
            None if *app.narrow.peek() => At::Space(space, None),
            None => At::Home,
        });
    };
    rsx! {
        main { class: "empty nsfw-door", "aria-label": "{there.name}",
            span { class: "nsfw", "NSFW" }
            h1 { "Do not open this at work" }
            p { "#{there.name} is marked NSFW. It may have adult content that isn't safe to have on a screen around other people." }
            div { class: "row",
                button { class: "wide", onclick: leave, "Go back" }
                button { class: "main", onclick: enter, "I'm 18 or older, continue" }
            }
        }
    }
}

#[component]
pub fn Plate(id: Id) -> Element {
    let covers = use_covers();
    let mine = covers.is_mine(id);
    rsx! {
        button { class: "covered nsfw-plate", r#type: "button", onclick: move |_| covers.open(id),
            Icon { name: "eye-off" }
            span { b { "NSFW" } if mine { " Covered by you. Press to show." } else { " Press to show." } }
        }
    }
}

/// Says that something is marked, and covers it again if it was opened.
#[component]
pub fn Tag(id: Id, marked: bool, own: bool) -> Element {
    let covers = use_covers();
    let mine = covers.is_mine(id);
    if !marked && !mine {
        return rsx! {};
    }
    let opened = ((marked && !own) || mine) && !covers.over(id, marked, own);
    rsx! {
        if opened {
            button { class: "nsfw", r#type: "button", title: "Cover it again", "aria-label": "NSFW. Cover it again", onclick: move |_| covers.close(id), "NSFW" }
        } else {
            span { class: "nsfw", "NSFW" }
        }
    }
}

/// Marks what is being written.
#[component]
pub fn Toggle(on: Signal<bool>) -> Element {
    let mut on = on;
    rsx! {
        button { class: "nsfw", r#type: "button", title: "Not safe for work: covered until someone presses to see it", "aria-pressed": if on() { "true" } else { "false" }, onclick: move |_| on.toggle(), "NSFW" }
    }
}
