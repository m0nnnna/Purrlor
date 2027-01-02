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
use purrlor_protocol::{Activity, Channel, Happened, Hearing, Id, Level, Member, Mentions, Notice, Permission, Role, Space, names::{Called, full}, security_words};
use sqlx::{PgConnection, types::Uuid};
use tokio::{sync::{Notify, Semaphore, mpsc}, time::{Instant, sleep_until, timeout}};

use crate::{App, error::Result, hub::Wire, metrics, posts, push::{Sent, Subscription}, read};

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
/// Likes are gathered for this many times as long.
const QUIETER: u32 = 20;
/// For all the devices of one person.
const TIME: Duration = Duration::from_secs(60);

pub enum Job {
    Message { space: Id, channel: Id, message: Id },
    /// A post is in, for those who watch a feed.
    Post(Id),
    /// It is gone, or for other people now.
    PostGone(Id),
    /// Something happened to someone's post, or to them, as number `n`.
    Activity { account: Id, post: Option<Id>, n: i64, what: Happened },
    /// What someone hasn't seen of that is less than it was.
    Unseen(Id),
    /// Something was reported, for those who look after its Space and for the server's admins.
    Report(Id),
    /// Someone found a bug.
    Bug(Id),
    /// Something someone wanted to be told of at this time: `about` is a message or an event.
    Remind { account: Id, about: Id, notice: Box<Notice> },
    /// `to` is read while the change is made: it may sign those devices out.
    Security { account: Id, what: String, session: Option<Id>, to: Vec<Subscription> },
}

/// What one waiting push is for, which is what more of the same is gathered into.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    account: Id,
    /// A channel or a post, or nothing for a security change.
    channel: Option<Id>,
    /// Likes and the like. They wait longer, and hold up nothing that matters more.
    quiet: bool,
    /// Only this device: it is being tried again.
    only: Option<Uuid>,
}

enum What {
    Messages { space: Id, ids: Vec<Id>, seen: Seen },
    /// What happened on a post from number `from` on, or on none.
    Activity { post: Option<Id>, from: i64, seen: Seen },
    /// Reports in a Space, or anywhere for an admin.
    Reports { report: Id, seen: Seen },
    Remind { notice: Box<Notice>, seen: Seen },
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
    rang: HashMap<Key, Instant>,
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

    fn rung(&mut self, about: Key, at: Instant, gather: Duration) {
        if self.rang.len() > self.tidy_at.max(1000) {
            let now = Instant::now();
            self.rang.retain(|_, then| *then + gather * QUIETER > now);
            self.tidy_at = self.rang.len() * 2;
        }
        self.rang.insert(about, at);
    }
}

pub struct Notifier {
    jobs: mpsc::Sender<Job>,
    queue: Mutex<Queue>,
    wake: Notify,
    /// What people are called in the Spaces that were told of last, and since when.
    called: Mutex<HashMap<Id, (Instant, Arc<Called>)>>,
}

/// How many Spaces that is, and how long it may be used: a server may change it that isn't this one.
const CALLED: usize = 20;
const CALLED_FOR: Duration = Duration::from_secs(60);

impl Notifier {
    pub fn new() -> (Self, mpsc::Receiver<Job>) {
        let (jobs, rest) = mpsc::channel(JOBS);
        (Self { jobs, queue: Default::default(), wake: Notify::new(), called: Default::default() }, rest)
    }

    /// Never waits. In a flood some go untold.
    pub fn tell(&self, job: Job) {
        if self.jobs.try_send(job).is_err() {
            tracing::warn!("too much to notify about: one dropped");
        }
    }

    /// Someone is called something else in these Spaces.
    pub fn renamed(&self, spaces: &[Id]) {
        let mut called = self.called.lock().unwrap_or_else(PoisonError::into_inner);
        spaces.iter().for_each(|space| drop(called.remove(space)));
    }

