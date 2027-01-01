//! The calendar of a Space, who comes, and being reminded.
#![allow(clippy::unwrap_used)]
mod common;

use std::time::Duration;

use common::{Live, Server, channel_create, peers::{Cat, soon}, server, server_with};
use purrlor_protocol::*;
use sqlx::PgPool;

const HOUR: i64 = 60 * 60 * 1000;

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64
}

fn plan(title: &str, start: i64) -> Plan {
    Plan { title: title.into(), text: "Bring a cushion".into(), start, end: None, channel: None, place: "The window".into(), party: None }
}

fn create(space: Id, event: Id, plan: Plan, tell: Option<Id>) -> Action {
    Action::EventCreate { space, event, plan: Box::new(plan), tell }
}

/// A Space's calendar as an app that just arrived gets it.
async fn calendar(server: &Server, token: &str, space: Id) -> Vec<CalendarEvent> {
    let (_live, frames) = server.hello(token, &[], 1).await;
    frames.into_iter().find_map(|frame| match frame {
        FromServer::Snapshot { state: Snapshot::Space { space: there, events, .. }, .. } if there.id == space => Some(events),
        _ => None,
    }).unwrap()
}

async fn reminders(server: &Server, token: &str) -> Vec<Reminder> {
    let (_live, frames) = server.hello(token, &[], 0).await;
    let FromServer::Snapshot { state: Snapshot::Account { reminders, .. }, .. } = &frames[0] else { panic!("{frames:?}") };
    reminders.clone()
}

async fn listens(live: &mut Live) {
    live.send(FromApp::Use { active: false, here: false, notices: true, channel: None }).await;
}

async fn notice(live: &mut Live) -> Notice {
    loop {
        if let FromServer::Notice(notice) = live.next().await {
            return notice;
        }
    }
}

#[sqlx::test]
async fn events_are_planned_changed_and_cancelled(db: PgPool) {
    let server = server(db).await;
    let (mut mochi, mut luna) = (Cat::new(&server, "mochi").await, Cat::new(&server, "luna").await);
    let (space, channel) = mochi.live.space().await;
    luna.ok(Action::SpaceJoin { space, invite: None, server: None }).await;
    let (event, start) = (Id::new(), now() + 5 * HOUR);

    luna.no(create(space, event, plan("Nap", start), None), Code::Forbidden).await;
    for bad in [
        plan("  ", start), plan("Nap", -5), Plan { end: Some(start - 1), ..plan("Nap", start) }, plan(&"n".repeat(300), start),
        // A party is watched in a voice channel.
        Plan { channel: Some(channel), party: Some(Party { url: "https://youtu.be/dQw4w9WgXcQ".into(), listen: false }), ..plan("Nap", start) },
    ] {
        mochi.no(create(space, event, bad, None), Code::BadRequest).await;
    }
    mochi.no(create(space, event, Plan { channel: Some(Id::new()), ..plan("Nap", start) }, None), Code::NotFound).await;

    let made = mochi.ok(create(space, event, plan(" Nap ", start), Some(channel))).await;
    assert_eq!(mochi.ok(create(space, event, plan("Nap", start), Some(channel))).await, made, "done twice is done once");
    let there = calendar(&server, &luna.token, space).await;
    assert_eq!((there.len(), there[0].plan.title.as_str(), there[0].by.as_str(), there[0].mine), (1, "Nap", mochi.name.as_str(), None));
    let (_, _, messages) = luna.live.open(space, channel, 0).await;
    assert_eq!((messages.len(), messages[0].marks.event, messages[0].text.as_str()), (1, Some(event), "New event: Nap, The window"));

    let answer = |coming| Action::EventAnswer { space, event, coming };
    luna.ok(answer(Some(Coming::Going))).await;
    let again = luna.ok(answer(Some(Coming::Going))).await;
    assert_eq!(luna.ok(answer(Some(Coming::Going))).await, again);
    mochi.ok(answer(Some(Coming::Interested))).await;
    mochi.ok(Action::EventChange { space, event, plan: Box::new(plan("Long nap", start + HOUR)) }).await;
    let there = calendar(&server, &luna.token, space).await;
    assert_eq!((there[0].plan.title.as_str(), there[0].going, there[0].interested, there[0].mine), ("Long nap", 1, 1, Some(Coming::Going)));
    let Ok(Answer::Attending { going, interested }) = mochi.live.get(Query::Attending { space, event }).await else { panic!() };
    assert_eq!((going[0].name.as_str(), interested[0].name.as_str()), (luna.name.as_str(), mochi.name.as_str()));

    // Who leaves doesn't come.
    luna.ok(Action::SpaceLeave { space }).await;
    let there = calendar(&server, &mochi.token, space).await;
    assert_eq!((there[0].going, there[0].interested), (0, 1));
    assert_eq!(luna.live.get(Query::Attending { space, event }).await, Err(Code::NotFound));
    luna.no(answer(Some(Coming::Going)), Code::NotFound).await;

    mochi.ok(Action::EventDelete { space, event }).await;
    mochi.ok(Action::EventDelete { space, event }).await;
    assert!(calendar(&server, &mochi.token, space).await.is_empty());
    mochi.no(answer(None), Code::NotFound).await;
    let Ok(Answer::Audit { lines, .. }) = mochi.live.get(Query::Audit { space, before: None }).await else { panic!() };
    let what: Vec<&str> = lines.iter().map(|line| line.action.as_str()).filter(|what| what.starts_with("event.")).collect();
    assert_eq!(what, ["event.delete", "event.change", "event.create"]);
}

