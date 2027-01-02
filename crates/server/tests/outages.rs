//! Milestone 4's gate: three servers that all know each other, with people on each who go on doing things while the
//! lines between them break in every way and the servers restart. Once the lines are whole again, every copy is as
//! the original, and everyone was told the truth.
//!
//! `OUTAGES_SECONDS` sets how long things go wrong (20), `OUTAGES_SEED` the dice. A seed gives the same choices,
//! and not the same moments, so a failure may take a few runs to come back. `TEST_LOG=1` shows the servers' logs, `OUTAGES_TRACE=1` each thing that was
//! done.
#![allow(clippy::unwrap_used)]
// The three servers, and who is on which, are told apart by their numbers.
#![allow(clippy::needless_range_loop)]
mod common;

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::{Arc, Mutex, atomic::{AtomicBool, AtomicU32, Ordering::Relaxed}},
    time::{Duration, Instant},
};

use common::{Server, peers::*, proxy::Proxy, server_called};
use futures_util::{SinkExt, StreamExt};
use purrlor_core::{Client, Options, Store};
use purrlor_protocol::*;
use purrlor_server::{add_peer, ask_about};
use rand::{RngExt, SeedableRng, rngs::StdRng};
use sqlx::{PgPool, types::Uuid};
use tokio::time::{sleep, timeout};
use tokio_tungstenite::tungstenite;

const DOMAINS: [&str; 3] = ["purr.example", "meow.example", "woof.example"];
/// Two on each server. The first of each two has a Space and is followed by everyone.
const NAMES: [&str; 6] = ["mochi", "tofu", "luna", "pepper", "biscuit", "nori"];
/// After the lines are whole again, everything has to be in step this soon.
const SETTLES: Duration = Duration::from_secs(45);

fn home_of(person: usize) -> usize {
    person / 2
}

fn pick<T: Clone>(random: &mut StdRng, from: &[T]) -> Option<T> {
    (!from.is_empty()).then(|| from[random.random_range(0..from.len())].clone())
}

/// What came of something someone did.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Told {
    Done,
    /// Refused, and nothing of it was ever on the way: it isn't there.
    No,
    /// Refused after an answer was lost: it may have been done all the same, the first time. Either is right, and
    /// every server has to agree on which.
    Maybe,
}

#[derive(Clone)]
struct Place {
    id: Id,
    /// Which server, and whose it is.
    home: usize,
    owner: usize,
    channels: Vec<Id>,
    role: Id,
}

#[derive(Clone)]
struct Said {
    channel: Id,
    by: usize,
    text: String,
    created: Told,
    /// An edit or a deletion that may or may not have been done.
    unsure: bool,
    deleted: bool,
}

#[derive(Clone)]
struct Posted {
    by: usize,
    audience: Audience,
    text: String,
    created: Told,
    unsure: bool,
    deleted: bool,
    /// Who it is for was changed, which takes copies away and brings them back.
    moved: bool,
}

#[derive(Clone)]
struct Commented {
    post: Id,
    by: usize,
    created: Told,
    /// Whose comment this one answers.
    to: Option<usize>,
    deleted: bool,
}

#[derive(Default)]
struct World {
    places: Vec<Place>,
    /// DMs: the Space, its channel and who is in it.
    dms: Vec<(Id, Id, Vec<usize>)>,
    messages: BTreeMap<Id, Said>,
    posts: BTreeMap<Id, Posted>,
    comments: BTreeMap<Id, Commented>,
    /// What each last chose, where that is known.
    likes: BTreeMap<(Id, usize), Option<bool>>,
    gone_channels: BTreeSet<Id>,
}

struct Who {
    id: Id,
    name: String,
    token: String,
    session: Id,
    keys: Option<(AccountKeys, Device)>,
}

struct Run {
    who: Vec<Who>,
    /// Where apps reach each server. Restarts don't change it.
    addresses: Vec<String>,
    world: Mutex<World>,
    /// The lines are whole again: finish what is under way.
    over: AtomicBool,
    done: AtomicU32,
    retried: AtomicU32,
    refused: AtomicU32,
}

/// One person's app, which does one thing at a time and goes on until it knows what came of it.
struct Actor {
    run: Arc<Run>,
    me: usize,
    live: Option<common::Live>,
    next: u64,
    random: StdRng,
}

impl Actor {
    async fn connect(&mut self) -> bool {
        if self.live.is_some() {
            return true;
        }
        let address = format!("ws://{}/api/v1/live", self.run.addresses[home_of(self.me)]);
        let Ok((socket, _)) = tokio_tungstenite::connect_async(address).await else { return false };
        let hello = FromApp::Hello { protocol: PROTOCOL, app: "test".into(), token: Some(self.run.who[self.me].token.clone()), features: vec![], logs: Default::default() };
        let mut live = common::Live::over(socket);
        if live.socket.send(tungstenite::Message::binary(encode(&hello))).await.is_err() {
            return false;
        }
        self.live = Some(live);
        true
    }

    /// Sends a frame and waits for its answer. `None` if the connection went first.
    async fn request(&mut self, make: impl FnOnce(u64) -> FromApp) -> Option<FromServer> {
        if !self.connect().await {
            return None;
        }
        self.next += 1;
        let mine = self.next;
        let frame = make(mine);
        let live = self.live.as_mut()?;
        let answered = timeout(Duration::from_secs(40), async {
            live.socket.send(tungstenite::Message::binary(encode(&frame))).await.ok()?;
            loop {
                let tungstenite::Message::Binary(bytes) = live.socket.next().await?.ok()? else { continue };
                let frame: FromServer = decode(&bytes).unwrap();
                match &frame {
                    FromServer::Done { id, .. } | FromServer::Got { id, .. } | FromServer::Opened { id, .. } | FromServer::History { id, .. } | FromServer::Error { id: Some(id), .. } if *id == mine => return Some(frame),
                    FromServer::Going { .. } => return None,
                    _ => {}
                }
            }
        })
        .await
        .expect("an answer in time");
        if answered.is_none() {
            self.live = None;
        }
        answered
    }

    /// Does something the way the app does: what may pass is tried again, and the rest is the answer.
    async fn tell(&mut self, action: Action) -> Told {
        let (begun, mut lost, mut over) = (Instant::now(), false, None);
        loop {
            let asked = action.clone();
            match self.request(|id| FromApp::Do { id, action: asked }).await {
                Some(FromServer::Done { log, n, .. }) => {
                    if std::env::var_os("OUTAGES_TRACE").is_some() {
                        println!("did {} {log} {n} lost={lost} {action:?}", NAMES[self.me]);
                    }
                    self.run.done.fetch_add(1, Relaxed);
                    return Told::Done;
                }
                Some(FromServer::Error { failure, .. }) if failure.code.may_pass() => {
                    assert!(matches!(failure.code, Code::HomeOffline | Code::SlowDown), "{action:?}: {:?}", failure.code);
                    lost = true;
                }
                Some(FromServer::Error { failure, .. }) => {
                    self.run.refused.fetch_add(1, Relaxed);
                    // Doing the same again is never at odds with having done it.
                    assert!(!(lost && failure.code == Code::Conflict && matches!(action, Action::MessageSend { secret: None, .. } | Action::PostCreate { .. } | Action::CommentCreate { .. })), "{action:?} again: {:?}", failure.code);
                    return if lost { Told::Maybe } else { Told::No };
                }
                Some(other) => panic!("{other:?}"),
                None => lost = true,
            }
            self.run.retried.fetch_add(1, Relaxed);
            if self.run.over.load(Relaxed) {
                let since: Instant = *over.get_or_insert_with(Instant::now);
                assert!(since.elapsed() < SETTLES, "{action:?} of {} still can't be done, {:?} after it was first tried", NAMES[self.me], begun.elapsed());
            }
            sleep(Duration::from_millis(self.random.random_range(20..200))).await;
        }
    }

