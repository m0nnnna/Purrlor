//! Who is connected, and the newest events of the logs they follow.
//!
//! Nothing here is needed to be right: a connection knows its number in each log and reads on from there,
//! from here if it can and from the database if not. Losing all of this loses nothing.
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, atomic::{AtomicU64, Ordering}},
};

use purrlor_protocol::{Change, Event, Feed, Here, Id, LogId, Notice};
use tokio::{sync::Notify, time::Instant};

use crate::read::Shape;

/// How many events of a log are kept here.
const RECENT: usize = 256;

pub struct Entry {
    pub event: Event,
    pub change: Option<Change>,
    /// Who can see what may have changed with it.
    pub shapes: bool,
}

impl Entry {
    /// `shapes` is for an event of a copied Space that says nothing about that itself.
    pub fn new(event: Event, shapes: bool) -> Self {
        let change = event.change();
        Self { shapes: shapes || change.as_ref().is_some_and(Change::shapes), change, event }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stop {
    /// The session was ended.
    SignedOut,
    /// The server is closing.
    Going,
}

/// How an app says it is being used.
#[derive(Clone, Copy, Default)]
pub struct Attention {
    /// Someone is at it.
    pub active: bool,
    /// Someone is at the device, if not at the app.
    pub here: bool,
    /// It can show notifications.
    pub notices: bool,
    /// The channel on its screen.
    pub channel: Option<Id>,
}

/// Notices waiting to leave on one connection, and messages it says it has shown: the newest of each.
const NOTICES: usize = 20;
const SHOWN: usize = 50;
/// New posts are counted up to this.
const FRESH: usize = 100;
/// Of how many people a connection hears when they change how they look.
const FACES: usize = 5000;
/// And of how many Spaces everyone.
const CROWDS: usize = 500;

/// A feed on someone's screen.
struct Watching {
    feed: Feed,
    /// Posts in it that came since.
    fresh: BTreeSet<Id>,
    /// Their number changed since it was last told.
    changed: bool,
}

/// A stream on someone's screen.
struct Chatting {
    stream: Id,
    /// The newest number of its chat they were told.
    at: i64,
    /// There may be more in its chat.
    lines: bool,
    /// How it stands has changed.
    now: bool,
}

/// Someone writes, or has stopped.
#[derive(Clone)]
pub struct Writes {
    pub channel: Id,
    pub name: String,
    pub words: String,
    pub on: bool,
}

/// How people are, for a connection that wants to know.
#[derive(Default)]
pub struct Around {
    /// All of it has to be told again.
    pub whole: bool,
    pub people: BTreeMap<String, Here>,
    /// The last thing of each, by channel and name, with the Space.
    pub writes: BTreeMap<(Id, String), (Id, Writes)>,
    pub reads: BTreeMap<Id, (Id, BTreeMap<String, i64>)>,
}

struct Told {
    /// Nothing for an app that didn't ask.
    around: Option<Around>,
    /// The channels it has open. Another server follows all of them.
    open: Option<BTreeSet<Id>>,
    attention: Attention,
    /// When anything last came from it.
    heard: Instant,
    /// Whether to ask if it is still there.
    ask: bool,
    outbox: VecDeque<Notice>,
    shown: VecDeque<Id>,
    /// A voice channel a moderator wants them in, and its Space.
    go: Option<(Id, Id)>,
    watching: Option<Watching>,
    /// What happened to their posts is to be counted again.
    unseen: bool,
    /// Channels of which there is more now than when they were counted.
    stale: BTreeSet<Id>,
    chatting: Option<Chatting>,
    /// Whose pictures it shows, by name as it is stored, and those that changed since.
    faces: BTreeSet<String>,
    /// The Spaces whose members it has asked for, and with them what they are called.
    crowds: BTreeSet<Id>,
    faced: BTreeSet<String>,
}

/// One connection, as the rest of the server sees it.
pub struct Wire {
    number: u64,
    pub account: Id,
    pub session: Id,
    /// Something it follows has news, or it should stop.
    pub news: Notify,
    pub stop: OnceLock<Stop>,
    told: Mutex<Told>,
}

impl Wire {
    pub fn attention(&self) -> Attention {
        lock(&self.told).attention
    }

    pub fn attend(&self, attention: Attention) {
        lock(&self.told).attention = attention;
    }

    pub fn hear(&self) {
        lock(&self.told).heard = Instant::now();
    }

    pub fn heard(&self) -> Instant {
        lock(&self.told).heard
    }

    /// Finds out whether it is still there: if so, `heard` is soon later than now.
    pub fn ask(&self) {
        lock(&self.told).ask = true;
        self.news.notify_one();
    }

    pub fn asked(&self) -> bool {
        std::mem::take(&mut lock(&self.told).ask)
    }

    /// Hands it a notice to send.
    pub fn notice(&self, notice: Notice) {
        let mut told = lock(&self.told);
        if told.outbox.len() == NOTICES {
            told.outbox.pop_front();
        }
        told.outbox.push_back(notice);
        self.news.notify_one();
    }

    pub fn notices(&self) -> VecDeque<Notice> {
        std::mem::take(&mut lock(&self.told).outbox)
    }

    pub fn go(&self, space: Id, channel: Id) {
        lock(&self.told).go = Some((space, channel));
        self.news.notify_one();
    }

    pub fn going(&self) -> Option<(Id, Id)> {
        lock(&self.told).go.take()
    }

    /// Which feed it has on the screen, if any.
    pub fn watch(&self, feed: Option<Feed>) {
        lock(&self.told).watching = feed.map(|feed| Watching { feed, fresh: BTreeSet::new(), changed: false });
    }

    pub fn watching(&self) -> Option<Feed> {
        lock(&self.told).watching.as_ref().map(|watching| watching.feed)
    }

    /// A post in a feed that wasn't there when it looked, if it still watches that one.
    pub fn fresh(&self, feed: Feed, post: Id) {
        if let Some(watching) = &mut lock(&self.told).watching
            && watching.feed == feed && watching.fresh.len() < FRESH && watching.fresh.insert(post)
        {
            watching.changed = true;
            self.news.notify_one();
        }
    }

    pub fn not_fresh(&self, post: Id) {
        if let Some(watching) = &mut lock(&self.told).watching
            && watching.fresh.remove(&post)
        {
            watching.changed = true;
            self.news.notify_one();
        }
    }

    /// How many new posts there are, if that hasn't been told.
    pub fn freshness(&self) -> Option<(Feed, i64)> {
        let mut told = lock(&self.told);
        let watching = told.watching.as_mut().filter(|watching| watching.changed)?;
        watching.changed = false;
        Some((watching.feed, watching.fresh.len() as i64))
    }

    /// Which stream it has on the screen, if any, with its chat up to a number.
    pub fn chat(&self, stream: Option<(Id, i64)>) {
        lock(&self.told).chatting = stream.map(|(stream, at)| Chatting { stream, at, lines: true, now: true });
        self.news.notify_one();
    }

    /// Something about this stream changed: its chat, or with `now` how it stands.
    pub fn streamed(&self, stream: Id, now: bool) {
        if let Some(chatting) = lock(&self.told).chatting.as_mut().filter(|chatting| chatting.stream == stream) {
            chatting.lines = true;
            chatting.now |= now;
            self.news.notify_one();
        }
    }

    /// The stream there is something to say about, from which number on, and whether also how it stands.
    pub fn chat_news(&self) -> Option<(Id, i64, bool)> {
        let mut told = lock(&self.told);
        let chatting = told.chatting.as_mut().filter(|chatting| chatting.lines)?;
        chatting.lines = false;
        Some((chatting.stream, chatting.at, std::mem::take(&mut chatting.now)))
    }

    pub fn chat_told(&self, stream: Id, at: i64) {
        if let Some(chatting) = lock(&self.told).chatting.as_mut().filter(|chatting| chatting.stream == stream) {
            chatting.at = at;
        }
    }

    /// Has it count again what happened to their posts.
    pub fn recount(&self) {
        lock(&self.told).unseen = true;
        self.news.notify_one();
    }

    pub fn recounts(&self) -> bool {
        std::mem::take(&mut lock(&self.told).unseen)
    }

    /// It shows these people from now on. Call it before reading how they look.
    pub fn look_at(&self, names: impl IntoIterator<Item = String>) {
        let mut told = lock(&self.told);
        for name in names {
            if told.faces.len() < FACES {
                told.faces.insert(name);
            }
        }
    }

    /// It knows what everyone in this Space is called, and is told when that changes.
    pub fn look_at_all(&self, space: Id) {
        let mut told = lock(&self.told);
        if told.crowds.len() < CROWDS {
            told.crowds.insert(space);
        }
    }

    /// Those that changed how they look.
    pub fn faced(&self) -> BTreeSet<String> {
        std::mem::take(&mut lock(&self.told).faced)
    }

    /// Has it told how people are, from now on and all of it.
    pub fn look_around(&self) {
        lock(&self.told).around.get_or_insert_default().whole = true;
        self.news.notify_one();
    }

    /// The same, if it is told of that at all.
    pub fn look_again(&self) {
        self.around(|around| around.whole = true);
    }

    pub fn looks(&self) -> bool {
        lock(&self.told).around.is_some()
    }

    /// It hears how far others have read only in the channels it has open, from now on.
    pub fn opens(&self, channel: Option<Id>) {
        lock(&self.told).open.get_or_insert_default().extend(channel);
    }

    pub fn closes(&self, channel: Id) {
        if let Some(open) = &mut lock(&self.told).open {
            open.remove(&channel);
        }
    }

    fn around(&self, change: impl FnOnce(&mut Around)) {
        if let Some(around) = &mut lock(&self.told).around {
            change(around);
            self.news.notify_one();
        }
    }

    /// What is new about people.
    pub fn arounds(&self) -> Around {
        lock(&self.told).around.as_mut().map(std::mem::take).unwrap_or_default()
    }

    pub fn stale(&self) -> BTreeSet<Id> {
        std::mem::take(&mut lock(&self.told).stale)
    }

    pub fn shown(&self, message: Id) {
        let mut told = lock(&self.told);
        if told.shown.len() == SHOWN {
            told.shown.pop_front();
        }
        told.shown.push_back(message);
    }

    pub fn has_shown(&self, message: Id) -> bool {
        lock(&self.told).shown.contains(&message)
    }
}

#[derive(Default)]
struct Log {
    recent: VecDeque<Arc<Entry>>,
    followers: HashMap<u64, Arc<Wire>>,
    /// A Space's roles and channels, so that not everyone connected reads them after each change.
    shape: Option<Arc<Shape>>,
}

#[derive(Default)]
pub struct Hub {
    next: AtomicU64,
    logs: Mutex<HashMap<LogId, Log>>,
    wires: Mutex<HashMap<u64, Arc<Wire>>>,
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Hub {
    pub fn connect(&self, account: Id, session: Id) -> Arc<Wire> {
        let number = self.next.fetch_add(1, Ordering::Relaxed);
        let wire = Arc::new(Wire { number, account, session, news: Notify::new(), stop: OnceLock::new(), told: Mutex::new(Told { around: None, open: None, attention: Attention::default(), heard: Instant::now(), ask: false, outbox: VecDeque::new(), shown: VecDeque::new(), go: None, watching: None, unseen: false, stale: BTreeSet::new(), chatting: None, faces: BTreeSet::new(), crowds: BTreeSet::new(), faced: BTreeSet::new() }) });
        lock(&self.wires).insert(number, wire.clone());
        wire
    }

    pub fn disconnect(&self, wire: &Wire) {
        lock(&self.wires).remove(&wire.number);
        lock(&self.logs).retain(|_, log| {
            log.followers.remove(&wire.number);
            !log.followers.is_empty()
        });
    }

    /// From now on `wire` hears about this log. Call it before reading the database, or what is written in
    /// between goes unheard.
    pub fn follow(&self, wire: &Arc<Wire>, log: LogId) {
        lock(&self.logs).entry(log).or_default().followers.insert(wire.number, wire.clone());
    }

    pub fn unfollow(&self, wire: &Wire, log: LogId) {
        let mut logs = lock(&self.logs);
        if let Some(entry) = logs.get_mut(&log) {
            entry.followers.remove(&wire.number);
            if entry.followers.is_empty() {
                logs.remove(&log);
            }
        }
    }

    /// Has those who follow a Space count one of its channels again. For messages that turn up with no event.
    pub fn recount_channel(&self, space: Id, channel: Id) {
        if let Some(log) = lock(&self.logs).get(&LogId::Space(space)) {
            for wire in log.followers.values() {
                lock(&wire.told).stale.insert(channel);
                wire.news.notify_one();
            }
        }
    }

    /// Tells followers about an event that is in the database.
    pub fn publish(&self, log: LogId, entry: Entry) {
        let mut logs = lock(&self.logs);
        let Some(log) = logs.get_mut(&log) else { return };
        // Two writes finish in order but can get here the other way round.
        let place = log.recent.iter().rposition(|before| before.event.n < entry.event.n).map_or(0, |before| before + 1);
        log.recent.insert(place, Arc::new(entry));
        if log.recent.len() > RECENT {
            log.recent.pop_front();
        }
        for wire in log.followers.values() {
            wire.news.notify_one();
        }
    }

    /// Everything after `n`, or `None` if the database has to be asked.
    pub fn after(&self, log: LogId, n: i64) -> Option<Vec<Arc<Entry>>> {
        let logs = lock(&self.logs);
        let recent = &logs.get(&log)?.recent;
        let start = recent.iter().rposition(|entry| entry.event.n <= n).map_or(0, |before| before + 1);
        let found: Vec<_> = recent.iter().skip(start).cloned().collect();
        let whole = found.iter().zip(n + 1..).all(|(entry, n)| entry.event.n == n);
        whole.then_some(found)
    }

    /// A Space's roles and channels as its event `version` left them.
    pub fn shape(&self, space: Id, version: i64) -> Option<Arc<Shape>> {
        let logs = lock(&self.logs);
        logs.get(&LogId::Space(space))?.shape.clone().filter(|shape| shape.version == version)
    }

    pub fn keep_shape(&self, shape: &Arc<Shape>) {
        if let Some(log) = lock(&self.logs).get_mut(&LogId::Space(shape.space.id)) && log.shape.as_ref().is_none_or(|old| old.version < shape.version) {
            log.shape = Some(shape.clone());
        }
    }

    /// How people are now, for whoever shares one of these Spaces with them.
    pub fn here<'a>(&self, people: impl Iterator<Item = (&'a Here, &'a BTreeSet<Id>)>) {
        let logs = lock(&self.logs);
        for (here, spaces) in people {
            for log in spaces.iter().filter_map(|space| logs.get(&LogId::Space(*space))) {
                for wire in log.followers.values() {
                    wire.around(|around| drop(around.people.insert(here.name.clone(), here.clone())));
                }
            }
        }
    }

    pub fn typing(&self, space: Id, writes: Writes) {
        if let Some(log) = lock(&self.logs).get(&LogId::Space(space)) {
            for wire in log.followers.values() {
                wire.around(|around| drop(around.writes.insert((writes.channel, writes.name.clone()), (space, writes.clone()))));
            }
        }
    }

    /// The connections that hear how far people have read a channel.
    pub fn readers(&self, space: Id, channel: Id) -> Vec<Arc<Wire>> {
        let hears = |wire: &&Arc<Wire>| {
            let told = lock(&wire.told);
            told.around.is_some() && told.open.as_ref().is_none_or(|open| open.contains(&channel))
        };
        lock(&self.logs).get(&LogId::Space(space)).map(|log| log.followers.values().filter(hears).cloned().collect()).unwrap_or_default()
    }

    pub fn reads(&self, space: Id, channel: Id, reads: &BTreeMap<String, i64>) {
        for wire in self.readers(space, channel) {
            wire.around(|around| around.reads.entry(channel).or_insert_with(|| (space, BTreeMap::new())).1.extend(reads.clone()));
        }
    }

    /// Someone in these Spaces, by their stored name, has another name or picture.
    pub fn faced(&self, name: &str, spaces: &[Id]) {
        for wire in lock(&self.wires).values() {
            let mut told = lock(&wire.told);
            if told.faces.contains(name) || spaces.iter().any(|space| told.crowds.contains(space)) {
                told.faced.insert(name.to_owned());
                wire.news.notify_one();
            }
        }
    }

    /// Ends the connections `which` picks by account and session.
    pub fn stop(&self, why: Stop, which: impl Fn(Id, Id) -> bool) {
        for wire in lock(&self.wires).values().filter(|wire| which(wire.account, wire.session)) {
            let _ = wire.stop.set(why);
            wire.news.notify_one();
        }
    }

    /// Every connection there is now.
    pub fn wires(&self) -> Vec<Arc<Wire>> {
        lock(&self.wires).values().cloned().collect()
    }

    /// How many connections someone has.
    pub fn of(&self, account: Id) -> usize {
        lock(&self.wires).values().filter(|wire| wire.account == account).count()
    }

    pub fn connected(&self) -> usize {
        lock(&self.wires).len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(n: i64) -> Entry {
        let (kind, data) = Change::Security { what: n.to_string(), session: None }.parts();
        Entry::new(Event { n, at: 0, by: String::new(), channel: None, kind, data }, false)
    }

    fn numbers(found: Option<Vec<Arc<Entry>>>) -> Option<Vec<i64>> {
        found.map(|entries| entries.iter().map(|entry| entry.event.n).collect())
    }

    #[test]
    fn a_hole_sends_the_reader_to_the_database() {
        let hub = Hub::default();
        let (log, wire) = (LogId::Space(Id::new()), hub.connect(Id::new(), Id::new()));
        hub.follow(&wire, log);
        assert_eq!(numbers(hub.after(log, 7)), Some(vec![]));
        hub.publish(log, event(9));
        assert_eq!(numbers(hub.after(log, 7)), None, "8 is on its way");
        hub.publish(log, event(8));
        assert_eq!(numbers(hub.after(log, 7)), Some(vec![8, 9]));
        assert_eq!(numbers(hub.after(log, 8)), Some(vec![9]));
        assert_eq!(numbers(hub.after(log, 9)), Some(vec![]));
        assert_eq!(numbers(hub.after(log, 3)), None, "older than what is kept");

        for n in 10..10 + RECENT as i64 {
            hub.publish(log, event(n));
        }
        assert_eq!(numbers(hub.after(log, 9)).map(|found| found.len()), Some(RECENT));
        assert_eq!(numbers(hub.after(log, 8)), None);

        hub.disconnect(&wire);
        assert!(lock(&hub.logs).is_empty() && hub.connected() == 0);
    }
}
