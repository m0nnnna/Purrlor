//! The app's own database. Each frame from the server is stored in one transaction together with how far
//! it gets us, so stopping at any moment leaves a copy that is behind and never one that is wrong.
use std::{cell::{Cell, RefCell}, collections::{BTreeMap, HashMap}, fs, path::Path};

use purrlor_protocol::{Account, Action, CalendarEvent, Change as What, Channel, Code, Coming, Counts, Dm, Emote, Hook, Event, Id, InCall, Level, LevelSet, LinksAs, LogId, Marks, Nsfw, Previews, Member, Message, Permission, Position, PostsAt, Reminder, Reported, Role, Secret, SecurityNote, Space, Standing, decode, encode, Version};
use rusqlite::{Connection, ErrorCode, OptionalExtension, Row, Transaction, config::DbConfig, params};
use uuid::Uuid;

type Result<T> = rusqlite::Result<T>;

const VERSION: i32 = 11;
/// What a copy from version 1 lacks. It has no message with files: there were none to be had.
const TO_2: &str = "
alter table messages add files blob;
alter table messages add embeds blob;
create table emotes (id blob primary key, space blob not null, data blob not null) without rowid;
create index emotes_space on emotes (space);
";
/// What a copy from version 2 lacks. None of its messages says whom it mentions: the server had no mentions.
const TO_3: &str = "
alter table messages add mentions blob;
alter table channels add mentions integer not null default 0;
-- `target` is a channel, or a Space for what goes for the whole of it.
create table levels (target blob primary key, space blob not null, level text not null) without rowid;
create table security (n integer primary key, data blob not null);
-- This app's own session, so that it isn't told of what it did itself.
alter table account add session blob;
";
/// What a copy from version 3 lacks: who is in which voice channel. Those from before a server had calls had none.
const TO_4: &str = "
create table calls (space blob not null, account blob not null, channel blob not null, data blob not null, primary key (space, account)) without rowid;
create index calls_channel on calls (channel);
";
/// What a copy from version 4 lacks: DMs.
const TO_5: &str = "
-- Who signed it if it was opened, or else all of its encrypted part, to try again.
alter table messages add secret blob;
-- What this device holds of keys.
create table kept (name blob primary key, data blob not null);
-- The identities people had, and whether this person has been told of it, if it was not the first.
create table pins (account blob not null, identity blob not null, name text not null, seen integer not null, primary key (account, identity)) without rowid;
";
const TABLES: &str = "
create table logs (id text primary key, epoch integer not null, n integer not null) without rowid;
create table account (only_row integer primary key check (only_row = 1), id blob not null, name text not null);
-- `data` is the thing itself as the server sent it, and `me` this person's membership.
create table spaces (id blob primary key, data blob not null, me blob) without rowid;
create table roles (id blob primary key, space blob not null, data blob not null) without rowid;
create index roles_space on roles (space);
create table channels (
    id blob primary key,
    space blob not null,
    data blob not null,
    unread integer not null default 0,
    read integer not null default 0,
    last integer not null default 0,
    -- What is held of its messages: everything from `low` to `have`, and nothing before `low` exists if `start`.
    have integer not null default 0,
    low integer not null default 0,
    start integer not null default 0
) without rowid;
create index channels_space on channels (space);
create table messages (
    id blob primary key,
    channel blob not null,
    n integer not null,
    changed integer not null,
    at integer not null,
    author text not null,
    text text not null,
    reply blob,
    edited integer not null,
    deleted integer not null
) without rowid;
create index messages_order on messages (channel, n);
-- Kinds of event this version doesn't know, for one that does.
-- What the app itself wants to find again: where someone was, what they were writing, how they like it to look.
create table notes (name text primary key, text text not null) without rowid;
-- Spaces the person is in that the server hasn't sent yet.
create table coming (space blob primary key) without rowid;
create table unknown_events (log text not null, n integer not null, event blob not null, primary key (log, n)) without rowid;
-- What the person did that the server hasn't confirmed, oldest first.
create table outbox (
    seq integer primary key autoincrement,
    space blob not null,
    channel blob,
    message blob,
    action blob not null,
    at integer not null,
    failed text
);
create index outbox_channel on outbox (channel);
";

/// What a copy from version 5 lacks: how far a Space's posts are.
const TO_6: &str = "
create table posts_at (space blob primary key, last integer not null default 0, seen integer not null default 0) without rowid;
";

/// What a copy from version 6 lacks: threads, what others did to messages, and who is blocked. Messages from a
/// server that had none of this have none.
const TO_7: &str = "
alter table messages add thread blob;
alter table messages add marks blob;
create index messages_thread on messages (thread, n) where thread is not null;
create table blocked (account blob primary key, name text not null) without rowid;
";

/// What a copy from version 7 lacks: what this person has covered for themselves.
const TO_8: &str = "
create table nsfw_mine (id blob primary key) without rowid;
";
/// What a copy from before version 9 lacks: which messages are saved, and what wrote those that no person did.
const TO_9: &str = "
create table saved (id blob primary key) without rowid;
alter table messages add hook blob;
";
const TO_10: &str = "
-- Each Space's calendar. `mine` is what this person says of it.
create table calendar (id blob primary key, space blob not null, data blob not null, mine blob) without rowid;
create index calendar_space on calendar (space);
create table reminders (message blob primary key, data blob not null) without rowid;
alter table posts_at add news integer not null default 0;
create table space_order (space blob primary key, place integer not null) without rowid;
-- What messages of DMs said before they were edited. The server can't know.
create table versions (message blob not null, number integer not null, channel blob not null, at integer not null, text text not null, primary key (message, number)) without rowid;
";

/// What a copy from version 10 lacks: what people are called.
const TO_11: &str = "
-- By full name, in a Space, or with none what they like to be called everywhere. Those that screens have shown.
create table names (space blob not null, name text not null, called text not null, primary key (space, name)) without rowid;
";
/// Past this many, what people like to be called is asked for again from nothing.
const NAMES: usize = 5000;

/// Something waiting to be sent.
#[derive(Debug, Clone, PartialEq)]
pub struct Pending {
    pub seq: i64,
    pub action: Action,
    /// The app's time, in milliseconds.
    pub at: i64,
    /// The server said no, and why. It waits for the person to retry or drop it.
    pub failed: Option<Code>,
}

/// A message as the app draws it.
#[derive(Debug, Clone, PartialEq)]
pub struct Shown {
    /// `n` is 0 until the server has it.
    pub message: Message,
    /// It, or a change to it, is on its way.
    pub sending: bool,
    pub failed: Option<Code>,
    /// To retry or drop it with.
    pub pending: Option<i64>,
    /// In a DM: it is signed with a key that isn't known to be its writer's.
    pub doubt: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Badge {
    pub channel: Channel,
    pub counts: Counts,
    /// How much they want to hear from it: what was chosen for it, else for its Space, else mentions.
    pub level: Level,
    /// What was chosen for this channel itself.
    pub chosen: Option<Level>,
}

/// What is held of a channel's messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Held {
    pub have: i64,
    pub low: i64,
    pub start: bool,
}

/// A Space, its roles, and where this person stands in it.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub space: Space,
    /// Lowest first.
    pub roles: Vec<Role>,
    pub me: Member,
}

impl Place {
    pub fn standing(&self) -> Standing<'_> {
        self.space.standing(&self.roles, &self.me)
    }

    /// Whether to offer something, in a channel or in the Space. The server always checks again.
    pub fn can(&self, permission: Permission, channel: Option<&Channel>, now: i64) -> bool {
        self.standing().can(permission, channel.map(|channel| channel.rules.as_slice()), now)
    }
}

pub struct Store {
    db: Connection,
    /// What was read of Spaces. Every screen asks for it whenever anything changed, and it hardly ever did.
    known: RefCell<Known>,
    places: Cell<u64>,
}

/// Spaces as they were read, until something about one is written.
#[derive(Default)]
struct Known {
    spaces: Option<Vec<Space>>,
    places: HashMap<Id, Option<Place>>,
}

impl Store {
    /// Opens the database, making it if needed. One that is damaged is put aside and started again: the
    /// server has everything but what wasn't sent yet.
    pub fn open(path: &Path) -> Result<Self> {
        match Self::ready(Connection::open(path)?) {
            Err(error) if matches!(error.sqlite_error_code(), Some(ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt)) => {
                for end in ["", "-wal", "-shm"] {
                    let from = format!("{}{end}", path.display());
                    let _ = fs::rename(&from, format!("{}.damaged{end}", path.display()));
                }
                Self::ready(Connection::open(path)?)
            }
            other => other,
        }
    }

    /// A store that is gone when the app closes.
    pub fn in_memory() -> Result<Self> {
        Self::ready(Connection::open_in_memory()?)
    }

