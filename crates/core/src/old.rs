//! Messages brought from the old server: a copy for the person who brought it, sealed with the account's own
//! secret. The server keeps the pieces and can't read them.
use std::collections::{BTreeSet, HashMap};

use purrlor_protocol::{Action, Answer, Code, File, Id, MAX_OLD, Query};
use serde::{Deserialize, Serialize};

use crate::{client::Client, secret::sha};

/// What there is. It is kept as the piece with the account's own ID.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OldShelf {
    pub talks: Vec<OldTalk>,
}

/// One DM or private channel, as far as it has been brought.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OldTalk {
    /// The file it came in and its number there: bringing that file again goes on where it stopped.
    pub book: Id,
    pub number: u32,
    pub name: String,
    pub dm: bool,
    pub people: Vec<String>,
    pub pieces: Vec<OldPart>,
    /// Nothing of it is missing.
    pub whole: bool,
    /// Which room it was over there. Files from before this was noted don't say.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub room: String,
    /// When the newest file it came from was made.
    #[serde(default)]
    pub made: i64,
}

impl OldTalk {
    /// Whether its pieces are the file's own, one for one, so that bringing the file goes on after them.
    pub fn is_as_in(&self, book: Id, number: u32) -> bool {
        (self.book, self.number) == (book, number) && self.pieces.iter().enumerate().all(|(at, part)| part.id == old_id(book, number, at as u32))
    }

    /// Whether this is the same conversation as another one. `has` is whether a message of that moment is in the
    /// other, which decides with the name or the people where a room isn't known.
    pub fn is_same(&self, other: &Self, has: impl Fn(i64) -> bool) -> bool {
        if !self.room.is_empty() && !other.room.is_empty() {
            return self.room == other.room;
        }
        (self.name == other.name || self.people == other.people) && self.pieces.first().is_some_and(|part| has(part.at))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OldPart {
    pub id: Id,
    /// When its first message was written.
    pub at: i64,
    pub count: u32,
}

/// Some messages, oldest first.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OldPiece {
    pub lines: Vec<OldLine>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OldLine {
    pub at: i64,
    pub by: String,
    #[serde(default)]
    pub me: bool,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<File>,
    /// Files that didn't come along, by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lost: Vec<String>,
    /// What people reacted with, and their names. Files from before 2027-01-01 don't say.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reacted: Vec<(String, Vec<String>)>,
}

/// The ID of a piece. The same one each time, so that one sent twice is there once.
pub fn old_id(book: Id, number: u32, piece: u32) -> Id {
    let words = [b"purrlor old piece 1", &book.0.as_bytes()[..], &number.to_be_bytes(), &piece.to_be_bytes()].concat();
    let mut half = [0; 16];
    half.copy_from_slice(&sha(&words)[..16]);
    Id(uuid::Builder::from_custom_bytes(half).into_uuid())
}

/// A line that is being brought, as far as it takes to find it among what is there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OldSaid<'a> {
    pub at: i64,
    pub me: bool,
    pub text: &'a str,
    /// Whether files come with it.
    pub files: bool,
}

/// Where a line comes from: what is there (the piece, and the line in it), what is being brought, or both, where
/// that has something newer or a file that is missing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OldTake {
    pub there: Option<(usize, usize)>,
    pub new: Option<usize>,
}

/// Puts a conversation that is brought again together with what is there of it, so that each message is in it once.
/// Gives what belongs in the place of each piece. Nothing that is there goes, also if it isn't in `new`. A message
/// is known by when it was sent, to the millisecond, and by what it says or whether it is one's own: names and texts change.
/// `newer` says that `new` is from later than what is there.
pub fn old_merge(there: &[OldPiece], new: &[OldSaid], newer: bool) -> Vec<Vec<OldTake>> {
    let flat: Vec<(usize, usize)> = there.iter().enumerate().flat_map(|(piece, all)| (0..all.lines.len()).map(move |line| (piece, line))).collect();
    let line = |at: usize| &there[flat[at].0].lines[flat[at].1];
    let mut known: HashMap<i64, Vec<usize>> = HashMap::new();
    for at in 0..flat.len() {
        known.entry(line(at).at).or_default().push(at);
    }
    // First those that are the same in all, in case two were sent in the same millisecond. What is one's own in one file is
    // another's in the next if somebody had two accounts there.
    let mut found: Vec<Option<usize>> = vec![None; new.len()];
    let like: [fn(&OldLine, &OldSaid) -> bool; 3] = [|old, new| old.me == new.me && old.text == new.text, |old, new| old.text == new.text, |old, new| old.me == new.me];
    for like in like {
        for (said, found) in new.iter().zip(&mut found).filter(|(_, found)| found.is_none()) {
            let Some(left) = known.get_mut(&said.at) else { continue };
            if let Some(at) = left.iter().position(|at| like(line(*at), said)) {
                *found = Some(left.remove(at));
            }
        }
    }
    let mut from: Vec<Option<usize>> = vec![None; flat.len()];
    for (number, at) in found.iter().enumerate().filter_map(|(number, found)| found.map(|at| (number, at))) {
        from[at] = Some(number);
    }
    // What is new comes after what is before it in the file, and after what only is there and is older.
    let mut before: Vec<Vec<usize>> = vec![vec![]; flat.len() + 1];
    let mut place = 0;
    for (number, found) in found.iter().enumerate() {
        if let Some(at) = found {
            place = at + 1;
            continue;
        }
        while place < flat.len() && from[place].is_none() && line(place).at <= new[number].at {
            place += 1;
        }
        before[place].push(number);
    }
    let mut all: Vec<Vec<OldTake>> = vec![vec![]; there.len().max(1)];
    let fresh = |number: &usize| OldTake { there: None, new: Some(*number) };
    for (at, before) in before.iter().enumerate() {
        // At the end of the piece that the line before them is in.
        let piece = flat.get(at.saturating_sub(1)).map_or(0, |(piece, _)| *piece);
        all[piece].extend(before.iter().map(fresh));
        let Some(&(piece, number)) = flat.get(at) else { continue };
        let old = line(at);
        let more = from[at].filter(|from| {
            let said = new[*from];
            (newer && said.text != old.text) || (said.files && old.files.is_empty() && !old.lost.is_empty())
        });
        all[piece].push(OldTake { there: Some((piece, number)), new: more });
    }
    all
}

