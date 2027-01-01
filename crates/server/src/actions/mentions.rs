//! Who a message mentions, worked out from its words by the server. What the sender may not mention, and who
//! can't see the channel, stays plain text.
use std::collections::{BTreeMap, BTreeSet};

use purrlor_protocol::{Channel, Id, MAX_PEOPLE, MAX_ROLES, Member, Mentions, Permission, encode, text::{self, Mention}};
use sqlx::{PgConnection, types::Uuid};

use crate::{App, error::Result, listen, posts, read::Here};

/// What is kept of a message's mentions.
#[derive(Default)]
pub struct Found {
    /// As apps are told.
    pub mentions: Mentions,
    /// The accounts and roles to count by; the Space's ID stands for everyone.
    to: Vec<Uuid>,
}

impl Found {
    /// The two columns, each empty where there is nobody.
    pub fn columns(&self) -> (Option<Vec<u8>>, Option<Vec<Uuid>>) {
        ((!self.mentions.is_empty()).then(|| encode(&self.mentions)), (!self.to.is_empty()).then(|| self.to.clone()))
    }

    /// Accounts it counts for as well. Nobody else is told of them.
    pub fn also(&mut self, more: Vec<Uuid>) {
        for account in more {
            if !self.to.contains(&account) {
                self.to.push(account);
            }
        }
    }
}

/// Who a message in a Space counts for though it doesn't mention them: whoever it answers, and those of this server who
/// listen for one of its words.
pub async fn others(app: &App, db: &mut PgConnection, space: Id, by: &str, reply: Option<Id>, said: &str) -> Result<Vec<Uuid>> {
    let by = app.stored_name(by);
    let mut found = Vec::new();
    if let Some(reply) = reply {
        let to: Option<String> = sqlx::query_scalar("select by from messages where id = $1 and not deleted and hook is null").bind(reply.0).fetch_optional(&mut *db).await?;
        if let Some(to) = to.map(|to| app.stored_name(&to)).filter(|to| *to != by) {
            found.extend(sqlx::query_scalar::<_, Uuid>("select m.account from members m join accounts a on a.id = m.account where m.space = $1 and a.name = $2").bind(space.0).bind(to).fetch_all(&mut *db).await?);
        }
    }
    if !said.is_empty() {
        let listening: Vec<(Uuid, Vec<String>)> = sqlx::query_as("select h.account, h.words from hearing h join members m on m.account = h.account and m.space = $1 join accounts a on a.id = h.account where h.words <> '{}' and a.name <> $2 and a.server is null")
            .bind(space.0).bind(by).fetch_all(db).await?;
        found.extend(listening.into_iter().filter(|(_, words)| listen::any(words, said)).map(|(account, _)| account));
    }
    Ok(found)
}

/// After an edit or a deletion: what was noted of a message says what it says now, and is gone for those it no longer
/// counts for. Gives them.
pub async fn edited(db: &mut PgConnection, message: Id, to: &[Uuid], said: &str) -> Result<Vec<Uuid>> {
    let gone = sqlx::query_scalar("delete from activity where message = $1 and account <> all($2) returning account").bind(message.0).bind(to).fetch_all(&mut *db).await?;
    if !to.is_empty() {
        sqlx::query("update activity set said = $2 where message = $1 and said <> $3").bind(message.0).bind(posts::preview(said)).bind(crate::notify::COVERED).execute(db).await?;
    }
    Ok(gone)
}

pub async fn find(app: &App, db: &mut PgConnection, here: &Here, channel: &Channel, said: &str) -> Result<Found> {
    let roles: Vec<&str> = here.roles.iter().map(|role| role.name.as_str()).collect();
    let written = text::mentions(said, &roles);
    let mut found = Found::default();
    if written.is_empty() {
        return Ok(found);
    }
    let names: BTreeSet<String> = written.iter().filter_map(|mention| match mention {
        Mention::Name(name) | Mention::Either(name, _) => Some(app.stored_name(name)),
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
        if let Some((name, (account, held))) = name.and_then(|name| members.get_key_value(&app.stored_name(name))) {
            let member = Member { account: Id(*account), name: String::new(), roles: held.iter().copied().map(Id).collect(), timeout: 0, muted: false, nick: String::new() };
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
