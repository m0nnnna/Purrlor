//! Who may do what: one function, used by the server to decide and by apps to hide buttons.
use std::{collections::BTreeSet, fmt, str::FromStr};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{Id, Member, Role, Rule};

macro_rules! permissions {
    ($($name:ident = $text:literal,)*) => {
        /// Something a role can allow.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum Permission { $($name,)* }

        impl Permission {
            pub const ALL: &[Self] = &[$(Self::$name,)*];

            pub fn name(self) -> &'static str {
                match self { $(Self::$name => $text,)* }
            }
        }
    };
}

permissions! {
    ChannelSee = "channel.see",
    MessageSend = "message.send",
    MessageReact = "message.react",
    MessageFiles = "message.files",
    VoiceJoin = "voice.join",
    VoiceSpeak = "voice.speak",
    VoiceVideo = "voice.video",
    VoiceScreen = "voice.screen",
    InviteCreate = "invite.create",
    PostCreate = "post.create",
    // Moderating.
    MessageDelete = "message.delete",
    MessagePin = "message.pin",
    SlowmodeExempt = "message.slowmode_exempt",
    MentionEveryone = "mention.everyone",
    MemberTimeout = "member.timeout",
    MemberKick = "member.kick",
    MemberBan = "member.ban",
    VoiceMute = "voice.mute",
    VoiceMove = "voice.move",
    ReportReview = "report.review",
    NewsEdit = "news.edit",
    EventManage = "event.manage",
    // Running it.
    ChannelManage = "channel.manage",
    RoleManage = "role.manage",
    SpaceManage = "space.manage",
    EmoteManage = "emote.manage",
    AuditRead = "audit.read",
    Admin = "admin",
}

impl Permission {
    /// What everyone in a new Space may do.
    pub const EVERYONE: &[Self] = &[
        Self::ChannelSee, Self::MessageSend, Self::MessageReact, Self::MessageFiles, Self::VoiceJoin, Self::VoiceSpeak, Self::VoiceVideo, Self::VoiceScreen, Self::InviteCreate, Self::PostCreate,
    ];

    /// Whether a channel can have its own answer. The others are about the whole Space.
    pub fn per_channel(self) -> bool {
        !matches!(
            self,
            Self::InviteCreate | Self::PostCreate | Self::MemberTimeout | Self::MemberKick | Self::MemberBan | Self::ReportReview | Self::NewsEdit | Self::EventManage
                | Self::RoleManage | Self::SpaceManage | Self::EmoteManage | Self::AuditRead | Self::Admin
        )
    }
}

impl FromStr for Permission {
    type Err = ();
    fn from_str(text: &str) -> Result<Self, ()> {
        Self::ALL.iter().copied().find(|permission| permission.name() == text).ok_or(())
    }
}

/// A set of permissions, sent as their names. Ones this version doesn't know are left out, which is why
/// changes say what to add and remove: sending back the whole set would drop them.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Permissions(pub BTreeSet<Permission>);

impl Permissions {
    pub fn has(&self, permission: Permission) -> bool {
        self.0.contains(&permission)
    }

    pub fn iter(&self) -> impl Iterator<Item = Permission> {
        self.0.iter().copied()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn names(&self) -> Vec<String> {
        self.iter().map(|permission| permission.name().into()).collect()
    }

    pub fn from_names(names: impl IntoIterator<Item = impl AsRef<str>>) -> Self {
        names.into_iter().filter_map(|name| name.as_ref().parse().ok()).collect()
    }
}

impl FromIterator<Permission> for Permissions {
    fn from_iter<T: IntoIterator<Item = Permission>>(all: T) -> Self {
        Self(all.into_iter().collect())
    }
}

impl<const N: usize> From<[Permission; N]> for Permissions {
    fn from(all: [Permission; N]) -> Self {
        all.into_iter().collect()
    }
}

impl fmt::Debug for Permissions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.iter().map(Permission::name)).finish()
    }
}

impl Serialize for Permissions {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        to.collect_seq(self.iter().map(Permission::name))
    }
}

impl<'de> Deserialize<'de> for Permissions {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        Vec::<String>::deserialize(from).map(Self::from_names)
    }
}

/// Where someone stands in a Space.
#[derive(Debug, Clone, Copy)]
pub struct Standing<'a> {
    pub space: Id,
    pub owner: Id,
    /// Nobody runs a DM, not even who started it.
    pub dm: bool,
    pub roles: &'a [Role],
    pub member: &'a Member,
}

impl Standing<'_> {
    fn is_owner(&self) -> bool {
        !self.dm && self.member.account == self.owner
    }

    /// Whether they hold a role. Everyone holds Member, whose ID is the Space's own.
    pub fn holds(&self, role: Id) -> bool {
        role == self.space || self.member.roles.contains(&role)
    }

    fn held(&self) -> impl Iterator<Item = &Role> {
        self.roles.iter().filter(|role| self.holds(role.id))
    }

    /// How high they are: their highest role's place, and the owner above all. Nobody acts on someone, or
    /// touches a role, that isn't below them.
    pub fn rank(&self) -> i64 {
        if self.is_owner() { i64::MAX } else { self.held().map(|role| role.position).max().unwrap_or(0) }
    }

    /// The answer for a channel with these rules, or for the Space itself. `now` is in milliseconds, for
    /// timeouts. The first of these that answers wins.
    pub fn can(&self, permission: Permission, channel: Option<&[Rule]>, now: i64) -> bool {
        if self.is_owner() {
            return true;
        }
        if self.dm {
            return matches!(permission, Permission::ChannelSee | Permission::MessageSend | Permission::MessageReact | Permission::MessageFiles | Permission::MessagePin);
        }
        if self.member.timeout > now && permission != Permission::ChannelSee {
            return false;
        }
        if self.held().any(|role| role.can.has(Permission::Admin)) {
            return true;
        }
        if let Some(rules) = channel {
            if permission != Permission::ChannelSee && !self.can(Permission::ChannelSee, channel, now) {
                return false;
            }
            let mut theirs = rules.iter().filter(|rule| self.holds(rule.role));
            if theirs.clone().any(|rule| rule.allow.has(permission)) {
                return true;
            }
            if theirs.any(|rule| rule.deny.has(permission)) {
                return false;
            }
        }
        self.held().any(|role| role.can.has(permission))
    }
}