    async fn get(&mut self, query: Query) -> Option<Answer> {
        match self.request(|id| FromApp::Get { id, query }).await? {
            FromServer::Got { answer, .. } => Some(answer),
            FromServer::Error { failure, .. } => {
                assert!(failure.code != Code::ServerError, "a query: {:?}", failure);
                None
            }
            other => panic!("{other:?}"),
        }
    }

    fn places(&self) -> Vec<Place> {
        self.run.world.lock().unwrap().places.clone()
    }

    fn some_place(&mut self) -> Option<Place> {
        let places = self.places();
        pick(&mut self.random, &places)
    }

    async fn say(&mut self) {
        let Some(place) = self.some_place() else { return };
        let Some(channel) = pick(&mut self.random, &place.channels) else { return };
        let message = Id::new();
        // Their words, so that a copy can be told from what it is a copy of.
        let text = format!("{} says {}", NAMES[self.me], self.random.random_range(0..1_000_000));
        let text = if self.random.random_range(0..5) == 0 { format!("{text} @{}:{}", NAMES[(self.me + 2) % 6], DOMAINS[home_of((self.me + 2) % 6)]) } else { text };
        let created = self.tell(Action::MessageSend { space: place.id, channel, message, text: text.clone(), reply: None, thread: None, poll: None, files: vec![], secret: None, nsfw: false }).await;
        self.run.world.lock().unwrap().messages.insert(message, Said { channel, by: self.me, text, created, unsure: false, deleted: false });
    }

    /// One of the messages that is there, of someone's choosing.
    fn some_message(&mut self, mine: bool) -> Option<(Id, Id, Id)> {
        let world = self.run.world.lock().unwrap();
        let all: Vec<(Id, Id, Id)> = world.messages.iter().rev().filter(|(_, said)| said.created == Told::Done && !said.deleted && (said.by == self.me) == mine)
            .filter_map(|(id, said)| Some((world.places.iter().find(|place| place.channels.contains(&said.channel) && (mine || place.owner == self.me))?.id, said.channel, *id))).take(12).collect();
        drop(world);
        pick(&mut self.random, &all)
    }

    async fn edit(&mut self) {
        let Some((space, channel, message)) = self.some_message(true) else { return };
        let text = format!("{} thought again {}", NAMES[self.me], self.random.random_range(0..1_000_000));
        let told = self.tell(Action::MessageEdit { space, channel, message, text: text.clone(), secret: None }).await;
        let mut world = self.run.world.lock().unwrap();
        let said = world.messages.get_mut(&message).unwrap();
        match told {
            Told::Done => said.text = text,
            Told::Maybe => said.unsure = true,
            Told::No => {}
        }
    }

    /// Everything else one can do to a message: also in its thread.
    async fn mark(&mut self) {
        let what = self.random.random_range(0..10);
        let votes = (4..6).contains(&what);
        let found = {
            let world = self.run.world.lock().unwrap();
            let all: Vec<(Id, Id, Id)> = world.messages.iter().rev().filter(|(_, said)| said.created == Told::Done && !said.deleted && (!votes || said.text.contains(" asks ")))
                .filter_map(|(id, said)| Some((world.places.iter().find(|place| place.channels.contains(&said.channel))?.id, said.channel, *id))).take(12).collect();
            pick(&mut self.random, &all)
        };
        let Some((space, channel, message)) = found else { return };
        let (on, n) = (self.random.random_range(0..3) > 0, self.random.random_range(0..1_000_000));
        let (thread, poll, about) = match what {
            0..3 => {
                self.tell(Action::MessageReact { space, channel, message, what: ["❤️", "👍"][n % 2].into(), on }).await;
                return;
            }
            3 => {
                self.tell(Action::MessagePin { space, channel, message, pinned: on }).await;
                return;
            }
            4..6 => {
                self.tell(Action::PollVote { space, channel, message, options: if on { vec![n as u32 % 3] } else { vec![] } }).await;
                if n % 8 == 0 {
                    self.tell(Action::PollEnd { space, channel, message }).await;
                }
                return;
            }
            6 => {
                self.tell(Action::MemberNick { space, account: self.run.who[self.me].id, nick: if on { format!("Nick {n}") } else { String::new() } }).await;
                return;
            }
            7..9 => (Some(message), None, "answers"),
            _ => (None, Some(Box::new(Poll { options: vec!["Tuna".into(), "Salmon".into(), "Both".into()], most: 1, hidden: false, ended: false, votes: vec![] })), "asks"),
        };
        let (message, text) = (Id::new(), format!("{} {about} {n}", NAMES[self.me]));
        let created = self.tell(Action::MessageSend { space, channel, message, text: text.clone(), reply: None, thread, poll, files: vec![], secret: None, nsfw: false }).await;
        self.run.world.lock().unwrap().messages.insert(message, Said { channel, by: self.me, text, created, unsure: false, deleted: false });
    }

    /// Their own, or in their Space anyone's.
    async fn delete(&mut self) {
        let mine = self.random.random_range(0..3) > 0;
        let Some((space, channel, message)) = self.some_message(mine) else { return };
        let told = self.tell(Action::MessageDelete { space, channel, message }).await;
        let mut world = self.run.world.lock().unwrap();
        let said = world.messages.get_mut(&message).unwrap();
        match told {
            Told::Done => said.deleted = true,
            Told::Maybe => said.unsure = true,
            Told::No => {}
        }
    }

    /// Something whoever has a Space does to it.
    async fn run_space(&mut self) {
        let Some(place) = self.places().into_iter().find(|place| place.owner == self.me) else { return };
        let other = (self.me + self.random.random_range(1..6)) % 6;
        let (account, space, role) = (self.run.who[other].id, place.id, place.role);
        let n = self.random.random_range(0..10_000);
        match self.random.random_range(0..10) {
            0 => drop(self.tell(Action::SpaceChange { space, name: Some(format!("Space {n}")), description: Some(format!("about {n}")), public: None, icon: None }).await),
            1 => {
                let Some(channel) = pick(&mut self.random, &place.channels) else { return };
                self.tell(Action::ChannelChange { space, channel, name: Some(format!("c{n}")), topic: Some(format!("topic {n}")), slowmode: None, nsfw: None, no_players: None, icon: None }).await;
            }
            2 if place.channels.len() < 4 => {
                let channel = Id::new();
                let see = Permissions::from([Permission::ChannelSee]);
                let rules = if self.random.random_range(0..2) == 0 { vec![] } else { vec![Rule { role: space, allow: Permissions::default(), deny: see.clone() }, Rule { role, allow: see, deny: Permissions::default() }] };
                if self.tell(Action::ChannelCreate { space, channel, name: format!("new {n}"), kind: Kind::Text, parent: None, rules }).await != Told::No {
                    self.run.world.lock().unwrap().places.iter_mut().find(|there| there.id == space).unwrap().channels.push(channel);
                }
            }
            // Never the first two: one everyone is in, and one only for the role.
            3 if place.channels.len() > 2 => {
                let channel = place.channels[place.channels.len() - 1];
                if self.tell(Action::ChannelDelete { space, channel }).await != Told::No {
                    let mut world = self.run.world.lock().unwrap();
                    world.gone_channels.insert(channel);
                    world.places.iter_mut().find(|there| there.id == space).unwrap().channels.retain(|there| *there != channel);
                }
            }
            4 | 5 => {
                let has = self.random.random_range(0..2) == 0;
                self.tell(Action::MemberRole { space, account, role, has }).await;
            }
            6 => {
                let permission = Permissions::from([Permission::MessagePin]);
                let (add, remove) = if self.random.random_range(0..2) == 0 { (permission, Permissions::default()) } else { (Permissions::default(), permission) };
                self.tell(Action::RoleChange { space, role, name: Some(format!("Mods {n}")), color: None, add, remove }).await;
            }
            7 | 8 => drop(self.tell(Action::MemberKick { space, account, reason: String::new() }).await),
            _ => {
                let (spare, name) = (Id::new(), format!("spare {n}"));
                if self.tell(Action::RoleCreate { space, role: spare, name, color: String::new(), can: Permissions::default() }).await == Told::Done {
                    self.tell(Action::MemberRole { space, account, role: spare, has: true }).await;
                    self.tell(Action::RoleDelete { space, role: spare }).await;
                }
            }
        }
    }

