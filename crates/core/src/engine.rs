//! Keeps the store in step with the server. It is given frames and gives frames back, and never touches a
//! network or a clock itself, so everything it does can be tested.
use std::{collections::{BTreeMap, BTreeSet, HashMap}, sync::Arc};

use purrlor_protocol::{names::{Called, Displays}, STORY_LIFE, Account, AccountKeys, Action, Addresses, Answer, Asking, ByteBuf, Change as What, Code, Counts, Device, Event, Feed, File, FromApp, FromServer, Id, Line, LogId, Marks, Embed, Poll, LOW_PACKAGES, MAX_EMBEDS, carried, Member, Message, MyKeys, Notice, PersonKeys, Position, PostsAt, PROTOCOL, Query, Secret, SecurityNote, Snapshot, Starts, StreamPage};
type Stored<T> = rusqlite::Result<T>;

#[path = "privacy.rs"]
mod privacy;
pub use privacy::Recovery;

use crate::{around::Around, keys::{Keys, Known, PACKAGES, SOME, Way, known}, room::Room, secret::{self, Inside, Stands, Whole}, store::{Change, Held, Pending, Store, about}};

/// How long to leave something the server couldn't do, in milliseconds.
const AGAIN: i64 = 5000;
/// How often a DM's message is encrypted anew because the server knows other devices, or other people.
const TRIES: u32 = 6;

/// What to do with the connection after a frame.
#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    Go,
    /// Drop it and connect again, after so many milliseconds if the server said.
    Again(Option<u64>),
    /// Drop it. Trying again won't help until the person does something.
    Stop(Code),
}

/// Messages from the middle of a channel, for looking at one that was found. They are not stored: the store
/// holds one unbroken stretch up to the newest, and these are apart from it until scrolling on reaches it.
pub struct Past {
    pub space: Id,
    pub channel: Id,
    /// The one asked for.
    pub at: i64,
    /// Oldest first. Empty until the server answers.
    pub messages: Vec<Message>,
    pub start: bool,
    pub end: bool,
    /// A page is on its way.
    asked: bool,
}

/// A message's thread on the screen. What is stored of a channel may hold only some of it.
pub struct Thread {
    pub space: Id,
    pub channel: Id,
    pub root: Id,
    /// The message it is about, once it is here.
    pub about: Option<Message>,
    /// Oldest first.
    pub messages: Vec<Message>,
    /// There are some before these.
    pub more: bool,
    /// A page is on its way.
    pub asked: bool,
}

impl Thread {
    fn add(&mut self, new: &Message) {
        if new.thread == Some(self.root) && self.messages.iter().all(|message| message.id != new.id) {
            self.messages.push(new.clone());
        }
    }
}

/// The most that is held of it. Past that, the far side is dropped.
const PAST_MOST: usize = 150;

#[derive(Clone, Copy)]
enum Page {
    Around,
    Older,
    Newer,
}

enum Asked {
    Past(Page),
    Thread { message: Id, before: Option<i64> },
    Open(Id),
    History { space: Id, channel: Id, before: i64 },
    Do(Pending),
    /// Something a screen wants to know, and the channel it is about if there is one.
    Get(Option<(Id, Id)>),
    /// Something that is done now or never.
    Now,
    People { space: Id, after: Option<Id> },
    /// What some people are called.
    Faces,
    /// How this account's keys stand.
    Keys,
    /// Something about them, done.
    KeysDo,
    /// More of this device's key packages, given.
    Packages,
    DmKeys { space: Id, claim: bool },
    /// What the links of something in the outbox show.
    Links(i64),
}

/// How long a message in a DM waits for what its links show.
const LOOK: i64 = 6000;

enum Looked {
    Until(i64),
    Done(Vec<Embed>),
}

/// How things stand with this person's keys, for the screens.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Privacy {
    /// The server has said on this connection. Before that there is no telling what is missing.
    pub known: bool,
    /// This device can read DMs.
    pub open: bool,
    /// There is a recovery key.
    pub backup: bool,
    /// They brought messages from the old server.
    pub old: bool,
    /// The account's other devices that want to be let in.
    pub asking: Vec<Asking>,
    /// This one wants to be, and shows this code.
    pub code: Option<String>,
}

/// A Space's members. Not stored: they are fetched when someone looks, and kept right after that.
#[derive(Default)]
struct People {
    all: BTreeMap<Id, Member>,
    /// The list on its way, which takes the place of the other once it is whole.
    coming: Option<BTreeMap<Id, Member>>,
    whole: bool,
    changed: u64,
}

pub struct Engine {
    pub store: Store,
    app: String,
    /// The server has greeted this connection.
    greeted: bool,
    /// The blocked word that something was refused for, by its number in the outbox. Only until the app is closed.
    refused: HashMap<i64, String>,
    /// Spaces this connection has heard about. Before that, our numbers may be from another epoch.
    heard: BTreeSet<Id>,
    /// This connection has said which Spaces there are.
    listed: bool,
    /// Channels on a screen: their Space, and the last request to open them.
    wanted: BTreeMap<Id, (Id, Option<u64>)>,
    /// Channels whose messages this connection is sending us.
    live: BTreeSet<Id>,
    asked: HashMap<u64, Asked>,
    next: u64,
    /// Unsent things to leave alone until a time.
    later: HashMap<i64, i64>,
    out: Vec<FromApp>,
    got: Vec<(u64, Result<Answer, Code>)>,
    people: HashMap<Id, People>,
    /// What people like to be called, as far as anyone said, and how often that has changed.
    displays: Displays,
    named: u64,
    /// Whose names this connection has asked for, and those it is to ask for.
    learned: BTreeSet<String>,
    unlearned: BTreeSet<String>,
    past: Option<Past>,
    /// How many messages are pinned in the channels that were opened, where the server said so.
    pub pins: BTreeMap<Id, i64>,
    thread: Option<Thread>,
    /// Which session this is, once the server has said.
    session: Option<Id>,
    /// How the app says it is being used, to say again on each connection.
    attention: Option<(bool, bool, bool, Option<Id>)>,
    notices: Vec<Notice>,
    /// Whether the server has calls, as it last said.
    voice: bool,
    /// And live streams.
    streams: bool,
    /// Whether it takes threads and polls in DMs.
    dm_threads: bool,
    /// Where a moderator wants this person to be: a Space and its voice channel.
    moved: Option<(Id, Id)>,
    /// People who look different now.
    faces: Vec<String>,
    /// What links of unsent messages in DMs show, by their place in the outbox.
    looked: BTreeMap<i64, Looked>,
    /// Who is there at this moment.
    pub around: Around,
    /// The feed on the screen, the newest number there, and how many posts came since.
    watching: Option<(Feed, i64, i64)>,
    /// The stream on the screen.
    room: Option<Room>,
    /// How much of what others did with this person's posts they haven't seen.
    unseen: i64,
    unseen_told: u64,
    keys: Keys,
    /// What the server last said of this account's keys on this connection.
    mine: Option<MyKeys>,
    /// The server has this device's own key.
    registered: bool,
    /// How many of its key packages the server has.
    packages: i64,
    /// What the server was asked too soon, and when to ask it again.
    paused: Vec<(i64, Asked)>,
    /// The store is in memory, and what is in it is only safe once someone has saved it.
    unsafe_store: bool,
    /// The account's first keys, until they are safe: once the server has them, no others will do.
    creating: Option<AccountKeys>,
    /// Who and which devices are in a DM, as this connection was told.
    known: HashMap<Id, Known>,
    /// How often something was refused because that had changed.
    tries: HashMap<i64, u32>,
}

