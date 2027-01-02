//! A Space's calendar, and what someone wants to be reminded of. `docs/protocol.md`, "The calendar".
use super::*;
use crate::calendar;
use purrlor_protocol::{CalendarEvent, Coming, MAX_REMINDERS, Plan, Reminder};

/// A reminder can't be for a time further off than this, in milliseconds.
const FAR: i64 = 400 * 24 * 60 * 60 * 1000;

impl Doing<'_> {
    /// Checks a plan, with the channel it is in, and takes the room around its texts away.
    async fn planned(&mut self, here: &Here, mut plan: Plan) -> Result<Plan> {
        for text in [&mut plan.title, &mut plan.text, &mut plan.place] {
            *text = text.trim().to_owned();
        }
        if let Some(party) = &mut plan.party {
            party.url = party.url.trim().to_owned();
        }
        if !plan.is_fine() {
            return Err(Code::BadRequest.into());
        }
        if let Some(channel) = plan.channel {
            plan.place.clear();
            let there = here.channel(self.write.db(), channel).await?;
            if there.kind == Kind::Category || plan.party.is_some() && there.kind != Kind::Voice {
                return Err(Code::BadRequest.into());
            }
        }
        self.allowed(here, None, &[&plan.title, &plan.text, &plan.place]).await?;
        Ok(plan)
    }

    /// Takes the lock and checks that they may look after the calendar.
    async fn calendar(&mut self, space: Id) -> Result<(Here, i64)> {
        let (here, last) = self.enter(space).await?;
        if here.space.dm.is_some() {
            return Err(Code::BadRequest.into());
        }
        here.need(Permission::EventManage, None)?;
        Ok((here, last))
    }

    pub(super) async fn event_create(&mut self, space: Id, id: Id, plan: Plan, tell: Option<Id>) -> Done {
        let (here, last) = self.calendar(space).await?;
        if let Some(there) = calendar::one(self.write.db(), space, id).await? {
            // The answer to the first one got lost. It may have been changed since.
            return if there.by == self.who.name { Ok((LogId::Space(space), last)) } else { Err(Code::Conflict.into()) };
        }
        let plan = self.planned(&here, plan).await?;
        let event = CalendarEvent { id, plan, by: self.who.name.clone(), going: 0, interested: 0, mine: None };
        if !calendar::store(self.write.db(), space, &event).await? {
            return Err(Code::Conflict.into());
        }
        if !calendar::fits(self.write.db(), space).await? {
            return Err(Code::TooLarge.into());
        }
        self.note(space, "event.create", &event.plan.title, "").await?;
        let text = tells(&event.plan);
        let done = self.tell(space, Change::EventChanged(event)).await?;
        let Some(channel) = tell else { return Ok(done) };
        let marks = Marks { event: Some(id), ..Marks::default() };
        self.message_send(space, channel, Message { id: Id::new(), by: self.who.name.clone(), text, marks, ..Message::default() }).await
    }

    pub(super) async fn event_change(&mut self, space: Id, id: Id, plan: Plan) -> Done {
        let (here, last) = self.calendar(space).await?;
        let old = calendar::one(self.write.db(), space, id).await?.ok_or(Code::NotFound)?;
        let plan = self.planned(&here, plan).await?;
        if old.plan == plan {
            return Ok((LogId::Space(space), last));
        }
        let event = CalendarEvent { plan, ..old };
        calendar::store(self.write.db(), space, &event).await?;
        if !calendar::fits(self.write.db(), space).await? {
            return Err(Code::TooLarge.into());
        }
        self.note(space, "event.change", &event.plan.title, "").await?;
        self.tell(space, Change::EventChanged(event)).await
    }

    pub(super) async fn event_delete(&mut self, space: Id, id: Id) -> Done {
        let (_, last) = self.calendar(space).await?;
        let Some(event) = calendar::one(self.write.db(), space, id).await? else { return Ok((LogId::Space(space), last)) };
        sqlx::query("delete from calendar where id = $1").bind(id.0).execute(self.write.db()).await?;
        self.note(space, "event.delete", &event.plan.title, "").await?;
        self.tell(space, Change::EventDeleted { event: id }).await
    }

    pub(super) async fn event_answer(&mut self, space: Id, id: Id, coming: Option<Coming>) -> Done {
        let (_, last) = self.enter(space).await?;
        calendar::one(self.write.db(), space, id).await?.ok_or(Code::NotFound)?;
        let me = self.who.account;
        let was: Option<bool> = sqlx::query_scalar("select going from calendar_answers where event = $1 and account = $2").bind(id.0).bind(me.0).fetch_optional(self.write.db()).await?;
        if was == coming.map(|coming| coming == Coming::Going) {
            return Ok((LogId::Space(space), last));
        }
        self.answered(space, id, me, coming).await
    }

    async fn answered(&mut self, space: Id, event: Id, account: Id, coming: Option<Coming>) -> Done {
        let at = self.write.at;
        calendar::answer(self.write.db(), event, account, coming, at).await?;
        let (going, interested) = calendar::count(self.write.db(), event).await?;
        self.tell(space, Change::EventAnswered { event, account, coming, going, interested }).await
    }

    /// Someone who leaves comes to nothing there any more.
    pub(super) async fn comes_no_more(&mut self, space: Id, account: Id) -> Result<()> {
        let at = self.write.at;
        let events: Vec<Uuid> = sqlx::query_scalar("select c.id from calendar c join calendar_answers a on a.event = c.id where c.space = $1 and a.account = $2 and c.over_at > $3 order by c.id")
            .bind(space.0).bind(account.0).bind(at).fetch_all(self.write.db()).await?;
        for event in events {
            self.answered(space, Id(event), account, None).await?;
        }
        Ok(())
    }

    /// Whether the message is there isn't said, as when one is saved.
    pub(super) async fn reminder_set(&mut self, new: Reminder) -> Done {
        let (mine, me, now) = (LogId::Account(self.who.account), self.who.account.0, self.write.at);
        let last = self.write.lock(mine).await?;
        if new.at <= 0 || new.at > now + FAR {
            return Err(Code::BadRequest.into());
        }
        let changed = sqlx::query(
            "insert into reminders (account, message, space, channel, at) values ($1, $2, $3, $4, $5)
             on conflict (account, message) do update set at = $5, rung = false where reminders.at <> $5",
        ).bind(me).bind(new.message.0).bind(new.space.0).bind(new.channel.0).bind(new.at).execute(self.write.db()).await?;
        if changed.rows_affected() == 0 {
            return Ok((mine, last));
        }
        let count: i64 = sqlx::query_scalar("select count(*) from reminders where account = $1").bind(me).fetch_one(self.write.db()).await?;
        if count > MAX_REMINDERS {
            return Err(Code::TooLarge.into());
        }
        Ok((mine, self.write.add(mine, &self.who.name, None, |_| Change::ReminderSet(new)).await?))
    }

    pub(super) async fn reminder_drop(&mut self, message: Id) -> Done {
        let (mine, me) = (LogId::Account(self.who.account), self.who.account.0);
        let last = self.write.lock(mine).await?;
        let gone = sqlx::query("delete from reminders where account = $1 and message = $2").bind(me).bind(message.0).execute(self.write.db()).await?;
        if gone.rows_affected() == 0 {
            return Ok((mine, last));
        }
        Ok((mine, self.write.add(mine, &self.who.name, None, |_| Change::ReminderDropped { message }).await?))
    }
}

/// What the message that tells of an event says, for who can't see the event itself. Nobody's own time is known here.
fn tells(plan: &Plan) -> String {
    let what = match &plan.party {
        Some(party) if party.listen => "Listening party",
        Some(_) => "Watch party",
        None => "New event",
    };
    let place = if plan.place.is_empty() { String::new() } else { format!(", {}", plan.place.lines().next().unwrap_or_default()) };
    format!("{what}: {}{place}", plan.title)
}
