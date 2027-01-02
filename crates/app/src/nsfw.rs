//! What is not safe for work: covered until someone presses to see it, whoever marked it.
use std::{collections::BTreeSet, rc::Rc};

use dioxus::prelude::*;
use purrlor_core::protocol::{Action, Audience, Id, Kind, MAX_WARNING, Nsfw, Permission, Post, Reported};

use serde_json::json;

use crate::{host, page, social::{self, allowed}, state::{App, At, use_app}, ui::Icon};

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

/// In the place of what is covered, with what its author warns of.
#[component]
pub fn Plate(id: Id, #[props(default)] warning: String) -> Element {
    let covers = use_covers();
    let mine = covers.is_mine(id);
    rsx! {
        button { class: "covered nsfw-plate", r#type: "button", onclick: move |_| covers.open(id),
            Icon { name: "eye-off" }
            span {
                if warning.is_empty() { b { "NSFW" } } else { strong { "Content warning: {warning}" } }
                if mine { " Covered by you. Press to show." } else { " Press to show." }
            }
        }
    }
}

/// Says that something is marked, and covers it again if it was opened.
#[component]
pub fn Tag(id: Id, marked: bool, own: bool, #[props(default)] warned: bool) -> Element {
    let covers = use_covers();
    let mine = covers.is_mine(id);
    if !marked && !mine {
        return rsx! {};
    }
    let opened = ((marked && !own) || mine) && !covers.over(id, marked, own);
    let called = if warned { "CW" } else { "NSFW" };
    rsx! {
        if opened {
            button { class: "nsfw", r#type: "button", title: "Cover it again", "aria-label": "{called}. Cover it again", onclick: move |_| covers.close(id), "{called}" }
        } else {
            span { class: "nsfw", title: if warned { "Content warning" }, "{called}" }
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

/// A warning in one's own words on what is being written. Nothing while there is none, and there has to be something
/// in it once there is ([`lacks`]).
#[component]
pub fn Warn(text: Signal<Option<String>>) -> Element {
    let mut text = text;
    let id = use_hook(|| format!("warning-{}", Id::new()));
    let there = text.read().is_some();
    rsx! {
        button { class: "nsfw", r#type: "button", title: "Content warning: in your own words, shown in its place until someone opens it", "aria-label": "Content warning", "aria-pressed": if there { "true" } else { "false" },
            onclick: {
                let id = id.clone();
                move |_| {
                    text.set((!there).then(String::new));
                    if !there {
                        page::call("enter", &[json!(id)]);
                    }
                }
            },
            "CW"
        }
        span { id: "{id}", class: "warn-of",
            if let Some(now) = text() {
                input { r#type: "text", "aria-label": "What you warn of", placeholder: "What it is about: spoilers, food, …", maxlength: MAX_WARNING as i64, value: "{now}", oninput: move |event| text.set(Some(event.value())) }
            }
        }
    }
}

/// The warning as it is sent: one line.
pub fn warned(text: Option<&str>) -> String {
    text.unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ").chars().take(MAX_WARNING).collect()
}

/// A warning was begun and has no words yet. Posting it without one would show what somebody meant to cover.
pub fn lacks(app: App, text: Option<&str>) -> bool {
    let lacks = text.is_some() && warned(text).is_empty();
    if lacks {
        app.say("Write what you warn of, or take the warning away.");
    }
    lacks
}

/// How a post's cover is shown while it is changed: marked, and warned of. What is marked only by its warning
/// isn't shown as marked too.
pub fn cover_of(post: &Post) -> (bool, Option<String>) {
    (post.nsfw && (post.warning.is_empty() || post.nsfw_forced), (!post.warning.is_empty()).then(|| post.warning.clone()))
}

/// What it takes to have a post covered as its author now says. What a moderator marked stays so.
pub fn recover(post: &Post, nsfw: bool, warning: Option<&str>) -> Vec<Action> {
    let (new, mut all) = (warned(warning), Vec::new());
    if new != post.warning {
        all.push(Action::PostWarning { post: post.id, text: new.clone() });
    }
    let (marked, wanted) = (post.nsfw || !new.is_empty(), nsfw || !new.is_empty());
    if marked != wanted && !post.nsfw_forced {
        all.push(Action::NsfwMark { about: Reported::Post { post: post.id }, nsfw: wanted });
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use purrlor_core::protocol::Person;

    #[test]
    fn a_cover_is_changed_with_as_little_as_it_takes() {
        let by = Person { account: Id::new(), name: "@mochi:x".into(), display: String::new(), avatar: None, color: None };
        let post = |nsfw, warning: &str| Post { pinned: false, muted: false, id: Id::new(), n: 5, at: 0, by: by.clone(), audience: Audience::Public, open: None, video: None, text: "hi".into(), edited: false, files: vec![], embeds: vec![], mentions: vec![], likes: 0, comments: 0, reposts: 0, liked: false, reposted: None, repost: false, original: None, remark: None, nsfw, nsfw_forced: false, nsfw_own: false, warning: warning.into(), hidden: false };
        let does = |post: &Post, nsfw, warning: Option<&str>| recover(post, nsfw, warning).into_iter().map(|action| match action {
            Action::PostWarning { text, .. } => format!("warn {text}"),
            Action::NsfwMark { nsfw, .. } => format!("mark {nsfw}"),
            other => panic!("{other:?}"),
        }).collect::<Vec<_>>();
        let (bare, marked, spiders) = (post(false, ""), post(true, ""), post(true, "spiders"));
        for one in [&bare, &marked, &spiders] {
            let (nsfw, warning) = cover_of(one);
            assert!(recover(one, nsfw, warning.as_deref()).is_empty(), "nothing was changed");
        }
        assert_eq!(does(&bare, false, Some(" big  spiders ")), ["warn big spiders"]);
        assert_eq!(does(&bare, true, None), ["mark true"]);
        assert_eq!(does(&marked, false, None), ["mark false"]);
        assert_eq!(does(&spiders, false, Some("")), ["warn ", "mark false"]);
        assert_eq!(does(&spiders, true, None), ["warn "]);
        assert!(recover(&Post { nsfw_forced: true, ..marked }, false, None).is_empty(), "that is a moderator's");
    }
}
