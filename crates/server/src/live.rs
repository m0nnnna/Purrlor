//! The live connection: `docs/protocol.md`, "The connection".
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, atomic::{AtomicUsize, Ordering}},
    time::{Duration, Instant},
};

use axum::{
    extract::{State, WebSocketUpgrade, ws::{Message as Frame, WebSocket}},
    http::HeaderMap,
    response::Response,
};
use purrlor_protocol::{Action, Change, Code, Counts, FromApp, FromServer, Id, Event, Kind, Limits, LogId, MAX_CATCH_UP, MAX_FRAME, MAX_TEXT, Member, Message, PAGE, PROTOCOL, Permission, Position, Query, SILENT, decode, encode};
use tokio::{sync::{Semaphore, mpsc}, time::timeout};

use crate::{App, calendar, actions, auth::sessions::{self, Who}, error::{Error, Result}, here, hub::{Attention, Entry, Stop, Wire, Writes}, log::now, peers::{self, Route}, posts, queries, read, streams};

const PING: Duration = Duration::from_secs(25);
const SILENCE: Duration = Duration::from_secs(60);
const HELLO: Duration = Duration::from_secs(10);
/// How long one frame may take to leave. Someone slower is dropped, and catches up when they are back.
const SLOW: Duration = Duration::from_secs(30);
const MAX_OPEN: usize = 20;
/// How often someone may say that they write: a second, and at once.
const TYPING: (f64, f64) = (2.0, 20.0);
/// What one connection may have waiting for other servers.
const LINE: usize = 200;
/// Questions to other servers at once, for one connection.
const ASKING: usize = 8;
/// And how many more of them may wait for their turn.
const ASKED: usize = 100;
/// Connections of one account. Every tab and device has one.
const CONNECTIONS: usize = 100;

/// What a closing server asks for before the next try, at most: apps spread out over it.
const COME_BACK: u64 = 2000;

pub async fn connect(State(app): State<App>, headers: HeaderMap, upgrade: WebSocketUpgrade) -> Response {
    let cookie = sessions::token(&app, &headers);
    upgrade.max_message_size(MAX_FRAME).max_frame_size(MAX_FRAME).on_upgrade(async move |socket| {
        let mut socket = Socket(socket);
        let why = match timeout(HELLO, socket.next()).await {
            Ok(Some(FromApp::Hello { protocol: PROTOCOL, token, logs, features, .. })) => run(&app, &mut socket, token.or(cookie), logs, features.iter().any(|feature| feature == "here")).await,
            Ok(Some(FromApp::Hello { .. })) => Err(End::Told(Code::TooOld.into())),
            Ok(Some(_)) => Err(End::Told(Code::BadRequest.into())),
            Ok(None) | Err(_) => Err(End::Lost),
        };
        if let Err(End::Told(error)) = why {
            let _ = socket.send(&FromServer::Error { id: None, failure: error.0 }).await;
        }
        let _ = timeout(SLOW, socket.0.send(Frame::Close(None))).await;
    })
}

/// Why a connection is over.
enum End {
    /// Hung up, broke or too slow.
    Lost,
    /// They are told first.
    Told(Error),
}

impl From<Error> for End {
    fn from(error: Error) -> Self {
        Self::Told(error)
    }
}

type Going<T = ()> = std::result::Result<T, End>;

struct Socket(WebSocket);

impl Socket {
    async fn send(&mut self, frame: &FromServer) -> Going {
        match timeout(SLOW, self.0.send(Frame::Binary(encode(frame).into()))).await {
            Ok(Ok(())) => Ok(()),
            _ => Err(End::Lost),
        }
    }

    async fn ping(&mut self) -> Going {
        match timeout(SLOW, self.0.send(Frame::Ping(Default::default()))).await {
            Ok(Ok(())) => Ok(()),
            _ => Err(End::Lost),
        }
    }

    /// The next frame that is one of ours. Safe to give up on halfway.
    async fn next(&mut self) -> Option<FromApp> {
        loop {
            match self.0.recv().await? {
                Ok(Frame::Binary(bytes)) => return Some(read_frame(&bytes)),
                Ok(Frame::Close(_)) | Err(_) => return None,
                Ok(_) => {}
            }
        }
    }
}

/// Rubbish counts as a frame we don't know, so one bad frame doesn't cost the connection.
fn read_frame(bytes: &[u8]) -> FromApp {
    decode(bytes).unwrap_or_else(|error| {
        tracing::debug!("a frame doesn't read: {error}");
        FromApp::Unknown
    })
}

/// Where a connection is in a Space's log. Everything up to `at` has been sent or left out on purpose.
struct Following {
    at: i64,
    epoch: i32,
    me: Member,
    shape: Arc<read::Shape>,
    /// Every channel they can see, and only those.
    counts: BTreeMap<Id, Counts>,
    open: BTreeSet<Id>,
    /// Messages up to this number aren't theirs to read.
    floor: i64,
}

struct Live<'a> {
    app: &'a App,
    socket: &'a mut Socket,
    wire: Arc<Wire>,
    who: Who,
    /// Where it is in its own account's log.
    mine: (i64, i32),
    spaces: BTreeMap<Id, Following>,
    /// What waits for another server, or for something before it in the same line.
    away: Away,
    /// Names of people who blocked them or whom they blocked: neither hears how the other is.
    apart: BTreeSet<String>,
}

