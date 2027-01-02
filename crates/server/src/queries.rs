//! What people can look up: lists that aren't kept on every device.
use std::{collections::BTreeMap, time::Instant};

use purrlor_protocol::{Account, AccountKeys, Address, Answer, Asking, Audit, Ban, ByteBuf, Closed, Code, Device, DeviceKeys, FeedPicture, Hit, Id, Invite, MAX_PINS, MAX_SEARCH, Marks, Message, MyKeys, Outcome, PAGE, Permission, PersonKeys, Query, Report, Reported, Saved, Space, SpaceNews, Starts, Trend, Webhook, decode, hash_of, is_hash, Version};
use purrlor_protocol::text::only_tag;
use sqlx::{FromRow, PgConnection, Postgres, QueryBuilder, types::Uuid};

use crate::{App, actions::Stored, auth::sessions::Who, error::Result, log::now, media, metrics, peers, posts::{self, Only}, read::{self, FITS, Here}, stories, streams};

const MEMBERS: usize = 500;
const LINES: usize = 100;
/// Addresses in one question.
const ADDRESSES: usize = 100;
const HITS: usize = 25;
/// Spaces to join, shown at once, and how long the words are that they are looked for by.
const FOUND: usize = 30;
const MAX_LOOK: usize = 100;
/// Words of a search.
/// Hashtags that are trending.
const TRENDS: i64 = 6;
const WORDS: usize = 8;

#[derive(FromRow)]
struct Line {
    id: i64,
    at: i64,
    by: String,
    action: String,
    about: String,
    detail: String,
}

type InviteRow = (Uuid, String, i64, Option<i64>, Option<i64>, Option<String>);

/// Drops the one that was asked for too many, and says whether there was one.
fn page<T>(mut rows: Vec<T>, most: usize) -> (Vec<T>, bool) {
    let more = rows.len() > most;
    rows.truncate(most);
    (rows, more)
}

/// Spaces anyone may join that `viewer` isn't in, those with the most people first. Without a viewer only those that
/// live here.
pub async fn open_spaces(app: &App, db: &mut PgConnection, text: &str, skip: u32, viewer: Option<Id>) -> Result<(Vec<(Space, i64)>, bool)> {
    let text: String = text.trim().to_lowercase().chars().take(MAX_LOOK).collect();
    let rows: Vec<(Uuid, i64)> = sqlx::query_as(
        "select s.id, (select count(*) from members m where m.space = s.id) as people from spaces s
         where s.public and s.dm is null and ($1::uuid is not null or s.home is null) and ($2 = '' or position($2 in lower(s.name)) > 0 or position($2 in lower(s.description)) > 0)
            and not exists (select from members m where m.space = s.id and m.account = $1) and not exists (select from bans b where b.space = s.id and b.account = $1)
         order by people desc, s.id desc limit $3 offset $4",
    ).bind(viewer.map(|id| id.0)).bind(text).bind(FOUND as i64 + 1).bind(i64::from(skip)).fetch_all(&mut *db).await?;
    let (rows, more) = page(rows, FOUND);
    let mut spaces = Vec::new();
    for (id, people) in rows {
        spaces.extend(read::space(app, db, Id(id)).await?.map(|space| (space, people)));
    }
    Ok((spaces, more))
}

pub async fn answer(app: &App, who: &Who, query: Query) -> Result<Answer> {
    let (which, from) = (metrics::name(&query), Instant::now());
    // Apart, because it is large, and every connection would carry it around.
    let answer = Box::pin(find(app, who, query)).await;
    app.metrics.took("get", &which, &metrics::how(&answer), from.elapsed());
    answer
}