    /// Someone comes back, or leaves.
    async fn come_and_go(&mut self) {
        let others: Vec<Place> = self.places().into_iter().filter(|place| place.owner != self.me).collect();
        let Some(place) = pick(&mut self.random, &others) else { return };
        if self.random.random_range(0..3) == 0 {
            self.tell(Action::SpaceLeave { space: place.id }).await;
            // Some come back at once.
            if self.random.random_range(0..2) == 0 {
                return;
            }
        }
        let server = (place.home != home_of(self.me)).then(|| DOMAINS[place.home].to_owned());
        self.tell(Action::SpaceJoin { space: place.id, invite: None, server }).await;
    }

    async fn post(&mut self) {
        let audience = match self.random.random_range(0..6) {
            0 | 1 => Audience::Followers,
            2 => match self.some_place() {
                Some(place) => Audience::Space(place.id),
                None => return,
            },
            _ => Audience::Public,
        };
        // In a Space of another server the post lives there.
        let post = Id::new();
        let text = format!("{} posts {}", NAMES[self.me], self.random.random_range(0..1_000_000));
        let created = self.tell(make(post, audience, &text)).await;
        self.run.world.lock().unwrap().posts.insert(post, Posted { by: self.me, audience, text, created, unsure: false, deleted: false, moved: false });
    }

    async fn change_post(&mut self) {
        let mine: Vec<(Id, Posted)> = self.run.world.lock().unwrap().posts.iter().filter(|(_, posted)| posted.by == self.me && posted.created == Told::Done && !posted.deleted).map(|(id, posted)| (*id, posted.clone())).collect();
        let Some((post, posted)) = pick(&mut self.random, &mine) else { return };
        let (mut text, mut audience) = (None, None);
        let told = match self.random.random_range(0..5) {
            0 => self.tell(Action::PostDelete { post }).await,
            1 if !matches!(posted.audience, Audience::Space(_)) => {
                let new = pick(&mut self.random, &[Audience::Public, Audience::Followers, Audience::OnlyMe]).unwrap();
                audience = Some(new);
                self.tell(Action::PostAudience { post, audience: new }).await
            }
            _ => {
                let new = format!("{} rewrote {}", NAMES[self.me], self.random.random_range(0..1_000_000));
                text = Some(new.clone());
                self.tell(Action::PostEdit { post, text: new, video: None }).await
            }
        };
        let mut world = self.run.world.lock().unwrap();
        let there = world.posts.get_mut(&post).unwrap();
        there.moved |= audience.is_some() && told != Told::No;
        match told {
            Told::Done => match (text, audience) {
                (Some(text), _) => there.text = text,
                (_, Some(audience)) => there.audience = audience,
                _ => there.deleted = true,
            },
            Told::Maybe => there.unsure = true,
            Told::No => {}
        }
    }

    /// Looks at a feed of someone or something, which is how posts of elsewhere turn up, and does something with one.
    async fn answer_a_post(&mut self) {
        let feed = if self.random.random_range(0..3) == 0 {
            match self.some_place() {
                Some(place) => Feed::Space(place.id),
                None => return,
            }
        } else {
            Feed::Person(self.run.who[self.random.random_range(0..6)].id)
        };
        let Some(Answer::Feed { posts, .. }) = self.get(Query::Feed { feed, before: None, files: false, videos: false, mine: false }).await else { return };
        let Some(post) = pick(&mut self.random, &posts) else { return };
        let post = post.id;
        match self.random.random_range(0..6) {
            0 | 1 => {
                let liked = self.random.random_range(0..3) > 0;
                let told = self.tell(Action::PostLike { post, liked }).await;
                let mut world = self.run.world.lock().unwrap();
                match told {
                    Told::Done => drop(world.likes.insert((post, self.me), Some(liked))),
                    Told::Maybe => drop(world.likes.insert((post, self.me), None)),
                    Told::No => {}
                }
            }
            5 => {
                let mine: Vec<(Id, Id)> = self.run.world.lock().unwrap().comments.iter().filter(|(_, comment)| comment.by == self.me && !comment.deleted).map(|(id, comment)| (*id, comment.post)).collect();
                let Some((comment, post)) = pick(&mut self.random, &mine) else { return };
                let told = self.tell(Action::CommentDelete { post, comment }).await;
                let mut world = self.run.world.lock().unwrap();
                let there = world.comments.get_mut(&comment).unwrap();
                match told {
                    Told::Done => there.deleted = true,
                    Told::Maybe => there.created = Told::Maybe,
                    Told::No => {}
                }
            }
            _ => {
                let Some(Answer::Post { comments, .. }) = self.get(Query::Post { post }).await else { return };
                let answered = pick(&mut self.random, &comments).filter(|_| self.random.random_range(0..2) == 0);
                let to = answered.as_ref().and_then(|answered| self.run.who.iter().position(|who| who.id == answered.by.account));
                let comment = Id::new();
                let text = format!("{} answers {}", NAMES[self.me], self.random.random_range(0..1_000_000));
                let created = self.tell(Action::CommentCreate { post, comment, text, reply: answered.map(|answered| answered.id), files: vec![] }).await;
                self.run.world.lock().unwrap().comments.insert(comment, Commented { post, by: self.me, created, to, deleted: false });
            }
        }
    }

    async fn write_dm(&mut self) {
        let dms: Vec<(Id, Id, Vec<usize>)> = self.run.world.lock().unwrap().dms.iter().filter(|dm| dm.2.contains(&self.me)).cloned().collect();
        let Some((space, channel, people)) = pick(&mut self.random, &dms) else { return };
        let (_, device) = self.run.who[self.me].keys.clone().unwrap();
        let seals = people.iter().map(|person| Seal { account: self.run.who[*person].id, to: self.run.who[*person].keys.as_ref().unwrap().0.archive.clone(), sealed: bytes(1, 80) }).collect();
        let text = format!("{} whispers {}", NAMES[self.me], self.random.random_range(0..1_000_000));
        let secret = Secret { body: ByteBuf::from(text.clone().into_bytes()), seals, mls: None, from: device, signed: bytes(0, 64) };
        let message = Id::new();
        let created = self.tell(Action::MessageSend { space, channel, message, text: String::new(), reply: None, thread: None, poll: None, files: vec![], secret: Some(Box::new(secret)), nsfw: false }).await;
        self.run.world.lock().unwrap().messages.insert(message, Said { channel, by: self.me, text: String::new(), created, unsure: false, deleted: false });
    }