    /// What everyone in a Space is called, told apart as apps do it.
    pub(crate) async fn called(&self, app: &App, db: &mut PgConnection, space: Id) -> Result<Arc<Called>> {
        let known = || self.called.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, called)) = known().get(&space).filter(|(since, _)| since.elapsed() < CALLED_FOR) {
            return Ok(called.clone());
        }
        let since = Instant::now();
        let people: Vec<(String, String, String)> = sqlx::query_as("select a.name, m.nick, coalesce(p.display, '') from members m join accounts a on a.id = m.account left join profiles p on p.account = a.id where m.space = $1")
            .bind(space.0).fetch_all(db).await?;
        let people: Vec<_> = people.into_iter().map(|(name, nick, display)| (app.full_name(&name), nick, display)).collect();
        let displays = people.iter().filter(|(_, _, display)| !display.is_empty()).map(|(name, _, display)| (name.clone(), display.clone())).collect();
        let called = Arc::new(Called::new(people.iter().map(|(name, nick, _)| (name.as_str(), nick.as_str())), Arc::new(displays), &app.config.domain));
        let mut known = known();
        known.retain(|_, (since, _)| since.elapsed() < CALLED_FOR);
        if known.len() < CALLED {
            known.insert(space, (since, called.clone()));
        }
        Ok(called)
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
                Job::Post(post) => posts::announce(&deciding, post).await,
                Job::PostGone(post) => {
                    deciding.hub.wires().iter().for_each(|wire| wire.not_fresh(post));
                    Ok(())
                }
                Job::Activity { account, post, n, what } => happened(&deciding, account, post, n, what).await,
                Job::Unseen(account) => {
                    deciding.hub.wires().iter().filter(|wire| wire.account == account).for_each(|wire| wire.recount());
                    Ok(())
                }
                Job::Report(report) => reported(&deciding, report).await,
                Job::Bug(bug) => bug_reported(&deciding, bug).await,
                Job::Remind { account, about, notice } => remind(&deciding, account, about, *notice).await,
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

#[derive(sqlx::FromRow)]
pub(crate) struct Said {
    pub by: String,
    pub text: String,
    pub files: Option<Vec<u8>>,
    pub marks: Option<Vec<u8>>,
    /// Who it is to, as far as that is asked for.
    #[sqlx(default)]
    pub mentions: Option<Vec<u8>>,
    #[sqlx(default)]
    pub mentioned: Option<Vec<Uuid>>,
    #[sqlx(default)]
    pub reply: Option<Uuid>,
}

/// What goes for someone who has chosen nothing: a DM is always worth telling.
fn default_level(space: &Space) -> Level {
    if space.dm.is_some() { Level::All } else { Level::default() }
}

/// What is said of a message marked NSFW.
pub(crate) const COVERED: &str = "sent something marked NSFW";

/// What a notice says of a message.
pub(crate) fn preview(said: &Said) -> String {
    if said.marks.as_deref().and_then(|marks| purrlor_protocol::decode::<purrlor_protocol::Marks>(marks).ok()).is_some_and(|marks| marks.nsfw) {
        return COVERED.into();
    }
    let line = posts::preview(&said.text);
    if line.is_empty() && said.files.is_some() { "sent a file".into() } else { line }
}

/// What someone wants to be told of besides what each Space is set to.
pub(crate) async fn hearing(db: &mut PgConnection, account: Id) -> Result<Hearing> {
    let row: Option<(bool, bool, bool, Vec<String>)> = sqlx::query_as("select likes, comments, follows, words from hearing where account = $1").bind(account.0).fetch_optional(db).await?;
    Ok(row.map_or_else(Hearing::default, |(likes, comments, follows, words)| Hearing { likes, comments, follows, words }))
}

