//! Who is told about what, decided once, here (`docs/protocol.md`, "Notifications"). An app that is open is
//! told over its connection; a device that isn't gets a push a few seconds later, if there is still something
//! to say by then.
//!
//! All of it is after the fact and in memory: sending a message waits for none of it, a slow push service
//! holds up only its own turn, and past a limit a notice is dropped rather than kept.
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use futures_util::future::join_all;
use purrlor_protocol::{Id, Level, Member, Notice, Permission, Space, security_words, text};
use sqlx::types::Uuid;
use tokio::{sync::{Notify, Semaphore, mpsc}, time::{Instant, sleep_until, timeout}};

use crate::{App, error::Result, hub::Wire, push::{Sent, Subscription}, read};

/// Messages and changes waiting to be looked at.
const JOBS: usize = 10_000;
/// Pushes waiting for their time, for everyone and for one person.
const WAITING: usize = 20_000;
const WAITING_EACH: usize = 50;
/// Messages gathered into one of them.
const GATHERED: usize = 100;
/// Pushes on their way at once, and only one of those for any one person.
const AT_ONCE: usize = 32;
const TRIES: u8 = 3;
/// For all the devices of one person.
const TIME: Duration = Duration::from_secs(60);
/// Characters of a message in a notice.
const PREVIEW: usize = 160;

pub enum Job {
    Message { space: Id, channel: Id, message: Id },
    /// `to` is read while the change is made: it may sign those devices out.
    Security { account: Id, what: String, session: Option<Id>, to: Vec<Subscription> },
}

/// What one waiting push is for, which is what more of the same is gathered into.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Key {
    account: Id,
    /// A channel, or nothing for a security change.
    channel: Option<Id>,
    /// Only this device: it is being tried again.
    only: Option<Uuid>,
}

enum What {
    Messages { space: Id, ids: Vec<Id>, seen: Seen },
    Security { what: String, to: Box<Subscription> },
}

/// The connections of apps in use when the newest message came. Nothing is pushed if one of them turns out to
/// have been there: a device that lost its network still counts as in use for a while, and must not be the
/// reason that nobody hears of a message.
#[derive(Clone)]
struct Seen {
    at: Instant,
    by: Vec<Arc<Wire>>,
}

struct Waiting {
    due: Instant,
    tries: u8,
    what: What,
}

/// One person's waiting pushes.
#[derive(Default)]
struct Theirs {
    waiting: Vec<(Key, Waiting)>,
    /// One of theirs is on its way.
    busy: bool,
    /// Where they stand in `order`.
    at: Option<Instant>,
}

/// The pushes waiting, by person, so that finding the next one costs the same however many there are.
#[derive(Default)]
struct Queue {
    people: HashMap<Id, Theirs>,
    /// Whoever has something to send and nothing on its way, soonest first.
    order: BTreeSet<(Instant, Id)>,
    count: usize,
    /// When someone was last rung for a channel, or is to be.
    rang: HashMap<(Id, Id), Instant>,
    /// Forget the old ones of those when there are this many.
    tidy_at: usize,
}

impl Queue {
    /// Puts someone in their place again after a change to what they wait for.
    fn place(&mut self, account: Id) {
        let Some(theirs) = self.people.get_mut(&account) else { return };
        if let Some(at) = theirs.at.take() {
            self.order.remove(&(at, account));
        }
        if theirs.busy {
            return;
        }
        match theirs.waiting.iter().map(|(_, waiting)| waiting.due).min() {
            Some(at) => {
                theirs.at = Some(at);
                self.order.insert((at, account));
            }
            None => drop(self.people.remove(&account)),
        }
    }

    fn waiting(&mut self, key: &Key) -> Option<&mut Waiting> {
        self.people.get_mut(&key.account)?.waiting.iter_mut().find(|(other, _)| other == key).map(|(_, waiting)| waiting)
    }