    async fn other(&mut self) {
        match self.random.random_range(0..4) {
            // The first of each server is followed from the start and for good.
            0 => {
                let account = self.run.who[self.random.random_range(0..3) * 2 + 1].id;
                if account != self.run.who[self.me].id {
                    let following = self.random.random_range(0..2) == 0;
                    self.tell(Action::FollowPerson { account, following }).await;
                }
            }
            1 => {
                let display = format!("{} the {}", NAMES[self.me], self.random.random_range(0..1000));
                self.tell(Action::ProfileChange { display: Some(display), bio: None, color: None, avatar: None, banner: None, page: None, style: None, plain: false }).await;
            }
            2 => {
                let story = Id::new();
                let text = format!("{} naps {}", NAMES[self.me], self.random.random_range(0..1_000_000));
                self.tell(Action::StoryCreate { story, text, file: None }).await;
                if self.random.random_range(0..3) == 0 {
                    self.tell(Action::StoryDelete { story }).await;
                }
            }
            _ => {
                let Some(place) = self.some_place() else { return };
                let Some(channel) = pick(&mut self.random, &place.channels) else { return };
                self.tell(Action::Read { space: place.id, channel, n: i64::MAX }).await;
            }
        }
    }

    async fn go(mut self) {
        while !self.run.over.load(Relaxed) {
            match self.random.random_range(0..100) {
                0..18 => self.say().await,
                18..30 => self.mark().await,
                30..37 => self.edit().await,
                37..43 => self.delete().await,
                43..53 => self.run_space().await,
                53..62 => self.come_and_go().await,
                62..70 => self.post().await,
                70..76 => self.change_post().await,
                76..86 => self.answer_a_post().await,
                86..93 => self.write_dm().await,
                _ => self.other().await,
            }
            sleep(Duration::from_millis(self.random.random_range(0..60))).await;
        }
    }
}

/// Someone who only listens, and checks that each log comes without a hole and nothing twice.
async fn listen(run: Arc<Run>, me: usize, stop: Arc<AtomicBool>) {
    while !stop.load(Relaxed) {
        let address = format!("ws://{}/api/v1/live", run.addresses[home_of(me)]);
        let Ok((socket, _)) = tokio_tungstenite::connect_async(address).await else {
            sleep(Duration::from_millis(100)).await;
            continue;
        };
        let mut live = common::Live::over(socket);
        live.hello(&run.who[me].token, &[]).await;
        let mut at: HashMap<LogId, (i32, i64)> = HashMap::new();
        loop {
            let frame = match timeout(Duration::from_millis(500), live.socket.next()).await {
                Err(_) if stop.load(Relaxed) => return,
                Err(_) => continue,
                Ok(Some(Ok(tungstenite::Message::Binary(bytes)))) => decode::<FromServer>(&bytes).unwrap(),
                Ok(Some(Ok(_))) => continue,
                Ok(_) => break,
            };
            match frame {
                FromServer::Snapshot { log, at: here, .. } => drop(at.insert(log, (here.epoch, here.n))),
                FromServer::Gone { log } => drop(at.remove(&log)),
                FromServer::Batch { log, epoch, from, to, events, .. } => {
                    let before = at.insert(log, (epoch, to)).unwrap_or_else(|| panic!("{}: a batch of {log} before a snapshot", NAMES[me]));
                    assert_eq!((epoch, from), (before.0, before.1 + 1), "{}: {log} after {before:?} up to {to}", NAMES[me]);
                    assert!(events.iter().all(|event| event.n >= from && event.n <= to) && events.windows(2).all(|pair| pair[0].n <= pair[1].n), "{}: {log} {from} to {to}: {events:?}", NAMES[me]);
                }
                _ => {}
            }
        }
    }
}

async fn schema(db: &PgPool, name: &'static str) -> PgPool {
    sqlx::query(sqlx::AssertSqlSafe(format!("create schema {name}"))).execute(db).await.unwrap();
    // Few, so that a server that waits for a second one while it holds the first would stand still here.
    let pool = sqlx::postgres::PgPoolOptions::new().max_connections(5).connect_with((*db.connect_options()).clone().options([("search_path", name)])).await.unwrap();
    let (test, own) = (db.clone(), pool.clone());
    tokio::spawn(async move {
        test.close_event().await;
        own.close().await;
    });
    pool
}

/// Breaks things, one after another, until told to stop.
async fn chaos(proxies: Vec<Arc<Proxy>>, mut servers: Vec<Server>, mut random: StdRng, stop: Arc<AtomicBool>) -> (Vec<Server>, u32, u32) {
    let (mut restarts, mut breakages, mut restarted) = (0, 0, Instant::now());
    // Those there are already too, so that the ones made from here on can break.
    for proxy in &proxies {
        proxy.breaks.store(true, Relaxed);
        DOMAINS.iter().for_each(|from| proxy.link(from).cut());
    }
    while !stop.load(Relaxed) {
        sleep(Duration::from_millis(random.random_range(50..400))).await;
        let server = random.random_range(0..3);
        let from = DOMAINS[(server + random.random_range(1..3)) % 3];
        let link = proxies[server].link(from);
        let moment = Duration::from_millis(random.random_range(100..1500));
        breakages += 1;
        match random.random_range(0..100) {
            0..25 => link.cut(),
            25..40 => link.down(moment),
            40..55 => link.lossy(moment),
            55..68 => link.stuck(moment),
            68..76 => link.slow(random.random_range(0..40)),
            // A server that nobody reaches.
            76..82 => DOMAINS.iter().for_each(|from| proxies[server].link(from).down(moment)),
            _ if restarted.elapsed() > Duration::from_millis(1500) => {
                // Half the time with what is under way cut off too.
                if random.random_range(0..2) == 0 {
                    DOMAINS.iter().for_each(|from| proxies[server].link(from).cut());
                }
                let mut one = servers.remove(server);
                one.close();
                sleep(Duration::from_millis(random.random_range(0..800))).await;
                servers.insert(server, one.again().await);
                (restarts, restarted) = (restarts + 1, Instant::now());
            }
            _ => link.cut(),
        }
    }
    for proxy in &proxies {
        proxy.breaks.store(false, Relaxed);
        DOMAINS.iter().for_each(|from| proxy.link(from).heal());
    }
    (servers, restarts, breakages)
}

async fn rows(db: &PgPool, query: &str, with: Uuid) -> Vec<String> {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!("select x::text from ({query}) x order by 1"))).bind(with).fetch_all(db).await.unwrap()
}

fn differ(what: &str, home: &[String], there: &[String]) -> Result<(), String> {
    if home == there {
        return Ok(());
    }
    let only_home: Vec<&String> = home.iter().filter(|row| !there.contains(row)).take(5).collect();
    let only_there: Vec<&String> = there.iter().filter(|row| !home.contains(row)).take(5).collect();
    Err(format!("{what}\n  only at home: {only_home:?}\n  only in the copy: {only_there:?}\n  ({} and {} rows)", home.len(), there.len()))
}