/// Notes a message on the pages of those it is to by name: whoever it mentions or answers, and who listens for one of
/// its words. A mention of everyone or of a role is only counted. Gives those who have something new.
async fn note(app: &App, db: &mut PgConnection, (space, roles, channel): (&Space, &[Role], &Channel), message: Id, said: &Said) -> Result<Vec<Uuid>> {
    let Some(mentioned) = said.mentioned.as_deref().filter(|_| space.dm.is_none()) else { return Ok(Vec::new()) };
    let people: Vec<Candidate> = sqlx::query_as(
        "select m.account, array(select role from member_roles r where r.space = m.space and r.account = m.account) from members m join accounts a on a.id = m.account
         where m.space = $1 and m.account = any($2) and a.server is null",
    ).bind(space.id.0).bind(mentioned).fetch_all(&mut *db).await?;
    let see: Vec<Uuid> = people.into_iter().filter(|(account, held)| sees(space, roles, channel, *account, held)).map(|(account, _)| account).collect();
    if see.is_empty() {
        return Ok(Vec::new());
    }
    let named: Mentions = said.mentions.as_deref().and_then(|mentions| purrlor_protocol::decode(mentions).ok()).unwrap_or_default();
    let named: Vec<String> = named.people.iter().map(|name| app.stored_name(name)).collect();
    let answers: Option<String> = match said.reply {
        Some(reply) => sqlx::query_scalar("select by from messages where id = $1").bind(reply).fetch_optional(&mut *db).await?,
        None => None,
    };
    // Where they asked to hear nothing it is there to be found, and no more than that.
    Ok(sqlx::query_scalar(
        "insert into activity (id, account, at, what, by, message, space, channel, place, said, seen)
         select gen_random_uuid(), a.id, m.at, case when a.name = any($4) then 'called' when a.name = $5 then 'answered' else 'word' end, b.id, m.id, $6, m.channel, m.n, $7,
            coalesce(c.level, s.level, 'mentions') = 'nothing' or coalesce(r.n >= m.n, false)
         from messages m join accounts b on b.name = $2 cross join unnest($3::uuid[]) v(id) join accounts a on a.id = v.id
            left join channel_levels c on c.channel = m.channel and c.account = a.id left join space_levels s on s.space = $6 and s.account = a.id left join read_markers r on r.channel = m.channel and r.account = a.id
         where m.id = $1 and not m.deleted on conflict do nothing returning account",
    ).bind(message.0).bind(app.stored_name(&said.by)).bind(see).bind(named).bind(answers.map(|name| app.stored_name(&name))).bind(space.id.0).bind(preview(said)).fetch_all(db).await?)
}

fn sees(space: &Space, roles: &[Role], channel: &Channel, account: Uuid, held: &[Uuid]) -> bool {
    let member = Member { account: Id(account), name: String::new(), roles: held.iter().copied().map(Id).collect(), timeout: 0, muted: false, nick: String::new() };
    space.standing(roles, &member).can(Permission::ChannelSee, Some(&channel.rules), 0)
}

/// How a notice about `count` new messages reads, the newest being this one.
async fn notice(app: &App, db: &mut PgConnection, space: &Space, channel: (Id, &str), said: &Said, message: Id, count: i64) -> Result<Notice> {
    let by = if space.dm.is_some() {
        // Anyone can write to someone, so it says which account that is.
        let display: Option<String> = sqlx::query_scalar("select p.display from profiles p join accounts a on a.id = p.account where a.name = $1").bind(app.stored_name(&said.by)).fetch_optional(db).await?;
        full(&display.unwrap_or_default(), &said.by, &app.config.domain)
    } else {
        app.notifier.called(app, db, space.id).await?.name(&app.full_name(&app.stored_name(&said.by))).into_owned()
    };
    let url = format!("/s/{}/{}", space.id, channel.0);
    if let Some(dm) = &space.dm {
        // The server knows who wrote, and not what.
        let title = match (dm.pair, space.name.as_str()) {
            (true, _) => by,
            (false, "") => format!("{by} in a group DM"),
            (false, name) => format!("{by} in {name}"),
        };
        let body = if count > 1 { format!("{} new messages", if count >= 100 { "100+".into() } else { count.to_string() }) } else { "Sent you a message".into() };
        return Ok(Notice { title, body, url, tag: channel.0.to_string(), message: Some(message), quiet: false });
    }
    let place = format!("#{} · {}", channel.1, space.name);
    let (title, body) = if count > 1 {
        let count = if count >= 100 { "100+".into() } else { count.to_string() };
        (format!("{count} new in {place}"), format!("{by}: {}", preview(said)))
    } else {
        (format!("{by} in {place}"), preview(said))
    };
    Ok(Notice { title, body, url, tag: channel.0.to_string(), message: Some(message), quiet: false })
}