async fn find(app: &App, who: &Who, query: Query) -> Result<Answer> {
    app.buckets.take(format!("read {}", who.account), app.config.limits.reads)?;
    if let Query::DmKeys { space, claim: true } = query {
        app.buckets.take(format!("claim {}", who.account), app.config.limits.claims)?;
        return dm_keys(app, who, space, true).await;
    }
    if let Query::Find { text, elsewhere } = &query {
        app.buckets.take(format!("find {}", who.account), app.config.limits.finds)?;
        if *elsewhere {
            return Ok(Answer::Found { people: peers::find_elsewhere(app, who, text).await? });
        }
    }
    if let Query::LinksLook { links, space, post } = query {
        return Ok(Answer::LinksLook { embeds: crate::embed::look(app, who.account, links, space, post).await? });
    }
    if let Query::Spaces { text, elsewhere: true, server, skip } = &query {
        app.buckets.take(format!("find {}", who.account), app.config.limits.finds)?;
        return peers::spaces_elsewhere(app, text, server.as_deref(), *skip).await;
    }
    let mut db = read::still(&app.db).await?;
    match query {
        // Done above, or nothing this version knows.
        Query::LinksLook { .. } => Err(Code::BadRequest.into()),
        Query::Keys {} => my_keys(&mut db, who).await.map(Answer::Keys),
        Query::DmKeys { space, .. } => dm_keys(app, who, space, false).await,
        Query::Members { space, after } => {
            Here::find(app, &mut db, who, space, now()).await?;
            let (members, more) = page(read::members(app, &mut db, space, None, after, MEMBERS as i64 + 1).await?, MEMBERS);
            let members: Vec<_> = members.into_iter().map(|(member, _)| member).collect();
            let called = read::called(&mut db, members.iter().map(|member| member.account.0).collect()).await?;
            Ok(Answer::Members { members, more, called })
        }
        Query::Invites { space } => {
            // Everyone's for someone who runs the Space, and otherwise their own.
            let all = Here::find(app, &mut db, who, space, now()).await?.can(Permission::SpaceManage, None);
            let rows: Vec<InviteRow> = sqlx::query_as(
                "select i.id, a.name, i.used, i.uses, i.until, p.name from invites i join accounts a on a.id = i.account left join accounts p on p.id = i.person
                 where i.space = $1 and ($2 or i.account = $3) and coalesce(i.until > $4, true) and coalesce(i.used < i.uses, true) order by i.id desc",
            ).bind(space.0).bind(all).bind(who.account.0).bind(now()).fetch_all(&mut *db).await?;
            let invites = rows.into_iter().map(|(id, by, used, uses, until, to)| Invite { id: Id(id), by: app.full_name(&by), used, uses, until, to: to.map(|to| app.full_name(&to)) }).collect();
            Ok(Answer::Invites { invites })
        }
        Query::Invite { invite, .. } => {
            let space: Option<Uuid> = sqlx::query_scalar("select space from invites where id = $1 and coalesce(until > $2, true) and coalesce(used < uses, true)").bind(invite.0).bind(now()).fetch_optional(&mut *db).await?;
            let space = read::space(app, &mut db, Id(space.ok_or(Code::NotFound)?)).await?.ok_or(Code::NotFound)?;
            let members = sqlx::query_scalar("select count(*) from members where space = $1").bind(space.id.0).fetch_one(&mut *db).await?;
            Ok(Answer::Invite { space, members })
        }
        Query::News { space } => {
            Here::find(app, &mut db, who, space, now()).await?;
            let news: Option<(String, i64, String)> = sqlx::query_as("select text, at, by from space_news where space = $1").bind(space.0).fetch_optional(&mut *db).await?;
            Ok(Answer::News { news: news.map(|(text, at, by)| SpaceNews { text, at, by }) })
        }
        Query::Spaces { text, skip, .. } => {
            app.buckets.take(format!("search {}", who.account), app.config.limits.searches)?;
            let (spaces, more) = open_spaces(app, &mut db, &text, skip, Some(who.account)).await?;
            Ok(Answer::Spaces { spaces, more, servers: vec![] })
        }
        Query::Bans { space } => {
            Here::find(app, &mut db, who, space, now()).await?.need(Permission::MemberBan, None)?;
            let rows: Vec<(Uuid, String, String, String, i64)> = sqlx::query_as("select b.account, a.name, b.by, b.reason, b.at from bans b join accounts a on a.id = b.account where b.space = $1 order by b.at desc limit 1000")
                .bind(space.0).fetch_all(&mut *db).await?;
            let bans = rows.into_iter().map(|(account, name, by, reason, at)| Ban { account: Id(account), name: app.full_name(&name), by, reason, at }).collect();
            Ok(Answer::Bans { bans })
        }
        Query::Audit { space, before } => {
            Here::find(app, &mut db, who, space, now()).await?.need(Permission::AuditRead, None)?;
            let rows: Vec<Line> = sqlx::query_as("select id, at, by, action, about, detail from space_audit where space = $1 and ($2::bigint is null or id < $2) order by id desc limit $3")
                .bind(space.0).bind(before).bind(LINES as i64 + 1).fetch_all(&mut *db).await?;
            let (rows, more) = page(rows, LINES);
            let lines = rows.into_iter().map(|Line { id, at, by, action, about, detail }| Audit { id, at, by, action, about, detail }).collect();
            Ok(Answer::Audit { lines, more })
        }
        Query::Feed { feed, before, files, videos, mine } => {
            let only = if mine && matches!(feed, purrlor_protocol::Feed::Space(_)) { Only::Mine } else if videos { Only::Videos } else if files { Only::Files } else { Only::All };
            posts::feed(app, &mut db, who, feed, before, only).await
        }
        Query::Videos { text, before } => {
            let words = words(&text)?;
            if words.is_empty() {
                return Err(Code::BadRequest.into());
            }
            app.buckets.take(format!("search {}", who.account), app.config.limits.searches)?;
            posts_with(app, &mut db, who, words, before, Among::Videos).await
        }
        Query::Posts { text, before, following } => {
            let words = words(&text)?;
            if words.is_empty() {
                return Err(Code::BadRequest.into());
            }
            app.buckets.take(format!("search {}", who.account), app.config.limits.searches)?;
            match only_tag(&text) {
                Some(tag) => tagged(app, &mut db, who, &tag, before, following).await,
                None => posts_with(app, &mut db, who, words, before, if following { Among::Followed } else { Among::All }).await,
            }
        }
        Query::Tags {} => {
            let since = now() - 24 * 60 * 60 * 1000;
            let tags: Vec<(String, i64)> = sqlx::query_as(concat!(
                "select tag, count(*) from posts p cross join unnest(p.tags) tag
                 where ", posts::wide!("p"), " and not p.shut and p.n > $2 and p.at > $2 and ", posts::shared!("p.home"), " and ", posts::stays!("p.account"), " and ", posts::heeds!("$1", "p.account"), "
                 group by tag order by count(*) desc, tag limit $3"
            )).bind(who.account.0).bind(since).bind(TRENDS).fetch_all(&mut *db).await?;
            Ok(Answer::Tags { tags: tags.into_iter().map(|(tag, posts)| Trend { tag, posts }).collect() })
        }
        Query::Stories { home } => stories::row(app, &mut db, who, home).await,
        Query::Streams { by, before } => streams::list(app, &mut db, who, by, before).await,
        Query::Stream { stream } => streams::page(app, &mut db, who, stream).await,
        Query::StreamLines { stream, before } => streams::older(app, &mut db, who, stream, before).await,
        Query::StreamSetup {} => streams::setup(app, &mut db, who).await,
        Query::StreamMuted {} => streams::muted(app, &mut db, who).await,
        Query::Post { post } => posts::one(app, &mut db, who, post).await,
        Query::Likes { post, comment } => posts::likes(app, &mut db, who, post, comment).await,
        Query::Comments { post, before } => posts::comments(app, &mut db, who, post, before).await,
        Query::Profile { name } => posts::profile(app, &mut db, who, &name).await,
        Query::People { accounts } => posts::people(app, &mut db, who, &accounts).await,
        Query::Guestbook { account, before } => crate::pages::guestbook(app, &mut db, who, account, before).await,
        Query::Circle { account, following, after } => posts::circle(app, &mut db, who, account, following, after).await,
        Query::Picked { account, posts } => posts::picked(app, &mut db, who, account, &posts).await,
        Query::Faces { names } => posts::faces(app, &mut db, who, &names).await,
        Query::Find { text, .. } => Ok(Answer::Found { people: peers::find_here(app, &mut db, who, &text).await? }),
        Query::Directory { known } => crate::directory::answer(app, &mut db, who, &known).await,
        Query::Follows {} => posts::follows(app, &mut db, who).await,
        Query::Activity { before, mentions } => posts::activity(app, &mut db, who, before, mentions).await,
        Query::Media { media } => {
            if media.len() > ADDRESSES {
                return Err(Code::TooLarge.into());
            }
            let (mut sight, until) = (media::Sight::new(who.account), media::until());
            let mut addresses = Vec::new();
            for asked in media {
                let hash = hash_of(&asked);
                if is_hash(hash) && sight.find(app, &mut db, hash).await?.is_some() {
                    let query = media::address(app, who.account, hash, until);
                    addresses.push(Address { media: asked, query });
                }
            }
            Ok(Answer::Media { addresses, seconds: (until - now() / 1000).max(0) as u64 })
        }
        Query::Message { space, channel, message } => {
            let (floor, _) = look(app, &mut db, who, space, channel).await?;
            let row: Option<Stored> = sqlx::query_as("select * from messages where id = $1 and channel = $2 and n > $3 and not deleted").bind(message.0).bind(channel.0).bind(floor).fetch_optional(&mut *db).await?;
            Ok(Answer::Messages { messages: vec![row.ok_or(Code::NotFound)?.into()], more: false })
        }
        Query::Versions { space, channel, message } => {
            let (floor, _) = look(app, &mut db, who, space, channel).await?;
            let now: Option<(String, i64)> = sqlx::query_as("select text, coalesce(edited_at, at) from messages where id = $1 and channel = $2 and n > $3 and not deleted and secret is null").bind(message.0).bind(channel.0).bind(floor).fetch_optional(&mut *db).await?;
            let mut all: Vec<(String, i64)> = sqlx::query_as("select text, at from message_versions where message = $1 order by at").bind(message.0).fetch_all(&mut *db).await?;
            all.push(now.ok_or(Code::NotFound)?);
            Ok(Answer::Versions { versions: all.into_iter().map(|(text, at)| Version { text, at }).collect() })
        }
        Query::Pins { space, channel } => {
            let (floor, _) = look(app, &mut db, who, space, channel).await?;
            let rows = sqlx::query_as("select * from messages where channel = $1 and pinned and n > $2 and not deleted order by n desc limit $3").bind(channel.0).bind(floor).bind(MAX_PINS).fetch_all(&mut *db).await?;
            let (messages, whole) = read::fit(rows, usize::MAX, FITS);
            Ok(Answer::Messages { messages, more: !whole })
        }
        Query::Webhooks { space, channel } => {
            let here = Here::find(app, &mut db, who, space, now()).await?;
            let there = here.channel(&mut db, channel).await?;
            here.need(Permission::ChannelManage, Some(&there))?;
            type Row = (Uuid, String, Option<String>, Option<String>, i64);
            let rows: Vec<Row> = sqlx::query_as("select w.id, w.name, w.icon, a.name, w.at from webhooks w left join accounts a on a.id = w.made_by where w.channel = $1 order by w.at, w.id").bind(channel.0).fetch_all(&mut *db).await?;
            let webhook = |(id, name, icon, by, at): Row| Webhook { id: Id(id), name, icon: icon.map(|hash| app.media_name(&hash)), by: by.map(|by| app.full_name(&by)).unwrap_or_default(), at };
            Ok(Answer::Webhooks { webhooks: rows.into_iter().map(webhook).collect() })
        }
        Query::Saved { before } => {
            let rows: Vec<Listed> = sqlx::query_as(
                "select message, space, channel, at from saved where account = $1
                 and ($2::uuid is null or (at, message) < (select b.at, b.message from saved b where b.account = $1 and b.message = $2)) order by at desc, message desc limit $3",
            ).bind(who.account.0).bind(before.map(|before| before.0)).bind(PAGE + 1).fetch_all(&mut *db).await?;
            let more = rows.len() > PAGE as usize;
            listed(app, &mut db, who, rows.into_iter().take(PAGE as usize), more).await
        }
        Query::Hearing {} => Ok(Answer::Hearing { hearing: crate::notify::hearing(&mut db, who.account).await? }),
        Query::FeedPicture {} => {
            let row: Option<(String, i16)> = sqlx::query_as("select hash, dim from feed_pictures where account = $1").bind(who.account.0).fetch_optional(&mut *db).await?;
            Ok(Answer::FeedPicture { picture: row.map(|(hash, dim)| FeedPicture { media: app.media_name(&hash), dim: dim as u8 }) })
        }
        Query::Reminders {} => {
            let rows = crate::calendar::reminders(&mut db, who.account).await?;
            listed(app, &mut db, who, rows.into_iter().map(|one| (one.message.0, one.space.0, one.channel.0, one.at)), false).await
        }
        Query::Attending { space, event } => {
            Here::find(app, &mut db, who, space, now()).await?;
            let rows: Vec<(bool, Uuid, String)> = sqlx::query_as("select a.going, p.id, p.name from calendar_answers a join calendar c on c.id = a.event join accounts p on p.id = a.account where a.event = $1 and c.space = $2 order by a.at, p.id limit 500")
                .bind(event.0).bind(space.0).fetch_all(&mut *db).await?;
            let (mut going, mut interested) = (Vec::new(), Vec::new());
            for (goes, id, name) in rows {
                if goes { &mut going } else { &mut interested }.push(Account { id: Id(id), name: app.full_name(&name) });
            }
            Ok(Answer::Attending { going, interested })
        }
        Query::Thread { space, channel, message, before } => {
            let (floor, _) = look(app, &mut db, who, space, channel).await?;
            let root: Option<Stored> = sqlx::query_as("select * from messages where id = $1 and channel = $2 and thread is null").bind(message.0).bind(channel.0).fetch_optional(&mut *db).await?;
            let root = Box::new(veiled(root.ok_or(Code::NotFound)?.into(), floor));
            let rows = sqlx::query_as("select * from messages where thread = $1 and channel = $2 and n < $3 and n > $5 and not deleted order by n desc limit $4").bind(message.0).bind(channel.0).bind(before.unwrap_or(i64::MAX)).bind(PAGE + 1).bind(floor).fetch_all(&mut *db).await?;
            let (mut messages, whole) = read::fit(rows, PAGE as usize, FITS);
            messages.reverse();
            Ok(Answer::Thread { root, messages, more: !whole })
        }
        Query::Threads { space, channel, before } => {
            let (floor, _) = look(app, &mut db, who, space, channel).await?;
            let rows = sqlx::query_as(
                "select * from messages m where channel = $1 and replied < $2 and (n > $4 or exists (select from messages a where a.thread = m.id and a.n > $4 and not a.deleted)) order by replied desc, id limit $3",
            ).bind(channel.0).bind(before.unwrap_or(i64::MAX)).bind(PAGE + 1).bind(floor).fetch_all(&mut *db).await?;
            let (messages, whole) = read::fit(rows, PAGE as usize, FITS);
            let messages = messages.into_iter().map(|message| veiled(message, floor)).collect();
            Ok(Answer::Messages { messages, more: !whole })
        }
        Query::Old { id } => {
            let sealed: Option<Vec<u8>> = sqlx::query_scalar("select sealed from old_messages where account = $1 and id = $2").bind(who.account.0).bind(id.0).fetch_optional(&mut *db).await?;
            Ok(Answer::Old { sealed: sealed.map(ByteBuf::from) })
        }
        Query::Words { space } => {
            Here::find(app, &mut db, who, space, now()).await?.need(Permission::SpaceManage, None)?;
            let words = sqlx::query_scalar("select words from spaces where id = $1").bind(space.0).fetch_one(&mut *db).await?;
            Ok(Answer::Words { words })
        }
        Query::Reports { space, done, before } => {
            match space {
                Some(space) => Here::find(app, &mut db, who, space, now()).await?.need(Permission::ReportReview, None)?,
                None if who.admin => {}
                None => return Err(Code::Forbidden.into()),
            }
            reports(app, &mut db, space, done, before).await
        }
        Query::Voice { space, channel } => {
            let here = Here::find(app, &mut db, who, space, now()).await?;
            let there = here.channel(&mut db, channel).await?;
            crate::voice::way_in(app, &here, &there)
        }
        Query::Upload { upload, size } => {
            if size > app.settings.now().most() {
                return Err(Code::TooLarge.into());
            }
            Ok(Answer::Upload { query: media::ticket(app, who.account, upload, size) })
        }
        Query::Search { space, channel, text, author, files, links, before } => {
            let words = words(&text)?;
            if words.is_empty() && author.is_none() && !files && !links {
                return Err(Code::BadRequest.into());
            }
            app.buckets.take(format!("search {}", who.account), app.config.limits.searches)?;
            // Only where they can look now, by the same rule as everything else.
            let here = Here::find(app, &mut db, who, space, now()).await?;
            if here.space.dm.is_some() {
                // There is nothing here that could be searched.
                return Err(Code::BadRequest.into());
            }
            let mut channels = read::channels(&app.config.domain, &mut db, space, None).await?;
            channels.retain(|each| here.can(Permission::ChannelSee, Some(each)) && channel.is_none_or(|only| only == each.id));
            if channel.is_some() && channels.is_empty() {
                return Err(Code::NotFound.into());
            }
            let channels: Vec<Uuid> = channels.iter().map(|channel| channel.id.0).collect();
            search(&mut db, Search { channels, words, author, files, links, before }).await
        }
    }
}

