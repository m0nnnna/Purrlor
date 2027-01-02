//! Reading for a connection: where a log is, what a Space looks like now, pages of messages.
use std::{collections::{BTreeMap, BTreeSet}, sync::Arc};

use purrlor_protocol::{Account, CalendarEvent, Dm, Channel, Code, Counts, Emote, Event, Id, InCall, Kind, Level, LevelSet, LogId, MAX_JOIN, Member, Message, PAGE, Permission, Permissions, PostsAt, Role, Rule, SecurityNote, Snapshot, Space, Standing, decode, Used};
use sqlx::{PgConnection, PgPool, Postgres, Transaction, types::Uuid};

use crate::{App, actions::Stored, auth::sessions::Who, error::{Error, Result}, hub::Entry};

/// Text in one answer, in bytes. The rest of a frame's megabyte is room for everything around it.
pub const FITS: usize = 600 * 1024;

/// A view of the database that doesn't change while it is read.
pub async fn still(pool: &PgPool) -> Result<Transaction<'static, Postgres>> {
    Ok(pool.begin_with("begin isolation level repeatable read read only").await?)
}

pub struct Place {
    pub epoch: i32,
    pub last: i64,
    pub first: i64,
    /// The last event about roles or channels.
    pub shaped: i64,
}

pub async fn place(db: &mut PgConnection, log: LogId) -> Result<Option<Place>> {
    let row: Option<(i32, i64, i64, i64)> = sqlx::query_as("select epoch, last, first, shaped from logs where id = $1").bind(log.to_string()).fetch_optional(db).await?;
    Ok(row.map(|(epoch, last, first, shaped)| Place { epoch, last, first, shaped }))
}

type EventRow = (i64, i64, String, Option<Uuid>, String, Vec<u8>, bool);

/// A log's events after one number up to another. `about` leaves messages out.
pub async fn events(db: &mut PgConnection, log: LogId, after: i64, to: i64, about: bool) -> Result<Vec<Arc<Entry>>> {
    let rows: Vec<EventRow> = sqlx::query_as("select n, at, by, channel, kind, data, shapes from events where log = $1 and n > $2 and n <= $3 and (not $4 or channel is null) order by n")
        .bind(log.to_string()).bind(after).bind(to).bind(about).fetch_all(db).await?;
    let read = |(n, at, by, channel, kind, data, shapes): EventRow| {
        let data = decode(&data).map_err(|error| Error::ours(format!("event {n} of {log} doesn't read: {error}")))?;
        Ok(Arc::new(Entry::new(Event { n, at, by, channel: channel.map(Id), kind, data }, shapes)))
    };
    rows.into_iter().map(read).collect()
}

pub async fn spaces(db: &mut PgConnection, account: Id) -> Result<Vec<Id>> {
    let ids: Vec<Uuid> = sqlx::query_scalar("select space from members where account = $1 order by space").bind(account.0).fetch_all(db).await?;
    Ok(ids.into_iter().map(Id).collect())
}

pub async fn account(app: &App, db: &mut PgConnection, who: &Who, spaces: &[Id]) -> Result<Snapshot> {
    let levels: Vec<(Uuid, Option<Uuid>, String)> = sqlx::query_as(
        "select space, null::uuid, level from space_levels where account = $1
         union all select space, channel, level from channel_levels where account = $1",
    ).bind(who.account.0).fetch_all(&mut *db).await?;
    let levels = levels.into_iter().filter_map(|(space, channel, level)| Some(LevelSet { space: Id(space), channel: channel.map(Id), level: Level::from_name(&level)? })).collect();
    let notes: Vec<(i64, i64, String, Option<Uuid>)> = sqlx::query_as("select n, at, what, session from security_notes where account = $1 order by n").bind(who.account.0).fetch_all(&mut *db).await?;
    let blocked: Vec<(Uuid, String)> = sqlx::query_as("select a.id, a.name from blocks b join accounts a on a.id = b.blocked where b.account = $1 order by a.name").bind(who.account.0).fetch_all(&mut *db).await?;
    let nsfw: Vec<Uuid> = sqlx::query_scalar("select id from nsfw_mine where account = $1 order by at").bind(who.account.0).fetch_all(&mut *db).await?;
    let saved: Vec<Uuid> = sqlx::query_scalar("select message from saved where account = $1").bind(who.account.0).fetch_all(&mut *db).await?;
    let reminders = crate::calendar::reminders(db, who.account).await?;
    let order: Option<Vec<Uuid>> = sqlx::query_scalar("select spaces from space_order where account = $1").bind(who.account.0).fetch_optional(&mut *db).await?;
    let previews = crate::embed::chosen(db, who.account).await?;
    let away: Vec<(Uuid, i64)> = sqlx::query_as("select space, n from dm_away where account = $1").bind(who.account.0).fetch_all(&mut *db).await?;
    let saved = saved.into_iter().map(Id).collect();
    let nsfw = nsfw.into_iter().map(Id).collect();
    let blocked = blocked.into_iter().map(|(id, name)| Account { id: Id(id), name: app.full_name(&name) }).collect();
    let security = notes.into_iter().map(|(n, at, what, session)| SecurityNote { n, at, what, session: session.map(Id) }).collect();
    Ok(Snapshot::Account { account: Account { id: who.account, name: who.name.clone() }, spaces: spaces.to_vec(), levels, security, blocked, nsfw, saved, reminders, order: order.into_iter().flatten().map(Id).collect(), previews, away: away.into_iter().map(|(space, n)| (Id(space), n)).collect() })
}

