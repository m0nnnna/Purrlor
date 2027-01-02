//! Who can do what, and that nobody hears of what they can't see.
#![allow(clippy::unwrap_used)]
mod common;

use std::collections::BTreeSet;

use common::{Live, Server, channel_create, server};
use purrlor_protocol::*;
use sqlx::PgPool;

struct Cat {
    id: Id,
    token: String,
    live: Live,
}

impl Cat {
    async fn new(server: &Server, name: &str, spaces: usize) -> Self {
        let token = server.sign_up(name).await;
        let (live, frames) = server.hello(&token, &[], spaces).await;
        let FromServer::Snapshot { state: Snapshot::Account { account, .. }, .. } = &frames[0] else { panic!("{frames:?}") };
        Self { id: account.id, token, live }
    }

    async fn ok(&mut self, action: Action) -> i64 {
        let what = format!("{action:?}");
        self.live.act(action).await.unwrap_or_else(|code| panic!("{what}: {code:?}"))
    }

    async fn no(&mut self, action: Action, code: Code) {
        let what = format!("{action:?}");
        assert_eq!(self.live.act(action).await, Err(code), "{what}");
    }

    /// Their view of the Space, as if they had just arrived.
    async fn fresh(&self, server: &Server) -> (Vec<Role>, Member, Vec<Channel>) {
        let (_live, mut frames) = server.hello(&self.token, &[], 1).await;
        let Some(FromServer::Snapshot { state: Snapshot::Space { roles, me, channels, .. }, .. }) = frames.pop() else { panic!() };
        (roles, me, channels)
    }

    async fn sees(&self, server: &Server) -> BTreeSet<String> {
        self.fresh(server).await.2.into_iter().map(|channel| channel.name).collect()
    }
}

/// Mochi's Space with a channel; Luna, who is a moderator; and Tofu, who isn't.
struct Den {
    server: Server,
    space: Id,
    channel: Id,
    moderator: Id,
    mochi: Cat,
    luna: Cat,
    tofu: Cat,
}

const MOD: [Permission; 8] = [
    Permission::MessageDelete, Permission::MemberKick, Permission::MemberBan, Permission::MemberTimeout, Permission::RoleManage, Permission::ChannelManage, Permission::AuditRead, Permission::SlowmodeExempt,
];

impl Den {
    async fn new(db: PgPool) -> Self {
        let server = server(db).await;
        let mut mochi = Cat::new(&server, "mochi", 0).await;
        let (space, channel) = mochi.live.space().await;
        let (mut luna, mut tofu) = (Cat::new(&server, "luna", 0).await, Cat::new(&server, "tofu", 0).await);
        for cat in [&mut luna, &mut tofu] {
            cat.ok(Action::SpaceJoin { space, invite: None, server: None }).await;
        }
        let moderator = Id::new();
        mochi.ok(Action::RoleCreate { space, role: moderator, name: "Mod".into(), color: "#7fb2ff".into(), can: MOD.into() }).await;
        mochi.ok(Action::MemberRole { space, account: luna.id, role: moderator, has: true }).await;
        Self { server, space, channel, moderator, mochi, luna, tofu }
    }

    fn say(&self) -> Action {
        Action::MessageSend { space: self.space, channel: self.channel, message: Id::new(), text: "hi".into(), reply: None, thread: None, poll: None, files: vec![], secret: None, nsfw: false }
    }

    fn rule(&self, role: Id, allow: &[Permission], deny: &[Permission]) -> Action {
        let set = |all: &[Permission]| all.iter().copied().collect();
        Action::ChannelRole { space: self.space, channel: self.channel, role, allow: set(allow), deny: set(deny), clear: Permissions::default() }
    }
}

