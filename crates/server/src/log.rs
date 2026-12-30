//! Writing to logs.
use std::time::{SystemTime, UNIX_EPOCH};

use purrlor_protocol::{Change, Code, Event, Id, LogId, encode};
use sqlx::{PgConnection, PgPool, Postgres, Transaction};

use crate::{App, error::{Error, Result}, notify::Job, streams, voice};

/// Events are kept for this long. An app that was away longer gets snapshots.
const KEEP_DAYS: i64 = 30;
/// And what happened to someone's posts for this long.
const KEEP_ACTIVITY: i64 = 90;

/// Milliseconds since 1970.
pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_millis() as i64)
}

/// A change and the events that describe it: both are stored or neither is.
///
/// Someone writing to a Space's log and an account's takes the Space's first, always, so that two of them
/// can't each wait for the other.
pub struct Write {
    tx: Transaction<'static, Postgres>,
    events: Vec<(LogId, Event)>,
    /// What to notify about once this is stored.
    pub jobs: Vec<Job>,
    /// Calls to look at once this is stored, apart from those its events are about.
    pub rooms: Vec<voice::Job>,
    /// What changed about live streams.
    pub streams: Vec<streams::Job>,
    pub at: i64,
}

impl Write {
    pub async fn begin(pool: &PgPool) -> Result<Self> {
        Ok(Self { tx: pool.begin().await?, events: Vec::new(), jobs: Vec::new(), rooms: Vec::new(), streams: Vec::new(), at: now() })
    }

    pub fn db(&mut self) -> &mut PgConnection {
        &mut self.tx
    }

    /// Makes an empty log. False if there is one.
    pub async fn create(&mut self, log: LogId) -> Result<bool> {
        let made = sqlx::query("insert into logs (id) values ($1) on conflict do nothing").bind(log.to_string()).execute(self.db()).await?;
        Ok(made.rows_affected() == 1)
    }

    /// Waits for this log's turn. What is read after this stays true until the write is done. Returns the
    /// log's last number.
    pub async fn lock(&mut self, log: LogId) -> Result<i64> {
        let last = sqlx::query_scalar("select last from logs where id = $1 for update").bind(log.to_string()).fetch_optional(self.db()).await?;
        last.ok_or_else(|| Code::NotFound.into())
    }

    /// Adds an event to a log. `change` is given its number.
    pub async fn add(&mut self, log: LogId, by: &str, channel: Option<Id>, change: impl FnOnce(i64) -> Change) -> Result<i64> {
        let n: i64 = sqlx::query_scalar("update logs set last = last + 1 where id = $1 returning last").bind(log.to_string()).fetch_one(self.db()).await?;
        let change = change(n);
        if change.shapes() {
            sqlx::query("update logs set shaped = last where id = $1").bind(log.to_string()).execute(self.db()).await?;
        }
        let message = match &change {
            Change::MessageNew(message) | Change::MessageEdited(message) => Some(message.id.0),
            Change::MessageEmbeds { id, .. } => Some(id.0),
            _ => None,
        };
        let (kind, data) = change.parts();
        let event = Event { n, at: self.at, by: by.into(), channel, kind, data };
        sqlx::query("insert into events (log, n, at, by, channel, message, kind, data) values ($1, $2, $3, $4, $5, $6, $7, $8)")
            .bind(log.to_string()).bind(n).bind(event.at).bind(&event.by).bind(channel.map(|id| id.0)).bind(message)
            .bind(&event.kind).bind(encode(&event.data)).execute(self.db()).await?;
        self.events.push((log, event));
        Ok(n)
    }

    /// Notes something in a Space's audit log.
    pub async fn note(&mut self, space: Id, by: &str, action: &str, about: &str, detail: &str) -> Result<()> {
        let at = self.at;
        sqlx::query("insert into space_audit (space, at, by, action, about, detail) values ($1, $2, $3, $4, $5, $6)")
            .bind(space.0).bind(at).bind(by).bind(action).bind(about).bind(detail).execute(self.db()).await?;
        Ok(())
    }

    /// Stores it all, then tells whoever is connected.
    pub async fn commit(self, app: &App) -> Result<()> {
        let app = app.clone();
        // A task of its own, so that a visitor hanging up can't come between the two.
        let done = tokio::spawn(async move {
            self.tx.commit().await?;
            for job in self.rooms.into_iter().chain(self.events.iter().filter_map(|(log, event)| voice::Job::after(*log, event))) {
                app.voice.tell(job);
            }
            for (log, event) in self.events {
                app.hub.publish(log, event);
            }
            for job in self.jobs {
                app.notifier.tell(job);
            }
            for job in self.streams {
                streams::tell(&app, job);
            }
            Ok(())
        });
        done.await.map_err(Error::ours)?
    }
}

/// Drops events that are too old, and invites and timeouts that are over. Messages and the rest are in
/// their own tables and stay.
pub async fn drop_old(pool: &PgPool) -> sqlx::Result<u64> {
    let mut tx = pool.begin().await?;
    let before = now() - KEEP_DAYS * 24 * 60 * 60 * 1000;
    // First where each log now starts, so nobody catches up from events that are gone.
    sqlx::query("update logs set first = old.n + 1 from (select log, max(n) as n from events where at < $1 group by log) old where logs.id = old.log and logs.first <= old.n")
        .bind(before).execute(&mut *tx).await?;
    sqlx::query("delete from invites where until < $1 or used >= uses").bind(now()).execute(&mut *tx).await?;
    sqlx::query("delete from timeouts where until < $1").bind(now()).execute(&mut *tx).await?;
    sqlx::query("delete from posts_gone where at < now() - make_interval(days => $1)").bind(KEEP_DAYS as i32).execute(&mut *tx).await?;
    sqlx::query("delete from activity where at < $1").bind(now() - KEEP_ACTIVITY * 24 * 60 * 60 * 1000).execute(&mut *tx).await?;
    let dropped = sqlx::query("delete from events using logs where logs.id = events.log and events.n < logs.first").execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(dropped.rows_affected())
}

/// For after a backup is put back: numbers handed out since that backup now mean something else, so every
/// app is made to start its copy of each log again.
pub async fn restored(pool: &PgPool) -> sqlx::Result<u64> {
    Ok(sqlx::query("update logs set epoch = epoch + 1").execute(pool).await?.rows_affected())
}