/// Where a member can read from in a channel they can see, and the channel.
/// What a thread is about, for someone who came to a DM after it was written: that it is there, and not what it is.
fn veiled(message: Message, floor: i64) -> Message {
    if message.n > floor {
        return message;
    }
    let marks = Marks { replies: message.marks.replies, ..Marks::default() };
    Message { text: String::new(), reply: None, files: Vec::new(), embeds: Vec::new(), mentions: Default::default(), secret: None, marks, ..message }
}

async fn look(app: &App, db: &mut PgConnection, who: &Who, space: Id, channel: Id) -> Result<(i64, purrlor_protocol::Channel)> {
    let here = Here::find(app, db, who, space, now()).await?;
    let there = here.channel(db, channel).await?;
    Ok((read::floor(db, &here.space, who.account).await?, there))
}

#[derive(FromRow)]
struct ReportRow {
    id: Uuid,
    at: i64,
    name: String,
    about: Vec<u8>,
    author: Uuid,
    author_name: String,
    place: String,
    text: String,
    reason: String,
    done_by: Option<String>,
    done_at: Option<i64>,
    outcome: Option<String>,
}

async fn reports(app: &App, db: &mut PgConnection, space: Option<Id>, done: bool, before: Option<Id>) -> Result<Answer> {
    let rows: Vec<ReportRow> = sqlx::query_as(
        "select r.*, a.name from reports r join accounts a on a.id = r.by
         where ($1::uuid is null or r.space = $1) and (r.done_at is not null) = $2 and ($3::uuid is null or (r.at, r.id) < (select b.at, b.id from reports b where b.id = $3))
         order by r.at desc, r.id desc limit $4",
    ).bind(space.map(|id| id.0)).bind(done).bind(before.map(|id| id.0)).bind(LINES as i64 + 1).fetch_all(db).await?;
    let (rows, more) = page(rows, LINES);
    let reports = rows.into_iter().map(|row| Report {
        id: Id(row.id), at: row.at, by: app.full_name(&row.name), about: decode(&row.about).unwrap_or(Reported::Unknown), author: Account { id: Id(row.author), name: row.author_name },
        place: row.place, text: row.text, reason: row.reason,
        done: row.done_by.zip(row.done_at).map(|(by, at)| Closed { by, at, outcome: Outcome::from_name(row.outcome.as_deref().unwrap_or_default()) }),
    }).collect();
    Ok(Answer::Reports { reports, more })
}

