//! What is on in a Space, and reminding people: of what they go to, and of messages they asked to be reminded of.
//! `docs/protocol.md`, "The calendar" and "Reminders".
use std::time::Duration;

use purrlor_protocol::{Attending, CalendarEvent, Coming, EVENT_SOON, Id, MAX_EVENTS, Notice, PAST_EVENTS, Party, Permission, Plan, Reminder, encode};
use sqlx::{FromRow, PgConnection, types::Uuid};

use crate::{App, error::Result, log::now, notify::{self, Job, Said}, read};

/// How often the server looks for what is due.
const LOOK: Duration = Duration::from_secs(5);
/// Whoever wasn't told by then isn't any more: it has been on for a while.
const LATE: i64 = 10 * 60 * 1000;
/// What all of a Space's calendar may take in a frame.
const ROOM: usize = 200 * 1024;

#[derive(FromRow)]
struct Row {
    id: Uuid,
    title: String,
    text: String,
    start_at: i64,
    end_at: Option<i64>,
    channel: Option<Uuid>,
    place: String,
    party: Option<String>,
    listen: bool,
    by: String,
    going: i64,
    interested: i64,
    mine: Option<bool>,
}

fn coming(going: bool) -> Coming {
    if going { Coming::Going } else { Coming::Interested }
}

impl From<Row> for CalendarEvent {
    fn from(row: Row) -> Self {
        let Row { id, title, text, start_at, end_at, channel, place, party, listen, by, going, interested, mine } = row;
        let party = party.map(|url| Party { url, listen });
        Self { id: Id(id), plan: Plan { title, text, start: start_at, end: end_at, channel: channel.map(Id), place, party }, by, going, interested, mine: mine.map(coming) }
    }
}

/// What is coming up, soonest first, and then what was last. `me` adds what they have said.
pub async fn of(db: &mut PgConnection, space: Id, me: Option<Id>) -> Result<Vec<CalendarEvent>> {
    let me = me.map(|me| me.0);
    let next: Vec<Row> = sqlx::query_as("select c.*, a.going as mine from calendar c left join calendar_answers a on a.event = c.id and a.account = $3 where c.space = $1 and over_at > $2 order by start_at, id limit $4")
        .bind(space.0).bind(now()).bind(me).bind(MAX_EVENTS as i64).fetch_all(&mut *db).await?;
    let past: Vec<Row> = sqlx::query_as("select c.*, a.going as mine from calendar c left join calendar_answers a on a.event = c.id and a.account = $3 where c.space = $1 and over_at <= $2 order by start_at desc, id limit $4")
        .bind(space.0).bind(now()).bind(me).bind(PAST_EVENTS as i64).fetch_all(db).await?;
    let mut room = ROOM;
    let fits = |event: &CalendarEvent| {
        let size = encode(event).len();
        let fits = size <= room;
        room = room.saturating_sub(size);
        fits
    };
    Ok(next.into_iter().chain(past).map(CalendarEvent::from).take_while(fits).collect())
}

pub async fn one(db: &mut PgConnection, space: Id, event: Id) -> Result<Option<CalendarEvent>> {
    let row: Option<Row> = sqlx::query_as("select c.*, null::boolean as mine from calendar c where space = $1 and id = $2").bind(space.0).bind(event.0).fetch_optional(db).await?;
    Ok(row.map(Into::into))
}

/// What people of a server have said of what is coming up.
pub async fn attending(db: &mut PgConnection, space: Id, server: &str) -> Result<Vec<Attending>> {
    let rows: Vec<(Uuid, Uuid, bool)> = sqlx::query_as("select a.event, a.account, a.going from calendar_answers a join calendar c on c.id = a.event join accounts p on p.id = a.account where c.space = $1 and c.over_at > $2 and p.server = $3")
        .bind(space.0).bind(now()).bind(server).fetch_all(db).await?;
    Ok(rows.into_iter().map(|(event, account, going)| Attending { event: Id(event), account: Id(account), coming: coming(going) }).collect())
}

