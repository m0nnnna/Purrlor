//! Who is there, who writes and how far others have read. Only of this moment: nothing of it is stored, and it ends
//! with the connection.
use std::collections::BTreeMap;

use purrlor_protocol::{FromApp, FromServer, Here, Id, Status};

/// Someone who writes and says no more has stopped after this, in milliseconds.
const WRITES: i64 = 7000;
/// While someone writes it is said again this often.
const SAY: i64 = 4000;
/// Of so many who have read a channel it is known how far, those who have read the furthest.
const READERS: usize = 500;

#[derive(Debug, Clone, PartialEq)]
pub struct Writer {
    pub name: String,
    /// What they do instead of "typing". Often nothing.
    pub words: String,
    /// When they are taken to have stopped.
    pub until: i64,
}

#[derive(Debug, Default)]
pub struct Around {
    /// Everyone who is there, by full name.
    pub people: BTreeMap<String, Here>,
    /// What this person chose, once the server has said.
    pub me: Option<Status>,
    writers: BTreeMap<Id, Vec<Writer>>,
    reads: BTreeMap<Id, BTreeMap<String, i64>>,
    /// Where this person writes, and when that was last said.
    said: Option<(Id, Id, i64)>,
}

impl Around {
    /// Takes in what is about this. Anything else comes back.
    pub fn receive(&mut self, frame: FromServer, now: i64) -> Option<FromServer> {
        match frame {
            FromServer::Here { whole, people, me } => {
                if whole {
                    self.people.clear();
                }
                for here in people {
                    if here.state == purrlor_protocol::Presence::Offline {
                        self.people.remove(&here.name);
                    } else {
                        self.people.insert(here.name.clone(), here);
                    }
                }
                self.me = me.or(self.me.take());
            }
            FromServer::Typing { channel, name, words, on } => {
                self.stopped(channel, &name);
                if on {
                    self.writers.entry(channel).or_default().push(Writer { name, words, until: now + WRITES });
                }
            }
            FromServer::Reads { channel, whole, reads } => {
                let known = self.reads.entry(channel).or_default();
                if whole {
                    known.clear();
                }
                known.extend(reads);
                if known.len() > READERS {
                    let mut all: Vec<(String, i64)> = std::mem::take(known).into_iter().collect();
                    all.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
                    known.extend(all.into_iter().take(READERS));
                }
            }
            other => return Some(other),
        }
        None
    }

    /// Someone's message is there, so they aren't writing it any more.
    pub fn stopped(&mut self, channel: Id, name: &str) {
        if let Some(writers) = self.writers.get_mut(&channel) {
            writers.retain(|writer| writer.name != name);
        }
    }

    pub fn lost(&mut self) {
        self.people.clear();
        self.writers.clear();
        self.said = None;
    }

    pub fn closed(&mut self, channel: Id) {
        self.writers.remove(&channel);
        self.reads.remove(&channel);
    }

    pub fn writers(&self, channel: Id, now: i64) -> Vec<Writer> {
        self.writers.get(&channel).into_iter().flatten().filter(|writer| writer.until > now).cloned().collect()
    }

    pub fn reads(&self, channel: Id) -> BTreeMap<String, i64> {
        self.reads.get(&channel).cloned().unwrap_or_default()
    }

    /// What to say when this person writes something, or has stopped or sent it.
    pub fn write(&mut self, space: Id, channel: Id, on: bool, now: i64) -> Option<FromApp> {
        match self.said {
            Some((_, there, at)) if on && there == channel && now - at < SAY => None,
            None if !on => None,
            _ => {
                self.said = on.then_some((space, channel, now));
                Some(FromApp::Typing { space, channel, on })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use purrlor_protocol::Presence;

    use super::*;

    #[test]
    fn someone_who_says_no_more_has_stopped() {
        let (mut around, channel) = (Around::default(), Id::new());
        let writes = |name: &str, on| FromServer::Typing { channel, name: name.into(), words: String::new(), on };
        for name in ["luna", "mochi", "luna"] {
            assert!(around.receive(writes(name, true), 1000).is_none());
        }
        let names = |around: &Around, now| around.writers(channel, now).into_iter().map(|writer| writer.name).collect::<Vec<_>>();
        assert_eq!(names(&around, 2000), ["mochi", "luna"]);
        around.receive(writes("mochi", false), 2000);
        assert_eq!(names(&around, 2000), ["luna"]);
        assert!(names(&around, 1000 + WRITES).is_empty());
        around.receive(FromServer::Here { whole: false, people: vec![Here { name: "luna".into(), state: Presence::Away, text: String::new() }], me: None }, 0);
        assert_eq!(around.people.len(), 1);
        around.lost();
        assert!(around.people.is_empty() && names(&around, 2000).is_empty());
        assert!(around.receive(FromServer::Pong, 0).is_some());
    }

    #[test]
    fn of_a_crowd_those_who_read_the_furthest_are_known() {
        let (mut around, channel) = (Around::default(), Id::new());
        let reads = |from: i64, to: i64| FromServer::Reads { channel, whole: false, reads: (from..to).map(|n| (format!("cat{n}"), n)).collect() };
        around.receive(reads(0, 300), 0);
        assert_eq!(around.reads(channel).len(), 300);
        around.receive(reads(300, 900), 0);
        let known = around.reads(channel);
        assert_eq!((known.len(), known.values().min()), (READERS, Some(&400)));
    }

    #[test]
    fn writing_is_said_now_and_then() {
        let (mut around, space, channel) = (Around::default(), Id::new(), Id::new());
        assert_eq!(around.write(space, channel, false, 0), None, "nobody was told");
        assert!(around.write(space, channel, true, 0).is_some());
        assert_eq!(around.write(space, channel, true, SAY - 1), None);
        assert!(around.write(space, channel, true, SAY).is_some());
        assert_eq!(around.write(space, channel, false, SAY + 1), Some(FromApp::Typing { space, channel, on: false }));
        assert!(around.write(space, channel, true, SAY + 2).is_some());
    }
}
