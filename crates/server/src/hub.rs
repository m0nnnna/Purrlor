//! Who is connected, and the newest events of the logs they follow.
//!
//! Nothing here is needed to be right: a connection knows its number in each log and reads on from there,
//! from here if it can and from the database if not. Losing all of this loses nothing.
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, atomic::{AtomicU64, Ordering}},
};

use purrlor_protocol::{Change, Event, Id, LogId};
use tokio::sync::Notify;

use crate::read::Shape;

/// How many events of a log are kept here.
const RECENT: usize = 256;

pub struct Entry {
    pub event: Event,
    pub change: Option<Change>,
}

impl From<Event> for Entry {
    fn from(event: Event) -> Self {
        Self { change: event.change(), event }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stop {
    /// The session was ended.
    SignedOut,
    /// The server is closing.
    Going,
}

/// One connection, as the rest of the server sees it.
pub struct Wire {
    number: u64,
    account: Id,
    session: Id,
    /// Something it follows has news, or it should stop.
    pub news: Notify,
    pub stop: OnceLock<Stop>,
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
        let wire = Arc::new(Wire { number, account, session, news: Notify::new(), stop: OnceLock::new() });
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

    /// Tells followers about an event that is in the database.
    pub fn publish(&self, log: LogId, event: Event) {
        let mut logs = lock(&self.logs);
        let Some(log) = logs.get_mut(&log) else { return };
        // Two writes finish in order but can get here the other way round.
        let place = log.recent.iter().rposition(|entry| entry.event.n < event.n).map_or(0, |before| before + 1);
        log.recent.insert(place, Arc::new(event.into()));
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

    /// Ends the connections `which` picks by account and session.
    pub fn stop(&self, why: Stop, which: impl Fn(Id, Id) -> bool) {
        for wire in lock(&self.wires).values().filter(|wire| which(wire.account, wire.session)) {
            let _ = wire.stop.set(why);
            wire.news.notify_one();
        }
    }

    pub fn connected(&self) -> usize {
        lock(&self.wires).len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(n: i64) -> Event {
        let (kind, data) = Change::Security { what: n.to_string() }.parts();
        Event { n, at: 0, by: String::new(), channel: None, kind, data }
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