/// A Space or DM of server `home` as server `there` has it, against how it is at home.
async fn same_space(run: &Run, dbs: &[PgPool], space: Id, home: usize, there: usize) -> Result<(), String> {
    let (at_home, copy) = (&dbs[home], &dbs[there]);
    let what = format!("{} as {} has it", space, DOMAINS[there]);
    let both = async |part: &str, query: &str| differ(&format!("{what}: {part}"), &rows(at_home, query, space.0).await, &rows(copy, query, space.0).await);
    // Who of there is in it, and which channels those can see.
    let theirs: Vec<Uuid> = sqlx::query_scalar("select m.account from members m join accounts a on a.id = m.account where m.space = $1 and a.server = $2").bind(space.0).bind(DOMAINS[there]).fetch_all(at_home).await.unwrap();
    if theirs.is_empty() {
        let left: bool = sqlx::query_scalar("select exists (select from spaces where id = $1)").bind(space.0).fetch_one(copy).await.unwrap();
        return if left { Err(format!("{what}: a copy with nobody of theirs in it")) } else { Ok(()) };
    }
    both("the Space", "select name, description, owner, public, dm from spaces where id = $1").await?;
    both("roles", "select id, name, color, position, can from roles where space = $1").await?;
    both("members", "select account, nick from members where space = $1").await?;
    both("their roles", "select account, role from member_roles where space = $1").await?;

    let (owner, dm): (Uuid, bool) = sqlx::query_as("select owner, dm is not null from spaces where id = $1").bind(space.0).fetch_one(at_home).await.unwrap();
    let roles: Vec<(Uuid, i64, Vec<String>)> = sqlx::query_as("select id, position, can from roles where space = $1").bind(space.0).fetch_all(at_home).await.unwrap();
    let roles: Vec<Role> = roles.into_iter().map(|(id, position, can)| Role { id: Id(id), name: String::new(), color: String::new(), position, can: Permissions::from_names(can) }).collect();
    let channels: Vec<Uuid> = sqlx::query_scalar("select id from channels where space = $1").bind(space.0).fetch_all(at_home).await.unwrap();
    let mut seen = Vec::new();
    for channel in channels {
        let rules: Vec<(Uuid, Vec<String>, Vec<String>)> = sqlx::query_as("select role, allow, deny from channel_rules where channel = $1").bind(channel).fetch_all(at_home).await.unwrap();
        let rules: Vec<Rule> = rules.into_iter().map(|(role, allow, deny)| Rule { role: Id(role), allow: Permissions::from_names(allow), deny: Permissions::from_names(deny) }).collect();
        let shape = Space { id: space, name: String::new(), description: String::new(), owner: Id(owner), public: false, open: false, dm: dm.then(|| Dm { pair: false, people: vec![] }), server: None, icon: None, news: 0 };
        for account in &theirs {
            let held: Vec<Uuid> = sqlx::query_scalar("select role from member_roles where space = $1 and account = $2").bind(space.0).bind(account).fetch_all(at_home).await.unwrap();
            let member = Member { nick: String::new(), account: Id(*account), name: String::new(), roles: held.into_iter().map(Id).collect(), timeout: 0, muted: false };
            if shape.standing(&roles, &member).can(Permission::ChannelSee, Some(&rules), 0) {
                seen.push(channel);
                break;
            }
        }
    }
    let visible = |query: &str| query.replace("$SEEN", &format!("array[{}]::uuid[]", seen.iter().map(|id| format!("'{id}'")).collect::<Vec<_>>().join(",")));
    differ(&format!("{what}: channels"), &rows(at_home, &visible("select id, name, kind, position, topic, slowmode from channels where space = $1 and id = any($SEEN)"), space.0).await,
        &rows(copy, "select id, name, kind, position, topic, slowmode from channels where space = $1", space.0).await)?;
    differ(&format!("{what}: rules"), &rows(at_home, &visible("select channel, role, allow, deny from channel_rules where channel = any($SEEN) and $1::uuid is not null"), space.0).await,
        &rows(copy, "select r.channel, r.role, r.allow, r.deny from channel_rules r join channels c on c.id = r.channel where c.space = $1", space.0).await)?;
    let messages = "select m.id, m.channel, m.n, m.changed, m.at, m.by, m.text, m.reply, m.edited, m.mentions, m.thread, m.marks, m.pinned, m.replied from messages m join channels c on c.id = m.channel where c.space = $1 and not m.deleted";
    differ(&format!("{what}: messages"), &rows(at_home, &visible(&format!("{messages} and c.id = any($SEEN)")), space.0).await, &rows(copy, messages, space.0).await)?;
    // Encrypted ones with only the ways in for their people.
    let secrets = "select m.id, m.secret from messages m join channels c on c.id = m.channel where c.space = $1 and m.secret is not null order by m.id";
    let at: Vec<(Uuid, Vec<u8>)> = sqlx::query_as(secrets).bind(space.0).fetch_all(at_home).await.unwrap();
    let has: Vec<(Uuid, Vec<u8>)> = sqlx::query_as(secrets).bind(space.0).fetch_all(copy).await.unwrap();
    let theirs: BTreeSet<Id> = run.who.iter().enumerate().filter(|(person, _)| home_of(*person) == there).map(|(_, who)| who.id).collect();
    let trimmed = |bytes: &[u8]| {
        let mut secret: Secret = decode(bytes).unwrap();
        secret.seals.retain(|seal| theirs.contains(&seal.account));
        secret
    };
    if at.iter().map(|(id, bytes)| (*id, trimmed(bytes))).collect::<Vec<_>>() != has.iter().map(|(id, bytes)| (*id, decode::<Secret>(bytes).unwrap())).collect::<Vec<_>>() {
        return Err(format!("{what}: what is encrypted differs, {} and {}", at.len(), has.len()));
    }
    let held: i64 = sqlx::query_scalar("select count(*) from channels where space = $1 and held_from > 0").bind(space.0).fetch_one(copy).await.unwrap();
    if held > 0 {
        return Err(format!("{what}: older messages still aren't there"));
    }
    let log = LogId::Space(space).to_string();
    let last = async |db: &PgPool| sqlx::query_scalar::<_, i64>("select last from logs where id = $1").bind(&log).fetch_one(db).await.unwrap();
    let (at, has) = (last(at_home).await, last(copy).await);
    if at != has {
        return Err(format!("{what}: the log is at {has}, and at home at {at}"));
    }
    Ok(())
}

