//! Who is in a Space, and what can be done about one of them.
use dioxus::prelude::*;
use purrlor_core::{Place, now, protocol::{Action, Id, Member, Permission, Reported, Role}};

use crate::{around::{Standing, There, Words, is_out, use_around}, people::{self, BlockButton, Nickname}, call::VoiceOf, dms, state::{At, Ask, Open, color, may, use_app, use_crowd}, ui::{Avatar, Dialog, Field, Icon, Pick, Switch, named}, words, social::{self, To}};

/// Drawn at once. The rest can be searched for.
const MOST: usize = 200;

/// Members under their highest role, highest first.
fn groups(place: &Place, members: Vec<Member>) -> Vec<(Id, String, Vec<Member>)> {
    let mut roles: Vec<&Role> = place.roles.iter().filter(|role| role.id != place.space.id).collect();
    roles.sort_by_key(|role| -role.position);
    let mut groups: Vec<(Id, String, Vec<Member>)> = roles.iter().map(|role| (role.id, role.name.clone(), vec![])).collect();
    groups.push((place.space.id, "Members".into(), vec![]));
    for member in members {
        let at = roles.iter().position(|role| member.roles.contains(&role.id)).unwrap_or(roles.len());
        groups[at].2.push(member);
    }
    groups.retain(|(.., members)| !members.is_empty());
    groups
}