/// Changes the store together with what is held of keys.
fn write<T>(store: &mut Store, keys: &mut Keys, work: impl FnOnce(&Change) -> Stored<T>) -> Stored<T> {
    let kept = keys.changes();
    let done = store.write(|change| {
        change.keep(&kept)?;
        work(change)
    });
    if done.is_err() {
        keys.unsaved();
    }
    done
}

fn load(store: &Store, second: bool) -> Keys {
    let account = store.account().ok().flatten().map(|account| account.id);
    Keys::load(account, store.kept().unwrap_or_default(), second)
}

impl Engine {
    /// `app` is what the person's list of devices calls this one.
    pub fn new(mut store: Store, app: &str) -> Self {
        Self {
            displays: Arc::new(store.displays().unwrap_or_default()),
            named: 0,
            learned: BTreeSet::new(),
            unlearned: BTreeSet::new(),
            keys: load(&store, false),
            mine: None,
            registered: false,
            packages: 0,
            paused: Vec::new(),
            unsafe_store: false,
            creating: None,
            known: HashMap::new(),
            tries: HashMap::new(),
            store,
            app: app.into(),
            greeted: false,
            heard: BTreeSet::new(),
            listed: false,
            wanted: BTreeMap::new(),
            live: BTreeSet::new(),
            asked: HashMap::new(),
            next: 0,
            later: HashMap::new(),
            out: Vec::new(),
            got: Vec::new(),
            people: HashMap::new(),
            past: None,
            pins: BTreeMap::new(),
            thread: None,
            refused: HashMap::new(),
            session: None,
            attention: None,
            notices: Vec::new(),
            voice: false,
            streams: false,
            dm_threads: false,
            moved: None,
            faces: Vec::new(),
            looked: BTreeMap::new(),
            around: Around::default(),
            watching: None,
            room: None,
            unseen: 0,
            unseen_told: 0,
        }
    }

    /// The first frame of a new connection. Whatever the last one was doing is forgotten, and done again.
    pub fn hello(&mut self, token: Option<String>) -> Stored<FromApp> {
        self.greeted = false;
        self.heard.clear();
        self.listed = false;
        self.live.clear();
        self.asked.clear();
        self.paused.clear();
        self.out.clear();
        self.learned.clear();
        self.unlearned.clear();
        self.known.clear();
        (self.mine, self.registered) = (None, false);
        if let Some(past) = &mut self.past {
            past.asked = false;
        }
        if let Some(thread) = &mut self.thread {
            thread.asked = false;
        }
        let logs = self.store.logs()?.into_iter().collect();
        Ok(FromApp::Hello { protocol: PROTOCOL, app: self.app.clone(), token, features: vec!["here".into()], logs })
    }

    /// Frames to send.
    pub fn outgoing(&mut self) -> Vec<FromApp> {
        while self.greeted && !self.unlearned.is_empty() {
            let names: Vec<String> = std::iter::from_fn(|| self.unlearned.pop_first()).take(100).collect();
            self.learned.extend(names.iter().cloned());
            let id = self.ask(Asked::Faces);
            self.out.push(FromApp::Get { id, query: Query::Faces { names } });
        }
        std::mem::take(&mut self.out)
    }

    /// Says how the app is being used: whether someone is at it, whether it can show notifications, and the
    /// channel on its screen. The server decides by this whom to notify, and where.
    pub fn attend(&mut self, active: bool, here: bool, notices: bool, channel: Option<Id>) {
        let now = Some((active, here, notices, channel));
        if self.attention != now {
            self.attention = now;
            self.say_attention();
        }
    }

    fn say_attention(&mut self) {
        if let Some((active, here, notices, channel)) = self.attention.filter(|_| self.greeted) {
            self.out.push(FromApp::Use { active, here, notices, channel });
        }
    }

    /// The app has shown the notice for this message, so it needn't be pushed too.
    pub fn shown(&mut self, message: Id) {
        if self.greeted {
            self.out.push(FromApp::Shown { message });
        }
    }

    /// Says which feed is on the screen, with everything up to a number, so that the server tells of newer posts.
    /// It is said again on each connection.
    pub fn watch(&mut self, feed: Option<Feed>, after: i64) {
        self.watching = feed.map(|feed| (feed, after, 0));
        if self.greeted {
            self.out.push(FromApp::Watch { feed, after });
        }
    }

    fn say_watching(&mut self) {
        if let Some((feed, after, _)) = self.watching {
            self.out.push(FromApp::Watch { feed: Some(feed), after });
        }
        if let Some(Room { stream, at, gone: false, .. }) = &self.room {
            self.out.push(FromApp::WatchStream { stream: Some(*stream), after: *at });
        }
    }

    /// Says which stream is on the screen, as [`Query::Stream`] gave it, so that the server tells how it goes on.
    /// It is said again on each connection.
    pub fn enter(&mut self, page: Option<&StreamPage>) {
        self.room = page.map(Room::new);
        if self.greeted {
            let after = self.room.as_ref().map_or(0, |room| room.at);
            self.out.push(FromApp::WatchStream { stream: self.room.as_ref().map(|room| room.stream), after });
        }
    }

    /// The stream on the screen as it is now.
    pub fn room(&self) -> Option<&Room> {
        self.room.as_ref()
    }

    /// Takes in what [`Query::StreamLines`] gave for the lines before a number.
    pub fn older_lines(&mut self, stream: Id, before: i64, lines: Vec<Line>, more: bool, files: &Addresses) {
        if let Some(room) = self.room.as_mut().filter(|room| room.stream == stream) {
            room.older(before, lines, more, files);
        }
    }

    /// Does something now or not at all, for what makes no sense later, such as a line in a stream's chat.
    /// `None` without a connection. Whether it was done comes from [`Engine::answers`], like an answer.
    pub fn act_now(&mut self, action: Action) -> Option<u64> {
        if !self.greeted {
            return None;
        }
        let id = self.ask(Asked::Now);
        self.out.push(FromApp::Do { id, action });
        Some(id)
    }

    /// Whether this connection has said how a Space is now, or without one, which Spaces there are. Until then
    /// something that isn't in the store may just not have come yet.
    pub fn heard(&self, space: Option<Id>) -> bool {
        space.map_or(self.listed, |space| self.heard.contains(&space))
    }

    /// How many new posts there are in the feed on the screen, up to 100.
    pub fn new_posts(&self) -> i64 {
        self.watching.map_or(0, |(_, _, count)| count)
    }

    /// How much others did with this person's posts and comments that they haven't seen, up to 100.
    pub fn unseen(&self) -> i64 {
        self.unseen
    }

    /// How often the server has said so. One seen as another comes, or the 101st, leaves the number as it was.
    pub fn unseen_told(&self) -> u64 {
        self.unseen_told
    }

    /// Whether the server has calls.
    pub fn voice(&self) -> bool {
        self.voice
    }

    /// Whether it has live streams.
    pub fn streams(&self) -> bool {
        self.streams
    }

