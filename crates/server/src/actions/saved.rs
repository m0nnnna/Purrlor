//! Messages someone keeps a list of for themselves. `docs/protocol.md`, "Saved messages".
use super::*;
use purrlor_protocol::MAX_SAVED;

impl Doing<'_> {
    /// Whether the message is there isn't said: the list shows only what they can see.
    pub(super) async fn message_save(&mut self, space: Id, channel: Id, message: Id, saved: bool) -> Done {
        let (mine, me) = (LogId::Account(self.who.account), self.who.account.0);
        let last = self.write.lock(mine).await?;
        let changed = if saved {
            let count: i64 = sqlx::query_scalar("select count(*) from saved where account = $1").bind(me).fetch_one(self.write.db()).await?;
            if count >= MAX_SAVED {
                return Err(Code::TooLarge.into());
            }
            let at = self.write.at;
            sqlx::query("insert into saved (account, message, space, channel, at) values ($1, $2, $3, $4, $5) on conflict do nothing").bind(me).bind(message.0).bind(space.0).bind(channel.0).bind(at).execute(self.write.db()).await?
        } else {
            sqlx::query("delete from saved where account = $1 and message = $2").bind(me).bind(message.0).execute(self.write.db()).await?
        };
        if changed.rows_affected() == 0 {
            return Ok((mine, last));
        }
        Ok((mine, self.write.add(mine, &self.who.name, None, |_| Change::MessageSaved { message, saved }).await?))
    }
}
