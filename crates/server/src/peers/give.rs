//! What this server gives to those that follow it: the Spaces their people are in here, as far as those people
//! can see them, and answers to what they ask.
use std::{collections::{BTreeMap, BTreeSet}, sync::Arc, time::Duration};

use axum::{body::{Body, to_bytes}, extract::{State as Of, WebSocketUpgrade, ws::{Message as Frame, WebSocket}}, http::{HeaderMap, StatusCode}, response::{IntoResponse, Response}};
use purrlor_protocol::{Account, Change, Code, Event, FromPeer, FromServer, Here, Id, LogId, MAX_PEER_FRAME, Member, Message, PEER_PAGE, PEER_PROTOCOL, PeerAsk, Permission, Placed, Position, State, ToPeer, decode, encode};
use sqlx::{PgConnection, types::Uuid};
use tokio::time::{Instant, timeout};

use super::{Peer, news, own_calls, people, send, told};
use crate::{App, actions, calendar, error::Result, hub::{Entry, Stop, Wire, Writes}, live, log::now, queries, read::{self, Place, Shape}};

const PING: Duration = Duration::from_secs(25);
const SILENCE: Duration = Duration::from_secs(60);
const HELLO: Duration = Duration::from_secs(10);
const SLOW: Duration = Duration::from_secs(60);
/// A follower that was away for more events than this gets the Space whole.
const CATCH_UP: i64 = 20_000;
/// Members in one frame.
const MEMBERS: i64 = 500;
/// Events in one frame, in bytes.
const FITS: usize = 2 * 1024 * 1024;
/// How much one server may ask: requests each second, and at once.
const ASKS: (f64, f64) = (200.0, 2000.0);

/// `GET /api/v1/peer/live`
pub async fn live(Of(app): Of<App>, headers: HeaderMap, upgrade: WebSocketUpgrade) -> Response {
    let peer = match app.peers.from(&app, "GET", "/api/v1/peer/live", &headers) {
        Ok((peer, digest)) if digest == super::sign::digest(b"") => peer,
        Ok(_) => return crate::Error::from(Code::Forbidden).into_response(),
        Err(error) => return error.into_response(),
    };
    upgrade.max_message_size(MAX_PEER_FRAME).max_frame_size(MAX_PEER_FRAME).on_upgrade(async move |socket| {
        let domain = peer.domain.clone();
        if let Err(Some(error)) = run(app, peer, Socket(socket)).await {
            tracing::warn!("{domain}, which follows this server: {error:?}");
        }
    })
}

struct Socket(WebSocket);

/// Over: hung up, or for a reason.
type Going<T = ()> = std::result::Result<T, Option<crate::Error>>;

impl Socket {
    async fn send(&mut self, frame: &ToPeer) -> Going {
        match timeout(SLOW, self.0.send(Frame::Binary(encode(frame).into()))).await {
            Ok(Ok(())) => Ok(()),
            _ => Err(None),
        }
    }
}

/// Where a follower is in one Space.
struct Given {
    at: i64,
    epoch: i32,
    /// Its people in it.
    people: BTreeMap<Id, Member>,
    /// The channels one of them can see.
    sees: BTreeSet<Id>,
}

struct Giving {
    app: App,
    peer: Arc<Peer>,
    socket: Socket,
    wire: Arc<Wire>,
    spaces: BTreeMap<Id, Given>,
    news: Position,
}

impl Drop for Giving {
    fn drop(&mut self) {
        self.app.hub.disconnect(&self.wire);
    }
}

