//! Who is there, who is writing and how far people have read: `docs/protocol.md`, "Who is there".
//!
//! None of it is in a log. It is gathered here and told once a second, so that a thousand people who come back at once
//! are one frame for each connection and not a thousand.
use std::{collections::{BTreeMap, BTreeSet, HashMap}, sync::{Arc, Mutex, MutexGuard, PoisonError}, time::Duration};

use purrlor_protocol::{Here, Id, MAX_STATUS, MAX_TYPING, PeerAsk, Presence, Status, Told};
use sqlx::{PgConnection, types::Uuid};
use tokio::time::Instant;

use crate::{App, auth::sessions::Who, error::Result, hub::Writes, peers::{self, Peer}};

const TELL: Duration = Duration::from_secs(1);
/// Someone whose last connection went is still there for this long: a page that is loaded again, or a phone
/// between two networks.
const GRACE: Duration = Duration::from_secs(5);
/// Without anyone at any of their devices for this long they are away.
const IDLE: Duration = Duration::from_secs(10 * 60);
/// Whoever opens a channel is told of this many who have read the furthest: as many as there are in most Spaces.
const FURTHEST: i64 = 200;
/// This many marks are told in one go over all who have the channel open, but at least `FEW` to each of them. The others
/// wait for the next second. With a thousand people who read along, each would otherwise hear of each, each second.
const MARKS: usize = 50_000;
const FEW: usize = 10;
/// Told at once, to another server.
const PART: usize = 500;

/// Someone of this server who is connected.
struct Ours {
    name: String,
    status: Status,
    spaces: BTreeSet<Id>,
    used: Instant,
    /// Since when they have no connection.
    left: Option<Instant>,
    said: Here,
    /// They are in another Space now, where nobody has heard of them.
    again: bool,
}

/// Someone of another server, as each server that knows them says.
#[derive(Default)]
struct Theirs {
    by: BTreeMap<String, (Here, BTreeSet<Id>)>,
}

impl Theirs {
    /// Their own server knows best.
    fn now(&self, name: &str) -> Option<&Here> {
        let home = name.split_once(':').and_then(|(_, home)| self.by.get(home));
        home.or_else(|| self.by.values().next()).map(|(here, _)| here)
    }

    fn is_in(&self, spaces: &BTreeSet<Id>) -> bool {
        self.by.values().any(|(_, theirs)| !theirs.is_disjoint(spaces))
    }
}

#[derive(Default)]
struct Known {
    ours: HashMap<Id, Ours>,
    theirs: HashMap<String, Theirs>,
    /// How far our people have read, by Space and channel, that nobody has been told, and since when.
    reads: HashMap<(Id, Id), BTreeMap<String, (i64, Instant)>>,
}

#[derive(Default)]
pub struct People(Mutex<Known>);

impl People {
    fn known(&self) -> MutexGuard<'_, Known> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Someone connects, who is in these Spaces.
    pub fn came(&self, account: Id, name: &str, status: Status, spaces: BTreeSet<Id>) {
        let now = Instant::now();
        let mut known = self.known();
        let ours = known.ours.entry(account).or_insert_with(|| Ours { name: name.to_owned(), status: Status::default(), spaces: BTreeSet::new(), used: now, left: None, said: gone(name), again: false });
        ours.again |= !spaces.is_subset(&ours.spaces);
        (ours.status, ours.spaces, ours.used, ours.left) = (status, spaces, now, None);
    }

    /// Their last connection went.
    pub fn left(&self, account: Id) {
        if let Some(ours) = self.known().ours.get_mut(&account) {
            ours.left = Some(Instant::now());
        }
    }

    pub fn joined(&self, account: Id, space: Id) {
        if let Some(ours) = self.known().ours.get_mut(&account) {
            ours.again |= ours.spaces.insert(space);
        }
    }

    pub fn parted(&self, account: Id, space: Id) {
        if let Some(ours) = self.known().ours.get_mut(&account) {
            ours.spaces.remove(&space);
        }
    }