/// Everything every server has of the others, against what they have themselves.
async fn in_step(run: &Run, dbs: &[PgPool]) -> Result<(), String> {
    let (places, dms) = {
        let world = run.world.lock().unwrap();
        (world.places.clone(), world.dms.clone())
    };
    for home in 0..3 {
        let waiting: i64 = sqlx::query_scalar("select count(*) from outbox").fetch_one(&dbs[home]).await.unwrap();
        if waiting > 0 {
            return Err(format!("{}: {waiting} things still wait to be told", DOMAINS[home]));
        }
    }
    for place in &places {
        for there in (0..3).filter(|there| *there != place.home) {
            same_space(run, dbs, place.id, place.home, there).await?;
        }
    }
    for (dm, ..) in &dms {
        let mut home = None;
        for (server, db) in dbs.iter().enumerate() {
            if sqlx::query_scalar::<_, bool>("select exists (select from spaces where id = $1 and home is null)").bind(dm.0).fetch_one(db).await.unwrap() {
                home = Some(server);
            }
        }
        let home = home.ok_or("a DM with no home")?;
        for there in (0..3).filter(|there| *there != home) {
            same_space(run, dbs, *dm, home, there).await?;
        }
    }

    let world = run.world.lock().unwrap().posts.clone();
    for home in 0..3 {
        for there in (0..3).filter(|there| *there != home) {
            let what = format!("{}'s as {} has it", DOMAINS[home], DOMAINS[there]);
            // No copy of a post says anything else than the post, and none is left of one that is gone.
            let posts = "select id, account, at, audience, space, text, edited, mentions, likes, comments, reposts from posts";
            let copies: Vec<(Uuid, String)> = sqlx::query_as(sqlx::AssertSqlSafe(format!("select x.id, x::text from ({posts} where home = $1) x order by 1"))).bind(DOMAINS[home]).fetch_all(&dbs[there]).await.unwrap();
            let originals: Vec<(Uuid, String)> = sqlx::query_as(sqlx::AssertSqlSafe(format!("select x.id, x::text from ({posts} where home is null) x order by 1"))).fetch_all(&dbs[home]).await.unwrap();
            let originals: BTreeMap<Uuid, String> = originals.into_iter().collect();
            for (id, copy) in &copies {
                if originals.get(id) != Some(copy) {
                    return Err(format!("{what}: a post\n  at home: {:?}\n  the copy: {copy}\n  {:?}", originals.get(id), world.get(&Id(*id)).map(|post| (post.audience, post.deleted, post.moved))));
                }
            }
            let copied: BTreeSet<Uuid> = copies.iter().map(|copy| copy.0).collect();
            // Everything of someone who is followed from there comes by itself.
            let star = run.who[home * 2].id;
            let due: Vec<Uuid> = sqlx::query_scalar("select id from posts where home is null and account = $1 and audience in ('public', 'followers')").bind(star.0).fetch_all(&dbs[home]).await.unwrap();
            if let Some(missing) = due.iter().find(|id| !copied.contains(id)) {
                return Err(format!("{what}: a followed post never came: {missing} {:?}", world.get(&Id(*missing)).map(|post| (post.audience, post.text.clone(), post.moved))));
            }
            // What people of there have liked is known there too, where the post was never taken away.
            let local: Vec<Uuid> = run.who.iter().enumerate().filter(|(person, _)| home_of(*person) == there).map(|(_, who)| who.id.0).collect();
            let likes = "select l.post, l.account from post_likes l join posts p on p.id = l.post where l.account = any($1) and p.audience in ('public', 'followers')";
            let at: Vec<(Uuid, Uuid)> = sqlx::query_as(sqlx::AssertSqlSafe(format!("{likes} and p.home is null order by 1, 2"))).bind(&local).fetch_all(&dbs[home]).await.unwrap();
            let has: Vec<(Uuid, Uuid)> = sqlx::query_as(sqlx::AssertSqlSafe(format!("{likes} and p.home = $2 order by 1, 2"))).bind(&local).bind(DOMAINS[home]).fetch_all(&dbs[there]).await.unwrap();
            if let Some(odd) = has.iter().find(|like| !at.contains(like)) {
                return Err(format!("{what}: a like that isn't one at home: {odd:?}"));
            }
            if let Some(missing) = at.iter().find(|like| copied.contains(&like.0) && !has.contains(like) && world.get(&Id(like.0)).is_some_and(|post| !post.moved && post.by == home * 2)) {
                return Err(format!("{what}: a like that isn't known there: {missing:?}"));
            }
            // Names, and what is told of for a day.
            for (person, who) in run.who.iter().enumerate().filter(|(person, _)| home_of(*person) == home) {
                let shown = async |db: &PgPool| sqlx::query_scalar::<_, String>("select display from profiles where account = $1").bind(who.id.0).fetch_optional(db).await.unwrap().unwrap_or_default();
                let (at, has) = (shown(&dbs[home]).await, shown(&dbs[there]).await);
                if at != has {
                    return Err(format!("{what}: {} is shown as {has:?}, and at home as {at:?}", NAMES[person]));
                }
            }
            let stories = "select id, at, text from stories where account = $1";
            differ(&format!("{what}: stories"), &rows(&dbs[home], stories, star.0).await, &rows(&dbs[there], stories, star.0).await)?;
        }
    }

    // Who answered someone of another server on a post there: they hear of it, once.
    let (comments, posts) = {
        let world = run.world.lock().unwrap();
        (world.comments.clone(), world.posts.clone())
    };
    for (id, comment) in &comments {
        let Some(post) = posts.get(&comment.post) else { continue };
        let Some(to) = comment.to.filter(|to| *to != comment.by && home_of(*to) != home_of(post.by)) else { continue };
        // In a Space the post is on the Space's server.
        if post.audience != Audience::Public || post.moved || post.deleted || post.unsure || comment.created != Told::Done {
            continue;
        }
        let told: i64 = sqlx::query_scalar("select count(*) from activity where account = $1 and about = $2").bind(run.who[to].id.0).bind(id.0).fetch_one(&dbs[home_of(to)]).await.unwrap();
        if told != 1 {
            return Err(format!("{} was answered by {} and heard of it {told} times ({id})", NAMES[to], NAMES[comment.by]));
        }
    }
    Ok(())
}