#[sqlx::test]
async fn members_cannot_run_things(db: PgPool) {
    let mut den = Den::new(db).await;
    let (space, channel, role, account) = (den.space, den.channel, den.moderator, den.luna.id);
    let none = Permissions::default;
    let (message, _) = den.mochi.live.say(space, channel, "mine").await;
    for action in [
        Action::SpaceChange { space, name: Some("Dogs".into()), description: None, public: None, icon: None },
        Action::SpaceGive { space, account: den.tofu.id },
        Action::SpaceDelete { space },
        channel_create(space, Id::new(), "dogs"),
        Action::ChannelChange { space, channel, name: Some("dogs".into()), topic: None, slowmode: None, nsfw: None, no_players: None, icon: None },
        Action::ChannelMove { space, channel, parent: None, after: None },
        den.rule(space, &[], &[Permission::MessageSend]),
        Action::ChannelDelete { space, channel },
        Action::RoleCreate { space, role: Id::new(), name: "Dog".into(), color: String::new(), can: none() },
        Action::RoleChange { space, role, name: Some("Dog".into()), color: None, add: none(), remove: none() },
        Action::RoleOrder { space, roles: vec![role] },
        Action::RoleDelete { space, role },
        Action::MemberRole { space, account: den.tofu.id, role, has: true },
        Action::MemberTimeout { space, account, minutes: 5, reason: String::new() },
        Action::MemberKick { space, account, reason: String::new() },
        Action::MemberBan { space, account, reason: String::new() },
        Action::MemberUnban { space, account },
        Action::MessageDelete { space, channel, message },
    ] {
        den.tofu.no(action, Code::Forbidden).await;
    }
    for query in [Query::Bans { space }, Query::Audit { space, before: None }] {
        assert_eq!(den.tofu.live.get(query).await, Err(Code::Forbidden));
    }

    // To someone who isn't in it there is no such Space.
    den.tofu.ok(Action::SpaceLeave { space }).await;
    for action in [den.say(), channel_create(space, Id::new(), "dogs"), Action::MemberKick { space, account, reason: String::new() }] {
        den.tofu.no(action, Code::NotFound).await;
    }
    for query in [Query::Members { space, after: None }, Query::Invites { space }, Query::Bans { space }, Query::Audit { space, before: None }] {
        assert_eq!(den.tofu.live.get(query).await, Err(Code::NotFound));
    }
}

#[sqlx::test]
async fn a_moderator_cannot_climb(db: PgPool) {
    let mut den = Den::new(db).await;
    let (space, moderator) = (den.space, den.moderator);
    let none = Permissions::default;
    let (helper, boss) = (Id::new(), Id::new());
    den.mochi.ok(Action::RoleCreate { space, role: boss, name: "Boss".into(), color: String::new(), can: [Permission::Admin].into() }).await;
    den.mochi.ok(Action::RoleOrder { space, roles: vec![moderator, boss] }).await;

    // New roles go in below her, with nothing she can't do herself.
    let create = |role, can: Permissions| Action::RoleCreate { space, role, name: "Helper".into(), color: String::new(), can };
    den.luna.no(create(helper, [Permission::Admin].into()), Code::Forbidden).await;
    den.luna.no(create(helper, [Permission::SpaceManage].into()), Code::Forbidden).await;
    den.luna.ok(create(helper, [Permission::MessageDelete].into())).await;
    let (roles, ..) = den.luna.fresh(&den.server).await;
    assert_eq!(roles.iter().map(|role| role.id).collect::<Vec<_>>(), [space, helper, moderator, boss]);

    let change = |role, add: Permissions| Action::RoleChange { space, role, name: None, color: None, add, remove: none() };
    den.luna.no(change(helper, [Permission::Admin].into()), Code::Forbidden).await;
    den.luna.no(change(moderator, [Permission::MemberKick].into()), Code::Forbidden).await;
    den.luna.no(change(boss, none()), Code::Forbidden).await;
    den.luna.no(Action::RoleDelete { space, role: moderator }, Code::Forbidden).await;
    den.luna.no(Action::RoleDelete { space, role: space }, Code::BadRequest).await;
    for order in [vec![helper, boss, moderator], vec![moderator, helper, boss], vec![boss, moderator, helper]] {
        den.luna.no(Action::RoleOrder { space, roles: order }, Code::Forbidden).await;
    }
    den.luna.no(Action::RoleOrder { space, roles: vec![helper, moderator] }, Code::Conflict).await;
    den.luna.no(Action::RoleOrder { space, roles: vec![helper, helper, moderator, boss] }, Code::Conflict).await;

    let give = |account, role, has| Action::MemberRole { space, account, role, has };
    den.luna.no(give(den.luna.id, boss, true), Code::Forbidden).await;
    den.luna.no(give(den.tofu.id, moderator, true), Code::Forbidden).await;
    den.luna.no(give(den.mochi.id, helper, true), Code::Forbidden).await;
    den.luna.no(give(den.tofu.id, space, true), Code::BadRequest).await;
    den.luna.ok(give(den.tofu.id, helper, true)).await;

    // A role below hers that can do more than she can isn't hers to give or to change.
    den.mochi.ok(change(helper, [Permission::SpaceManage].into())).await;
    den.luna.no(give(den.luna.id, helper, true), Code::Forbidden).await;
    let strip = Action::RoleChange { space, role: helper, name: None, color: None, add: none(), remove: [Permission::SpaceManage].into() };
    den.luna.no(strip, Code::Forbidden).await;

    // Nor can a channel's rules give what she lacks.
    den.luna.no(den.rule(space, &[Permission::MessagePin], &[]), Code::Forbidden).await;
    den.luna.no(den.rule(moderator, &[Permission::MessageSend], &[]), Code::Forbidden).await;
    den.luna.no(den.rule(space, &[Permission::MemberBan], &[]), Code::BadRequest).await;
    den.luna.no(den.rule(space, &[Permission::MessageSend], &[Permission::MessageSend]), Code::BadRequest).await;

    // Nobody above or beside her can be put out, and nobody at all can put out the owner.
    den.mochi.ok(give(den.tofu.id, moderator, true)).await;
    for account in [den.mochi.id, den.tofu.id, den.luna.id] {
        den.luna.no(Action::MemberKick { space, account, reason: String::new() }, Code::Forbidden).await;
        den.luna.no(Action::MemberBan { space, account, reason: String::new() }, Code::Forbidden).await;
        den.luna.no(Action::MemberTimeout { space, account, minutes: 1, reason: String::new() }, Code::Forbidden).await;
    }
    den.mochi.ok(give(den.tofu.id, boss, true)).await;
    den.tofu.no(Action::MemberKick { space, account: den.mochi.id, reason: String::new() }, Code::Forbidden).await;
    den.tofu.no(Action::SpaceDelete { space }, Code::Forbidden).await;
    den.tofu.no(Action::SpaceGive { space, account: den.tofu.id }, Code::Forbidden).await;
    den.tofu.ok(Action::MemberKick { space, account: den.luna.id, reason: String::new() }).await;
}