    /// Adds one, unless one like it waits already or there is no room.
    fn wait(&mut self, key: Key, waiting: Waiting) -> bool {
        let theirs = self.people.get(&key.account).map_or(&[][..], |theirs| &theirs.waiting);
        if self.count >= WAITING || theirs.len() >= WAITING_EACH || theirs.iter().any(|(other, _)| *other == key) {
            return false;
        }
        self.people.entry(key.account).or_default().waiting.push((key, waiting));
        self.count += 1;
        self.place(key.account);
        true
    }

    /// Takes the next one that is due, and holds back the rest of that person's until it is `done`.
    fn take(&mut self) -> Option<(Key, Waiting)> {
        let (_, account) = *self.order.first().filter(|(at, _)| *at <= Instant::now())?;
        let theirs = self.people.get_mut(&account)?;
        let first = theirs.waiting.iter().enumerate().min_by_key(|(_, (_, waiting))| waiting.due).map(|(at, _)| at)?;
        let found = theirs.waiting.swap_remove(first);
        theirs.busy = true;
        self.count -= 1;
        self.place(account);
        Some(found)
    }

    fn done(&mut self, account: Id) {
        if let Some(theirs) = self.people.get_mut(&account) {
            theirs.busy = false;
        }
        self.place(account);
    }

    fn rung(&mut self, about: (Id, Id), at: Instant, gather: Duration) {
        if self.rang.len() > self.tidy_at.max(1000) {
            let now = Instant::now();
            self.rang.retain(|_, then| *then + gather > now);
            self.tidy_at = self.rang.len() * 2;
        }
        self.rang.insert(about, at);
    }
}

pub struct Notifier {
    jobs: mpsc::Sender<Job>,
    queue: Mutex<Queue>,
    wake: Notify,
}

impl Notifier {
    pub fn new() -> (Self, mpsc::Receiver<Job>) {
        let (jobs, rest) = mpsc::channel(JOBS);
        (Self { jobs, queue: Default::default(), wake: Notify::new() }, rest)
    }

    /// Never waits. In a flood some go untold.
    pub fn tell(&self, job: Job) {
        if self.jobs.try_send(job).is_err() {
            tracing::warn!("too much to notify about: one dropped");
        }
    }

    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait(&self, key: Key, waiting: Waiting) {
        if self.queue().wait(key, waiting) {
            self.wake.notify_one();
        }
    }
}

/// Starts deciding and sending.
pub fn start(app: App, mut jobs: mpsc::Receiver<Job>) {
    let deciding = app.clone();
    tokio::spawn(async move {
        while let Some(job) = jobs.recv().await {
            let done = match job {
                Job::Message { space, channel, message } => message_sent(&deciding, space, channel, message).await,
                Job::Security { account, what, session, to } => {
                    security(&deciding, account, &what, session, to);
                    Ok(())
                }
            };
            if let Err(error) = done {
                tracing::warn!("notifying: {error:?}");
            }
        }
    });
    tokio::spawn(sending(app));
}

/// One connection for each of someone's sessions that can show a notice, out of those given.
fn one_each<'a>(wires: impl Iterator<Item = &'a Arc<Wire>>) -> Vec<&'a Arc<Wire>> {
    let mut sessions = HashSet::new();
    wires.filter(|wire| wire.attention().notices && sessions.insert(wire.session)).collect()
}

struct Said {
    by: String,
    text: String,
    files: Option<Vec<u8>>,
}

/// What goes for someone who has chosen nothing: a DM is always worth telling.
fn default_level(space: &Space) -> Level {
    if space.dm.is_some() { Level::All } else { Level::default() }
}

fn short(name: &str) -> &str {
    name.trim_start_matches('@').split(':').next().unwrap_or(name)
}

/// What a notice says of a message: plain words, spoilers hidden, not too long.
fn preview(said: &Said) -> String {
    let line = text::plain(&said.text);
    let line = line.trim();
    if line.is_empty() {
        return if said.files.is_some() { "sent a file".into() } else { String::new() };
    }
    match line.char_indices().nth(PREVIEW) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line.into(),
    }
}