/// A Space's roles and channels.
pub struct Shape {
    /// The event that last changed them.
    pub version: i64,
    pub space: Space,
    pub roles: Vec<Role>,
    pub channels: Vec<Channel>,
}

impl Shape {
    /// The channels someone can see.
    pub fn visible(&self, member: &Member) -> BTreeSet<Id> {
        let standing = self.space.standing(&self.roles, member);
        self.channels.iter().filter(|channel| standing.can(Permission::ChannelSee, Some(&channel.rules), 0)).map(|channel| channel.id).collect()
    }

    pub fn snapshot(&self, me: &Member, counts: &BTreeMap<Id, Counts>, emotes: Vec<Emote>, mut calls: Vec<InCall>, posts: PostsAt, events: Vec<CalendarEvent>) -> Snapshot {
        calls.retain(|person| counts.contains_key(&person.channel));
        let channels = self.channels.iter().filter(|channel| counts.contains_key(&channel.id)).cloned().collect();
        Snapshot::Space { space: self.space.clone(), roles: self.roles.clone(), me: me.clone(), channels, counts: counts.clone(), emotes, calls, posts, events }
    }
}

/// A Space's shape as `db` sees it, `place` being read from there too.
pub async fn shape(app: &App, db: &mut PgConnection, id: Id, place: &Place) -> Result<Arc<Shape>> {
    if let Some(shape) = app.hub.shape(id, place.shaped) {
        return Ok(shape);
    }
    let space = space(app, db, id).await?.ok_or(Code::NotFound)?;
    let shape = Arc::new(Shape { version: place.shaped, space, roles: roles(db, id).await?, channels: channels(&app.config.domain, db, id, None).await? });
    app.hub.keep_shape(&shape);
    Ok(shape)
}

pub async fn space(app: &App, db: &mut PgConnection, id: Id) -> Result<Option<Space>> {
    type Row = (String, String, Uuid, bool, bool, Option<String>, Option<String>, Option<String>, i64);
    let row: Option<Row> = sqlx::query_as("select name, description, owner, public, open_posts, dm, home, icon, news from spaces where id = $1").bind(id.0).fetch_optional(&mut *db).await?;
    let Some((name, description, owner, public, open, dm, server, icon, news)) = row else { return Ok(None) };
    let dm = match dm {
        Some(dm) => {
            let people: Vec<(Uuid, String)> = sqlx::query_as("select a.id, a.name from members m join accounts a on a.id = m.account where m.space = $1 order by m.since, a.id").bind(id.0).fetch_all(db).await?;
            Some(Dm { pair: dm == "pair", people: people.into_iter().map(|(id, name)| Account { id: Id(id), name: app.full_name(&name) }).collect() })
        }
        None => None,
    };
    Ok(Some(Space { id, name, description, owner: Id(owner), public, open, dm, server, icon: icon.map(|hash| app.media_name(&hash)), news }))
}

/// The number a member can read from: in a DM only what was written since they came.
pub async fn floor(db: &mut PgConnection, space: &Space, account: Id) -> Result<i64> {
    if space.dm.is_none() {
        return Ok(0);
    }
    Ok(sqlx::query_scalar("select since from members where space = $1 and account = $2").bind(space.id.0).bind(account.0).fetch_optional(db).await?.unwrap_or(i64::MAX))
}

