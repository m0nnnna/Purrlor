//! What people do to messages: react, pin, vote. All of it is kept with the message.
use super::*;
use purrlor_protocol::{Channel, MAX_MARKS, MAX_PINS, MAX_REACTIONS, is_reaction};

/// Stores what an event made of a message that it isn't itself about: its marks and nothing else.
pub async fn keep_marks(db: &mut sqlx::PgConnection, message: &Message) -> Result<()> {
    sqlx::query("update messages set changed = $2, marks = $3, pinned = $4, replied = $5 where id = $1")
        .bind(message.id.0).bind(message.changed).bind(marks(message)).bind(message.marks.pinned).bind(message.marks.replies.map(|replies| replies.at)).execute(db).await?;
    Ok(())
}

pub fn marks(message: &Message) -> Option<Vec<u8>> {
    (!message.marks.is_empty()).then(|| encode(&message.marks))
}

impl Doing<'_> {
    /// A message they can see, and its channel.
    pub(super) async fn there(&mut self, space: Id, channel: Id, id: Id) -> Result<(Here, Channel, Message)> {
        let (here, _) = self.enter(space).await?;
        let there = here.channel(self.write.db(), channel).await?;
        let row = in_there(self.write, channel, id).await?;
        let floor = read::floor(self.write.db(), &here.space, self.who.account).await?;
        if row.deleted || row.n <= floor {
            return Err(Code::NotFound.into());
        }
        Ok((here, there, row.into()))
    }

    pub(super) async fn mark(&mut self, space: Id, channel: Id, mut message: Message, change: Change) -> Done {
        let (log, at) = (LogId::Space(space), self.write.at);
        let n = self.write.add(log, &self.who.name, Some(channel), |_| change.clone()).await?;
        message.follow(n, at, &self.who.name, &change);
        keep_marks(self.write.db(), &message).await?;
        Ok((log, n))
    }

    pub(super) async fn message_react(&mut self, space: Id, channel: Id, id: Id, what: String, on: bool) -> Done {
        if !is_reaction(&what) {
            return Err(Code::BadRequest.into());
        }
        let (here, there, message) = self.there(space, channel, id).await?;
        if message.marks.has(&what, &self.who.name) == on {
            return Ok((LogId::Space(space), message.changed));
        }
        if on {
            here.need(Permission::MessageReact, Some(&there))?;
            let new = message.marks.reactions.iter().all(|reaction| reaction.what != what);
            if message.marks.count() >= MAX_MARKS || (new && message.marks.reactions.len() >= MAX_REACTIONS) {
                return Err(Code::TooLarge.into());
            }
            if let Some(name) = what.strip_prefix(':') {
                let known: bool = sqlx::query_scalar("select exists (select from emotes where space = $1 and name = $2) or exists (select from server_emotes where name = $2 and not hidden)").bind(space.0).bind(name.trim_end_matches(':')).fetch_one(self.write.db()).await?;
                // One that others reacted with stays, also when the emote is gone.
                if new && !known {
                    return Err(Code::NotFound.into());
                }
            }
        }
        self.mark(space, channel, message, Change::MessageReacted { id, what, on }).await
    }

    pub(super) async fn message_pin(&mut self, space: Id, channel: Id, id: Id, pinned: bool) -> Done {
        let (here, there, message) = self.there(space, channel, id).await?;
        here.need(Permission::MessagePin, Some(&there))?;
        if message.marks.pinned == pinned {
            return Ok((LogId::Space(space), message.changed));
        }
        if pinned {
            let count: i64 = sqlx::query_scalar("select count(*) from messages where channel = $1 and pinned").bind(channel.0).fetch_one(self.write.db()).await?;
            if count >= MAX_PINS {
                return Err(Code::TooLarge.into());
            }
        }
        if here.space.dm.is_none() {
            self.note(space, if pinned { "message.pin" } else { "message.unpin" }, &message.by, &there.name).await?;
        }
        self.mark(space, channel, message, Change::MessagePinned { id, pinned }).await
    }

    pub(super) async fn poll_vote(&mut self, space: Id, channel: Id, id: Id, mut options: Vec<u32>) -> Done {
        let (here, there, message) = self.there(space, channel, id).await?;
        let poll = message.marks.poll.as_ref().ok_or(Code::BadRequest)?;
        options.sort_unstable();
        options.dedup();
        if options.len() > poll.most as usize || options.iter().any(|at| *at as usize >= poll.options.len()) {
            return Err(Code::BadRequest.into());
        }
        let before = poll.of(&self.who.name);
        if before == options {
            return Ok((LogId::Space(space), message.changed));
        }
        if poll.ended {
            return Err(Code::Forbidden.into());
        }
        // Voting is a way of answering, for who may do no more than react too.
        here.need(Permission::MessageReact, Some(&there))?;
        if message.marks.count() - before.len() + options.len() > MAX_MARKS {
            return Err(Code::TooLarge.into());
        }
        self.mark(space, channel, message, Change::PollVoted { id, options }).await
    }

    pub(super) async fn poll_end(&mut self, space: Id, channel: Id, id: Id) -> Done {
        let (here, there, message) = self.there(space, channel, id).await?;
        let ended = message.marks.poll.as_ref().ok_or(Code::BadRequest)?.ended;
        if message.by != self.who.name {
            here.need(Permission::MessageDelete, Some(&there))?;
        }
        if ended {
            return Ok((LogId::Space(space), message.changed));
        }
        self.mark(space, channel, message, Change::PollEnded { id }).await
    }

    /// Notes at the message whose thread this is about that something came or went.
    pub(super) async fn in_thread(&mut self, root: Id, n: i64, change: &Change) -> Result<()> {
        let at = self.write.at;
        if let Some((_, row)) = find(self.write, root).await? {
            let mut root = Message::from(row);
            if root.follow(n, at, &self.who.name, change) {
                keep_marks(self.write.db(), &root).await?;
            }
        }
        Ok(())
    }
}