/// How a notice about `count` new messages reads, the newest being this one.
fn notice(space: &Space, channel: (Id, &str), said: &Said, message: Id, count: i64) -> Notice {
    let url = format!("/s/{}/{}", space.id, channel.0);
    if let Some(dm) = &space.dm {
        // The server knows who wrote, and not what.
        let title = match (dm.pair, space.name.as_str()) {
            (true, _) => short(&said.by).to_owned(),
            (false, "") => format!("{} in a group DM", short(&said.by)),
            (false, name) => format!("{} in {name}", short(&said.by)),
        };
        let body = if count > 1 { format!("{} new messages", if count >= 100 { "100+".into() } else { count.to_string() }) } else { "Sent you a message".into() };
        return Notice { title, body, url, tag: channel.0.to_string(), message: Some(message), quiet: false };
    }
    let place = format!("#{} · {}", channel.1, space.name);
    let (title, body) = if count > 1 {
        let count = if count >= 100 { "100+".into() } else { count.to_string() };
        (format!("{count} new in {place}"), format!("{}: {}", short(&said.by), preview(said)))
    } else {
        (format!("{} in {place}", short(&said.by)), preview(said))
    };
    Notice { title, body, url, tag: channel.0.to_string(), message: Some(message), quiet: false }
}

/// Someone who may want to hear of a message.
type Candidate = (Uuid, Vec<Uuid>);

/// A message's sender, text, files and who it mentions.
type Row = (String, String, Option<Vec<u8>>, Option<Vec<Uuid>>);