async fn run(app: App, peer: Arc<Peer>, mut socket: Socket) -> Going {
    let first = match timeout(HELLO, socket.0.recv()).await {
        Ok(Some(Ok(Frame::Binary(bytes)))) => decode(&bytes).unwrap_or(FromPeer::Unknown),
        _ => return Err(None),
    };
    let FromPeer::Hello { protocol, everyone, calls, spaces, news, knows } = first else { return Err(None) };
    if protocol != PEER_PROTOCOL {
        // It is told which one is spoken here, so that it can say why there is no connection.
        tracing::warn!("{} speaks version {protocol} to other servers, and this one {PEER_PROTOCOL}: update the older of the two", peer.domain);
        socket.send(&ToPeer::Welcome { protocol: PEER_PROTOCOL, time: now(), everyone: false, calls: None }).await?;
        return Err(None);
    }
    told(&app, &peer, everyone, calls).await?;
    *super::lock(&peer.knows) = knows;
    // One at a time: a new connection means that the old one is lost.
    app.hub.stop(Stop::Going, |account, _| account == peer.id);
    let wire = app.hub.connect(peer.id, peer.id);
    // It was removed or changed while this began, which `end` couldn't stop yet.
    if !app.peers.find(&peer.domain).is_some_and(|now| Arc::ptr_eq(&now, &peer)) {
        app.hub.disconnect(&wire);
        return Err(None);
    }
    let (mut moved, mut numbered) = (app.peers.moved.subscribe(), app.peers.numbered.subscribe());
    let mut giving = Giving { app, peer, socket, wire, spaces: BTreeMap::new(), news };
    let welcome = ToPeer::Welcome { protocol: PEER_PROTOCOL, time: now(), everyone: giving.peer.everyone, calls: own_calls(&giving.app) };
    giving.socket.send(&welcome).await?;
    giving.wire.look_around();
    giving.list(spaces).await?;
    giving.tell_news().await?;
    let (mut ping, mut heard) = (tokio::time::interval(PING), Instant::now());
    loop {
        if giving.wire.stop.get().is_some() {
            return Err(None);
        }
        tokio::select! {
            frame = giving.socket.0.recv() => match frame {
                Some(Ok(Frame::Close(_)) | Err(_)) | None => return Err(None),
                Some(Ok(_)) => heard = Instant::now(),
            },
            () = giving.wire.news.notified() => {
                for space in giving.spaces.keys().copied().collect::<Vec<_>>() {
                    giving.space_news(space).await?;
                }
                giving.around().await?;
            }
            _ = moved.changed() => giving.list(BTreeMap::new()).await?,
            _ = numbered.changed() => giving.tell_news().await?,
            _ = ping.tick() => {
                if heard.elapsed() > SILENCE {
                    return Err(None);
                }
                if !matches!(timeout(SLOW, giving.socket.0.send(Frame::Ping(Default::default()))).await, Ok(Ok(()))) {
                    return Err(None);
                }
            }
        }
    }
}

/// People of a server who are in a Space here.
async fn theirs(app: &App, db: &mut PgConnection, space: Id, server: &str) -> Result<BTreeMap<Id, Member>> {
    let accounts: Vec<Uuid> = sqlx::query_scalar("select m.account from members m join accounts a on a.id = m.account where m.space = $1 and a.server = $2").bind(space.0).bind(server).fetch_all(&mut *db).await?;
    let mut all = BTreeMap::new();
    for account in accounts {
        if let Some((member, _)) = read::member(app, db, space, Id(account)).await? {
            all.insert(Id(account), member);
        }
    }
    Ok(all)
}

fn union(shape: &Shape, people: &BTreeMap<Id, Member>) -> BTreeSet<Id> {
    people.values().flat_map(|member| shape.visible(member)).collect()
}

/// A Space as a server may know it, whose people can see these channels.
async fn state(app: &App, db: &mut PgConnection, shape: &Shape, server: &str, sees: &BTreeSet<Id>) -> Result<State> {
    let space = shape.space.id;
    let mut calls = read::calls(app, db, space).await?;
    calls.retain(|person| sees.contains(&person.channel));
    Ok(State {
        space: read::space(app, db, space).await?.ok_or(Code::NotFound)?,
        owner: Account { id: shape.space.owner, name: app.who_is(&mut *db, shape.space.owner).await? },
        roles: shape.roles.clone(),
        channels: shape.channels.iter().filter(|channel| sees.contains(&channel.id)).cloned().collect(),
        emotes: read::emotes(&app.config.domain, db, space).await?,
        calls,
        events: calendar::of(db, space, None).await?,
        attending: calendar::attending(db, space, server).await?,
    })
}