/// Someone who may want to hear of a message.
type Candidate = (Uuid, Vec<Uuid>);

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
    let said: Option<Said> = sqlx::query_as("select by, text, files, marks, mentions, mentioned, reply from messages where id = $1 and channel = $2 and not deleted")
        .bind(message.0).bind(channel_id.0).fetch_optional(&mut *db).await?;
    let Some(said) = said else { return Ok(()) };
    let mentioned = said.mentioned.clone().unwrap_or_default();
    let (Some(space), Some(channel)) = (read::space(app, &mut db, space_id).await?, read::channels(&app.config.domain, &mut db, space_id, Some(channel_id)).await?.pop()) else { return Ok(()) };
    let roles = read::roles(&mut db, space_id).await?;
    // Only those who can be reached, and whose level makes this one worth it.
    let candidates: Vec<Candidate> = sqlx::query_as(
        "select m.account, array(select role from member_roles r where r.space = m.space and r.account = m.account)
         from members m join accounts a on a.id = m.account
         left join channel_levels c on c.channel = $2 and c.account = m.account
         left join space_levels s on s.space = m.space and s.account = m.account
         where m.space = $1 and a.name <> $3 and not exists (select from blocks b join accounts w on w.id = b.blocked where b.account = m.account and w.name = $3)
            and (m.account = any($5) or exists (select from push_subscriptions p where p.account = m.account))
            and case coalesce(c.level, s.level, $6)
                when 'all' then true
                when 'mentions' then m.space = any($4) or m.account = any($4) or exists (select from member_roles r where r.space = m.space and r.account = m.account and r.role = any($4))
                else false end",
    ).bind(space_id.0).bind(channel_id.0).bind(app.stored_name(&said.by)).bind(&mentioned).bind(&connected).bind(default_level(&space).name()).fetch_all(&mut *db).await?;
    let reachable: Vec<Uuid> = sqlx::query_scalar("select distinct account from push_subscriptions where account = any($1)")
        .bind(candidates.iter().map(|candidate| candidate.0).collect::<Vec<_>>()).fetch_all(&mut *db).await?;
    let reachable: BTreeSet<Uuid> = reachable.into_iter().collect();
    drop(db);
    for account in note(app, &mut *app.db.acquire().await?, (&space, &roles, &channel), message, &said).await? {
        wires.get(&Id(account)).into_iter().flatten().for_each(|wire| wire.recount());
    }
    if candidates.is_empty() {
        return Ok(());
    }
    let ring = notice(app, &mut *app.db.acquire().await?, &space, (channel_id, &channel.name), &said, message, 1).await?;
    for (account, held) in candidates {
        if !sees(&space, &roles, &channel, account, &held) {
            continue;
        }
        let theirs = wires.get(&Id(account)).map_or(&[][..], Vec::as_slice);
        let key = Key { account: Id(account), channel: Some(channel_id), quiet: false, only: None };
        ring_for(app, key, theirs, reachable.contains(&account), &ring, |seen| What::Messages { space: space_id, ids: vec![message], seen });
    }
    Ok(())
}

