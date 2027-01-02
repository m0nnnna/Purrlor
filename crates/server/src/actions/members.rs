//! Timeouts, kicks and bans.
use super::*;
use purrlor_protocol::Member;

/// 28 days.
const LONGEST: u32 = 28 * 24 * 60;

impl Doing<'_> {
    /// A member these people may act on, or `None` for someone who isn't in the Space.
    pub(super) async fn beneath(&mut self, here: &Here, account: Id, or_self: bool) -> Result<Option<Member>> {
        if account == here.space.owner && !(or_self && account == here.me.account) {
            return Err(Code::Forbidden.into());
        }
        let Some((member, _)) = read::member(self.app, self.write.db(), here.space.id, account).await? else { return Ok(None) };
        let lower = here.space.standing(&here.roles, &member).rank() < here.standing().rank();
        if lower || (or_self && account == here.me.account) { Ok(Some(member)) } else { Err(Code::Forbidden.into()) }
    }

    pub(super) async fn member_changed(&mut self, space: Id, member: Member) -> Done {
        let account = member.account;
        let (log, n) = self.tell(space, Change::MemberChanged(member)).await?;
        sqlx::query("update members set changed = $3 where space = $1 and account = $2").bind(space.0).bind(account.0).bind(n).execute(self.write.db()).await?;
        Ok((log, n))
    }

    pub(super) async fn member_timeout(&mut self, space: Id, account: Id, minutes: u32, reason: &str) -> Done {
        let reason = note(reason, 500)?;
        if minutes > LONGEST {
            return Err(Code::BadRequest.into());
        }
        let (here, last) = self.enter(space).await?;
        here.need(Permission::MemberTimeout, None)?;
        let mut member = self.beneath(&here, account, false).await?.ok_or(Code::NotFound)?;
        if minutes == 0 {
            if member.timeout == 0 {
                return Ok((LogId::Space(space), last));
            }
            member.timeout = 0;
            sqlx::query("delete from timeouts where space = $1 and account = $2").bind(space.0).bind(account.0).execute(self.write.db()).await?;
        } else {
            member.timeout = self.write.at + i64::from(minutes) * 60 * 1000;
            sqlx::query("insert into timeouts (space, account, until) values ($1, $2, $3) on conflict (space, account) do update set until = $3").bind(space.0).bind(account.0).bind(member.timeout).execute(self.write.db()).await?;
        }
        self.note(space, "member.timeout", &member.name, format!("{minutes} minutes. {reason}").trim()).await?;
        self.member_changed(space, member).await
    }

    pub(super) async fn member_kick(&mut self, space: Id, account: Id, reason: &str) -> Done {
        let reason = note(reason, 500)?;
        let (here, last) = self.enter(space).await?;
        here.need(Permission::MemberKick, None)?;
        let Some(member) = self.beneath(&here, account, false).await? else { return Ok((LogId::Space(space), last)) };
        self.note(space, "member.kick", &member.name, reason).await?;
        self.drop_invites(space, account).await?;
        Ok((LogId::Space(space), self.remove(space, account).await?))
    }

    pub(super) async fn member_ban(&mut self, space: Id, account: Id, reason: &str) -> Done {
        let reason = note(reason, 500)?;
        let (here, last) = self.enter(space).await?;
        here.need(Permission::MemberBan, None)?;
        let member = self.beneath(&here, account, false).await?;
        let name = self.app.who_is(self.write.db(), account).await?;
        let at = self.write.at;
        let made = sqlx::query("insert into bans (space, account, by, reason, at) values ($1, $2, $3, $4, $5) on conflict do nothing")
            .bind(space.0).bind(account.0).bind(&self.who.name).bind(reason).bind(at).execute(self.write.db()).await?;
        if made.rows_affected() == 1 {
            self.note(space, "member.ban", &name, reason).await?;
            self.drop_invites(space, account).await?;
        }
        let n = if member.is_some() { self.remove(space, account).await? } else { last };
        Ok((LogId::Space(space), n))
    }

    pub(super) async fn member_unban(&mut self, space: Id, account: Id) -> Done {
        let (here, last) = self.enter(space).await?;
        here.need(Permission::MemberBan, None)?;
        let gone = sqlx::query("delete from bans where space = $1 and account = $2").bind(space.0).bind(account.0).execute(self.write.db()).await?;
        if gone.rows_affected() == 1 {
            let name = self.app.who_is(self.write.db(), account).await?;
            self.note(space, "member.unban", &name, "").await?;
        }
        Ok((LogId::Space(space), last))
    }

    /// Someone who was put out shouldn't have a way back in of their own.
    async fn drop_invites(&mut self, space: Id, account: Id) -> Result<()> {
        sqlx::query("delete from invites where space = $1 and account = $2").bind(space.0).bind(account.0).execute(self.write.db()).await?;
        Ok(())
    }
}