/// Things that are done or asked elsewhere, while this connection goes on.
struct Away {
    line: mpsc::Sender<(u64, Action)>,
    /// How many are in it.
    waiting: Arc<AtomicUsize>,
    asking: Arc<Semaphore>,
    asked: Arc<Semaphore>,
    done: mpsc::Sender<Done>,
}

/// What came of it.
enum Done {
    Told(Box<FromServer>),
    /// Older messages are here now, or can't be had: this can be answered.
    Ready(Box<FromApp>, Option<Error>),
}

/// Whether something isn't done here right away. What isn't known here may come with something that waits in line.
async fn is_away(app: &App, who: &Who, away: &Away, action: &Action) -> bool {
    match peers::route(app, who, action).await {
        Ok(Route::Unknown) => away.waiting.load(Ordering::Relaxed) > 0,
        Ok(Route::There(_) | Route::Lost) => true,
        // Done here, once the keys of those elsewhere that it takes have come.
        Ok(Route::Here) if peers::stranger(app, action).is_some() => true,
        Ok(Route::Here) => peers::missing_keys(app, who, action).await.is_ok_and(|missing| !missing.is_empty()),
        Err(_) => false,
    }
}

impl Away {
    fn new(app: &App, who: &Who) -> (Self, mpsc::Receiver<Done>) {
        let (line, mut next) = mpsc::channel::<(u64, Action)>(LINE);
        let (done, back) = mpsc::channel(LINE);
        let waiting = Arc::new(AtomicUsize::new(0));
        // One after the other, as they were done: writing in a Space comes after joining it. It ends with the connection.
        let (app, who, told, left) = (app.clone(), who.clone(), done.clone(), waiting.clone());
        tokio::spawn(async move {
            while let Some((id, action)) = next.recv().await {
                let frame = match elsewhere(&app, &who, action).await {
                    Ok((log, n)) => FromServer::Done { id, log, n },
                    Err(error) => FromServer::Error { id: Some(id), failure: error.0 },
                };
                left.fetch_sub(1, Ordering::Relaxed);
                if told.send(Done::Told(Box::new(frame))).await.is_err() {
                    return;
                }
            }
        });
        (Self { line, waiting, asking: Arc::new(Semaphore::new(ASKING)), asked: Arc::new(Semaphore::new(ASKING + ASKED)), done }, back)
    }
}

pub(crate) async fn elsewhere(app: &App, who: &Who, action: Action) -> Result<(LogId, i64)> {
    match peers::route(app, who, &action).await? {
        Route::Here | Route::Unknown => {
            peers::ready(app, who, &action).await?;
            actions::act(app, who, action).await
        }
        Route::There(peer) => peers::forward(app, &peer, who, action).await,
        Route::Lost => Err(Code::HomeOffline.into()),
    }
}

impl Drop for Live<'_> {
    fn drop(&mut self) {
        self.app.hub.disconnect(&self.wire);
        if self.app.hub.of(self.who.account) == 0 {
            self.app.here.left(self.who.account);
        }
    }
}

async fn run(app: &App, socket: &mut Socket, token: Option<String>, logs: BTreeMap<LogId, Position>, around: bool) -> Going {
    let token = token.ok_or(Error::from(Code::SignedOut))?;
    let who = sessions::find(app, &token).await?;
    let wire = app.hub.connect(who.account, who.session);
    let (away, mut back) = Away::new(app, &who);
    let mut live = Live { app, socket, wire, who, mine: (0, 0), spaces: BTreeMap::new(), away, apart: BTreeSet::new() };
    if app.hub.of(live.who.account) > CONNECTIONS {
        return Err(End::Told(Error::wait(60_000)));
    }
    // Once more, now that ending the session would end this: it may have ended in between.
    live.who = sessions::find(app, &token).await?;
    if live.who.needs_second {
        return Err(End::Told(Code::NeedsSecond.into()));
    }
    let set = app.settings.now();
    let limits = Limits { message: MAX_TEXT, upload: set.upload, video: set.video };
    live.socket.send(&FromServer::Welcome { protocol: PROTOCOL, session: live.who.session, features: [("voice", set.calls), ("streams", set.streams), ("dm-threads", true)].into_iter().filter(|(_, on)| *on).map(|(name, _)| name.into()).collect(), time: now(), limits }).await?;
    live.start(logs).await?;
    if around {
        live.wire.opens(None);
        live.wire.look_around();
    }

    let (mut ping, mut used) = (tokio::time::interval(PING), Instant::now());
    loop {
        if let Some(stop) = live.wire.stop.get() {
            if *stop == Stop::Going {
                live.socket.send(&FromServer::Going { wait: COME_BACK }).await?;
                return Ok(());
            }
            return Err(End::Told(Code::SignedOut.into()));
        }
        tokio::select! {
            frame = live.socket.0.recv() => {
                live.wire.hear();
                match frame {
                    Some(Ok(Frame::Binary(bytes))) => live.answer(read_frame(&bytes)).await?,
                    Some(Ok(Frame::Close(_)) | Err(_)) | None => return Err(End::Lost),
                    Some(Ok(_)) => {}
                }
            }
            () = live.wire.news.notified() => live.news().await?,
            Some(done) = back.recv() => match done {
                Done::Told(frame) => {
                    // What it did here is told first, or an app would show it as missing for a moment.
                    live.news().await?;
                    live.socket.send(&frame).await?;
                }
                Done::Ready(frame, why) => live.ready(*frame, why).await?,
            },
            _ = ping.tick() => {
                if live.wire.heard().elapsed() > SILENCE {
                    return Err(End::Lost);
                }
                // Being connected is using it, so it doesn't run out under someone.
                if used.elapsed() > Duration::from_secs(60 * 60) {
                    used = Instant::now();
                    let now = sessions::find(app, &token).await?;
                    if (now.admin, now.needs_second) != (live.who.admin, live.who.needs_second) {
                        // It comes back as who they are now.
                        return Err(End::Lost);
                    }
                }
                live.socket.ping().await?;
            }
        }
    }
}