/// Whether there is room for this among what is coming up, which already holds it.
pub async fn fits(db: &mut PgConnection, space: Id) -> Result<bool> {
    let (count, size): (i64, i64) = sqlx::query_as("select count(*), coalesce(sum(300 + octet_length(title) + octet_length(text) + octet_length(place) + octet_length(by) + octet_length(coalesce(party, ''))), 0)::bigint from calendar where space = $1 and over_at > $2")
        .bind(space.0).bind(now()).fetch_one(db).await?;
    Ok(count <= MAX_EVENTS as i64 && size <= ROOM as i64)
}

/// Writes an event down as it is. At another time than before it is told of anew. False if there is one with this
/// ID in another Space.
pub async fn store(db: &mut PgConnection, space: Id, event: &CalendarEvent) -> Result<bool> {
    let CalendarEvent { id, plan, by, going, interested, .. } = event;
    let done = sqlx::query(
        "insert into calendar (id, space, title, text, start_at, end_at, over_at, channel, place, party, listen, by, going, interested)
         values ($1, $2, $3, $4, $5, $6, $7, (select id from channels where id = $8 and space = $2), $9, $10, $11, $12, $13, $14)
         on conflict (id) do update set title = $3, text = $4, start_at = $5, end_at = $6, over_at = $7, channel = excluded.channel, place = $9, party = $10, listen = $11,
            going = $13, interested = $14, rung = case when calendar.start_at = $5 then calendar.rung else 0 end
         where calendar.space = $2",
    ).bind(id.0).bind(space.0).bind(&plan.title).bind(&plan.text).bind(plan.start).bind(plan.end).bind(plan.over()).bind(plan.channel.map(|id| id.0)).bind(&plan.place)
        .bind(plan.party.as_ref().map(|party| &party.url)).bind(plan.party.as_ref().is_some_and(|party| party.listen)).bind(by).bind(going).bind(interested).execute(db).await?;
    Ok(done.rows_affected() > 0)
}

/// What someone says of an event, or that they say nothing.
pub async fn answer(db: &mut PgConnection, event: Id, account: Id, coming: Option<Coming>, at: i64) -> Result<()> {
    match coming {
        Some(coming) => sqlx::query("insert into calendar_answers (event, account, going, at) values ($1, $2, $3, $4) on conflict (event, account) do update set going = $3, at = $4")
            .bind(event.0).bind(account.0).bind(coming == Coming::Going).bind(at).execute(db).await?,
        None => sqlx::query("delete from calendar_answers where event = $1 and account = $2").bind(event.0).bind(account.0).execute(db).await?,
    };
    Ok(())
}

/// Counts anew who comes, and says so.
pub async fn count(db: &mut PgConnection, event: Id) -> Result<(i64, i64)> {
    Ok(sqlx::query_as(
        "update calendar set going = (select count(*) from calendar_answers where event = $1 and going), interested = (select count(*) from calendar_answers where event = $1 and not going)
         where id = $1 returning going, interested",
    ).bind(event.0).fetch_one(db).await?)
}

/// What someone waits to be reminded of, soonest first.
pub async fn reminders(db: &mut PgConnection, account: Id) -> Result<Vec<Reminder>> {
    let rows: Vec<(Uuid, Uuid, Uuid, i64)> = sqlx::query_as("select message, space, channel, at from reminders where account = $1 order by at, message").bind(account.0).fetch_all(db).await?;
    Ok(rows.into_iter().map(|(message, space, channel, at)| Reminder { message: Id(message), space: Id(space), channel: Id(channel), at }).collect())
}

/// Looks for what is due for as long as the server runs.
pub fn start(app: App) {
    tokio::spawn(async move {
        let mut often = tokio::time::interval(LOOK);
        often.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            often.tick().await;
            if let Err(error) = look(&app).await {
                tracing::warn!("reminding: {error:?}");
            }
        }
    });
}

