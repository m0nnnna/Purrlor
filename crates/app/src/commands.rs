//! What begins with `/` in the box of a channel: something to do, or a way to write it.
use dioxus::prelude::*;
use purrlor_core::protocol::{Action, Answer, Code, Id, MAX_BUG, MAX_DISPLAY, Permission, Query};

use crate::{dms, everyone, host, state::{App, Ask, Open, may}, words};

pub struct Command {
    pub name: &'static str,
    /// What goes behind it.
    pub takes: &'static str,
    pub about: &'static str,
    /// Only in a Space's channel, and only for those who may.
    needs: Option<Permission>,
    space: bool,
}

const fn any(name: &'static str, takes: &'static str, about: &'static str) -> Command {
    Command { name, takes, about, needs: None, space: false }
}

const fn there(name: &'static str, takes: &'static str, about: &'static str, needs: Option<Permission>) -> Command {
    Command { name, takes, about, needs, space: true }
}

const ALL: [Command; 11] = [
    any("me", "what you do", "Say what you do, behind your name"),
    any("shrug", "text", "Adds ¯\\_(ツ)_/¯"),
    any("spoiler", "text", "Hidden until someone wants to see it"),
    any("nick", "name", "Change what you are called here"),
    any("bug", "project what is wrong", "Tell the admins of a bug. Nobody else sees it"),
    there("topic", "text", "Change this channel's topic", Some(Permission::ChannelManage)),
    there("invite", "@name", "Invite someone to this Space, in a DM", Some(Permission::InviteCreate)),
    there("kick", "@name reason", "Remove someone from this Space", Some(Permission::MemberKick)),
    there("ban", "@name reason", "Remove someone, and keep them out", Some(Permission::MemberBan)),
    there("unban", "@name", "Let someone come back", Some(Permission::MemberBan)),
    there("leave", "", "Leave this Space", None),
];

/// Where a command is written.
#[derive(Clone, Copy)]
pub struct Place {
    pub app: App,
    pub space: Id,
    pub channel: Id,
    pub dm: bool,
}

/// Those this person can use here whose name begins with what is written after the `/`, which is all there is yet.
pub fn matching(at: Place, text: &str) -> Vec<&'static Command> {
    let Some(begun) = text.strip_prefix('/').filter(|begun| begun.bytes().all(|byte| byte.is_ascii_lowercase())) else { return vec![] };
    ALL.iter().filter(|command| command.name.starts_with(begun) && usable(at, command)).collect()
}

fn usable(at: Place, command: &Command) -> bool {
    // Of another server it isn't known, and that one says.
    if command.name == "bug" && !away(at) {
        let all = at.app.everyone.read();
        return all.unknown() || !all.projects.is_empty();
    }
    if command.space && at.dm {
        return false;
    }
    command.needs.is_none_or(|needs| {
        let channel = at.app.channels(at.space).into_iter().find(|badge| badge.channel.id == at.channel).map(|badge| badge.channel);
        at.app.place(at.space).is_some_and(|place| may(&place, needs, channel.as_ref().filter(|_| needs.per_channel())))
    })
}

/// In a Space of another server, whose admins hear of it.
fn away(at: Place) -> bool {
    !at.dm && at.app.place(at.space).is_some_and(|place| place.space.server.is_some())
}

/// What becomes of what was written.
#[derive(Debug, PartialEq)]
pub enum Meant {
    /// It is said, maybe in other words.
    Say(String),
    Do(&'static str, String),
    /// It can't be done, and stays in the box.
    Wrong(String),
}

/// What is written means a command, or with `//` a message that begins with `/`.
pub fn meant(text: &str, can: impl Fn(&Command) -> bool) -> Meant {
    // As it was in the Purrlor before.
    if let Some(rest) = text.strip_prefix("!bug").filter(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace)) {
        return Meant::Do("bug", rest.trim().into());
    }
    let Some(rest) = text.strip_prefix('/') else { return Meant::Say(text.into()) };
    if rest.starts_with('/') {
        return Meant::Say(rest.into());
    }
    let (name, rest) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    let (name, rest) = (name.to_lowercase(), rest.trim());
    let Some(command) = ALL.iter().find(|command| command.name == name) else {
        return Meant::Wrong(format!("There is no /{name}. To write it like that, begin with //."));
    };
    if !can(command) {
        return Meant::Wrong(format!("You can't use /{name} here."));
    }
    // Underlines of this kind aren't taken for a mark.
    const SHRUG: &str = "¯\\＿(ツ)＿/¯";
    match command.name {
        "shrug" if rest.is_empty() => Meant::Say(SHRUG.into()),
        "shrug" => Meant::Say(format!("{rest} {SHRUG}")),
        "topic" | "leave" | "bug" => Meant::Do(command.name, rest.into()),
        _ if rest.is_empty() => Meant::Wrong(format!("Write it as /{} {}.", command.name, command.takes)),
        "me" => Meant::Say(format!("/me {rest}")),
        "spoiler" if rest.contains(['|', '\n']) => Meant::Wrong("A spoiler can't have | or a new line in it.".into()),
        "spoiler" => Meant::Say(format!("||{rest}||")),
        name => Meant::Do(name, rest.into()),
    }
}