    /// Whether the server takes threads and polls in DMs. Older ones don't.
    pub fn dm_threads(&self) -> bool {
        self.dm_threads
    }

    /// Where to go on with the call, if a moderator asked for that since last looked.
    pub fn moved(&mut self) -> Option<(Id, Id)> {
        self.moved.take()
    }

    /// Those of the people asked for with `faces` who changed how they look since last asked.
    pub fn faces(&mut self) -> Vec<String> {
        std::mem::take(&mut self.faces)
    }

    /// This person writes in a channel, or has stopped.
    pub fn write(&mut self, space: Id, channel: Id, on: bool, now: i64) {
        if self.greeted {
            self.out.extend(self.around.write(space, channel, on, now));
        }
    }

    /// Notices the server sent, for the app to show.
    pub fn notices(&mut self) -> Vec<Notice> {
        std::mem::take(&mut self.notices)
    }

    /// Does something: at once on this device, and on the server as soon as it can be.
    pub fn act(&mut self, action: Action, now: i64) -> Stored<i64> {
        let seq = self.store.queue(&action, now)?;
        if let Action::StatusSet { status } = action {
            self.around.me = Some(status);
        }
        self.flush(now)?;
        Ok(seq)
    }

    /// Which word something in the outbox was refused for, if it was for one.
    pub fn refused_word(&self, seq: i64) -> Option<&str> {
        self.refused.get(&seq).map(String::as_str)
    }

    /// Tries something that was refused again.
    pub fn retry(&mut self, seq: i64, now: i64) -> Stored<()> {
        self.store.fail(seq, None)?;
        self.flush(now)
    }

    /// Shows a channel: from now on its messages come as they are written.
    pub fn open(&mut self, space: Id, channel: Id) -> Stored<()> {
        if self.wanted.contains_key(&channel) {
            return Ok(());
        }
        self.wanted.insert(channel, (space, None));
        self.ask_open(space, channel)
    }

    pub fn close(&mut self, channel: Id) {
        self.live.remove(&channel);
        self.around.closed(channel);
        if self.wanted.remove(&channel).is_some() && self.greeted {
            self.out.push(FromApp::Close { channel });
        }
    }

    /// Fetches the page before what is held of a channel. False if there is nothing to fetch right now.
    pub fn older(&mut self, space: Id, channel: Id) -> Stored<bool> {
        let Some(Held { low, start: false, .. }) = self.store.held(channel)? else { return Ok(false) };
        let asked = self.asked.values().any(|asked| matches!(asked, Asked::History { channel: there, .. } if *there == channel));
        if asked || !self.live.contains(&channel) {
            return Ok(false);
        }
        let id = self.ask(Asked::History { space, channel, before: low });
        self.out.push(FromApp::History { id, space, channel, before: low, after: None, around: None });
        Ok(true)
    }

    /// Fetches the messages around one of a channel that is open, apart from what is stored. False without a
    /// connection.
    pub fn jump(&mut self, space: Id, channel: Id, n: i64) -> bool {
        if !self.greeted {
            return false;
        }
        self.past = Some(Past { space, channel, at: n, messages: Vec::new(), start: false, end: false, asked: false });
        self.past_page(Page::Around);
        true
    }

    /// The window from the middle of this channel, if there is one.
    pub fn past(&self, channel: Id) -> Option<&Past> {
        self.past.as_ref().filter(|past| past.channel == channel)
    }

    pub fn leave_past(&mut self) {
        self.past = None;
        self.asked.retain(|_, asked| !matches!(asked, Asked::Past(_)));
    }

    /// The page before or after what the window holds. False if there is none or one is on its way.
    pub fn past_more(&mut self, older: bool) -> bool {
        let wanted = self.past.as_ref().is_some_and(|past| !past.asked && !past.messages.is_empty() && !if older { past.start } else { past.end });
        if wanted && self.greeted {
            self.past_page(if older { Page::Older } else { Page::Newer });
        }
        wanted && self.greeted
    }

    fn past_page(&mut self, page: Page) {
        let Some(past) = &mut self.past else { return };
        past.asked = true;
        let (space, channel) = (past.space, past.channel);
        let (mut before, mut after, mut around) = (0, None, None);
        match page {
            Page::Around => around = Some(past.at),
            Page::Older => before = past.messages.first().map_or(past.at, |message| message.n),
            Page::Newer => after = Some(past.messages.last().map_or(past.at, |message| message.n)),
        }
        let id = self.ask(Asked::Past(page));
        self.out.push(FromApp::History { id, space, channel, before, after, around });
    }

