//! Spaces and the ways in and out of them.
use super::*;
use crate::{peers, posts, voice::Job};
use purrlor_protocol::{Account, Happened, Member, Previews, Role, Space, Told};

const MAX_INVITES: i64 = 500;
const YEAR: u32 = 24 * 366;

impl Doing<'_> {
    pub(super) async fn space_create(&mut self, id: Id, text: &str) -> Done {
        let (log, name, owner) = (LogId::Space(id), name(text)?, self.who.account);
        if !self.write.create(log).await? {
            let there = read::space(self.app, self.write.db(), id).await?;
            let same = there.is_some_and(|there| there.owner == owner && there.name == name);
            return if same { Ok((log, 1)) } else { Err(Code::Conflict.into()) };
        }
        let space = Space { id, name: name.into(), description: String::new(), owner, public: false, open: false, dm: None, server: None, icon: None, news: 0 };
        let role = Role { id, name: "Member".into(), color: String::new(), position: 0, can: Permission::EVERYONE.iter().copied().collect() };
        sqlx::query("insert into spaces (id, name, owner) values ($1, $2, $3)").bind(id.0).bind(name).bind(owner.0).execute(self.write.db()).await?;
        self.store_role(id, &role).await?;
        let done = self.tell(id, Change::SpaceChanged(space)).await?;
        self.tell(id, Change::RoleChanged(role)).await?;
        self.enrol(id, owner, &self.who.name).await?;
        Ok(done)
    }

    pub(super) async fn space_change(&mut self, change: Action) -> Done {
        let Action::SpaceChange { space: id, name: new, description, public, icon } = change else { return Err(Code::BadRequest.into()) };
        let (here, last) = self.enter(id).await?;
        if let Some(dm) = &here.space.dm {
            // A group DM can be called something, by anyone in it.
            let new = new.filter(|_| !dm.pair && description.is_none() && public.is_none() && icon.is_none()).ok_or(Code::Forbidden)?;
            let new = note(&new, 100)?;
            if new == here.space.name {
                return Ok((LogId::Space(id), last));
            }
            sqlx::query("update spaces set name = $2 where id = $1").bind(id.0).bind(new).execute(self.write.db()).await?;
            return Ok((LogId::Space(id), self.tell_people(id).await?));
        }
        here.need(Permission::SpaceManage, None)?;
        let mut space = here.space.clone();
        let mut what = Vec::new();
        if let Some(new) = &new {
            space.name = name(new)?.into();
            what.push("name");
        }
        if let Some(text) = &description {
            space.description = note(text, 1000)?.into();
            what.push("description");
        }
        if let Some(public) = public {
            space.public = public;
            what.push(if public { "public" } else { "not public" });
        }
        let before = here.space.icon.as_deref().map(|icon| purrlor_protocol::hash_of(icon).to_owned());
        if let Some(icon) = icon {
            space.icon = self.picture(icon).await?.map(|file| self.app.media_name(file.hash()));
            what.push(if space.icon.is_some() { "picture" } else { "no picture" });
        }
        space.open &= space.public;
        if space == here.space {
            return Ok((LogId::Space(id), last));
        }
        sqlx::query("update spaces set name = $2, description = $3, public = $4, icon = $5, open_posts = $6 where id = $1").bind(id.0).bind(&space.name).bind(&space.description).bind(space.public).bind(space.icon.as_deref().map(purrlor_protocol::hash_of)).bind(space.open).execute(self.write.db()).await?;
        if here.space.open && !space.open {
            self.close_posts(id).await?;
        }
        if space.icon != here.space.icon {
            self.freed.extend(before);
        }
        self.note(id, "space.change", &space.name, &what.join(", ")).await?;
        self.tell(id, Change::SpaceChanged(space)).await
    }

    /// Whether its posts are for people who aren't in it too. Those that are there were written for members, and stay theirs.
    pub(super) async fn space_open(&mut self, id: Id, open: bool) -> Done {
        let (here, last) = self.enter(id).await?;
        here.need(Permission::SpaceManage, None)?;
        if open && !here.space.public {
            return Err(Code::BadRequest.into());
        }
        if here.space.open == open {
            return Ok((LogId::Space(id), last));
        }
        sqlx::query("update spaces set open_posts = $2 where id = $1").bind(id.0).bind(open).execute(self.write.db()).await?;
        if !open {
            self.close_posts(id).await?;
        }
        self.note(id, "space.change", &here.space.name, if open { "posts for everyone" } else { "posts for members only" }).await?;
        self.tell(id, Change::SpaceChanged(Space { open, ..here.space })).await
    }

    /// From now on they are for members, for good: what members write on one after this isn't shown to others when the
    /// Space shows its posts again.
    async fn close_posts(&mut self, space: Id) -> Result<()> {
        sqlx::query("update posts set open = false where space = $1 and open").bind(space.0).execute(self.write.db()).await?;
        Ok(())
    }

    pub(super) async fn news_write(&mut self, id: Id, text: &str, tell: bool) -> Done {
        let (here, last) = self.enter(id).await?;
        here.need(Permission::NewsEdit, None)?;
        let text = text.trim();
        if text.chars().count() > MAX_NEWS {
            return Err(Code::TooLarge.into());
        }
        self.allowed(&here, None, &[text]).await?;
        let had: Option<String> = sqlx::query_scalar("select text from space_news where space = $1").bind(id.0).fetch_optional(self.write.db()).await?;
        if had.as_deref().unwrap_or_default() == text && !(tell && had.is_some()) {
            return Ok((LogId::Space(id), last));
        }
        let mut space = here.space.clone();
        if text.is_empty() {
            space.news = 0;
            sqlx::query("delete from space_news where space = $1").bind(id.0).execute(self.write.db()).await?;
        } else {
            // What is written for the first time is always shown.
            if tell || had.is_none() {
                space.news = self.write.at.max(space.news + 1);
            }
            sqlx::query("insert into space_news (space, text, at, by) values ($1, $2, $3, $4) on conflict (space) do update set text = $2, at = $3, by = $4")
                .bind(id.0).bind(text).bind(self.write.at).bind(&self.who.name).execute(self.write.db()).await?;
        }
        sqlx::query("update spaces set news = $2 where id = $1").bind(id.0).bind(space.news).execute(self.write.db()).await?;
        self.note(id, "space.news", "", if text.is_empty() { "removed" } else if tell { "for everyone to see" } else { "" }).await?;
        if space.news == here.space.news {
            return Ok((LogId::Space(id), last));
        }
        self.tell(id, Change::SpaceChanged(space)).await
    }

    pub(super) async fn news_seen(&mut self, space: Id, at: i64) -> Done {
        let (mine, me) = (LogId::Account(self.who.account), self.who.account.0);
        let now = self.write.at;
        let here = Here::find(self.app, self.write.db(), self.who, space, now).await?;
        let last = self.write.lock(mine).await?;
        let at = at.clamp(0, here.space.news);
        let moved = sqlx::query("insert into posts_seen as old (space, account, news) values ($1, $2, $3) on conflict (space, account) do update set news = $3 where old.news < $3").bind(space.0).bind(me).bind(at).execute(self.write.db()).await?;
        if moved.rows_affected() == 0 {
            return Ok((mine, last));
        }
        Ok((mine, self.write.add(mine, &self.who.name, None, |_| Change::NewsSeen { space, at }).await?))
    }

    pub(super) async fn spaces_order(&mut self, mut spaces: Vec<Id>) -> Done {
        let mine = LogId::Account(self.who.account);
        if spaces.len() > 2000 {
            return Err(Code::TooLarge.into());
        }
        let mut met = std::collections::BTreeSet::new();
        spaces.retain(|space| met.insert(*space));
        let last = self.write.lock(mine).await?;
        let ids: Vec<_> = spaces.iter().map(|space| space.0).collect();
        let done = sqlx::query("insert into space_order as old (account, spaces) values ($1, $2) on conflict (account) do update set spaces = $2 where old.spaces <> $2").bind(self.who.account.0).bind(ids).execute(self.write.db()).await?;
        if done.rows_affected() == 0 {
            return Ok((mine, last));
        }
        Ok((mine, self.write.add(mine, &self.who.name, None, |_| Change::SpacesOrdered { spaces }).await?))
    }

    pub(super) async fn previews_set(&mut self, previews: Previews) -> Done {
        let mine = LogId::Account(self.who.account);
        let last = self.write.lock(mine).await?;
        let done = sqlx::query("update accounts set previews = $2, preview_dms = $3 where id = $1 and (previews, preview_dms) is distinct from ($2, $3)")
            .bind(self.who.account.0).bind(embed::name_of(previews.show)).bind(previews.dms).execute(self.write.db()).await?;
        if done.rows_affected() == 0 {
            return Ok((mine, last));
        }
        Ok((mine, self.write.add(mine, &self.who.name, None, |_| Change::PreviewsSet(previews)).await?))
    }

    pub(super) async fn space_give(&mut self, id: Id, account: Id) -> Done {
        let (here, last) = self.enter(id).await?;
        if !here.owner() {
            return Err(Code::Forbidden.into());
        }
        if account == here.space.owner {
            return Ok((LogId::Space(id), last));
        }
        let (to, _) = read::member(self.app, self.write.db(), id, account).await?.ok_or(Code::NotFound)?;
        // The owner has to be able to get at the server it is on.
        let away: bool = sqlx::query_scalar("select server is not null from accounts where id = $1").bind(account.0).fetch_one(self.write.db()).await?;
        if away {
            return Err(Code::Forbidden.into());
        }
        sqlx::query("update spaces set owner = $2 where id = $1").bind(id.0).bind(account.0).execute(self.write.db()).await?;
        self.note(id, "space.give", &to.name, "").await?;
        self.tell(id, Change::SpaceChanged(Space { owner: account, ..here.space })).await
    }

    pub(super) async fn space_delete(&mut self, id: Id) -> Done {
        let mine = LogId::Account(self.who.account);
        let here = match self.enter(id).await {
            Ok((here, _)) => here,
            // Done already, or nothing they may know of.
            Err(error) if error.0.code == Code::NotFound => return Ok((mine, self.write.lock(mine).await?)),
            Err(error) => return Err(error),
        };
        if !here.owner() {
            return Err(Code::Forbidden.into());
        }
        // In the same order for everyone, so that two Spaces deleted at once can't wait for each other.
        let mut done = 0;
        let members: Vec<Uuid> = sqlx::query_scalar("select account from members where space = $1 order by account").bind(id.0).fetch_all(self.write.db()).await?;
        for account in members.into_iter().map(Id) {
            let n = self.write.add(LogId::Account(account), &self.who.name, None, |_| Change::SpaceGone { space: id }).await?;
            if account == self.who.account {
                done = n;
            }
        }
        for call in read::calls(self.app, self.write.db(), id).await? {
            self.write.rooms.push(Job::Room { channel: call.channel, gone: None });
        }
        // Its posts go with it, and don't count any more where they reposted something.
        sqlx::query("select from posts where id in (select original from posts where space = $1 union select of_post from posts where space = $1) order by id for update").bind(id.0).execute(self.write.db()).await?;
        sqlx::query("update posts o set reposts = o.reposts - p.gone from (select original, count(*) as gone from posts where space = $1 and original is not null group by original) p where o.id = p.original").bind(id.0).execute(self.write.db()).await?;
        sqlx::query("delete from activity where invited = $1 and home is null").bind(id.0).execute(self.write.db()).await?;
        sqlx::query("delete from spaces where id = $1").bind(id.0).execute(self.write.db()).await?;
        sqlx::query("delete from logs where id = $1").bind(LogId::Space(id).to_string()).execute(self.write.db()).await?;
        Ok((mine, done))
    }

    pub(super) async fn space_join(&mut self, id: Id, invite: Option<Id>) -> Done {
        let log = LogId::Space(id);
        let last = self.write.lock(log).await?;
        let me = self.who.account;
        if read::member(self.app, self.write.db(), id, me).await?.is_some() {
            return Ok((log, last));
        }
        let banned: bool = sqlx::query_scalar("select exists (select from bans where space = $1 and account = $2)").bind(id.0).bind(me.0).fetch_one(self.write.db()).await?;
        if banned {
            return Err(Code::Forbidden.into());
        }
        if let Some(invite) = invite {
            let at = self.write.at;
            let used = sqlx::query("update invites set used = used + 1 where id = $1 and space = $2 and coalesce(until > $3, true) and coalesce(used < uses, true) and coalesce(person = $4, true)")
                .bind(invite.0).bind(id.0).bind(at).bind(me.0).execute(self.write.db()).await?;
            if used.rows_affected() == 0 {
                return Err(Code::NotFound.into());
            }
        } else if !read::space(self.app, self.write.db(), id).await?.is_some_and(|space| space.public) {
            return Err(Code::NotFound.into());
        }
        Ok((log, self.enrol(id, me, &self.who.name).await?))
    }

    /// Makes them a member. There is nothing left to check.
    pub(super) async fn enrol(&mut self, id: Id, me: Id, name: &str) -> Result<i64> {
        let timeout: Option<i64> = sqlx::query_scalar("select until from timeouts where space = $1 and account = $2").bind(id.0).bind(me.0).fetch_optional(self.write.db()).await?;
        let muted: bool = sqlx::query_scalar("select exists (select from voice_mutes where space = $1 and account = $2)").bind(id.0).bind(me.0).fetch_one(self.write.db()).await?;
        let member = Member { account: me, name: name.into(), roles: vec![], timeout: timeout.unwrap_or(0), muted, nick: String::new() };
        let (_, n) = self.tell(id, Change::MemberJoined(member)).await?;
        sqlx::query("insert into members (space, account, since, changed) values ($1, $2, $3, $3)").bind(id.0).bind(me.0).bind(n).execute(self.write.db()).await?;
        // Posts from before they came aren't new to them.
        sqlx::query("insert into posts_seen (space, account, n) select $1, $2, n from posts where space = $1 order by n desc limit 1").bind(id.0).bind(me.0).execute(self.write.db()).await?;
        self.write.add(LogId::Account(me), &self.who.name, None, |_| Change::SpaceJoined { space: id }).await?;
        Ok(n)
    }

    pub(super) async fn space_leave(&mut self, id: Id) -> Done {
        let (log, me) = (LogId::Space(id), self.who.account);
        if read::space(self.app, self.write.db(), id).await?.is_none() {
            return self.done().await;
        }
        let last = self.write.lock(log).await?;
        if read::member(self.app, self.write.db(), id, me).await?.is_none() {
            return Ok((log, last));
        }
        if read::space(self.app, self.write.db(), id).await?.is_some_and(|space| space.dm.as_ref().map_or(space.owner == me, |dm| dm.pair)) {
            return Err(Code::Conflict.into());
        }
        let n = self.remove(id, me).await?;
        let dm: Option<bool> = sqlx::query_scalar("select exists (select from members where space = $1) from spaces where id = $1 and dm is not null").bind(id.0).fetch_optional(self.write.db()).await?;
        match dm {
            None => Ok((log, n)),
            Some(true) => Ok((log, self.tell_people(id).await?)),
            // Nobody is left to read it.
            Some(false) => {
                sqlx::query("delete from activity where invited = $1 and home is null").bind(id.0).execute(self.write.db()).await?;
                sqlx::query("delete from spaces where id = $1").bind(id.0).execute(self.write.db()).await?;
                sqlx::query("delete from logs where id = $1").bind(log.to_string()).execute(self.write.db()).await?;
                Ok((log, n))
            }
        }
    }

    /// Takes a member out, by their own wish or not.
    pub(super) async fn remove(&mut self, id: Id, account: Id) -> Result<i64> {
        self.comes_no_more(id, account).await?;
        sqlx::query("delete from members where space = $1 and account = $2").bind(id.0).bind(account.0).execute(self.write.db()).await?;
        sqlx::query("delete from read_markers using channels where channel = channels.id and channels.space = $1 and account = $2").bind(id.0).bind(account.0).execute(self.write.db()).await?;
        let (_, n) = self.tell(id, Change::MemberLeft { account }).await?;
        self.write.add(LogId::Account(account), &self.who.name, None, |_| Change::SpaceGone { space: id }).await?;
        Ok(n)
    }

    pub(super) async fn invite_create(&mut self, id: Id, invite: Id, uses: Option<u32>, hours: Option<u32>) -> Done {
        let (here, last) = self.enter(id).await?;
        here.need(Permission::InviteCreate, None)?;
        if uses.is_some_and(|uses| uses == 0 || uses > 10_000) || hours.is_some_and(|hours| hours == 0 || hours > YEAR) {
            return Err(Code::BadRequest.into());
        }
        self.room_for_invite(id).await?;
        let until = hours.map(|hours| self.write.at + i64::from(hours) * 60 * 60 * 1000);
        let me = self.who.account.0;
        let made = sqlx::query("insert into invites (id, space, account, uses, until) values ($1, $2, $3, $4, $5) on conflict do nothing")
            .bind(invite.0).bind(id.0).bind(me).bind(uses.map(i64::from)).bind(until).execute(self.write.db()).await?;
        if made.rows_affected() == 0 {
            let same: Option<bool> = sqlx::query_scalar("select space = $2 and account = $3 from invites where id = $1").bind(invite.0).bind(id.0).bind(me).fetch_optional(self.write.db()).await?;
            if same != Some(true) {
                return Err(Code::Conflict.into());
            }
        }
        Ok((LogId::Space(id), last))
    }

    async fn room_for_invite(&mut self, id: Id) -> Result<()> {
        let count: i64 = sqlx::query_scalar("select count(*) from invites where space = $1").bind(id.0).fetch_one(self.write.db()).await?;
        if count >= MAX_INVITES { Err(Code::TooLarge.into()) } else { Ok(()) }
    }

    /// Nobody is put into a Space by that: they are told, and join or don't.
    pub(super) async fn member_invite(&mut self, id: Id, invite: Id, name: &str) -> Done {
        let (here, last) = self.enter(id).await?;
        here.need(Permission::InviteCreate, None)?;
        let (me, at) = (self.who.account, self.write.at);
        let found: Option<(Uuid, Option<String>)> = sqlx::query_as("select id, server from accounts where name = $1 and gone is null and (server is null or vouched)").bind(self.app.stored_name(name)).fetch_optional(self.write.db()).await?;
        let (person, server) = found.ok_or(Code::NotFound)?;
        let person = Id(person);
        if read::member(self.app, self.write.db(), id, person).await?.is_some() {
            return Err(Code::Conflict.into());
        }
        self.on_terms(&[person]).await?;
        let banned: bool = sqlx::query_scalar("select exists (select from bans where space = $1 and account = $2)").bind(id.0).bind(person.0).fetch_one(self.write.db()).await?;
        if banned {
            return Err(Code::Forbidden.into());
        }
        self.app.buckets.take(format!("invite {me}"), self.app.config.limits.dms)?;
        // The newest counts, and stands in their list once.
        sqlx::query("delete from invites where space = $1 and person = $2").bind(id.0).bind(person.0).execute(self.write.db()).await?;
        self.room_for_invite(id).await?;
        let made = sqlx::query("insert into invites (id, space, account, person, uses) values ($1, $2, $3, $4, 1) on conflict do nothing").bind(invite.0).bind(id.0).bind(me.0).bind(person.0).execute(self.write.db()).await?;
        if made.rows_affected() == 0 {
            return Err(Code::Conflict.into());
        }
        let name = here.space.name;
        match server {
            None => {
                let n = posts::invited(self.write.db(), person, me, invite, id, &name, None, at).await?;
                self.write.jobs.extend(n.map(|n| crate::notify::Job::Activity { account: person, post: None, n, what: Happened::Invited }));
            }
            Some(server) => peers::tell(self.app, self.write.db(), &server, &Told::Invited { account: person, invite, space: id, name, by: Account { id: me, name: self.who.name.clone() }, at }).await?,
        }
        Ok((LogId::Space(id), last))
    }

    /// From who was invited: it is out of their list, and can't be used any more.
    pub(super) async fn invite_drop(&mut self, invite: Id) -> Done {
        let me = self.who.account;
        let home: Option<Option<String>> = sqlx::query_scalar("delete from activity where account = $1 and what = 'invited' and about = $2 returning home").bind(me.0).bind(invite.0).fetch_optional(self.write.db()).await?;
        match home {
            Some(Some(server)) => peers::tell(self.app, self.write.db(), &server, &Told::Uninvited { account: me, invite }).await?,
            _ => { sqlx::query("delete from invites where id = $1 and person = $2").bind(invite.0).bind(me.0).execute(self.write.db()).await?; }
        }
        self.done().await
    }

    /// Their own, or anyone's if they run the Space.
    pub(super) async fn invite_delete(&mut self, id: Id, invite: Id) -> Done {
        let (here, last) = self.enter(id).await?;
        let by: Option<Uuid> = sqlx::query_scalar("select account from invites where id = $1 and space = $2").bind(invite.0).bind(id.0).fetch_optional(self.write.db()).await?;
        if let Some(by) = by {
            if by != self.who.account.0 {
                here.need(Permission::SpaceManage, None)?;
                let by = self.app.who_is(self.write.db(), Id(by)).await?;
                self.note(id, "invite.delete", &by, "").await?;
            }
            let person: Option<Uuid> = sqlx::query_scalar("delete from invites where id = $1 returning person").bind(invite.0).fetch_one(self.write.db()).await?;
            if let Some(person) = person {
                let server: Option<String> = sqlx::query_scalar("select server from accounts where id = $1").bind(person).fetch_one(self.write.db()).await?;
                match server {
                    Some(server) => peers::tell(self.app, self.write.db(), &server, &Told::Uninvited { account: Id(person), invite }).await?,
                    None => { sqlx::query("delete from activity where account = $1 and what = 'invited' and about = $2").bind(person).bind(invite.0).execute(self.write.db()).await?; }
                }
            }
        }
        Ok((LogId::Space(id), last))
    }
}