pub fn read(at: Place, text: &str) -> Meant {
    meant(text, |command| usable(at, command))
}

/// Does what was asked for and says how it went.
pub fn run(at: Place, name: &'static str, rest: String) {
    let Place { app, space, channel, .. } = at;
    // It goes on when they look at something else.
    dioxus::core::spawn_forever(async move {
        let (who, reason) = rest.split_once(char::is_whitespace).map_or((&rest[..], ""), |(who, reason)| (who, reason.trim()));
        let who = who.trim_start_matches('@');
        match name {
            "nick" if rest.chars().count() > MAX_DISPLAY => app.say_bad(format!("A name has at most {MAX_DISPLAY} characters.")),
            // A Space shows its own name for everyone, and a DM the one of their profile.
            "nick" if !at.dm => {
                let Some(me) = app.account().map(|me| me.id) else { return };
                if app.settle(Action::MemberNick { space, account: me, nick: rest.clone() }).await {
                    app.say(format!("You are called {rest} here now."));
                }
            }
            "nick" => if app.settle(Action::ProfileChange { display: Some(rest.clone()), bio: None, color: None, avatar: None, banner: None, page: None, style: None, plain: false }).await {
                app.say(format!("You are called {rest} now."));
            },
            "topic" => if app.settle(Action::ChannelChange { space, channel, name: None, topic: Some(rest.clone()), slowmode: None, nsfw: None, no_players: None, icon: None }).await {
                app.say(if rest.is_empty() { "The topic is gone." } else { "The topic is changed." });
            },
            "bug" => {
                if app.everyone.peek().unknown() {
                    everyone::refresh(app).await;
                }
                let (project, what) = match if away(at) { everyone::bug_away(&rest) } else { everyone::bug(&rest, &app.everyone.peek().projects) } {
                    Ok((project, what)) => (project, what.to_owned()),
                    Err(why) => return app.say_bad(why),
                };
                let Some(client) = app.now() else { return };
                let report = Action::BugReport { report: Id::new(), space: (!at.dm).then_some(space), project: project.clone(), text: what, app: everyone::this_app(app) };
                match client.settle_saying(report).await {
                    Ok(()) => app.say(format!("Bug report sent to the admins, filed under {project}.")),
                    Err((Code::NotFound, _)) => app.say_bad(format!("Nobody takes reports about {project} there.")),
                    Err((Code::TooLarge, _)) => app.say_bad(format!("A bug report has at most {MAX_BUG} characters.")),
                    Err((code, _)) => app.say_bad(words::why(code)),
                }
            }
            "leave" => {
                let called = app.place(space).map(|place| place.space.name).unwrap_or_default();
                app.show(Open::Ask(Ask { title: format!("Leave {called}?"), text: "You need an invite to come back, unless anyone may join.".into(), yes: "Leave".into(), action: Action::SpaceLeave { space } }));
            }
            "invite" => invite(at, who).await,
            "unban" => {
                let Some(client) = app.now() else { return };
                let found = match client.get(Query::Bans { space }).await {
                    Ok(Answer::Bans { bans }) => bans.into_iter().find(|ban| ban.name[1..] == *who || words::short(&ban.name) == who),
                    Ok(_) => None,
                    Err(code) => return app.say_bad(words::why(code)),
                };
                let Some(ban) = found else { return app.say_bad(format!("{who} isn't banned here.")) };
                if app.settle(Action::MemberUnban { space, account: ban.account }).await {
                    app.say(format!("{who} can come back."));
                }
            }
            _ => {
                let found = app.crowd(space).0.values().find(|member| member.name[1..] == *who || words::short(&member.name) == who).map(|member| member.account);
                let Some(account) = found else { return app.say_bad(format!("Nobody here is called {who}.")) };
                let (action, done) = match name {
                    "kick" => (Action::MemberKick { space, account, reason: reason.into() }, "removed"),
                    _ => (Action::MemberBan { space, account, reason: reason.into() }, "banned"),
                };
                if app.settle(action).await {
                    app.say(format!("{who} is {done}."));
                }
            }
        }
    });
}

