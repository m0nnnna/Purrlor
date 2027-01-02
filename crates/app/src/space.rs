//! A Space's settings and a channel's.
use std::collections::BTreeSet;

use dioxus::prelude::*;
use purrlor_core::{Place, now, protocol::{Account, Action, Answer, Audit, Ban, Channel, Code, Id, Invite, Kind, Permission, Permissions, Query, Role}};
use serde_json::json;

use crate::{builder::{Arriving, Choose, Got}, emotes::EmoteSettings, social::Emblem, hooks::Webhooks, host, notify::LevelPick, reports::Words, page, shell::{ChannelPicture, Under, when}, state::{Ask, Open, may, use_app}, ui::{Dialog, Field, Icon, Pick, Switch, Tabs, named}, words};

#[component]
pub fn SpaceSettings(space: Id) -> Element {
    let app = use_app();
    let place = use_memo(move || app.place(space));
    let at = use_signal(|| "Overview");
    let Some(there) = place() else { return rsx! {} };
    let can = |permission| may(&there, permission, None);
    let mut tabs = vec!["Overview"];
    tabs.extend(can(Permission::RoleManage).then_some("Roles"));
    tabs.extend((can(Permission::InviteCreate) || can(Permission::SpaceManage)).then_some("Invites"));
    tabs.extend(can(Permission::EmoteManage).then_some("Emotes"));
    tabs.extend(can(Permission::MemberBan).then_some("Bans"));
    tabs.extend(can(Permission::SpaceManage).then_some("Blocked words"));
    tabs.extend(can(Permission::AuditRead).then_some("Audit log"));
    let shown = if tabs.contains(&at()) { at() } else { "Overview" };
    rsx! {
        Dialog { title: there.space.name.clone(), wide: true, onclose: move |()| app.close(),
            div { class: "settings",
                if tabs.len() > 1 {
                    Tabs { names: tabs, at }
                }
                div { class: "body",
                    match shown {
                        "Roles" => rsx! { Roles { space } },
                        "Invites" => rsx! { Invites { space } },
                        "Bans" => rsx! { Bans { space } },
                        "Blocked words" => rsx! { Words { space } },
                        "Emotes" => rsx! { EmoteSettings { space } },
                        "Audit log" => rsx! { AuditLog { space } },
                        _ => rsx! { Overview { space } },
                    }
                }
            }
        }
    }
}