/// An ask is good for this long, in milliseconds.
const ASKING: i64 = 24 * 60 * 60 * 1000;

async fn my_keys(db: &mut PgConnection, who: &Who) -> Result<MyKeys> {
    type Row = (Vec<u8>, Vec<u8>, Vec<u8>, Option<Vec<u8>>);
    let row: Option<Row> = sqlx::query_as("select identity, archive, signed, backup from account_keys where account = $1").bind(who.account.0).fetch_optional(&mut *db).await?;
    let Some((identity, archive, signed, backup)) = row else { return Ok(MyKeys::default()) };
    let device: Option<Vec<u8>> = sqlx::query_scalar("select key from devices where session = $1").bind(who.session.0).fetch_optional(&mut *db).await?;
    let packages = sqlx::query_scalar("select count(*) from key_packages where session = $1 and not last").bind(who.session.0).fetch_one(&mut *db).await?;
    let old = sqlx::query_scalar("select exists (select from old_messages where account = $1)").bind(who.account.0).fetch_one(&mut *db).await?;
    type AskRow = (Uuid, String, i64, Vec<u8>, Option<Vec<u8>>);
    let asks: Vec<AskRow> = sqlx::query_as("select d.session, s.app, d.at, d.key, d.given from device_asks d join sessions s on s.id = d.session where d.account = $1 and d.at > $2 order by d.at")
        .bind(who.account.0).bind(now() - ASKING).fetch_all(db).await?;
    let given = asks.iter().find(|ask| ask.0 == who.session.0).and_then(|ask| ask.4.clone()).map(ByteBuf::from);
    let asking = asks.into_iter().filter(|ask| ask.0 != who.session.0 && ask.4.is_none()).map(|(session, app, at, key, _)| Asking { session: Id(session), app, at, key: key.into() }).collect();
    let keys = AccountKeys { account: who.account, identity: identity.into(), archive: archive.into(), signed: signed.into() };
    Ok(MyKeys { keys: Some(keys), backup: backup.map(ByteBuf::from), device: device.map(ByteBuf::from), packages, asking, given, old })
}