    /// Goes on from a copy that [`Store::copy`] made. One that can't be read is started again.
    pub fn restore(copy: &[u8]) -> Result<Self> {
        let read = || {
            let mut db = Connection::open_in_memory()?;
            db.deserialize_read_exact("main", copy, copy.len(), false)?;
            let store = Self::ready(db)?;
            // Reads every page that matters at the start, so damage shows here and not later.
            store.outbox()?;
            for space in store.spaces()? {
                store.place(space.id)?;
                store.channels(space.id)?;
            }
            Ok::<_, rusqlite::Error>(store)
        };
        if copy.is_empty() { Self::in_memory() } else { read().or_else(|_| Self::in_memory()) }
    }

    /// All of it, as the file would be. For a browser, which has no files and keeps this instead.
    pub fn copy(&mut self) -> Result<Vec<u8>> {
        self.db.serialize("main").map(|data| data.to_vec())
    }

    /// Keeps only the newest messages of each channel: `most` of them, and fewer if what their links show is more than
    /// `bytes`, since in a DM the pictures are in it. The rest can be fetched again.
    pub fn trim(&mut self, most: i64, bytes: i64) -> Result<()> {
        self.write(|change| {
            let channels: Vec<Uuid> = change.0.prepare("select id from channels")?.query_map([], |row| row.get(0))?.collect::<Result<_>>()?;
            for channel in channels {
                let low: Option<i64> = change.0.query_row(
                    "select max(n) from (select n, row_number() over newest as place, sum(ifnull(length(embeds), 0)) over newest as size from messages where channel = ?1 window newest as (order by n desc)) where place > ?2 or size > ?3",
                    params![channel, most, bytes], |row| row.get(0),
                )?;
                if let Some(low) = low {
                    change.0.execute("delete from messages where channel = ?1 and n <= ?2", params![channel, low])?;
                    change.0.execute("update channels set start = 0, low = (select min(n) from messages where channel = ?1) where id = ?1", [channel])?;
                }
            }
            Ok(())
        })?;
        self.db.execute_batch("vacuum")
    }

    /// Takes over what another copy of this store still had to send.
    pub fn adopt(&mut self, other: &Self) -> Result<()> {
        if self.account()?.map(|account| account.id) != other.account()?.map(|account| account.id) {
            return Ok(());
        }
        let have: Vec<Action> = self.outbox()?.into_iter().map(|pending| pending.action).collect();
        for pending in other.outbox()?.into_iter().filter(|pending| !have.contains(&pending.action)) {
            let seq = self.queue(&pending.action, pending.at)?;
            self.fail(seq, pending.failed)?;
        }
        Ok(())
    }

    /// What people are called in a Space by full name, or without one what they like to be called everywhere: those
    /// that were kept.
    pub fn names(&self, space: Option<Id>) -> Result<HashMap<String, String>> {
        self.db.prepare_cached("select name, called from names where space = ?1")?.query_map([place(space)], |row| Ok((row.get(0)?, row.get(1)?)))?.collect()
    }

    /// Keeps what these people are called, and that the others with a name there have none any more.
    pub fn set_names(&mut self, space: Option<Id>, names: &HashMap<&str, &str>) -> Result<()> {
        let was = self.names(space)?;
        let mut new: Vec<(&str, &str)> = names.iter().map(|(name, called)| (*name, *called)).filter(|(name, called)| was.get(*name).map(String::as_str) != Some(*called)).collect();
        new.extend(was.keys().filter(|name| !names.contains_key(name.as_str())).map(|name| (name.as_str(), "")));
        self.name_people(space, &new)
    }

    /// Keeps what these people are called, or with nothing that they aren't called anything there.
    pub fn name_people(&mut self, space: Option<Id>, names: &[(&str, &str)]) -> Result<()> {
        let place = place(space);
        let mut is = self.db.prepare_cached("select called from names where space = ?1 and name = ?2")?;
        let mut new = Vec::new();
        for (name, called) in names {
            let was: Option<String> = is.query_row(params![place, name], |row| row.get(0)).optional()?;
            if was.as_deref().unwrap_or_default() != *called {
                new.push((name, called));
            }
        }
        drop(is);
        if new.is_empty() {
            return Ok(());
        }
        self.write(|change| {
            for (name, called) in new {
                if called.is_empty() {
                    change.0.prepare_cached("delete from names where space = ?1 and name = ?2")?.execute(params![place, name])?;
                } else {
                    change.0.prepare_cached("insert into names (space, name, called) values (?1, ?2, ?3) on conflict do update set called = ?3")?.execute(params![place, name, called])?;
                }
            }
            Ok(())
        })
    }

    /// What people like to be called, for a start. Too many, and they are asked for anew.
    pub(crate) fn displays(&mut self) -> Result<HashMap<String, String>> {
        let all = self.names(None)?;
        if all.len() > NAMES {
            self.db.execute("delete from names where space = ?1", [Uuid::nil()])?;
        }
        Ok(all)
    }

    /// What this device holds of keys.
    pub fn kept(&self) -> Result<HashMap<Vec<u8>, Vec<u8>>> {
        self.db.prepare("select name, data from kept")?.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?.collect()
    }

    /// What makes a Space a DM. `Ok(None)` if this isn't one, or isn't here.
    pub fn dm(&self, space: Id) -> Result<Option<Dm>> {
        Ok(self.space(space)?.and_then(|space| space.dm))
    }

    pub fn space(&self, space: Id) -> Result<Option<Space>> {
        self.db.prepare_cached("select data from spaces where id = ?1")?.query_row([space.0], |row| read(row, 0)).optional()
    }

    /// Messages this device couldn't open, with their Space and channel.
    pub fn closed(&self) -> Result<Vec<(Id, Id, Message)>> {
        let mut found = self.db.prepare("select m.*, c.space from messages m join channels c on c.id = m.channel where m.secret is not null and not m.deleted")?;
        let all: Vec<(Id, Id, Message)> = found.query_map([], |row| Ok((Id(row.get("space")?), Id(row.get("channel")?), message(row)?)))?.collect::<Result<_>>()?;
        Ok(all.into_iter().filter(|(_, _, message)| message.secret.as_ref().is_some_and(|secret| !secret.is_open())).collect())
    }

    /// Whether an identity is known to be this person's. `None` if nothing is known of them.
    pub fn pinned(&self, name: &str, identity: &[u8]) -> Result<Option<bool>> {
        self.db.prepare_cached("select max(identity = ?2) from pins where name = ?1")?.query_row(params![name, identity], |row| row.get(0))
    }

    /// Those of these people whose identity isn't the one it was, until [`Store::keys_seen`].
    pub fn changed_keys(&self, people: &[Account]) -> Result<Vec<Account>> {
        let mut found = self.db.prepare_cached("select 1 from pins where account = ?1 and not seen")?;
        let mut changed = Vec::new();
        for person in people {
            if found.exists([person.id.0])? {
                changed.push(person.clone());
            }
        }
        Ok(changed)
    }

    pub fn keys_seen(&mut self, account: Id) -> Result<()> {
        self.db.execute("update pins set seen = 1 where account = ?1", [account.0]).map(|_| ())
    }

    /// Leaves nothing: for signing out.
    pub fn erase(&mut self) -> Result<()> {
        self.write(|change| {
            change.erase()?;
            change.0.execute("delete from account", []).map(|_| ())
        })
    }

    /// Forgets what isn't sent yet: for a second copy of a store whose first will send it.
    pub fn drop_outbox(&mut self) -> Result<()> {
        self.db.execute("delete from outbox", []).map(|_| ())
    }

    pub fn note(&self, name: &str) -> Result<Option<String>> {
        self.db.prepare_cached("select text from notes where name = ?1")?.query_row([name], |row| row.get(0)).optional()
    }

    /// What this person chose about links. It is kept as a note.
    pub fn previews(&self) -> Result<Previews> {
        let note = self.note("previews")?.unwrap_or_default();
        let (show, dms) = note.split_once(' ').unwrap_or((&note, ""));
        Ok(Previews { show: match show { "cards" => LinksAs::Cards, "links" => LinksAs::Links, _ => LinksAs::All }, dms: dms == "dms" })
    }

    pub fn set_note(&mut self, name: &str, text: &str) -> Result<()> {
        if text.is_empty() {
            return self.db.execute("delete from notes where name = ?1", [name]).map(|_| ());
        }
        self.db.execute("insert into notes (name, text) values (?1, ?2) on conflict do update set text = ?2", [name, text]).map(|_| ())
    }