/// Decides about one new message.
async fn message_sent(app: &App, space_id: Id, channel_id: Id, message: Id) -> Result<()> {
    let mut wires: HashMap<Id, Vec<Arc<Wire>>> = HashMap::new();
    for wire in app.hub.wires() {
        wires.entry(wire.account).or_default().push(wire);
    }
    let connected: Vec<Uuid> = wires.keys().map(|account| account.0).collect();
    let mut db = read::still(&app.db).await?;
    // Most messages mention nobody, in a Space where nobody asked to hear of everything: nothing more to do.
    let wanted: bool = sqlx::query_scalar(
        "select exists (select from messages where id = $3 and mentioned is not null)
            or exists (select from spaces where id = $1 and dm is not null) or exists (select from space_levels where space = $1 and level = 'all') or exists (select from channel_levels where channel = $2 and level = 'all')",
    ).bind(space_id.0).bind(channel_id.0).bind(message.0).fetch_one(&mut *db).await?;
    if !wanted {
        return Ok(());
    }
    let row: Option<Row> = sqlx::query_as("select by, text, files, mentioned from messages where id = $1 and channel = $2 and not deleted")
        .bind(message.0).bind(channel_id.0).fetch_optional(&mut *db).await?;
    let Some((by, said, files, mentioned)) = row else { return Ok(()) };
    let said = Said { by, text: said, files };
    let mentioned = mentioned.unwrap_or_default();
    let (Some(space), Some(channel)) = (read::space(app, &mut db, space_id).await?, read::channels(&mut db, space_id, Some(channel_id)).await?.pop()) else { return Ok(()) };
    let roles = read::roles(&mut db, space_id).await?;
    // Only those who can be reached, and whose level makes this one worth it.
    let candidates: Vec<Candidate> = sqlx::query_as(
        "select m.account, array(select role from member_roles r where r.space = m.space and r.account = m.account)
         from members m join accounts a on a.id = m.account
         left join channel_levels c on c.channel = $2 and c.account = m.account
         left join space_levels s on s.space = m.space and s.account = m.account
         where m.space = $1 and a.name <> $3
            and (m.account = any($5) or exists (select from push_subscriptions p where p.account = m.account))
            and case coalesce(c.level, s.level, $6)
                when 'all' then true
                when 'mentions' then m.space = any($4) or m.account = any($4) or exists (select from member_roles r where r.space = m.space and r.account = m.account and r.role = any($4))
                else false end",
    ).bind(space_id.0).bind(channel_id.0).bind(short(&said.by)).bind(&mentioned).bind(&connected).bind(default_level(&space).name()).fetch_all(&mut *db).await?;
    let reachable: Vec<Uuid> = sqlx::query_scalar("select distinct account from push_subscriptions where account = any($1)")
        .bind(candidates.iter().map(|candidate| candidate.0).collect::<Vec<_>>()).fetch_all(&mut *db).await?;
    let reachable: BTreeSet<Uuid> = reachable.into_iter().collect();
    drop(db);
    let ring = notice(&space, (channel_id, &channel.name), &said, message, 1);
    let (now, delay, gather) = (Instant::now(), app.config.limits.push_delay, app.config.limits.push_gather);
    for (account, held) in candidates {
        let member = Member { account: Id(account), name: String::new(), roles: held.into_iter().map(Id).collect(), timeout: 0, muted: false };
        if !space.standing(&roles, &member).can(Permission::ChannelSee, Some(&channel.rules), 0) {
            continue;
        }
        let theirs = wires.get(&Id(account)).map_or(&[][..], Vec::as_slice);
        let active: Vec<_> = theirs.iter().filter(|wire| wire.attention().active).collect();
        let looking = active.iter().any(|wire| wire.attention().channel == Some(channel_id));
        let tell = if looking {
            Vec::new()
        } else if active.is_empty() {
            one_each(theirs.iter())
        } else {
            // At one device: that one says so, and the others stay quiet.
            one_each(active.iter().copied())
        };
        let key = Key { account: Id(account), channel: Some(channel_id), only: None };
        let push = reachable.contains(&account);
        if tell.is_empty() && !push {
            continue;
        }
        let seen = Seen { at: Instant::now(), by: active.into_iter().cloned().collect() };
        if push {
            seen.by.iter().for_each(|wire| wire.ask());
        }
        let mut queue = app.notifier.queue();
        let last = queue.rang.get(&(key.account, channel_id)).copied();
        for wire in tell {
            wire.notice(Notice { quiet: last.is_some_and(|last| last + gather > now), ..ring.clone() });
        }
        if !push {
            queue.rung((key.account, channel_id), now, gather);
            continue;
        }
        if let Some(Waiting { what: What::Messages { ids, seen: before, .. }, .. }) = queue.waiting(&key) {
            // Gathered: it goes out when it was going to, and speaks of this one too.
            if ids.len() >= GATHERED {
                ids.remove(0);
            }
            ids.push(message);
            *before = seen;
        } else {
            // Not sooner than a while after the last.
            let due = last.map_or(now + delay, |last| (last + gather).max(now + delay));
            if queue.wait(key, Waiting { due, tries: 0, what: What::Messages { space: space_id, ids: vec![message], seen } }) {
                if !looking {
                    queue.rung((key.account, channel_id), due, gather);
                }
                app.notifier.wake.notify_one();
            }
        }
    }
    Ok(())
}

fn security_notice(app: &App, what: &str) -> Notice {
    Notice { title: format!("Your account on {}", app.config.domain), body: security_words(what).into(), url: "/".into(), tag: "security".into(), message: None, quiet: false }
}

/// A security change goes to every device but the one that made it, at once.
fn security(app: &App, account: Id, what: &str, session: Option<Id>, to: Vec<Subscription>) {
    let notice = security_notice(app, what);
    let wires: Vec<_> = app.hub.wires().into_iter().filter(|wire| wire.account == account && Some(wire.session) != session).collect();
    let told: Vec<_> = one_each(wires.iter()).into_iter().filter(|wire| wire.stop.get().is_none()).collect();
    for wire in &told {
        wire.notice(notice.clone());
    }
    for to in to.into_iter().filter(|to| told.iter().all(|wire| wire.session.0 != to.session)) {
        let key = Key { account, channel: None, only: Some(to.id) };
        app.notifier.wait(key, Waiting { due: Instant::now(), tries: 0, what: What::Security { what: what.into(), to: Box::new(to) } });
    }
}

