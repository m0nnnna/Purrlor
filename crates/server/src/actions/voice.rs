//! Moderating voice channels, and what people in them say about themselves.
use purrlor_protocol::InCall;

use super::*;
use crate::voice::Job;

impl Doing<'_> {
    pub(super) async fn voice_mute(&mut self, space: Id, account: Id, muted: bool) -> Done {
        let (here, last) = self.enter(space).await?;
        here.need(Permission::VoiceMute, None)?;
        let mut member = self.beneath(&here, account, false).await?.ok_or(Code::NotFound)?;
        if member.muted == muted {
            return Ok((LogId::Space(space), last));
        }
        member.muted = muted;
        let change = if muted { "insert into voice_mutes (space, account) values ($1, $2)" } else { "delete from voice_mutes where space = $1 and account = $2" };
        sqlx::query(change).bind(space.0).bind(account.0).execute(self.write.db()).await?;
        self.note(space, if muted { "voice.mute" } else { "voice.unmute" }, &member.name, "").await?;
        self.member_changed(space, member).await
    }

    /// To another channel, which their own app then does, or out of the call.
    pub(super) async fn voice_move(&mut self, space: Id, account: Id, to: Option<Id>) -> Done {
        let (here, last) = self.enter(space).await?;
        let from: Option<Uuid> = sqlx::query_scalar("select channel from calls where space = $1 and account = $2").bind(space.0).bind(account.0).fetch_optional(self.write.db()).await?;
        let from = here.channel(self.write.db(), Id(from.ok_or(Code::NotFound)?)).await?;
        here.need(Permission::VoiceMove, Some(&from))?;
        let member = self.beneath(&here, account, false).await?.ok_or(Code::NotFound)?;
        let Some(to) = to else {
            self.note(space, "voice.remove", &member.name, &from.name).await?;
            self.write.rooms.push(Job::Out { channel: from.id, account });
            return Ok((LogId::Space(space), last));
        };
        let to = here.channel(self.write.db(), to).await?;
        here.need(Permission::VoiceMove, Some(&to))?;
        // Nobody is put where they couldn't go by themselves.
        if to.kind != Kind::Voice || !here.space.standing(&here.roles, &member).can(Permission::VoiceJoin, Some(&to.rules), self.write.at) {
            return Err(Code::Forbidden.into());
        }
        if to.id != from.id {
            self.note(space, "voice.move", &member.name, &format!("{} → {}", from.name, to.name)).await?;
            self.write.rooms.push(Job::Go { space, channel: to.id, account });
        }
        Ok((LogId::Space(space), last))
    }

    /// Muted or deafened, or sharing a screen, as their own app says. Who is in the call is said again with it.
    pub(super) async fn voice_state(&mut self, space: Id, channel: Id, muted: bool, deaf: bool, screen: bool) -> Done {
        let (_, last) = self.enter(space).await?;
        let before: (bool, bool, bool) = sqlx::query_as("select muted, deaf, screen from calls where space = $1 and channel = $2 and account = $3").bind(space.0).bind(channel.0).bind(self.who.account.0).fetch_optional(self.write.db()).await?.ok_or(Code::NotFound)?;
        if before == (muted, deaf, screen) {
            return Ok((LogId::Space(space), last));
        }
        sqlx::query("update calls set muted = $2, deaf = $3, screen = $4 where account = $1").bind(self.who.account.0).bind(muted).bind(deaf).bind(screen).execute(self.write.db()).await?;
        self.tell(space, Change::VoiceJoined(InCall { channel, account: self.who.account, name: self.who.name.clone(), muted, deaf, screen })).await
    }
}
