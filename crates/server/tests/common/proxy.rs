//! A wire between servers that can be broken. Each server is reached through one of these, at the address it calls
//! its own, and whoever signs a request says which of the others it comes from.
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, atomic::{AtomicBool, AtomicU32, Ordering::Relaxed}},
    time::{Duration, Instant},
};

use rand::{RngExt, SeedableRng, rngs::StdRng};
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::{TcpListener, TcpStream, tcp::{OwnedReadHalf, OwnedWriteHalf}}, sync::watch, time::sleep};

/// What goes wrong between one server and this one.
#[derive(Default)]
pub struct Link {
    cut: watch::Sender<u64>,
    /// Nothing new gets through until then.
    down: Mutex<Option<Instant>>,
    /// Answers to requests are lost until then, one in three of them.
    lossy: Mutex<Option<Instant>>,
    /// Nothing comes back until then.
    stuck: Mutex<Option<Instant>>,
    /// Every piece that comes back takes this long, in milliseconds.
    delay: AtomicU32,
    /// So many of the next answers are lost.
    lose: AtomicU32,
    /// What the followed server says on its own waits.
    hold_live: AtomicBool,
    /// Answers to requests wait.
    hold_answers: AtomicBool,
}

fn later(until: &Mutex<Option<Instant>>, on_for: Duration) {
    *until.lock().unwrap() = Some(Instant::now() + on_for);
}

fn still(until: &Mutex<Option<Instant>>) -> bool {
    until.lock().unwrap().is_some_and(|until| until > Instant::now())
}

impl Link {
    /// Every connection there is ends, wherever it is.
    pub fn cut(&self) {
        self.cut.send_modify(|count| *count += 1);
    }

    /// Cut, and no new ones for a while.
    pub fn down(&self, on_for: Duration) {
        later(&self.down, on_for);
        self.cut();
    }

    pub fn lossy(&self, on_for: Duration) {
        later(&self.lossy, on_for);
    }

    pub fn stuck(&self, on_for: Duration) {
        later(&self.stuck, on_for);
    }

    pub fn slow(&self, milliseconds: u32) {
        self.delay.store(milliseconds, Relaxed);
    }

    /// The next request arrives, and its answer doesn't.
    pub fn lose_answers(&self, count: u32) {
        self.lose.store(count, Relaxed);
    }

    pub fn hold_live(&self, hold: bool) {
        self.hold_live.store(hold, Relaxed);
    }

    pub fn hold_answers(&self, hold: bool) {
        self.hold_answers.store(hold, Relaxed);
    }

    pub fn heal(&self) {
        *self.down.lock().unwrap() = None;
        *self.lossy.lock().unwrap() = None;
        *self.stuck.lock().unwrap() = None;
        self.delay.store(0, Relaxed);
        self.lose.store(0, Relaxed);
        self.hold_live(false);
        self.hold_answers(false);
        self.cut();
    }
}

pub struct Proxy {
    /// `http://localhost:4711`
    pub origin: String,
    pub to: Mutex<String>,
    links: Mutex<HashMap<String, Arc<Link>>>,
    /// Connections break after a random number of bytes.
    pub breaks: AtomicBool,
    random: Mutex<StdRng>,
    pub lost_answers: AtomicU32,
    pub broken: AtomicU32,
}