/// Tells one person of something: at once where they are connected, and with a push later if that may not do.
/// `more` makes what to say then.
fn ring_for(app: &App, key: Key, theirs: &[Arc<Wire>], push: bool, ring: &Notice, more: impl FnOnce(Seen) -> What) {
    let (now, delay) = (Instant::now(), app.config.limits.push_delay);
    let gather = app.config.limits.push_gather * if key.quiet { QUIETER } else { 1 };
    let active: Vec<_> = theirs.iter().filter(|wire| wire.attention().active).collect();
    let looking = active.iter().any(|wire| wire.attention().channel == key.channel);
    let tell = if looking {
        Vec::new()
    } else if active.is_empty() {
        one_each(theirs.iter())
    } else {
        // At one device: that one says so, and the others stay quiet.
        one_each(active.iter().copied())
    };
    if tell.is_empty() && !push {
        return;
    }
    let seen = Seen { at: Instant::now(), by: active.into_iter().cloned().collect() };
    if push {
        seen.by.iter().for_each(|wire| wire.ask());
    }
    let mut queue = app.notifier.queue();
    let last = queue.rang.get(&key).copied();
    for wire in tell {
        wire.notice(Notice { quiet: ring.quiet || last.is_some_and(|last| last + gather > now), ..ring.clone() });
    }
    if !push {
        queue.rung(key, now, app.config.limits.push_gather);
        return;
    }
    let new = more(seen);
    if let Some(waiting) = queue.waiting(&key) {
        // Gathered: it goes out when it was going to, and speaks of this one too.
        match (&mut waiting.what, new) {
            (What::Messages { ids, seen, .. }, What::Messages { ids: new, seen: newest, .. }) => {
                if ids.len() >= GATHERED {
                    ids.remove(0);
                }
                ids.extend(new);
                *seen = newest;
            }
            (What::Activity { seen, .. }, What::Activity { seen: newest, .. }) => *seen = newest,
            (What::Reports { seen, report }, What::Reports { seen: newest, report: new }) => (*seen, *report) = (newest, new),
            (What::Remind { seen, notice }, What::Remind { seen: newest, notice: new }) => (*seen, *notice) = (newest, new),
            _ => {}
        }
        return;
    }
    // Not sooner than a while after the last.
    let due = last.map_or(now + delay, |last| (last + gather).max(now + delay));
    if queue.wait(key, Waiting { due, tries: 0, what: new }) {
        if !looking {
            queue.rung(key, due, app.config.limits.push_gather);
        }
        app.notifier.wake.notify_one();
    }
}

/// Decides about one thing that happened to someone's post.
async fn happened(app: &App, account: Id, post: Option<Id>, n: i64, what: Happened) -> Result<()> {
    let (theirs, quiet) = (app.hub.wires().into_iter().filter(|wire| wire.account == account).collect::<Vec<Arc<Wire>>>(), what.quiet());
    theirs.iter().for_each(|wire| wire.recount());
    let mut db = app.db.acquire().await?;
    let push: bool = sqlx::query_scalar("select exists (select from push_subscriptions where account = $1)").bind(account.0).fetch_one(&mut *db).await?;
    if theirs.is_empty() && !push {
        return Ok(());
    }
    // It is on the page with the others either way.
    let wants = hearing(&mut db, account).await?;
    drop(db);
    let wanted = match what {
        Happened::Like | Happened::Repost => wants.likes,
        Happened::Comment | Happened::Thread => wants.comments,
        Happened::Follow => wants.follows,
        _ => true,
    };
    if !wanted {
        return Ok(());
    }
    let Some(ring) = about_post(app, account, post, n, quiet).await? else { return Ok(()) };
    ring_for(app, Key { account, channel: Some(post.unwrap_or(account)), quiet, only: None }, &theirs, push, &ring, |seen| What::Activity { post, from: n, seen });
    Ok(())
}