#[sqlx::test]
async fn a_hidden_channel_leaves_no_trace(db: PgPool) {
    let mut den = Den::new(db).await;
    let (space, open) = (den.space, den.channel);
    let secret = Id::new();
    let hide = |role, allow: &[Permission], deny: &[Permission]| Rule { role, allow: allow.iter().copied().collect(), deny: deny.iter().copied().collect() };
    let rules = vec![hide(space, &[], &[Permission::ChannelSee]), hide(den.moderator, &[Permission::ChannelSee], &[])];
    let (mut tofu, _) = den.server.hello(&den.tofu.token, &[], 1).await;
    let (mut luna, _) = den.server.hello(&den.luna.token, &[], 1).await;
    den.mochi.ok(Action::ChannelCreate { space, channel: secret, name: "plans".into(), kind: Kind::Text, parent: None, rules }).await;
    let (message, n) = den.mochi.live.say(space, secret, "a surprise").await;

    // Luna hears of it, Tofu only that something happened.
    let mut heard = Vec::new();
    while heard.last() != Some(&n) {
        let (_, _, to, events, counts) = tofu.batch().await;
        assert!(events.is_empty() && counts.is_empty(), "{events:?} {counts:?}");
        heard.push(to);
    }
    let (.., events, _) = luna.batch().await;
    assert!(matches!(events[0].change(), Some(Change::ChannelChanged(Channel { name, .. })) if name == "plans"));

    // Asking doesn't help.
    let refused = |frame| matches!(frame, FromServer::Error { failure, .. } if failure.code == Code::NotFound);
    assert!(refused(tofu.ask(|id| FromApp::Open { id, space, channel: secret, have: 0 }).await));
    assert!(refused(tofu.ask(|id| FromApp::History { id, space, channel: secret, before: 1000, after: None, around: None }).await));
    let said = |channel, message, reply| Action::MessageSend { space, channel, message, text: "hm".into(), reply, thread: None, poll: None, files: vec![], secret: None, nsfw: false };
    for action in [
        said(secret, Id::new(), None),
        Action::MessageEdit { space, channel: secret, message, text: "hm".into(), secret: None },
        Action::MessageDelete { space, channel: secret, message },
        Action::MessageDelete { space, channel: open, message },
        Action::Read { space, channel: secret, n },
        Action::ChannelMove { space, channel: secret, parent: None, after: None },
    ] {
        den.tofu.no(action, Code::NotFound).await;
    }
    den.tofu.no(said(open, Id::new(), Some(message)), Code::BadRequest).await;
    assert_eq!(den.tofu.sees(&den.server).await, ["general".to_owned()].into());
    assert_eq!(den.luna.sees(&den.server).await, ["general".to_owned(), "plans".to_owned()].into());

    // Luna can't shut herself out of it.
    let out = |channel, role| Action::ChannelRole { space, channel, role, allow: Permissions::default(), deny: Permissions::default(), clear: [Permission::ChannelSee].into() };
    den.luna.no(out(secret, den.moderator), Code::Forbidden).await;
    den.luna.no(den.rule(space, &[], &[Permission::ChannelSee]), Code::Forbidden).await;
    assert_eq!(den.luna.sees(&den.server).await.len(), 2);

    // She opens it, and is then shut out while connected, and it is renamed after that.
    luna.open(space, secret, 0).await;
    den.mochi.ok(Action::MemberRole { space, account: den.luna.id, role: den.moderator, has: false }).await;
    den.mochi.ok(Action::ChannelChange { space, channel: secret, name: Some("party".into()), topic: None, slowmode: None, nsfw: None, no_players: None, icon: None }).await;
    let (_, last) = den.mochi.live.say(space, secret, "without luna").await;
    let (mut at, mut kinds) = (0, Vec::new());
    while at < last {
        let (_, _, to, events, _) = luna.batch().await;
        at = to;
        kinds.extend(events.into_iter().map(|event| event.kind));
    }
    assert_eq!(kinds.iter().filter(|kind| *kind != "member.changed").collect::<Vec<_>>(), ["channel.deleted"]);
    assert!(refused(luna.ask(|id| FromApp::Open { id, space, channel: secret, have: 0 }).await));

    // Let in again, she gets it as it is now, with its messages counted.
    den.mochi.ok(Action::MemberRole { space, account: den.luna.id, role: den.moderator, has: true }).await;
    let (.., events, counts) = luna.batch().await;
    assert!(events.iter().any(|event| matches!(event.change(), Some(Change::ChannelChanged(Channel { name, .. })) if name == "party")));
    assert_eq!(counts[&secret].unread, 2);

    // Coming back from before any of this, both get only what is theirs to see now.
    for (cat, channels) in [(&den.tofu, 1), (&den.luna, 2)] {
        let (_live, frames) = den.server.hello(&cat.token, &[(LogId::Space(space), Position { epoch: 1, n: n - 2 })], 1).await;
        assert!(matches!(&frames[1], FromServer::Snapshot { state: Snapshot::Space { channels: all, counts, .. }, .. } if all.len() == channels && counts.len() == channels), "{frames:?}");
    }
}