/// A Space's emotes by name.
pub async fn emotes(app_domain: &str, db: &mut PgConnection, space: Id) -> Result<Vec<Emote>> {
    let rows: Vec<(Uuid, String, String, String)> = sqlx::query_as("select id, name, media, used from emotes where space = $1 order by name").bind(space.0).fetch_all(db).await?;
    Ok(rows.into_iter().map(|(id, name, hash, used)| Emote { id: Id(id), name, media: format!("{app_domain}/{hash}"), used: used_of(&used) }).collect())
}

pub fn used_of(said: &str) -> Used {
    [Used::Sticker, Used::Both].into_iter().find(|one| used_as(*one) == said).unwrap_or_default()
}

/// What an emote is for, as the database has it.
pub fn used_as(used: Used) -> &'static str {
    match used {
        Used::Emote => "emote",
        Used::Sticker => "sticker",
        Used::Both => "both",
    }
}

/// Everyone in a Space's voice channels, hidden ones included.
pub async fn calls(app: &App, db: &mut PgConnection, space: Id) -> Result<Vec<InCall>> {
    let rows: Vec<(Uuid, Uuid, String, bool, bool, bool)> = sqlx::query_as("select c.channel, c.account, a.name, c.muted, c.deaf, c.screen from calls c join accounts a on a.id = c.account where c.space = $1 order by c.account").bind(space.0).fetch_all(db).await?;
    Ok(rows.into_iter().map(|(channel, account, name, muted, deaf, screen)| InCall { channel: Id(channel), account: Id(account), name: app.full_name(&name), muted, deaf, screen }).collect())
}

/// A Space's roles, lowest first.
pub async fn roles(db: &mut PgConnection, space: Id) -> Result<Vec<Role>> {
    let rows: Vec<(Uuid, String, String, i64, Vec<String>)> = sqlx::query_as("select id, name, color, position, can from roles where space = $1 order by position, id").bind(space.0).fetch_all(db).await?;
    Ok(rows.into_iter().map(|(id, name, color, position, can)| Role { id: Id(id), name, color, position, can: Permissions::from_names(can) }).collect())
}

type ChannelRow = (Uuid, String, String, Option<Uuid>, i64, String, i32, bool, bool, Option<String>);

/// A Space's channels in order, or only one of them.
pub async fn channels(domain: &str, db: &mut PgConnection, space: Id, only: Option<Id>) -> Result<Vec<Channel>> {
    let only = only.map(|id| id.0);
    let rows: Vec<ChannelRow> = sqlx::query_as("select id, name, kind, parent, position, topic, slowmode, nsfw, no_players, icon from channels where space = $1 and ($2::uuid is null or id = $2) order by position, id")
        .bind(space.0).bind(only).fetch_all(&mut *db).await?;
    let rules: Vec<(Uuid, Uuid, Vec<String>, Vec<String>)> = sqlx::query_as("select channel, role, allow, deny from channel_rules join channels on id = channel where space = $1 and ($2::uuid is null or id = $2) order by role")
        .bind(space.0).bind(only).fetch_all(db).await?;
    let mut of: BTreeMap<Uuid, Vec<Rule>> = BTreeMap::new();
    for (channel, role, allow, deny) in rules {
        of.entry(channel).or_default().push(Rule { role: Id(role), allow: Permissions::from_names(allow), deny: Permissions::from_names(deny) });
    }
    Ok(rows.into_iter().map(|(id, name, kind, parent, position, topic, slowmode, nsfw, no_players, icon)| {
        let kind = match kind.as_str() {
            "voice" => Kind::Voice,
            "category" => Kind::Category,
            _ => Kind::Text,
        };
        Channel { id: Id(id), name, kind, parent: parent.map(Id), position, topic, slowmode: slowmode.max(0) as u32, nsfw, no_players, icon: icon.map(|hash| format!("{domain}/{hash}")), rules: of.remove(&id).unwrap_or_default() }
    }).collect())
}

/// A member and the number of the last event about them, or `None` for someone who isn't in the Space.
pub async fn member(app: &App, db: &mut PgConnection, space: Id, account: Id) -> Result<Option<(Member, i64)>> {
    Ok(members(app, db, space, Some(account), None, 1).await?.pop())
}

