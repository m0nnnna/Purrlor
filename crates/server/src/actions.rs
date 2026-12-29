//! What people do. Each takes its log's lock first, checks, and then writes the change and its event
//! together. Doing one twice does nothing the second time and gives the same answer.
use purrlor_protocol::{Action, Change, Channel, Code, Id, LogId, MAX_TEXT, Message};
use sqlx::{FromRow, types::Uuid};

use crate::{App, auth::sessions::Who, error::Result, log::Write};

const MAX_CHANNELS: i64 = 500;

/// A message as it is stored.
#[derive(FromRow)]
pub struct Stored {
    pub id: Uuid,
    pub n: i64,
    pub changed: i64,
    pub at: i64,
    pub by: String,
    pub text: String,
    pub reply: Option<Uuid>,
    pub edited: bool,
    pub deleted: bool,
}

impl From<Stored> for Message {
    fn from(row: Stored) -> Self {
        let Stored { id, n, changed, at, by, text, reply, edited, deleted } = row;
        Self { id: Id(id), n, changed, at, by, text, reply: reply.map(Id), edited, deleted }
    }
}

fn name(text: &str) -> Result<&str> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > 100 { Err(Code::BadRequest.into()) } else { Ok(text) }
}

fn message(text: &str) -> Result<()> {
    if text.chars().count() > MAX_TEXT {
        return Err(Code::TooLarge.into());
    }
    if text.trim().is_empty() { Err(Code::BadRequest.into()) } else { Ok(()) }
}

/// Does it, and says where it was written.
pub async fn act(app: &App, who: &Who, action: Action) -> Result<(LogId, i64)> {
    app.buckets.take(format!("act {}", who.account), app.config.limits.actions)?;
    if let Action::MessageSend { channel, .. } = &action {
        app.buckets.take(format!("say {} {channel}", who.account), app.config.limits.messages)?;
    }
    let mut write = Write::begin(&app.db).await?;
    let done = perform(&mut write, who, action).await?;
    write.commit(app).await?;
    Ok(done)
}