#[sqlx::test]
async fn an_event_of_another_space_cannot_be_reached_through_ones_own(db: PgPool) {
    let server = server(db).await;
    let (mut mochi, mut luna) = (Cat::new(&server, "mochi").await, Cat::new(&server, "luna").await);
    let (theirs, _) = mochi.live.space().await;
    let (own, channel) = luna.live.space().await;
    let event = Id::new();
    mochi.ok(create(theirs, event, plan("Secret nap", now() + HOUR), None)).await;
    luna.no(create(own, event, plan("Mine", now() + HOUR), None), Code::Conflict).await;
    luna.no(Action::EventChange { space: own, event, plan: Box::new(plan("Mine", now() + HOUR)) }, Code::NotFound).await;
    luna.no(Action::EventAnswer { space: own, event, coming: Some(Coming::Going) }, Code::NotFound).await;
    luna.ok(Action::EventDelete { space: own, event }).await;
    let Ok(Answer::Attending { going, interested }) = luna.live.get(Query::Attending { space: own, event }).await else { panic!() };
    assert!(going.is_empty() && interested.is_empty());
    assert_eq!(calendar(&server, &mochi.token, theirs).await[0].plan.title, "Secret nap");
    // Nor does one point to a channel of elsewhere.
    mochi.no(create(theirs, Id::new(), Plan { channel: Some(channel), ..plan("There", now() + HOUR) }, None), Code::NotFound).await;
}

#[sqlx::test]
async fn who_goes_is_told_before_it_begins(db: PgPool) {
    let server = server_with(db, |config| config.limits.push_delay = Duration::from_millis(300)).await;
    let (mut mochi, mut luna) = (Cat::new(&server, "mochi").await, Cat::new(&server, "luna").await);
    let (space, _) = mochi.live.space().await;
    luna.ok(Action::SpaceJoin { space, invite: None, server: None }).await;
    let sofa = Id::new();
    mochi.ok(Action::ChannelCreate { space, channel: sofa, name: "sofa".into(), kind: Kind::Voice, parent: None, rules: vec![] }).await;
    let (later, party) = (Id::new(), Id::new());
    mochi.ok(create(space, later, plan("Tomorrow", now() + 24 * HOUR), None)).await;
    let film = Plan { channel: Some(sofa), place: String::new(), party: Some(Party { url: "https://youtu.be/dQw4w9WgXcQ".into(), listen: false }), ..plan("Birds", now() + 20 * 60_000) };
    mochi.ok(create(space, party, film, None)).await;
    for event in [later, party] {
        luna.ok(Action::EventAnswer { space, event, coming: Some(Coming::Going) }).await;
    }
    listens(&mut luna.live).await;
    // Time passes.
    sqlx::query("update calendar set start_at = $2 where id = $1").bind(party.0).bind(now() + 10 * 60_000).execute(&server.db).await.unwrap();
    let soon = notice(&mut luna.live).await;
    assert_eq!((soon.title.as_str(), soon.body.as_str(), soon.url), ("Birds", "Starts in 10 minutes, in Cats.", format!("/s/{space}/events")));
    sqlx::query("update calendar set start_at = $2 where id = $1").bind(party.0).bind(now()).execute(&server.db).await.unwrap();
    let begins = notice(&mut luna.live).await;
    assert_eq!((begins.body.as_str(), begins.url), ("The watch party in Cats begins now.", format!("/s/{space}/{sofa}")));
    let rung: Vec<i16> = sqlx::query_scalar("select rung from calendar order by start_at").fetch_all(&server.db).await.unwrap();
    assert_eq!(rung, [2, 0]);
}