/// A device as it is stored, and a key package of it.
type DeviceRow = (Uuid, Vec<u8>, Vec<u8>, Option<Vec<u8>>);

/// The keys of these people and their devices, and with `claim` a key package of each but that one.
pub async fn keys(app: &App, db: &mut PgConnection, accounts: &[Uuid], claim: Option<Id>) -> Result<Vec<PersonKeys>> {
    type PersonRow = (Uuid, String, Vec<u8>, Vec<u8>, Vec<u8>);
    let people: Vec<PersonRow> = sqlx::query_as("select k.account, a.name, k.identity, k.archive, k.signed from account_keys k join accounts a on a.id = k.account where k.account = any($1) order by k.account")
        .bind(accounts).fetch_all(&mut *db).await?;
    let devices: Vec<(Uuid, Uuid, Vec<u8>, Vec<u8>)> = sqlx::query_as("select session, account, key, signed from devices where account = any($1) order by session").bind(accounts).fetch_all(&mut *db).await?;
    let mut of: BTreeMap<Uuid, Vec<DeviceRow>> = BTreeMap::new();
    for (session, account, key, signed) in devices {
        let mut package = None;
        if claim.is_some_and(|own| session != own.0) {
            // Each is given out once. When they are used up there is the last one, again and again.
            package = sqlx::query_scalar("delete from key_packages where id = (select id from key_packages where session = $1 and not last order by id limit 1 for update skip locked) returning package").bind(session).fetch_optional(&mut *db).await?;
            if package.is_none() {
                package = sqlx::query_scalar("select package from key_packages where session = $1 and last").bind(session).fetch_optional(&mut *db).await?;
            }
        }
        of.entry(account).or_default().push((session, key, signed, package));
    }
    Ok(people.into_iter().map(|(account, name, identity, archive, signed)| {
        let keys = AccountKeys { account: Id(account), identity: identity.into(), archive: archive.into(), signed: signed.into() };
        let device = |(session, key, signed, package): DeviceRow| {
            DeviceKeys { device: Device { account: Id(account), session: Id(session), key: key.into(), identity: keys.identity.clone(), signed: signed.into() }, package: package.map(ByteBuf::from) }
        };
        let devices = of.remove(&account).unwrap_or_default().into_iter().map(device).collect();
        PersonKeys { devices, keys, name: app.full_name(&name) }
    }).collect())
}