/// What everyone was told is so, at the home of each thing.
async fn told_the_truth(run: &Run, dbs: &[PgPool]) {
    let (messages, posts, comments, likes, gone_channels, places, dms) = {
        let world = run.world.lock().unwrap();
        (world.messages.clone(), world.posts.clone(), world.comments.clone(), world.likes.clone(), world.gone_channels.clone(), world.places.clone(), world.dms.clone())
    };
    let at_home = async |table: &str, id: Id| {
        let mut found = Vec::new();
        for db in dbs {
            let query = match table {
                "messages" => "select m.text, m.deleted from messages m join channels c on c.id = m.channel join spaces s on s.id = c.space where m.id = $1 and s.home is null",
                "posts" => "select text, false from posts where id = $1 and home is null",
                _ => "select c.text, false from comments c join posts p on p.id = c.post where c.id = $1 and p.home is null",
            };
            found.extend(sqlx::query_as::<_, (String, bool)>(sqlx::AssertSqlSafe(query)).bind(id.0).fetch_all(db).await.unwrap());
        }
        assert!(found.len() <= 1, "{table} {id} is there {} times", found.len());
        found.pop()
    };
    let channels: BTreeSet<Id> = places.iter().flat_map(|place| place.channels.iter().copied()).chain(dms.iter().map(|dm| dm.1)).collect();
    for (id, said) in &messages {
        if gone_channels.contains(&said.channel) || !channels.contains(&said.channel) {
            continue;
        }
        let found = at_home("messages", *id).await;
        let who = NAMES[said.by];
        if said.created == Told::Done && found.is_none() {
            println!("DIAG {id} of {who} in {} ({:?}); DMs {dms:?}", said.channel, places.iter().map(|place| (place.id, place.home, &place.channels)).collect::<Vec<_>>());
            for (n, db) in dbs.iter().enumerate() {
                let rows: Vec<(String,)> = sqlx::query_as("select concat_ws(' ', c.space, s.home, s.dm, c.held_from, (select last from logs where id = 's/' || s.id), (select count(*) from messages where channel = c.id), (select string_agg(n || ':' || kind, ',' order by n) from events where log = 's/' || s.id and position(convert_to($2, 'UTF8') in data) > 0), (select string_agg(account::text, ',') from members where space = s.id), (select string_agg(concat(id, ' n=', n, ' deleted=', deleted), ';') from messages where id = $3)) from channels c join spaces s on s.id = c.space where c.id = $1").bind(said.channel.0).bind(id.to_string()).bind(id.0).fetch_all(db).await.unwrap();
                println!("DIAG {} {rows:?}", DOMAINS[n]);
            }
        }
        match said.created {
            Told::No => assert!(found.is_none(), "{who} was told no, and it is there: {id} {found:?}"),
            Told::Maybe => {}
            Told::Done if said.unsure => assert!(found.is_some(), "{who}'s message is lost: {id}"),
            Told::Done if said.deleted => assert!(found.is_some_and(|(_, deleted)| deleted), "{who}'s message is still there: {id}"),
            Told::Done => assert_eq!(found, Some((said.text.clone(), false)), "{who}'s message {id}"),
        }
    }
    for (id, post) in &posts {
        // A post in a Space goes with nothing but itself here: no Space is deleted.
        let found = at_home("posts", *id).await.map(|found| found.0);
        let who = NAMES[post.by];
        match post.created {
            Told::No => assert!(found.is_none(), "{who} was told no, and the post is there: {id}"),
            Told::Maybe => {}
            Told::Done if post.unsure => {}
            Told::Done if post.deleted => assert!(found.is_none(), "{who}'s post is still there: {id} {:?} {:?}", post.audience, places.iter().map(|place| (place.id, place.home)).collect::<Vec<_>>()),
            Told::Done => assert_eq!(found.as_ref(), Some(&post.text), "{who}'s post {id}"),
        }
    }
    for (id, comment) in &comments {
        let found = at_home("comments", *id).await;
        let post = posts.get(&comment.post);
        match comment.created {
            Told::No => assert!(found.is_none(), "{} was told no, and the comment is there: {id}", NAMES[comment.by]),
            Told::Done if comment.deleted => {
                if found.is_some() {
                    let mut has = Vec::new();
                    for db in dbs {
                        has.push(sqlx::query_as::<_, (Option<String>, String, bool)>("select home, audience, exists (select from comments where id = $2) from posts where id = $1").bind(comment.post.0).bind(id.0).fetch_optional(db).await.unwrap());
                    }
                    panic!("{}'s comment is still there: {id}. Its post by {:?} {:?}, as the servers have it {has:?}", NAMES[comment.by], post.map(|p| NAMES[p.by]), post.map(|p| (p.audience, p.moved, p.deleted)));
                }
            }
            Told::Done if post.is_some_and(|post| !post.deleted && !post.unsure) => assert!(found.is_some(), "{}'s comment is lost: {id}", NAMES[comment.by]),
            _ => {}
        }
    }
    for ((post, person), liked) in &likes {
        let Some(liked) = liked else { continue };
        if !posts.get(post).is_some_and(|post| !post.deleted && !post.unsure) {
            continue;
        }
        let mut found = false;
        for db in dbs {
            found |= sqlx::query_scalar::<_, bool>("select exists (select from post_likes l join posts p on p.id = l.post where l.post = $1 and l.account = $2 and p.home is null)").bind(post.0).bind(run.who[*person].id.0).fetch_one(db).await.unwrap();
        }
        assert_eq!(found, *liked, "{}'s like of {post}", NAMES[*person]);
    }
    // Counts are what is there.
    for db in dbs {
        let off: Vec<Uuid> = sqlx::query_scalar("select id from posts p where p.home is null and (likes <> (select count(*) from post_likes where post = p.id) or comments <> (select count(*) from comments where post = p.id))").fetch_all(db).await.unwrap();
        assert!(off.is_empty(), "counts that are wrong: {off:?}");
    }
}

/// What an app shows of a Space, and of the messages in its channels.
type Shown = (Option<purrlor_core::Place>, Vec<purrlor_core::Badge>, Vec<Vec<(Id, i64, i64, String)>>);

fn shown(client: &Client, space: Id) -> Shown {
    let channels = client.channels(space).unwrap();
    let messages = channels.iter().map(|badge| client.messages(badge.channel.id, None, 10_000).unwrap().into_iter().filter(|shown| !shown.message.deleted).map(|shown| (shown.message.id, shown.message.n, shown.message.changed, shown.message.text)).collect()).collect();
    (client.place(space).unwrap(), channels, messages)
}

fn open_all(client: &Client, spaces: &[Id]) {
    for space in spaces {
        for badge in client.channels(*space).unwrap() {
            client.open(*space, badge.channel.id).unwrap();
        }
    }
}

fn app(run: &Run, person: usize) -> Client {
    let mut options = Options::new(format!("ws://{}/api/v1/live", run.addresses[home_of(person)]), &run.who[person].token, "watching");
    options.wait = (Duration::from_millis(20), Duration::from_millis(500));
    Client::start(Store::in_memory().unwrap(), options)
}

/// Someone who was connected all along shows what someone shows who has only just arrived.
async fn apps_agree(run: &Run, apps: &[Client], spaces: &[Id]) {
    for (person, connected) in apps.iter().enumerate() {
        let fresh = app(run, person);
        let begun = Instant::now();
        loop {
            for client in [connected, &fresh] {
                open_all(client, spaces);
                for space in spaces {
                    for badge in client.channels(*space).unwrap() {
                        client.older(*space, badge.channel.id).unwrap();
                    }
                }
            }
            sleep(Duration::from_millis(200)).await;
            let differs: Vec<(Id, Shown, Shown)> = spaces.iter().map(|space| (*space, shown(connected, *space), shown(&fresh, *space))).filter(|(_, one, other)| one != other).take(1).collect();
            let caught_up = fresh.spaces().unwrap().len() == connected.spaces().unwrap().len();
            if differs.is_empty() && caught_up && !fresh.spaces().unwrap().is_empty() && begun.elapsed() > Duration::from_millis(600) {
                break;
            }
            assert!(begun.elapsed() < Duration::from_secs(20), "{}'s app, which stayed, and a new one:\n{differs:#?}", NAMES[person]);
        }
    }
}

fn number(name: &str, or: u64) -> u64 {
    std::env::var(name).ok().map_or(or, |said| said.parse().unwrap_or_else(|_| panic!("{name} is a number")))
}

