//! What someone brings from the old server themselves (`docs/importing.md`): pieces that only they can open.
use super::*;
use purrlor_protocol::{ByteBuf, MAX_OLD, MOST_OLD};

impl Doing<'_> {
    pub(super) async fn old_keep(&mut self, id: Id, sealed: ByteBuf, files: Vec<String>) -> Done {
        if files.len() > 1000 || (sealed.is_empty() && !files.is_empty()) {
            return Err(Code::BadRequest.into());
        }
        if sealed.is_empty() {
            return self.old_gone(id).await;
        }
        if sealed.len() > MAX_OLD {
            return Err(Code::TooLarge.into());
        }
        let (mine, account) = (LogId::Account(self.who.account), self.who.account.0);
        let last = self.write.lock(mine).await?;
        let keys: bool = sqlx::query_scalar("select exists (select from account_keys where account = $1)").bind(account).fetch_one(self.write.db()).await?;
        if !keys {
            return Err(Code::Conflict.into());
        }
        let (count, there): (i64, bool) = sqlx::query_as("select count(*), coalesce(bool_or(id = $2), false) from old_messages where account = $1").bind(account).bind(id.0).fetch_one(self.write.db()).await?;
        if count >= MOST_OLD as i64 && !there {
            return Err(Code::TooLarge.into());
        }
        let asked = files.into_iter().map(|media| File { media, ..File::default() }).collect();
        let files = self.files(asked).await?;
        sqlx::query("insert into old_messages (account, id, sealed) values ($1, $2, $3) on conflict (account, id) do update set sealed = $3").bind(account).bind(id.0).bind(&sealed[..]).execute(self.write.db()).await?;
        let before: Vec<String> = sqlx::query_scalar("delete from old_message_files where account = $1 and message = $2 returning hash").bind(account).bind(id.0).fetch_all(self.write.db()).await?;
        for file in &files {
            sqlx::query("insert into old_message_files (account, message, hash) values ($1, $2, $3) on conflict do nothing").bind(account).bind(id.0).bind(file.hash()).execute(self.write.db()).await?;
        }
        self.freed.extend(before);
        // Their other devices only have to know that there is something.
        if count == 0 { self.keys_changed().await } else { Ok((mine, last)) }
    }

    /// Lets one piece go, or none if it isn't there.
    async fn old_gone(&mut self, id: Id) -> Done {
        let (mine, account) = (LogId::Account(self.who.account), self.who.account.0);
        let last = self.write.lock(mine).await?;
        let files: Vec<String> = sqlx::query_scalar("delete from old_message_files where account = $1 and message = $2 returning hash").bind(account).bind(id.0).fetch_all(self.write.db()).await?;
        self.freed.extend(files);
        let gone = sqlx::query("delete from old_messages where account = $1 and id = $2").bind(account).bind(id.0).execute(self.write.db()).await?;
        let left: bool = sqlx::query_scalar("select exists (select from old_messages where account = $1)").bind(account).fetch_one(self.write.db()).await?;
        if gone.rows_affected() > 0 && !left { self.keys_changed().await } else { Ok((mine, last)) }
    }

    pub(super) async fn old_drop(&mut self) -> Done {
        let (mine, account) = (LogId::Account(self.who.account), self.who.account.0);
        let last = self.write.lock(mine).await?;
        let files: Vec<String> = sqlx::query_scalar("delete from old_message_files where account = $1 returning hash").bind(account).fetch_all(self.write.db()).await?;
        self.freed.extend(files);
        let gone = sqlx::query("delete from old_messages where account = $1").bind(account).execute(self.write.db()).await?;
        if gone.rows_affected() > 0 { self.keys_changed().await } else { Ok((mine, last)) }
    }
}
