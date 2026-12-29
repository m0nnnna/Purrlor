//! What people can look up: lists that aren't kept on every device.
use purrlor_protocol::{Address, Answer, Audit, Ban, Code, Hit, Id, Invite, MAX_SEARCH, Message, Permission, Query, is_hash};
use sqlx::{FromRow, PgConnection, Postgres, QueryBuilder, types::Uuid};

use crate::{App, actions::Stored, auth::sessions::Who, error::Result, log::now, media, read::{self, FITS, Here}};

const MEMBERS: usize = 500;
const LINES: usize = 100;
/// Addresses in one question.
const ADDRESSES: usize = 100;
const HITS: usize = 25;
/// Words of a search.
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

type InviteRow = (Uuid, String, i64, Option<i64>, Option<i64>);

/// Drops the one that was asked for too many, and says whether there was one.
fn page<T>(mut rows: Vec<T>, most: usize) -> (Vec<T>, bool) {
    let more = rows.len() > most;
    rows.truncate(most);
    (rows, more)
}

pub async fn answer(app: &App, who: &Who, query: Query) -> Result<Answer> {
    app.buckets.take(format!("read {}", who.account), app.config.limits.reads)?;
    let mut db = read::still(&app.db).await?;
    match query {
        Query::Members { space, after } => {
            Here::find(app, &mut db, who, space, now()).await?;
            let (members, more) = page(read::members(app, &mut db, space, None, after, MEMBERS as i64 + 1).await?, MEMBERS);
            Ok(Answer::Members { members: members.into_iter().map(|(member, _)| member).collect(), more })
        }
        Query::Invites { space } => {
            // Everyone's for someone who runs the Space, and otherwise their own.
            let all = Here::find(app, &mut db, who, space, now()).await?.can(Permission::SpaceManage, None);
            let rows: Vec<InviteRow> = sqlx::query_as(
                "select i.id, a.name, i.used, i.uses, i.until from invites i join accounts a on a.id = i.account
                 where i.space = $1 and ($2 or i.account = $3) and coalesce(i.until > $4, true) and coalesce(i.used < i.uses, true) order by i.id desc",
            ).bind(space.0).bind(all).bind(who.account.0).bind(now()).fetch_all(&mut *db).await?;
            let invites = rows.into_iter().map(|(id, by, used, uses, until)| Invite { id: Id(id), by: app.full_name(&by), used, uses, until }).collect();
            Ok(Answer::Invites { invites })
        }
        Query::Invite { invite } => {
            let space: Option<Uuid> = sqlx::query_scalar("select space from invites where id = $1 and coalesce(until > $2, true) and coalesce(used < uses, true)").bind(invite.0).bind(now()).fetch_optional(&mut *db).await?;
            let space = read::space(&mut db, Id(space.ok_or(Code::NotFound)?)).await?.ok_or(Code::NotFound)?;
            let members = sqlx::query_scalar("select count(*) from members where space = $1").bind(space.id.0).fetch_one(&mut *db).await?;
            Ok(Answer::Invite { space, members })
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
        Query::Media { media } => {
            if media.len() > ADDRESSES {
                return Err(Code::TooLarge.into());
            }
            let (mut sight, until) = (media::Sight::new(who.account), media::until());
            let mut addresses = Vec::new();
            for asked in media {
                let Some((_, hash)) = asked.split_once('/').filter(|(server, hash)| *server == app.config.domain && is_hash(hash)) else { continue };
                if sight.find(app, &mut db, hash).await?.is_some() {
                    let query = media::address(app, who.account, hash, until);
                    addresses.push(Address { media: asked, query });
                }
            }
            Ok(Answer::Media { addresses, seconds: (until - now() / 1000).max(0) as u64 })
        }
        Query::Voice { space, channel } => {
            let here = Here::find(app, &mut db, who, space, now()).await?;
            let there = here.channel(&mut db, channel).await?;
            crate::voice::way_in(app, &here, &there)
        }
        Query::Upload { upload, size } => {
            if size > app.config.limits.upload {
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
            let mut channels = read::channels(&mut db, space, None).await?;
            channels.retain(|each| here.can(Permission::ChannelSee, Some(each)) && channel.is_none_or(|only| only == each.id));
            if channel.is_some() && channels.is_empty() {
                return Err(Code::NotFound.into());
            }
            let channels: Vec<Uuid> = channels.iter().map(|channel| channel.id.0).collect();
            search(&mut db, Search { channels, words, author, files, links, before }).await
        }
    }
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

async fn search(db: &mut PgConnection, by: Search) -> Result<Answer> {
    // However it is asked, it may not take long.
    sqlx::query("set local statement_timeout = '3s'").execute(&mut *db).await?;
    let mut query = QueryBuilder::<Postgres>::new("select * from messages where not deleted and channel = any(");
    query.push_bind(by.channels).push(")");
    for word in by.words {
        // The word as it is written, and, from three letters up, as the start of a longer one. That finds forms
        // of a word without knowing the language.
        let begins = word.chars().count() >= 3;
        // `nullif`: what PostgreSQL sees no word in finds nothing, and isn't an error.
        query.push(" and search @@ (nullif(phraseto_tsquery('simple', search_words(").push_bind(word).push("))::text, '')");
        if begins {
            query.push(" || ':*'");
        }
        query.push(")::tsquery");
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