impl Live<'_> {
    /// Brings every log up to now: the account's first, since it says which others there are.
    async fn start(&mut self, mut logs: BTreeMap<LogId, Position>) -> Going {
        let mine = LogId::Account(self.who.account);
        self.app.hub.follow(&self.wire, mine);
        let mut db = read::still(&self.app.db).await?;
        let place = read::place(&mut db, mine).await?.ok_or(Error::from(Code::SignedOut))?;
        let spaces = read::spaces(&mut db, self.who.account).await?;
        self.mine = (place.last, place.epoch);
        match can_catch_up(&place, logs.remove(&mine)) {
            Some(from) => {
                let events = read::events(&mut db, mine, from, place.last, false).await?;
                self.batch(mine, place.epoch, from, place.last, events, BTreeMap::new()).await?;
            }
            None => {
                let at = Position { epoch: place.epoch, n: place.last };
                let state = read::account(self.app, &mut db, &self.who, &spaces).await?;
                self.socket.send(&FromServer::Snapshot { log: mine, at, state }).await?;
            }
        }
        drop(db);
        for space in spaces {
            self.follow(space, logs.remove(&LogId::Space(space))).await?;
        }
        for log in logs.into_keys() {
            self.socket.send(&FromServer::Gone { log }).await?;
        }
        // Nothing said is none.
        let mut db = self.app.db.acquire().await.map_err(Error::from)?;
        self.app.here.came(self.who.account, &self.who.name, here::chosen(&mut db, self.who.account).await?, self.spaces.keys().copied().collect());
        if posts::unseen(&mut db, self.who.account).await? > 0 {
            self.wire.recount();
        }
        Ok(())
    }

    /// Starts following a Space from where the app is, or from a snapshot.
    async fn follow(&mut self, space: Id, have: Option<Position>) -> Going {
        let log = LogId::Space(space);
        self.app.hub.follow(&self.wire, log);
        let mut db = read::still(&self.app.db).await?;
        let place = read::place(&mut db, log).await?;
        let me = read::member(self.app, &mut db, space, self.who.account).await?;
        let (Some(place), Some((me, changed))) = (place, me) else {
            return self.leave(space).await;
        };
        let shape = read::shape(self.app, &mut db, space, &place).await?;
        let floor = read::floor(&mut db, &shape.space, self.who.account).await?;
        let counts = read::counts(&mut db, self.who.account, &self.who.name, space, shape.visible(&me), place.last).await?;
        let frame_counts = counts.clone();
        let state = shape.snapshot(&me, &counts, read::emotes(&self.app.config.domain, &mut db, space).await?, read::calls(self.app, &mut db, space).await?, posts::posts_at(&mut db, self.who.account, space).await?, calendar::of(&mut db, space, Some(self.who.account)).await?);
        let sees = |entry: &Arc<Entry>| entry.change.as_ref().and_then(Change::call).is_none_or(|channel| counts.contains_key(&channel)) && entry.event.kind != SILENT;
        // What they could see when they were last here isn't known, so after a change to that they get it all.
        let from = can_catch_up(&place, have).filter(|from| *from >= place.shaped.max(changed));
        let events = match from {
            // That hasn't changed since, so who was in a channel that is hidden now was hidden all along.
            Some(from) => read::events(&mut db, log, from, place.last, true).await?.into_iter().filter(sees).collect(),
            None => Vec::new(),
        };
        self.spaces.insert(space, Following { at: place.last, epoch: place.epoch, me, shape, counts, open: BTreeSet::new(), floor });
        match from {
            Some(from) => {
                self.batch(log, place.epoch, from, place.last, events, frame_counts).await
            }
            None => {
                let at = Position { epoch: place.epoch, n: place.last };
                self.socket.send(&FromServer::Snapshot { log, at, state }).await
            }
        }
    }

    async fn leave(&mut self, space: Id) -> Going {
        self.app.hub.unfollow(&self.wire, LogId::Space(space));
        self.app.here.parted(self.who.account, space);
        self.spaces.remove(&space);
        self.socket.send(&FromServer::Gone { log: LogId::Space(space) }).await
    }

    /// Sends what is new in everything it follows.
    async fn news(&mut self) -> Going {
        self.my_news().await?;
        for space in self.spaces.keys().copied().collect::<Vec<_>>() {
            self.space_news(space).await?;
        }
        self.around().await?;
        if let Some((space, channel)) = self.wire.going() && self.spaces.get(&space).is_some_and(|following| following.counts.contains_key(&channel)) {
            self.socket.send(&FromServer::Move { space, channel }).await?;
        }
        if let Some(feed) = self.wire.freshness() {
            self.socket.send(&FromServer::Now { feed: Some(feed), activity: None, faces: Vec::new() }).await?;
        }
        let faces: Vec<String> = self.wire.faced().iter().map(|name| self.app.full_name(name)).collect();
        if !faces.is_empty() {
            self.socket.send(&FromServer::Now { feed: None, activity: None, faces }).await?;
        }
        for channel in self.wire.stale() {
            let Some((space, at, epoch)) = self.spaces.iter().find(|(_, following)| following.counts.contains_key(&channel)).map(|(space, following)| (*space, following.at, following.epoch)) else { continue };
            let counts = self.recount(channel).await?.into_iter().collect();
            self.batch(LogId::Space(space), epoch, at, at, Vec::new(), counts).await?;
        }
        if self.wire.recounts() {
            let mut db = self.app.db.acquire().await.map_err(Error::from)?;
            let activity = posts::unseen(&mut db, self.who.account).await?;
            drop(db);
            self.socket.send(&FromServer::Now { feed: None, activity: Some(activity), faces: Vec::new() }).await?;
        }
        if let Some((stream, after, now)) = self.wire.chat_news() {
            let (at, frame) = streams::news(self.app, self.who.account, stream, after, now).await?;
            self.wire.chat_told(stream, at);
            if let Some(frame) = frame {
                self.socket.send(&frame).await?;
            }
        }
        // Asked before it is told, so that whoever heard the notice has heard the question too.
        let notices = self.wire.notices();
        if self.wire.asked() {
            self.socket.ping().await?;
        }
        for notice in notices {
            // Never about a channel they can't see, even if they could a moment ago.
            let hidden = notice.tag.parse().is_ok_and(|channel: Id| !self.spaces.values().any(|following| following.counts.contains_key(&channel)));
            if !hidden {
                self.socket.send(&FromServer::Notice(notice)).await?;
            }
        }
        Ok(())
    }

    /// How people are that they share a Space with.
    async fn around(&mut self) -> Going {
        let around = self.wire.arounds();
        if around.whole {
            self.apart = here::apart(self.app, self.who.account).await?;
            let me = here::chosen(&mut *self.app.db.acquire().await.map_err(Error::from)?, self.who.account).await?;
            let mut people = self.app.here.among(&self.spaces.keys().copied().collect());
            people.retain(|here| !self.apart.contains(&here.name));
            self.socket.send(&FromServer::Here { whole: true, people, me: Some(me) }).await?;
        } else if !around.people.is_empty() {
            let people: Vec<_> = around.people.into_values().filter(|here| !self.apart.contains(&here.name)).collect();
            self.socket.send(&FromServer::Here { whole: false, people, me: None }).await?;
        }
        let other = |name: &String| *name != self.who.name && !self.apart.contains(name);
        let open = |space: Id, channel: Id| self.spaces.get(&space).is_some_and(|following| following.open.contains(&channel));
        for (space, Writes { channel, name, words, on }) in around.writes.into_values() {
            if open(space, channel) && other(&name) {
                self.socket.send(&FromServer::Typing { channel, name, words, on }).await?;
            }
        }
        for (channel, (space, reads)) in around.reads {
            let reads: Vec<_> = reads.into_iter().filter(|(name, _)| other(name)).collect();
            if open(space, channel) && !reads.is_empty() {
                self.socket.send(&FromServer::Reads { channel, whole: false, reads }).await?;
            }
        }
        Ok(())
    }

    /// They write in a channel. One that isn't theirs to write in just isn't told.
    async fn typing(&mut self, space: Id, channel: Id, on: bool) -> Result<()> {
        let Some(following) = self.spaces.get(&space).filter(|following| following.counts.contains_key(&channel)) else { return Ok(()) };
        let rules = following.shape.channels.iter().find(|each| each.id == channel).map(|channel| channel.rules.as_slice());
        if following.shape.space.standing(&following.shape.roles, &following.me).can(Permission::MessageSend, rules, now()) && self.app.buckets.take(format!("typing {}", self.who.account), TYPING).is_ok() {
            here::typing(self.app, &self.who, space, channel, on).await?;
        }
        Ok(())
    }

    async fn my_news(&mut self) -> Going {
        let log = LogId::Account(self.who.account);
        let (at, epoch) = self.mine;
        let (events, to) = after(self.app, log, at).await?;
        if to == at {
            return Ok(());
        }
        self.mine.0 = to;
        let changes: Vec<Change> = events.iter().filter_map(|entry| entry.change.clone()).collect();
        let mut counts = BTreeMap::new();
        for change in &changes {
            if let Change::Read { channel, .. } = change {
                counts.extend(self.recount(*channel).await?);
            }
        }
        self.batch(log, epoch, at, to, events, counts).await?;
        for change in changes {
            match change {
                Change::SpaceJoined { space } if !self.spaces.contains_key(&space) => {
                    self.follow(space, None).await?;
                    self.app.here.joined(self.who.account, space);
                    self.wire.look_again();
                }
                Change::PersonBlocked { person, .. } => {
                    self.wire.look_again();
                    self.app.hub.wires().iter().filter(|wire| wire.account == person.id).for_each(|wire| wire.look_again());
                }
                Change::SpaceGone { space } if self.spaces.contains_key(&space) => self.leave(space).await?,
                _ => {}
            }
        }
        Ok(())
    }

    /// Counts a channel again, as of what this connection has been sent, so an event on its way isn't
    /// counted twice.
    async fn recount(&mut self, channel: Id) -> Result<Option<(Id, Counts)>> {
        let Some((space, following)) = self.spaces.iter_mut().find(|(_, following)| following.counts.contains_key(&channel)) else { return Ok(None) };
        let mut db = self.app.db.acquire().await?;
        let found = read::counts(&mut db, self.who.account, &self.who.name, *space, [channel], following.at).await?.remove(&channel);
        if let Some(counts) = found {
            following.counts.insert(channel, counts);
        }
        Ok(found.map(|counts| (channel, counts)))
    }

    async fn space_news(&mut self, space: Id) -> Going {
        let log = LogId::Space(space);
        let Some(following) = self.spaces.get(&space) else { return Ok(()) };
        let (from, epoch) = (following.at, following.epoch);
        let (mut events, mut to) = after(self.app, log, from).await?;
        if to == from {
            return Ok(());
        }
        let version = events.iter().rev().find(|entry| entry.shapes).map(|entry| entry.event.n);
        let mut shape = version.and_then(|version| self.app.hub.shape(space, version));
        if let (Some(version), None) = (version, &shape) {
            let _one = self.app.shaping.lock().await;
            shape = self.app.hub.shape(space, version);
            if shape.is_none() {
                // The database may be further than what we heard. Shape and events have to be of the same moment.
                let mut db = read::still(&self.app.db).await?;
                // Deleted: their account's log says so.
                let Some(place) = read::place(&mut db, log).await? else { return Ok(()) };
                shape = Some(read::shape(self.app, &mut db, space, &place).await?);
                (events, to) = (read::events(&mut db, log, from, place.last, false).await?, place.last);
            }
        }
        let Some(following) = self.spaces.get_mut(&space) else { return Ok(()) };
        following.at = to;

        let (mut reshaped, mut touched, mut recount_all) = (shape.is_some(), BTreeSet::new(), false);
        for entry in &events {
            match &entry.change {
                // They are out: nothing after this is theirs to see.
                Some(Change::MemberLeft { account }) if *account == self.who.account => return self.leave(space).await,
                Some(Change::MemberChanged(me)) if me.account == self.who.account => {
                    // Other roles, other mentions.
                    recount_all |= me.roles != following.me.roles;
                    following.me = me.clone();
                    reshaped = true;
                }
                Some(Change::RoleDeleted { role }) if following.me.roles.contains(role) => {
                    following.me.roles.retain(|held| held != role);
                    recount_all = true;
                }
                Some(Change::ChannelChanged(channel)) => drop(touched.insert(channel.id)),
                _ => {}
            }
        }
        let (mut now_there, mut recount, mut voices) = (Vec::new(), BTreeSet::new(), BTreeSet::new());
        if let Some(shape) = shape {
            following.shape = shape;
        }
        if reshaped {
            // Events about channels are sent as what came of them for this person: they may have been hidden,
            // or renamed while hidden.
            let visible = following.shape.visible(&following.me);
            for channel in following.shape.channels.iter().filter(|channel| visible.contains(&channel.id)) {
                let new = !following.counts.contains_key(&channel.id);
                if new {
                    // Counted below, and not taken for 0: some of it may be from before they could see it.
                    following.counts.insert(channel.id, Counts::default());
                    recount.insert(channel.id);
                    if channel.kind == Kind::Voice {
                        voices.insert(channel.id);
                    }
                }
                if new || touched.contains(&channel.id) {
                    now_there.push(Change::ChannelChanged(channel.clone()));
                }
            }
            for channel in following.counts.keys().copied().filter(|channel| !visible.contains(channel)).collect::<Vec<_>>() {
                following.counts.remove(&channel);
                following.open.remove(&channel);
                self.wire.closes(channel);
                now_there.push(Change::ChannelDeleted { channel });
            }
        }

        if !voices.is_empty() {
            // Who came before they could see it. If that is newer than `to`, the events that say so change nothing.
            let mut db = self.app.db.acquire().await.map_err(Error::from)?;
            now_there.extend(read::calls(self.app, &mut db, space).await?.into_iter().filter(|person| voices.contains(&person.channel)).map(Change::VoiceJoined));
        }

        if recount_all {
            recount.extend(following.counts.keys().copied());
        }
        let (mut wanted, mut counted) = (Vec::new(), BTreeSet::new());
        let (at, by) = events.last().map_or((0, String::new()), |entry| (entry.event.at, entry.event.by.clone()));
        for entry in events {
            match &entry.change {
                Some(Change::ChannelChanged(_) | Change::ChannelDeleted { .. }) => continue,
                Some(Change::MessageNew(message)) => {
                    if let Some((channel, counts)) = entry.event.channel.and_then(|id| Some((id, following.counts.get_mut(&id)?))) {
                        counts.last = message.n;
                        if message.by != self.who.name && message.n > counts.read {
                            counts.unread = (counts.unread + 1).min(100);
                            if message.mentions.is_for(&self.who.name, &following.me.roles) {
                                counts.mentions = (counts.mentions + 1).min(100);
                            }
                        }
                        counted.insert(channel);
                    }
                }
                // An edit can add a mention or take one away.
                Some(Change::MessageEdited(message)) => recount.extend(entry.event.channel.filter(|channel| {
                    following.counts.get(channel).is_some_and(|counts| message.n > counts.read && (counts.mentions > 0 || message.mentions.is_for(&self.who.name, &following.me.roles)))
                })),
                Some(Change::MessageDeleted { .. }) => recount.extend(entry.event.channel.filter(|channel| following.counts.contains_key(channel))),
                _ => {}
            }
            let hidden = entry.change.as_ref().and_then(Change::call).is_some_and(|channel| !following.counts.contains_key(&channel));
            if !hidden && entry.event.kind != SILENT && entry.event.channel.is_none_or(|channel| following.open.contains(&channel)) {
                wanted.push(entry);
            }
        }
        wanted.extend(now_there.into_iter().map(|change| {
            let (kind, data) = change.parts();
            Arc::new(Entry { event: Event { n: to, at, by: by.clone(), channel: None, kind, data }, change: Some(change), shapes: false })
        }));
        let mut counts = BTreeMap::new();
        for channel in recount {
            counts.extend(self.recount(channel).await?);
        }
        let Some(following) = self.spaces.get(&space) else { return Ok(()) };
        for channel in counted {
            counts.extend(following.counts.get(&channel).map(|now| (channel, *now)));
        }
        self.batch(log, epoch, from, to, wanted, counts).await
    }

    /// Sends the events of a range, `from` being the last number the app has, in as many frames as it takes.
    async fn batch(&mut self, log: LogId, epoch: i32, from: i64, to: i64, events: Vec<Arc<Entry>>, counts: BTreeMap<Id, Counts>) -> Going {
        let (mut start, mut size, mut part) = (from + 1, 0, Vec::new());
        for entry in events {
            let weight = 200 + match &entry.change {
                Some(Change::MessageNew(message) | Change::MessageEdited(message)) => message.weight(),
                Some(Change::MessageEmbeds { embeds, .. }) => embeds.iter().map(|embed| 1000 + embed.title.len() + embed.description.len() + embed.url.len() + embed.author_url.len()).sum(),
                Some(Change::ChannelChanged(channel)) => channel.topic.len() + channel.rules.len() * 400,
                _ => 0,
            };
            if size + weight > read::FITS {
                let end = entry.event.n - 1;
                self.socket.send(&FromServer::Batch { log, epoch, from: start, to: end, events: std::mem::take(&mut part), counts: BTreeMap::new() }).await?;
                (start, size) = (end + 1, 0);
            }
            size += weight;
            part.push(entry.event.clone());
        }
        self.socket.send(&FromServer::Batch { log, epoch, from: start, to, events: part, counts }).await
    }

    async fn answer(&mut self, frame: FromApp) -> Going {
        let (id, answer) = match frame {
            FromApp::Do { id, action } if is_away(self.app, &self.who, &self.away, &action).await => {
                self.away.waiting.fetch_add(1, Ordering::Relaxed);
                if self.away.line.try_send((id, action)).is_ok() {
                    return Ok(());
                }
                self.away.waiting.fetch_sub(1, Ordering::Relaxed);
                (id, Err(Error::wait(1000)))
            }
            FromApp::Do { id, action } => {
                let read = if let Action::Read { space, channel, n } = action { Some((space, channel, n)) } else { None };
                let done = actions::act(self.app, &self.who, action).await;
                if let (Some((space, channel, n)), Ok(_)) = (read, &done) {
                    let last = self.spaces.get(&space).map_or(0, |following| following.at);
                    here::read(self.app, &self.who, space, channel, n.min(last));
                }
                // What it did is told first, or an app would show it as undone for a moment. What is done in a
                // Space can be in their own log too, such as leaving it.
                if let Ok((log, _)) = &done {
                    self.my_news().await?;
                    if let LogId::Space(space) = log {
                        self.space_news(*space).await?;
                    }
                }
                (id, done.map(|(log, n)| FromServer::Done { id, log, n }))
            }
            // Up to date first: they may have been shut out a moment ago.
            FromApp::Open { id, space, channel, have } => {
                self.space_news(space).await?;
                if self.fetches(channel, i64::MAX, FromApp::Open { id, space, channel, have }).await? {
                    return Ok(());
                }
                let opened = self.open(id, space, channel, have).await;
                if opened.is_ok() && self.wire.looks() {
                    let mut reads = here::reads(self.app, &mut *self.app.db.acquire().await.map_err(Error::from)?, &self.who, space, channel).await?;
                    reads.retain(|(name, _)| !self.apart.contains(name));
                    self.socket.send(&FromServer::Reads { channel, whole: true, reads }).await?;
                }
                (id, opened)
            }
            FromApp::History { id, space, channel, before, after, around } => {
                self.space_news(space).await?;
                let from = around.or(after).unwrap_or(before);
                if self.fetches(channel, from, FromApp::History { id, space, channel, before, after, around }).await? {
                    return Ok(());
                }
                (id, self.history(id, space, channel, before, after, around).await)
            }
            // Others are asked. Nothing else waits for them meanwhile.
            FromApp::Get { id, query: query @ (Query::Find { elsewhere: true, .. } | Query::LinksLook { .. }) } => {
                let Ok(place) = self.away.asked.clone().try_acquire_owned() else {
                    return self.socket.send(&FromServer::Error { id: Some(id), failure: Error::wait(1000).0 }).await;
                };
                let (app, who, done) = (self.app.clone(), self.who.clone(), self.away.done.clone());
                tokio::spawn(async move {
                    let _place = place;
                    let frame = match queries::answer(&app, &who, query).await {
                        Ok(answer) => FromServer::Got { id, answer },
                        Err(error) => FromServer::Error { id: Some(id), failure: error.0 },
                    };
                    let _ = done.send(Done::Told(Box::new(frame))).await;
                });
                return Ok(());
            }
            FromApp::Get { id, query: Query::Faces { names } } => {
                // First, so that nothing changes in between unheard.
                self.wire.look_at(names.iter().take(100).map(|name| self.app.stored_name(name)));
                (id, queries::answer(self.app, &self.who, Query::Faces { names }).await.map(|answer| FromServer::Got { id, answer }))
            }
            FromApp::Get { id, query: query @ Query::Members { space, .. } } => {
                let answer = queries::answer(self.app, &self.who, query).await;
                if answer.is_ok() {
                    self.wire.look_at_all(space);
                }
                (id, answer.map(|answer| FromServer::Got { id, answer }))
            }
            FromApp::Get { id, query } => match peers::route_query(self.app, &query).await {
                Ok(Route::There(peer)) => {
                    let Ok(place) = self.away.asked.clone().try_acquire_owned() else {
                        return self.socket.send(&FromServer::Error { id: Some(id), failure: Error::wait(1000).0 }).await;
                    };
                    let (app, who, done, asking) = (self.app.clone(), self.who.clone(), self.away.done.clone(), self.away.asking.clone());
                    tokio::spawn(async move {
                        let (_place, _one) = (place, asking.acquire().await);
                        let frame = match peers::answer(&app, &peer, &who, query).await {
                            Ok(answer) => FromServer::Got { id, answer },
                            Err(error) => FromServer::Error { id: Some(id), failure: error.0 },
                        };
                        let _ = done.send(Done::Told(Box::new(frame))).await;
                    });
                    return Ok(());
                }
                Ok(Route::Lost) => (id, Err(Code::HomeOffline.into())),
                Err(error) => (id, Err(error)),
                Ok(Route::Here | Route::Unknown) => (id, queries::answer(self.app, &self.who, query).await.map(|answer| FromServer::Got { id, answer })),
            },
            FromApp::Close { channel } => {
                for following in self.spaces.values_mut() {
                    following.open.remove(&channel);
                }
                self.wire.closes(channel);
                return Ok(());
            }
            FromApp::Typing { space, channel, on } => return Ok(self.typing(space, channel, on).await?),
            FromApp::Ping => return self.socket.send(&FromServer::Pong).await,
            FromApp::Use { active, here, notices, channel } => {
                self.wire.attend(Attention { active, here, notices, channel });
                return Ok(());
            }
            FromApp::Shown { message } => {
                self.wire.shown(message);
                return Ok(());
            }
            FromApp::Watch { feed, after } => {
                // It has no answer. One that can't be watched just has no news.
                let read = feed.map_or(Ok(()), |_| self.app.buckets.take(format!("read {}", self.who.account), self.app.config.limits.reads));
                if let Err(error) = async { read?; posts::watch(self.app, &self.wire, &self.who, feed, after).await }.await {
                    tracing::debug!("watching: {error:?}");
                    self.wire.watch(None);
                }
                return Ok(());
            }
            FromApp::WatchStream { stream, after } => {
                // Without an answer too. The first news says how it stands.
                let may = self.app.has_streams() && self.app.buckets.take(format!("read {}", self.who.account), self.app.config.limits.reads).is_ok();
                self.wire.chat(stream.filter(|_| may).map(|stream| (stream, after)));
                return Ok(());
            }
            FromApp::Hello { .. } | FromApp::Unknown => return Ok(()),
        };
        let frame = answer.unwrap_or_else(|error| FromServer::Error { id: Some(id), failure: error.0 });
        self.socket.send(&frame).await
    }

    /// Whether messages before a number have to come from another server first. It is answered when they are here.
    async fn fetches(&mut self, channel: Id, before: i64, frame: FromApp) -> Going<bool> {
        if self.app.peers.none() || !self.spaces.values().any(|following| following.counts.contains_key(&channel)) {
            return Ok(false);
        }
        let mut db = self.app.db.acquire().await.map_err(Error::from)?;
        let Some((from, _)) = peers::held(&mut db, channel).await? else { return Ok(false) };
        let some: i64 = sqlx::query_scalar("select count(*) from (select from messages where channel = $1 and n < $2 and n >= $3 limit $4) few").bind(channel.0).bind(before).bind(from).bind(PAGE).fetch_one(&mut *db).await.map_err(Error::from)?;
        let (id, space) = match &frame {
            FromApp::Open { id, space, .. } | FromApp::History { id, space, .. } => (*id, *space),
            _ => return Ok(false),
        };
        if some >= PAGE {
            return Ok(false);
        }
        let Ok(place) = self.away.asked.clone().try_acquire_owned() else {
            self.socket.send(&FromServer::Error { id: Some(id), failure: Error::wait(1000).0 }).await?;
            return Ok(true);
        };
        let (app, done, asking) = (self.app.clone(), self.away.done.clone(), self.away.asking.clone());
        tokio::spawn(async move {
            let (_place, _one) = (place, asking.acquire().await);
            let why = peers::reach(&app, space, channel, before).await.err();
            let _ = done.send(Done::Ready(Box::new(frame), why)).await;
        });
        Ok(true)
    }

    async fn ready(&mut self, frame: FromApp, why: Option<Error>) -> Going {
        let (id, answer) = match frame {
            FromApp::Open { id, space, channel, have } => {
                self.space_news(space).await?;
                // Opened all the same: what is written from now on comes.
                let opened = self.open(id, space, channel, have).await;
                (id, if let Some(why) = why { Err(why) } else { opened })
            }
            FromApp::History { id, space, channel, before, after, around } => {
                self.space_news(space).await?;
                (id, if let Some(why) = why { Err(why) } else { self.history(id, space, channel, before, after, around).await })
            }
            _ => return Ok(()),
        };
        let frame = answer.unwrap_or_else(|error| FromServer::Error { id: Some(id), failure: error.0 });
        self.socket.send(&frame).await
    }

    async fn open(&mut self, id: u64, space: Id, channel: Id, have: i64) -> Result<FromServer> {
        self.app.buckets.take(format!("read {}", self.who.account), self.app.config.limits.reads)?;
        let open: usize = self.spaces.values().map(|following| following.open.len()).sum();
        let following = self.spaces.get_mut(&space).filter(|following| following.counts.contains_key(&channel)).ok_or(Code::NotFound)?;
        if open >= MAX_OPEN && !following.open.contains(&channel) {
            return Err(Code::TooLarge.into());
        }
        let at = following.at;
        let mut db = self.app.db.acquire().await?;
        // What is read here can be newer than `at`. Those events come again in a batch, which changes nothing.
        let (messages, joined) = read::opened(&mut db, channel, have.clamp(0, at), following.floor).await?;
        // With older ones that aren't here there is a hole before these.
        let joined = joined && peers::held(&mut db, channel).await?.is_none_or(|(from, _)| have + 1 >= from);
        let messages = trimmed(messages, self.who.account);
        let pins: Option<i64> = sqlx::query_scalar("select case when home is null then (select count(*) from messages where channel = $1 and pinned and n > $2 and not deleted) end from spaces where id = $3").bind(channel.0).bind(following.floor).bind(space.0).fetch_one(&mut *db).await?;
        following.open.insert(channel);
        if self.wire.looks() {
            self.wire.opens(Some(channel));
        }
        Ok(FromServer::Opened { id, channel, at, joined, messages, pins })
    }

    async fn history(&mut self, id: u64, space: Id, channel: Id, before: i64, after: Option<i64>, around: Option<i64>) -> Result<FromServer> {
        self.app.buckets.take(format!("read {}", self.who.account), self.app.config.limits.reads)?;
        let floor = self.spaces.get(&space).filter(|following| following.counts.contains_key(&channel)).ok_or(Code::NotFound)?.floor;
        let mut db = self.app.db.acquire().await?;
        let (messages, start, end) = read::history(&mut db, channel, before, after, around, floor).await?;
        let start = start && peers::held(&mut db, channel).await?.is_none();
        Ok(FromServer::History { id, channel, start, end, messages: trimmed(messages, self.who.account) })
    }
}

/// Encrypted messages with only this person's own way in.
fn trimmed(mut messages: Vec<Message>, account: Id) -> Vec<Message> {
    messages.iter_mut().filter_map(|message| message.secret.as_mut()).for_each(|secret| secret.trim_for(account));
    messages
}

/// A log's events after a number, and the number they go up to.
pub async fn after(app: &App, log: LogId, at: i64) -> Result<(Vec<Arc<Entry>>, i64)> {
    if let Some(events) = app.hub.after(log, at) {
        let to = events.last().map_or(at, |entry| entry.event.n);
        return Ok((events, to));
    }
    let mut db = read::still(&app.db).await?;
    let last = read::place(&mut db, log).await?.map_or(at, |place| place.last);
    Ok((read::events(&mut db, log, at, last, false).await?, last))
}

/// The number to go on from, or `None` if the app needs a snapshot.
fn can_catch_up(place: &read::Place, have: Option<Position>) -> Option<i64> {
    let have = have.filter(|have| have.epoch == place.epoch)?.n;
    (have <= place.last && have + 1 >= place.first && place.last - have <= MAX_CATCH_UP).then_some(have)
}
