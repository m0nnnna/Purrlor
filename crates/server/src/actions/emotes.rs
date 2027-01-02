//! A Space's own emotes.
use purrlor_protocol::{Change, Code, Emote, Id, LogId, MAX_EMOTE_SIZE, MAX_EMOTES, Permission, Shows, hash_of, is_emote_name, is_hash, shows, Used};

use super::{Doing, Done};
use crate::{error::Result, media, read};

impl Doing<'_> {
    /// Takes the lock and checks that they may look after emotes. Returns the log, its last number and the emotes.
    async fn emotes(&mut self, space: Id) -> Result<(LogId, i64, Vec<Emote>)> {
        let (here, last) = self.enter(space).await?;
        here.need(Permission::EmoteManage, None)?;
        Ok((LogId::Space(space), last, read::emotes(&self.app.config.domain, self.write.db(), space).await?))
    }

    pub(super) async fn emote_add(&mut self, space: Id, id: Id, name: String, media: String, used: Used) -> Done {
        let (log, last, all) = self.emotes(space).await?;
        if let Some(there) = all.iter().find(|emote| emote.id == id) {
            return if there.name == name && hash_of(&there.media) == hash_of(&media) && there.used == used { Ok((log, last)) } else { Err(Code::Conflict.into()) };
        }
        if !is_emote_name(&name) {
            return Err(Code::BadRequest.into());
        }
        if all.len() >= MAX_EMOTES {
            return Err(Code::TooLarge.into());
        }
        if all.iter().any(|emote| emote.name == name) {
            return Err(Code::Conflict.into());
        }
        let hash = Some(hash_of(&media)).filter(|hash| is_hash(hash)).ok_or(Code::NotFound)?;
        let file = media::Sight::new(self.who.account).find(self.app, self.write.db(), hash).await?.ok_or(Code::NotFound)?;
        if shows(&file.kind) != Shows::Picture {
            return Err(Code::BadRequest.into());
        }
        if file.size > MAX_EMOTE_SIZE {
            return Err(Code::TooLarge.into());
        }
        let made = sqlx::query("insert into emotes (id, space, name, media, used) values ($1, $2, $3, $4, $5) on conflict do nothing")
            .bind(id.0).bind(space.0).bind(&name).bind(hash).bind(read::used_as(used)).execute(self.write.db()).await?;
        if made.rows_affected() == 0 {
            return Err(Code::Conflict.into());
        }
        self.note(space, "emote.add", &name, "").await?;
        let media = self.app.media_name(hash);
        self.tell(space, Change::EmoteChanged(Emote { id, name, media, used })).await
    }

    pub(super) async fn emote_rename(&mut self, space: Id, id: Id, name: String, used: Option<Used>) -> Done {
        let (log, last, all) = self.emotes(space).await?;
        let mut emote = all.iter().find(|emote| emote.id == id).cloned().ok_or(Code::NotFound)?;
        let used = used.unwrap_or(emote.used);
        if emote.name == name && emote.used == used {
            return Ok((log, last));
        }
        if !is_emote_name(&name) {
            return Err(Code::BadRequest.into());
        }
        if all.iter().any(|other| other.name == name && other.id != id) {
            return Err(Code::Conflict.into());
        }
        sqlx::query("update emotes set name = $2, used = $3 where id = $1").bind(id.0).bind(&name).bind(read::used_as(used)).execute(self.write.db()).await?;
        self.note(space, "emote.rename", &emote.name, &name).await?;
        (emote.name, emote.used) = (name, used);
        self.tell(space, Change::EmoteChanged(emote)).await
    }

    pub(super) async fn emote_delete(&mut self, space: Id, id: Id) -> Done {
        let (log, last, all) = self.emotes(space).await?;
        let Some(emote) = all.into_iter().find(|emote| emote.id == id) else { return Ok((log, last)) };
        sqlx::query("delete from emotes where id = $1").bind(id.0).execute(self.write.db()).await?;
        self.note(space, "emote.delete", &emote.name, "").await?;
        self.freed.push(purrlor_protocol::hash_of(&emote.media).to_owned());
        self.tell(space, Change::EmoteDeleted { emote: id }).await
    }
}