#[sqlx::test]
async fn timeouts_slowmode_and_announcements_hold(db: PgPool) {
    let mut den = Den::new(db).await;
    let (space, channel, tofu) = (den.space, den.channel, den.tofu.id);
    den.luna.ok(Action::MemberTimeout { space, account: tofu, minutes: 10, reason: "hissing".into() }).await;
    den.tofu.no(den.say(), Code::Forbidden).await;
    den.tofu.ok(Action::Read { space, channel, n: 1 }).await;
    den.tofu.no(Action::InviteCreate { space, invite: Id::new(), uses: None, hours: None }, Code::Forbidden).await;
    // Leaving and coming back doesn't end it.
    den.tofu.ok(Action::SpaceLeave { space }).await;
    den.tofu.ok(Action::SpaceJoin { space, invite: None, server: None }).await;
    den.tofu.no(den.say(), Code::Forbidden).await;
    let back = loop {
        let FromServer::Batch { events, .. } = den.luna.live.next().await else { continue };
        if let Some(Change::MemberJoined(member)) = events.iter().filter_map(Event::change).find(|change| matches!(change, Change::MemberJoined(_))) {
            break member;
        }
    };
    assert!(back.account == tofu && back.timeout > 0, "others see it too");
    den.luna.ok(Action::MemberTimeout { space, account: tofu, minutes: 0, reason: String::new() }).await;
    den.tofu.ok(den.say()).await;
    den.luna.no(Action::MemberTimeout { space, account: tofu, minutes: 60 * 24 * 60, reason: String::new() }, Code::BadRequest).await;

    den.luna.ok(Action::ChannelChange { space, channel, name: None, topic: Some("slowly".into()), slowmode: Some(3600), nsfw: None, no_players: None, icon: None }).await;
    let action = den.say();
    let slow = den.tofu.live.ask(|id| FromApp::Do { id, action }).await;
    assert!(matches!(slow, FromServer::Error { failure: Failure { code: Code::SlowDown, wait: Some(3_500_000..=3_600_000), .. }, .. }), "{slow:?}");
    for _ in 0..2 {
        den.luna.ok(den.say()).await;
    }
    den.luna.ok(Action::ChannelChange { space, channel, name: None, topic: None, slowmode: Some(0), nsfw: None, no_players: None, icon: None }).await;

    den.mochi.ok(den.rule(space, &[], &[Permission::MessageSend])).await;
    den.mochi.ok(den.rule(den.moderator, &[Permission::MessageSend], &[])).await;
    den.tofu.no(den.say(), Code::Forbidden).await;
    den.luna.ok(den.say()).await;
    let clear = |role| Action::ChannelRole { space, channel, role, allow: Permissions::default(), deny: Permissions::default(), clear: [Permission::MessageSend].into() };
    den.mochi.ok(clear(space)).await;
    den.tofu.ok(den.say()).await;
    den.mochi.ok(clear(den.moderator)).await;
    assert!(den.tofu.fresh(&den.server).await.2[0].rules.is_empty());
}

