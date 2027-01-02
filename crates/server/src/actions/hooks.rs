//! Making webhooks, changing and deleting them. What comes in through one is in `crate::hooks`.
use super::*;
use purrlor_protocol::{MAX_HOOK_NAME, MAX_WEBHOOKS};

/// What a webhook is called.
fn called(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > MAX_HOOK_NAME { Err(Code::BadRequest.into()) } else { Ok(name) }
}

impl Doing<'_> {
    /// Takes the lock and checks that they may look after the channel.
    async fn hooks(&mut self, space: Id, channel: Id) -> Result<((LogId, i64), purrlor_protocol::Channel)> {
        let (here, last) = self.enter(space).await?;
        let there = here.channel(self.write.db(), channel).await?;
        here.need(Permission::ChannelManage, Some(&there))?;
        // Nothing but its people writes in a DM, and what comes in here isn't encrypted.
        if here.space.dm.is_some() || there.kind == Kind::Category {
            return Err(Code::BadRequest.into());
        }
        Ok(((LogId::Space(space), last), there))
    }

    pub(super) async fn webhook_create(&mut self, space: Id, channel: Id, id: Id, name: String, icon: Option<String>, token: &[u8]) -> Done {
        let (done, there) = self.hooks(space, channel).await?;
        let name = called(&name)?;
        if token.len() != 32 {
            return Err(Code::BadRequest.into());
        }
        let before: Option<(Uuid, Vec<u8>)> = sqlx::query_as("select channel, token from webhooks where id = $1").bind(id.0).fetch_optional(self.write.db()).await?;
        if let Some((of, with)) = before {
            return if of == channel.0 && with == token { Ok(done) } else { Err(Code::Conflict.into()) };
        }
        let count: i64 = sqlx::query_scalar("select count(*) from webhooks where channel = $1").bind(channel.0).fetch_one(self.write.db()).await?;
        if count >= MAX_WEBHOOKS {
            return Err(Code::TooLarge.into());
        }
        let icon = self.picture(icon.unwrap_or_default()).await?;
        let at = self.write.at;
        sqlx::query("insert into webhooks (id, channel, name, icon, token, made_by, at) values ($1, $2, $3, $4, $5, $6, $7)")
            .bind(id.0).bind(channel.0).bind(name).bind(icon.as_ref().map(File::hash)).bind(token).bind(self.who.account.0).bind(at).execute(self.write.db()).await?;
        self.note(space, "webhook.create", name, &there.name).await?;
        Ok(done)
    }

    pub(super) async fn webhook_change(&mut self, space: Id, channel: Id, id: Id, name: Option<String>, icon: Option<String>) -> Done {
        let (done, there) = self.hooks(space, channel).await?;
        let before: Option<(String, Option<String>)> = sqlx::query_as("select name, icon from webhooks where id = $1 and channel = $2").bind(id.0).bind(channel.0).fetch_optional(self.write.db()).await?;
        let (was, had) = before.ok_or(Code::NotFound)?;
        let name = name.as_deref().map(called).transpose()?.unwrap_or(&was);
        let has = match icon {
            Some(icon) => self.picture(icon).await?.map(|file| file.hash().to_owned()),
            None => had.clone(),
        };
        if (name, &has) == (&was, &had) {
            return Ok(done);
        }
        sqlx::query("update webhooks set name = $2, icon = $3 where id = $1").bind(id.0).bind(name).bind(&has).execute(self.write.db()).await?;
        self.freed.extend(had.filter(|had| Some(had) != has.as_ref()));
        self.note(space, "webhook.change", name, &there.name).await?;
        Ok(done)
    }

    pub(super) async fn webhook_delete(&mut self, space: Id, channel: Id, id: Id) -> Done {
        let (done, there) = self.hooks(space, channel).await?;
        let gone: Option<(String, Option<String>)> = sqlx::query_as("delete from webhooks where id = $1 and channel = $2 returning name, icon").bind(id.0).bind(channel.0).fetch_optional(self.write.db()).await?;
        if let Some((name, icon)) = gone {
            self.freed.extend(icon);
            self.note(space, "webhook.delete", &name, &there.name).await?;
        }
        Ok(done)
    }
}