impl Proxy {
    pub async fn new(seed: u64) -> Arc<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://localhost:{}", listener.local_addr().unwrap().port());
        // `localhost` may be tried as `::1` first, which is refused at once.
        let proxy = Arc::new(Self { origin, to: Default::default(), links: Default::default(), breaks: Default::default(), random: Mutex::new(StdRng::seed_from_u64(seed)), lost_answers: Default::default(), broken: Default::default() });
        let this = proxy.clone();
        tokio::spawn(async move {
            while let Ok((from, _)) = listener.accept().await {
                let _ = from.set_nodelay(true);
                tokio::spawn(this.clone().carry(from));
            }
        });
        proxy
    }

    /// What is between the server of this name and the one behind here.
    pub fn link(&self, from: &str) -> Arc<Link> {
        self.links.lock().unwrap().entry(from.into()).or_default().clone()
    }

    fn chance(&self, one_in: u32) -> bool {
        self.random.lock().unwrap().random_range(0..one_in) == 0
    }

    /// How many bytes one way of a connection carries.
    fn budget(&self, most: usize) -> usize {
        if !self.breaks.load(Relaxed) || self.chance(3) {
            return usize::MAX;
        }
        self.random.lock().unwrap().random_range(100..most)
    }

    async fn carry(self: Arc<Self>, from: TcpStream) -> Option<()> {
        let (mut from_in, from_out) = from.into_split();
        // The head of the first request says who it is from.
        let mut head = Vec::new();
        let mut buffer = [0; 4096];
        while !head.windows(4).any(|four| four == b"\r\n\r\n") {
            let got = from_in.read(&mut buffer).await.ok().filter(|got| *got > 0)?;
            head.extend_from_slice(&buffer[..got]);
        }
        let text = String::from_utf8_lossy(&head);
        let caller = text.split_once("keyid=\"").and_then(|(_, rest)| rest.split_once('"')).map_or("", |(name, _)| name);
        let link = self.link(caller);
        if still(&link.down) {
            return None;
        }
        let live = head.starts_with(b"GET /api/v1/peer/live");
        let mut cut = link.cut.subscribe();
        let to = self.to.lock().unwrap().clone();
        let server = TcpStream::connect(to).await.ok()?;
        let _ = server.set_nodelay(true);
        let (server_in, server_out) = server.into_split();
        let losing = AtomicBool::new(false);
        tokio::select! {
            _ = cut.changed() => {}
            () = self.up(&link, head, from_in, server_out, &losing) => {}
            () = self.down(&link, live, server_in, from_out, &losing) => {}
        }
        Some(())
    }

    /// Towards the server.
    async fn up(&self, link: &Link, head: Vec<u8>, mut from: OwnedReadHalf, mut to: OwnedWriteHalf, losing: &AtomicBool) {
        let mut left = self.budget(30_000);
        let mut piece = head;
        let mut buffer = [0; 4096];
        loop {
            if piece.starts_with(b"POST ") {
                let forced = link.lose.try_update(Relaxed, Relaxed, |left| left.checked_sub(1)).is_ok();
                losing.store(forced || (still(&link.lossy) && self.chance(3)), Relaxed);
            }
            let pass = piece.len().min(left);
            if to.write_all(&piece[..pass]).await.is_err() {
                return;
            }
            if pass < piece.len() {
                self.broken.fetch_add(1, Relaxed);
                return;
            }
            left -= pass;
            let Ok(got @ 1..) = from.read(&mut buffer).await else { return };
            piece = buffer[..got].to_vec();
        }
    }

    /// Back from it.
    async fn down(&self, link: &Link, live: bool, mut from: OwnedReadHalf, mut to: OwnedWriteHalf, losing: &AtomicBool) {
        let mut left = self.budget(80_000);
        let mut buffer = [0; 1500];
        loop {
            let Ok(got @ 1..) = from.read(&mut buffer).await else { return };
            // The server has done it, and whoever asked never hears.
            if !live && losing.load(Relaxed) {
                self.lost_answers.fetch_add(1, Relaxed);
                return;
            }
            while still(&link.stuck) || (if live { &link.hold_live } else { &link.hold_answers }).load(Relaxed) {
                sleep(Duration::from_millis(5)).await;
            }
            let delay = link.delay.load(Relaxed);
            if delay > 0 {
                sleep(Duration::from_millis(delay.into())).await;
            }
            let pass = got.min(left);
            if to.write_all(&buffer[..pass]).await.is_err() {
                return;
            }
            if pass < got {
                self.broken.fetch_add(1, Relaxed);
                return;
            }
            left -= pass;
        }
    }
}