/// Sends what is due, each in a task of its own.
async fn sending(app: App) {
    let room = Arc::new(Semaphore::new(AT_ONCE));
    loop {
        let next = app.notifier.queue().order.first().map(|(due, _)| *due);
        match next {
            Some(due) => tokio::select! {
                () = sleep_until(due) => {}
                () = app.notifier.wake.notified() => {}
            },
            None => app.notifier.wake.notified().await,
        }
        loop {
            let Ok(permit) = room.clone().acquire_owned().await else { return };
            let found = app.notifier.queue().take();
            let Some((key, waiting)) = found else { break };
            let app = app.clone();
            tokio::spawn(async move {
                match timeout(TIME, deliver(&app, key, waiting)).await {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => tracing::warn!("pushing: {error:?}"),
                    Err(_) => tracing::debug!("pushing took too long"),
                }
                app.notifier.queue().done(key.account);
                app.notifier.wake.notify_one();
                drop(permit);
            });
        }
    }
}

/// A message's ID, sender, text, files and whether it mentions them.
type Newest = (Uuid, String, String, Option<Vec<u8>>, bool);

/// What a push about these messages says now, or nothing if there is no longer anything to say.
async fn still_worth_it(app: &App, key: Key, channel_id: Id, space_id: Id, ids: &[Id]) -> Result<Option<Notice>> {
    let mut db = read::still(&app.db).await?;
    let Some((member, _)) = read::member(app, &mut db, space_id, key.account).await? else { return Ok(None) };
    let (Some(space), Some(channel)) = (read::space(app, &mut db, space_id).await?, read::channels(&mut db, space_id, Some(channel_id)).await?.pop()) else { return Ok(None) };
    let roles = read::roles(&mut db, space_id).await?;
    if !space.standing(&roles, &member).can(Permission::ChannelSee, Some(&channel.rules), 0) {
        return Ok(None);
    }
    let level = |name: Option<String>| name.and_then(|name| Level::from_name(&name));
    let chosen: (Option<String>, Option<String>) = sqlx::query_as("select (select level from channel_levels where channel = $1 and account = $3), (select level from space_levels where space = $2 and account = $3)")
        .bind(channel_id.0).bind(space_id.0).bind(key.account.0).fetch_one(&mut *db).await?;
    let level = Level::of(level(chosen.0), level(chosen.1).or(Some(default_level(&space))));
    let at: i64 = sqlx::query_scalar("select last from logs where id = $1").bind(purrlor_protocol::LogId::Space(space_id).to_string()).fetch_one(&mut *db).await?;
    let Some(counts) = read::counts(&mut db, key.account, &member.name, space_id, [channel_id], at).await?.remove(&channel_id) else { return Ok(None) };
    let count = if level == Level::All { counts.unread } else { counts.mentions };
    // The newest of those gathered that is still unread, still there and still for them.
    let mut mine: Vec<Uuid> = member.roles.iter().map(|role| role.0).collect();
    mine.extend([space_id.0, key.account.0]);
    let row: Option<Newest> = sqlx::query_as(
        "select id, by, text, files, coalesce(mentioned && $4, false) from messages
         where id = any($1) and channel = $2 and n > $3 and not deleted and ($5 or coalesce(mentioned && $4, false)) order by n desc limit 1",
    ).bind(ids.iter().map(|id| id.0).collect::<Vec<_>>()).bind(channel_id.0).bind(counts.read).bind(&mine).bind(level == Level::All).fetch_optional(&mut *db).await?;
    let Some((id, by, said, files, mentioned)) = row else { return Ok(None) };
    if !level.wants(mentioned) {
        return Ok(None);
    }
    Ok(Some(notice(&space, (channel_id, &channel.name), &Said { by, text: said, files }, Id(id), count.max(1))))
}

