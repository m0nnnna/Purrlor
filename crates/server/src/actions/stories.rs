//! Stories, and counting who watched a video. `docs/protocol.md`, "Videos, stories and streams".
use purrlor_protocol::{MAX_STORIES, MAX_STORY, Shows};

use super::*;
use crate::{posts::sees, stories::live};

impl Doing<'_> {
    pub(super) async fn story_create(&mut self, id: Id, said: String, file: Option<Box<File>>) -> Done {
        if said.chars().count() > MAX_STORY {
            return Err(Code::TooLarge.into());
        }
        if said.trim().is_empty() && file.is_none() {
            return Err(Code::BadRequest.into());
        }
        let me = self.who.account.0;
        // So that two at once are counted one after the other.
        self.write.lock(LogId::Account(self.who.account)).await?;
        let there: Option<Uuid> = sqlx::query_scalar("select account from stories where id = $1").bind(id.0).fetch_optional(self.write.db()).await?;
        if let Some(by) = there {
            // The answer to the first one got lost.
            return if by == me { self.done().await } else { Err(Code::Conflict.into()) };
        }
        // It lived and was taken away: a late resend doesn't bring it back.
        if self.gone(id).await? {
            return self.done().await;
        }
        let count: i64 = sqlx::query_scalar(concat!("select count(*) from stories s where s.account = $1 and ", live!("s"))).bind(me).fetch_one(self.write.db()).await?;
        if count >= MAX_STORIES {
            return Err(Code::TooLarge.into());
        }
        let file = match file {
            Some(file) => Some(self.files(vec![*file]).await?.pop().ok_or(Code::BadRequest)?),
            None => None,
        };
        if file.as_ref().is_some_and(|file| !matches!(file.shown_as(), Shows::Picture | Shows::Video)) {
            return Err(Code::BadRequest.into());
        }
        let hash = file.as_ref().map(File::hash);
        sqlx::query("insert into stories (id, account, at, text, file, hash) values ($1, $2, $3, $4, $5, $6)")
            .bind(id.0).bind(me).bind(self.write.at).bind(&said).bind(file.as_ref().map(encode)).bind(hash).execute(self.write.db()).await?;
        // From here on the story holds the file, so that nothing opens it once that is over.
        sqlx::query("delete from uploads where account = $1 and hash = $2").bind(me).bind(hash).execute(self.write.db()).await?;
        self.done().await
    }

    /// One's own, or anyone's for an admin of the server.
    pub(super) async fn story_delete(&mut self, id: Id) -> Done {
        let row: Option<(Uuid, Option<String>)> = sqlx::query_as("select account, hash from stories where id = $1 for update").bind(id.0).fetch_optional(self.write.db()).await?;
        let Some((by, hash)) = row else { return self.done().await };
        if by != self.who.account.0 {
            if !self.who.admin {
                return Err(Code::Forbidden.into());
            }
            sqlx::query("insert into server_audit (by, action, about) values ($1, 'story.delete', $2)").bind(self.who.account.0).bind(by).execute(self.write.db()).await?;
        }
        sqlx::query("insert into posts_gone (id) values ($1) on conflict do nothing").bind(id.0).execute(self.write.db()).await?;
        sqlx::query("delete from stories where id = $1").bind(id.0).execute(self.write.db()).await?;
        self.free(hash.into_iter().collect(), by).await?;
        self.done().await
    }

    /// Nothing of one that is over: it goes away with what was seen of it.
    pub(super) async fn story_seen(&mut self, id: Id) -> Done {
        sqlx::query(concat!("insert into stories_seen (story, account) select s.id, $2 from stories s where s.id = $1 and ", live!("s"), " for key share of s on conflict do nothing"))
            .bind(id.0).bind(self.who.account.0).execute(self.write.db()).await?;
        self.done().await
    }

    /// Once per person, video and day. Only who was counted today is kept, to not count them twice.
    pub(super) async fn post_view(&mut self, id: Id) -> Done {
        // Held, so that it isn't deleted or hidden in between, and views of one video go one at a time.
        let video: Option<bool> = sqlx::query_scalar("select title is not null from posts where id = $1 for no key update").bind(id.0).fetch_optional(self.write.db()).await?;
        if video.is_none() || !sees(self.write.db(), self.who.account, id).await? {
            return Err(Code::NotFound.into());
        }
        if video != Some(true) {
            return Err(Code::BadRequest.into());
        }
        let day = (self.write.at / (24 * 60 * 60 * 1000)) as i32;
        let new = sqlx::query("insert into post_views (post, account, day) values ($1, $2, $3) on conflict do nothing").bind(id.0).bind(self.who.account.0).bind(day).execute(self.write.db()).await?;
        if new.rows_affected() > 0 {
            sqlx::query("update posts set views = views + 1 where id = $1").bind(id.0).execute(self.write.db()).await?;
        }
        self.done().await
    }
}