    pub fn chose(&self, account: Id, status: Status) {
        if let Some(ours) = self.known().ours.get_mut(&account) {
            (ours.status, ours.used) = (status, Instant::now());
        }
    }

    /// How many of this server have the app open. Those who chose not to be seen aren't counted.
    pub fn online(&self) -> usize {
        self.known().ours.values().filter(|ours| ours.now().state != Presence::Offline).count()
    }

    /// What someone chose, if they are connected.
    fn status(&self, account: Id) -> Option<Status> {
        self.known().ours.get(&account).map(|ours| ours.status.clone())
    }

    /// Everyone who is there and in one of these Spaces.
    pub fn among(&self, spaces: &BTreeSet<Id>) -> Vec<Here> {
        let known = self.known();
        let ours = known.ours.values().filter(|ours| !ours.spaces.is_disjoint(spaces)).map(|ours| &ours.said);
        let theirs = known.theirs.iter().filter(|(_, theirs)| theirs.is_in(spaces)).filter_map(|(name, theirs)| theirs.now(name));
        ours.chain(theirs).filter(|here| here.state != Presence::Offline).cloned().collect()
    }
}

fn gone(name: &str) -> Here {
    Here { name: name.to_owned(), state: Presence::Offline, text: String::new() }
}

impl Ours {
    fn now(&self) -> Here {
        let state = match self.status.state {
            _ if self.left.is_some_and(|left| left.elapsed() > GRACE) => Presence::Offline,
            Presence::Online if self.used.elapsed() > IDLE => Presence::Away,
            state => state,
        };
        let text = if state == Presence::Offline { String::new() } else { self.status.text.clone() };
        Here { name: self.name.clone(), state, text }
    }
}

pub fn start(app: App) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(TELL);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            if let Err(error) = tell(&app).await {
                tracing::warn!("telling who is there: {error:?}");
            }
        }
    });
}

/// Tells what changed since the last time.
async fn tell(app: &App) -> Result<()> {
    let at_it: BTreeSet<Id> = app.hub.wires().iter().filter(|wire| wire.attention().active || wire.attention().here).map(|wire| wire.account).collect();
    let idle: Vec<Uuid> = {
        let mut known = app.here.known();
        for (account, ours) in &mut known.ours {
            if at_it.contains(account) {
                ours.used = Instant::now();
            }
        }
        known.ours.iter().filter(|(_, ours)| ours.said.state == Presence::Online && ours.used.elapsed() > IDLE).map(|(account, _)| account.0).collect()
    };
    // Whoever is in a call is there.
    let calling: Vec<Uuid> = if idle.is_empty() { Vec::new() } else { sqlx::query_scalar("select account from calls where account = any($1)").bind(&idle).fetch_all(&app.db).await? };
    let (changed, reads) = {
        let mut known = app.here.known();
        for account in calling {
            if let Some(ours) = known.ours.get_mut(&Id(account)) {
                ours.used = Instant::now();
            }
        }
        let mut changed: Vec<(Id, Here, BTreeSet<Id>)> = Vec::new();
        for (account, ours) in &mut known.ours {
            let now = ours.now();
            let again = std::mem::take(&mut ours.again) && now.state != Presence::Offline;
            if now != ours.said || again {
                ours.said = now.clone();
                changed.push((*account, now, ours.spaces.clone()));
            }
        }
        known.ours.retain(|_, ours| ours.left.is_none_or(|left| left.elapsed() <= GRACE));
        (changed, std::mem::take(&mut known.reads))
    };
    app.hub.here(changed.iter().map(|(_, here, spaces)| (here, spaces)));
    if !changed.is_empty() && !app.peers.none() {
        let accounts: Vec<Uuid> = changed.iter().map(|(account, ..)| account.0).collect();
        let homes: Vec<(String, Uuid)> = sqlx::query_as("select distinct s.home, m.account from members m join spaces s on s.id = m.space where m.account = any($1) and s.home is not null").bind(accounts).fetch_all(&app.db).await?;
        let mut to: BTreeMap<String, Vec<Here>> = BTreeMap::new();
        for (home, account) in homes {
            to.entry(home).or_default().extend(changed.iter().find(|(id, ..)| id.0 == account).map(|(_, here, _)| here.clone()));
        }
        for (home, people) in to {
            for part in people.chunks(PART) {
                say(app, app.peers.find(&home), Told::Here { people: part.to_vec() });
            }
        }
    }
    if !reads.is_empty() {
        let spaces: Vec<Uuid> = reads.keys().map(|(space, _)| space.0).collect();
        let homes: HashMap<Uuid, Option<String>> = sqlx::query_as("select id, home from spaces where id = any($1)").bind(spaces).fetch_all(&app.db).await?.into_iter().collect();
        for ((space, channel), reads) in reads {
            let Some(home) = homes.get(&space.0) else { continue };
            let readers = app.hub.readers(space, channel).len();
            if readers == 0 && home.is_none() {
                continue;
            }
            let (reads, rest) = turn(reads, (MARKS / readers.max(1)).clamp(FEW, PART));
            if !rest.is_empty() {
                let mut known = app.here.known();
                let waiting = known.reads.entry((space, channel)).or_default();
                for (name, (n, since)) in rest {
                    let mark = waiting.entry(name).or_insert((n, since));
                    *mark = (mark.0.max(n), since);
                }
            }
            app.hub.reads(space, channel, &reads);
            if let Some(home) = home {
                say(app, app.peers.find(home), Told::Reads { space, channel, reads: reads.into_iter().collect() });
            }
        }
    }
    Ok(())
}