    fn ready(mut db: Connection) -> Result<Self> {
        db.pragma_update_and_check(None, "journal_mode", "wal", |_| Ok(()))?;
        // Losing power can cost the last few frames, which the server sends again. Not so for the outbox: see `queue`.
        db.pragma_update(None, "synchronous", "normal")?;
        // Plans don't depend on what is looked for. Otherwise some are made again each time.
        db.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_QPSG, true)?;
        let version: i32 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version < VERSION {
            let tx = db.transaction()?;
            if version == 0 {
                tx.execute_batch(TABLES)?;
            }
            if version < 2 {
                tx.execute_batch(TO_2)?;
            }
            if version < 3 {
                tx.execute_batch(TO_3)?;
            }
            if version < 4 {
                tx.execute_batch(TO_4)?;
            }
            if version < 5 {
                tx.execute_batch(TO_5)?;
            }
            if version < 6 {
                tx.execute_batch(TO_6)?;
            }
            if version < 7 {
                tx.execute_batch(TO_7)?;
            }
            if version < 8 {
                tx.execute_batch(TO_8)?;
            }
            if version < 9 {
                tx.execute_batch(TO_9)?;
            }
            if version < 10 {
                tx.execute_batch(TO_10)?;
            }
            if version < 11 {
                tx.execute_batch(TO_11)?;
            }
            tx.pragma_update(None, "user_version", VERSION)?;
            tx.commit()?;
        }
        Ok(Self { db, known: RefCell::default(), places: Cell::new(0) })
    }

    pub fn write<T>(&mut self, work: impl FnOnce(&Change) -> Result<T>) -> Result<T> {
        let change = Change(self.db.transaction()?, Cell::new(false));
        let done = work(&change)?;
        let Change(all, spaces) = change;
        all.commit()?;
        if spaces.get() {
            self.known.take();
            self.places.set(self.places.get() + 1);
        }
        Ok(done)
    }

    /// Goes up when what [`Store::account`] and [`Store::place`] give may have changed.
    pub fn places_changed(&self) -> u64 {
        self.places.get()
    }

    pub fn logs(&self) -> Result<Vec<(LogId, Position)>> {
        let mut found = self.db.prepare_cached("select id, epoch, n from logs")?;
        let rows = found.query_map([], |row| Ok((row.get::<_, String>(0)?.parse().ok(), Position { epoch: row.get(1)?, n: row.get(2)? })))?;
        rows.filter_map(|row| row.map(|(log, at)| log.map(|log| (log, at))).transpose()).collect()
    }

    pub fn position(&self, log: LogId) -> Result<Option<Position>> {
        position(&self.db, log)
    }

    pub fn account(&self) -> Result<Option<Account>> {
        self.db.prepare_cached("select id, name from account")?.query_row([], |row| Ok(Account { id: Id(row.get(0)?), name: row.get(1)? })).optional()
    }

    /// How far a Space's posts are: there are new ones if `last` is over `seen`.
    pub fn posts_at(&self, space: Id) -> Result<PostsAt> {
        let found = self.db.prepare_cached("select last, seen, news from posts_at where space = ?1")?.query_row([space.0], |row| Ok(PostsAt { last: row.get(0)?, seen: row.get(1)?, news: row.get(2)? })).optional()?;
        Ok(found.unwrap_or_default())
    }

    /// Everyone this person has a DM with.
    pub fn dm_people(&self) -> Result<Vec<Account>> {
        Ok(self.all_spaces()?.into_iter().filter_map(|space| space.dm).flat_map(|dm| dm.people).collect())
    }

    fn all_spaces(&self) -> Result<Vec<Space>> {
        if let Some(spaces) = &self.known.borrow().spaces {
            return Ok(spaces.clone());
        }
        let spaces: Vec<Space> = self.db.prepare_cached("select data from spaces")?.query_map([], |row| read(row, 0))?.collect::<Result<_>>()?;
        self.known.borrow_mut().spaces = Some(spaces.clone());
        Ok(spaces)
    }

    /// The DMs of [`Store::dms`] without those this person took off the list.
    pub fn listed_dms(&self) -> Result<Vec<(Space, Badge)>> {
        let mut found = self.dms()?;
        let away: BTreeMap<String, i64> = self.db.prepare_cached("select substr(name, 6), text from notes where name like 'away %'")?.query_map([], |row| Ok((row.get(0)?, row.get::<_, String>(1)?.parse().unwrap_or(0))))?.collect::<Result<_>>()?;
        if !away.is_empty() {
            found.retain(|(space, badge)| away.get(&space.id.to_string()).is_none_or(|n| badge.counts.last > *n));
        }
        Ok(found)
    }

    /// Someone's DMs and the one channel of each, those last written in first.
    pub fn dms(&self) -> Result<Vec<(Space, Badge)>> {
        let mut newest = self.db.prepare_cached("select max(at) from messages where channel = ?1")?;
        let mut found = Vec::new();
        for space in self.all_spaces()?.into_iter().filter(|space| space.dm.is_some()) {
            let Some(badge) = self.channels(space.id)?.into_iter().next() else { continue };
            let at: Option<i64> = newest.query_row([badge.channel.id.0], |row| row.get(0))?;
            // Its ID says when it was made. What is unread isn't here yet, so there its time isn't known.
            let made = || space.id.0.get_timestamp().map_or(0, |made| made.to_unix().0 as i64 * 1000);
            found.push(((badge.counts.unread > 0, at.unwrap_or_else(made)), (space, badge)));
        }
        found.sort_by_key(|(order, _)| std::cmp::Reverse(*order));
        Ok(found.into_iter().map(|(_, dm)| dm).collect())
    }

    /// The Spaces, by name. DMs are apart: see [`Store::dms`].
    pub fn spaces(&self) -> Result<Vec<Space>> {
        let mut spaces = self.all_spaces()?;
        spaces.retain(|space| space.dm.is_none());
        // In this person's own order, and those that aren't in it after them by name.
        let order: BTreeMap<Id, i64> = self.db.prepare_cached("select space, place from space_order")?.query_map([], |row| Ok((Id(row.get(0)?), row.get(1)?)))?.collect::<Result<_>>()?;
        spaces.sort_by_cached_key(|space| (order.get(&space.id).copied().unwrap_or(i64::MAX), space.name.to_lowercase(), space.id));
        Ok(spaces)
    }

    /// Whether the person is in this Space, but it isn't here yet.
    pub fn coming(&self, space: Id) -> Result<bool> {
        self.db.prepare_cached("select 1 from coming where space = ?1")?.exists([space.0])
    }

    /// `None` for a Space this person isn't in.
    pub fn place(&self, space: Id) -> Result<Option<Place>> {
        if let Some(place) = self.known.borrow().places.get(&space) {
            return Ok(place.clone());
        }
        let found = self.db.prepare_cached("select data, me from spaces where id = ?1 and me is not null")?.query_row([space.0], |row| Ok((read(row, 0)?, read(row, 1)?))).optional()?;
        let place = match found {
            Some((there, me)) => Some(Place { space: there, roles: roles(&self.db, space)?, me }),
            None => None,
        };
        self.known.borrow_mut().places.insert(space, place.clone());
        Ok(place)
    }

    /// What a DM's message said before, as far as this device saw it, and what it says now.
    pub fn versions(&self, message: Id) -> Result<Vec<Version>> {
        let mut found = self.db.prepare_cached("select text, at from (select text, at, number from versions where message = ?1 union all select text, case when edited then 0 else at end, 1e9 from messages where id = ?1) order by number")?;
        found.query_map([message.0], |row| Ok(Version { text: row.get(0)?, at: row.get(1)? }))?.collect()
    }

    /// A Space's custom emotes by name.
    pub fn emotes(&self, space: Id) -> Result<Vec<Emote>> {
        let mut found = self.db.prepare_cached("select data from emotes where space = ?1")?;
        let mut emotes: Vec<Emote> = found.query_map([space.0], |row| read(row, 0))?.collect::<Result<_>>()?;
        emotes.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(emotes)
    }

    /// Who is in a Space's voice channels, by name.
    pub fn calls(&self, space: Id) -> Result<Vec<InCall>> {
        let mut found = self.db.prepare_cached("select data from calls where space = ?1")?;
        let mut calls: Vec<InCall> = found.query_map([space.0], |row| read(row, 0))?.collect::<Result<_>>()?;
        calls.sort_by_cached_key(|person| (person.name.to_lowercase(), person.account));
        Ok(calls)
    }

    /// A Space's channels from top to bottom, each category followed by what is under it.
    pub fn channels(&self, space: Id) -> Result<Vec<Badge>> {
        let mut found = self.db.prepare_cached("select data, unread, read, last, mentions, (select level from levels where target = channels.id) from channels where space = ?1")?;
        let whole = self.level(space)?;
        let all: Vec<Badge> = found.query_map([space.0], |row| {
            let chosen = row.get::<_, Option<String>>(5)?.and_then(|name| Level::from_name(&name));
            let counts = Counts { unread: row.get(1)?, read: row.get(2)?, last: row.get(3)?, mentions: row.get(4)? };
            Ok(Badge { channel: read(row, 0)?, counts, level: Level::of(chosen, whole), chosen })
        })?.collect::<Result<_>>()?;
        let place: HashMap<Id, (i64, Id)> = all.iter().map(|badge| (badge.channel.id, (badge.channel.position, badge.channel.id))).collect();
        let mut all = all;
        all.sort_by_key(|Badge { channel, .. }| {
            let own = place[&channel.id];
            // One in a category this person can't see stands by itself.
            channel.parent.and_then(|parent| place.get(&parent)).map_or((own, None), |parent| (*parent, Some(own)))
        });
        Ok(all)
    }

    /// How many unread messages each Space has, and how many of them mention this person, those with none left
    /// out. What is set to nothing doesn't count.
    pub fn unread(&self) -> Result<HashMap<Id, (i64, i64)>> {
        let mut found = self.db.prepare_cached(
            "select space, sum(unread), sum(mentions) from channels c
             where coalesce((select level from levels where target = c.id), (select level from levels where target = c.space), '') <> 'nothing'
             group by space having sum(unread) > 0",
        )?;
        found.query_map([], |row| Ok((Id(row.get(0)?), (row.get(1)?, row.get(2)?))))?.collect()
    }

    /// The channels with something unread that this person wants to hear of.
    pub fn unread_channels(&self) -> Result<Vec<Id>> {
        let mut found = self.db.prepare_cached(
            "select id from channels c where unread > 0
             and coalesce((select level from levels where target = c.id), (select level from levels where target = c.space), '') <> 'nothing'",
        )?;
        found.query_map([], |row| row.get(0).map(Id))?.collect()
    }

    /// What was chosen for a Space, or for one channel.
    pub fn level(&self, target: Id) -> Result<Option<Level>> {
        let mut found = self.db.prepare_cached("select level from levels where target = ?1")?;
        let name: Option<String> = found.query_row([target.0], |row| row.get(0)).optional()?;
        Ok(name.and_then(|name| Level::from_name(&name)))
    }

    /// Security changes this person hasn't said they've seen, oldest first, without those made here.
    pub fn security(&self) -> Result<Vec<SecurityNote>> {
        let session: Option<Uuid> = self.db.query_row("select session from account", [], |row| row.get(0)).optional()?.flatten();
        let mut found = self.db.prepare_cached("select data from security order by n")?;
        let all: Vec<SecurityNote> = found.query_map([], |row| read(row, 0))?.collect::<Result<_>>()?;
        Ok(all.into_iter().filter(|note| note.session.is_none_or(|by| Some(by.0) != session)).collect())
    }

    /// Which session this app is, as the server said.
    pub fn set_session(&mut self, session: Id) -> Result<()> {
        self.db.execute("update account set session = ?1", [session.0]).map(|_| ())
    }

    pub fn message(&self, id: Id) -> Result<Option<Message>> {
        self.db.prepare_cached("select * from messages where id = ?1")?.query_row([id.0], message).optional()
    }

    /// The number `count` messages before `from`, or after it: as far as there are any. `None` if there are none.
    pub fn step(&self, channel: Id, from: i64, count: usize, older: bool) -> Result<Option<i64>> {
        let sql = if older {
            "select min(n) from (select n from messages where channel = ?1 and thread is null and n < ?2 order by n desc limit ?3)"
        } else {
            "select max(n) from (select n from messages where channel = ?1 and thread is null and n > ?2 order by n limit ?3)"
        };
        self.db.prepare_cached(sql)?.query_row(params![channel.0, from, count as i64], |row| row.get(0))
    }

    pub fn held(&self, channel: Id) -> Result<Option<Held>> {
        held(&self.db, channel)
    }

    /// The messages from number `low` up to but not including `before`, as [`Store::messages`] gives them.
    pub fn window(&self, channel: Id, low: i64, before: Option<i64>) -> Result<Vec<Shown>> {
        let mut found = self.db.prepare_cached("select * from messages where channel = ?1 and thread is null and n >= ?2 and n < ?3 order by n")?;
        let all = found.query_map(params![channel.0, low, before.unwrap_or(i64::MAX)], message)?.collect::<Result<_>>()?;
        self.with_unsent(channel, all, before.is_none().then_some(None))
    }

    /// The newest `most` messages before number `before`, oldest first, with what the person did to them and
    /// the server doesn't know yet. The newest page ends with what is still being sent.
    pub fn messages(&self, channel: Id, before: Option<i64>, most: usize) -> Result<Vec<Shown>> {
        let mut found = self.db.prepare_cached("select * from messages where channel = ?1 and thread is null and n < ?2 order by n desc limit ?3")?;
        let mut all: Vec<Message> = found.query_map(params![channel.0, before.unwrap_or(i64::MAX), most as i64], message)?.collect::<Result<_>>()?;
        all.reverse();
        self.with_unsent(channel, all, before.is_none().then_some(None))
    }

    /// What is here of a message's thread, oldest first.
    pub fn thread(&self, root: Id) -> Result<Vec<Message>> {
        self.db.prepare_cached("select * from messages where thread = ?1 and not deleted order by n")?.query_map([root.0], message)?.collect()
    }

    /// The posts, comments and messages this person has covered for themselves.
    pub fn nsfw_mine(&self) -> Result<Vec<Id>> {
        self.db.prepare_cached("select id from nsfw_mine")?.query_map([], |row| Ok(Id(row.get(0)?)))?.collect()
    }

    /// The messages this person has saved.
    pub fn saved(&self) -> Result<Vec<Id>> {
        self.db.prepare_cached("select id from saved")?.query_map([], |row| Ok(Id(row.get(0)?)))?.collect()
    }

    /// A Space's calendar as far as this device has it, soonest first.
    pub fn calendar(&self, space: Id) -> Result<Vec<CalendarEvent>> {
        let mut found = self.db.prepare_cached("select data, mine from calendar where space = ?1")?;
        let mut events: Vec<CalendarEvent> = found.query_map([space.0], event)?.collect::<Result<_>>()?;
        events.sort_by_key(|event| (event.plan.start, event.id));
        Ok(events)
    }

    pub fn event(&self, id: Id) -> Result<Option<CalendarEvent>> {
        self.db.query_row("select data, mine from calendar where id = ?1", [id.0], event).optional()
    }

    /// What this person goes to that isn't over, in any Space.
    pub fn going(&self, now: i64) -> Result<Vec<(Id, CalendarEvent)>> {
        let mut found = self.db.prepare_cached("select data, mine, space from calendar where mine is not null")?;
        let mut all: Vec<(Id, CalendarEvent)> = found.query_map([], |row| Ok((Id(row.get(2)?), event(row)?)))?.collect::<Result<_>>()?;
        all.retain(|(_, event)| event.mine == Some(Coming::Going) && event.plan.over() > now);
        all.sort_by_key(|(_, event)| (event.plan.start, event.id));
        Ok(all)
    }

    /// The messages this person waits to be reminded of, soonest first.
    pub fn reminders(&self) -> Result<Vec<Reminder>> {
        let mut all: Vec<Reminder> = self.db.prepare_cached("select data from reminders")?.query_map([], |row| read(row, 0))?.collect::<Result<_>>()?;
        all.sort_by_key(|one| (one.at, one.message));
        Ok(all)
    }

    /// The people this person has blocked, by name.
    pub fn blocked(&self) -> Result<Vec<Account>> {
        self.db.prepare_cached("select account, name from blocked order by name")?.query_map([], |row| Ok(Account { id: Id(row.get(0)?), name: row.get(1)? }))?.collect()
    }

    /// `end` says that these are the newest there are, in a thread or outside of any, so that what is still being
    /// sent there comes after them.
    pub(crate) fn with_unsent(&self, channel: Id, messages: Vec<Message>, end: Option<Option<Id>>) -> Result<Vec<Shown>> {
        let shown = |message| Shown { message, sending: false, failed: None, pending: None, doubt: false };
        let mut all: Vec<Shown> = messages.into_iter().map(shown).collect();
        for shown in &mut all {
            if let Some(secret) = shown.message.secret.as_ref().filter(|secret| secret.is_open()) {
                shown.doubt = self.pinned(&shown.message.by, &secret.from.identity)? == Some(false);
            }
        }
        let me = self.account()?.map_or(String::new(), |account| account.name);
        for pending in self.outbox_of(channel)? {
            let Pending { seq, action, at, failed } = pending;
            let mark = |shown: &mut Shown| (shown.sending, shown.failed, shown.pending) = (failed.is_none(), failed, Some(seq));
            match action {
                // It may be here already, with "done" still to come.
                Action::MessageSend { message: id, text, reply, thread, poll, files, nsfw, .. } if end == Some(thread) && !all.iter().any(|old| old.message.id == id) => {
                    let marks = Marks { poll: poll.map(|poll| *poll), nsfw, ..Marks::default() };
                    let mut new = shown(Message { hook: None, id, n: 0, changed: 0, at, by: me.clone(), text, reply, thread, marks, edited: false, deleted: false, files, embeds: Vec::new(), mentions: Default::default(), secret: None });
                    mark(&mut new);
                    all.push(new);
                }
                Action::MessageEdit { message: id, text, .. } => {
                    if let Some(old) = all.iter_mut().find(|old| old.message.id == id && !old.message.deleted) {
                        (old.message.text, old.message.edited) = (text, true);
                        mark(old);
                    }
                }
                Action::MessageDelete { message: id, .. } => {
                    if let Some(old) = all.iter_mut().find(|old| old.message.id == id) {
                        // One the server refused to delete is still there.
                        if failed.is_none() {
                            (old.message.text, old.message.deleted) = (String::new(), true);
                            old.message.files.clear();
                            old.message.embeds.clear();
                        }
                        mark(old);
                    }
                }
                Action::MessageReact { message, what, on, .. } if failed.is_none() => soon(&mut all, &me, &What::MessageReacted { id: message, what, on }),
                Action::MessagePin { message, pinned, .. } if failed.is_none() => soon(&mut all, &me, &What::MessagePinned { id: message, pinned }),
                Action::NsfwMark { about: Reported::Message { message, .. }, nsfw } if failed.is_none() => {
                    let Some(old) = all.iter().find(|old| old.message.id == message).map(|old| &old.message) else { continue };
                    let was = Nsfw::of(old.marks.nsfw, old.marks.nsfw_forced, old.marks.nsfw_own);
                    let (nsfw, forced, own) = was.after(nsfw, old.by == me).fields();
                    soon(&mut all, &me, &What::MessageNsfw { id: message, nsfw, forced, own });
                }
                Action::PollVote { message, options, .. } if failed.is_none() => soon(&mut all, &me, &What::PollVoted { id: message, options }),
                Action::PollEnd { message, .. } if failed.is_none() => soon(&mut all, &me, &What::PollEnded { id: message }),
                Action::MessageUnembed { message: id, url, .. } if failed.is_none() => {
                    if let Some(old) = all.iter_mut().find(|old| old.message.id == id) {
                        old.message.embeds.retain(|embed| embed.url != url);
                    }
                }
                _ => {}
            }
        }
        Ok(all)
    }

    /// Keeps something the person did until the server confirms it. It is on the disk when this returns.
    pub fn queue(&mut self, action: &Action, at: i64) -> Result<i64> {
        let (space, channel, message) = about(action);
        self.db.pragma_update(None, "synchronous", "full")?;
        let done = self.write(|change| {
            if let Action::Read { n, .. } = action {
                // Only the furthest matters. The badge clears now, and the server's own count follows.
                change.0.execute("delete from outbox where channel = ?1 and message is null", [channel.map(|id| id.0)])?;
                change.0.execute("update channels set read = max(read, ?2), unread = case when ?2 >= last then 0 else unread end, mentions = case when ?2 >= last then 0 else mentions end where id = ?1", params![channel.map(|id| id.0), n])?;
            }
            // These show at once, as they will be once the server has them.
            match *action {
                Action::NotifyLevel { space, channel, level } => change.set_level(space, channel, level)?,
                Action::SecuritySeen { n } => change.security_seen(n)?,
                // Hiding someone takes their name, which the server gives. Showing them again needs nothing.
                Action::PersonBlock { account, blocked: false } => change.set_blocked(&Account { id: account, name: String::new() }, false)?,
                Action::NsfwMine { id, nsfw } => change.set_nsfw_mine(id, nsfw)?,
                Action::MessageSave { message, saved, .. } => change.set_saved(message, saved)?,
                Action::EventAnswer { event, coming, .. } => change.attend(event, coming)?,
                Action::ReminderSet(reminder) => change.set_reminder(&reminder)?,
                Action::ReminderDrop { message } => change.drop_reminder(message)?,
                Action::PostsSeen { space, n } => change.set_posts_at(space, PostsAt { seen: n, ..PostsAt::default() })?,
                Action::NewsSeen { space, at } => change.set_posts_at(space, PostsAt { news: at, ..PostsAt::default() })?,
                Action::SpacesOrder { ref spaces } => change.set_space_order(spaces)?,
                Action::DmAway { space, n } => change.set_away(space, n)?,
                Action::PreviewsSet(previews) => change.set_previews(previews)?,
                _ => {}
            }
            change.0.execute(
                "insert into outbox (space, channel, message, action, at) values (?1, ?2, ?3, ?4, ?5)",
                params![space.0, channel.map(|id| id.0), message.map(|id| id.0), encode(action), at],
            )?;
            Ok(change.0.last_insert_rowid())
        });
        self.db.pragma_update(None, "synchronous", "normal")?;
        done
    }

    /// Everything unsent, oldest first.
    pub fn outbox(&self) -> Result<Vec<Pending>> {
        let mut found = self.db.prepare_cached("select seq, action, at, failed from outbox order by seq")?;
        found.query_map([], pending)?.filter_map(Result::transpose).collect()
    }

    fn outbox_of(&self, channel: Id) -> Result<Vec<Pending>> {
        let mut found = self.db.prepare_cached("select seq, action, at, failed from outbox where channel = ?1 order by seq")?;
        found.query_map([channel.0], pending)?.filter_map(Result::transpose).collect()
    }

    /// Takes something out of the queue: the server has it, or the person doesn't want it any more.
    pub fn unqueue(&mut self, seq: i64) -> Result<()> {
        self.db.execute("delete from outbox where seq = ?1", [seq]).map(|_| ())
    }

    /// Marks something as refused, or to be tried again.
    pub fn fail(&mut self, seq: i64, why: Option<Code>) -> Result<()> {
        let why = why.map(|code| encode(&code));
        self.db.execute("update outbox set failed = ?2 where seq = ?1", params![seq, why]).map(|_| ())
    }
}