    fn past_came(&mut self, page: Page, channel: Id, start: bool, end: bool, mut messages: Vec<Message>, now: i64) -> Stored<()> {
        if let Some(space) = self.past(channel).map(|past| past.space) {
            self.read_all(space, channel, &mut messages, now)?;
        }
        let Some(past) = self.past.as_mut().filter(|past| past.channel == channel) else { return Ok(()) };
        past.asked = false;
        match page {
            Page::Around => (past.messages, past.start, past.end) = (messages, start, end),
            Page::Older => {
                past.messages.splice(0..0, messages);
                past.start = start;
                if past.messages.len() > PAST_MOST {
                    past.messages.truncate(PAST_MOST);
                    past.end = false;
                }
            }
            Page::Newer => {
                past.messages.extend(messages);
                past.end = end;
                if past.messages.len() > PAST_MOST {
                    past.messages.drain(..past.messages.len() - PAST_MOST);
                    past.start = false;
                }
            }
        }
        // Where the window reaches what is stored, the two are one stretch: it goes in the store, and the window
        // is over.
        let Some(held) = self.store.held(channel)? else { return Ok(()) };
        let joins = held.start || past.messages.last().is_some_and(|last| held.have > 0 && last.n >= held.low);
        if joins && let Some(past) = self.past.take() {
            let below = !held.start && past.messages.first().is_some_and(|first| first.n < held.low);
            write(&mut self.store, &mut self.keys, |change| {
                for message in &past.messages {
                    change.set_message(channel, message)?;
                }
                if below {
                    change.hold(channel, Held { low: past.messages.first().map_or(held.low, |first| first.n), start: past.start, ..held })?;
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    /// Keeps the window right when something happens to its messages.
    fn follow_past(&mut self, event: &Event, change: &What) {
        let Some(past) = self.past.as_mut().filter(|past| event.channel == Some(past.channel)) else { return };
        for message in &mut past.messages {
            message.follow(event.n, event.at, &event.by, change);
        }
    }

    /// Shows a message's thread, beginning with what is here of it.
    pub fn open_thread(&mut self, space: Id, channel: Id, root: Id) -> Stored<()> {
        let messages = self.store.thread(root)?;
        let past = || self.past.as_ref().and_then(|past| past.messages.iter().find(|message| message.id == root).cloned());
        let about = self.store.message(root)?.or_else(past);
        self.thread = Some(Thread { space, channel, root, about, messages, more: false, asked: false });
        self.ask_thread(None);
        Ok(())
    }

    /// The thread on the screen as it is now.
    pub fn thread(&self) -> Option<&Thread> {
        self.thread.as_ref()
    }

    pub fn close_thread(&mut self) {
        self.thread = None;
    }

    /// Fetches the page before what is here of the thread. False if there is none or one is on its way.
    pub fn thread_more(&mut self) -> bool {
        let before = self.thread.as_ref().filter(|thread| thread.more && !thread.asked).and_then(|thread| thread.messages.first()).map(|first| first.n);
        before.is_some() && self.ask_thread(before)
    }

    fn ask_thread(&mut self, before: Option<i64>) -> bool {
        let Some(thread) = self.thread.as_mut().filter(|_| self.greeted) else { return false };
        thread.asked = true;
        let (space, channel, message) = (thread.space, thread.channel, thread.root);
        let id = self.ask(Asked::Thread { message, before });
        self.out.push(FromApp::Get { id, query: Query::Thread { space, channel, message, before } });
        true
    }

    fn thread_came(&mut self, mut root: Message, before: Option<i64>, mut page: Vec<Message>, more: bool, now: i64) -> Stored<()> {
        let Some((space, channel)) = self.thread.as_ref().filter(|thread| thread.root == root.id).map(|thread| (thread.space, thread.channel)) else { return Ok(()) };
        if self.store.dm(space)?.is_some() {
            self.read_all(space, channel, std::slice::from_mut(&mut root), now)?;
            self.read_all(space, channel, &mut page, now)?;
            // Of an encrypted one it is its writer who says that it belongs here.
            page.retain(|message| message.thread == Some(root.id));
            self.keep_keys()?;
        }
        let Some(thread) = &mut self.thread else { return Ok(()) };
        (thread.asked, thread.more) = (false, more);
        if thread.about.as_ref().is_none_or(|about| about.changed < root.changed) {
            thread.about = Some(root);
        }
        // The newest page takes the place of what was here, but for what came after it was read.
        let from = page.last().map_or(0, |last| last.n);
        let kept: Vec<Message> = std::mem::take(&mut thread.messages).into_iter().filter(|message| before.is_some() || message.n > from).collect();
        thread.messages = page.into_iter().chain(kept).collect();
        Ok(())
    }

    fn follow_thread(&mut self, event: &Event, change: &What) {
        let Some(thread) = self.thread.as_mut().filter(|thread| event.channel == Some(thread.channel)) else { return };
        for message in thread.messages.iter_mut().chain(&mut thread.about) {
            message.follow(event.n, event.at, &event.by, change);
        }
        if let What::MessageNew(new) = change {
            thread.add(new);
        }
        thread.messages.retain(|message| !message.deleted);
    }

    /// Looks something up. `None` without a connection. The answer comes from [`Engine::answers`] under this
    /// number, unless the connection is lost first.
    pub fn get(&mut self, query: Query) -> Option<u64> {
        if !self.greeted {
            return None;
        }
        let place = match &query {
            Query::Message { space, channel, .. } | Query::Pins { space, channel } | Query::Threads { space, channel, .. } => Some((*space, *channel)),
            _ => None,
        };
        let id = self.ask(Asked::Get(place));
        self.out.push(FromApp::Get { id, query });
        Some(id)
    }

    /// Whether there is a connection to do things on.
    pub fn online(&self) -> bool {
        self.greeted
    }

    /// Everyone in a Space, as far as is known. The first time this only asks for them.
    pub fn members(&mut self, space: Id) -> Vec<Member> {
        if let Some(people) = self.people.get(&space) {
            let shown = if people.whole { Some(&people.all) } else { people.coming.as_ref() };
            return shown.map(|all| all.values().cloned().collect()).unwrap_or_default();
        }
        self.people.insert(space, People::default());
        if self.heard.contains(&space) {
            self.ask_people(space, None);
        }
        Vec::new()
    }

    /// Whether those are all of them, and not only the first that came.
    pub fn members_whole(&self, space: Id) -> bool {
        self.people.get(&space).is_some_and(|people| people.whole)
    }

    pub fn members_changed(&self, space: Id) -> u64 {
        self.people.get(&space).map_or(0, |people| people.changed)
    }

    fn ask_people(&mut self, space: Id, after: Option<Id>) {
        let Some(people) = self.people.get_mut(&space) else { return };
        if after.is_none() {
            people.coming = Some(BTreeMap::new());
        }
        let id = self.ask(Asked::People { space, after });
        self.out.push(FromApp::Get { id, query: Query::Members { space, after } });
    }

    /// What the people of a Space are called, each once and for all that is drawn until [`Engine::members_changed`] or
    /// [`Engine::named`] says something else. Until the members are here it goes by what was kept.
    pub fn called(&self, space: Id) -> Stored<Called> {
        let home = self.home()?;
        let people = self.people.get(&space);
        let (whole, all) = people.map_or((false, None), |people| (people.whole, if people.whole { Some(&people.all) } else { people.coming.as_ref() }));
        let here: Vec<(&str, &str)> = all.into_iter().flat_map(BTreeMap::values).map(|member| (member.name.as_str(), member.nick.as_str())).collect();
        if whole {
            return Ok(Called::new(here.into_iter(), self.displays.clone(), &home));
        }
        let mut kept = self.store.names(Some(space))?;
        here.iter().for_each(|(name, _)| drop(kept.remove(*name)));
        Ok(Called::new(here.into_iter().chain(kept.iter().map(|(name, called)| (name.as_str(), called.as_str()))), self.displays.clone(), &home))
    }

    /// The same where no Space is: as people like to be called, told apart from those this person has DMs with.
    pub fn called_anywhere(&self) -> Stored<Called> {
        let people: BTreeSet<String> = self.store.dm_people()?.into_iter().map(|person| person.name).collect();
        Ok(Called::new(people.iter().map(|name| (name.as_str(), "")), self.displays.clone(), &self.home()?))
    }

    fn home(&self) -> Stored<String> {
        Ok(self.store.account()?.and_then(|me| me.name.split_once(':').map(|(_, home)| home.to_owned())).unwrap_or_default())
    }

    /// Goes up when someone likes to be called something else.
    pub fn named(&self) -> u64 {
        self.named
    }

    /// Asks for what these people like to be called, those it hasn't asked for yet on this connection or that `changed`.
    /// Only accounts have it: old messages also show people who aren't one.
    pub fn learn<'a>(&mut self, names: impl Iterator<Item = &'a str>, changed: bool) {
        if self.greeted {
            self.unlearned.extend(names.filter(|name| name.starts_with('@') && name.contains(':') && (changed || !self.learned.contains(*name))).map(str::to_owned));
        }
    }

    /// Takes in what people like to be called, each by full name or with nothing. `keep` for those that screens show.
    fn learned(&mut self, people: &[(&str, &str)], keep: bool) -> Stored<()> {
        let new = |(name, called): &&(&str, &str)| self.displays.get(*name).map_or("", String::as_str) != *called;
        let new: Vec<_> = people.iter().filter(new).copied().collect();
        if !new.is_empty() {
            self.named += 1;
            let displays = Arc::make_mut(&mut self.displays);
            for (name, called) in new {
                if called.is_empty() { displays.remove(name) } else { displays.insert(name.to_owned(), called.to_owned()) };
            }
        }
        if keep { self.store.name_people(None, people) } else { Ok(()) }
    }

    /// How people look says what they are called.
    fn learn_from(&mut self, answer: &Answer) -> Stored<()> {
        let Answer::People { people, .. } = answer else { return Ok(()) };
        let people: Vec<(&str, &str)> = people.iter().map(|person| (person.name.as_str(), person.display.trim())).collect();
        self.learned(&people, true)
    }

    fn came(&mut self, space: Id, members: Vec<Member>, more: bool, called: &[(Id, String)]) -> Stored<()> {
        // An older server says nothing of anyone.
        if !called.is_empty() {
            let called: HashMap<Id, &str> = called.iter().map(|(account, called)| (*account, called.trim())).collect();
            let people: Vec<(&str, &str)> = members.iter().map(|member| (member.name.as_str(), called.get(&member.account).copied().unwrap_or_default())).collect();
            self.learned(&people, false)?;
        }
        self.add_people(space, members, more);
        if let Some(people) = self.people.get(&space).filter(|people| people.whole) {
            let nicks: HashMap<&str, &str> = people.all.values().filter(|member| !member.nick.is_empty()).map(|member| (member.name.as_str(), member.nick.as_str())).collect();
            self.store.set_names(Some(space), &nicks)?;
        }
        Ok(())
    }

    fn add_people(&mut self, space: Id, members: Vec<Member>, more: bool) {
        let Some(people) = self.people.get_mut(&space) else { return };
        let Some(coming) = &mut people.coming else { return };
        let last = members.last().map(|member| member.account);
        people.changed += 1;
        coming.extend(members.into_iter().map(|member| (member.account, member)));
        if more && last.is_some() {
            return self.ask_people(space, last);
        }
        people.all = people.coming.take().unwrap_or_default();
        people.whole = true;
    }

    fn follow_people(&mut self, space: Id, change: &What) -> Stored<()> {
        if let What::MemberJoined(member) | What::MemberChanged(member) = change {
            self.store.name_people(Some(space), &[(&member.name, &member.nick)])?;
            if matches!(change, What::MemberJoined(_)) && self.people.contains_key(&space) {
                self.learn(std::iter::once(member.name.as_str()), false);
            }
        }
        let Some(people) = self.people.get_mut(&space) else { return Ok(()) };
        if matches!(change, What::MemberJoined(_) | What::MemberChanged(_) | What::MemberLeft { .. } | What::RoleDeleted { .. }) {
            people.changed += 1;
        }
        for all in std::iter::once(&mut people.all).chain(&mut people.coming) {
            match change {
                What::MemberJoined(member) | What::MemberChanged(member) => drop(all.insert(member.account, member.clone())),
                What::MemberLeft { account } => drop(all.remove(account)),
                What::RoleDeleted { role } => all.values_mut().for_each(|member| member.roles.retain(|held| held != role)),
                _ => {}
            }
        }
        Ok(())
    }

    pub fn answers(&mut self) -> Vec<(u64, Result<Answer, Code>)> {
        std::mem::take(&mut self.got)
    }

    /// The connection is gone.
    pub fn lost(&mut self) {
        self.greeted = false;
        self.around.lost();
    }

    fn ask(&mut self, what: Asked) -> u64 {
        self.next += 1;
        self.asked.insert(self.next, what);
        self.next
    }

    /// Whether the server is to answer something already, or is to be asked it in a moment.
    fn has_asked(&self, what: impl Fn(&Asked) -> bool) -> bool {
        self.asked.values().chain(self.paused.iter().map(|(_, asked)| asked)).any(what)
    }

    fn ask_open(&mut self, space: Id, channel: Id) -> Stored<()> {
        if !self.heard.contains(&space) {
            return Ok(());
        }
        let Some(held) = self.store.held(channel)? else { return Ok(()) };
        let id = self.ask(Asked::Open(channel));
        self.wanted.insert(channel, (space, Some(id)));
        self.out.push(FromApp::Open { id, space, channel, have: held.have });
        Ok(())
    }

    /// Sends what is waiting. In one channel things go one at a time and in order, and nothing overtakes
    /// making, joining or leaving its Space.
    pub fn flush(&mut self, now: i64) -> Stored<()> {
        if !self.greeted {
            return Ok(());
        }
        self.later.retain(|_, then| *then > now);
        for (_, what) in self.paused.extract_if(.., |(then, _)| *then <= now).collect::<Vec<_>>() {
            match what {
                Asked::Open(channel) => if let Some((space, _)) = self.wanted.get(&channel).copied() {
                    self.back(space, channel)?;
                },
                Asked::People { space, after } => self.ask_people(space, after),
                Asked::Keys => self.ask_keys(),
                Asked::DmKeys { space, claim } => self.look(space, claim),
                _ => {}
            }
        }
        let mut before: Vec<(Id, Option<Id>)> = Vec::new();
        if !self.looked.is_empty() {
            let waiting: BTreeSet<i64> = self.store.outbox()?.iter().map(|pending| pending.seq).collect();
            self.looked.retain(|seq, _| waiting.contains(seq));
        }
        for pending in self.store.outbox()?.into_iter().filter(|pending| pending.failed.is_none()) {
            let (space, channel, _) = about(&pending.action);
            let blocked = before.iter().any(|(there, other)| *there == space && (other.is_none() || channel.is_none() || *other == channel));
            before.push((space, channel));
            let asked = self.asked.values().any(|asked| matches!(asked, Asked::Do(other) if other.seq == pending.seq));
            if blocked || asked || self.later.contains_key(&pending.seq) {
                continue;
            }
            // A story is of its day. One that waited longer isn't sent as new; the person is shown that.
            if matches!(pending.action, Action::StoryCreate { .. }) && now - pending.at >= STORY_LIFE {
                self.store.fail(pending.seq, Some(Code::Conflict))?;
                continue;
            }
            let Some(action) = self.close_up(&pending, now)? else { continue };
            let id = self.ask(Asked::Do(pending));
            self.out.push(FromApp::Do { id, action });
        }
        // A key is used once, also if the app stops right after this.
        write(&mut self.store, &mut self.keys, |_| Ok(()))
    }

    /// When to call [`Engine::flush`] again, for something that was asked to wait.
    pub fn next_flush(&self) -> Option<i64> {
        self.later.values().chain(self.paused.iter().map(|(then, _)| then)).min().copied()
    }

    /// Takes in a frame.
    pub fn receive(&mut self, frame: FromServer, now: i64) -> Stored<Verdict> {
        let Some(frame) = self.around.receive(frame, now) else { return Ok(Verdict::Go) };
        match frame {
            FromServer::Welcome { session, features, limits, .. } => {
                // Screens refuse what is too large before it is sent.
                self.store.set_note("upload limit", &limits.upload.to_string())?;
                self.store.set_note("video limit", &limits.video.to_string())?;
                self.voice = features.iter().any(|feature| feature == "voice");
                self.streams = features.iter().any(|feature| feature == "streams");
                self.dm_threads = features.iter().any(|feature| feature == "dm-threads");
                self.greeted = true;
                self.session = Some(session);
                self.store.set_session(session)?;
                self.say_attention();
                self.say_watching();
                // Nothing said is none.
                self.unseen = 0;
                if self.keys.account().is_some() {
                    self.ask_keys();
                }
                self.flush(now)?;
            }
            FromServer::Batch { log, epoch, from, to, events, counts } => return self.batch(log, epoch, (from, to), events, counts, now),
            FromServer::Snapshot { log, at, state } => self.snapshot(log, at, state)?,
            FromServer::Gone { log } => self.gone(log)?,
            FromServer::Opened { id, channel, at, joined, mut messages, pins } => {
                if let Some(Asked::Open(asked)) = self.asked.remove(&id) && asked == channel {
                    if let Some((space, _)) = self.wanted.get(&channel).copied() {
                        self.read_all(space, channel, &mut messages, now)?;
                    }
                    self.opened(id, channel, at, joined, &messages)?;
                    match pins {
                        Some(pins) => drop(self.pins.insert(channel, pins)),
                        None => drop(self.pins.remove(&channel)),
                    }
                }
            }
            FromServer::History { id, channel, start, end, mut messages } => match self.asked.remove(&id) {
                Some(Asked::History { space, channel: asked, before }) if asked == channel => {
                    self.read_all(space, channel, &mut messages, now)?;
                    self.history(channel, before, start, &messages)?;
                }
                Some(Asked::Past(page)) => self.past_came(page, channel, start, end, messages, now)?,
                _ => {}
            },
            FromServer::Got { id, answer } => match (self.asked.remove(&id), answer) {
                (Some(Asked::Get(place)), mut answer) => {
                    self.read_answer(place, &mut answer, now)?;
                    self.learn_from(&answer)?;
                    self.got.push((id, Ok(answer)));
                }
                (Some(Asked::Keys), Answer::Keys(mine)) => self.keys_came(mine, now)?,
                (Some(Asked::DmKeys { space, claim }), Answer::DmKeys { people, group, starts }) => self.dm_keys_came(space, claim, people, group, starts, now)?,
                (Some(Asked::Links(seq)), Answer::LinksLook { embeds }) => self.links_came(seq, embeds, now)?,
                (Some(Asked::Links(seq)), _) => self.links_came(seq, Vec::new(), now)?,
                (Some(Asked::Thread { before, .. }), Answer::Thread { root, messages, more }) => self.thread_came(*root, before, messages, more, now)?,
                (Some(Asked::People { space, .. }), Answer::Members { members, more, called }) => self.came(space, members, more, &called)?,
                (Some(Asked::Faces), answer) => self.learn_from(&answer)?,
                _ => {}
            },
            FromServer::Done { id, n, .. } => match self.asked.remove(&id) {
                Some(Asked::Do(pending)) => {
                    self.done(&pending, n, now)?;
                    self.flush(now)?;
                }
                Some(Asked::Now) => self.got.push((id, Ok(Answer::Unknown))),
                Some(Asked::KeysDo) => self.ask_keys(),
                Some(Asked::Packages) => self.packages_given(now)?,
                _ => {}
            },
            FromServer::Error { id: Some(id), failure } => match self.asked.remove(&id) {
                Some(Asked::Do(pending)) => {
                    if failure.code == Code::Conflict && self.again(&pending)? {
                        // It goes once the server has said who is there now.
                    } else if failure.code.may_pass() {
                        self.later.insert(pending.seq, now + failure.wait.map_or(AGAIN, |ms| ms as i64));
                    } else if matches!(pending.action, Action::MessageReact { .. } | Action::PollVote { .. } | Action::NotifyLevel { .. } | Action::SecuritySeen { .. } | Action::PostLike { .. } | Action::CommentLike { .. } | Action::PostsSeen { .. } | Action::ActivitySeen { .. } | Action::PostView { .. } | Action::StorySeen { .. }) {
                        // There is nothing of theirs to keep, and nowhere to show it.
                        self.store.unqueue(pending.seq)?;
                    } else {
                        if let Some(word) = failure.word {
                            self.refused.insert(pending.seq, word);
                        }
                        self.store.fail(pending.seq, Some(failure.code))?;
                    }
                    self.flush(now)?;
                }
                Some(Asked::Get(_) | Asked::Now) => self.got.push((id, Err(failure.code))),
                // Another device was first, so it is as that one made it.
                Some(Asked::KeysDo | Asked::Packages) if matches!(failure.code, Code::Conflict | Code::NotFound) => self.ask_keys(),
                // What there still is to do shows from how the keys stand.
                Some(Asked::KeysDo | Asked::Packages) if failure.code.may_pass() => self.paused.push((now + failure.wait.map_or(AGAIN, |ms| ms as i64), Asked::Keys)),
                Some(Asked::Links(seq)) => self.links_came(seq, Vec::new(), now)?,
                // Too many at once: without the packages it goes the other way.
                Some(Asked::DmKeys { space, claim: true }) => {
                    if let Some(known) = self.known.get_mut(&space) {
                        known.all = false;
                    }
                    self.flush(now)?;
                }
                // The window can't be had: back to where they were.
                Some(Asked::Past(_)) => {
                    if let Some(past) = &mut self.past {
                        past.asked = false;
                        if past.messages.is_empty() {
                            self.past = None;
                        }
                    }
                }
                // It was deleted, or is somewhere they can't look now.
                Some(Asked::Thread { message, .. }) if failure.code == Code::NotFound => drop(self.thread.take_if(|thread| thread.root == message)),
                Some(Asked::Thread { .. }) => if let Some(thread) = &mut self.thread {
                    thread.asked = false;
                },
                // Asking again on this connection. A new one would only ask for more.
                Some(asked @ (Asked::Open(_) | Asked::People { .. } | Asked::Keys | Asked::DmKeys { .. })) if failure.code == Code::SlowDown => {
                    self.paused.push((now + failure.wait.map_or(AGAIN, |ms| ms as i64), asked));
                }
                // Without this the channel would stand still until something else broke the connection.
                Some(Asked::Open(_) | Asked::People { .. } | Asked::Keys | Asked::DmKeys { .. }) if failure.code.may_pass() => return Ok(Verdict::Again(failure.wait)),
                _ => {}
            },
            FromServer::Error { id: None, failure } => {
                return Ok(match failure.code {
                    code @ (Code::SignedOut | Code::TooOld | Code::NeedsSecond | Code::StepUp | Code::Forbidden) => Verdict::Stop(code),
                    _ => Verdict::Again(failure.wait),
                });
            }
            FromServer::Going { wait } => return Ok(Verdict::Again(Some(wait))),
            // A few at most: one not shown in time is old news.
            FromServer::Notice(notice) => {
                if self.notices.len() < 20 {
                    self.notices.push(notice);
                }
            }
            FromServer::Now { feed, activity, faces } => {
                self.faces.extend(faces);
                if let (Some((feed, count)), Some(watching)) = (feed, &mut self.watching)
                    && watching.0 == feed
                {
                    watching.2 = count;
                }
                if let Some(activity) = activity {
                    self.unseen = activity;
                    self.unseen_told += 1;
                }
            }
            FromServer::Stream { stream, at, hole, lines, now, title, gone, files } => {
                if let Some(room) = self.room.as_mut().filter(|room| room.stream == stream) {
                    room.told(at, hole, lines, &files);
                    room.now = now.unwrap_or(std::mem::take(&mut room.now));
                    room.title = title.unwrap_or(std::mem::take(&mut room.title));
                    room.gone |= gone;
                }
            }
            FromServer::Move { space, channel } => self.moved = Some((space, channel)),
            FromServer::Here { .. } | FromServer::Typing { .. } | FromServer::Reads { .. } | FromServer::Pong | FromServer::Unknown => {}
        }
        Ok(Verdict::Go)
    }

    fn batch(&mut self, log: LogId, epoch: i32, (from, to): (i64, i64), events: Vec<Event>, counts: BTreeMap<Id, Counts>, now: i64) -> Stored<Verdict> {
        let at = self.store.position(log)?.filter(|at| at.epoch == epoch && from <= at.n + 1);
        let events: Vec<(Event, Option<What>)> = events.into_iter().map(|event| {
            let change = event.change();
            if let (Some(channel), Some(What::MessageNew(message))) = (event.channel, &change) {
                self.around.stopped(channel, &message.by);
            }
            (event, change)
        }).collect();
        let events = if let (Some(at), LogId::Space(space)) = (at, log) { self.read_events(space, at.n, events, now)? } else { events };
        // Before they are written: what goes may have been pinned.
        for (event, what) in events.iter().filter(|(event, _)| at.is_some_and(|at| event.n > at.n)) {
            let Some(channel) = event.channel.filter(|channel| self.pins.contains_key(channel)) else { continue };
            let more = match what {
                Some(What::MessagePinned { pinned, .. }) => if *pinned { 1 } else { -1 },
                Some(What::MessageDeleted { id, .. }) if self.store.message(*id)?.is_some_and(|message| message.marks.pinned) => -1,
                _ => continue,
            };
            *self.pins.entry(channel).or_default() += more;
        }
        let live = &self.live;
        let fits = write(&mut self.store, &mut self.keys, |change| {
            let Some(at) = change.position(log)? else { return Ok(false) };
            if at.epoch != epoch || from > at.n + 1 {
                return Ok(false);
            }
            for (event, what) in events.iter().filter(|(event, _)| event.n > at.n) {
                apply(change, log, event, what.clone())?;
            }
            if to < at.n {
                return Ok(true);
            }
            change.move_to(log, Position { epoch, n: to })?;
            if let LogId::Space(space) = log {
                // What was sent of these channels was all there was, so they are whole up to here.
                for channel in change.channel_ids(space)?.into_iter().filter(|channel| live.contains(channel)) {
                    if let Some(held) = change.held(channel)? {
                        change.hold(channel, Held { have: held.have.max(to), ..held })?;
                    }
                }
            }
            for (channel, counts) in counts {
                change.set_counts(channel, counts)?;
            }
            Ok(true)
        })?;
        if !fits {
            // Something was missed. Saying hello again gets it, from the last number that is right.
            return Ok(Verdict::Again(Some(0)));
        }
        if let LogId::Space(space) = log {
            self.hear(space)?;
            for (event, change) in events {
                let Some(change) = change else { continue };
                self.follow_people(space, &change)?;
                self.follow_past(&event, &change);
                self.follow_thread(&event, &change);
                match change {
                    // The server has stopped sending it.
                    What::ChannelDeleted { channel } => {
                        self.live.remove(&channel);
                        if self.past(channel).is_some() {
                            self.leave_past();
                        }
                        self.thread.take_if(|thread| thread.channel == channel);
                    }
                    What::ChannelChanged(channel) => self.back(space, channel.id)?,
                    // Someone came or left.
                    What::SpaceChanged(_) => drop(self.known.remove(&space)),
                    _ => {}
                }
            }
        } else {
            self.listed = true;
            if events.iter().any(|(_, change)| matches!(change, Some(What::KeysChanged {}))) {
                self.ask_keys();
            }
        }
        Ok(Verdict::Go)
    }

    /// Opens a channel that is on a screen and was hidden from this person for a while.
    fn back(&mut self, space: Id, channel: Id) -> Stored<()> {
        let asked = self.has_asked(|asked| matches!(asked, Asked::Open(there) if *there == channel));
        if asked || self.live.contains(&channel) || !self.wanted.contains_key(&channel) { Ok(()) } else { self.ask_open(space, channel) }
    }

    /// The first word about a Space on this connection: our numbers count, so its channels can be opened.
    fn hear(&mut self, space: Id) -> Stored<()> {
        if self.heard.insert(space) {
            if self.people.get(&space).is_some_and(|people| !people.whole || people.coming.is_some()) {
                self.ask_people(space, None);
            }
            for channel in self.wanted_in(space) {
                self.ask_open(space, channel)?;
            }
            // What happened in it meanwhile isn't said.
            if self.thread.as_ref().is_some_and(|thread| thread.space == space && !thread.asked) {
                self.ask_thread(None);
            }
        }
        Ok(())
    }

    fn wanted_in(&self, space: Id) -> Vec<Id> {
        self.wanted.iter().filter(|(_, (there, _))| *there == space).map(|(channel, _)| *channel).collect()
    }

    fn snapshot(&mut self, log: LogId, at: Position, state: Snapshot) -> Stored<()> {
        match state {
            Snapshot::Account { account, spaces, levels, security, blocked, nsfw, saved, reminders, order, previews, away } => {
                self.store.write(|change| {
                    // First, since it leaves nothing of someone who was here before.
                    change.set_account(&account)?;
                    change.set_previews(previews)?;
                    change.set_spaces(&spaces)?;
                    change.set_levels(&levels)?;
                    change.set_security(&security)?;
                    change.set_all_blocked(&blocked)?;
                    change.set_all_nsfw_mine(&nsfw)?;
                    change.set_all_saved(&saved)?;
                    change.set_all_reminders(&reminders)?;
                    change.set_space_order(&order)?;
                    change.set_all_away(&away)?;
                    change.move_to(log, at)
                })?;
                self.listed = true;
                // The first time, there was no account to note this session at when the server greeted us.
                if let Some(session) = self.session {
                    self.store.set_session(session)?;
                }
                if self.keys.account() != Some(account.id) {
                    self.keys = load(&self.store, self.keys.second);
                    self.ask_keys();
                }
                Ok(())
            }
            Snapshot::Space { space, roles, me, channels, counts, emotes, calls, posts, events } => {
                let id = space.id;
                self.store.write(|change| {
                    // After a restored backup the same numbers mean other things, so messages held by them are no use.
                    let other = change.position(log)?.is_some_and(|had| had.epoch != at.epoch || had.n > at.n);
                    change.set_space(&space)?;
                    change.set_me(id, &me)?;
                    for old in change.roles(id)?.iter().filter(|old| !roles.iter().any(|role| role.id == old.id)) {
                        change.forget_role(id, old.id)?;
                    }
                    for role in &roles {
                        change.set_role(id, role)?;
                    }
                    change.set_emotes(id, &emotes)?;
                    change.set_calls(id, &calls)?;
                    change.set_events(id, &events)?;
                    change.start_posts_at(id, posts)?;
                    for old in change.channel_ids(id)? {
                        if !channels.iter().any(|channel| channel.id == old) {
                            change.forget_channel(old)?;
                        } else if other {
                            change.empty_channel(old)?;
                        }
                    }
                    for channel in &channels {
                        change.set_channel(id, channel)?;
                    }
                    for (channel, counts) in counts {
                        change.set_counts(channel, counts)?;
                    }
                    change.move_to(log, at)
                })?;
                // Who came and went meanwhile isn't said, so what is known of them may be wrong.
                if let Some(people) = self.people.get_mut(&id) {
                    people.coming = Some(BTreeMap::new());
                }
                if self.heard.contains(&id) {
                    self.ask_people(id, None);
                }
                self.hear(id)
            }
        }
    }

    fn gone(&mut self, log: LogId) -> Stored<()> {
        let LogId::Space(space) = log else { return self.store.write(|change| change.forget_log(log)) };
        self.heard.remove(&space);
        self.people.remove(&space);
        self.thread.take_if(|thread| thread.space == space);
        for channel in self.wanted_in(space) {
            self.live.remove(&channel);
        }
        self.store.write(|change| change.forget_space(space))
    }

    fn opened(&mut self, id: u64, channel: Id, at: i64, joined: bool, messages: &[Message]) -> Stored<()> {
        write(&mut self.store, &mut self.keys, |change| {
            let Some(held) = change.held(channel)? else { return Ok(()) };
            let held = if joined {
                // With nothing held before, this is all of it.
                let whole = held.have == 0;
                Held { have: held.have.max(at), low: if whole { 0 } else { held.low }, start: whole || held.start }
            } else {
                change.empty_channel(channel)?;
                Held { have: at, low: messages.first().map_or(0, |message| message.n), start: false }
            };
            change.hold(channel, held)?;
            // A change to a message from before what we hold can wait until that page is fetched.
            for message in messages.iter().filter(|message| held.start || message.n >= held.low) {
                change.set_message(channel, message)?;
            }
            Ok(())
        })?;
        // Closed and opened again since? Then the server isn't sending it until it answers the last request.
        if self.wanted.get(&channel).is_some_and(|(_, last)| *last == Some(id)) {
            self.live.insert(channel);
        }
        Ok(())
    }

    fn history(&mut self, channel: Id, before: i64, start: bool, messages: &[Message]) -> Stored<()> {
        write(&mut self.store, &mut self.keys, |change| {
            let Some(held) = change.held(channel)?.filter(|held| held.low == before) else { return Ok(()) };
            for message in messages {
                change.set_message(channel, message)?;
            }
            change.hold(channel, Held { low: messages.first().map_or(held.low, |message| message.n), start, ..held })
        })
    }

    /// The server has it. A message is put with the others now, so it doesn't vanish until its event comes.
    fn done(&mut self, pending: &Pending, n: i64, now: i64) -> Stored<()> {
        self.tries.remove(&pending.seq);
        let embeds = match (self.looked.remove(&pending.seq), &pending.action) {
            (Some(Looked::Done(embeds)), Action::MessageSend { text, .. }) => carried(embeds, text),
            _ => Vec::new(),
        };
        let secret = match self.store.dm(about(&pending.action).0)? {
            Some(_) => self.session.and_then(|session| self.keys.device(session, now)).map(|from| Box::new(opened_by(from))),
            None => None,
        };
        let thread = &mut self.thread;
        self.store.write(|change| {
            if let Action::MessageSend { channel, message: id, text, reply, thread: root, poll, files, nsfw, .. } = &pending.action
                && let Some(account) = change.account()?
                && change.held(*channel)?.is_some_and(|held| held.start || n >= held.low)
            {
                let message = Message { hook: None, id: *id, n, changed: n, at: pending.at, by: account.name, text: text.clone(), reply: *reply, thread: *root, marks: Marks { poll: poll.as_deref().cloned(), nsfw: *nsfw, ..Marks::default() }, edited: false, deleted: false, files: files.clone(), embeds, mentions: Default::default(), secret: secret.clone() };
                if let Some(thread) = thread {
                    thread.add(&message);
                }
                change.set_message_if_new(*channel, &message)?;
            }
            change.unqueue(pending.seq)
        })
    }
}

/// What is kept with one of our own messages: that we wrote it.
fn opened_by(from: Device) -> Secret {
    Secret { body: ByteBuf::new(), seals: Vec::new(), mls: None, from, signed: ByteBuf::new() }.opened()
}

fn apply(change: &Change, log: LogId, event: &Event, what: Option<What>) -> Stored<()> {
    let Some(what) = what else { return change.keep_unknown(log, event) };
    let LogId::Space(space) = log else {
        return match what {
            What::Level { space, channel, level } => change.set_level(space, channel, level),
            What::Security { what, session } => change.add_security(&SecurityNote { n: event.n, at: event.at, what, session }),
            What::PersonBlocked { person, blocked } => change.set_blocked(&person, blocked),
            What::NsfwMine { id, nsfw } => change.set_nsfw_mine(id, nsfw),
            What::MessageSaved { message, saved } => change.set_saved(message, saved),
            What::ReminderSet(reminder) => change.set_reminder(&reminder),
            What::ReminderDropped { message } => change.drop_reminder(message),
            What::SecuritySeen { n } => change.security_seen(n),
            What::PostsSeen { space, n } => change.set_posts_at(space, PostsAt { seen: n, ..PostsAt::default() }),
            What::NewsSeen { space, at } => change.set_posts_at(space, PostsAt { news: at, ..PostsAt::default() }),
            What::SpacesOrdered { spaces } => change.set_space_order(&spaces),
            What::DmAway { space, n } => change.set_away(space, n),
            What::PreviewsSet(previews) => change.set_previews(previews),
            What::SpaceJoined { space } => change.set_coming(space, true),
            What::SpaceGone { space } => change.set_coming(space, false),
            _ => Ok(()),
        };
    };
    change.follow(event, &what)?;
    match (what, event.channel) {
        (What::SpaceChanged(new), _) if new.id == space => change.set_space(&new),
        (What::RoleChanged(role), _) => change.set_role(space, &role),
        (What::RoleDeleted { role }, _) => change.forget_role(space, role),
        (What::RoleOrdered { roles }, _) => {
            for mut role in change.roles(space)? {
                role.position = roles.iter().position(|id| *id == role.id).map_or(0, |place| place as i64 + 1);
                change.set_role(space, &role)?;
            }
            Ok(())
        }
        (What::MemberChanged(member), _) => change.set_me(space, &member).map(|_| ()),
        (What::ChannelChanged(channel), _) => change.set_channel(space, &channel),
        (What::ChannelDeleted { channel }, _) => change.forget_channel(channel),
        // One's own aren't new.
        (What::SpacePosts { last }, _) if change.account()?.is_none_or(|me| me.name != event.by) => change.set_posts_at(space, PostsAt { last, ..PostsAt::default() }),
        (What::EventChanged(event), _) => change.set_event(space, &event),
        (What::EventDeleted { event }, _) => change.forget_event(event),
        (What::EventAnswered { event, account, coming, going, interested }, _) => {
            change.count_event(event, going, interested)?;
            if change.account()?.is_some_and(|me| me.id == account) { change.attend(event, coming) } else { Ok(()) }
        }
        (What::EmoteChanged(emote), _) => change.set_emote(space, &emote),
        (What::EmoteDeleted { emote }, _) => change.forget_emote(emote),
        (What::VoiceJoined(person), _) => change.set_in_call(space, &person),
        (What::VoiceLeft { channel, account }, _) => change.forget_in_call(channel, account),
        (What::MessageNew(message) | What::MessageEdited(message), Some(channel)) => {
            match change.held(channel)? {
                Some(held) if held.start || message.n >= held.low => change.set_message(channel, &message),
                _ => Ok(()),
            }
        }
        _ => Ok(()),
    }
}