impl Giving {
    /// Begins with Spaces its people are in now, and ends with those they aren't in any more.
    async fn list(&mut self, mut have: BTreeMap<Id, Position>) -> Going {
        let ids: Vec<Uuid> = sqlx::query_scalar("select distinct m.space from members m join accounts a on a.id = m.account join spaces s on s.id = m.space where a.server = $1 and s.home is null order by m.space")
            .bind(&self.peer.domain).fetch_all(&self.app.db).await.map_err(crate::Error::from)?;
        let now: BTreeSet<Id> = ids.into_iter().map(Id).collect();
        let gone: Vec<Id> = self.spaces.keys().chain(have.keys()).filter(|space| !now.contains(space)).copied().collect();
        for space in gone {
            self.leave(space).await?;
        }
        for space in now {
            if !self.spaces.contains_key(&space) {
                self.begin(space, have.remove(&space)).await?;
                self.wire.look_again();
            }
        }
        Ok(())
    }

    async fn leave(&mut self, space: Id) -> Going {
        self.app.hub.unfollow(&self.wire, LogId::Space(space));
        self.spaces.remove(&space);
        self.socket.send(&ToPeer::Gone { space }).await
    }

    async fn begin(&mut self, space: Id, have: Option<Position>) -> Going {
        let log = LogId::Space(space);
        self.app.hub.follow(&self.wire, log);
        let app = self.app.clone();
        let mut db = read::still(&app.db).await?;
        let Some(place) = read::place(&mut db, log).await? else { return self.leave(space).await };
        let people = theirs(&app, &mut db, space, &self.peer.domain).await?;
        if people.is_empty() {
            return self.leave(space).await;
        }
        let shape = read::shape(&app, &mut db, space, &place).await?;
        let sees = union(&shape, &people);
        let state = state(&app, &mut db, &shape, &self.peer.domain, &sees).await?;
        let Place { epoch, last, first, .. } = place;
        let from = have.filter(|have| have.epoch == epoch && have.n <= last && have.n + 1 >= first && last - have.n <= CATCH_UP).map(|have| have.n);
        self.spaces.insert(space, Given { at: last, epoch, people, sees });
        if let Some(from) = from {
            // What they could see when they were last here isn't known, so how it is now comes with it.
            let events = read::events(&mut db, log, from, last, false).await?;
            drop(db);
            return self.batch(space, from, last, events, Some((state, &shape))).await;
        }
        self.socket.send(&ToPeer::Whole { space, at: Position { epoch, n: last }, state }).await?;
        let mut after = None;
        loop {
            type Row = (Uuid, i64);
            let since: Vec<Row> = sqlx::query_as("select account, since from members where space = $1 and ($2::uuid is null or account > $2) order by account limit $3").bind(space.0).bind(after.map(|id: Id| id.0)).bind(MEMBERS).fetch_all(&mut *db).await.map_err(crate::Error::from)?;
            let page = read::members(&app, &mut db, space, None, after, MEMBERS).await?;
            let more = page.len() as i64 == MEMBERS;
            after = page.last().map(|(member, _)| member.account);
            let members = page.into_iter().zip(since).map(|((member, changed), (_, since))| Placed { member, since, changed }).collect();
            self.socket.send(&ToPeer::Members { space, members, more }).await?;
            if !more {
                break;
            }
        }
        drop(db);
        // How they are shown, which isn't in the Space.
        for part in news::of_space(&app, space).await? {
            let news = news::items(&app, &self.peer, &part).await?;
            self.socket.send(&ToPeer::News { at: Position { epoch: 0, n: 0 }, news }).await?;
        }
        Ok(())
    }