#[component]
fn Overview(space: Id) -> Element {
    let app = use_app();
    let first = use_hook(|| app.place(space));
    let place = use_memo(move || app.place(space));
    let name = use_signal(|| first.as_ref().map(|there| there.space.name.clone()).unwrap_or_default());
    let description = use_signal(|| first.as_ref().map(|there| there.space.description.clone()).unwrap_or_default());
    let mut public = use_signal(|| first.as_ref().is_some_and(|there| there.space.public));
    use_context_provider(|| Arriving(Signal::new(BTreeSet::new())));
    let picture = move |icon: String| async move {
        if app.settle(Action::SpaceChange { space, name: None, description: None, public: None, icon: Some(icon) }).await {
            app.say("Saved.");
        }
    };
    let Some(there) = place() else { return rsx! {} };
    let owner = there.space.owner == there.me.account;
    let same = name.read().trim() == there.space.name && description.read().trim() == there.space.description && public() == there.space.public;
    let save = move |event: FormEvent| async move {
        event.prevent_default();
        let action = Action::SpaceChange { space, name: Some(name().trim().into()), description: Some(description().trim().into()), public: Some(public()), icon: None };
        if app.settle(action).await {
            app.say("Saved.");
        }
    };
    let called = there.space.name.clone();
    let leave = Ask { title: format!("Leave {called}?"), text: "You need an invite to come back, unless anyone may join.".into(), yes: "Leave".into(), action: Action::SpaceLeave { space } };
    let delete = Ask { title: format!("Delete {called}?"), text: "Its channels and every message in them are gone for everyone, and can't be brought back.".into(), yes: "Delete the Space".into(), action: Action::SpaceDelete { space } };
    rsx! {
        if may(&there, Permission::SpaceManage, None) {
            div { class: "row emblem",
                Emblem { space: there.space.clone() }
                Choose { id: "space-picture", label: "Choose a picture", crop: (1.0, 512), onpicked: move |got: Got| picture(got.file.media) }
                if there.space.icon.is_some() {
                    button { class: "link", r#type: "button", onclick: move |_| picture(String::new()), "Remove it" }
                }
            }
            form { onsubmit: save,
                Field { label: "Name", value: name, most: 100 }
                Field { label: "Description", value: description, most: 1000 }
                Switch { label: "Anyone may join", hint: "Everyone finds it on their home page, also on servers this one is connected to. Without this, people need an invite.", on: public(), onchange: move |on| public.set(on) }
                button { class: "main", disabled: same || name().trim().is_empty(), "Save" }
            }
            if there.space.public {
                // In a box of its own, or it is squeezed when the window is low.
                div {
                    Switch {
                        label: "Show its posts to people who aren't in it", on: there.space.open,
                        hint: "What is posted here from now on can be read and followed by everyone with an account, also on servers this one is connected to. Only members answer. What was posted before stays for members, and so does everything once you turn this off.",
                        onchange: move |open| async move { app.settle(Action::SpaceOpen { space, open }).await; },
                    }
                }
            }
        } else {
            p { if there.space.description.is_empty() { "This Space has no description." } else { "{there.space.description}" } }
        }
        hr {}
        LevelPick { space }
        hr {}
        if owner {
            p { class: "quiet", "You own this Space. To leave it, first give it to another member: open them in the list of members." }
            button { class: "wide danger", onclick: move |_| app.show(Open::Ask(delete.clone())), "Delete this Space" }
        } else {
            button { class: "wide danger", onclick: move |_| app.show(Open::Ask(leave.clone())), "Leave this Space" }
        }
    }
}

/// Every role but Member, highest first.
fn listed(place: &Place) -> Vec<Role> {
    let mut roles: Vec<Role> = place.roles.iter().filter(|role| role.id != place.space.id).cloned().collect();
    roles.sort_by_key(|role| -role.position);
    roles
}

#[component]
fn Roles(space: Id) -> Element {
    let app = use_app();
    let place = use_memo(move || app.place(space));
    let mut open = use_signal(|| space);
    let Some(there) = place() else { return rsx! {} };
    let mine = there.standing().rank();
    let roles = listed(&there);
    let chosen = there.roles.iter().find(|role| role.id == open()).or_else(|| there.roles.iter().find(|role| role.id == space)).cloned();
    let make = move |_| async move {
        let role = Id::new();
        if app.settle(Action::RoleCreate { space, role, name: "New role".into(), color: String::new(), can: [].into() }).await {
            open.set(role);
        }
    };
    // Two neighbours change places. The server wants them all, lowest first.
    let swap = {
        let roles = roles.clone();
        move |first: usize| {
            let mut order: Vec<Id> = roles.iter().map(|role| role.id).collect();
            order.swap(first, first + 1);
            order.reverse();
            async move { app.settle(Action::RoleOrder { space, roles: order }).await; }
        }
    };
    rsx! {
        p { class: "quiet", "Someone can have several roles, and may do what any of them allows. Higher roles can act on lower ones." }
        ul { class: "roles",
            for (at, role) in roles.iter().cloned().enumerate() {
                li { key: "{role.id}", "data-on": if open() == role.id { "true" },
                    button { class: "pick", "aria-pressed": if open() == role.id { "true" } else { "false" }, onclick: move |_| open.set(role.id), span { class: "dot", style: if role.color.is_empty() { String::new() } else { format!("--name:{}", role.color) } } "{role.name}" }
                    if role.position < mine {
                        button { class: "plain", "aria-label": "Move {role.name} up", disabled: at == 0 || roles[at - 1].position >= mine, onclick: { let swap = swap.clone(); move |_| swap(at - 1) }, Icon { name: "up" } }
                        button { class: "plain", "aria-label": "Move {role.name} down", disabled: at + 1 == roles.len(), onclick: { let swap = swap.clone(); move |_| swap(at) }, Icon { name: "down" } }
                    }
                }
            }
            li { "data-on": if open() == space { "true" }, button { class: "pick", "aria-pressed": if open() == space { "true" } else { "false" }, onclick: move |_| open.set(space), span { class: "dot" } "Member (everyone)" } }
        }
        button { class: "link", onclick: make, Icon { name: "plus" } "New role" }
        if let Some(role) = chosen {
            for role in [role] {
                RoleForm { key: "{role.id}", space, role }
            }
        }
    }
}

#[component]
fn RoleForm(space: Id, role: Role) -> Element {
    let app = use_app();
    let place = use_memo(move || app.place(space));
    let name = use_signal(|| role.name.clone());
    let mut color = use_signal(|| role.color.clone());
    let Some(there) = place() else { return rsx! {} };
    let everyone = role.id == space;
    let below = everyone || role.position < there.standing().rank();
    let id = role.id;
    let same = *name.read() == role.name && *color.read() == role.color;
    let save = move |event: FormEvent| async move {
        event.prevent_default();
        app.settle(Action::RoleChange { space, role: id, name: Some(name().trim().into()), color: Some(color()), add: [].into(), remove: [].into() }).await;
    };
    let change = move |permission: Permission, on: bool| {
        let (add, remove): (Permissions, Permissions) = if on { ([permission].into(), [].into()) } else { ([].into(), [permission].into()) };
        spawn(async move { app.settle(Action::RoleChange { space, role: id, name: None, color: None, add, remove }).await; });
    };
    let delete = Ask { title: format!("Delete the role {}?", role.name), text: "Everyone who has it loses it, and what it allows in channels.".into(), yes: "Delete the role".into(), action: Action::RoleDelete { space, role: id } };
    rsx! {
        section { class: "role",
            if !everyone {
                form { onsubmit: save,
                    Field { label: "Name", value: name, most: 100 }
                    label { class: "field inline", span { "Colour" }
                        input { r#type: "color", disabled: !below, value: if color.read().is_empty() { "#b9c0c9".into() } else { color() }, onchange: move |event| color.set(event.value()) }
                        if !color.read().is_empty() {
                            button { class: "link", r#type: "button", onclick: move |_| color.set(String::new()), "No colour" }
                        }
                    }
                    button { class: "wide", disabled: !below || same || name.read().trim().is_empty(), "Save name and colour" }
                }
            }
            for (heading, all) in words::GROUPS {
                fieldset { key: "{heading}", class: "picks",
                    legend { "{heading}" }
                    for permission in all.iter().copied() {
                        Switch {
                            key: "{permission.name()}",
                            label: words::permission(permission).0,
                            hint: words::permission(permission).1,
                            on: role.can.has(permission),
                            // Nobody can give what they don't have.
                            disabled: !below || !may(&there, permission, None),
                            onchange: move |on| change(permission, on),
                        }
                    }
                }
            }
            if !everyone && below {
                button { class: "wide danger", onclick: move |_| app.show(Open::Ask(delete.clone())), "Delete this role" }
            }
        }
    }
}

/// Asks the server for something that isn't kept in the store. Again when `again` goes up.
fn use_answer(query: Query, again: Signal<u32>) -> Resource<Result<Answer, Code>> {
    let app = use_app();
    use_resource(move || {
        again.read();
        let query = query.clone();
        async move {
            match app.now() {
                Some(client) => client.get(query).await,
                None => Err(Code::HomeOffline),
            }
        }
    })
}

#[component]
fn Invites(space: Id) -> Element {
    let app = use_app();
    let called = app.called_in(space);
    let mut again = use_signal(|| 0_u32);
    let answer = use_answer(Query::Invites { space }, again);
    let (mut uses, mut hours) = (use_signal(|| 0_u32), use_signal(|| 168_u32));
    let all: Vec<Invite> = match answer() {
        Some(Ok(Answer::Invites { invites })) => invites,
        Some(Err(code)) => return rsx! { p { class: "wrong", {words::why(code)} } },
        _ => vec![],
    };
    let copy = move |invite: Id| {
        // For one on another server people of this one need its name, and that server finds itself in it too.
        let server = app.place(space).and_then(|place| place.space.server).map(|server| format!("@{server}")).unwrap_or_default();
        page::call("copy", &[json!(format!("{}/invite/{invite}{server}", host::origin()))]);
        app.say("The link is copied.");
    };
    let make = move |_| async move {
        let invite = Id::new();
        let some = |count: u32| (count > 0).then_some(count);
        if app.settle(Action::InviteCreate { space, invite, uses: some(uses()), hours: some(hours()) }).await {
            again += 1;
            copy(invite);
        }
    };
    let mut chosen = use_signal(Vec::<Account>::new);
    let ask = move |_| async move {
        let mut asked = Vec::new();
        for person in chosen() {
            if app.settle(Action::MemberInvite { space, invite: Id::new(), name: person.name.clone() }).await {
                asked.push(words::short(&person.name).to_owned());
                chosen.write().retain(|one| one.id != person.id);
            }
        }
        again += 1;
        if !asked.is_empty() {
            app.say(format!("{} can accept it under Notifications.", asked.join(", ")));
        }
    };
    let here: Vec<Id> = app.crowd(space).0.values().map(|member| member.account).collect();
    rsx! {
        crate::dms::People { chosen, except: here, word: "Invite" }
        button { class: "main", disabled: chosen.read().is_empty(), onclick: ask, Icon { name: "people" } "Invite them" }
        p { class: "quiet", "Or make a link for anyone who has it:" }
        div { class: "row",
            Pick { label: "Ends after", at: hours().to_string(), options: named([(1, "1 hour"), (24, "1 day"), (168, "1 week"), (0, "Never")]), onpick: move |to: String| hours.set(to.parse().unwrap_or(168)) }
            Pick { label: "Can be used", at: uses().to_string(), options: named([(0, "Any number of times"), (1, "Once"), (5, "5 times"), (25, "25 times")]), onpick: move |to: String| uses.set(to.parse().unwrap_or(0)) }
        }
        button { class: "main", onclick: make, Icon { name: "invite" } "Make a link and copy it" }
        ul { class: "things",
            for invite in all {
                li { key: "{invite.id}",
                    div {
                        if let Some(to) = &invite.to {
                            b { "For {called.name(to)}" }
                        } else {
                            b { "By {called.name(&invite.by)}" }
                        }
                        small {
                            if invite.to.is_some() { "By {called.name(&invite.by)}, not answered yet" } else
                            if let Some(uses) = invite.uses { "Used {invite.used} of {uses} times" } else { "Used {invite.used} times" }
                            if let Some(until) = invite.until { ", until {words::moment(until, now())}" }
                        }
                    }
                    if invite.to.is_none() {
                        button { class: "plain", title: "Copy the link", "aria-label": "Copy the link", onclick: move |_| copy(invite.id), Icon { name: "copy" } }
                    }
                    button { class: "plain danger", title: "Withdraw it", "aria-label": "Withdraw this invite", onclick: move |_| async move {
                        app.settle(Action::InviteDelete { space, invite: invite.id }).await;
                        again += 1;
                    }, Icon { name: "trash" } }
                }
            }
        }
    }
}

#[component]
fn Bans(space: Id) -> Element {
    let app = use_app();
    let called = app.called_in(space);
    let mut again = use_signal(|| 0_u32);
    let answer = use_answer(Query::Bans { space }, again);
    let all: Vec<Ban> = match answer() {
        Some(Ok(Answer::Bans { bans })) => bans,
        Some(Err(code)) => return rsx! { p { class: "wrong", {words::why(code)} } },
        _ => return rsx! { p { class: "quiet", "Loading…" } },
    };
    if all.is_empty() {
        return rsx! { p { class: "quiet", "Nobody is banned." } };
    }
    rsx! {
        ul { class: "things",
            for ban in all {
                li { key: "{ban.account}",
                    div { b { "{ban.name}" } small { "By {called.name(&ban.by)}, {when(ban.at)}" } if !ban.reason.is_empty() { small { "{ban.reason}" } } }
                    button { class: "link", onclick: move |_| async move {
                        app.settle(Action::MemberUnban { space, account: ban.account }).await;
                        again += 1;
                    }, "Lift the ban" }
                }
            }
        }
    }
}

#[component]
fn AuditLog(space: Id) -> Element {
    let app = use_app();
    let called = app.called_in(space);
    let mut lines = use_signal(Vec::<Audit>::new);
    let mut more = use_signal(|| true);
    let mut wrong = use_signal(|| None::<Code>);
    let load = move || async move {
        let before = lines.peek().last().map(|line| line.id);
        let Some(client) = app.now() else { return };
        match client.get(Query::Audit { space, before }).await {
            Ok(Answer::Audit { lines: next, more: there_are }) => {
                lines.write().extend(next);
                more.set(there_are);
            }
            Ok(_) => more.set(false),
            Err(code) => wrong.set(Some(code)),
        }
    };
    use_future(load);
    rsx! {
        ul { class: "things",
            for line in lines() {
                li { key: "{line.id}", div { p { b { title: "{line.by}", {called.name(&line.by).into_owned()} } " " {words::audit(&line)} } small { {when(line.at)} } } }
            }
        }
        if let Some(code) = wrong() {
            p { class: "wrong", {words::why(code)} }
        }
        if more() && !lines.read().is_empty() {
            button { class: "wide", onclick: move |_| load(), "Older" }
        }
    }
}

#[component]
pub fn ChannelSettings(space: Id, channel: Id) -> Element {
    let app = use_app();
    let place = use_memo(move || app.place(space));
    let all = use_memo(move || app.channels(space).into_iter().map(|badge| badge.channel).collect::<Vec<_>>());
    let at = use_signal(|| "Overview");
    let there = all.read().iter().find(|there| there.id == channel).cloned();
    let (Some(place), Some(there)) = (place(), there) else {
        return rsx! { Dialog { title: "Gone", onclose: move |()| app.close(), p { class: "body", "This channel isn't there any more, or you can't see it." } } };
    };
    let mut tabs = vec!["Overview"];
    if may(&place, Permission::RoleManage, None) {
        tabs.push("Who may do what");
    }
    if there.kind != Kind::Category && may(&place, Permission::ChannelManage, Some(&there)) {
        tabs.push("Webhooks");
    }
    rsx! {
        Dialog { title: there.name.clone(), wide: true, onclose: move |()| app.close(),
            div { class: "settings",
                if tabs.len() > 1 {
                    Tabs { names: tabs, at }
                }
                div { class: "body",
                    if at() == "Overview" {
                        ChannelForm { space, channel: there, all: all() }
                    } else if at() == "Webhooks" {
                        Webhooks { space: place.space.clone(), channel: there }
                    } else {
                        ChannelRoles { place, channel: there }
                    }
                }
            }
        }
    }
}

#[component]
fn ChannelForm(space: Id, channel: Channel, all: Vec<Channel>) -> Element {
    let app = use_app();
    let id = channel.id;
    let (name, topic) = (use_signal(|| channel.name.clone()), use_signal(|| channel.topic.clone()));
    let mut slowmode = use_signal(|| channel.slowmode);
    use_context_provider(|| Arriving(Signal::new(BTreeSet::new())));
    let picture = move |icon: String| async move {
        let action = Action::ChannelChange { space, channel: id, name: None, topic: None, slowmode: None, nsfw: None, no_players: None, icon: Some(icon) };
        if app.settle(action).await {
            app.say("Saved.");
        }
    };
    let (mut nsfw, mut still) = (use_signal(|| channel.nsfw), use_signal(|| channel.no_players));
    let same = name.read().trim() == channel.name && topic.read().trim() == channel.topic && slowmode() == channel.slowmode && nsfw() == channel.nsfw && still() == channel.no_players;
    let save = move |event: FormEvent| async move {
        event.prevent_default();
        let action = Action::ChannelChange { space, channel: id, name: Some(name().trim().into()), topic: Some(topic().trim().into()), slowmode: Some(slowmode()), nsfw: Some(nsfw()), no_players: Some(still()), icon: None };
        if app.settle(action).await {
            app.say("Saved.");
        }
    };
    let mut seconds = vec![0, 5, 10, 30, 60, 300, 900, 3600, 21_600];
    // One that was set some other way is shown as it is.
    if !seconds.contains(&channel.slowmode) {
        seconds.push(channel.slowmode);
    }
    let slow: Vec<_> = seconds.into_iter().map(|count| (count.to_string(), if count == 0 { "Off".into() } else { format!("One message every {}", words::length(i64::from(count) * 1000)) })).collect();
    let category = channel.kind == Kind::Category;
    // Those next to it, in the order they are shown.
    let near: Vec<Id> = all.iter().filter(|there| there.parent == channel.parent && (there.kind == Kind::Category) == category).map(|there| there.id).collect();
    let here = near.iter().position(|there| *there == id).unwrap_or(0);
    let parent = channel.parent;
    let move_to = move |parent: Option<Id>, after: Option<Id>| async move { app.settle(Action::ChannelMove { space, channel: id, parent, after }).await; };
    let (up, down) = (here.checked_sub(2).map(|at| near[at]), near.get(here + 1).copied());
    let (is_first, is_last) = (here == 0, here + 1 >= near.len());
    let last_in = {
        let all = all.clone();
        move |parent: Option<Id>| all.iter().rfind(|there| there.parent == parent && there.kind != Kind::Category && there.id != id).map(|there| there.id)
    };
    let categories: Vec<Channel> = all.iter().filter(|there| there.kind == Kind::Category).cloned().collect();
    let delete = Ask {
        title: format!("Delete {}?", channel.name),
        text: if category { "The channels under it stay.".into() } else { "Every message in it is gone for everyone, and can't be brought back.".into() },
        yes: if category { "Delete the category".into() } else { "Delete the channel".into() },
        action: Action::ChannelDelete { space, channel: id },
    };
    rsx! {
        if !category {
            div { class: "row emblem",
                if let Some(icon) = &channel.icon {
                    ChannelPicture { icon: icon.clone() }
                }
                Choose { id: "channel-picture", label: "Choose a picture", crop: (1.0, 512), onpicked: move |got: Got| picture(got.file.media) }
                if channel.icon.is_some() {
                    button { class: "link", r#type: "button", onclick: move |_| picture(String::new()), "Remove it" }
                }
            }
        }
        form { onsubmit: save,
            Field { label: "Name", value: name, most: 100 }
            if !category {
                Field { label: "Topic", value: topic, most: 500 }
                Pick { label: "Slowmode", at: slowmode().to_string(), options: slow, onpick: move |to: String| slowmode.set(to.parse().unwrap_or(0)) }
                Switch { label: "NSFW", hint: "Tagged in the list, and people are asked before they first open it.", on: nsfw(), onchange: move |on| nsfw.set(on) }
                Switch { label: "No players", hint: "Links show their picture and title here, without anything to play.", on: still(), onchange: move |on| still.set(on) }
            }
            button { class: "main", disabled: same || name.read().trim().is_empty(), "Save" }
        }
        hr {}
        div { class: "row",
            button { class: "wide", disabled: is_first, onclick: move |_| move_to(parent, up), Icon { name: "up" } "Move up" }
            button { class: "wide", disabled: is_last, onclick: move |_| move_to(parent, down), Icon { name: "down" } "Move down" }
        }
        if !category && !categories.is_empty() {
            Under { categories, parent, onpick: move |parent| { spawn(move_to(parent, last_in(parent))); } }
        }
        hr {}
        button { class: "wide danger", onclick: move |_| app.show(Open::Ask(delete.clone())), if category { "Delete this category" } else { "Delete this channel" } }
    }
}

/// What each role may do here, whatever the role says elsewhere.
#[component]
fn ChannelRoles(place: Place, channel: Channel) -> Element {
    let app = use_app();
    let (space, id) = (place.space.id, channel.id);
    let mut open = use_signal(|| space);
    let mut roles = listed(&place);
    roles.extend(place.roles.iter().find(|role| role.id == space).cloned());
    let Some(role) = roles.iter().find(|role| role.id == open()).or(roles.last()).cloned() else { return rsx! {} };
    let rule = channel.rules.iter().find(|rule| rule.role == role.id);
    let below = role.id == space || role.position < place.standing().rank();
    let change = move |permission: Permission, to: String| {
        let (mut allow, mut deny, mut clear) = (Permissions::default(), Permissions::default(), Permissions::default());
        match &*to {
            "allow" => allow = [permission].into(),
            "deny" => deny = [permission].into(),
            _ => clear = [permission].into(),
        }
        async move { app.settle(Action::ChannelRole { space, channel: id, role: open(), allow, deny, clear }).await; }
    };
    rsx! {
        p { class: "quiet", "This goes before what the role says for the whole Space. To make a channel private, block “See channels” for everyone and allow it for the roles that may come in." }
        Pick { label: "Role", at: role.id.to_string(), options: roles.iter().map(|there| (there.id.to_string(), if there.id == space { "Member (everyone)".into() } else { there.name.clone() })).collect::<Vec<_>>(), onpick: move |to: String| open.set(to.parse().unwrap_or(space)) }
        for permission in Permission::ALL.iter().copied().filter(|permission| permission.per_channel()) {
            Pick {
                key: "{role.id}{permission.name()}",
                label: words::permission(permission).0,
                inline: true,
                disabled: !below || !may(&place, permission, Some(&channel)),
                at: match rule {
                    Some(rule) if rule.allow.has(permission) => "allow",
                    Some(rule) if rule.deny.has(permission) => "deny",
                    _ => "",
                },
                options: vec![
                    (String::new(), if role.can.has(permission) { "As the role: yes".into() } else { "As the role: no".into() }),
                    ("allow".into(), "Allow here".into()),
                    ("deny".into(), "Block here".into()),
                ],
                onpick: move |to| { spawn(change(permission, to)); },
            }
        }
    }
}