/// Those whose turn it is, who have waited the longest, and the rest.
#[allow(clippy::type_complexity)]
fn turn(mut reads: BTreeMap<String, (i64, Instant)>, most: usize) -> (BTreeMap<String, i64>, BTreeMap<String, (i64, Instant)>) {
    let mut rest = BTreeMap::new();
    if reads.len() > most {
        let mut waiting: Vec<(Instant, String)> = reads.iter().map(|(name, (_, since))| (*since, name.clone())).collect();
        waiting.sort_unstable();
        rest = waiting.drain(most..).filter_map(|(_, name)| reads.remove_entry(&name)).collect();
    }
    (reads.into_iter().map(|(name, (n, _))| (name, n)).collect(), rest)
}

/// Tells another server something that isn't worth telling later.
fn say(app: &App, peer: Option<Arc<Peer>>, told: Told) {
    let Some(peer) = peer.filter(|peer| peer.is_up()) else { return };
    let app = app.clone();
    tokio::spawn(async move {
        if let Err(error) = peers::ask(&app, &peer, &PeerAsk::Tell { told }, Duration::from_secs(5)).await {
            tracing::debug!("{} wasn't told who is there: {:?}", peer.domain, error.0.code);
        }
    });
}

pub async fn chosen(db: &mut PgConnection, account: Id) -> Result<Status> {
    let row: Option<(String, String, String, bool)> = sqlx::query_as("select state, text, typing, receipts from statuses where account = $1").bind(account.0).fetch_optional(db).await?;
    Ok(row.map_or_else(Status::default, |(state, text, typing, receipts)| Status { state: read_state(&state), text, typing, receipts }))
}

fn read_state(state: &str) -> Presence {
    match state {
        "online" => Presence::Online,
        "away" => Presence::Away,
        _ => Presence::Offline,
    }
}

pub fn state_name(state: Presence) -> &'static str {
    match state {
        Presence::Online => "online",
        Presence::Away => "away",
        Presence::Offline => "offline",
    }
}

/// Someone writes in a channel they may write in, or has stopped.
pub async fn typing(app: &App, who: &Who, space: Id, channel: Id, on: bool) -> Result<()> {
    // Someone nobody sees doesn't show themselves by writing.
    let Some(status) = app.here.status(who.account).filter(|status| status.state != Presence::Offline) else { return Ok(()) };
    app.hub.typing(space, Writes { channel, name: who.name.clone(), words: status.typing.clone(), on });
    if !app.peers.none() {
        let home: Option<String> = sqlx::query_scalar("select home from spaces where id = $1").bind(space.0).fetch_optional(&app.db).await?.flatten();
        if let Some(home) = home {
            say(app, app.peers.find(&home), Told::Typing { space, channel, name: who.name.clone(), words: status.typing, on });
        }
    }
    Ok(())
}