/// IDs for pieces that are put together here, which are none of a file's own and none of `taken`. The same ones
/// each time, so that what was broken off and begins again leaves nothing behind.
pub fn old_ids(book: Id, number: u32, taken: BTreeSet<Id>) -> impl Iterator<Item = Id> {
    (0..).map(move |piece| old_id(book, number ^ u32::MAX, piece)).filter(move |id| !taken.contains(id))
}

impl Client {
    /// `None` if nothing was brought. `forbidden` while this device can't open the account's messages.
    pub async fn old_shelf(&self) -> Result<Option<OldShelf>, Code> {
        self.old(self.me()?).await
    }

    pub async fn keep_shelf(&self, shelf: &OldShelf) -> Result<(), Code> {
        self.keep_old(self.me()?, shelf, vec![]).await
    }

    pub async fn old_piece(&self, id: Id) -> Result<Option<OldPiece>, Code> {
        self.old(id).await
    }

    pub async fn keep_piece(&self, id: Id, piece: &OldPiece) -> Result<(), Code> {
        let files = piece.lines.iter().flat_map(|line| &line.files).map(|file| file.media.clone()).collect();
        self.keep_old(id, piece, files).await
    }

    /// Lets a piece go that is no longer on the shelf. An older server says `bad_request` and keeps it, where it is in nobody's way.
    pub async fn drop_piece(&self, id: Id) -> Result<(), Code> {
        self.act_now(Action::OldKeep { id, sealed: Vec::new().into(), files: vec![] }).await
    }

    fn me(&self) -> Result<Id, Code> {
        self.account().ok().flatten().map(|account| account.id).ok_or(Code::SignedOut)
    }

    async fn old<T: serde::de::DeserializeOwned>(&self, id: Id) -> Result<Option<T>, Code> {
        let me = self.me()?;
        let Answer::Old { sealed } = self.get(Query::Old { id }).await? else { return Err(Code::ServerError) };
        let Some(sealed) = sealed else { return Ok(None) };
        self.whole(|whole| whole.read_own(me, id, &sealed)).ok_or(Code::Forbidden)?.map(Some).ok_or(Code::BadRequest)
    }