#[sqlx::test]
async fn messages_come_back_when_one_asked_for_it(db: PgPool) {
    let server = server_with(db, |config| config.limits.push_delay = Duration::from_millis(300)).await;
    let (mut mochi, mut luna) = (Cat::new(&server, "mochi").await, Cat::new(&server, "luna").await);
    let (space, channel) = mochi.live.space().await;
    luna.ok(Action::SpaceJoin { space, invite: None, server: None }).await;
    let (message, _) = mochi.live.say(space, channel, "Buy **tuna**").await;
    let (gone, _) = mochi.live.say(space, channel, "Nothing").await;
    let remind = |message, at| Action::ReminderSet(Reminder { message, space, channel, at });
    luna.no(remind(message, now() + 500 * 24 * HOUR), Code::BadRequest).await;
    luna.ok(remind(message, now() + HOUR)).await;
    luna.ok(remind(gone, now() + 2 * HOUR)).await;
    mochi.ok(Action::MessageDelete { space, channel, message: gone }).await;
    assert_eq!(reminders(&server, &luna.token).await.iter().map(|one| one.message).collect::<Vec<_>>(), [message, gone]);
    assert!(reminders(&server, &mochi.token).await.is_empty(), "nobody else knows");
    let Ok(Answer::Saved { saved, .. }) = luna.live.get(Query::Reminders {}).await else { panic!() };
    assert_eq!(saved.iter().map(|one| one.message.as_ref().map(|message| message.text.as_str())).collect::<Vec<_>>(), [Some("Buy **tuna**"), None]);

    listens(&mut luna.live).await;
    luna.ok(remind(gone, now() - 1)).await;
    luna.ok(remind(message, now() - 1)).await;
    let told = notice(&mut luna.live).await;
    assert_eq!((told.title.as_str(), told.body.as_str(), told.url), ("Reminder", "mochi: Buy tuna", format!("/s/{space}/{channel}/{message}")));
    luna.ok(Action::ReminderDrop { message }).await;
    luna.ok(Action::ReminderDrop { message }).await;
    assert_eq!(reminders(&server, &luna.token).await.len(), 1);

    // Where one can't look any more nothing is told of.
    let hidden = Id::new();
    mochi.ok(channel_create(space, hidden, "plans")).await;
    let (secret, _) = mochi.live.say(space, hidden, "For two").await;
    luna.ok(Action::ReminderSet(Reminder { message: secret, space, channel: hidden, at: now() + HOUR })).await;
    mochi.ok(Action::MemberKick { space, account: luna.id, reason: String::new() }).await;
    luna.ok(Action::ReminderSet(Reminder { message: secret, space, channel: hidden, at: now() - 1 })).await;
    soon("it is done with", || async { sqlx::query_scalar::<_, bool>("select rung from reminders where message = $1").bind(secret.0).fetch_one(&server.db).await.unwrap().then_some(()) }).await;
    let Ok(Answer::Saved { saved, .. }) = luna.live.get(Query::Reminders {}).await else { panic!() };
    assert!(saved.iter().all(|one| one.message.is_none()));
}