/// Everyone's keys in a DM, their devices, and with `claim` a key package of each but this one.
async fn dm_keys(app: &App, who: &Who, space: Id, claim: bool) -> Result<Answer> {
    let mut db = app.db.begin().await?;
    let dm = Here::find(app, &mut db, who, space, now()).await?.space.dm.ok_or(Code::BadRequest)?;
    db.commit().await?;
    // Those of people elsewhere as they are now, if their servers answer. Otherwise what was last heard counts.
    let accounts: Vec<Id> = dm.people.iter().map(|person| person.id).collect();
    let mut fetched: BTreeMap<Id, PersonKeys> = crate::peers::keys_of(app, &accounts, claim).await?.into_iter().map(|person| (person.keys.account, person)).collect();
    let mut db = app.db.begin().await?;
    let mut people = keys(app, &mut db, &accounts.iter().map(|id| id.0).collect::<Vec<_>>(), claim.then_some(who.session)).await?;
    for person in &mut people {
        let Some(theirs) = fetched.remove(&person.keys.account) else { continue };
        for each in &mut person.devices {
            each.package = theirs.devices.iter().find(|other| other.device == each.device && each.device.session != who.session).and_then(|other| other.package.clone());
        }
    }
    let newest: Option<(i64, Vec<u8>, Vec<Uuid>)> = sqlx::query_as("select number, welcome, sessions from dm_groups where space = $1").bind(space.0).fetch_optional(&mut *db).await?;
    db.commit().await?;
    let (group, starts) = newest.map_or((0, None), |(number, welcome, sessions)| (number, Some(Starts { welcome: welcome.into(), sessions: sessions.into_iter().map(Id).collect() })));
    Ok(Answer::DmKeys { people, group, starts })
}

/// The words to look for, at most a few.
fn words(text: &str) -> Result<Vec<String>> {
    if text.chars().count() > MAX_SEARCH {
        return Err(Code::TooLarge.into());
    }
    let all: Vec<String> = text.split_whitespace().filter(|word| word.chars().any(char::is_alphanumeric)).map(str::to_owned).collect();
    // Something that was typed and holds no word, such as `!!`, finds nothing and not everything.
    if all.is_empty() && !text.trim().is_empty() {
        return Err(Code::BadRequest.into());
    }
    if all.len() > WORDS { Err(Code::TooLarge.into()) } else { Ok(all) }
}

struct Search {
    channels: Vec<Uuid>,
    words: Vec<String>,
    author: Option<String>,
    files: bool,
    links: bool,
    before: Option<(i64, Id)>,
}

#[derive(FromRow)]
struct Found {
    channel: Uuid,
    #[sqlx(flatten)]
    message: Stored,
}