    /// How people are, but not its own: those it knows.
    async fn around(&mut self) -> Going {
        let around = self.wire.arounds();
        let people = if around.whole { self.app.here.among(&self.spaces.keys().copied().collect()) } else { around.people.into_values().collect() };
        let people: Vec<Here> = people.into_iter().filter(|here| !self.peer.owns(&here.name)).collect();
        for part in people.chunks(500) {
            self.socket.send(&ToPeer::Here { people: part.to_vec() }).await?;
        }
        let sees = |spaces: &BTreeMap<Id, Given>, space: Id, channel: Id| spaces.get(&space).is_some_and(|given| given.sees.contains(&channel));
        for (space, Writes { channel, name, words, on }) in around.writes.into_values() {
            if sees(&self.spaces, space, channel) && !self.peer.owns(&name) {
                self.socket.send(&ToPeer::Typing { space, channel, name, words, on }).await?;
            }
        }
        for (channel, (space, reads)) in around.reads {
            let reads: Vec<(String, i64)> = reads.into_iter().filter(|(name, _)| !self.peer.owns(name)).collect();
            if sees(&self.spaces, space, channel) && !reads.is_empty() {
                self.socket.send(&ToPeer::Reads { space, channel, reads }).await?;
            }
        }
        Ok(())
    }

    async fn space_news(&mut self, space: Id) -> Going {
        let log = LogId::Space(space);
        let Some(there) = self.spaces.get(&space) else { return Ok(()) };
        let from = there.at;
        let (events, to) = live::after(&self.app, log, from).await?;
        if to == from {
            return Ok(());
        }
        // Whether one of theirs may see something else after this.
        let changes = events.iter().any(|entry| entry.shapes || match &entry.change {
            Some(Change::MemberJoined(member) | Change::MemberChanged(member)) => self.peer.owns(&member.name),
            Some(Change::MemberLeft { account }) => there.people.contains_key(account),
            _ => false,
        });
        if !changes {
            if let Some(there) = self.spaces.get_mut(&space) {
                there.at = to;
            }
            return self.batch(space, from, to, events, None).await;
        }
        // All of it as of one moment, which may be further on.
        let app = self.app.clone();
        let mut db = read::still(&app.db).await?;
        // Deleted: `list` says so.
        let Some(place) = read::place(&mut db, log).await? else { return Ok(()) };
        let events = read::events(&mut db, log, from, place.last, false).await?;
        let people = theirs(&app, &mut db, space, &self.peer.domain).await?;
        let shape = read::shape(&app, &mut db, space, &place).await?;
        let sees = union(&shape, &people);
        let state = state(&app, &mut db, &shape, &self.peer.domain, &sees).await?;
        drop(db);
        // With nobody of theirs left they still hear of that, and of nothing in a channel.
        self.spaces.insert(space, Given { at: place.last, epoch: place.epoch, people, sees });
        self.batch(space, from, place.last, events, Some((state, &shape))).await
    }

    /// Sends a range of events in as many frames as it takes, each as far as this server may know it.
    async fn batch(&mut self, space: Id, mut from: i64, to: i64, events: Vec<Arc<Entry>>, state: Option<(State, &Arc<Shape>)>) -> Going {
        let Some(there) = self.spaces.get(&space) else { return Ok(()) };
        let (epoch, sees) = (there.epoch, there.sees.clone());
        let people: BTreeSet<Id> = there.people.keys().copied().collect();
        let (mut state, shape) = state.map_or((None, None), |(state, shape)| (Some(state), Some(shape)));
        let (mut part, mut size) = (Vec::new(), 0);
        for entry in events {
            let Some(event) = meant(&entry, &sees, &people, shape.map(|shape| &**shape)) else { continue };
            let weight = 300 + match &entry.change {
                Some(Change::MessageNew(message) | Change::MessageEdited(message)) => message.weight(),
                Some(_) => encode(&event.data).len(),
                None => 0,
            };
            if size + weight > FITS && !part.is_empty() {
                let end = event.n - 1;
                self.socket.send(&ToPeer::Batch { space, epoch, from: from + 1, to: end, events: std::mem::take(&mut part), state: state.take() }).await?;
                (from, size) = (end, 0);
            }
            size += weight;
            part.push(event);
        }
        self.socket.send(&ToPeer::Batch { space, epoch, from: from + 1, to, events: part, state }).await
    }