#[sqlx::test]
async fn invites_kicks_and_bans(db: PgPool) {
    let mut den = Den::new(db).await;
    let space = den.space;
    den.mochi.ok(Action::SpaceChange { space, name: None, description: None, public: Some(false), icon: None }).await;
    let mut miso = Cat::new(&den.server, "miso", 0).await;
    let join = |invite| Action::SpaceJoin { space, invite, server: None };
    miso.no(join(None), Code::NotFound).await;
    miso.no(join(Some(Id::new())), Code::NotFound).await;

    let (once, theirs) = (Id::new(), Id::new());
    den.tofu.ok(Action::InviteCreate { space, invite: once, uses: Some(1), hours: Some(1) }).await;
    den.tofu.ok(Action::InviteCreate { space, invite: once, uses: Some(1), hours: Some(1) }).await;
    den.tofu.ok(Action::InviteCreate { space, invite: theirs, uses: None, hours: None }).await;
    den.luna.no(Action::InviteDelete { space, invite: theirs }, Code::Forbidden).await;
    assert!(matches!(miso.live.get(Query::Invite { invite: once, server: None }).await, Ok(Answer::Invite { space: Space { name, .. }, members: 3 }) if name == "Cats"));
    miso.ok(join(Some(once))).await;
    miso.ok(join(Some(once))).await;
    miso.ok(Action::SpaceLeave { space }).await;
    miso.no(join(Some(once)), Code::NotFound).await;
    assert_eq!(miso.live.get(Query::Invite { invite: once, server: None }).await, Err(Code::NotFound));
    assert!(matches!(den.mochi.live.get(Query::Invites { space }).await, Ok(Answer::Invites { invites }) if invites.len() == 1 && invites[0].by == "@tofu:purr.example"));
    assert!(matches!(den.luna.live.get(Query::Invites { space }).await, Ok(Answer::Invites { invites }) if invites.is_empty()));

    // Kicked: out at once, and their own invites with them.
    den.luna.ok(Action::MemberKick { space, account: den.tofu.id, reason: "scratching".into() }).await;
    while !matches!(den.tofu.live.next().await, FromServer::Gone { log } if log == LogId::Space(space)) {}
    den.tofu.no(den.say(), Code::NotFound).await;
    den.tofu.no(join(Some(theirs)), Code::NotFound).await;
    den.luna.ok(Action::MemberKick { space, account: den.tofu.id, reason: String::new() }).await;

    // Banned: no invite helps, until it is lifted. It works on someone who never was in the Space.
    let open = Id::new();
    den.mochi.ok(Action::InviteCreate { space, invite: open, uses: None, hours: None }).await;
    let back_door = Id::new();
    let mut nori = Cat::new(&den.server, "nori", 0).await;
    nori.ok(join(Some(open))).await;
    nori.ok(Action::InviteCreate { space, invite: back_door, uses: None, hours: None }).await;
    den.luna.ok(Action::MemberBan { space, account: nori.id, reason: String::new() }).await;
    den.luna.ok(Action::MemberUnban { space, account: nori.id }).await;
    nori.no(join(Some(back_door)), Code::NotFound).await;
    for account in [miso.id, den.tofu.id] {
        den.luna.ok(Action::MemberBan { space, account, reason: "hissing".into() }).await;
    }
    miso.no(join(Some(open)), Code::Forbidden).await;
    assert!(matches!(den.luna.live.get(Query::Bans { space }).await, Ok(Answer::Bans { bans }) if bans.len() == 2 && bans[0].reason == "hissing"));
    den.luna.ok(Action::MemberUnban { space, account: miso.id }).await;
    miso.ok(join(Some(open))).await;

    // It is all written down, newest first.
    let Ok(Answer::Audit { lines, more: false }) = den.luna.live.get(Query::Audit { space, before: None }).await else { panic!() };
    let wrote: Vec<_> = lines.iter().take(7).map(|line| (line.action.as_str(), line.about.as_str(), line.detail.as_str())).collect();
    let (m, n, t) = ("@miso:purr.example", "@nori:purr.example", "@tofu:purr.example");
    assert_eq!(wrote, [("member.unban", m, ""), ("member.ban", t, "hissing"), ("member.ban", m, "hissing"), ("member.unban", n, ""), ("member.ban", n, ""), ("member.kick", t, "scratching"), ("space.change", "Cats", "not public")]);
}