/// Shows a message as it will be once the server has something. What it is now stays what the server said.
fn soon(all: &mut [Shown], me: &str, change: &What) {
    for Shown { message, .. } in all {
        let (changed, at) = (message.changed, message.at);
        message.follow(changed + 1, at, me, change);
        message.changed = changed;
    }
}

/// The Space, channel and message something is about.
pub fn about(action: &Action) -> (Id, Option<Id>, Option<Id>) {
    match *action {
        Action::MessageSend { space, channel, message, .. } | Action::MessageEdit { space, channel, message, .. } | Action::MessageDelete { space, channel, message }
        | Action::MessageReact { space, channel, message, .. } | Action::MessagePin { space, channel, message, .. } | Action::PollVote { space, channel, message, .. } | Action::PollEnd { space, channel, message }
        | Action::MessageUnembed { space, channel, message, .. } | Action::NsfwMark { about: Reported::Message { space, channel, message }, .. } => (space, Some(channel), Some(message)),
        Action::Read { space, channel, .. } => (space, Some(channel), None),
        // It is about the account, and waits for nothing else.
        Action::SecuritySeen { .. } | Action::KeysCreate { .. } | Action::KeysDevice { .. } | Action::KeysAsk { .. } | Action::KeysGive { .. } | Action::KeysGot { .. } | Action::OldKeep { .. } | Action::OldDrop {}
        | Action::ProfileChange { .. } | Action::PostPin { .. } | Action::ActivitySeen { .. } | Action::StatusSet { .. } | Action::HearingSet { .. } | Action::FeedPicture { .. } | Action::PostMute { .. } | Action::SpacesOrder { .. } | Action::PreviewsSet(_) | Action::BadgesWear { .. } => (Id(Uuid::nil()), None, None),
        // What is done to one post, or about one person, goes in order and holds up nothing else.
        Action::PostCreate { post, .. } | Action::CommentRepost { post, .. } | Action::PostEdit { post, .. } | Action::PostWarning { post, .. } | Action::PostAudience { post, .. } | Action::PostDelete { post } | Action::PostUnembed { post, .. } | Action::PostLike { post, .. } | Action::PostView { post }
        | Action::CommentCreate { post, .. } | Action::CommentEdit { post, .. } | Action::CommentDelete { post, .. } | Action::CommentLike { post, .. }
        | Action::PostHide { post, .. } | Action::NsfwMark { about: Reported::Post { post } | Reported::Comment { post, .. }, .. } => (post, None, None),
        Action::NsfwMine { id, .. } | Action::MessageSave { message: id, .. } | Action::ReminderSet(Reminder { message: id, .. }) | Action::ReminderDrop { message: id } => (id, None, None),
        // Nothing else can be marked.
        Action::NsfwMark { .. } => (Id(Uuid::nil()), None, None),
        Action::EmoteShare { emote, .. } | Action::EmoteUnshare { emote } => (emote, None, None),
        Action::BugReport { report, .. } | Action::ReportCreate { report, .. } | Action::ReportClose { report, .. } => (report, None, None),
        Action::FollowPerson { account, .. } | Action::PersonBlock { account, .. } | Action::GuestbookSign { account, .. } | Action::CommissionAgree { account, .. } | Action::CommissionWait { account, .. } | Action::GuestbookRemove { account, .. } => (account, None, None),
        Action::InviteDrop { invite } => (invite, None, None),
        Action::StoryCreate { story, .. } | Action::StoryDelete { story } | Action::StorySeen { story } => (story, None, None),
        Action::StreamEnd { stream } | Action::StreamDelete { stream } | Action::StreamSay { stream, .. } | Action::StreamUnsay { stream, .. } | Action::StreamMute { stream, .. } => (stream, None, None),
        // How someone streams is about their account too.
        Action::StreamSet { .. } | Action::StreamKey { .. } | Action::StreamReady {} | Action::StreamUnmute { .. } => (Id(Uuid::nil()), None, None),
        // Not under its channel: a later read of that channel would take its place.
        Action::NotifyLevel { space, .. } => (space, None, None),
        Action::SpaceCreate { space, .. } | Action::SpaceChange { space, .. } | Action::SpaceOpen { space, .. } | Action::SpaceGive { space, .. } | Action::SpaceDelete { space } | Action::SpaceJoin { space, .. } | Action::SpaceLeave { space }
        | Action::ChannelCreate { space, .. } | Action::ChannelChange { space, .. } | Action::ChannelMove { space, .. } | Action::ChannelRole { space, .. } | Action::ChannelDelete { space, .. }
        | Action::RoleCreate { space, .. } | Action::RoleChange { space, .. } | Action::RoleOrder { space, .. } | Action::RoleDelete { space, .. }
        | Action::WebhookCreate { space, .. } | Action::WebhookChange { space, .. } | Action::WebhookDelete { space, .. }
        | Action::EventCreate { space, .. } | Action::EventChange { space, .. } | Action::EventDelete { space, .. } | Action::EventAnswer { space, .. }
        | Action::SpaceWords { space, .. } | Action::MemberNick { space, .. } | Action::MemberRole { space, .. } | Action::MemberTimeout { space, .. } | Action::MemberKick { space, .. } | Action::MemberBan { space, .. } | Action::MemberUnban { space, .. }
        | Action::MemberInvite { space, .. } | Action::InviteCreate { space, .. } | Action::InviteDelete { space, .. } | Action::EmoteAdd { space, .. } | Action::EmoteRename { space, .. } | Action::EmoteDelete { space, .. }
        | Action::VoiceMute { space, .. } | Action::VoiceMove { space, .. } | Action::VoiceState { space, .. } | Action::DmStart { space, .. } | Action::DmAdd { space, .. } | Action::DmAway { space, .. }
        | Action::NewsWrite { space, .. } | Action::NewsSeen { space, .. }
        | Action::FollowSpace { space, .. } | Action::PostsSeen { space, .. } => (space, None, None),
    }
}