/// A page of a Space's members by account, or only one of them.
pub async fn members(app: &App, db: &mut PgConnection, space: Id, only: Option<Id>, after: Option<Id>, most: i64) -> Result<Vec<(Member, i64)>> {
    type Row = (Uuid, String, i64, i64, bool, Vec<Uuid>, String);
    let rows: Vec<Row> = sqlx::query_as(
        "select m.account, a.name, m.changed, coalesce((select until from timeouts t where t.space = m.space and t.account = m.account), 0),
            exists (select from voice_mutes v where v.space = m.space and v.account = m.account),
            array(select role from member_roles r where r.space = m.space and r.account = m.account order by role), m.nick
         from members m join accounts a on a.id = m.account
         where m.space = $1 and ($2::uuid is null or m.account = $2) and ($3::uuid is null or m.account > $3) order by m.account limit $4",
    ).bind(space.0).bind(only.map(|id| id.0)).bind(after.map(|id| id.0)).bind(most).fetch_all(db).await?;
    Ok(rows.into_iter().map(|(account, name, changed, timeout, muted, roles, nick)| {
        (Member { account: Id(account), name: app.full_name(&name), roles: roles.into_iter().map(Id).collect(), timeout, muted, nick }, changed)
    }).collect())
}

/// What those of these accounts like to be called who have said so.
pub async fn called(db: &mut PgConnection, accounts: Vec<Uuid>) -> Result<Vec<(Id, String)>> {
    let rows: Vec<(Uuid, String)> = sqlx::query_as("select p.account, p.display from profiles p join accounts a on a.id = p.account where p.account = any($1) and p.display <> '' and a.vouched").bind(accounts).fetch_all(db).await?;
    Ok(rows.into_iter().map(|(account, display)| (Id(account), display)).collect())
}

/// Someone in a Space who wants to do something.
pub struct Here {
    pub space: Space,
    pub roles: Vec<Role>,
    pub me: Member,
    now: i64,
    domain: String,
}

impl Here {
    /// `not_found` for someone who isn't in the Space, as if there were none.
    pub async fn find(app: &App, db: &mut PgConnection, who: &Who, id: Id, now: i64) -> Result<Self> {
        let (me, _) = member(app, db, id, who.account).await?.ok_or(Code::NotFound)?;
        Ok(Self { space: space(app, db, id).await?.ok_or(Code::NotFound)?, roles: roles(db, id).await?, me, now, domain: app.config.domain.clone() })
    }

    pub fn standing(&self) -> Standing<'_> {
        self.space.standing(&self.roles, &self.me)
    }

    pub fn owner(&self) -> bool {
        self.space.dm.is_none() && self.me.account == self.space.owner
    }

    pub fn can(&self, permission: Permission, channel: Option<&Channel>) -> bool {
        self.standing().can(permission, channel.map(|channel| channel.rules.as_slice()), self.now)
    }

    pub fn need(&self, permission: Permission, channel: Option<&Channel>) -> Result<()> {
        if self.can(permission, channel) { Ok(()) } else { Err(Code::Forbidden.into()) }
    }

    /// A channel they can see. The others may as well not exist.
    pub async fn channel(&self, db: &mut PgConnection, id: Id) -> Result<Channel> {
        let channel = channels(&self.domain, db, self.space.id, Some(id)).await?.pop();
        channel.filter(|channel| self.can(Permission::ChannelSee, Some(channel))).ok_or_else(|| Code::NotFound.into())
    }
}

/// Badges for some of a Space's channels, as of a number in its log. Empty for someone who isn't in the
/// Space. It doesn't check that they can see these.
pub async fn counts(db: &mut PgConnection, account: Id, name: &str, space: Id, channels: impl IntoIterator<Item = Id>, at: i64) -> Result<BTreeMap<Id, Counts>> {
    let rows: Vec<(Uuid, i64, i64, i64, i64)> = sqlx::query_as(
        "select c.id, r.n, (select coalesce(max(n), 0) from messages where channel = c.id and n <= $4),
            (select count(*) from (select from messages where channel = c.id and n > r.n and n <= $4 and by <> $5 and not deleted limit 100) unread),
            (select count(*) from (select from messages where channel = c.id and n > r.n and n <= $4 and mentioned is not null and mentioned && mine.ids and by <> $5 and not deleted limit 100) mentions)
         from channels c join members m on m.space = c.space and m.account = $2
         cross join lateral (select greatest(m.since, (select n from read_markers where account = m.account and channel = c.id)) as n) r
         cross join lateral (select array(select role from member_roles where space = c.space and account = m.account) || array[c.space, m.account] as ids) mine
         where c.space = $1 and c.id = any($3)",
    ).bind(space.0).bind(account.0).bind(channels.into_iter().map(|id| id.0).collect::<Vec<_>>()).bind(at).bind(name).fetch_all(db).await?;
    Ok(rows.into_iter().map(|(id, read, last, unread, mentions)| (Id(id), Counts { unread, read, last, mentions })).collect())
}