/// What a word has to match. The word as it is written, and, from three letters up, as the start of a longer
/// one. That finds forms of a word without knowing the language.
fn matches(query: &mut QueryBuilder<Postgres>, word: String) {
    let begins = word.chars().count() >= 3;
    // `nullif`: what PostgreSQL sees no word in finds nothing, and isn't an error.
    query.push("(nullif(phraseto_tsquery('simple', search_words(").push_bind(word).push("))::text, '')");
    if begins {
        query.push(" || ':*'");
    }
    query.push(")::tsquery");
}

/// A post for everyone that is offered here, or one that is for fewer and for this person too.
macro_rules! offered {
    ($post:literal, $by:literal, $home:literal) => {
        concat!("not ", $post, ".shut and not ", $post, ".bare and (", $post, ".audience not in ('public', 'signed_in') or ", $by, " = v.id or (", posts::shared!($home), " and ", posts::stays!($by), ") or exists (select from follows f where f.account = v.id and f.person = ", $by, ")) and ",
            posts::heeds!("v.id", $by), " and ", posts::seen!($post, "v.id"))
    };
}

/// Whose posts are in someone's home feed, and which Spaces'.
struct Near {
    people: Vec<Uuid>,
    spaces: Vec<Uuid>,
}

async fn near(db: &mut PgConnection, who: Id) -> Result<Near> {
    let people = sqlx::query_scalar("select person from follows where account = $1 union select $1").bind(who.0).fetch_all(&mut *db).await?;
    Ok(Near { people, spaces: sqlx::query_scalar("select space from space_follows where account = $1").bind(who.0).fetch_all(db).await? })
}

/// What is looked through for words.
#[derive(Clone, Copy, PartialEq)]
enum Among {
    All,
    Followed,
    Videos,
}

/// So few posts with a word that it is best to begin with them.
const FEW: usize = 1000;

/// The posts that have each of these words in their title or text, or are by one of those who are called so. With
/// `quoting`, those that quote another, and each word is there or in the text or title of that one, which this person
/// has to be able to find too. With `near`, only those.
fn having(query: &mut QueryBuilder<Postgres>, (who, near): (Id, Option<&Near>), which: &'static str, words: &[(String, Vec<Uuid>)], before: Option<i64>, quoting: bool) {
    query.push("select p.n, p.id, p.account from posts p ").push(if quoting { "join posts q on q.id = p.original " } else { "" }).push("cross join (select ").push_bind(who.0).push("::uuid as id) v where ").push(which);
    if quoting {
        query.push(concat!(" and ", offered!("q", "q.account", "q.home")));
    }
    for (word, authors) in words {
        query.push(" and (p.search @@ ");
        matches(query, word.clone());
        query.push(" or p.account = any(").push_bind(authors).push(")");
        if quoting {
            query.push(" or q.search @@ ");
            matches(query, word.clone());
        }
        query.push(")");
    }
    if let Some(near) = near {
        query.push(" and (p.account = any(").push_bind(near.people.clone()).push(") or p.space = any(").push_bind(near.spaces.clone()).push(") or p.of_space = any(").push_bind(near.spaces.clone()).push("))");
    }
    if let Some(before) = before {
        query.push(" and p.n < ").push_bind(before);
    }
}

/// Posts that have each word in their title, their text or their author's names, or in a post that they quote. Or public
/// videos that do, themselves.
async fn posts_with(app: &App, db: &mut PgConnection, who: &Who, words: Vec<String>, before: Option<i64>, among: Among) -> Result<Answer> {
    sqlx::query("set local statement_timeout = '3s'").execute(&mut *db).await?;
    let at: i64 = sqlx::query_scalar("select last from feed_clock").fetch_one(&mut *db).await?;
    let most = purrlor_protocol::POSTS as i64 + 1;
    let mut all = Vec::new();
    for word in words {
        let mut query = QueryBuilder::<Postgres>::new("select a.id from accounts a left join profiles o on o.account = a.id where to_tsvector('simple', search_words(a.name || ' ' || coalesce(o.display, ''))) @@ ");
        matches(&mut query, word.clone());
        let authors = query.build_query_scalar::<Uuid>().fetch_all(&mut *db).await?;
        all.push((word, authors));
    }
    if among == Among::Videos {
        let mut query = QueryBuilder::<Postgres>::new("");
        having(&mut query, (who.account, None), concat!("p.title is not null and ", posts::wide!("p"), " and ", posts::shared!("p.home"), " and ", posts::heeds!("v.id", "p.account"), " and ", posts::seen!("p", "v.id")), &all, before, false);
        query.push(" order by p.n desc limit ").push_bind(most);
        let places = query.build_query_as().fetch_all(&mut *db).await?;
        return posts::page(app, db, who, places, at).await;
    }
    // Each word can be in either of the two posts, which no index can answer. So the word that the fewest posts have
    // says where to look. If every one of them is common, the newest quotes soon fill a page.
    let mut rare: Option<Vec<Uuid>> = None;
    for (word, authors) in &all {
        let mut query = QueryBuilder::<Postgres>::new("select id from posts where search @@ ");
        matches(&mut query, word.clone());
        query.push(" or account = any(").push_bind(authors).push(") limit ").push_bind(FEW as i64 + 1);
        let have: Vec<Uuid> = query.build_query_scalar().fetch_all(&mut *db).await?;
        if have.is_empty() {
            return posts::page(app, db, who, Vec::new(), at).await;
        }
        if have.len() <= rare.as_ref().map_or(FEW, Vec::len) {
            rare = Some(have);
        }
    }
    let near = if among == Among::Followed { Some(near(db, who.account).await?) } else { None };
    let (by, which) = ((who.account, near.as_ref()), offered!("p", "p.account", "p.home"));
    let mut query = QueryBuilder::<Postgres>::new("(");
    having(&mut query, by, which, &all, before, false);
    query.push(" order by p.n desc limit ").push_bind(most).push(") union (");
    having(&mut query, by, which, &all, before, true);
    if let Some(rare) = &rare {
        query.push(" and (p.id = any(").push_bind(rare).push(") or p.original = any(").push_bind(rare).push("))");
    }
    query.push(" order by p.n desc limit ").push_bind(most).push(") order by n desc limit ").push_bind(most);
    let places = query.build_query_as().fetch_all(&mut *db).await?;
    posts::page(app, db, who, places, at).await
}

