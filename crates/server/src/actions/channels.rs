//! Channels, their order, and what each role may do in one.
use super::*;
use purrlor_protocol::{Permissions, Rule, hash_of};

const MAX_CHANNELS: usize = 500;
/// Between two neighbours, so that most moves change one channel only.
const STEP: i64 = 1024;
/// Six hours.
const SLOWEST: u32 = 6 * 60 * 60;

fn kind(kind: Kind) -> Result<&'static str> {
    match kind {
        Kind::Text => Ok("text"),
        Kind::Voice => Ok("voice"),
        Kind::Category => Ok("category"),
        Kind::Unknown => Err(Code::BadRequest.into()),
    }
}

impl Doing<'_> {
    /// Checks what something is to be put under. Categories aren't put under each other.
    async fn may_be_under(&mut self, here: &Here, channel: &Channel, parent: Option<Id>) -> Result<()> {
        let Some(parent) = parent else { return Ok(()) };
        let parent = here.channel(self.write.db(), parent).await?;
        if parent.kind == Kind::Category && channel.kind != Kind::Category { Ok(()) } else { Err(Code::BadRequest.into()) }
    }

    /// Nobody shuts themselves out: they couldn't undo it.
    fn stays_in(here: &Here, channel: &Channel) -> Result<()> {
        here.need(Permission::ChannelSee, Some(channel))
    }

    pub(super) async fn channel_create(&mut self, space: Id, mut channel: Channel) -> Done {
        channel.name = name(&channel.name)?.into();
        let kind = kind(channel.kind)?;
        let (here, last) = self.enter(space).await?;
        here.need(Permission::ChannelManage, None)?;
        let all = read::channels(&self.app.config.domain, self.write.db(), space, None).await?;
        if let Some(there) = all.iter().find(|there| there.id == channel.id) {
            let same = there.name == channel.name && there.kind == channel.kind && here.can(Permission::ChannelSee, Some(there));
            return if same { Ok((LogId::Space(space), last)) } else { Err(Code::Conflict.into()) };
        }
        if all.len() >= MAX_CHANNELS {
            return Err(Code::TooLarge.into());
        }
        self.may_be_under(&here, &channel, channel.parent).await?;
        for (at, rule) in channel.rules.iter().enumerate() {
            here.may_rule(rule.role, [&rule.allow, &rule.deny, &rule.deny], None)?;
            if channel.rules[..at].iter().any(|other| other.role == rule.role) {
                return Err(Code::BadRequest.into());
            }
        }
        Self::stays_in(&here, &channel)?;
        channel.position = all.iter().filter(|there| there.parent == channel.parent).map(|there| there.position + STEP).max().unwrap_or(0);
        let made = sqlx::query("insert into channels (id, space, name, kind, parent, position) values ($1, $2, $3, $4, $5, $6) on conflict do nothing")
            .bind(channel.id.0).bind(space.0).bind(&channel.name).bind(kind).bind(channel.parent.map(|id| id.0)).bind(channel.position).execute(self.write.db()).await?;
        if made.rows_affected() == 0 {
            return Err(Code::Conflict.into());
        }
        for rule in &channel.rules {
            self.store_rule(channel.id, rule).await?;
        }
        self.note(space, "channel.create", &channel.name, "").await?;
        let done = self.tell(space, Change::ChannelChanged(channel)).await?;
        self.still_fits(space).await?;
        Ok(done)
    }

    pub(super) async fn channel_change(&mut self, change: Action) -> Done {
        let Action::ChannelChange { space, channel: id, name: text, topic, slowmode, nsfw, no_players, icon } = change else { return Err(Code::BadRequest.into()) };
        let (here, last) = self.enter(space).await?;
        let old = here.channel(self.write.db(), id).await?;
        here.need(Permission::ChannelManage, Some(&old))?;
        let (mut new, mut what) = (old.clone(), Vec::new());
        if let Some(text) = &text {
            new.name = name(text)?.into();
            what.push(format!("was {}", old.name));
        }
        if let Some(topic) = &topic {
            new.topic = note(topic, 500)?.into();
            what.push("topic".into());
        }
        if let Some(slowmode) = slowmode {
            if slowmode > SLOWEST {
                return Err(Code::BadRequest.into());
            }
            new.slowmode = slowmode;
            what.push(format!("slowmode {slowmode} seconds"));
        }
        if let Some(nsfw) = nsfw.filter(|nsfw| *nsfw != old.nsfw) {
            new.nsfw = nsfw;
            what.push(if nsfw { "NSFW".into() } else { "not NSFW".into() });
        }
        if let Some(off) = no_players.filter(|off| *off != old.no_players) {
            new.no_players = off;
            what.push(if off { "no players".into() } else { "players".into() });
        }
        if let Some(icon) = icon {
            new.icon = self.picture(icon).await?.map(|file| self.app.media_name(file.hash()));
            what.push(if new.icon.is_some() { "picture".into() } else { "no picture".into() });
        }
        if new == old {
            return Ok((LogId::Space(space), last));
        }
        sqlx::query("update channels set name = $2, topic = $3, slowmode = $4, nsfw = $5, no_players = $6, icon = $7 where id = $1").bind(id.0).bind(&new.name).bind(&new.topic).bind(new.slowmode as i32).bind(new.nsfw).bind(new.no_players).bind(new.icon.as_deref().map(hash_of)).execute(self.write.db()).await?;
        if new.icon != old.icon {
            self.freed.extend(old.icon.as_deref().map(|icon| hash_of(icon).to_owned()));
        }
        self.note(space, "channel.change", &new.name, &what.join(", ")).await?;
        let done = self.tell(space, Change::ChannelChanged(new)).await?;
        self.still_fits(space).await?;
        Ok(done)
    }

    pub(super) async fn channel_move(&mut self, space: Id, id: Id, parent: Option<Id>, after: Option<Id>) -> Done {
        let (here, last) = self.enter(space).await?;
        let mut channel = here.channel(self.write.db(), id).await?;
        here.need(Permission::ChannelManage, Some(&channel))?;
        self.may_be_under(&here, &channel, parent).await?;
        let mut there: Vec<Channel> = read::channels(&self.app.config.domain, self.write.db(), space, None).await?.into_iter().filter(|other| other.parent == parent && other.id != id).collect();
        let place = match after {
            None => 0,
            Some(after) => there.iter().position(|other| other.id == after).ok_or(Code::BadRequest)? + 1,
        };
        let (before, next) = (place.checked_sub(1).map(|at| there[at].position), there.get(place).map(|other| other.position));
        // Already there.
        if channel.parent == parent && before.is_none_or(|before| before < channel.position) && next.is_none_or(|next| channel.position < next) {
            return Ok((LogId::Space(space), last));
        }
        self.note(space, "channel.move", &channel.name, "").await?;
        channel.parent = parent;
        let free = match (before, next) {
            (None, None) => Some(0),
            (Some(before), None) => Some(before + STEP),
            (None, Some(next)) => Some(next - STEP),
            (Some(before), Some(next)) => (next - before > 1).then(|| before + (next - before) / 2),
        };
        if let Some(position) = free {
            channel.position = position;
            return self.moved(space, channel).await;
        }
        // No room between them: spread them all out again.
        there.insert(place, channel);
        let mut done = (LogId::Space(space), last);
        for (at, mut channel) in there.into_iter().enumerate() {
            let position = at as i64 * STEP;
            if channel.position != position || channel.id == id {
                channel.position = position;
                done = self.moved(space, channel).await?;
            }
        }
        Ok(done)
    }

    async fn moved(&mut self, space: Id, channel: Channel) -> Done {
        sqlx::query("update channels set parent = $2, position = $3 where id = $1").bind(channel.id.0).bind(channel.parent.map(|id| id.0)).bind(channel.position).execute(self.write.db()).await?;
        self.tell(space, Change::ChannelChanged(channel)).await
    }

    pub(super) async fn channel_role(&mut self, space: Id, id: Id, role: Id, allow: &Permissions, deny: &Permissions, clear: &Permissions) -> Done {
        let (here, last) = self.enter(space).await?;
        let old = here.channel(self.write.db(), id).await?;
        here.need(Permission::ChannelManage, Some(&old))?;
        here.may_rule(role, [allow, deny, clear], Some(&old))?;
        if allow.iter().any(|permission| deny.has(permission)) {
            return Err(Code::BadRequest.into());
        }
        let mut channel = old.clone();
        let place = channel.rules.iter().position(|rule| rule.role == role).unwrap_or_else(|| {
            channel.rules.push(Rule { role, allow: Permissions::default(), deny: Permissions::default() });
            channel.rules.len() - 1
        });
        let rule = &mut channel.rules[place];
        rule.allow.0.retain(|permission| !deny.has(*permission) && !clear.has(*permission));
        rule.deny.0.retain(|permission| !allow.has(*permission) && !clear.has(*permission));
        rule.allow.0.extend(allow.iter());
        rule.deny.0.extend(deny.iter());
        let rule = rule.clone();
        channel.rules.retain(|rule| !rule.allow.is_empty() || !rule.deny.is_empty());
        if channel == old {
            return Ok((LogId::Space(space), last));
        }
        Self::stays_in(&here, &channel)?;
        self.store_rule(id, &rule).await?;
        let signs = [("+", allow), ("-", deny), ("~", clear)];
        let detail: Vec<String> = signs.iter().flat_map(|(sign, permissions)| permissions.iter().map(move |permission| format!("{sign}{}", permission.name()))).collect();
        let named = here.roles.iter().find(|there| there.id == role).map_or("", |role| role.name.as_str());
        self.note(space, "channel.role", &channel.name, &format!("{named}: {}", detail.join(", "))).await?;
        let done = self.tell(space, Change::ChannelChanged(channel)).await?;
        self.still_fits(space).await?;
        Ok(done)
    }

    async fn store_rule(&mut self, channel: Id, rule: &Rule) -> Result<()> {
        if rule.allow.is_empty() && rule.deny.is_empty() {
            sqlx::query("delete from channel_rules where channel = $1 and role = $2").bind(channel.0).bind(rule.role.0).execute(self.write.db()).await?;
        } else {
            sqlx::query("insert into channel_rules (channel, role, allow, deny) values ($1, $2, $3, $4) on conflict (channel, role) do update set allow = $3, deny = $4")
                .bind(channel.0).bind(rule.role.0).bind(rule.allow.names()).bind(rule.deny.names()).execute(self.write.db()).await?;
        }
        Ok(())
    }

    /// Its messages go with it. What was under a category stays, under none.
    pub(super) async fn channel_delete(&mut self, space: Id, id: Id) -> Done {
        let (here, last) = self.enter(space).await?;
        let all = read::channels(&self.app.config.domain, self.write.db(), space, None).await?;
        let Some(channel) = all.iter().find(|channel| channel.id == id && here.can(Permission::ChannelSee, Some(channel))) else {
            // Deleted already, or nothing they may know of.
            return Ok((LogId::Space(space), last));
        };
        here.need(Permission::ChannelManage, Some(channel))?;
        for inside in all.iter().filter(|inside| inside.parent == Some(id)) {
            self.moved(space, Channel { parent: None, ..inside.clone() }).await?;
        }
        sqlx::query("delete from events where log = $1 and channel = $2").bind(LogId::Space(space).to_string()).bind(id.0).execute(self.write.db()).await?;
        sqlx::query("delete from channels where id = $1").bind(id.0).execute(self.write.db()).await?;
        self.freed.extend(channel.icon.as_deref().map(|icon| hash_of(icon).to_owned()));
        self.note(space, "channel.delete", &channel.name, "").await?;
        self.tell(space, Change::ChannelDeleted { channel: id }).await
    }
}