/// What to say of what happened on a post from a number on, if they haven't seen it and it is still so.
async fn about_post(app: &App, account: Id, post: Option<Id>, from: i64, quiet: bool) -> Result<Option<Notice>> {
    let mut db = app.db.acquire().await?;
    let new = posts::unseen_on(app, &mut db, account, post, from, quiet).await?;
    let Some(newest) = new.first() else { return Ok(None) };
    let (by, count) = (full(&newest.by.display, &newest.by.name, &app.config.domain), new.len());
    let title = if quiet {
        // Whoever likes it and reposts it is one person.
        let did = did(newest);
        let others = new.iter().filter(|each| self::did(each) == did && each.by.account != newest.by.account).map(|each| each.by.account).collect::<BTreeSet<_>>().len();
        match others {
            0 => format!("{by} {did}"),
            1 => format!("{by} and 1 other {did}"),
            99.. => format!("{by} and 99+ others {did}"),
            _ => format!("{by} and {others} others {did}"),
        }
    } else if post.is_none() && count > 1 {
        format!("{by} and {} others take commissions", count - 1)
    } else if count > 1 {
        format!("{} new on a post", if count >= 100 { "100+".into() } else { count.to_string() })
    } else {
        said(newest, &by)
    };
    let Some(post) = post else {
        // To their profile, or to all of them.
        let url = if count == 1 { format!("/u/{}", app.stored_name(&newest.by.name)) } else { "/activity".into() };
        return Ok(Some(Notice { title, body: String::new(), url, tag: if quiet { "follows".into() } else { "commissions".into() }, message: Some(newest.id), quiet }));
    };
    let text = if newest.text.is_empty() { "A picture or video".into() } else { newest.text.clone() };
    let body = if !quiet && count > 1 { format!("{by}: {text}") } else { text };
    let tag = if quiet { format!("likes-{post}") } else { format!("post-{post}") };
    // What somebody says about it is in a post of theirs.
    let page = newest.about.filter(|_| newest.quote && count == 1).unwrap_or(post);
    Ok(Some(Notice { title, body, url: format!("/p/{page}"), tag, message: Some(newest.id), quiet }))
}

/// What makes no sound, in words.
fn did(what: &Activity) -> &'static str {
    match (what.what, what.quote, what.remark) {
        (Happened::Follow, ..) => "followed you",
        (Happened::Repost, false, false) => "reposted your post",
        (Happened::Repost, false, true) => "reposted your comment",
        (Happened::Repost, true, false) => "quoted your post",
        (Happened::Repost, true, true) => "quoted your comment",
        _ if what.about.is_some() => "liked your comment",
        _ => "liked your post",
    }
}

fn said(what: &Activity, by: &str) -> String {
    match (what.what, what.about) {
        (Happened::Reply, _) => format!("{by} replied to your comment"),
        (Happened::Thread, _) => format!("{by} replied in a thread you’re in"),
        (Happened::Tagged, Some(_)) => format!("{by} tagged you in a picture in a comment"),
        (Happened::Tagged, None) => format!("{by} tagged you in a picture"),
        (Happened::Open, _) => format!("{by} takes commissions again"),
        (Happened::Mention, Some(_)) => format!("{by} mentioned you in a comment"),
        (Happened::Mention, None) => format!("{by} mentioned you in a post"),
        _ => format!("{by} commented on your post"),
    }
}

fn security_notice(app: &App, what: &str) -> Notice {
    Notice { title: format!("Your account on {}", app.config.domain), body: security_words(what).into(), url: "/".into(), tag: "security".into(), message: None, quiet: false }
}

