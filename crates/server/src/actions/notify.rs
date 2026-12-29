//! What someone has chosen to hear about, and seen: it goes in their own log, so every device agrees.
use purrlor_protocol::{Change, Id, Level, LogId};

use super::{Doing, Done};
use crate::read::Here;

impl Doing<'_> {
    pub(super) async fn notify_level(&mut self, space: Id, channel: Option<Id>, level: Option<Level>) -> Done {
        let (mine, account, at) = (LogId::Account(self.who.account), self.who.account.0, self.write.at);
        let here = Here::find(self.app, self.write.db(), self.who, space, at).await?;
        if let Some(channel) = channel {
            here.channel(self.write.db(), channel).await?;
        }
        let last = self.write.lock(mine).await?;
        let name = level.map(Level::name);
        let changed = match (channel, name) {
            (None, Some(name)) => sqlx::query("insert into space_levels as old (space, account, level) values ($1, $2, $3) on conflict (space, account) do update set level = $3 where old.level <> $3")
                .bind(space.0).bind(account).bind(name).execute(self.write.db()).await?,
            (None, None) => sqlx::query("delete from space_levels where space = $1 and account = $2").bind(space.0).bind(account).execute(self.write.db()).await?,
            (Some(channel), Some(name)) => sqlx::query("insert into channel_levels as old (channel, account, space, level) values ($1, $2, $3, $4) on conflict (channel, account) do update set level = $4 where old.level <> $4")
                .bind(channel.0).bind(account).bind(space.0).bind(name).execute(self.write.db()).await?,
            (Some(channel), None) => sqlx::query("delete from channel_levels where channel = $1 and account = $2").bind(channel.0).bind(account).execute(self.write.db()).await?,
        };
        if changed.rows_affected() == 0 {
            return Ok((mine, last));
        }
        Ok((mine, self.write.add(mine, &self.who.name, None, |_| Change::Level { space, channel, level }).await?))
    }

    pub(super) async fn security_seen(&mut self, n: i64) -> Done {
        let mine = LogId::Account(self.who.account);
        let last = self.write.lock(mine).await?;
        let n = n.clamp(0, last);
        let gone = sqlx::query("delete from security_notes where account = $1 and n <= $2").bind(self.who.account.0).bind(n).execute(self.write.db()).await?;
        if gone.rows_affected() == 0 {
            return Ok((mine, last));
        }
        Ok((mine, self.write.add(mine, &self.who.name, None, |_| Change::SecuritySeen { n }).await?))
    }
}