/// Where a name is for: a Space, or everywhere.
fn place(space: Option<Id>) -> Uuid {
    space.map_or(Uuid::nil(), |space| space.0)
}

fn event(row: &Row) -> Result<CalendarEvent> {
    let mine: Option<Vec<u8>> = row.get(1)?;
    Ok(CalendarEvent { mine: mine.and_then(|mine| decode(&mine).ok()), ..read(row, 0)? })
}

/// Something kept as the server sent it.
fn read<T: serde::de::DeserializeOwned>(row: &Row, column: usize) -> Result<T> {
    decode(&row.get::<_, Vec<u8>>(column)?).map_err(|error| rusqlite::Error::FromSqlConversionFailure(column, rusqlite::types::Type::Blob, error.into()))
}

/// A list that may be nothing.
fn list<T: serde::de::DeserializeOwned>(row: &Row, column: &str) -> Result<Vec<T>> {
    let bytes: Option<Vec<u8>> = row.get(column)?;
    Ok(bytes.and_then(|bytes| decode(&bytes).ok()).unwrap_or_default())
}

fn roles(db: &Connection, space: Id) -> Result<Vec<Role>> {
    let mut found = db.prepare_cached("select data from roles where space = ?1")?;
    let mut roles: Vec<Role> = found.query_map([space.0], |row| read(row, 0))?.collect::<Result<_>>()?;
    roles.sort_by_key(|role| (role.position, role.id));
    Ok(roles)
}