#[sqlx::test]
async fn channels_keep_their_order(db: PgPool) {
    let mut den = Den::new(db).await;
    let (space, first) = (den.space, den.channel);
    let (group, two, three) = (Id::new(), Id::new(), Id::new());
    den.mochi.ok(Action::ChannelCreate { space, channel: group, name: "group".into(), kind: Kind::Category, parent: None, rules: vec![] }).await;
    den.mochi.ok(channel_create(space, two, "two")).await;
    den.mochi.ok(Action::ChannelCreate { space, channel: three, name: "three".into(), kind: Kind::Voice, parent: Some(group), rules: vec![] }).await;
    den.mochi.no(Action::MessageSend { space, channel: group, message: Id::new(), text: "hi".into(), reply: None, thread: None, poll: None, files: vec![], secret: None, nsfw: false }, Code::BadRequest).await;
    let shift = |channel, parent, after| Action::ChannelMove { space, channel, parent, after };
    den.mochi.no(shift(two, Some(first), None), Code::BadRequest).await;
    den.mochi.no(shift(group, Some(group), None), Code::BadRequest).await;
    den.mochi.no(shift(two, Some(group), Some(first)), Code::BadRequest).await;

    let order = async |den: &Den, under: Option<Id>| -> Vec<Id> {
        let mut channels = den.tofu.fresh(&den.server).await.2;
        channels.sort_by_key(|channel| channel.position);
        channels.into_iter().filter(|channel| channel.parent == under).map(|channel| channel.id).collect()
    };
    assert_eq!(order(&den, None).await, [first, group, two]);
    den.mochi.ok(shift(two, None, None)).await;
    assert_eq!(order(&den, None).await, [two, first, group]);
    den.mochi.ok(shift(two, Some(group), Some(three))).await;
    assert_eq!((order(&den, None).await, order(&den, Some(group)).await), (vec![first, group], vec![three, two]));

    // Again and again into the same place, until there is no room and they are spread out again.
    let four = Id::new();
    den.mochi.ok(Action::ChannelCreate { space, channel: four, name: "four".into(), kind: Kind::Text, parent: Some(group), rules: vec![] }).await;
    let mut now = vec![three, two, four];
    for _ in 0..30 {
        now.swap(1, 2);
        den.mochi.ok(shift(now[1], Some(group), Some(three))).await;
        assert_eq!(order(&den, Some(group)).await, now);
    }
    den.mochi.ok(Action::ChannelDelete { space, channel: group }).await;
    assert_eq!(order(&den, None).await.len(), 4, "what was in it stays");
}

#[sqlx::test]
async fn a_space_changes_hands_and_goes(db: PgPool) {
    let mut den = Den::new(db.clone()).await;
    let (space, channel) = (den.space, den.channel);
    den.mochi.live.say(space, channel, "a secret").await;
    den.mochi.ok(Action::SpaceGive { space, account: den.tofu.id }).await;
    den.mochi.no(Action::SpaceDelete { space }, Code::Forbidden).await;
    den.mochi.no(channel_create(space, Id::new(), "mine"), Code::Forbidden).await;
    den.tofu.ok(Action::MemberKick { space, account: den.mochi.id, reason: String::new() }).await;
    den.tofu.ok(Action::ChannelDelete { space, channel }).await;
    let left: i64 = sqlx::query_scalar("select (select count(*) from messages) + (select count(*) from events where position('secret'::bytea in data) > 0)").fetch_one(&db).await.unwrap();
    assert_eq!(left, 0, "a deleted channel's messages are gone everywhere");

    den.tofu.ok(Action::SpaceDelete { space }).await;
    while !matches!(den.luna.live.next().await, FromServer::Gone { log } if log == LogId::Space(space)) {}
    den.tofu.ok(Action::SpaceDelete { space }).await;
    den.luna.no(den.say(), Code::NotFound).await;
    let left: i64 = sqlx::query_scalar("select (select count(*) from spaces) + (select count(*) from roles) + (select count(*) from space_audit) + (select count(*) from events where log like 's/%')").fetch_one(&db).await.unwrap();
    assert_eq!(left, 0);
    let (_live, frames) = den.server.hello(&den.luna.token, &[(LogId::Space(space), Position { epoch: 1, n: 5 })], 1).await;
    assert!(matches!(&frames[1], FromServer::Gone { .. }));
}