/// A security change goes to every device but the one that made it, at once.
/// Tells whoever is to look at a report that there is one.
async fn reported(app: &App, report: Id) -> Result<()> {
    let mut db = read::still(&app.db).await?;
    let row: Option<(Option<Uuid>, Uuid)> = sqlx::query_as("select space, by from reports where id = $1").bind(report.0).fetch_optional(&mut *db).await?;
    let Some((space, by)) = row else { return Ok(()) };
    // Each hears of it once, as someone of that Space if they can be.
    let mut to: HashMap<Uuid, Option<Id>> = sqlx::query_scalar("select id from accounts where admin and server is null").fetch_all(&mut *db).await?.into_iter().map(|account| (account, None)).collect();
    if let Some(space) = space.map(Id) && let Some(there) = read::space(app, &mut db, space).await? {
        let roles = read::roles(&mut db, space).await?;
        let few: Vec<(Uuid, Vec<Uuid>)> = sqlx::query_as(
            "select m.account, array(select role from member_roles r where r.space = m.space and r.account = m.account) from members m join accounts a on a.id = m.account
             where m.space = $1 and a.server is null and (m.account = $2 or exists (select from member_roles r where r.space = m.space and r.account = m.account))",
        ).bind(space.0).bind(there.owner.0).fetch_all(&mut *db).await?;
        for (account, held) in few {
            let member = Member { account: Id(account), name: String::new(), roles: held.into_iter().map(Id).collect(), timeout: 0, muted: false, nick: String::new() };
            if there.standing(&roles, &member).can(Permission::ReportReview, None, 0) {
                to.insert(account, Some(space));
            }
        }
    }
    to.remove(&by);
    let push: BTreeSet<Uuid> = sqlx::query_scalar("select distinct account from push_subscriptions where account = any($1)").bind(to.keys().copied().collect::<Vec<_>>()).fetch_all(&mut *db).await?.into_iter().collect();
    drop(db);
    let wires = app.hub.wires();
    for (account, space) in to {
        let Some(ring) = about_report(app, report, space.is_some()).await? else { return Ok(()) };
        let theirs: Vec<Arc<Wire>> = wires.iter().filter(|wire| wire.account.0 == account).cloned().collect();
        ring_for(app, Key { account: Id(account), channel: space, quiet: false, only: None }, &theirs, push.contains(&account), &ring, |seen| What::Reports { report, seen });
    }
    Ok(())
}

/// Tells the admins of a bug report, but for who sent it.
async fn bug_reported(app: &App, bug: Id) -> Result<()> {
    let row: Option<(String, String, String, Option<Uuid>)> = sqlx::query_as("select by, project, left(text, 200), account from bug_reports where id = $1 and done_at is null").bind(bug.0).fetch_optional(&app.db).await?;
    let Some((by, project, text, from)) = row else { return Ok(()) };
    let ring = Notice { title: format!("Bug report: {project}"), body: format!("{}: {}", app.stored_name(&by), text.replace('\n', " ")), url: "/admin/bugs".into(), tag: "bugs".into(), message: None, quiet: false };
    let admins: Vec<Uuid> = sqlx::query_scalar("select id from accounts where admin and server is null and id is distinct from $1").bind(from).fetch_all(&app.db).await?;
    for account in admins {
        remind(app, Id(account), bug, ring.clone()).await?;
    }
    Ok(())
}

async fn remind(app: &App, account: Id, about: Id, ring: Notice) -> Result<()> {
    let push: bool = sqlx::query_scalar("select exists (select from push_subscriptions where account = $1)").bind(account.0).fetch_one(&app.db).await?;
    let theirs: Vec<Arc<Wire>> = app.hub.wires().into_iter().filter(|wire| wire.account == account).collect();
    let later = Box::new(ring.clone());
    ring_for(app, Key { account, channel: Some(about), quiet: false, only: None }, &theirs, push, &ring, |seen| What::Remind { notice: later, seen });
    Ok(())
}

/// What to say of a report, as long as nobody has dealt with it.
async fn about_report(app: &App, report: Id, in_space: bool) -> Result<Option<Notice>> {
    let row: Option<(String, String, Option<Uuid>)> = sqlx::query_as("select author_name, place, space from reports where id = $1 and done_at is null").bind(report.0).fetch_optional(&app.db).await?;
    Ok(row.map(|(author, place, space)| {
        let at = space.filter(|_| in_space).map_or_else(|| "/reports".into(), |space| format!("/s/{space}/reports"));
        Notice { title: "New report".into(), body: format!("{} in {place}", app.stored_name(&author)), url: at, tag: "reports".into(), message: None, quiet: false }
    }))
}