#[cfg(test)]
mod tests {
    use super::{Permission::*, *};

    const NOW: i64 = 1000;

    struct Test {
        space: Id,
        owner: Id,
        roles: Vec<Role>,
        member: Member,
    }

    impl Test {
        /// Someone holding the roles at these places, of: 1 helper (pins), 2 mod (deletes, kicks), 3 admin.
        fn new(held: &[usize]) -> Self {
            let (space, owner) = (Id::new(), Id::new());
            let role = |id, position, can: Permissions| Role { id, name: String::new(), color: String::new(), position, can };
            let roles = vec![
                role(space, 0, Permission::EVERYONE.iter().copied().collect()),
                role(Id::new(), 1, [MessagePin].into()),
                role(Id::new(), 2, [MessageDelete, MemberKick].into()),
                role(Id::new(), 3, [Admin].into()),
            ];
            let member = Member { account: Id::new(), name: String::new(), roles: held.iter().map(|at| roles[*at].id).collect(), timeout: 0, muted: false, nick: String::new() };
            Self { space, owner, roles, member }
        }

        fn rule(&self, at: usize, allow: &[Permission], deny: &[Permission]) -> Rule {
            Rule { role: self.roles[at].id, allow: allow.iter().copied().collect(), deny: deny.iter().copied().collect() }
        }

        fn standing(&self) -> Standing<'_> {
            Standing { space: self.space, owner: self.owner, dm: false, roles: &self.roles, member: &self.member }
        }

        fn can(&self, permission: Permission, rules: &[Rule]) -> bool {
            self.standing().can(permission, Some(rules), NOW)
        }
    }

    #[test]
    fn roles_add_up() {
        let plain = Test::new(&[]);
        assert!(plain.can(MessageSend, &[]) && !plain.can(MessagePin, &[]) && !plain.can(MessageDelete, &[]));
        let both = Test::new(&[1, 2]);
        assert!(both.can(MessagePin, &[]) && both.can(MessageDelete, &[]) && !both.can(ChannelManage, &[]));
        assert_eq!((plain.standing().rank(), both.standing().rank()), (0, 2));
    }

    #[test]
    fn a_channel_has_the_last_word_and_allowing_beats_denying() {
        let person = Test::new(&[1, 2]);
        let deny = person.rule(0, &[], &[MessageSend]);
        assert!(!person.can(MessageSend, std::slice::from_ref(&deny)));
        assert!(person.can(MessageSend, &[deny.clone(), person.rule(1, &[MessageSend], &[])]));
        assert!(person.can(MessageSend, &[person.rule(2, &[], &[MessageSend]), person.rule(1, &[MessageSend], &[])]));
        assert!(!person.can(MessageSend, &[deny, person.rule(3, &[MessageSend], &[])]), "a role they don't hold is no help");
        assert!(person.standing().can(MessageSend, None, NOW));
    }

    #[test]
    fn nothing_works_in_a_channel_you_cannot_see() {
        let hidden = |person: &Test| [person.rule(0, &[MessageSend], &[ChannelSee]), person.rule(2, &[ChannelSee], &[])];
        let (plain, moderator, admin) = (Test::new(&[1]), Test::new(&[2]), Test::new(&[3]));
        for permission in Permission::ALL {
            assert!(!plain.can(*permission, &hidden(&plain)), "{permission:?}");
            assert!(admin.can(*permission, &hidden(&admin)), "{permission:?}");
        }
        assert!(moderator.can(ChannelSee, &hidden(&moderator)) && moderator.can(MessageSend, &hidden(&moderator)));
    }

    #[test]
    fn a_timeout_leaves_only_reading_even_for_an_admin() {
        let mut admin = Test::new(&[3]);
        admin.member.timeout = NOW + 1;
        for permission in Permission::ALL {
            assert_eq!(admin.can(*permission, &[]), *permission == ChannelSee, "{permission:?}");
        }
        admin.member.timeout = NOW;
        assert!(admin.can(MessageSend, &[]), "it is over");
        // The owner can't be timed out, whatever the database says.
        (admin.member.timeout, admin.owner) = (i64::MAX, admin.member.account);
        assert!(admin.can(RoleManage, &[]) && admin.standing().rank() == i64::MAX);
    }

    #[test]
    fn everyone_in_a_dm_may_write_and_nobody_may_run_it() {
        let mut person = Test::new(&[3]);
        person.owner = person.member.account;
        let standing = Standing { dm: true, ..person.standing() };
        for permission in Permission::ALL {
            assert_eq!(standing.can(*permission, None, NOW), [ChannelSee, MessageSend, MessageReact, MessageFiles, MessagePin].contains(permission), "{permission:?}");
        }
        assert!(standing.rank() < i64::MAX);
    }

    #[test]
    fn names_read_back_and_unknown_ones_are_left_out() {
        for permission in Permission::ALL {
            assert_eq!(permission.name().parse(), Ok(*permission));
        }
        assert_eq!(Permissions::from_names(["message.send", "cat.pet"]), [MessageSend].into());
    }
}
