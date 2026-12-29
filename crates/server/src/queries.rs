//! What people can look up: lists that aren't kept on every device.
use purrlor_protocol::{Answer, Audit, Ban, Code, Id, Invite, Permission, Query};
use sqlx::{FromRow, types::Uuid};

use crate::{App, auth::sessions::Who, error::Result, log::now, read::{self, Here}};

const MEMBERS: usize = 500;
const LINES: usize = 100;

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
    }
}
