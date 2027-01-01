//! What people do about live streams. Going live is not among it: that is when OBS starts sending. See
//! `crate::streams`.
use purrlor_protocol::{MAX_LINE, MAX_MUTE, MAX_TITLE};

use super::*;
use crate::streams::{Job as About, REST, REST_BETWEEN};

#[derive(FromRow)]
struct There {
    account: Uuid,
    ended: Option<i64>,
    ready: bool,
    last: i64,
}

/// It is over, and nobody goes live on that account for a while: OBS would try at once.
async fn end(write: &mut Write, id: Id, account: Uuid, admin: bool) -> Result<()> {
    let at = write.at;
    sqlx::query("update streams set ended = $2 where id = $1").bind(id.0).bind(at).execute(write.db()).await?;
    sqlx::query("insert into stream_setups (account, key, rest, rest_by_admin) values ($1, $1, $2, $3) on conflict (account) do update set rest = $2, rest_by_admin = $3")
        .bind(account).bind(at + REST).bind(admin).execute(write.db()).await?;
    write.streams.push(About::Changed(id));
    Ok(())
}

/// Ends or deletes one from the command line.
pub(crate) async fn by_order(app: &App, id: Id, delete: bool, reason: &str) -> Result<()> {
    let mut write = Write::begin(&app.db).await?;
    let there: Option<There> = sqlx::query_as("select account, ended, ready, last from streams where id = $1 for update").bind(id.0).fetch_optional(write.db()).await?;
    let there = there.ok_or(Code::NotFound)?;
    // The other way round than what is there to do: nothing to end, or not over yet.
    if if delete { there.ended.is_none() || !there.ready } else { there.ended.is_some() } {
        return Err(Code::Conflict.into());
    }
    let mut freed = None;
    if delete {
        freed = sqlx::query_scalar("delete from streams where id = $1 returning cover_hash").bind(id.0).fetch_one(write.db()).await?;
        write.streams.push(About::Changed(id));
    } else {
        end(&mut write, id, there.account, true).await?;
    }
    sqlx::query("insert into server_audit (action, about, reason) values ($1, $2, $3)").bind(if delete { "stream.delete" } else { "stream.end" }).bind(there.account).bind(reason).execute(write.db()).await?;
    write.commit(app).await?;
    media::sweep(app, freed.as_slice()).await
}

