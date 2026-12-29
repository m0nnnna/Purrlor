//! Who a message mentions, worked out from its words by the server. What the sender may not mention, and who
//! can't see the channel, stays plain text.
use std::collections::{BTreeMap, BTreeSet};

use purrlor_protocol::{Channel, Id, MAX_PEOPLE, MAX_ROLES, Member, Mentions, Permission, encode, text::{self, Mention}};
use sqlx::{PgConnection, types::Uuid};

use crate::{App, error::Result, read::Here};

/// What is kept of a message's mentions.
#[derive(Default)]
pub struct Found {
    /// As apps are told.
    pub mentions: Mentions,
    /// The accounts and roles to count by; the Space's ID stands for everyone.
    to: Vec<Uuid>,
}

impl Found {
    /// The two columns, both empty for a message that mentions nobody.
    pub fn columns(&self) -> (Option<Vec<u8>>, Option<Vec<Uuid>>) {
        let any = !self.mentions.is_empty();
        (any.then(|| encode(&self.mentions)), any.then(|| self.to.clone()))
    }
}

pub async fn find(app: &App, db: &mut PgConnection, here: &Here, channel: &Channel, said: &str) -> Result<Found> {
    let roles: Vec<&str> = here.roles.iter().map(|role| role.name.as_str()).collect();
    let written = text::mentions(said, &roles);
    let mut found = Found::default();
    if written.is_empty() {
        return Ok(found);
    }
    // The account name a mention means, if it is of someone here.
    let ours = |name: &str| match name.split_once(':') {
        Some((name, server)) => (server == app.config.domain).then(|| name.to_owned()),
        None => Some(name.to_owned()),
    };
    let names: BTreeSet<String> = written.iter().filter_map(|mention| match mention {
        Mention::Name(name) | Mention::Either(name, _) => ours(name),
        _ => None,
    }).collect();
    let rows: Vec<(Uuid, String, Vec<Uuid>)> = sqlx::query_as(
        "select m.account, a.name, array(select role from member_roles r where r.space = m.space and r.account = m.account)
         from members m join accounts a on a.id = m.account where m.space = $1 and a.name = any($2)",
    ).bind(here.space.id.0).bind(names.iter().cloned().collect::<Vec<_>>()).fetch_all(db).await?;
    let members: BTreeMap<String, (Uuid, Vec<Uuid>)> = rows.into_iter().map(|(account, name, roles)| (name, (account, roles))).collect();
    let may_all = here.can(Permission::MentionEveryone, Some(channel));
    let (mut named, mut taken) = (BTreeSet::new(), BTreeSet::new());
    for mention in &written {
        let (name, role) = match mention {
            Mention::Everyone => {
                found.mentions.everyone |= may_all;
                continue;
            }
            Mention::Name(name) => (Some(name), None),
            Mention::Role(role) => (None, Some(*role)),
            Mention::Either(name, role) => (Some(name), Some(*role)),
        };
        if let Some((name, (account, held))) = name.and_then(|name| ours(name)).and_then(|name| members.get_key_value(&name)) {
            let member = Member { account: Id(*account), name: String::new(), roles: held.iter().copied().map(Id).collect(), timeout: 0, muted: false };
            let sees = here.space.standing(&here.roles, &member).can(Permission::ChannelSee, Some(&channel.rules), 0);
            if sees && found.mentions.people.len() < MAX_PEOPLE && named.insert(*account) {
                found.mentions.people.push(app.full_name(name));
                found.to.push(*account);
            }
        } else if let Some(role) = role.and_then(|at| here.roles.get(at)).filter(|_| may_all) {
            // Member is everyone.
            if role.id == here.space.id {
                found.mentions.everyone = true;
            } else if found.mentions.roles.len() < MAX_ROLES && taken.insert(role.id) {
                found.mentions.roles.push(role.id);
                found.to.push(role.id.0);
            }
        }
    }
    if found.mentions.everyone {
        found.to.push(here.space.id.0);
    }
    Ok(found)
}
