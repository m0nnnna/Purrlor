//! The stream on the screen: how it stands and what is said in its chat. It is only ever in memory.
use std::collections::BTreeMap;

use purrlor_protocol::{Addresses, Id, Line, StreamNow, StreamPage};

/// Lines that are held. Older ones can be asked for again.
const HELD: usize = 1000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Room {
    pub stream: Id,
    pub title: String,
    pub now: StreamNow,
    /// It was deleted.
    pub gone: bool,
    /// Oldest first, those that were deleted included.
    pub lines: Vec<Line>,
    /// There are lines before these.
    pub more: bool,
    /// The chat's newest number that is known here.
    pub at: i64,
    /// Opens the pictures of who wrote them.
    pub files: BTreeMap<String, String>,
}

impl Room {
    /// What a page says by itself, for someone whom nothing more is told.
    pub fn of(page: &StreamPage) -> Self {
        Self::new(page)
    }

    pub(crate) fn new(page: &StreamPage) -> Self {
        let mut room = Self { stream: page.stream.id, title: page.stream.title.clone(), now: page.stream.now.clone(), gone: false, lines: Vec::new(), more: page.more, at: page.at, files: BTreeMap::new() };
        room.add(page.lines.clone(), &page.files);
        room
    }

    /// Lines from anywhere in the chat. Of one that is there already, the newer state counts.
    fn add(&mut self, lines: Vec<Line>, files: &Addresses) {
        for line in lines {
            match self.lines.binary_search_by_key(&line.n, |there| there.n) {
                Ok(at) => if self.lines[at].changed < line.changed {
                    self.lines[at] = line;
                },
                Err(at) => self.lines.insert(at, line),
            }
        }
        self.files.extend(files.addresses.iter().map(|address| (address.media.clone(), address.query.clone())));
    }

    /// What the server told. `hole` says that lines are missing before these.
    pub(crate) fn told(&mut self, at: i64, hole: bool, mut lines: Vec<Line>, files: &Addresses) {
        if hole {
            self.lines.clear();
            self.more = true;
        }
        // A change to a line from before those that are here comes along when they are asked for.
        if let Some(first) = self.lines.first().map(|line| line.n).filter(|_| self.more) {
            lines.retain(|line| line.n >= first);
        }
        self.add(lines, files);
        self.at = self.at.max(at);
        if self.lines.len() > HELD {
            self.lines.drain(..self.lines.len() - HELD);
            self.more = true;
        }
    }

    /// The lines before the first one here, as the server gave them for `before`.
    pub(crate) fn older(&mut self, before: i64, lines: Vec<Line>, more: bool, files: &Addresses) {
        // Unless the first one is another by now.
        if self.lines.first().is_none_or(|line| line.n == before) {
            self.add(lines, files);
            self.more = more;
        }
    }
}

#[cfg(test)]
mod tests {
    use purrlor_protocol::Person;

    use super::*;

    fn line(n: i64, changed: i64) -> Line {
        Line { id: Id::new(), n, changed, at: n, by: Person { account: Id::new(), name: "@mochi:purr.example".into(), display: String::new(), avatar: None, color: None }, text: if changed > n { String::new() } else { n.to_string() }, deleted: changed > n }
    }

    fn room(lines: std::ops::Range<i64>, more: bool) -> Room {
        Room { stream: Id::new(), title: String::new(), now: StreamNow::default(), gone: false, at: lines.end - 1, lines: lines.map(|n| line(n, n)).collect(), more, files: BTreeMap::new() }
    }

    fn shown(room: &Room) -> Vec<(i64, bool)> {
        room.lines.iter().map(|line| (line.n, line.deleted)).collect()
    }

    #[test]
    fn lines_go_where_they_belong() {
        let mut room = room(5..8, true);
        room.told(10, false, vec![line(3, 9), line(6, 10), line(8, 8)], &Addresses::default());
        assert_eq!(shown(&room), [(5, false), (6, true), (7, false), (8, false)], "3 is before what is here");
        assert_eq!(room.at, 10);
        // An older answer doesn't bring a line back.
        room.told(8, false, vec![line(6, 6)], &Addresses::default());
        assert_eq!((shown(&room)[1], room.at), ((6, true), 10));
        room.older(5, vec![line(3, 9), line(4, 4)], false, &Addresses::default());
        assert_eq!((shown(&room).len(), room.more), (6, false));
    }

    #[test]
    fn a_hole_starts_again() {
        let mut room = room(1..4, false);
        room.told(400, true, vec![line(399, 399), line(400, 400)], &Addresses::default());
        assert_eq!((shown(&room), room.more), (vec![(399, false), (400, false)], true));
        // An answer to what was asked before the hole doesn't fit any more.
        room.older(1, vec![line(0, 0)], false, &Addresses::default());
        assert_eq!((room.lines.len(), room.more), (2, true));
    }

    #[test]
    fn it_does_not_grow_for_ever() {
        let mut room = room(1..1000, false);
        room.told(1100, false, (1000..1101).map(|n| line(n, n)).collect(), &Addresses::default());
        assert_eq!((room.lines.len(), room.lines[0].n, room.more), (HELD, 101, true));
    }
}