/// `None` for something an older or newer version left that this one can't read.
fn pending(row: &Row) -> Result<Option<Pending>> {
    let (seq, at) = (row.get(0)?, row.get(2)?);
    let failed: Option<Vec<u8>> = row.get(3)?;
    let failed = failed.map(|code| decode(&code).unwrap_or(Code::Unknown));
    Ok(decode(&row.get::<_, Vec<u8>>(1)?).ok().map(|action| Pending { seq, action, at, failed }))
}

fn message(row: &Row) -> Result<Message> {
    Ok(Message {
        id: Id(row.get("id")?),
        n: row.get("n")?,
        changed: row.get("changed")?,
        at: row.get("at")?,
        by: row.get("author")?,
        text: row.get("text")?,
        reply: row.get::<_, Option<Uuid>>("reply")?.map(Id),
        thread: row.get::<_, Option<Uuid>>("thread")?.map(Id),
        marks: row.get::<_, Option<Vec<u8>>>("marks")?.and_then(|bytes| decode(&bytes).ok()).unwrap_or_default(),
        edited: row.get("edited")?,
        deleted: row.get("deleted")?,
        files: list(row, "files")?,
        embeds: list(row, "embeds")?,
        mentions: row.get::<_, Option<Vec<u8>>>("mentions")?.and_then(|bytes| decode(&bytes).ok()).unwrap_or_default(),
        secret: row.get::<_, Option<Vec<u8>>>("secret")?.and_then(|bytes| decode(&bytes).ok()),
        hook: row.get::<_, Option<Vec<u8>>>("hook")?.and_then(|bytes| decode(&bytes).ok()),
    })
}

fn position(db: &Connection, log: LogId) -> Result<Option<Position>> {
    let mut found = db.prepare_cached("select epoch, n from logs where id = ?1")?;
    found.query_row([log.to_string()], |row| Ok(Position { epoch: row.get(0)?, n: row.get(1)? })).optional()
}

fn held(db: &Connection, channel: Id) -> Result<Option<Held>> {
    let mut found = db.prepare_cached("select have, low, start from channels where id = ?1")?;
    found.query_row([channel.0], |row| Ok(Held { have: row.get(0)?, low: row.get(1)?, start: row.get(2)? })).optional()
}

/// One transaction's worth of changes.
/// Whether it changes the account, a Space, its roles or this person's place in it goes with it.
pub struct Change<'a>(Transaction<'a>, Cell<bool>);