impl Doing<'_> {
    /// Holds a stream until this is done.
    async fn stream(&mut self, id: Id) -> Result<Option<There>> {
        if !self.app.has_streams() {
            return Err(Code::NotFound.into());
        }
        Ok(sqlx::query_as("select account, ended, ready, last from streams where id = $1 for update").bind(id.0).fetch_optional(self.write.db()).await?)
    }

    /// Only the streamer and admins of the server, whose doings are noted.
    async fn runs(&mut self, there: &There, action: &str) -> Result<()> {
        if there.account == self.who.account.0 {
            return Ok(());
        }
        if !self.who.admin {
            return Err(Code::Forbidden.into());
        }
        sqlx::query("insert into server_audit (by, action, about) values ($1, $2, $3)").bind(self.who.account.0).bind(action).bind(there.account).execute(self.write.db()).await?;
        Ok(())
    }

    /// Their settings, held until this is done. Whoever has never set anything has the first key.
    async fn stream_setup(&mut self) -> Result<()> {
        if !self.app.has_streams() {
            return Err(Code::NotFound.into());
        }
        sqlx::query("insert into stream_setups (account, key) values ($1, $1) on conflict do nothing").bind(self.who.account.0).execute(self.write.db()).await?;
        sqlx::query("select from stream_setups where account = $1 for update").bind(self.who.account.0).execute(self.write.db()).await?;
        Ok(())
    }

    pub(super) async fn stream_set(&mut self, stream: Option<Id>, title: Option<String>, cover: Option<String>) -> Done {
        if title.as_ref().is_some_and(|title| title.chars().count() > MAX_TITLE) {
            return Err(Code::TooLarge.into());
        }
        let me = self.who.account.0;
        self.stream_setup().await?;
        let title = title.map(|title| embed::html::line(&title, MAX_TITLE));
        let changes = cover.is_some();
        let cover = match cover {
            Some(cover) => self.picture(cover).await?,
            None => None,
        };
        let (hash, cover) = (cover.as_ref().map(|file| file.hash().to_owned()), cover.as_ref().map(encode));
        let one = match stream {
            Some(id) => {
                let there = self.stream(id).await?.ok_or(Code::NotFound)?;
                if there.account != me {
                    return Err(Code::Forbidden.into());
                }
                Some(id.0)
            }
            None => sqlx::query_scalar("select id from streams where account = $1 and ended is null for update").bind(me).fetch_optional(self.write.db()).await?,
        };
        let mut old: Vec<Option<String>> = Vec::new();
        if stream.is_none() {
            old.push(sqlx::query_scalar("select cover_hash from stream_setups where account = $1").bind(me).fetch_one(self.write.db()).await?);
            sqlx::query("update stream_setups set title = coalesce($2, title), cover = case when $3 then $4 else cover end, cover_hash = case when $3 then $5 else cover_hash end where account = $1")
                .bind(me).bind(&title).bind(changes).bind(&cover).bind(&hash).execute(self.write.db()).await?;
        }
        if let Some(id) = one {
            old.push(sqlx::query_scalar("select cover_hash from streams where id = $1").bind(id).fetch_one(self.write.db()).await?);
            sqlx::query("update streams set title = coalesce($2, title), cover = case when $3 then $4 else cover end, cover_hash = case when $3 then $5 else cover_hash end where id = $1")
                .bind(id).bind(&title).bind(changes).bind(&cover).bind(&hash).execute(self.write.db()).await?;
            self.write.streams.push(About::Changed(Id(id)));
        }
        if changes {
            let old = old.into_iter().flatten().filter(|old| Some(old) != hash.as_ref()).collect();
            self.free(old, me).await?;
        }
        self.done().await
    }

    pub(super) async fn stream_key(&mut self, key: Id) -> Done {
        let me = self.who.account.0;
        // The first key's ID is their account's, which anyone may know. It is never made again.
        if key.0 == me {
            return Err(Code::BadRequest.into());
        }
        self.stream_setup().await?;
        let new = sqlx::query("update stream_setups set key = $2 where account = $1 and key <> $2").bind(me).bind(key.0).execute(self.write.db()).await?;
        if new.rows_affected() > 0 {
            self.write.streams.push(About::Cut(self.who.account));
        }
        self.done().await
    }

    pub(super) async fn stream_ready(&mut self) -> Done {
        self.stream_setup().await?;
        let me = self.who.account.0;
        let at = self.write.at;
        let admin: bool = sqlx::query_scalar("select rest_by_admin and coalesce(rest > $2, false) from stream_setups where account = $1").bind(me).bind(at).fetch_one(self.write.db()).await?;
        if admin {
            return Err(Code::Forbidden.into());
        }
        // OBS may still be trying, from before.
        let last: Option<i64> = sqlx::query_scalar("select max(ended) from streams where account = $1").bind(me).fetch_one(self.write.db()).await?;
        let rest = last.map(|last| last + REST_BETWEEN).filter(|rest| *rest > at);
        sqlx::query("update stream_setups set rest = $2, rest_by_admin = false where account = $1").bind(me).bind(rest).execute(self.write.db()).await?;
        self.done().await
    }

    pub(super) async fn stream_end(&mut self, id: Id) -> Done {
        let there = self.stream(id).await?.ok_or(Code::NotFound)?;
        if there.ended.is_some() && (there.account == self.who.account.0 || self.who.admin) {
            return self.done().await;
        }
        self.runs(&there, "stream.end").await?;
        end(self.write, id, there.account, there.account != self.who.account.0).await?;
        self.done().await
    }

    pub(super) async fn stream_delete(&mut self, id: Id) -> Done {
        let Some(there) = self.stream(id).await? else { return self.done().await };
        self.runs(&there, "stream.delete").await?;
        if there.ended.is_none() || !there.ready {
            return Err(Code::Conflict.into());
        }
        let cover: Option<String> = sqlx::query_scalar("delete from streams where id = $1 returning cover_hash").bind(id.0).fetch_one(self.write.db()).await?;
        self.freed.extend(cover);
        self.write.streams.push(About::Changed(id));
        self.done().await
    }

    pub(super) async fn stream_say(&mut self, stream: Id, id: Id, said: String) -> Done {
        if said.chars().count() > MAX_LINE {
            return Err(Code::TooLarge.into());
        }
        let said = embed::html::line(&said, MAX_LINE);
        if said.is_empty() {
            return Err(Code::BadRequest.into());
        }
        let (me, at) = (self.who.account.0, self.write.at);
        let there = self.stream(stream).await?.ok_or(Code::NotFound)?;
        let before: Option<(Uuid, Uuid)> = sqlx::query_as("select stream, account from stream_lines where id = $1").bind(id.0).fetch_optional(self.write.db()).await?;
        if let Some(before) = before {
            // The answer to the first one got lost.
            return if before == (stream.0, me) { self.done().await } else { Err(Code::Conflict.into()) };
        }
        if there.ended.is_some() {
            return Err(Code::Conflict.into());
        }
        if there.account != me && !self.who.admin {
            let muted: bool = sqlx::query_scalar("select exists (select from stream_mutes where streamer = $1 and account = $2 and coalesce(until > $3, true))").bind(there.account).bind(me).bind(at).fetch_one(self.write.db()).await?;
            if muted {
                return Err(Code::Forbidden.into());
            }
        }
        let n = self.stream_counts(stream, there.last).await?;
        let made = sqlx::query("insert into stream_lines (id, stream, n, changed, at, account, text) values ($1, $2, $3, $3, $4, $5, $6) on conflict (id) do nothing")
            .bind(id.0).bind(stream.0).bind(n).bind(at).bind(me).bind(said).execute(self.write.db()).await?;
        if made.rows_affected() == 0 {
            return Err(Code::Conflict.into());
        }
        self.done().await
    }

    /// The next number in a stream's chat, for something that is about to change in it.
    async fn stream_counts(&mut self, stream: Id, last: i64) -> Result<i64> {
        sqlx::query("update streams set last = $2 where id = $1").bind(stream.0).bind(last + 1).execute(self.write.db()).await?;
        self.write.streams.push(About::Said(stream));
        Ok(last + 1)
    }

    pub(super) async fn stream_unsay(&mut self, stream: Id, line: Id) -> Done {
        let there = self.stream(stream).await?.ok_or(Code::NotFound)?;
        let row: Option<(Uuid, bool)> = sqlx::query_as("select account, deleted from stream_lines where id = $1 and stream = $2").bind(line.0).bind(stream.0).fetch_optional(self.write.db()).await?;
        let Some((by, false)) = row else { return self.done().await };
        if by != self.who.account.0 {
            self.runs(&there, "stream.unsay").await?;
        }
        let n = self.stream_counts(stream, there.last).await?;
        sqlx::query("update stream_lines set deleted = true, text = '', changed = $2 where id = $1").bind(line.0).bind(n).execute(self.write.db()).await?;
        self.done().await
    }

    pub(super) async fn stream_mute(&mut self, stream: Id, account: Id, minutes: Option<u32>) -> Done {
        if minutes.is_some_and(|minutes| minutes == 0 || minutes > MAX_MUTE) {
            return Err(Code::BadRequest.into());
        }
        let there = self.stream(stream).await?.ok_or(Code::NotFound)?;
        self.runs(&there, "stream.mute").await?;
        let admin: Option<bool> = sqlx::query_scalar("select admin from accounts where id = $1").bind(account.0).fetch_optional(self.write.db()).await?;
        // Whoever moderates here can't be muted.
        if account.0 == there.account || admin.ok_or(Code::NotFound)? {
            return Err(Code::Forbidden.into());
        }
        let until = minutes.map(|minutes| self.write.at + i64::from(minutes) * 60_000);
        sqlx::query("insert into stream_mutes (streamer, account, until) values ($1, $2, $3) on conflict (streamer, account) do update set until = $3").bind(there.account).bind(account.0).bind(until).execute(self.write.db()).await?;
        let gone = sqlx::query("update stream_lines set deleted = true, text = '', changed = $3 where stream = $1 and account = $2 and not deleted").bind(stream.0).bind(account.0).bind(there.last + 1).execute(self.write.db()).await?;
        if gone.rows_affected() > 0 {
            self.stream_counts(stream, there.last).await?;
        }
        self.done().await
    }

    pub(super) async fn stream_unmute(&mut self, streamer: Id, account: Id) -> Done {
        if streamer != self.who.account && !self.who.admin {
            return Err(Code::Forbidden.into());
        }
        sqlx::query("delete from stream_mutes where streamer = $1 and account = $2").bind(streamer.0).bind(account.0).execute(self.write.db()).await?;
        self.done().await
    }
}