/// Posts with a hashtag.
async fn tagged(app: &App, db: &mut PgConnection, who: &Who, tag: &str, before: Option<i64>, following: bool) -> Result<Answer> {
    sqlx::query("set local statement_timeout = '3s'").execute(&mut *db).await?;
    let at: i64 = sqlx::query_scalar("select last from feed_clock").fetch_one(&mut *db).await?;
    let near = if following { Some(near(db, who.account).await?) } else { None };
    let (people, spaces) = near.map(|near| (near.people, near.spaces)).unzip();
    let places = sqlx::query_as(concat!("select p.n, p.id, p.account from posts p cross join (select $1::uuid as id) v where p.tags @> array[lower($2 collate pg_c_utf8)] and p.n < $3 and ", offered!("p", "p.account", "p.home"), "
            and ($5::uuid[] is null or p.account = any($5) or p.space = any($6::uuid[]) or p.of_space = any($6)) order by p.n desc limit $4"))
        .bind(who.account.0).bind(tag).bind(before.unwrap_or(i64::MAX)).bind(purrlor_protocol::POSTS as i64 + 1).bind(people).bind(spaces).fetch_all(&mut *db).await?;
    posts::page(app, db, who, places, at).await
}

async fn search(db: &mut PgConnection, by: Search) -> Result<Answer> {
    // However it is asked, it may not take long.
    sqlx::query("set local statement_timeout = '3s'").execute(&mut *db).await?;
    let mut query = QueryBuilder::<Postgres>::new("select * from messages where not deleted and channel = any(");
    query.push_bind(by.channels).push(")");
    for word in by.words {
        query.push(" and search @@ ");
        matches(&mut query, word);
    }
    if let Some(author) = by.author {
        query.push(" and by = ").push_bind(author);
    }
    if by.files {
        query.push(" and files is not null");
    }
    if by.links {
        query.push(" and linked");
    }
    if let Some((at, id)) = by.before {
        query.push(" and (at, id) < (").push_bind(at).push(", ").push_bind(id.0).push(")");
    }
    query.push(" order by at desc, id desc limit ").push_bind(HITS as i64 + 1);
    let rows: Vec<Found> = query.build_query_as().fetch_all(db).await?;
    let (mut hits, mut size, mut more) = (Vec::new(), 0, false);
    for row in rows {
        let message = Message::from(row.message);
        size += message.weight();
        if hits.len() == HITS || size > FITS {
            more = true;
            break;
        }
        hits.push(Hit { channel: Id(row.channel), message });
    }
    Ok(Answer::Search { hits, more })
}

/// A message on someone's list: its ID, Space and channel, and a time.
type Listed = (Uuid, Uuid, Uuid, i64);

/// Messages on a list of someone's own, each as far as they may still see it.
async fn listed(app: &App, db: &mut PgConnection, who: &Who, rows: impl Iterator<Item = Listed>, mut more: bool) -> Result<Answer> {
    let (mut floors, mut saved, mut room) = (BTreeMap::new(), Vec::new(), FITS);
    for (id, space, channel, at) in rows {
        let place = (Id(space), Id(channel));
        // Where they can't look any more, nothing of it is given.
        let floor = match floors.get(&place) {
            Some(floor) => *floor,
            None => {
                let floor = look(app, &mut *db, who, place.0, place.1).await.ok().map(|(floor, _)| floor);
                floors.insert(place, floor);
                floor
            }
        };
        let row: Option<Stored> = match floor {
            Some(floor) => sqlx::query_as("select * from messages where id = $1 and channel = $2 and n > $3 and not deleted").bind(id).bind(channel).bind(floor).fetch_optional(&mut *db).await?,
            None => None,
        };
        let message: Option<Message> = row.map(Into::into);
        let size = message.as_ref().map_or(0, |message| purrlor_protocol::encode(message).len());
        if size > room && !saved.is_empty() {
            more = true;
            break;
        }
        room = room.saturating_sub(size);
        saved.push(Saved { id: Id(id), space: place.0, channel: place.1, at, message });
    }
    Ok(Answer::Saved { saved, more })
}