/// A link of their own for someone, sent to them in a DM.
async fn invite(at: Place, who: &str) {
    let Place { app, space, .. } = at;
    let Some(place) = app.place(space) else { return };
    let Some(person) = dms::look_up(app, who).await else { return };
    if app.crowd(space).0.values().any(|member| member.account == person.id) {
        return app.say(format!("{who} is in {} already.", place.space.name));
    }
    let invite = Id::new();
    // First the DM, so that no link is left over when there can't be one.
    if !dms::write_to(app, vec![person.id]).await || !app.settle(Action::InviteCreate { space, invite, uses: Some(1), hours: Some(168) }).await {
        return;
    }
    let pair = app.look(|store| store.dms()).into_iter().find(|(dm, _)| dm.dm.as_ref().is_some_and(|dm| dm.pair && dm.people.iter().any(|one| one.id == person.id)));
    if let Some((dm, badge)) = pair {
        let server = place.space.server.map(|server| format!("@{server}")).unwrap_or_default();
        let text = format!("Come to {}: {}/invite/{invite}{server}", place.space.name, host::origin());
        app.act(Action::MessageSend { space: dm.id, channel: badge.channel.id, message: Id::new(), text, reply: None, thread: None, poll: None, files: vec![], secret: None, nsfw: false });
    }
}

/// The commands to choose from while one is begun.
#[component]
pub fn Offers(field: String, begun: usize, found: Vec<usize>) -> Element {
    rsx! {
        div { class: "suggestions commands", role: "listbox", "aria-label": "Commands",
            for command in found.into_iter().filter_map(|at| ALL.get(at)) {
                button { key: "{command.name}", r#type: "button", role: "option", onclick: { let field = field.clone(); move |_| complete(&field, begun, command.name) },
                    b { "/{command.name}" } if !command.takes.is_empty() { i { "{command.takes}" } } small { "{command.about}" }
                }
            }
        }
    }
}

/// Where each of them is in the list, for [`Offers`].
pub fn places(found: &[&'static Command]) -> Vec<usize> {
    found.iter().filter_map(|one| ALL.iter().position(|command| command.name == one.name)).collect()
}

pub fn complete(field: &str, begun: usize, name: &str) {
    crate::page::call("insert", &[serde_json::json!(field), serde_json::json!(format!("/{name} ")), serde_json::json!(begun)]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_written_means_something() {
        let all = |text: &str| meant(text, |_| true);
        let say = |text: &str| Meant::Say(text.into());
        assert_eq!(all("hello /me"), say("hello /me"));
        assert_eq!(all("//etc/hosts"), say("/etc/hosts"));
        assert_eq!(all("/me waves"), say("/me waves"));
        assert_eq!(all("/ME  waves"), say("/me waves"));
        assert_eq!(all("!bug purrlor it broke"), Meant::Do("bug", "purrlor it broke".into()));
        assert_eq!((all("!bugs"), all("a !bug in it")), (say("!bugs"), say("a !bug in it")));
        assert_eq!(all("/shrug"), say("¯\\＿(ツ)＿/¯"));
        assert_eq!(all("/shrug who knows"), say("who knows ¯\\＿(ツ)＿/¯"));
        assert_eq!(all("/spoiler the cat did it"), say("||the cat did it||"));
        assert_eq!(all("/kick @luna too loud"), Meant::Do("kick", "@luna too loud".into()));
        assert_eq!(all("/topic"), Meant::Do("topic", String::new()), "which takes it away");
        for wrong in ["/me", "/meow", "/", "/spoiler a|b", "/ban"] {
            assert!(matches!(all(wrong), Meant::Wrong(_)), "{wrong}");
        }
        assert!(matches!(meant("/kick @luna", |_| false), Meant::Wrong(_)));
    }
}
