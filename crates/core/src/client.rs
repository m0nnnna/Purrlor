//! The connection: connects, hands frames to the engine, and connects again.
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use futures_util::future::{AbortHandle, abortable};
use purrlor_protocol::{Account, AccountKeys, Action, Answer, Code, Emote, Feed, FromApp, FromServer, Here, Id, Member, Notice, Query, StreamPage, decode, encode};
use tokio::sync::{Notify, oneshot, watch};

use crate::{Badge, Called, Writer, Engine, Place, Privacy, Recovery, Room, Shown, Store, Verdict, net::{In, Out, connect, now, sleep, spawn, within}, protocol::Space, secret::Whole};

#[derive(Debug, Clone)]
pub struct Options {
    /// `wss://purr.example/api/v1/live`
    pub address: String,
    /// `None` in a browser, which has it in a cookie that pages can't read.
    pub token: Option<String>,
    /// What the person's list of devices calls this one.
    pub app: String,
    /// The first and the longest wait before connecting again. It doubles in between.
    pub wait: (Duration, Duration),
}

impl Options {
    pub fn new(address: impl Into<String>, token: impl Into<String>, app: impl Into<String>) -> Self {
        Self { address: address.into(), token: Some(token.into()), app: app.into(), wait: (Duration::from_millis(500), Duration::from_secs(30)) }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Status {
    Connecting,
    Online,
    /// Waiting to try again.
    Offline,
    /// The server won't have us until the person does something, such as signing in again.
    Stopped(Code),
}

/// This long without a word and the server is asked for one. A browser doesn't tell us of its pings.
const QUIET: Duration = Duration::from_secs(30);
/// How long it then has to answer, before we take it for gone.
const PONG: Duration = Duration::from_secs(10);
const CONNECT: Duration = Duration::from_secs(15);
/// How old an attempt is, in milliseconds, when a network that came back makes another one worth more.
const STALE: i64 = 1000;

struct Shared {
    engine: Mutex<Engine>,
    /// Who waits for the answers to what was looked up. Lock the engine first.
    waiting: Mutex<HashMap<u64, oneshot::Sender<Result<Answer, Code>>>>,
    /// The engine has something to send.
    send: Notify,
    /// Something happened that makes it worth trying right now.
    hurry: Notify,
    status: watch::Sender<Status>,
    /// Goes up whenever the store may have changed, for screens to look again.
    changed: watch::Sender<u64>,
    /// Goes up when something about who is there has changed. Of that nothing is in the store.
    around: watch::Sender<u64>,
    /// Something was noted that no screen waits for.
    noted: Notify,
}

impl Shared {
    fn engine(&self) -> MutexGuard<'_, Engine> {
        self.engine.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn waiting(&self) -> MutexGuard<'_, HashMap<u64, oneshot::Sender<Result<Answer, Code>>>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Nobody gets an answer from a connection that is gone.
    fn lost(&self) {
        let mut engine = self.engine();
        engine.lost();
        self.waiting().clear();
        self.around.send_modify(|count| *count += 1);
    }

    fn set(&self, status: Status) {
        self.status.send_if_modified(|old| std::mem::replace(old, status) != status);
    }

    fn change(&self) {
        self.changed.send_modify(|count| *count += 1);
    }
}

/// A signed-in account on this device. Connects until it is dropped.
pub struct Client {
    shared: Arc<Shared>,
    running: AbortHandle,
}

impl Drop for Client {
    fn drop(&mut self) {
        self.running.abort();
    }
}

impl Client {
    pub fn start(store: Store, options: Options) -> Self {
        let engine = Mutex::new(Engine::new(store, &options.app));
        let shared = Arc::new(Shared { engine, waiting: Mutex::default(), send: Notify::new(), hurry: Notify::new(), status: watch::Sender::new(Status::Connecting), changed: watch::Sender::new(0), around: watch::Sender::new(0), noted: Notify::new() });
        let (work, running) = abortable(run(shared.clone(), options));
        spawn(async move { let _ = work.await; });
        Self { shared, running }
    }

    /// Stops for good, also for those who still hold on to it.
    pub fn close(&self) {
        self.running.abort();
        self.shared.change();
    }

    pub fn status(&self) -> watch::Receiver<Status> {
        self.shared.status.subscribe()
    }

    pub fn changed(&self) -> watch::Receiver<u64> {
        self.shared.changed.subscribe()
    }

    /// Goes up when who is there, who writes or how far others have read may have changed.
    pub fn around(&self) -> watch::Receiver<u64> {
        self.shared.around.subscribe()
    }

    /// Everyone who is there, by full name, and what this person chose for themselves.
    pub fn people(&self) -> (BTreeMap<String, Here>, Option<purrlor_protocol::Status>) {
        let engine = self.shared.engine();
        (engine.around.people.clone(), engine.around.me.clone())
    }

    /// Who writes in a channel that is open.
    pub fn writers(&self, channel: Id) -> Vec<Writer> {
        self.shared.engine().around.writers(channel, now())
    }

    /// Up to which number others have read it.
    pub fn reads(&self, channel: Id) -> BTreeMap<String, i64> {
        self.shared.engine().around.reads(channel)
    }

    /// This person writes in a channel, or has stopped. As often as they press a key: the server is told now and then.
    pub fn write(&self, space: Id, channel: Id, on: bool) {
        self.shared.engine().write(space, channel, on, now());
        self.shared.send.notify_one();
    }

    /// Changes the engine, then sends what that gave to send.
    fn with<T>(&self, work: impl FnOnce(&mut Engine) -> rusqlite::Result<T>) -> rusqlite::Result<T> {
        let done = work(&mut self.shared.engine());
        self.shared.send.notify_one();
        self.shared.change();
        done
    }

    /// Connects now instead of when it was going to, and makes sure of a connection there is. For when the
    /// device wakes up or finds a network again.
    pub fn hurry(&self) {
        self.shared.hurry.notify_one();
    }

    /// Anything else to do with the store. It must not change what the engine relies on.
    pub fn store<T>(&self, work: impl FnOnce(&mut Store) -> T) -> T {
        work(&mut self.shared.engine().store)
    }

    /// Keeps a small choice or a draft. [`Client::noted`] says so, since [`Client::changed`] would have every screen
    /// look again at each letter someone types.
    pub fn set_note(&self, name: &str, text: &str) {
        let _ = self.store(|store| store.set_note(name, text));
        self.shared.noted.notify_one();
    }

    /// Waits until something was noted: for a browser, where the store has to be put away.
    pub async fn noted(&self) {
        self.shared.noted.notified().await;
    }

    /// Does something and waits until the server has or won't. For what the person watches happen. One that is
    /// refused is not kept.
    pub async fn settle(&self, action: Action) -> Result<(), Code> {
        self.settle_saying(action).await.map_err(|(code, _)| code)
    }

    /// The same, and which blocked word it was refused for.
    pub async fn settle_saying(&self, action: Action) -> Result<(), (Code, Option<String>)> {
        let mut changed = self.changed();
        let seq = self.act(action).map_err(|_| (Code::Unknown, None))?;
        loop {
            let pending = self.store(|store| store.outbox()).map_err(|_| (Code::Unknown, None))?.into_iter().find(|pending| pending.seq == seq);
            match pending {
                None => return Ok(()),
                Some(pending) => if let Some(why) = pending.failed {
                    let word = self.refused_word(seq);
                    let _ = self.drop_unsent(seq);
                    return Err((why, word));
                }
            }
            changed.changed().await.map_err(|_| (Code::HomeOffline, None))?;
        }
    }

    /// See [`Engine::set_second`]. For right after the start.
    pub fn set_second(&self, second: bool) {
        self.shared.engine().set_second(second);
    }

    /// See [`Engine::set_unsafe`]. For right after the start.
    pub fn set_unsafe(&self) {
        self.shared.engine().set_unsafe();
    }

    pub fn waits_for_saving(&self) -> bool {
        self.shared.engine().waits_for_saving()
    }

    /// See [`Engine::saved`].
    pub fn saved(&self, waited: bool) -> rusqlite::Result<()> {
        self.with(|engine| {
            engine.saved(waited);
            Ok(())
        })
    }

    pub fn privacy(&self) -> Privacy {
        self.shared.engine().privacy()
    }

    /// See [`Engine::recover`].
    pub fn recover(&self, words: &str) -> rusqlite::Result<bool> {
        self.with(|engine| engine.recover(words, now()))
    }

    /// See [`Engine::ask_devices`].
    pub fn ask_devices(&self) -> rusqlite::Result<()> {
        self.with(Engine::ask_devices)
    }

    /// See [`Engine::give`].
    pub fn give(&self, session: Id, code: &str) -> bool {
        self.with(|engine| Ok(engine.give(session, code))).unwrap_or(false)
    }

    /// Something done with the account's secret, if this device has it.
    pub(crate) fn whole<T>(&self, work: impl FnOnce(&Whole) -> T) -> Option<T> {
        self.shared.engine().whole().map(|whole| work(&whole))
    }

    /// See [`Engine::new_recovery`].
    pub fn new_recovery(&self) -> Option<Recovery> {
        self.shared.engine().new_recovery()
    }

    /// See [`Engine::start_over`].
    pub fn start_over(&self) -> rusqlite::Result<Option<AccountKeys>> {
        self.with(Engine::start_over)
    }

    /// See [`Engine::compare`].
    pub fn compare(&self, space: Id, account: Id) -> Option<String> {
        let digits = self.shared.engine().compare(space, account);
        self.shared.send.notify_one();
        digits
    }

    /// See [`Engine::share`].
    pub fn share(&self) -> Option<Vec<u8>> {
        self.shared.engine().share()
    }

    /// See [`Engine::wants_share`].
    pub fn wants_share(&self) -> bool {
        self.shared.engine().wants_share()
    }

    pub fn take_share(&self, shared: &[u8]) -> rusqlite::Result<()> {
        self.with(|engine| engine.take_share(shared, now()))
    }

    /// See [`Engine::opened_over`].
    pub fn opened_over(&self) -> (u64, u64) {
        self.shared.engine().opened_over()
    }

    /// Takes over what another copy of the store still had to send, and sends it.
    pub fn adopt(&self, other: &Store) -> rusqlite::Result<()> {
        self.with(|engine| {
            engine.store.adopt(other)?;
            engine.adopt_keys(other)?;
            engine.flush(now())
        })
    }

    /// Everyone in a Space, as far as is known. The first call asks for them, and [`Client::changed`] says when
    /// they are there.
    pub fn members(&self, space: Id) -> Vec<Member> {
        let members = self.shared.engine().members(space);
        self.shared.send.notify_one();
        members
    }

    /// See [`Engine::called`]. Without a Space, as people are called everywhere.
    pub fn called(&self, space: Option<Id>) -> Called {
        let engine = self.shared.engine();
        space.map_or_else(|| engine.called_anywhere(), |space| engine.called(space)).unwrap_or_default()
    }

    /// See [`Engine::named`].
    pub fn named(&self) -> u64 {
        self.shared.engine().named()
    }

    /// See [`Engine::learn`].
    pub fn learn<'a>(&self, names: impl Iterator<Item = &'a str>, changed: bool) {
        self.shared.engine().learn(names, changed);
        self.shared.send.notify_one();
    }

    /// See [`Engine::members_whole`].
    pub fn members_whole(&self, space: Id) -> bool {
        self.shared.engine().members_whole(space)
    }

    /// Goes up when what [`Client::members`] gives for a Space may have changed.
    pub fn members_changed(&self, space: Id) -> u64 {
        self.shared.engine().members_changed(space)
    }

    /// See [`Engine::attend`].
    pub fn attend(&self, active: bool, here: bool, notices: bool, channel: Option<Id>) {
        self.shared.engine().attend(active, here, notices, channel);
        self.shared.send.notify_one();
    }

    /// See [`Engine::shown`].
    pub fn shown(&self, message: Id) {
        self.shared.engine().shown(message);
        self.shared.send.notify_one();
    }

    /// See [`Engine::watch`].
    pub fn watch(&self, feed: Option<Feed>, after: i64) {
        self.shared.engine().watch(feed, after);
        self.shared.send.notify_one();
    }

    /// See [`Engine::heard`].
    pub fn heard(&self, space: Option<Id>) -> bool {
        self.shared.engine().heard(space)
    }

    /// See [`Engine::new_posts`].
    pub fn new_posts(&self) -> i64 {
        self.shared.engine().new_posts()
    }

    /// See [`Engine::unseen`].
    pub fn unseen(&self) -> i64 {
        self.shared.engine().unseen()
    }

    /// See [`Engine::unseen_told`].
    pub fn unseen_told(&self) -> u64 {
        self.shared.engine().unseen_told()
    }

    /// Whether the server has calls.
    pub fn voice(&self) -> bool {
        self.shared.engine().voice()
    }

    /// Whether the server has live streams.
    pub fn streams(&self) -> bool {
        self.shared.engine().streams()
    }

    /// See [`Engine::dm_threads`].
    pub fn dm_threads(&self) -> bool {
        self.shared.engine().dm_threads()
    }

    /// See [`Engine::enter`].
    pub fn enter(&self, page: Option<&StreamPage>) {
        self.shared.engine().enter(page);
        self.shared.send.notify_one();
        self.shared.change();
    }

    /// See [`Engine::room`].
    pub fn room(&self) -> Option<Room> {
        self.shared.engine().room().cloned()
    }

    /// Asks for the lines before the first one of the stream on the screen.
    pub async fn older_lines(&self) -> Result<(), Code> {
        let first = self.shared.engine().room().and_then(|room| room.lines.first().filter(|_| room.more).map(|line| (room.stream, line.n)));
        let Some((stream, before)) = first else { return Ok(()) };
        if let Answer::StreamLines { lines, more, files } = self.get(Query::StreamLines { stream, before }).await? {
            self.shared.engine().older_lines(stream, before, lines, more, &files);
            self.shared.change();
        }
        Ok(())
    }

    /// See [`Engine::faces`].
    pub fn faces(&self) -> Vec<String> {
        self.shared.engine().faces()
    }

    /// See [`Engine::moved`].
    pub fn moved(&self) -> Option<(Id, Id)> {
        self.shared.engine().moved()
    }

    /// Notices the server sent since last asked. [`Client::changed`] says when there may be some.
    pub fn notices(&self) -> Vec<Notice> {
        self.shared.engine().notices()
    }

    /// Does something. It is stored when this returns, and is sent when it can be.
    pub fn act(&self, action: Action) -> rusqlite::Result<i64> {
        let mine = matches!(action, Action::StatusSet { .. });
        let done = self.with(|engine| engine.act(action, now()));
        if mine {
            self.shared.around.send_modify(|count| *count += 1);
        }
        done
    }

    pub fn retry(&self, seq: i64) -> rusqlite::Result<()> {
        self.with(|engine| engine.retry(seq, now()))
    }

    /// Which word something was refused for.
    pub fn refused_word(&self, seq: i64) -> Option<String> {
        self.shared.engine().refused_word(seq).map(str::to_owned)
    }

    pub fn drop_unsent(&self, seq: i64) -> rusqlite::Result<()> {
        self.with(|engine| engine.store.unqueue(seq))
    }

    pub fn open(&self, space: Id, channel: Id) -> rusqlite::Result<()> {
        self.with(|engine| engine.open(space, channel))
    }

    pub fn close_channel(&self, channel: Id) -> rusqlite::Result<()> {
        self.with(|engine| {
            engine.close(channel);
            Ok(())
        })
    }

    /// Fetches older messages. False if there are none, or some are on their way.
    pub fn older(&self, space: Id, channel: Id) -> rusqlite::Result<bool> {
        let asked = self.shared.engine().older(space, channel)?;
        if asked {
            self.shared.send.notify_one();
        }
        Ok(asked)
    }

    /// Fetches the messages around one, apart from what is stored. False without a connection.
    pub fn jump(&self, space: Id, channel: Id, n: i64) -> bool {
        let asked = self.shared.engine().jump(space, channel, n);
        self.shared.send.notify_one();
        self.shared.change();
        asked
    }

    /// How many messages are pinned in an open channel, as far as the server says.
    pub fn pins(&self, channel: Id) -> i64 {
        self.shared.engine().pins.get(&channel).copied().unwrap_or(0).max(0)
    }

    /// The window from the middle of a channel, if there is one: its messages with what is unsent for them,
    /// then whether nothing comes before them, and nothing after.
    pub fn past(&self, channel: Id) -> rusqlite::Result<Option<(Vec<Shown>, bool, bool)>> {
        let engine = self.shared.engine();
        let Some(past) = engine.past(channel) else { return Ok(None) };
        // What is in a thread shows there.
        let messages = past.messages.iter().filter(|message| message.thread.is_none()).cloned().collect();
        let (start, end) = (past.start, past.end);
        Ok(Some((engine.store.with_unsent(channel, messages, None)?, start, end)))
    }

    /// A page further in the window. False if there is none or one is on its way.
    pub fn past_more(&self, older: bool) -> bool {
        let asked = self.shared.engine().past_more(older);
        if asked {
            self.shared.send.notify_one();
        }
        asked
    }

    /// Shows a message's thread. It goes on while the channel is open.
    pub fn open_thread(&self, space: Id, channel: Id, root: Id) -> rusqlite::Result<()> {
        self.shared.engine().open_thread(space, channel, root)?;
        self.shared.send.notify_one();
        self.shared.change();
        Ok(())
    }

    /// The thread on the screen. `None` also once its message is gone.
    pub fn thread(&self) -> rusqlite::Result<Option<ThreadShown>> {
        let engine = self.shared.engine();
        let Some(thread) = engine.thread() else { return Ok(None) };
        let root = engine.store.with_unsent(thread.channel, thread.about.iter().cloned().collect(), None)?.pop();
        let messages = engine.store.with_unsent(thread.channel, thread.messages.clone(), Some(Some(thread.root)))?;
        Ok(Some(ThreadShown { root: thread.root, about: root, messages, more: thread.more, asked: thread.asked }))
    }

    /// Fetches what comes before it. False if there is nothing to fetch right now.
    pub fn thread_more(&self) -> bool {
        let asked = self.shared.engine().thread_more();
        if asked {
            self.shared.send.notify_one();
        }
        asked
    }

    pub fn close_thread(&self) {
        self.shared.engine().close_thread();
        self.shared.change();
    }

    /// Those whose messages aren't to be shown.
    pub fn blocked(&self) -> rusqlite::Result<Vec<Account>> {
        self.shared.engine().store.blocked()
    }

    pub fn leave_past(&self) {
        self.shared.engine().leave_past();
        self.shared.change();
    }

    pub fn emotes(&self, space: Id) -> rusqlite::Result<Vec<Emote>> {
        self.shared.engine().store.emotes(space)
    }

    /// Looks something up on the server: `home_offline` if it can't be reached.
    pub async fn get(&self, query: Query) -> Result<Answer, Code> {
        self.answered(|engine| engine.get(query)).await
    }

    /// See [`Engine::act_now`]. `home_offline` if it can't be told whether it was done: doing it again is safe.
    pub async fn act_now(&self, action: Action) -> Result<(), Code> {
        self.answered(|engine| engine.act_now(action)).await.map(drop)
    }

    async fn answered(&self, ask: impl FnOnce(&mut Engine) -> Option<u64>) -> Result<Answer, Code> {
        let answer = {
            let mut engine = self.shared.engine();
            let id = ask(&mut engine).ok_or(Code::HomeOffline)?;
            let (send, answer) = oneshot::channel();
            self.shared.waiting().insert(id, send);
            answer
        };
        self.shared.send.notify_one();
        answer.await.unwrap_or(Err(Code::HomeOffline))
    }

    /// Who is signed in, once the server has said.
    pub fn account(&self) -> rusqlite::Result<Option<Account>> {
        self.shared.engine().store.account()
    }

    pub fn place(&self, space: Id) -> rusqlite::Result<Option<Place>> {
        self.shared.engine().store.place(space)
    }

    pub fn spaces(&self) -> rusqlite::Result<Vec<Space>> {
        self.shared.engine().store.spaces()
    }

    pub fn channels(&self, space: Id) -> rusqlite::Result<Vec<Badge>> {
        self.shared.engine().store.channels(space)
    }

    pub fn messages(&self, channel: Id, before: Option<i64>, most: usize) -> rusqlite::Result<Vec<Shown>> {
        self.shared.engine().store.messages(channel, before, most)
    }

    /// How many things wait to be sent, those that were refused included.
    pub fn unsent(&self) -> rusqlite::Result<usize> {
        self.shared.engine().store.outbox().map(|outbox| outbox.len())
    }
}

/// A message's thread, as the app draws it.
#[derive(Debug, Clone, PartialEq)]
pub struct ThreadShown {
    pub root: Id,
    /// The message it is about, once that is here.
    pub about: Option<Shown>,
    pub messages: Vec<Shown>,
    /// There are some before these.
    pub more: bool,
    /// A page is on its way.
    pub asked: bool,
}

/// Why a connection ended.
enum Over {
    Lost,
    Asked(Option<u64>),
    Stop(Code),
    /// It hung, and there is reason to try again now.
    Stale,
}

async fn run(shared: Arc<Shared>, options: Options) {
    let (first, longest) = options.wait;
    let mut wait = first;
    loop {
        shared.set(Status::Connecting);
        let mut greeted = false;
        let over = connection(&shared, &options, &mut greeted).await;
        shared.lost();
        if greeted {
            wait = first;
        }
        // A random part, so that a restarted server isn't hit by everyone at once.
        let pause = match over {
            Over::Stop(code) => return shared.set(Status::Stopped(code)),
            Over::Asked(Some(ms)) => Duration::from_millis(ms).mul_f64(rand::random_range(0.0..=1.0)),
            Over::Stale => continue,
            Over::Asked(None) | Over::Lost => wait.mul_f64(rand::random_range(0.5..=1.0)),
        };
        wait = (wait * 2).min(longest);
        shared.set(Status::Offline);
        tokio::select! {
            () = sleep(pause) => {}
            () = shared.hurry.notified() => {}
        }
    }
}

async fn connection(shared: &Shared, options: &Options, greeted: &mut bool) -> Over {
    let hello = shared.engine().hello(options.token.clone());
    let hello = match hello {
        Ok(hello) => hello,
        Err(error) => return broken(&error),
    };
    let start = within(CONNECT, async {
        let (mut to, from) = connect(&options.address).await?;
        to.send(encode(&hello)).await.then_some((to, from))
    });
    let (mut start, began) = (std::pin::pin!(start), now());
    let started = loop {
        tokio::select! {
            started = &mut start => break started,
            // It may hang on a network that is gone. A young one is left to it.
            () = shared.hurry.notified() => if now() - began > STALE {
                return Over::Stale;
            }
        }
    };
    let Some(Some((mut to, mut from))) = started else { return Over::Lost };
    talk(shared, &mut to, &mut from, greeted).await
}

async fn talk(shared: &Shared, to: &mut Out, from: &mut In, greeted: &mut bool) -> Over {
    // Until when the server may be silent, and whether it has been asked for a word.
    let until = |patience: Duration| now() + patience.as_millis() as i64;
    let (mut silent, mut asked) = (until(QUIET), false);
    loop {
        let (out, next) = {
            let mut engine = shared.engine();
            (engine.outgoing(), engine.next_flush())
        };
        for next in &out {
            if !to.send(encode(next)).await {
                return Over::Lost;
            }
        }
        let left = |then: i64| Duration::from_millis((then - now()).max(1) as u64);
        let rest = next.map_or(Duration::MAX, left);
        tokio::select! {
            got = within(left(silent), from.next()) => {
                let bytes = match got {
                    Some(Some(bytes)) => bytes,
                    Some(None) => return Over::Lost,
                    None if asked => return Over::Lost,
                    None => {
                        (silent, asked) = (until(PONG), true);
                        if !to.send(encode(&FromApp::Ping)).await {
                            return Over::Lost;
                        }
                        continue;
                    }
                };
                (silent, asked) = (until(QUIET), false);
                if bytes.is_empty() {
                    continue;
                }
                let frame: FromServer = match decode(&bytes) {
                    Ok(frame) => frame,
                    Err(error) => {
                        tracing::warn!("a frame from the server doesn't read: {error}");
                        return Over::Lost;
                    }
                };
                let welcome = matches!(frame, FromServer::Welcome { .. });
                let around = matches!(frame, FromServer::Here { .. } | FromServer::Typing { .. } | FromServer::Reads { .. });
                let nothing = around || matches!(frame, FromServer::Pong);
                let (verdict, answers, named) = {
                    let mut engine = shared.engine();
                    let before = engine.named();
                    (engine.receive(frame, now()), engine.answers(), engine.named() != before)
                };
                // What someone waited for goes to them. Nothing else is different, so nobody has to look again, unless
                // it says that somebody is called something else.
                let nothing = (nothing || !answers.is_empty()) && !named;
                for (id, answer) in answers {
                    if let Some(waiting) = shared.waiting().remove(&id) {
                        let _ = waiting.send(answer);
                    }
                }
                if welcome {
                    *greeted = true;
                    shared.set(Status::Online);
                }
                if around {
                    shared.around.send_modify(|count| *count += 1);
                }
                if !nothing {
                    shared.change();
                }
                match verdict {
                    Ok(Verdict::Go) => {}
                    Ok(Verdict::Again(wait)) => return Over::Asked(wait),
                    Ok(Verdict::Stop(code)) => return Over::Stop(code),
                    Err(error) => return broken(&error),
                }
            }
            () = shared.send.notified() => {}
            () = shared.hurry.notified() => {
                (silent, asked) = (until(PONG), true);
                if !to.send(encode(&FromApp::Ping)).await {
                    return Over::Lost;
                }
            }
            () = sleep(rest) => {
                if let Err(error) = shared.engine().flush(now()) {
                    return broken(&error);
                }
            }
        }
    }
}

/// The store couldn't be written: a full disk, most likely. Nothing was half stored, so it can try again.
fn broken(error: &rusqlite::Error) -> Over {
    tracing::error!("the app's database: {error}");
    Over::Lost
}