    async fn tell_news(&mut self) -> Going {
        let app = self.app.clone();
        let mine: i32 = sqlx::query_scalar("select epoch from settings").fetch_one(&app.db).await.map_err(crate::Error::from)?;
        // Once both sides want everyone's posts it is another list, with what was public before in it.
        let mine = 2 * mine + i32::from(self.peer.shares());
        if self.news.epoch != mine {
            // Where the list is goes first: what comes after that is told again, which does nothing.
            let n: i64 = sqlx::query_scalar("select coalesce(max(n), 0) from news").fetch_one(&app.db).await.map_err(crate::Error::from)?;
            for part in news::all(&app, &self.peer).await? {
                let news = news::items(&app, &self.peer, &part).await?;
                self.socket.send(&ToPeer::News { at: Position { epoch: 0, n: 0 }, news }).await?;
            }
            self.news = Position { epoch: mine, n };
            self.socket.send(&ToPeer::News { at: self.news, news: Vec::new() }).await?;
        }
        loop {
            let rows: Vec<(i64, String, Uuid)> = sqlx::query_as("select n, what, about from news where n > $1 order by n limit $2").bind(self.news.n).bind(news::PART as i64).fetch_all(&app.db).await.map_err(crate::Error::from)?;
            let Some((last, ..)) = rows.last() else { return Ok(()) };
            let at = Position { epoch: mine, n: *last };
            let part: Vec<(String, Id)> = rows.into_iter().map(|(_, what, about)| (what, Id(about))).collect();
            let news = news::items(&app, &self.peer, &part).await?;
            self.socket.send(&ToPeer::News { at, news }).await?;
            self.news = at;
        }
    }
}

/// An event as a server may know it, or `None` for one it may not.
fn meant(entry: &Entry, sees: &BTreeSet<Id>, people: &BTreeSet<Id>, shape: Option<&Shape>) -> Option<Event> {
    let change = entry.change.as_ref()?;
    if entry.event.channel.or(change.call()).is_some_and(|channel| !sees.contains(&channel)) {
        return None;
    }
    let with = |change: Change| {
        let (kind, data) = change.parts();
        Event { kind, data, ..entry.event.clone() }
    };
    Some(match change {
        // A channel that is hidden now, or was then: only how it is now counts, and that they can see it.
        Change::ChannelChanged(channel) => with(Change::ChannelChanged(shape?.channels.iter().find(|now| now.id == channel.id && sees.contains(&now.id))?.clone())),
        Change::ChannelDeleted { .. } => return None,
        Change::MessageNew(message) if message.secret.is_some() => with(Change::MessageNew(sealed_for(message.clone(), people))),
        Change::MessageEdited(message) if message.secret.is_some() => with(Change::MessageEdited(sealed_for(message.clone(), people))),
        _ => entry.event.clone(),
    })
}

/// An encrypted message with only the ways in for these people.
fn sealed_for(mut message: Message, people: &BTreeSet<Id>) -> Message {
    if let Some(secret) = &mut message.secret {
        secret.seals.retain(|seal| people.contains(&seal.account));
    }
    message
}

/// `POST /api/v1/peer/ask`
pub async fn ask(Of(app): Of<App>, headers: HeaderMap, body: Body) -> Response {
    // Who asks comes first: a stranger's megabytes aren't even read.
    let Ok((peer, digest)) = app.peers.from(&app, "POST", "/api/v1/peer/ask", &headers) else { return StatusCode::FORBIDDEN.into_response() };
    let Ok(body) = to_bytes(body, MAX_PEER_FRAME).await else { return StatusCode::PAYLOAD_TOO_LARGE.into_response() };
    if digest != super::sign::digest(&body) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let answer = match app.buckets.take(format!("peer {}", peer.id), ASKS) {
        Ok(()) => answered(&app, &peer, decode(&body).unwrap_or(PeerAsk::Unknown)).await,
        Err(error) => Err(error),
    };
    let frame = answer.unwrap_or_else(|error| FromServer::Error { id: None, failure: error.0 });
    encode(&frame).into_response()
}