async fn deliver(app: &App, key: Key, waiting: Waiting) -> Result<()> {
    let Waiting { tries, what, .. } = waiting;
    let wires: Vec<_> = app.hub.wires().into_iter().filter(|wire| wire.account == key.account).collect();
    let (notice, devices) = match &what {
        What::Security { what, to } => (security_notice(app, what), vec![(**to).clone()]),
        What::Messages { space, ids, seen } => {
            let Some(channel) = key.channel else { return Ok(()) };
            // They were at a device, or have come to one since, and see it there.
            let there: Vec<Arc<Wire>> = seen.by.iter().cloned().chain(wires.iter().filter(|wire| wire.attention().active).cloned()).collect();
            if there.iter().any(|wire| wire.heard() > seen.at) {
                return Ok(());
            }
            // Give it as long to answer about the newest message as about the first.
            let due = seen.at + app.config.limits.push_delay;
            if !there.is_empty() && due > Instant::now() {
                app.notifier.wait(key, Waiting { due, tries, what });
                return Ok(());
            }
            let Some(notice) = still_worth_it(app, key, channel, *space, ids).await? else { return Ok(()) };
            // Read just before sending: a session that has ended has no row, or is too old. One that may only
            // set up a second step isn't told what is in a channel.
            let devices: Vec<Subscription> = sqlx::query_as(
                "select p.id, p.session, p.endpoint, p.p256dh, p.auth from push_subscriptions p join sessions s on s.id = p.session join accounts a on a.id = p.account
                 where p.account = $1 and ($2::uuid is null or p.id = $2) and s.used_at > now() - make_interval(days => $3)
                    and (not exists (select from settings where second_step_for = 'everyone' or second_step_for = 'admins' and a.admin)
                        or exists (select from passkeys where account = a.id) or exists (select from authenticators where account = a.id))",
            ).bind(key.account.0).bind(key.only).bind(crate::auth::sessions::DAYS).fetch_all(&app.db).await?;
            (notice, devices)
        }
    };
    // Which channel is nobody's business but theirs: a push service sees only a number that stands for it.
    let topic = app.push.topic(key.account, &notice.tag);
    let body = serde_json::to_vec(&notice).unwrap_or_default();
    let (mut sending, mut again) = (Vec::new(), Vec::new());
    for to in devices {
        // It has shown this one itself.
        if wires.iter().any(|wire| wire.session.0 == to.session && notice.message.is_some_and(|message| wire.has_shown(message))) {
            continue;
        }
        sending.push(async {
            let sent = app.push.send(&to, &topic, &body).await;
            (to, sent)
        });
    }
    // All at once, so that a device that doesn't answer holds up none of the others.
    for (to, sent) in join_all(sending).await {
        match sent {
            Sent::Done => {}
            Sent::Gone => {
                sqlx::query("delete from push_subscriptions where id = $1 and endpoint = $2").bind(to.id).bind(&to.endpoint).execute(&app.db).await?;
            }
            Sent::Later => again.push(to),
            Sent::Refused => tracing::debug!("a push was refused"),
        }
    }
    if tries + 1 < TRIES {
        // Each try waits twice as long as the one before.
        let due = Instant::now() + app.config.limits.push_delay * (2 << tries);
        for to in again {
            let key = Key { only: Some(to.id), ..key };
            let what = match &what {
                What::Messages { space, ids, seen } => What::Messages { space: *space, ids: ids.clone(), seen: seen.clone() },
                What::Security { what, .. } => What::Security { what: what.clone(), to: Box::new(to) },
            };
            app.notifier.wait(key, Waiting { due, tries: tries + 1, what });
        }
    }
    Ok(())
}
