//! What someone has chosen to hear about, and seen: it goes in their own log, so every device agrees.
use purrlor_protocol::{Change, Code, FeedPicture, Hearing, Id, Level, LogId, MAX_DIM, MAX_KEYWORD, MAX_KEYWORDS, Shows, hash_of, is_hash, shows};

use super::{Doing, Done};
use crate::{media, read::Here};

impl Doing<'_> {
    /// The picture behind their own feeds. Nobody else can fetch it because of that.
    pub(super) async fn feed_picture(&mut self, picture: Option<FeedPicture>) -> Done {
        let me = self.who.account;
        let old: Option<String> = sqlx::query_scalar("delete from feed_pictures where account = $1 returning hash").bind(me.0).fetch_optional(self.write.db()).await?;
        self.freed.extend(old);
        if let Some(FeedPicture { media, dim }) = picture {
            let hash = Some(hash_of(&media)).filter(|hash| is_hash(hash)).ok_or(Code::NotFound)?;
            let file = media::Sight::new(me).find(self.app, self.write.db(), hash).await?.ok_or(Code::NotFound)?;
            if dim > MAX_DIM || shows(&file.kind) != Shows::Picture {
                return Err(Code::BadRequest.into());
            }
            sqlx::query("insert into feed_pictures (account, hash, dim) values ($1, $2, $3)").bind(me.0).bind(hash).bind(i16::from(dim)).execute(self.write.db()).await?;
        }
        self.done().await
    }

    /// It is in no log: only the server goes by it.
    pub(super) async fn hearing_set(&mut self, hearing: Hearing) -> Done {
        let mut words: Vec<String> = Vec::new();
        for word in &hearing.words {
            let word = word.split_whitespace().collect::<Vec<_>>().join(" ");
            // One that is nothing but wildcards would be every message.
            if word.chars().count() > MAX_KEYWORD || word.chars().any(char::is_control) || word.chars().all(|c| matches!(c, '*' | '?' | ' ')) {
                return Err(Code::BadRequest.into());
            }
            if !words.iter().any(|other| other.to_lowercase() == word.to_lowercase()) {
                words.push(word);
            }
        }
        if words.len() > MAX_KEYWORDS {
            return Err(Code::TooLarge.into());
        }
        sqlx::query("insert into hearing (account, likes, comments, follows, words) values ($1, $2, $3, $4, $5) on conflict (account) do update set likes = $2, comments = $3, follows = $4, words = $5")
            .bind(self.who.account.0).bind(hearing.likes).bind(hearing.comments).bind(hearing.follows).bind(words).execute(self.write.db()).await?;
        self.done().await
    }

    /// Only their own list: whoever else is in it isn't told, and nothing is deleted.
    pub(super) async fn dm_away(&mut self, space: Id, n: i64) -> Done {
        let (mine, account, at) = (LogId::Account(self.who.account), self.who.account.0, self.write.at);
        if Here::find(self.app, self.write.db(), self.who, space, at).await?.space.dm.is_none() {
            return Err(Code::BadRequest.into());
        }
        let last = self.write.lock(mine).await?;
        let changed = sqlx::query("insert into dm_away as old (space, account, n) values ($1, $2, $3) on conflict (space, account) do update set n = $3 where old.n < $3")
            .bind(space.0).bind(account).bind(n).execute(self.write.db()).await?;
        if changed.rows_affected() == 0 {
            return Ok((mine, last));
        }
        Ok((mine, self.write.add(mine, &self.who.name, None, |_| Change::DmAway { space, n }).await?))
    }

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