#[sqlx::test]
async fn spaces_to_join_are_found(db: PgPool) {
    let server = server(db).await;
    let (mut mochi, mut luna) = (Cat::new(&server, "mochi", 0).await, Cat::new(&server, "luna", 0).await);
    let make = |name: &str| Action::SpaceCreate { space: Id::new(), name: name.into() };
    let mut made = Vec::new();
    for (name, about, public) in [("Closed", "", false), ("Café Cats", "Naps & sun", true), ("50% Dogs", "", true)] {
        let Action::SpaceCreate { space, name } = make(name) else { panic!() };
        mochi.ok(Action::SpaceCreate { space, name }).await;
        mochi.ok(Action::SpaceChange { space, name: None, description: Some(about.into()), public: Some(public), icon: None }).await;
        made.push(space);
    }
    let [_, cats, dogs] = made[..] else { panic!() };
    async fn find(cat: &mut Cat, text: &str) -> Vec<(Id, i64)> {
        match cat.live.get(Query::Spaces { text: text.into(), elsewhere: false, server: None, skip: 0 }).await {
            Ok(Answer::Spaces { spaces, more: false, .. }) => spaces.into_iter().map(|(space, people)| (space.id, people)).collect(),
            other => panic!("{other:?}"),
        }
    }
    assert!(find(&mut mochi, "").await.is_empty(), "not those one is in");
    assert_eq!(find(&mut luna, "").await, [(dogs, 1), (cats, 1)], "and never one that is closed");
    let after = luna.live.get(Query::Spaces { text: String::new(), elsewhere: false, server: None, skip: 1 }).await;
    assert!(matches!(&after, Ok(Answer::Spaces { spaces, more: false, .. }) if spaces.len() == 1 && spaces[0].0.id == cats), "{after:?}");
    for (text, found) in [("CAFÉ", vec![(cats, 1)]), (" naps ", vec![(cats, 1)]), ("50%", vec![(dogs, 1)]), ("_", vec![]), ("closed", vec![])] {
        assert_eq!(find(&mut luna, text).await, found, "{text}");
    }
    let mut tofu = Cat::new(&server, "tofu", 0).await;
    tofu.ok(Action::SpaceJoin { space: cats, invite: None, server: None }).await;
    assert_eq!(find(&mut luna, "").await, [(cats, 2), (dogs, 1)], "the most people first");
    mochi.ok(Action::MemberBan { space: dogs, account: luna.id, reason: String::new() }).await;
    assert_eq!(find(&mut luna, "").await, [(cats, 2)]);
}