fn security(app: &App, account: Id, what: &str, session: Option<Id>, to: Vec<Subscription>) {
    let notice = security_notice(app, what);
    let wires: Vec<_> = app.hub.wires().into_iter().filter(|wire| wire.account == account && Some(wire.session) != session).collect();
    let told: Vec<_> = one_each(wires.iter()).into_iter().filter(|wire| wire.stop.get().is_none()).collect();
    for wire in &told {
        wire.notice(notice.clone());
    }
    for to in to.into_iter().filter(|to| told.iter().all(|wire| wire.session.0 != to.session)) {
        let key = Key { account, channel: None, quiet: false, only: Some(to.id) };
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

/// A message's ID, sender, text, files, whether it mentions them, and its marks.
type Newest = (Uuid, String, String, Option<Vec<u8>>, bool, Option<Vec<u8>>);

/// What a push about these messages says now, or nothing if there is no longer anything to say.
async fn still_worth_it(app: &App, key: Key, channel_id: Id, space_id: Id, ids: &[Id]) -> Result<Option<Notice>> {
    let mut db = read::still(&app.db).await?;
    let Some((member, _)) = read::member(app, &mut db, space_id, key.account).await? else { return Ok(None) };
    let (Some(space), Some(channel)) = (read::space(app, &mut db, space_id).await?, read::channels(&app.config.domain, &mut db, space_id, Some(channel_id)).await?.pop()) else { return Ok(None) };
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
    let blocked: Vec<String> = sqlx::query_scalar("select a.name from blocks b join accounts a on a.id = b.blocked where b.account = $1").bind(key.account.0).fetch_all(&mut *db).await?;
    let blocked: Vec<String> = blocked.iter().map(|name| app.full_name(name)).collect();
    let row: Option<Newest> = sqlx::query_as(
        "select id, by, text, files, coalesce(mentioned && $4, false), marks from messages
         where id = any($1) and channel = $2 and n > $3 and not deleted
 and by <> all($6) and ($5 or coalesce(mentioned && $4, false)) order by n desc limit 1",
    ).bind(ids.iter().map(|id| id.0).collect::<Vec<_>>()).bind(channel_id.0).bind(counts.read).bind(&mine).bind(level == Level::All).bind(&blocked).fetch_optional(&mut *db).await?;
    let Some((id, by, said, files, mentioned, marks)) = row else { return Ok(None) };
    if !level.wants(mentioned) {
        return Ok(None);
    }
    notice(app, &mut db, &space, (channel_id, &channel.name), &Said { by, text: said, files, marks, mentions: None, mentioned: None, reply: None }, Id(id), count.max(1)).await.map(Some)
}

async fn deliver(app: &App, key: Key, waiting: Waiting) -> Result<()> {
    let Waiting { tries, what, .. } = waiting;
    let wires: Vec<_> = app.hub.wires().into_iter().filter(|wire| wire.account == key.account).collect();
    let (notice, devices) = match &what {
        What::Security { what, to } => (security_notice(app, what), vec![(**to).clone()]),
        What::Messages { seen, .. } | What::Activity { seen, .. } | What::Reports { seen, .. } | What::Remind { seen, .. } => {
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
            let notice = match (&what, key.channel) {
                (What::Messages { space, ids, .. }, Some(channel)) => still_worth_it(app, key, channel, *space, ids).await?,
                (What::Reports { report, .. }, space) => about_report(app, *report, space.is_some()).await?,
                (What::Remind { notice, .. }, _) => Some((**notice).clone()),
                (What::Activity { post, from, .. }, _) => about_post(app, key.account, *post, *from, key.quiet).await?,
                _ => None,
            };
            let Some(notice) = notice else { return Ok(()) };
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
            app.metrics.count("push", &metrics::name(&sent), "");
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
                What::Activity { post, from, seen } => What::Activity { post: *post, from: *from, seen: seen.clone() },
                What::Reports { report, seen } => What::Reports { report: *report, seen: seen.clone() },
                What::Remind { notice, seen } => What::Remind { notice: notice.clone(), seen: seen.clone() },
                What::Security { what, .. } => What::Security { what: what.clone(), to: Box::new(to) },
            };
            app.notifier.wait(key, Waiting { due, tries: tries + 1, what });
        }
    }
    Ok(())
}