async fn look(app: &App) -> Result<()> {
    let at = now();
    let messages: Vec<(Uuid, Uuid, Uuid, Uuid)> = sqlx::query_as("update reminders set rung = true where at <= $1 and not rung returning account, message, space, channel").bind(at).fetch_all(&app.db).await?;
    for (account, message, space, channel) in messages {
        let mut db = app.db.acquire().await?;
        if let Some(notice) = of_message(app, &mut db, Id(account), Reminder { message: Id(message), space: Id(space), channel: Id(channel), at }).await? {
            app.notifier.tell(Job::Remind { account: Id(account), about: Id(message), notice: Box::new(notice) });
        }
    }

    type Due = (Uuid, Uuid, String, String, i64, Option<Uuid>, Option<bool>);
    let events: Vec<Due> = sqlx::query_as(
        "update calendar c set rung = case when was.start_at <= $1 or was.party is null then 2 else 1 end from calendar was join spaces s on s.id = was.space
         where c.id = was.id and (was.rung = 0 and was.start_at <= $1 + $2 or was.rung = 1 and was.start_at <= $1)
         returning c.id, c.space, c.title, s.name, c.start_at, c.channel, case when c.party is not null then c.listen end",
    ).bind(at).bind(EVENT_SOON).fetch_all(&app.db).await?;
    for (event, space, title, place, start, channel, party) in events {
        if at - start > LATE {
            continue;
        }
        let begins = start <= at;
        let body = match party {
            Some(listen) if begins => format!("The {} in {place} begins now.", if listen { "listening party" } else { "watch party" }),
            _ if begins => format!("It begins now, in {place}."),
            _ => match (start - at + 30_000) / 60_000 {
                0 | 1 => format!("Starts in a minute, in {place}."),
                minutes => format!("Starts in {minutes} minutes, in {place}."),
            },
        };
        // To where it is played, for who can go there.
        let url = match channel.filter(|_| begins && party.is_some()) {
            Some(channel) => format!("/s/{space}/{channel}"),
            None => format!("/s/{space}/events"),
        };
        let notice = Notice { title, body, url, tag: format!("event-{event}"), message: None, quiet: false };
        let going: Vec<Uuid> = sqlx::query_scalar("select a.account from calendar_answers a join accounts p on p.id = a.account join members m on m.space = $2 and m.account = a.account where a.event = $1 and a.going and p.server is null")
            .bind(event).bind(space).fetch_all(&app.db).await?;
        for account in going {
            app.notifier.tell(Job::Remind { account: Id(account), about: Id(event), notice: Box::new(notice.clone()) });
        }
    }
    Ok(())
}

/// What a reminder of a message says, if they may still see it.
async fn of_message(app: &App, db: &mut PgConnection, account: Id, Reminder { message, space, channel, .. }: Reminder) -> Result<Option<Notice>> {
    let Some((member, _)) = read::member(app, db, space, account).await? else { return Ok(None) };
    let (Some(there), Some(channel)) = (read::space(app, db, space).await?, read::channels(&app.config.domain, db, space, Some(channel)).await?.pop()) else { return Ok(None) };
    let roles = read::roles(db, space).await?;
    if !there.standing(&roles, &member).can(Permission::ChannelSee, Some(&channel.rules), 0) {
        return Ok(None);
    }
    let row: Option<Said> = sqlx::query_as("select by, text, files, marks from messages where id = $1 and channel = $2 and not deleted")
        .bind(message.0).bind(channel.id.0).fetch_optional(&mut *db).await?;
    // Of a copy not everything is here.
    let body = match row {
        _ if there.dm.is_some() => "A message in your DMs".into(),
        Some(said) => format!("{}: {}", app.notifier.called(app, db, space).await?.name(&app.full_name(&app.stored_name(&said.by))), notify::preview(&said)),
        None if there.server.is_some() => format!("A message in #{} · {}", channel.name, there.name),
        None => return Ok(None),
    };
    Ok(Some(Notice { title: "Reminder".into(), body, url: format!("/s/{space}/{}/{message}", channel.id), tag: format!("remind-{message}"), message: None, quiet: false }))
}