#[sqlx::test]
async fn three_servers_stay_in_step_through_outages(db: PgPool) {
    let seed = number("OUTAGES_SEED", u64::from(rand::random::<u32>()));
    let seconds = number("OUTAGES_SECONDS", 20);
    println!("OUTAGES_SEED={seed} OUTAGES_SECONDS={seconds}");
    let dbs = [schema(&db, "purr").await, schema(&db, "meow").await, schema(&db, "woof").await];
    let mut proxies = Vec::new();
    let mut servers = Vec::new();
    for n in 0..3 {
        let proxy = Proxy::new(seed.wrapping_add(n as u64)).await;
        let origin = proxy.origin.clone();
        let server = server_called(dbs[n].clone(), DOMAINS[n], n as u8 + 1, |config| config.origin = origin.parse().unwrap()).await;
        *proxy.to.lock().unwrap() = server.address.clone();
        proxies.push(proxy);
        servers.push(server);
    }
    for one in 0..3 {
        for other in (0..3).filter(|other| *other != one) {
            let about = ask_about(&servers[one].config, &own(&servers[other])).await.unwrap();
            add_peer(&servers[one].config, &dbs[one], &about).await.unwrap();
        }
        servers[one].app.look_at_peers().await;
    }
    for one in 0..3 {
        for other in (0..3).filter(|other| *other != one) {
            soon("everyone follows everyone", || async { servers[one].app.follows(DOMAINS[other]).then_some(()) }).await;
        }
    }

    // While all is well: accounts, keys, a Space on each server with everyone in it, who follows whom, and DMs.
    let mut cats = Vec::new();
    for (person, name) in NAMES.iter().enumerate() {
        cats.push(Cat::new(&servers[home_of(person)], name).await);
    }
    let mut keyed = Vec::new();
    for (person, cat) in cats.iter_mut().enumerate() {
        keyed.push(keys(cat, 10 * person as u8 + 10).await);
    }
    let mut world = World::default();
    for home in 0..3 {
        let owner = home * 2;
        let (space, channel) = cats[owner].live.space().await;
        let (role, staff) = (Id::new(), Id::new());
        let see = Permissions::from([Permission::ChannelSee]);
        cats[owner].ok(Action::RoleCreate { space, role, name: "Mods".into(), color: String::new(), can: [Permission::MessageDelete].into() }).await;
        let rules = vec![Rule { role: space, allow: Permissions::default(), deny: see.clone() }, Rule { role, allow: see, deny: Permissions::default() }];
        cats[owner].ok(Action::ChannelCreate { space, channel: staff, name: "staff".into(), kind: Kind::Text, parent: None, rules }).await;
        for person in (0..6).filter(|person| *person != owner) {
            let server = (home_of(person) != home).then(|| DOMAINS[home].to_owned());
            cats[person].ok(Action::SpaceJoin { space, invite: None, server }).await;
        }
        world.places.push(Place { id: space, home, owner, channels: vec![channel, staff], role });
    }
    let ids: Vec<Id> = cats.iter().map(|cat| cat.id).collect();
    for person in 0..6 {
        for star in [0, 2, 4] {
            if star != person {
                cats[person].ok(Action::FollowPerson { account: ids[star], following: true }).await;
            }
        }
    }
    for (starts, others) in [(0, vec![2, 4]), (1, vec![3])] {
        let (dm, channel) = (Id::new(), Id::new());
        cats[starts].ok(Action::DmStart { space: dm, channel, people: others.iter().map(|person| ids[*person]).collect() }).await;
        let people: Vec<usize> = others.into_iter().chain([starts]).collect();
        // A DM of two lives with whoever has the smaller ID, and everyone has to have it before they write.
        let channel = soon("the DM is there for all of them", || async {
            for person in &people {
                let there: Option<Uuid> = sqlx::query_scalar("select c.id from channels c join members m on m.space = c.space where c.space = $1 and m.account = $2").bind(dm.0).bind(ids[*person].0).fetch_optional(&dbs[home_of(*person)]).await.unwrap();
                there?;
            }
            Some(channel)
        })
        .await;
        world.dms.push((dm, channel, people));
    }

    let who = cats.iter().zip(keyed).enumerate().map(|(person, (cat, keys))| Who { id: cat.id, name: cat.name.clone(), token: cat.token.clone(), session: cat.session, keys: (person < 5).then_some(keys) }).collect();
    drop(cats);
    let spaces: Vec<Id> = world.places.iter().map(|place| place.id).chain(world.dms.iter().map(|dm| dm.0)).collect();
    let run = Arc::new(Run { who, addresses: servers.iter().map(|server| server.address.clone()).collect(), world: Mutex::new(world), over: Default::default(), done: Default::default(), retried: Default::default(), refused: Default::default() });
    assert!(run.who.iter().all(|who| !who.name.is_empty() && who.session != Id(Uuid::nil())));

    let apps: Vec<Client> = (0..6).map(|person| app(&run, person)).collect();
    let stop = Arc::new(AtomicBool::new(false));
    let listeners: Vec<_> = (0..6).map(|person| tokio::spawn(listen(run.clone(), person, stop.clone()))).collect();
    let mut random = StdRng::seed_from_u64(seed);
    let actors: Vec<_> = (0..6).map(|me| tokio::spawn(Actor { run: run.clone(), me, live: None, next: 0, random: StdRng::seed_from_u64(random.random()) }.go())).collect();
    let calm = Arc::new(AtomicBool::new(false));
    let breaking = tokio::spawn(chaos(proxies.clone(), servers, StdRng::seed_from_u64(random.random()), calm.clone()));
    let began = Instant::now();
    while began.elapsed() < Duration::from_secs(seconds) && !actors.iter().any(|actor| actor.is_finished()) && !breaking.is_finished() {
        open_all_of(&apps, &spaces);
        sleep(Duration::from_millis(200)).await;
    }
    calm.store(true, Relaxed);
    let (servers, restarts, breakages) = breaking.await.unwrap();
    let healed = Instant::now();
    run.over.store(true, Relaxed);
    // A server that waits a while before it tries another again does so at once when it hears from it, which after a
    // real outage is the other one trying. Here both may be in such a wait, so each says something.
    for one in 0..3 {
        for other in (0..3).filter(|other| *other != one) {
            let forger = Forger::new(one as u8 + 1, DOMAINS[one]);
            forger.ask(&servers[other], &PeerAsk::Keys { accounts: vec![], claim: false }).await;
        }
    }
    for actor in actors {
        actor.await.unwrap();
    }

    // Everyone is back in every Space, so that every server has a copy of each to compare.
    let places = run.world.lock().unwrap().places.clone();
    for person in 0..6 {
        let mut actor = Actor { run: run.clone(), me: person, live: None, next: 0, random: StdRng::seed_from_u64(seed) };
        for place in places.iter().filter(|place| place.owner != person) {
            let server = (place.home != home_of(person)).then(|| DOMAINS[place.home].to_owned());
            assert_eq!(actor.tell(Action::SpaceJoin { space: place.id, invite: None, server }).await, Told::Done, "{} comes back", NAMES[person]);
        }
    }

    let sizes = {
        let world = run.world.lock().unwrap();
        (world.messages.len(), world.posts.len(), world.comments.len())
    };
    let told = format!("seed {seed}: {} done, {} refused, {} tried again, {} messages, {} posts, {} comments; {breakages} things broke, {} connections cut at a byte, {} answers lost, {restarts} restarts",
        run.done.load(Relaxed), run.refused.load(Relaxed), run.retried.load(Relaxed), sizes.0, sizes.1, sizes.2,
        proxies.iter().map(|proxy| proxy.broken.load(Relaxed)).sum::<u32>(), proxies.iter().map(|proxy| proxy.lost_answers.load(Relaxed)).sum::<u32>());
    println!("{told}");
    loop {
        let Err(why) = in_step(&run, &dbs).await else { break };
        assert!(healed.elapsed() < SETTLES, "OUTAGES_SEED={seed}: not in step {:?} after the lines were whole again.\n{why}", healed.elapsed());
        sleep(Duration::from_millis(250)).await;
    }
    println!("in step {:?} after the lines were whole again", healed.elapsed());
    told_the_truth(&run, &dbs).await;
    apps_agree(&run, &apps, &spaces).await;
    stop.store(true, Relaxed);
    for listener in listeners {
        listener.await.unwrap();
    }
    // Nothing is left to happen that would change that.
    sleep(Duration::from_millis(500)).await;
    in_step(&run, &dbs).await.unwrap_or_else(|why| panic!("OUTAGES_SEED={seed}: out of step again.\n{why}"));
    assert!(run.done.load(Relaxed) > 100, "{told}");
    drop(servers);
}

fn open_all_of(apps: &[Client], spaces: &[Id]) {
    apps.iter().for_each(|app| open_all(app, spaces));
}
