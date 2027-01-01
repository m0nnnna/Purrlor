//! What is not safe for work, and posts that moderators hide. `docs/protocol.md`, "Not safe for work".
use super::*;
use purrlor_protocol::{MAX_NSFW, Nsfw, Reported};

impl Doing<'_> {
    pub(super) async fn nsfw_mark(&mut self, about: Reported, nsfw: bool) -> Done {
        match about {
            Reported::Message { space, channel, message } => self.message_nsfw(space, channel, message, nsfw).await,
            Reported::Post { post } => self.post_nsfw(post, nsfw).await,
            Reported::Comment { post, comment } => self.comment_nsfw(post, comment, nsfw).await,
            _ => Err(Code::BadRequest.into()),
        }
    }

    async fn message_nsfw(&mut self, space: Id, channel: Id, id: Id, nsfw: bool) -> Done {
        let (here, there, message) = self.there(space, channel, id).await?;
        if here.space.dm.is_some() {
            return Err(Code::BadRequest.into());
        }
        let (mine, moderates, marks) = (message.by == self.who.name, here.can(Permission::MessageDelete, Some(&there)), &message.marks);
        if !moderates && (!mine || (marks.nsfw_forced && !nsfw)) {
            return Err(Code::Forbidden.into());
        }
        let was = Nsfw::of(marks.nsfw, marks.nsfw_forced, marks.nsfw_own);
        let new = was.after(nsfw, mine);
        if new == was {
            return Ok((LogId::Space(space), message.changed));
        }
        if !mine {
            self.note(space, if nsfw { "message.nsfw" } else { "message.nsfw_off" }, &message.by, &there.name).await?;
        }
        let (nsfw, forced, own) = new.fields();
        self.mark(space, channel, message, Change::MessageNsfw { id, nsfw, forced, own }).await
    }

    /// Covers something for this person, or no more. Whether it is there isn't said: they had it from somewhere.
    pub(super) async fn nsfw_mine(&mut self, id: Id, nsfw: bool) -> Done {
        let (mine, me) = (LogId::Account(self.who.account), self.who.account.0);
        let last = self.write.lock(mine).await?;
        let changed = if nsfw {
            let count: i64 = sqlx::query_scalar("select count(*) from nsfw_mine where account = $1").bind(me).fetch_one(self.write.db()).await?;
            if count >= MAX_NSFW {
                return Err(Code::TooLarge.into());
            }
            let at = self.write.at;
            sqlx::query("insert into nsfw_mine (account, id, at) values ($1, $2, $3) on conflict do nothing").bind(me).bind(id.0).bind(at).execute(self.write.db()).await?
        } else {
            sqlx::query("delete from nsfw_mine where account = $1 and id = $2").bind(me).bind(id.0).execute(self.write.db()).await?
        };
        if changed.rows_affected() == 0 {
            return Ok((mine, last));
        }
        Ok((mine, self.write.add(mine, &self.who.name, None, |_| Change::NsfwMine { id, nsfw }).await?))
    }
}
