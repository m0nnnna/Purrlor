//! Reading for a connection: where a log is, what a Space looks like now, pages of messages.
use std::{collections::BTreeMap, sync::Arc};

use purrlor_protocol::{Account, Channel, Counts, Event, Id, LogId, MAX_JOIN, Message, PAGE, Snapshot, Space, decode};
use sqlx::{PgConnection, PgPool, Postgres, Transaction, types::Uuid};

use crate::{actions::Stored, auth::sessions::Who, error::{Error, Result}, hub::Entry};

/// Text in one answer, in bytes. The rest of a frame's megabyte is room for everything around it.
pub const FITS: usize = 600 * 1024;

/// A view of the database that doesn't change while it is read.
pub async fn still(pool: &PgPool) -> Result<Transaction<'static, Postgres>> {
    Ok(pool.begin_with("begin isolation level repeatable read read only").await?)
}

pub struct Place {
    pub epoch: i32,
    pub last: i64,
    pub first: i64,
}

pub async fn place(db: &mut PgConnection, log: LogId) -> Result<Option<Place>> {
    let row: Option<(i32, i64, i64)> = sqlx::query_as("select epoch, last, first from logs where id = $1").bind(log.to_string()).fetch_optional(db).await?;
    Ok(row.map(|(epoch, last, first)| Place { epoch, last, first }))
}

type EventRow = (i64, i64, String, Option<Uuid>, String, Vec<u8>);

/// A log's events after one number up to another. `about` leaves messages out.
pub async fn events(db: &mut PgConnection, log: LogId, after: i64, to: i64, about: bool) -> Result<Vec<Arc<Entry>>> {
    let rows: Vec<EventRow> = sqlx::query_as("select n, at, by, channel, kind, data from events where log = $1 and n > $2 and n <= $3 and (not $4 or channel is null) order by n")
        .bind(log.to_string()).bind(after).bind(to).bind(about).fetch_all(db).await?;
    let read = |(n, at, by, channel, kind, data): EventRow| {
        let data = decode(&data).map_err(|error| Error::ours(format!("event {n} of {log} doesn't read: {error}")))?;
        Ok(Arc::new(Entry::from(Event { n, at, by, channel: channel.map(Id), kind, data })))
    };
    rows.into_iter().map(read).collect()
}

pub async fn spaces(db: &mut PgConnection, account: Id) -> Result<Vec<Id>> {
    let ids: Vec<Uuid> = sqlx::query_scalar("select space from members where account = $1 order by space").bind(account.0).fetch_all(db).await?;
    Ok(ids.into_iter().map(Id).collect())
}

pub fn account(who: &Who, spaces: &[Id]) -> Snapshot {
    Snapshot::Account { account: Account { id: who.account, name: who.name.clone() }, spaces: spaces.to_vec() }
}

pub async fn space(db: &mut PgConnection, space: Id, counts: &BTreeMap<Id, Counts>) -> Result<Snapshot> {
    let name: String = sqlx::query_scalar("select name from spaces where id = $1").bind(space.0).fetch_one(&mut *db).await?;
    let channels: Vec<(Uuid, String)> = sqlx::query_as("select id, name from channels where space = $1 order by position, id").bind(space.0).fetch_all(db).await?;
    let channels = channels.into_iter().map(|(id, name)| Channel { id: Id(id), name }).collect();
    Ok(Snapshot::Space { space: Space { id: space, name }, channels, counts: counts.clone() })
}

/// Badges for a Space's channels, or for one of them, as of a number in its log. Empty for someone who
/// isn't in the Space.
pub async fn counts(db: &mut PgConnection, who: &Who, space: Id, channel: Option<Id>, at: i64) -> Result<BTreeMap<Id, Counts>> {
    let rows: Vec<(Uuid, i64, i64, i64)> = sqlx::query_as(
        "select c.id, r.n, (select coalesce(max(n), 0) from messages where channel = c.id and n <= $4),
            (select count(*) from (select from messages where channel = c.id and n > r.n and n <= $4 and by <> $5 and not deleted limit 100) unread)
         from channels c join members m on m.space = c.space and m.account = $2
         cross join lateral (select greatest(m.since, (select n from read_markers where account = m.account and channel = c.id)) as n) r
         where c.space = $1 and ($3::uuid is null or c.id = $3)",
    ).bind(space.0).bind(who.account.0).bind(channel.map(|id| id.0)).bind(at).bind(&who.name).fetch_all(db).await?;
    Ok(rows.into_iter().map(|(id, read, last, unread)| (Id(id), Counts { unread, read, last })).collect())
}

/// Keeps as many as fit in a frame, newest first, and says whether that was all.
fn fit(newest_first: Vec<Stored>, most: usize) -> (Vec<Message>, bool) {
    let (all, mut size) = (newest_first.len(), 0);
    let mut kept: Vec<Message> = newest_first.into_iter().take(most).map_while(|row| {
        size += row.text.len();
        (size <= FITS).then(|| row.into())
    }).collect();
    let whole = kept.len() == all;
    kept.reverse();
    (kept, whole)
}

/// What an app needs to have a channel whole, oldest first. False if there is a hole before them.
pub async fn opened(db: &mut PgConnection, channel: Id, have: i64) -> Result<(Vec<Message>, bool)> {
    let rows: Vec<Stored> = sqlx::query_as("select * from messages where channel = $1 and changed > $2 order by n desc limit $3").bind(channel.0).bind(have).bind(MAX_JOIN + 1).fetch_all(&mut *db).await?;
    if rows.len() as i64 <= MAX_JOIN && let (messages, true) = fit(rows, usize::MAX) {
        return Ok((messages, true));
    }
    let rows: Vec<Stored> = sqlx::query_as("select * from messages where channel = $1 order by n desc limit $2").bind(channel.0).bind(PAGE).fetch_all(db).await?;
    Ok((fit(rows, usize::MAX).0, false))
}

/// A page of messages before a number, oldest first. True if nothing comes before them.
pub async fn history(db: &mut PgConnection, channel: Id, before: i64) -> Result<(Vec<Message>, bool)> {
    let rows: Vec<Stored> = sqlx::query_as("select * from messages where channel = $1 and n < $2 order by n desc limit $3").bind(channel.0).bind(before).bind(PAGE + 1).fetch_all(db).await?;
    Ok(fit(rows, PAGE as usize))
}