impl Change<'_> {
    pub fn position(&self, log: LogId) -> Result<Option<Position>> {
        position(&self.0, log)
    }

    pub fn move_to(&self, log: LogId, at: Position) -> Result<()> {
        let mut set = self.0.prepare_cached("insert into logs (id, epoch, n) values (?1, ?2, ?3) on conflict do update set epoch = ?2, n = ?3")?;
        set.execute(params![log.to_string(), at.epoch, at.n]).map(|_| ())
    }

    pub fn forget_log(&self, log: LogId) -> Result<()> {
        self.0.execute("delete from logs where id = ?1", [log.to_string()])?;
        self.0.execute("delete from unknown_events where log = ?1", [log.to_string()]).map(|_| ())
    }

    pub fn keep_unknown(&self, log: LogId, event: &Event) -> Result<()> {
        self.0.execute("insert or replace into unknown_events (log, n, event) values (?1, ?2, ?3)", params![log.to_string(), event.n, encode(event)]).map(|_| ())
    }

    fn erase(&self) -> Result<()> {
        self.1.set(true);
        for table in ["logs", "spaces", "roles", "channels", "messages", "emotes", "unknown_events", "outbox", "notes", "levels", "security", "calls", "kept", "pins", "posts_at", "blocked", "nsfw_mine", "saved", "calendar", "reminders", "space_order", "versions", "names"] {
            self.0.execute(&format!("delete from {table}"), [])?;
        }
        Ok(())
    }

    /// Whose store this is. If it was someone else's, nothing of theirs is left.
    pub fn set_account(&self, account: &Account) -> Result<()> {
        self.1.set(true);
        let before: Option<Uuid> = self.0.query_row("select id from account", [], |row| row.get(0)).optional()?;
        if before.is_some_and(|before| before != account.id.0) {
            self.erase()?;
        }
        self.0.execute("insert into account (only_row, id, name) values (1, ?1, ?2) on conflict do update set session = case when id = ?1 then session end, id = ?1, name = ?2", params![account.id.0, account.name]).map(|_| ())
    }

    /// Stores what [`crate::keys::Keys::changes`] gave.
    pub fn keep(&self, changes: &[(Vec<u8>, Option<Vec<u8>>)]) -> Result<()> {
        for (name, data) in changes {
            match data {
                Some(data) => self.0.prepare_cached("insert into kept (name, data) values (?1, ?2) on conflict do update set data = ?2")?.execute(params![name, data])?,
                None => self.0.prepare_cached("delete from kept where name = ?1")?.execute([name])?,
            };
        }
        Ok(())
    }

    /// All that is held of keys, to put something else in its place.
    pub fn keep_nothing(&self) -> Result<()> {
        self.0.execute("delete from kept", []).map(|_| ())
    }

    /// Takes note of who someone is, as the server says. A second identity is something to tell of.
    pub fn pin(&self, account: &Account, identity: &[u8]) -> Result<()> {
        self.0.execute(
            "insert into pins (account, identity, name, seen) values (?1, ?2, ?3, not exists (select 1 from pins where account = ?1)) on conflict do update set name = ?3",
            params![account.id.0, identity, account.name],
        ).map(|_| ())
    }

    pub fn set_level(&self, space: Id, channel: Option<Id>, level: Option<Level>) -> Result<()> {
        let target = channel.unwrap_or(space);
        match level {
            Some(level) => self.0.execute("insert into levels (target, space, level) values (?1, ?2, ?3) on conflict do update set level = ?3", params![target.0, space.0, level.name()]).map(|_| ()),
            None => self.0.execute("delete from levels where target = ?1", [target.0]).map(|_| ()),
        }
    }

    /// All of them, in place of what was there.
    pub fn set_levels(&self, levels: &[LevelSet]) -> Result<()> {
        self.0.execute("delete from levels", [])?;
        levels.iter().try_for_each(|set| self.set_level(set.space, set.channel, Some(set.level)))
    }

    pub fn add_security(&self, note: &SecurityNote) -> Result<()> {
        self.0.execute("insert or replace into security (n, data) values (?1, ?2)", params![note.n, encode(note)]).map(|_| ())
    }

    pub fn set_security(&self, notes: &[SecurityNote]) -> Result<()> {
        self.0.execute("delete from security", [])?;
        notes.iter().try_for_each(|note| self.add_security(note))
    }

    pub fn security_seen(&self, n: i64) -> Result<()> {
        self.0.execute("delete from security where n <= ?1", [n]).map(|_| ())
    }

    pub fn space_ids(&self) -> Result<Vec<Id>> {
        let mut found = self.0.prepare_cached("select id from spaces")?;
        found.query_map([], |row| row.get(0).map(Id))?.collect()
    }

    pub fn channel_ids(&self, space: Id) -> Result<Vec<Id>> {
        let mut found = self.0.prepare_cached("select id from channels where space = ?1")?;
        found.query_map([space.0], |row| row.get(0).map(Id))?.collect()
    }

    /// Which Spaces the person is in: forgets the others, and remembers which are still to come.
    pub fn set_spaces(&self, spaces: &[Id]) -> Result<()> {
        let here = self.space_ids()?;
        for space in here.iter().filter(|space| !spaces.contains(space)) {
            self.forget_space(*space)?;
        }
        self.0.execute("delete from coming", [])?;
        for space in spaces.iter().filter(|space| !here.contains(space)) {
            self.0.execute("insert into coming (space) values (?1)", [space.0])?;
        }
        Ok(())
    }

    /// Notes that this person is in a Space that the server is still to tell about, or that they are out again.
    pub fn set_coming(&self, space: Id, coming: bool) -> Result<()> {
        let sql = if coming { "insert into coming (space) select ?1 where not exists (select 1 from spaces where id = ?1) on conflict do nothing" } else { "delete from coming where space = ?1" };
        self.0.execute(sql, [space.0]).map(|_| ())
    }

    pub fn set_space(&self, space: &Space) -> Result<()> {
        self.1.set(true);
        self.0.execute("delete from coming where space = ?1", [space.id.0])?;
        self.0.execute("insert into spaces (id, data) values (?1, ?2) on conflict do update set data = ?2", params![space.id.0, encode(space)]).map(|_| ())
    }

    /// Stores this person's own membership. False if `member` is someone else.
    pub fn set_me(&self, space: Id, member: &Member) -> Result<bool> {
        let mine = self.account()?.is_some_and(|account| account.id == member.account);
        if mine {
            self.1.set(true);
            self.0.execute("update spaces set me = ?2 where id = ?1", params![space.0, encode(member)])?;
        }
        Ok(mine)
    }

    pub fn roles(&self, space: Id) -> Result<Vec<Role>> {
        roles(&self.0, space)
    }

    pub fn set_role(&self, space: Id, role: &Role) -> Result<()> {
        self.1.set(true);
        self.0.execute("insert into roles (id, space, data) values (?1, ?2, ?3) on conflict do update set data = ?3", params![role.id.0, space.0, encode(role)]).map(|_| ())
    }

    /// Nobody holds it any more, and channels say nothing about it.
    pub fn forget_role(&self, space: Id, role: Id) -> Result<()> {
        self.1.set(true);
        self.0.execute("delete from roles where id = ?1", [role.0])?;
        let me: Option<Member> = self.0.query_row("select me from spaces where id = ?1 and me is not null", [space.0], |row| read(row, 0)).optional()?;
        if let Some(mut me) = me {
            me.roles.retain(|held| *held != role);
            self.set_me(space, &me)?;
        }
        let channels: Vec<Channel> = self.0.prepare_cached("select data from channels where space = ?1")?.query_map([space.0], |row| read(row, 0))?.collect::<Result<_>>()?;
        for mut channel in channels {
            let before = channel.rules.len();
            channel.rules.retain(|rule| rule.role != role);
            if channel.rules.len() < before {
                self.set_channel(space, &channel)?;
            }
        }
        Ok(())
    }

    pub fn forget_space(&self, space: Id) -> Result<()> {
        self.1.set(true);
        self.forget_log(LogId::Space(space))?;
        for channel in self.channel_ids(space)? {
            self.forget_channel(channel)?;
        }
        self.0.execute("delete from outbox where space = ?1", [space.0])?;
        self.0.execute("delete from coming where space = ?1", [space.0])?;
        self.0.execute("delete from roles where space = ?1", [space.0])?;
        self.0.execute("delete from emotes where space = ?1", [space.0])?;
        self.0.execute("delete from levels where space = ?1", [space.0])?;
        self.0.execute("delete from calls where space = ?1", [space.0])?;
        self.0.execute("delete from posts_at where space = ?1", [space.0])?;
        self.0.execute("delete from calendar where space = ?1", [space.0])?;
        self.0.execute("delete from names where space = ?1", [space.0])?;
        self.0.execute("delete from spaces where id = ?1", [space.0]).map(|_| ())
    }

    /// Notes how far a Space's posts are. Neither number goes back.
    pub fn set_posts_at(&self, space: Id, PostsAt { last, seen, news }: PostsAt) -> Result<()> {
        self.0.execute("insert into posts_at (space, last, seen, news) values (?1, ?2, ?3, ?4) on conflict do update set last = max(last, ?2), seen = max(seen, ?3), news = max(news, ?4)", params![space.0, last, seen, news]).map(|_| ())
    }

    /// The same as the server has it, in place of what was there.
    pub fn start_posts_at(&self, space: Id, at: PostsAt) -> Result<()> {
        self.0.execute("delete from posts_at where space = ?1", [space.0])?;
        self.set_posts_at(space, at)
    }

    pub fn set_emote(&self, space: Id, emote: &Emote) -> Result<()> {
        self.0.execute("insert into emotes (id, space, data) values (?1, ?2, ?3) on conflict do update set data = ?3", params![emote.id.0, space.0, encode(emote)]).map(|_| ())
    }

    pub fn forget_emote(&self, emote: Id) -> Result<()> {
        self.0.execute("delete from emotes where id = ?1", [emote.0]).map(|_| ())
    }

    /// All of a Space's emotes, in place of what was there.
    pub fn set_emotes(&self, space: Id, emotes: &[Emote]) -> Result<()> {
        self.0.execute("delete from emotes where space = ?1", [space.0])?;
        emotes.iter().try_for_each(|emote| self.set_emote(space, emote))
    }

    /// One in the calendar, and what this person says of it if that is said with it.
    pub fn set_event(&self, space: Id, event: &CalendarEvent) -> Result<()> {
        let plain = CalendarEvent { mine: None, ..event.clone() };
        self.0.execute("insert into calendar (id, space, data) values (?1, ?2, ?3) on conflict do update set data = ?3", params![event.id.0, space.0, encode(&plain)])?;
        if event.mine.is_some() { self.attend(event.id, event.mine) } else { Ok(()) }
    }

    pub fn attend(&self, event: Id, coming: Option<Coming>) -> Result<()> {
        self.0.execute("update calendar set mine = ?2 where id = ?1", params![event.0, coming.map(|coming| encode(&coming))]).map(|_| ())
    }

    /// How many come now.
    pub fn count_event(&self, id: Id, going: i64, interested: i64) -> Result<()> {
        let there: Option<CalendarEvent> = self.0.query_row("select data, mine from calendar where id = ?1", [id.0], event).optional()?;
        let Some(there) = there else { return Ok(()) };
        self.0.execute("update calendar set data = ?2 where id = ?1", params![id.0, encode(&CalendarEvent { going, interested, mine: None, ..there })]).map(|_| ())
    }

    pub fn forget_event(&self, event: Id) -> Result<()> {
        self.0.execute("delete from calendar where id = ?1", [event.0]).map(|_| ())
    }

    /// All of a Space's calendar, in place of what was there.
    pub fn set_events(&self, space: Id, events: &[CalendarEvent]) -> Result<()> {
        self.0.execute("delete from calendar where space = ?1", [space.0])?;
        events.iter().try_for_each(|event| self.set_event(space, event))
    }

    pub fn set_reminder(&self, one: &Reminder) -> Result<()> {
        self.0.execute("insert into reminders (message, data) values (?1, ?2) on conflict do update set data = ?2", params![one.message.0, encode(one)]).map(|_| ())
    }

    pub fn drop_reminder(&self, message: Id) -> Result<()> {
        self.0.execute("delete from reminders where message = ?1", [message.0]).map(|_| ())
    }

    /// Takes a DM off the list until something newer than `n` is in it. It is kept as a note.
    pub fn set_away(&self, space: Id, n: i64) -> Result<()> {
        self.0.execute("insert into notes (name, text) values ('away ' || ?1, ?2) on conflict do update set text = ?2", params![space.to_string(), n.to_string()]).map(|_| ())
    }

    pub fn set_all_away(&self, all: &BTreeMap<Id, i64>) -> Result<()> {
        self.0.execute("delete from notes where name like 'away %'", [])?;
        all.iter().try_for_each(|(space, n)| self.set_away(*space, *n))
    }

    /// See [`Store::previews`].
    pub fn set_previews(&self, previews: Previews) -> Result<()> {
        let show = match previews.show { LinksAs::All => "all", LinksAs::Cards => "cards", LinksAs::Links => "links" };
        let text = if previews.dms { format!("{show} dms") } else { show.to_owned() };
        self.0.execute("insert into notes (name, text) values ('previews', ?1) on conflict do update set text = ?1", [text]).map(|_| ())
    }

    pub fn set_space_order(&self, spaces: &[Id]) -> Result<()> {
        self.0.execute("delete from space_order", [])?;
        spaces.iter().enumerate().try_for_each(|(place, space)| self.0.execute("insert or ignore into space_order (space, place) values (?1, ?2)", params![space.0, place as i64]).map(|_| ()))
    }

    pub fn set_all_reminders(&self, all: &[Reminder]) -> Result<()> {
        self.0.execute("delete from reminders", [])?;
        all.iter().try_for_each(|one| self.set_reminder(one))
    }

    pub fn set_in_call(&self, space: Id, person: &InCall) -> Result<()> {
        self.0.execute(
            "insert into calls (space, account, channel, data) values (?1, ?2, ?3, ?4) on conflict do update set channel = ?3, data = ?4",
            params![space.0, person.account.0, person.channel.0, encode(person)],
        ).map(|_| ())
    }

    pub fn forget_in_call(&self, channel: Id, account: Id) -> Result<()> {
        self.0.execute("delete from calls where channel = ?1 and account = ?2", [channel.0, account.0]).map(|_| ())
    }

    /// Everyone in a Space's voice channels, in place of who was there.
    pub fn set_calls(&self, space: Id, calls: &[InCall]) -> Result<()> {
        self.0.execute("delete from calls where space = ?1", [space.0])?;
        calls.iter().try_for_each(|person| self.set_in_call(space, person))
    }

    pub fn set_channel(&self, space: Id, channel: &Channel) -> Result<()> {
        let mut set = self.0.prepare_cached("insert into channels (id, space, data) values (?1, ?2, ?3) on conflict do update set data = ?3")?;
        set.execute(params![channel.id.0, space.0, encode(channel)]).map(|_| ())
    }

    /// What wasn't sent there goes too: the server wouldn't take it.
    pub fn forget_channel(&self, channel: Id) -> Result<()> {
        self.0.execute("delete from outbox where channel = ?1", [channel.0])?;
        self.0.execute("delete from versions where channel = ?1", [channel.0])?;
        self.0.execute("delete from messages where channel = ?1", [channel.0])?;
        self.0.execute("delete from levels where target = ?1", [channel.0])?;
        self.0.execute("delete from calls where channel = ?1", [channel.0])?;
        self.0.execute("delete from channels where id = ?1", [channel.0]).map(|_| ())
    }

    pub fn set_counts(&self, channel: Id, counts: Counts) -> Result<()> {
        let mut set = self.0.prepare_cached("update channels set unread = ?2, read = ?3, last = ?4, mentions = ?5 where id = ?1")?;
        set.execute(params![channel.0, counts.unread, counts.read, counts.last, counts.mentions]).map(|_| ())
    }

    pub fn held(&self, channel: Id) -> Result<Option<Held>> {
        held(&self.0, channel)
    }

    pub fn hold(&self, channel: Id, held: Held) -> Result<()> {
        let mut set = self.0.prepare_cached("update channels set have = ?2, low = ?3, start = ?4 where id = ?1")?;
        set.execute(params![channel.0, held.have, held.low, held.start]).map(|_| ())
    }

    /// Drops a channel's messages, to be fetched again.
    pub fn empty_channel(&self, channel: Id) -> Result<()> {
        self.0.execute("delete from messages where channel = ?1", [channel.0])?;
        self.hold(channel, Held { have: 0, low: 0, start: false })
    }

    /// Stores a message as it is now, unless what is there is newer.
    pub fn set_message(&self, channel: Id, message: &Message) -> Result<()> {
        let mut set = self.0.prepare_cached(
            "insert into messages (id, channel, n, changed, at, author, text, reply, edited, deleted, files, embeds, mentions, secret, thread, marks, hook) values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?16, ?17, ?18)
             on conflict do update set n = ?3, changed = ?4, at = ?5, author = ?6, text = ?7, reply = ?8, edited = ?9, deleted = ?10, files = ?11, embeds = ?12, mentions = ?13, secret = ?14, thread = ?16, marks = ?17, hook = ?18 where changed < ?4 or (changed = ?4 and not ?15)",
        )?;
        let Message { id, n, changed, at, by, text, reply, edited, deleted, files, embeds, mentions, secret, thread, marks, hook } = message;
        if *deleted {
            self.0.prepare_cached("delete from versions where message = ?1")?.execute([id.0])?;
        } else if secret.as_ref().is_some_and(|secret| secret.is_open()) && *edited {
            self.0.prepare_cached(
                "insert into versions (message, number, channel, at, text) select id, (select count(*) from versions where message = ?1), channel, case when edited then 0 else at end, text from messages where id = ?1 and changed < ?2 and text not in ('', ?3)",
            )?.execute(params![id.0, changed, text])?;
        }
        let hook = hook.as_ref().map(|hook| encode::<Hook>(hook));
        let marks = (!marks.is_empty()).then(|| encode(marks));
        let mentions = (!mentions.is_empty()).then(|| encode(mentions));
        // One that can't be opened doesn't take the place of the same one opened.
        let closed = secret.as_ref().is_some_and(|secret| !secret.is_open());
        let secret = secret.as_ref().map(|secret| encode::<Secret>(secret));
        let files = (!files.is_empty()).then(|| encode(files));
        let embeds = (!embeds.is_empty()).then(|| encode(embeds));
        set.execute(params![id.0, channel.0, n, changed, at, by, text, reply.map(|id| id.0), edited, deleted, files, embeds, mentions, secret, closed, thread.map(|id| id.0), marks, hook]).map(|_| ())
    }

    /// Stores our own message when the server took it, before its event says the same. That event, or a later
    /// change to it, may have come first and knows better.
    pub fn set_message_if_new(&self, channel: Id, message: &Message) -> Result<()> {
        let there: bool = self.0.query_row("select exists (select 1 from messages where id = ?1)", [message.id.0], |row| row.get(0))?;
        if there { Ok(()) } else { self.set_message(channel, message) }
    }

    /// Makes the messages an event touches what they are after it.
    pub fn follow(&self, event: &Event, change: &What) -> Result<()> {
        for id in change.touches() {
            let row: Option<(Uuid, Message)> = self.0.prepare_cached("select * from messages where id = ?1")?.query_row([id.0], |row| Ok((row.get("channel")?, message(row)?))).optional()?;
            if let Some((channel, mut there)) = row && event.channel == Some(Id(channel)) && there.follow(event.n, event.at, &event.by, change) {
                self.set_message(Id(channel), &there)?;
            }
        }
        Ok(())
    }

    pub fn set_blocked(&self, person: &Account, blocked: bool) -> Result<()> {
        if blocked {
            self.0.execute("insert into blocked (account, name) values (?1, ?2) on conflict do update set name = ?2", params![person.id.0, person.name]).map(|_| ())
        } else {
            self.0.execute("delete from blocked where account = ?1", [person.id.0]).map(|_| ())
        }
    }

    pub fn set_nsfw_mine(&self, id: Id, nsfw: bool) -> Result<()> {
        let query = if nsfw { "insert into nsfw_mine (id) values (?1) on conflict do nothing" } else { "delete from nsfw_mine where id = ?1" };
        self.0.execute(query, [id.0]).map(|_| ())
    }

    pub fn set_all_nsfw_mine(&self, all: &[Id]) -> Result<()> {
        self.0.execute("delete from nsfw_mine", [])?;
        all.iter().try_for_each(|id| self.set_nsfw_mine(*id, true))
    }

    pub fn set_saved(&self, id: Id, saved: bool) -> Result<()> {
        let query = if saved { "insert into saved (id) values (?1) on conflict do nothing" } else { "delete from saved where id = ?1" };
        self.0.execute(query, [id.0]).map(|_| ())
    }

    pub fn set_all_saved(&self, all: &[Id]) -> Result<()> {
        self.0.execute("delete from saved", [])?;
        all.iter().try_for_each(|id| self.set_saved(*id, true))
    }

    pub fn set_all_blocked(&self, people: &[Account]) -> Result<()> {
        self.0.execute("delete from blocked", [])?;
        people.iter().try_for_each(|person| self.set_blocked(person, true))
    }

    pub fn unqueue(&self, seq: i64) -> Result<()> {
        self.0.execute("delete from outbox where seq = ?1", [seq]).map(|_| ())
    }

    pub fn account(&self) -> Result<Option<Account>> {
        self.0.query_row("select id, name from account", [], |row| Ok(Account { id: Id(row.get(0)?), name: row.get(1)? })).optional()
    }
}