#[component]
pub fn Members(space: Id) -> Element {
    let app = use_app();
    let faces = use_context::<crate::faces::Faces>();
    let around = use_around();
    let crowd = use_crowd();
    let place = use_memo(move || app.place(space));
    let search = use_signal(String::new);
    let mut folded = use_signal(std::collections::BTreeSet::<Id>::new);
    let (mut search_now, mut open) = (search, app.members);
    // In the order of what they are called, each with that and their account in small letters to look for.
    let sorted = use_memo(move || {
        let crowd = crowd.read();
        let mut all: Vec<(String, String, Member)> = crowd.0.values().map(|member| (people::called(&crowd, &member.name).to_lowercase(), words::short(&member.name).to_lowercase(), member.clone())).collect();
        all.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
        all
    });
    let Some(there) = place() else { return rsx! {} };
    let wanted = search.read().trim().to_lowercase();
    let found: Vec<Member> = sorted.read().iter().filter(|(called, name, _)| wanted.is_empty() || called.contains(&wanted) || name.contains(&wanted)).map(|(.., member)| member.clone()).collect();
    let more = found.len().saturating_sub(MOST);
    // Those who are there come first, also when there are too many to draw.
    let (mut found, out): (Vec<Member>, Vec<Member>) = found.into_iter().partition(|member| !is_out(around, app, &member.name));
    let missing = out.len();
    found.truncate(MOST);
    let out: Vec<Member> = out.into_iter().take(MOST - found.len()).collect();
    let mut all = groups(&there, found);
    if !out.is_empty() {
        all.push((Id(Default::default()), "Offline".into(), out));
    }
    let owner = there.space.owner;
    let mut fold = move |group: Id| {
        let mut now = folded.write();
        if !now.remove(&group) {
            now.insert(group);
        }
    };
    rsx! {
        aside { class: "members", "aria-label": "Members",
            if !(app.narrow)() {
                crate::look::Clock {}
            }
            header {
                h2 { "Members" span { class: "quiet", "{crowd.read().0.len()}" } }
                button { class: "plain", "aria-label": "Close the list of members", onclick: move |_| open.set(false), Icon { name: "close" } }
            }
            input { r#type: "search", placeholder: "Find someone", "aria-label": "Find someone", oninput: move |event| search_now.set(event.value()) }
            div { class: "list",
                for (id, name, members) in all {
                    section { key: "{id}", "data-out": if name == "Offline" { "true" },
                        h3 { button { r#type: "button", "aria-expanded": if folded.read().contains(&id) { "false" } else { "true" }, onclick: move |_| fold(id), Icon { name: "down" } "{name}" span { if name == "Offline" { "{missing}" } else { "{members.len()}" } } } }
                        for member in members.into_iter().filter(|_| !folded.read().contains(&id)) {
                            button { key: "{member.account}", class: "member", title: "{member.name}", "data-timeout": if member.timeout > now() { "true" }, onclick: move |_| app.show(Open::Member(space, member.account)),
                                There { name: member.name.clone(), small: true }
                                span { class: "name", style: color(&there, &member).map_or_else(|| faces.color(app, &member.name), |color| format!("--name:{color}")), {people::called(&crowd.read(), &member.name)} {crate::everyone::badges(app, &member.name)} Words { name: member.name.clone() } }
                                if member.account == owner {
                                    small { "Owner" }
                                }
                            }
                        }
                    }
                }
                if crowd.read().0.is_empty() {
                    p { class: "quiet", "They show once there is a connection." }
                }
                if more > 0 {
                    p { class: "quiet", "And {more} more. Search to find them." }
                }
            }
        }
    }
}

#[component]
pub fn MemberCard(space: Id, account: Id) -> Element {
    let app = use_app();
    let crowd = use_crowd();
    let place = use_memo(move || app.place(space));
    let reason = use_signal(String::new);
    let mut minutes = use_signal(|| 10_u32);
    let member = use_memo(move || crowd.read().0.values().find(|member| member.account == account).cloned());
    let (Some(there), Some(member)) = (place(), member()) else {
        return rsx! { Dialog { title: "Gone", onclose: move |()| app.close(), p { class: "body", "They aren't in this Space any more." } } };
    };
    let me = there.me.account == account;
    let mine = there.standing().rank();
    let above = !me && mine > there.space.standing(&there.roles, &member).rank();
    let can = |permission| above && may(&there, permission, None);
    let (roles, timeout, kick, ban) = (may(&there, Permission::RoleManage, None), can(Permission::MemberTimeout), can(Permission::MemberKick), can(Permission::MemberBan));
    let short = people::called(&crowd.read(), &member.name);
    let nicked = me || (above && may(&there, Permission::MemberTimeout, None));
    let mut listed: Vec<Role> = there.roles.iter().filter(|role| role.id != space).cloned().collect();
    listed.sort_by_key(|role| -role.position);
    let out = member.timeout > now();
    let end = move |action: Action| async move {
        if app.settle(action).await {
            app.close();
        }
    };
    let give = Ask {
        title: format!("Give this Space to {short}?"),
        text: "They become its owner and can do everything. You can't take it back; only they can return it.".into(),
        yes: "Give it away".into(),
        action: Action::SpaceGive { space, account },
    };
    rsx! {
        Dialog { title: short.clone(), onclose: move |()| app.close(),
            div { class: "body",
                div { class: "who", Avatar { name: member.name.clone() } p { "{member.name} " {crate::everyone::badges(app, &member.name)} } }
                Standing { name: member.name.clone() }
                To { at: At::Person(social::handle(&member.name, &social::home(app))), class: "wide", "See their profile" }
                if !me {
                    button { class: "wide", onclick: move |_| async move { if dms::write_to(app, vec![account]).await { app.close(); } }, Icon { name: "chat" } "Write to {short}" }
                }
                if there.space.owner == account {
                    p { class: "quiet", "Owns this Space." }
                }
                if nicked {
                    Nickname { key: "{member.nick}", space, account, now: member.nick.clone(), mine: me }
                }
                if out {
                    p { class: "wrong", "Timed out until {words::moment(member.timeout, now())}." }
                }
                fieldset { class: "picks",
                    legend { "Roles" }
                    for role in listed.clone() {
                        Switch {
                            key: "{role.id}",
                            label: role.name.clone(),
                            on: member.roles.contains(&role.id),
                            disabled: !roles || !(me || above) || role.position >= mine,
                            onchange: move |has| { spawn(async move { app.settle(Action::MemberRole { space, account, role: role.id, has }).await; }); },
                        }
                    }
                    if listed.is_empty() {
                        p { class: "quiet", "This Space has no roles yet." }
                    }
                }
                VoiceOf { space, member: member.clone(), me, above }
                if timeout || kick || ban {
                    fieldset { class: "picks apart",
                        legend { "Moderation" }
                        Field { label: "Reason, for the audit log", value: reason, most: 500 }
                        if timeout {
                            div { class: "row",
                                if out {
                                    button { class: "wide", onclick: move |_| async move { app.settle(Action::MemberTimeout { space, account, minutes: 0, reason: String::new() }).await; }, "End the timeout" }
                                } else {
                                    Pick { label: "Timeout", inline: true, at: minutes().to_string(), options: named([(10, "10 minutes"), (60, "1 hour"), (1440, "1 day"), (10_080, "1 week")]), onpick: move |to: String| minutes.set(to.parse().unwrap_or(10)) }
                                    button { class: "wide", onclick: move |_| async move { app.settle(Action::MemberTimeout { space, account, minutes: minutes(), reason: reason() }).await; }, "Time out" }
                                }
                            }
                        }
                        div { class: "row",
                            if kick {
                                button { class: "wide danger", onclick: move |_| end(Action::MemberKick { space, account, reason: reason() }), "Kick" }
                            }
                            if ban {
                                button { class: "wide danger", onclick: move |_| end(Action::MemberBan { space, account, reason: reason() }), "Ban" }
                            }
                        }
                    }
                }
                if !me {
                    div { class: "row",
                        button { class: "link", r#type: "button", onclick: { let who = short.clone(); move |_| app.show(Open::Report(Reported::Person { account }, who.clone(), None)) }, "Report {short}" }
                        BlockButton { account, name: member.name.clone() }
                    }
                }
                if !me && there.space.owner == there.me.account {
                    button { class: "link danger", onclick: move |_| app.show(Open::Ask(give.clone())), "Give this Space to {short}" }
                }
            }
        }
    }
}