async fn answered(app: &App, peer: &Arc<Peer>, ask: PeerAsk) -> Result<FromServer> {
    match ask {
        PeerAsk::Do { by, session, action, known } => {
            let who = people::stand_in(app, peer, &by, session).await?;
            let here = match send::route(app, &who, &action).await? {
                send::Route::Here => true,
                // A post that isn't anywhere: gone, so that deleting it again is answered as here.
                send::Route::Unknown => action.post().is_some(),
                _ => false,
            };
            if !send::may_come(&action) || !here {
                return Err(Code::NotFound.into());
            }
            super::files::receive(app, peer, &who, &known, &action.media()).await?;
            send::ready(app, &who, &action).await?;
            let (log, n) = actions::act(app, &who, action).await?;
            Ok(FromServer::Done { id: 0, log, n })
        }
        PeerAsk::Get { by, session, query } => {
            let who = people::stand_in(app, peer, &by, session).await?;
            if !send::may_ask(&query) || !matches!(send::route_query(app, &query).await?, send::Route::Here) {
                return Err(Code::NotFound.into());
            }
            let mut answer = queries::answer(app, &who, query).await?;
            news::lent(app, peer, &mut answer).await?;
            Ok(FromServer::Got { id: 0, answer })
        }
        PeerAsk::Before { space, channel, before } => before_that(app, peer, space, channel, before).await,
        PeerAsk::Keys { accounts, claim } => Ok(FromServer::Got { id: 0, answer: people::own_keys(app, peer, &accounts, claim).await? }),
        PeerAsk::Find { text } => Ok(FromServer::Got { id: 0, answer: people::find_for(app, peer, &text).await? }),
        PeerAsk::Spaces { text, skip } => Ok(FromServer::Got { id: 0, answer: people::spaces_for(app, peer, &text, skip).await? }),
        PeerAsk::Faces { names } => Ok(FromServer::Got { id: 0, answer: people::faces_for(app, peer, &names).await? }),
        PeerAsk::Comment { post, comment } => Ok(FromServer::Got { id: 0, answer: news::lend_comment(app, peer, post, comment).await? }),
        PeerAsk::Directory { known } => Ok(FromServer::Got { id: 0, answer: crate::directory::answer_for(app, &known).await? }),
        PeerAsk::Tell { told } => {
            send::heard(app, peer, told).await?;
            Ok(FromServer::Pong)
        }
        PeerAsk::Unknown => Err(Code::BadRequest.into()),
    }
}

/// A page of a channel that one of their people can see, newest first.
async fn before_that(app: &App, peer: &Peer, space: Id, channel: Id, before: i64) -> Result<FromServer> {
    let mut db = read::still(&app.db).await?;
    let ours: bool = sqlx::query_scalar("select exists (select from spaces where id = $1 and home is null)").bind(space.0).fetch_one(&mut *db).await?;
    let place = read::place(&mut db, LogId::Space(space)).await?.filter(|_| ours).ok_or(Code::NotFound)?;
    let people = theirs(app, &mut db, space, &peer.domain).await?;
    let shape = read::shape(app, &mut db, space, &place).await?;
    let sees = people.values().any(|member| shape.space.standing(&shape.roles, member).can(Permission::ChannelSee, shape.channels.iter().find(|each| each.id == channel).map(|channel| channel.rules.as_slice()), 0));
    if !sees || !shape.channels.iter().any(|each| each.id == channel) {
        return Err(Code::NotFound.into());
    }
    // In a DM what was written before the first of them came is nobody's there.
    let mut floor = i64::MAX;
    for account in people.keys() {
        floor = floor.min(read::floor(&mut db, &shape.space, *account).await?);
    }
    let (messages, start) = read::page_before(&mut db, channel, before, floor, PEER_PAGE).await?;
    let people = people.keys().copied().collect();
    Ok(FromServer::History { id: 0, channel, start, end: false, messages: messages.into_iter().map(|message| sealed_for(message, &people)).collect() })
}