/// Someone has read a channel up to here.
pub fn read(app: &App, who: &Who, space: Id, channel: Id, n: i64) {
    let mut known = app.here.known();
    if known.ours.get(&who.account).is_some_and(|ours| ours.status.receipts && ours.status.state != Presence::Offline) {
        known.reads.entry((space, channel)).or_default().entry(who.name.clone()).or_insert((n, Instant::now())).0 = n;
    }
}

/// How far others have read a channel, as far as they let that be seen: those who have read the furthest.
pub async fn reads(app: &App, db: &mut PgConnection, who: &Who, space: Id, channel: Id) -> Result<Vec<(String, i64)>> {
    let rows: Vec<(String, i64)> = sqlx::query_as(
        // From the one who has read the furthest on, so that the size of the Space doesn't matter.
        "select a.name, r.n from read_markers r
         cross join lateral (select a.name from accounts a join members m on m.space = $2 and m.account = a.id left join statuses s on s.account = a.id where a.id = r.account and coalesce(s.receipts and s.state <> 'offline', true) limit 1) a
         where r.channel = $1 and r.account <> $3 order by r.n desc limit $4",
    ).bind(channel.0).bind(space.0).bind(who.account.0).bind(FURTHEST).fetch_all(db).await?;
    Ok(rows.into_iter().map(|(name, n)| (app.full_name(&name), n)).collect())
}

/// Names of people that one of these two doesn't want to do with the other.
pub async fn apart(app: &App, account: Id) -> Result<BTreeSet<String>> {
    let names: Vec<String> = sqlx::query_scalar("select a.name from blocks b join accounts a on a.id = case when b.account = $1 then b.blocked else b.account end where b.account = $1 or b.blocked = $1").bind(account.0).fetch_all(&app.db).await?;
    Ok(names.iter().map(|name| app.full_name(name)).collect())
}

/// Another server says how people are. It is taken at its word for its own, and for those in its Spaces.
pub async fn heard(app: &App, peer: &Peer, people: Vec<Here>) -> Result<()> {
    let people: BTreeMap<String, Here> = people.into_iter().take(PART).filter(|here| here.text.chars().count() <= MAX_STATUS).map(|here| (app.stored_name(&here.name), here)).collect();
    let names: Vec<&String> = people.keys().collect();
    let rows: Vec<(String, Uuid)> = sqlx::query_as("select a.name, m.space from accounts a join members m on m.account = a.id join spaces s on s.id = m.space where a.name = any($1) and a.server is not null and (s.home = $2 or (s.home is null and a.server = $2))")
        .bind(names).bind(&peer.domain).fetch_all(&app.db).await?;
    let mut spaces: BTreeMap<String, BTreeSet<Id>> = BTreeMap::new();
    for (name, space) in rows {
        spaces.entry(name).or_default().insert(Id(space));
    }
    let mut changed = Vec::new();
    {
        let mut known = app.here.known();
        for (stored, theirs) in spaces {
            let Some(here) = people.get(&stored) else { continue };
            let name = app.full_name(&stored);
            let here = Here { name: name.clone(), ..here.clone() };
            let one = known.theirs.entry(name.clone()).or_default();
            one.by.insert(peer.domain.clone(), (here, theirs.clone()));
            changed.extend(one.now(&name).map(|now| (now.clone(), theirs)));
        }
    }
    app.hub.here(changed.iter().map(|(here, spaces)| (here, spaces)));
    Ok(())
}

/// What a server said of people counts no longer: there is no connection to it.
pub fn lost(app: &App, peer: &Peer) {
    let mut changed = Vec::new();
    app.here.known().theirs.retain(|name, theirs| {
        if let Some((_, spaces)) = theirs.by.remove(&peer.domain) {
            changed.push((theirs.now(name).cloned().unwrap_or_else(|| gone(name)), spaces));
        }
        !theirs.by.is_empty()
    });
    app.hub.here(changed.iter().map(|(here, spaces)| (here, spaces)));
}

