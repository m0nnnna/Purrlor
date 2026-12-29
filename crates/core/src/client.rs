//! The connection for desktop and Android: connects, hands frames to the engine, and connects again.
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use futures_util::{SinkExt, StreamExt};
use purrlor_protocol::{Account, Action, Answer, Code, FromApp, FromServer, Id, MAX_FRAME, Query, decode, encode};
use tokio::{sync::{Notify, oneshot, watch}, task::JoinHandle, time::{sleep, timeout}};
use tokio_tungstenite::{connect_async_with_config, tungstenite::{Message as Frame, protocol::WebSocketConfig}};

use crate::{Badge, Engine, Place, Shown, Store, Verdict, protocol::Space};

#[derive(Debug, Clone)]
pub struct Options {
    /// `wss://purr.example/api/v1/live`
    pub address: String,
    pub token: String,
    /// What the person's list of devices calls this one.
    pub app: String,
    /// The first and the longest wait before connecting again. It doubles in between.
    pub wait: (Duration, Duration),
}

impl Options {
    pub fn new(address: impl Into<String>, token: impl Into<String>, app: impl Into<String>) -> Self {
        Self { address: address.into(), token: token.into(), app: app.into(), wait: (Duration::from_millis(500), Duration::from_secs(30)) }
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

/// The server pings every 25 seconds. This long without a word and it is gone.
const SILENCE: Duration = Duration::from_secs(60);
const CONNECT: Duration = Duration::from_secs(15);

struct Shared {
    engine: Mutex<Engine>,
    /// Who waits for the answers to what was looked up. Lock the engine first.
    waiting: Mutex<HashMap<u64, oneshot::Sender<Result<Answer, Code>>>>,
    /// The engine has something to send.
    send: Notify,
    status: watch::Sender<Status>,
    /// Goes up whenever the store may have changed, for screens to look again.
    changed: watch::Sender<u64>,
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
    }

    fn set(&self, status: Status) {
        self.status.send_if_modified(|old| std::mem::replace(old, status) != status);
    }

    fn change(&self) {
        self.changed.send_modify(|count| *count += 1);
    }
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_millis() as i64)
}

/// A signed-in account on this device. Connects until it is dropped.
pub struct Client {
    shared: Arc<Shared>,
    running: JoinHandle<()>,
}

impl Drop for Client {
    fn drop(&mut self) {
        self.running.abort();
    }
}

impl Client {
    pub fn start(store: Store, options: Options) -> Self {
        // Which encryption code to use, unless another part of the app has chosen. Without one, connecting panics.
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let engine = Mutex::new(Engine::new(store, &options.app));
        let shared = Arc::new(Shared { engine, waiting: Mutex::default(), send: Notify::new(), status: watch::Sender::new(Status::Connecting), changed: watch::Sender::new(0) });
        let running = tokio::spawn(run(shared.clone(), options));
        Self { shared, running }
    }

    pub fn status(&self) -> watch::Receiver<Status> {
        self.shared.status.subscribe()
    }

    pub fn changed(&self) -> watch::Receiver<u64> {
        self.shared.changed.subscribe()
    }

    /// Changes the engine, then sends what that gave to send.
    fn with<T>(&self, work: impl FnOnce(&mut Engine) -> rusqlite::Result<T>) -> rusqlite::Result<T> {
        let done = work(&mut self.shared.engine());
        self.shared.send.notify_one();
        self.shared.change();
        done
    }

    /// Does something. It is stored when this returns, and is sent when it can be.
    pub fn act(&self, action: Action) -> rusqlite::Result<i64> {
        self.with(|engine| engine.act(action, now()))
    }

    pub fn retry(&self, seq: i64) -> rusqlite::Result<()> {
        self.with(|engine| engine.retry(seq, now()))
    }

    pub fn drop_unsent(&self, seq: i64) -> rusqlite::Result<()> {
        self.with(|engine| engine.store.unqueue(seq))
    }

    pub fn open(&self, space: Id, channel: Id) -> rusqlite::Result<()> {
        self.with(|engine| engine.open(space, channel))
    }

    pub fn close(&self, channel: Id) -> rusqlite::Result<()> {
        self.with(|engine| {
            engine.close(channel);
            Ok(())
        })
    }

    /// Fetches older messages. False if there are none, or some are on their way.
    pub fn older(&self, space: Id, channel: Id) -> rusqlite::Result<bool> {
        self.with(|engine| engine.older(space, channel))
    }

    /// Looks something up on the server: `home_offline` if it can't be reached.
    pub async fn get(&self, query: Query) -> Result<Answer, Code> {
        let answer = {
            let mut engine = self.shared.engine();
            let id = engine.get(query).ok_or(Code::HomeOffline)?;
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

/// Why a connection ended.
enum Over {
    Lost,
    Asked(Option<u64>),
    Stop(Code),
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
            Over::Asked(None) | Over::Lost => wait.mul_f64(rand::random_range(0.5..=1.0)),
        };
        wait = (wait * 2).min(longest);
        shared.set(Status::Offline);
        sleep(pause).await;
    }
}

async fn connection(shared: &Shared, options: &Options, greeted: &mut bool) -> Over {
    let limits = WebSocketConfig::default().max_message_size(Some(MAX_FRAME)).max_frame_size(Some(MAX_FRAME));
    let Ok(Ok((socket, _))) = timeout(CONNECT, connect_async_with_config(&options.address, Some(limits), true)).await else { return Over::Lost };
    let (mut to, mut from) = socket.split();
    let frame = |frame: &FromApp| Frame::binary(encode(frame));
    let hello = shared.engine().hello(Some(options.token.clone()));
    match hello {
        Ok(hello) if to.send(frame(&hello)).await.is_ok() => {}
        Ok(_) => return Over::Lost,
        Err(error) => return broken(&error),
    }
    loop {
        let (out, next) = {
            let mut engine = shared.engine();
            (engine.outgoing(), engine.next_flush())
        };
        for next in &out {
            if to.send(frame(next)).await.is_err() {
                return Over::Lost;
            }
        }
        let rest = next.map_or(Duration::MAX, |then| Duration::from_millis((then - now()).max(1) as u64));
        tokio::select! {
            got = timeout(SILENCE, from.next()) => {
                let bytes = match got {
                    Ok(Some(Ok(Frame::Binary(bytes)))) => bytes,
                    Ok(Some(Ok(Frame::Close(_)) | Err(_)) | None) | Err(_) => return Over::Lost,
                    Ok(Some(Ok(_))) => continue,
                };
                let frame: FromServer = match decode(&bytes) {
                    Ok(frame) => frame,
                    Err(error) => {
                        tracing::warn!("a frame from the server doesn't read: {error}");
                        return Over::Lost;
                    }
                };
                let welcome = matches!(frame, FromServer::Welcome { .. });
                let (verdict, answers) = {
                    let mut engine = shared.engine();
                    (engine.receive(frame, now()), engine.answers())
                };
                for (id, answer) in answers {
                    if let Some(waiting) = shared.waiting().remove(&id) {
                        let _ = waiting.send(answer);
                    }
                }
                if welcome {
                    *greeted = true;
                    shared.set(Status::Online);
                }
                shared.change();
                match verdict {
                    Ok(Verdict::Go) => {}
                    Ok(Verdict::Again(wait)) => return Over::Asked(wait),
                    Ok(Verdict::Stop(code)) => return Over::Stop(code),
                    Err(error) => return broken(&error),
                }
            }
            () = shared.send.notified() => {}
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