    async fn keep_old(&self, id: Id, what: &impl Serialize, files: Vec<String>) -> Result<(), Code> {
        let me = self.me()?;
        let sealed = self.whole(|whole| whole.seal_own(me, id, what)).ok_or(Code::Forbidden)?.ok_or(Code::Unknown)?;
        if sealed.len() > MAX_OLD {
            return Err(Code::TooLarge);
        }
        self.act_now(Action::OldKeep { id, sealed: sealed.into(), files }).await
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn line(at: i64, text: &str) -> OldLine {
        OldLine { at, by: "Tom".into(), me: false, text: text.into(), files: vec![], lost: vec![], reacted: vec![] }
    }

    fn pieces(all: &[&[(i64, &str)]]) -> Vec<OldPiece> {
        all.iter().map(|lines| OldPiece { lines: lines.iter().map(|(at, text)| line(*at, text)).collect() }).collect()
    }

    fn said<'a>(all: &[(i64, &'a str)]) -> Vec<OldSaid<'a>> {
        all.iter().map(|(at, text)| OldSaid { at: *at, me: false, text, files: false }).collect()
    }

    /// What it says then, piece by piece, with `+` before what is new and `*` before what changed.
    fn after(there: &[OldPiece], new: &[OldSaid], newer: bool) -> Vec<String> {
        let one = |take: &OldTake| match (take.there, take.new) {
            (Some((piece, line)), None) => there[piece].lines[line].text.clone(),
            (None, Some(new_one)) => format!("+{}", new[new_one].text),
            (Some(_), Some(new_one)) => format!("*{}", new[new_one].text),
            (None, None) => panic!(),
        };
        old_merge(there, new, newer).iter().map(|takes| takes.iter().map(one).collect::<Vec<_>>().join(" ")).collect()
    }

    #[test]
    fn what_is_brought_again_is_there_once() {
        let there = pieces(&[&[(1, "a"), (2, "b")], &[(3, "c")]]);
        assert_eq!(after(&there, &said(&[(1, "a"), (2, "b"), (3, "c")]), true), ["a b", "c"]);
        // More at the end, in the middle and before all of it. What only is there stays where it was.
        assert_eq!(after(&there, &said(&[(1, "a"), (2, "b"), (3, "c"), (4, "d"), (5, "e")]), true), ["a b", "c +d +e"]);
        assert_eq!(after(&there, &said(&[(0, "o"), (1, "a"), (2, "x"), (3, "c")]), true), ["+o a *x", "c"]);
        assert_eq!(after(&there, &said(&[(2, "b"), (2, "bb"), (3, "c")]), true), ["a b +bb", "c"]);
        assert_eq!(after(&there, &said(&[(1, "a"), (4, "d")]), true), ["a b", "c +d"]);
        assert_eq!(after(&there, &said(&[(4, "d")]), true), ["a b", "c +d"]);
        assert_eq!(after(&there, &[], true), ["a b", "c"]);
        assert_eq!(after(&[], &said(&[(1, "a"), (2, "b")]), true), ["+a +b"]);
        // One that couldn't be read holds nothing up.
        assert_eq!(after(&pieces(&[&[], &[(3, "c")]]), &said(&[(1, "a"), (3, "c")]), true), ["", "+a c"]);
    }

    #[test]
    fn two_of_the_same_moment_are_two() {
        let there = pieces(&[&[(1, "a"), (1, "b")]]);
        assert_eq!(after(&there, &said(&[(1, "b"), (1, "a")]), true), ["a b"]);
        assert_eq!(after(&there, &said(&[(1, "a"), (1, "b"), (1, "b")]), true), ["a b +b"]);
        let mine = |text| OldSaid { at: 1, me: true, text, files: false };
        assert_eq!(after(&there, &[mine("a"), mine("c")], true), ["a b +c"], "the first is the same from another account");
    }

    #[test]
    fn what_changed_since_is_taken_over_and_what_is_older_is_not() {
        let mut there = pieces(&[&[(1, "helo"), (2, "")]]);
        there[0].lines[1].lost = vec!["cat.png".into()];
        let new = [OldSaid { at: 1, me: false, text: "hello", files: false }, OldSaid { at: 2, me: false, text: "", files: true }];
        assert_eq!(after(&there, &new, true), ["*hello *"]);
        assert_eq!(after(&there, &new, false), ["helo *"], "its picture was missing either way");
        (there[0].lines[1].lost, there[0].lines[1].files) = (vec![], vec![File::default()]);
        assert_eq!(after(&there, &new, true), ["*hello "]);
    }

    #[test]
    fn a_conversation_is_known_again() {
        let (book, part) = (Id::new(), |at| OldPart { id: Id::new(), at, count: 1 });
        let talk = |room: &str, name: &str, at| OldTalk { book, number: 0, name: name.into(), dm: true, people: vec![name.into()], pieces: vec![part(at)], whole: true, room: room.into(), made: 0 };
        let same = |one: &OldTalk, other: &OldTalk| one.is_same(other, |at| other.pieces.iter().any(|part| part.at == at));
        assert!(same(&talk("!a", "Tom", 1), &talk("!a", "Thomas", 2)) && !same(&talk("!a", "Tom", 1), &talk("!b", "Tom", 1)));
        // From before files said which room it was.
        assert!(same(&talk("", "Tom", 1), &talk("!a", "Tom", 1)) && same(&talk("", "Tom", 1), &talk("", "Tom", 1)));
        assert!(same(&OldTalk { dm: false, ..talk("", "Tom", 1) }, &talk("!a", "Tom", 1)), "nor always that it was a DM");
        assert!(!same(&talk("", "Tom", 1), &talk("!a", "Tom", 2)) && !same(&talk("", "Tom", 1), &talk("!a", "Luna", 1)));

        let mut one = talk("", "Tom", 1);
        assert!(!one.is_as_in(book, 0));
        one.pieces = (0..3).map(|piece| OldPart { id: old_id(book, 0, piece), ..part(1) }).collect();
        assert!(one.is_as_in(book, 0) && !one.is_as_in(Id::new(), 0));
        let ids: Vec<Id> = old_ids(book, 0, BTreeSet::new()).take(3).collect();
        assert!(ids.iter().all(|id| !one.pieces.iter().any(|part| part.id == *id)));
        assert_eq!(old_ids(book, 0, [ids[1]].into()).take(2).collect::<Vec<_>>(), [ids[0], ids[2]]);
    }
}