async fn perform(write: &mut Write, who: &Who, action: Action) -> Result<(LogId, i64)> {
    let (me, at) = (who.account.0, write.at);
    let mine = LogId::Account(who.account);
    match action {
        Action::SpaceCreate { space, name: text } => {
            let (log, name) = (LogId::Space(space), name(&text)?);
            if !write.create(log).await? {
                let same: Option<bool> = sqlx::query_scalar("select owner = $2 and name = $3 from spaces where id = $1").bind(space.0).bind(me).bind(name).fetch_optional(write.db()).await?;
                return if same == Some(true) { Ok((log, 1)) } else { Err(Code::Conflict.into()) };
            }
            sqlx::query("insert into spaces (id, name, owner) values ($1, $2, $3)").bind(space.0).bind(name).bind(me).execute(write.db()).await?;
            let n = write.add(log, &who.name, None, |_| Change::SpaceChanged { name: name.into() }).await?;
            join(write, who, space).await?;
            Ok((log, n))
        }
        Action::SpaceJoin { space } => {
            // Until invites (R7), knowing a Space's ID is the invite: 74 of its bits are random.
            let log = LogId::Space(space);
            let last = write.lock(log).await?;
            if member(write, who, space).await?.is_some() {
                return Ok((log, last));
            }
            Ok((log, join(write, who, space).await?))
        }
        Action::SpaceLeave { space } => {
            let log = LogId::Space(space);
            let last = write.lock(log).await?;
            match member(write, who, space).await? {
                None => return Ok((log, last)),
                Some(true) => return Err(Code::Conflict.into()),
                Some(false) => {}
            }
            sqlx::query("delete from members where space = $1 and account = $2").bind(space.0).bind(me).execute(write.db()).await?;
            sqlx::query("delete from read_markers using channels where channel = channels.id and channels.space = $1 and account = $2").bind(space.0).bind(me).execute(write.db()).await?;
            let n = write.add(log, &who.name, None, |_| Change::MemberLeft { account: who.account }).await?;
            write.add(mine, &who.name, None, |_| Change::SpaceGone { space }).await?;
            Ok((log, n))
        }
        Action::ChannelCreate { space, channel, name: text } => {
            let (log, name) = (LogId::Space(space), name(&text)?);
            let last = write.lock(log).await?;
            let owner = member(write, who, space).await?.ok_or(Code::NotFound)?;
            // Until roles (R7) only the owner makes channels.
            if !owner {
                return Err(Code::Forbidden.into());
            }
            let there: Option<bool> = sqlx::query_scalar("select space = $2 and name = $3 from channels where id = $1").bind(channel.0).bind(space.0).bind(name).fetch_optional(write.db()).await?;
            match there {
                Some(true) => return Ok((log, last)),
                Some(false) => return Err(Code::Conflict.into()),
                None => {}
            }
            let count: i64 = sqlx::query_scalar("select count(*) from channels where space = $1").bind(space.0).fetch_one(write.db()).await?;
            if count >= MAX_CHANNELS {
                return Err(Code::TooLarge.into());
            }
            let made = sqlx::query("insert into channels (id, space, name, position) values ($1, $2, $3, $4) on conflict do nothing")
                .bind(channel.0).bind(space.0).bind(name).bind(count as i32).execute(write.db()).await?;
            if made.rows_affected() == 0 {
                return Err(Code::Conflict.into());
            }
            let n = write.add(log, &who.name, None, |_| Change::ChannelNew(Channel { id: channel, name: name.into() })).await?;
            Ok((log, n))
        }
        Action::MessageSend { space, channel, message: id, text, reply } => {
            message(&text)?;
            let log = LogId::Space(space);
            let last = write.lock(log).await?;
            in_channel(write, who, space, channel).await?;
            if let Some((there, row)) = find(write, id).await? {
                // The answer to the first one got lost. It may have been edited or deleted since.
                let same = there == channel && row.by == who.name && (row.text == text || row.edited || row.deleted);
                return if same { Ok((log, row.n)) } else { Err(Code::Conflict.into()) };
            }
            if let Some(reply) = reply {
                let there = find(write, reply).await?;
                if there.is_none_or(|(there, _)| there != channel) {
                    return Err(Code::BadRequest.into());
                }
            }
            let new = Message { id, n: last + 1, changed: last + 1, at, by: who.name.clone(), text, reply, edited: false, deleted: false };
            let made = sqlx::query("insert into messages (id, channel, n, changed, at, by, text, reply) values ($1, $2, $3, $3, $4, $5, $6, $7) on conflict (id) do nothing")
                .bind(id.0).bind(channel.0).bind(new.n).bind(at).bind(&new.by).bind(&new.text).bind(reply.map(|id| id.0)).execute(write.db()).await?;
            if made.rows_affected() == 0 {
                return Err(Code::Conflict.into());
            }
            let n = write.add(log, &who.name, Some(channel), |_| Change::MessageNew(new)).await?;
            Ok((log, n))
        }
        Action::MessageEdit { space, channel, message: id, text } => {
            message(&text)?;
            let log = LogId::Space(space);
            let last = write.lock(log).await?;
            in_channel(write, who, space, channel).await?;
            let row = in_there(write, channel, id).await?;
            if row.deleted {
                return Err(Code::NotFound.into());
            }
            if row.by != who.name {
                return Err(Code::Forbidden.into());
            }
            if row.text == text {
                return Ok((log, row.changed));
            }
            sqlx::query("update messages set text = $2, edited = true, changed = $3 where id = $1").bind(id.0).bind(&text).bind(last + 1).execute(write.db()).await?;
            let new = Message { text, edited: true, changed: last + 1, ..row.into() };
            let n = write.add(log, &who.name, Some(channel), |_| Change::MessageEdited(new)).await?;
            Ok((log, n))
        }
        Action::MessageDelete { space, channel, message: id } => {
            let log = LogId::Space(space);
            let last = write.lock(log).await?;
            let owner = in_channel(write, who, space, channel).await?;
            let row = in_there(write, channel, id).await?;
            if row.by != who.name && !owner {
                return Err(Code::Forbidden.into());
            }
            if row.deleted {
                return Ok((log, row.changed));
            }
            sqlx::query("update messages set text = '', deleted = true, changed = $2 where id = $1").bind(id.0).bind(last + 1).execute(write.db()).await?;
            // The events that held its text go too. Batches say what they cover, so nobody takes it for a gap.
            sqlx::query("delete from events where message = $1").bind(id.0).execute(write.db()).await?;
            let n = write.add(log, &who.name, Some(channel), |_| Change::MessageDeleted { id }).await?;
            Ok((log, n))
        }
        Action::Read { space, channel, n } => {
            in_channel(write, who, space, channel).await?;
            let last: i64 = sqlx::query_scalar("select last from logs where id = $1").bind(LogId::Space(space).to_string()).fetch_one(write.db()).await?;
            let here = write.lock(mine).await?;
            let n = n.clamp(0, last);
            let moved = sqlx::query("insert into read_markers as old (account, channel, n) values ($1, $2, $3) on conflict (account, channel) do update set n = $3 where old.n < $3")
                .bind(me).bind(channel.0).bind(n).execute(write.db()).await?;
            if moved.rows_affected() == 0 {
                return Ok((mine, here));
            }
            Ok((mine, write.add(mine, &who.name, None, |_| Change::Read { channel, n }).await?))
        }
    }
}