/// Keeps as many of these as fit in this much, in the order given, and says whether that was all.
pub fn fit(rows: Vec<Stored>, most: usize, room: usize) -> (Vec<Message>, bool) {
    let (all, mut size) = (rows.len(), 0);
    let kept: Vec<Message> = rows.into_iter().take(most).map(Message::from).map_while(|message| {
        size += message.weight();
        (size <= room).then_some(message)
    }).collect();
    let whole = kept.len() == all;
    (kept, whole)
}

fn turned(mut messages: Vec<Message>) -> Vec<Message> {
    messages.reverse();
    messages
}

/// What an app needs to have a channel whole, oldest first. False if there is a hole before them.
pub async fn opened(db: &mut PgConnection, channel: Id, have: i64, floor: i64) -> Result<(Vec<Message>, bool)> {
    let rows: Vec<Stored> = sqlx::query_as("select * from messages where channel = $1 and changed > $2 and n > $4 order by n desc limit $3").bind(channel.0).bind(have).bind(MAX_JOIN + 1).bind(floor).fetch_all(&mut *db).await?;
    if rows.len() as i64 <= MAX_JOIN && let (messages, true) = fit(rows, usize::MAX, FITS) {
        return Ok((turned(messages), true));
    }
    let rows: Vec<Stored> = sqlx::query_as("select * from messages where channel = $1 and n > $3 order by n desc limit $2").bind(channel.0).bind(PAGE).bind(floor).fetch_all(db).await?;
    Ok((turned(fit(rows, usize::MAX, FITS).0), false))
}

/// Up to `most` messages before a number, newest first. True if nothing comes before them.
async fn older(db: &mut PgConnection, channel: Id, before: i64, floor: i64, most: i64, room: usize) -> Result<(Vec<Message>, bool)> {
    let rows: Vec<Stored> = sqlx::query_as("select * from messages where channel = $1 and n < $2 and n > $4 order by n desc limit $3").bind(channel.0).bind(before).bind(most + 1).bind(floor).fetch_all(db).await?;
    Ok(fit(rows, most as usize, room))
}

/// As many messages before a number as fit, newest first, for another server. True if nothing comes before them.
pub async fn page_before(db: &mut PgConnection, channel: Id, before: i64, floor: i64, most: i64) -> Result<(Vec<Message>, bool)> {
    older(db, channel, before, floor, most, FITS).await
}

/// Up to `most` messages from a number on, oldest first. True if nothing comes after them.
async fn newer(db: &mut PgConnection, channel: Id, from: i64, most: i64, room: usize) -> Result<(Vec<Message>, bool)> {
    let rows: Vec<Stored> = sqlx::query_as("select * from messages where channel = $1 and n >= $2 order by n limit $3").bind(channel.0).bind(from).bind(most + 1).fetch_all(db).await?;
    Ok(fit(rows, most as usize, room))
}

/// A page of messages, oldest first: around a number, after it, or before it. Then whether nothing comes
/// before them, and whether nothing comes after.
pub async fn history(db: &mut PgConnection, channel: Id, before: i64, after: Option<i64>, around: Option<i64>, floor: i64) -> Result<(Vec<Message>, bool, bool)> {
    if let Some(n) = around {
        let (first, start) = older(db, channel, n, floor, PAGE / 2, FITS / 2).await?;
        let (rest, end) = newer(db, channel, n.max(floor.saturating_add(1)), PAGE / 2 + 1, FITS / 2).await?;
        return Ok((turned(first).into_iter().chain(rest).collect(), start, end));
    }
    if let Some(n) = after {
        let (messages, end) = newer(db, channel, n.max(floor).saturating_add(1), PAGE, FITS).await?;
        return Ok((messages, false, end));
    }
    let (messages, start) = older(db, channel, before, floor, PAGE, FITS).await?;
    Ok((turned(messages), start, false))
}