#[sqlx::test]
async fn news_is_shown_until_it_was_seen(db: PgPool) {
    let server = server(db).await;
    let (mut mochi, mut luna) = (Cat::new(&server, "mochi", 0).await, Cat::new(&server, "luna", 0).await);
    let space = Id::new();
    mochi.ok(Action::SpaceCreate { space, name: "Cats".into() }).await;
    mochi.ok(Action::SpaceChange { space, name: None, description: None, public: Some(true), icon: None }).await;
    luna.ok(Action::SpaceJoin { space, invite: None, server: None }).await;
    let write = |text: &str, tell| Action::NewsWrite { space, text: text.into(), tell };
    luna.no(write("Mine", true), Code::Forbidden).await;
    mochi.no(write(&"x".repeat(MAX_NEWS + 1), true), Code::TooLarge).await;
    async fn at(server: &Server, space: Id) -> i64 {
        sqlx::query_scalar("select news from spaces where id = $1").bind(space.0).fetch_one(&server.db).await.unwrap()
    }
    async fn read(cat: &mut Cat, space: Id) -> Option<String> {
        match cat.live.get(Query::News { space }).await {
            Ok(Answer::News { news }) => news.map(|news| news.text),
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(read(&mut luna, space).await, None);
    mochi.ok(write("", true)).await;
    assert_eq!(at(&server, space).await, 0, "nothing isn't news");
    // The first is always shown, a small change isn't again, and neither is the same once more.
    mochi.ok(write(" Fish on Friday ", false)).await;
    let first = at(&server, space).await;
    assert!(first > 0);
    assert_eq!(read(&mut luna, space).await.as_deref(), Some("Fish on Friday"));
    luna.ok(Action::NewsSeen { space, at: first + 1_000_000 }).await;
    let seen = async || sqlx::query_scalar::<_, i64>("select news from posts_seen where space = $1 and account = $2").bind(space.0).bind(luna.id.0).fetch_one(&server.db).await.unwrap();
    assert_eq!(seen().await, first, "never more than there is");
    mochi.ok(write("Fish on Fridays", false)).await;
    assert_eq!(at(&server, space).await, first);
    mochi.ok(write("Fish on Saturday", true)).await;
    assert!(at(&server, space).await > seen().await);
    mochi.ok(write(" ", false)).await;
    assert_eq!((at(&server, space).await, read(&mut luna, space).await), (0, None));
    let mut tofu = Cat::new(&server, "tofu", 0).await;
    assert!(tofu.live.get(Query::News { space }).await.is_err(), "not for who isn't in it");
}

#[sqlx::test]
async fn spaces_are_in_the_order_someone_wants(db: PgPool) {
    let server = server(db).await;
    let mut mochi = Cat::new(&server, "mochi", 0).await;
    let (one, two) = (Id::new(), Id::new());
    for space in [one, two] {
        mochi.ok(Action::SpaceCreate { space, name: "Cats".into() }).await;
    }
    mochi.ok(Action::SpacesOrder { spaces: vec![two, one, two] }).await;
    let kept: Vec<uuid::Uuid> = sqlx::query_scalar("select spaces from space_order where account = $1").bind(mochi.id.0).fetch_one(&server.db).await.unwrap();
    assert_eq!(kept, [two.0, one.0]);
    mochi.no(Action::SpacesOrder { spaces: (0..2001).map(|_| Id::new()).collect() }, Code::TooLarge).await;
}

#[sqlx::test]
async fn one_person_is_invited_by_name(db: PgPool) {
    let mut den = Den::new(db).await;
    let space = den.space;
    den.mochi.ok(Action::SpaceChange { space, name: None, description: None, public: Some(false), icon: None }).await;
    let mut miso = Cat::new(&den.server, "miso", 0).await;
    let mut nori = Cat::new(&den.server, "nori", 0).await;
    let (old, invite) = (Id::new(), Id::new());
    let ask = |invite, name: &str| Action::MemberInvite { space, invite, name: name.into() };
    for invite in [old, invite] {
        den.luna.ok(ask(invite, "miso")).await;
    }
    den.luna.no(ask(Id::new(), "@tofu:purr.example"), Code::Conflict).await;
    den.luna.no(ask(Id::new(), "nobody"), Code::NotFound).await;
    let Ok(Answer::Activity { activity, .. }) = miso.live.get(Query::Activity { before: None, mentions: false }).await else { panic!() };
    assert_eq!(activity.iter().map(|one| (one.what, one.about, one.space, one.text.as_str())).collect::<Vec<_>>(), [(Happened::Invited, Some(invite), Some(space), "Cats")], "once, and the newest");
    assert!(matches!(den.luna.live.get(Query::Invites { space }).await, Ok(Answer::Invites { invites }) if invites.len() == 1 && invites[0].to.as_deref() == Some("@miso:purr.example")));
    let join = |invite| Action::SpaceJoin { space, invite: Some(invite), server: None };
    nori.no(join(invite), Code::NotFound).await;
    miso.no(join(old), Code::NotFound).await;
    miso.ok(join(invite)).await;
    miso.ok(Action::InviteDrop { invite }).await;
    assert!(matches!(miso.live.get(Query::Activity { before: None, mentions: false }).await, Ok(Answer::Activity { activity, .. }) if activity.is_empty()));

    // Not someone who is banned, or who has blocked them. Whoever declines can't come with it after all.
    den.mochi.ok(Action::MemberBan { space, account: miso.id, reason: String::new() }).await;
    den.mochi.no(ask(Id::new(), "miso"), Code::Forbidden).await;
    let invite = Id::new();
    den.luna.ok(ask(invite, "nori")).await;
    nori.ok(Action::InviteDrop { invite }).await;
    nori.no(join(invite), Code::NotFound).await;
    nori.ok(Action::PersonBlock { account: den.luna.id, blocked: true }).await;
    den.luna.no(ask(Id::new(), "nori"), Code::Forbidden).await;
}