/// Whether they own it, or `None` if they aren't in it.
async fn member(write: &mut Write, who: &Who, space: Id) -> Result<Option<bool>> {
    let owner = sqlx::query_scalar("select owner = account from members join spaces on id = space where space = $1 and account = $2").bind(space.0).bind(who.account.0).fetch_optional(write.db()).await?;
    Ok(owner)
}

/// Checks that they may be in a channel. True if they own the Space.
async fn in_channel(write: &mut Write, who: &Who, space: Id, channel: Id) -> Result<bool> {
    let owner = member(write, who, space).await?.ok_or(Code::NotFound)?;
    let there: bool = sqlx::query_scalar("select exists (select from channels where id = $1 and space = $2)").bind(channel.0).bind(space.0).fetch_one(write.db()).await?;
    if there { Ok(owner) } else { Err(Code::NotFound.into()) }
}

async fn join(write: &mut Write, who: &Who, space: Id) -> Result<i64> {
    let n = write.add(LogId::Space(space), &who.name, None, |_| Change::MemberJoined { account: who.account, name: who.name.clone() }).await?;
    sqlx::query("insert into members (space, account, since) values ($1, $2, $3)").bind(space.0).bind(who.account.0).bind(n).execute(write.db()).await?;
    write.add(LogId::Account(who.account), &who.name, None, |_| Change::SpaceJoined { space }).await?;
    Ok(n)
}

async fn find(write: &mut Write, id: Id) -> Result<Option<(Id, Stored)>> {
    let channel: Option<Uuid> = sqlx::query_scalar("select channel from messages where id = $1").bind(id.0).fetch_optional(write.db()).await?;
    let Some(channel) = channel else { return Ok(None) };
    let row = sqlx::query_as("select * from messages where id = $1").bind(id.0).fetch_one(write.db()).await?;
    Ok(Some((Id(channel), row)))
}

async fn in_there(write: &mut Write, channel: Id, id: Id) -> Result<Stored> {
    let found = find(write, id).await?.filter(|(there, _)| *there == channel);
    found.map(|(_, row)| row).ok_or_else(|| Code::NotFound.into())
}