/// Tells a server that can be reached again how ours are that are in its Spaces.
pub async fn introduce(app: &App, peer: &Arc<Peer>) -> Result<()> {
    let accounts: Vec<Uuid> = sqlx::query_scalar("select distinct m.account from members m join spaces s on s.id = m.space join accounts a on a.id = m.account where s.home = $1 and a.server is null").bind(&peer.domain).fetch_all(&app.db).await?;
    let people: Vec<Here> = {
        let known = app.here.known();
        accounts.into_iter().filter_map(|account| known.ours.get(&Id(account))).map(|ours| ours.said.clone()).filter(|here| here.state != Presence::Offline).collect()
    };
    for part in people.chunks(PART) {
        say(app, Some(peer.clone()), Told::Here { people: part.to_vec() });
    }
    Ok(())
}

/// Whether a name and what they say they do are fit to be passed on.
pub fn sane(name: &str, words: &str) -> bool {
    name.len() <= 400 && words.chars().count() <= MAX_TYPING
}

/// Someone of another server writes in a Space that lives here.
pub async fn typing_there(app: &App, peer: &Peer, space: Id, writes: Writes) -> Result<()> {
    if !peers::is_theirs(peer, &writes.name) || !sane(&writes.name, &writes.words) {
        return Ok(());
    }
    let fine: bool = sqlx::query_scalar("select exists (select from spaces s join channels c on c.space = s.id join members m on m.space = s.id join accounts a on a.id = m.account where s.id = $1 and s.home is null and c.id = $2 and a.name = $3)")
        .bind(space.0).bind(writes.channel.0).bind(app.stored_name(&writes.name)).fetch_one(&app.db).await?;
    if fine {
        app.hub.typing(space, writes);
    }
    Ok(())
}

/// How far people have read, from another server: its own in a Space here, or anyone's but ours in a Space there.
pub async fn read_there(app: &App, peer: &Peer, space: Id, channel: Id, reads: Vec<(String, i64)>) -> Result<()> {
    let (names, ns): (Vec<String>, Vec<i64>) = reads.into_iter().take(PART).map(|(name, n)| (app.stored_name(&name), n)).unzip();
    let kept: Vec<(String, i64)> = sqlx::query_as(
        "with said as (
             select a.id, a.name, least(r.n, l.last) as n from unnest($3::text[], $4::bigint[]) as r (name, n) join accounts a on a.name = r.name join members m on m.account = a.id and m.space = $1
             join spaces s on s.id = $1 join channels c on c.id = $2 and c.space = s.id join logs l on l.id = 's/' || s.id
             where a.server is not null and r.n > 0 and (s.home = $5 or (s.home is null and a.server = $5)) order by a.id
         ), kept as (
             insert into read_markers as old (account, channel, n) select id, $2, n from said on conflict (account, channel) do update set n = excluded.n where old.n < excluded.n returning account, n
         ) select said.name, kept.n from kept join said on said.id = kept.account",
    ).bind(space.0).bind(channel.0).bind(names).bind(ns).bind(&peer.domain).fetch_all(&app.db).await?;
    let reads: BTreeMap<String, i64> = kept.into_iter().map(|(name, n)| (app.full_name(&name), n)).collect();
    if !reads.is_empty() {
        app.hub.reads(space, channel, &reads);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_waited_the_longest_is_told_first() {
        let now = Instant::now();
        let reads = BTreeMap::from([("a", 9, 3), ("b", 5, 1), ("c", 7, 2)].map(|(name, n, since)| (name.to_owned(), (n, now + Duration::from_secs(since)))));
        let (told, rest) = turn(reads.clone(), 2);
        assert_eq!(told, BTreeMap::from([("b".to_owned(), 5), ("c".to_owned(), 7)]));
        assert_eq!(rest.keys().collect::<Vec<_>>(), ["a"]);
        assert_eq!(turn(reads, 3).1.len(), 0);
    }
}
