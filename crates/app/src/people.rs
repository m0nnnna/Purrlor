//! Other people as this person would have them: called by what a Space calls them, or blocked.
use std::collections::BTreeSet;

use dioxus::prelude::*;
use purrlor_core::protocol::{Account, Action, Id, MAX_DISPLAY};

use crate::{social, state::{Ask, Crowd, Open, use_app}, ui::{Avatar, Field}, words};

/// What someone is called in the Space on the screen: their nickname there, or their name.
pub fn called(crowd: &Crowd, name: &str) -> String {
    crowd.0.get(name).map(|member| member.nick.as_str()).filter(|nick| !nick.is_empty()).map_or_else(|| words::short(name).to_owned(), str::to_owned)
}

/// Those this person has blocked.
#[derive(Clone, Copy)]
struct Blocked(Memo<Vec<Account>>, Memo<BTreeSet<String>>);

pub fn provide_blocked() {
    let app = use_app();
    let accounts = use_memo(move || app.look(|store| store.blocked()));
    let names = use_memo(move || accounts.read().iter().map(|account| account.name.clone()).collect::<BTreeSet<_>>());
    use_context_provider(|| Blocked(accounts, names));
    let mut social = social::use_social();
    // What was read of the feeds before has them in it.
    let mut had = use_signal(|| None::<BTreeSet<String>>);
    use_effect(move || {
        let now = names.read().clone();
        if had.peek().as_ref().is_some_and(|had| *had != now) {
            social.forget_feeds();
        }
        had.set(Some(now));
    });
}

/// Their full names.
pub fn use_blocked() -> Memo<BTreeSet<String>> {
    use_context::<Blocked>().1
}

/// Blocks someone, after asking, or unblocks them.
#[component]
pub fn BlockButton(account: Id, name: String, #[props(default = "link danger")] class: &'static str) -> Element {
    let app = use_app();
    let blocked = use_context::<Blocked>().0;
    let is = blocked.read().iter().any(|one| one.id == account);
    let short = words::short(&name).to_owned();
    if is {
        return rsx! { button { class: "link", r#type: "button", onclick: move |_| app.act(Action::PersonBlock { account, blocked: false }), "Unblock {short}" } };
    }
    let ask = Ask {
        title: format!("Block {short}?"),
        text: "You two can't write to each other in DMs, their posts and videos are left out, and what they write in Spaces you share is shown closed. They aren't told.".into(),
        yes: "Block".into(),
        action: Action::PersonBlock { account, blocked: true },
    };
    rsx! { button { class, r#type: "button", onclick: move |_| app.show(Open::Ask(ask.clone())), "Block {short}" } }
}

/// The tab in one's own settings.
#[component]
pub fn BlockedList() -> Element {
    let app = use_app();
    let blocked = use_context::<Blocked>().0;
    rsx! {
        p { class: "quiet", "Whoever you block can't write to you in a DM, and what they write in Spaces you share is shown closed. They aren't told." }
        ul { class: "things", "aria-label": "Blocked",
            for account in blocked() {
                li { key: "{account.id}",
                    Avatar { name: account.name.clone(), small: true }
                    div { {words::short(&account.name)} }
                    button { class: "link", r#type: "button", "aria-label": "Unblock {words::short(&account.name)}", onclick: { let id = account.id; move |_| app.act(Action::PersonBlock { account: id, blocked: false }) }, "Unblock" }
                }
            }
        }
        if blocked.read().is_empty() {
            p { "You haven't blocked anyone." }
        }
    }
}

/// What someone is called in a Space, to change.
#[component]
pub fn Nickname(space: Id, account: Id, now: String, mine: bool) -> Element {
    let app = use_app();
    let nick = use_signal(|| now.clone());
    let save = move |event: FormEvent| async move {
        event.prevent_default();
        if app.settle(Action::MemberNick { space, account, nick: nick.peek().trim().into() }).await {
            app.say("Saved.");
        }
    };
    rsx! {
        form { class: "nickname", onsubmit: save,
            Field { label: if mine { "Your nickname in this Space" } else { "Nickname in this Space" }, value: nick, most: MAX_DISPLAY as i64, hint: "Leave it empty to go by the account's name." }
            button { class: "wide", disabled: nick.read().trim() == now, "Save the nickname" }
        }
    }
}

/// Follows someone, or stops.
#[component]
pub fn FollowButton(person: purrlor_core::protocol::Person) -> Element {
    let app = use_app();
    let social = crate::social::use_social();
    let addresses = use_context::<crate::files::Addresses>();
    let mut busy = use_signal(|| false);
    use_effect(move || {
        if (app.status)() == purrlor_core::Status::Online && social.follows.read().is_none() {
            social.load_follows(app, addresses);
        }
    });
    let account = person.account;
    let Some(following) = social.follows.read().as_ref().map(|follows| follows.people.iter().any(|there| there.account == account)) else { return rsx! {} };
    rsx! {
        button { class: if following { "wide follow" } else { "main follow" }, r#type: "button", disabled: busy(), "aria-pressed": if following { "true" } else { "false" },
            onclick: move |_| {
                let person = person.clone();
                async move {
                    busy.set(true);
                    social.follow_person(app, person, !following).await;
                    busy.set(false);
                }
            },
            if following { "Following" } else { "Follow" }
        }
    }
}
