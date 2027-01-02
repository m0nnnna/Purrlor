//! Other servers. `docs/protocol.md`, "Between servers".
//!
//! Each side follows the other: over a WebSocket it opened, a server is sent what its people may know of the
//! Spaces they are in there, and of posts. Those land in the same tables as everything else, so reading them is
//! no different. What someone does to a thing that lives elsewhere is passed on to where it lives, which has the
//! final word.
mod copy;
mod files;
mod give;
mod news;
mod people;
pub mod relay;
mod send;
mod sign;

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    sync::{Arc, Mutex, PoisonError, RwLock, atomic::{AtomicBool, Ordering}},
    time::Duration,
};

use axum::{Router, extract::DefaultBodyLimit, http::{HeaderMap, HeaderValue}, routing::{get, post}};
use data_encoding::{BASE64, HEXLOWER};
use ed25519_dalek::{SigningKey, VerifyingKey};
use hkdf::Hkdf;
use purrlor_protocol::{AboutServer, Code, Id, MAX_PEER_FRAME, PEER_PROTOCOL};
use reqwest::{Client, Url};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, types::Uuid};
use tokio::{sync::{Mutex as Turn, Notify, watch}, task::AbortHandle, time::Instant};

pub use copy::{held, reach};
pub use files::{Brought, bring, note as note_file};
pub use people::{find_elsewhere, find_here, spaces_elsewhere, keys_of, look_again, person};
pub use send::{Route, answer, ask, for_here, forward, missing_keys, ready, route, route_query, stranger, tell};

use crate::{App, config::Config, error::{Error, Result}, guard, hub::Stop, log::now, outgoing::{To, Way}, web};

/// How often the table of peers is looked at: the command line writes to it.
const LOOK: Duration = Duration::from_secs(3);
/// How long an ordinary answer may take.
const PATIENCE: Duration = Duration::from_secs(15);

/// A server an admin here has approved.
pub struct Peer {
    pub id: Id,
    /// The part after the colon in its people's names.
    pub domain: String,
    /// `https://other.example`
    origin: String,
    key: VerifyingKey,
    /// Our admin wants its public posts, and shares ours.
    everyone: bool,
    /// A relay told of it. Nobody here chose it, so it may only be on the public internet, and gets less room.
    relayed: bool,
    /// Theirs does.
    theirs: AtomicBool,
    calls: Mutex<Option<String>>,
    /// What it said that it knows, when it last connected.
    knows: Mutex<Vec<String>>,
    /// Our connection to it stands.
    up: watch::Sender<bool>,
    /// It said something, so it is worth trying again right away.
    awake: Notify,
    /// Something waits in its outbox.
    waiting: Notify,
    /// Something new was copied from it.
    arrived: watch::Sender<u64>,
    changed: Mutex<Changed>,
    /// One at a time for each channel or file that is fetched.
    turns: Mutex<HashMap<String, Arc<Turn<()>>>>,
    tasks: Mutex<Vec<AbortHandle>>,
}

/// What the news and changed messages of late were about, so that an answer from before isn't taken for how things
/// are.
#[derive(Default)]
struct Changed {
    count: u64,
    recent: VecDeque<(u64, Id)>,
}

/// As many of them are remembered.
const CHANGED: usize = 1000;

impl Peer {
    /// Where the news is now.
    fn mark(&self) -> u64 {
        lock(&self.changed).count
    }

    fn note(&self, about: Id) {
        let mut changed = lock(&self.changed);
        changed.count += 1;
        let count = changed.count;
        changed.recent.push_back((count, about));
        if changed.recent.len() > CHANGED {
            changed.recent.pop_front();
        }
    }

    /// Which of these there was news of since then. All of them, if that is too long ago to say.
    fn changed_since(&self, mark: u64, these: &[Id]) -> BTreeSet<Id> {
        let changed = lock(&self.changed);
        if changed.recent.front().is_some_and(|(first, _)| *first > mark + 1) {
            return these.iter().copied().collect();
        }
        changed.recent.iter().filter(|(count, about)| *count > mark && these.contains(about)).map(|(_, about)| *about).collect()
    }

    /// Whether each side's Everyone feed has the other's public posts.
    fn shares(&self) -> bool {
        self.everyone && self.theirs.load(Ordering::Relaxed)
    }

    /// Whether it knows something that was added later.
    pub fn knows(&self, what: &str) -> bool {
        lock(&self.knows).iter().any(|one| one == what)
    }

    /// Whether there is room for something more that nobody here asked for. One that an admin chose has all there is.
    fn room(&self, app: &App, what: &str, limit: (f64, f64)) -> bool {
        !self.relayed || app.buckets.take(format!("room {what} {}", self.id), limit).is_ok()
    }

    pub fn is_up(&self) -> bool {
        *self.up.borrow()
    }

    /// Whether this is how someone of that server is called.
    pub fn owns(&self, name: &str) -> bool {
        name.split_once(':').is_some_and(|(_, server)| server == self.domain)
    }

    async fn turn(&self, what: String) -> tokio::sync::OwnedMutexGuard<()> {
        let turn = {
            let mut turns = lock(&self.turns);
            turns.retain(|_, turn| Arc::strong_count(turn) > 1);
            turns.entry(what).or_default().clone()
        };
        turn.lock_owned().await
    }
}

/// Whether this is how someone of that server is called.
pub fn is_theirs(peer: &Peer, name: &str) -> bool {
    peer.owns(name)
}

fn lock<T>(what: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Peers {
    key: SigningKey,
    http: Client,
    /// For servers that nobody here chose: this one goes to the public internet and nowhere else.
    guarded: Client,
    way: Way,
    all: RwLock<HashMap<String, Arc<Peer>>>,
    /// Random values of requests from the last minutes, and when those were made.
    seen: Mutex<HashMap<String, i64>>,
    /// Requests from before this server started are refused: whether they were here before isn't known.
    since: i64,
    /// Goes up when who is in which Space may have changed.
    moved: watch::Sender<u64>,
    /// Goes up when there is more in the list of news.
    numbered: watch::Sender<u64>,
    /// Something may have to be numbered.
    touched: Notify,
    /// What goes on for as long as the server runs.
    tasks: Mutex<Vec<AbortHandle>>,
    /// Not again while the table is being looked at.
    looking: Turn<()>,
    pub relays: relay::Relays,
    /// When the server of someone was last asked how they look, by their name.
    looked: Mutex<HashMap<String, Instant>>,
    /// What pages of the web app may do, which depends on where calls of other servers are.
    policy: RwLock<HeaderValue>,
}

/// The key is worked out from the server's secret, so there is nothing more to keep or back up.
fn key(secret: &[u8; 32]) -> SigningKey {
    let mut bytes = [0; 32];
    Hkdf::<Sha256>::new(None, secret).expand(b"purrlor server key", &mut bytes).expect("32 bytes are few");
    SigningKey::from_bytes(&bytes)
}

/// What two admins compare: the same for the same key, and hopeless to imitate.
pub fn fingerprint(key: &[u8]) -> String {
    let all = HEXLOWER.encode(&Sha256::digest(key)[..16]);
    all.as_bytes().chunks(4).map(|four| String::from_utf8_lossy(four).into_owned()).collect::<Vec<_>>().join(" ")
}

fn client(way: &Way, secure: bool) -> std::result::Result<Client, String> {
    let builder = Client::builder().user_agent("Purrlor").redirect(reqwest::redirect::Policy::none()).connect_timeout(Duration::from_secs(5)).http1_only().https_only(secure);
    way.set(builder, To::Approved)?.build().map_err(|error| format!("asking other servers can't be set up: {error}"))
}

/// A client for servers that a relay tells of. One that is itself tried out without https takes any.
fn guarded(config: &Config, way: &Way) -> std::result::Result<Client, String> {
    if !config.secure() {
        return client(way, false);
    }
    guard::client(way, Default::default())?.user_agent("Purrlor").http1_only().https_only(true).build().map_err(|error| format!("asking other servers can't be set up: {error}"))
}

impl Peers {
    /// What requests to this server go through.
    fn http(&self, peer: &Peer) -> &Client {
        if peer.relayed { &self.guarded } else { &self.http }
    }

    pub fn new(config: &Config, way: Way) -> std::result::Result<Self, String> {
        Ok(Self {
            key: key(&config.secret), http: client(&way, config.secure())?, guarded: guarded(config, &way)?, way, all: Default::default(), seen: Default::default(), since: now() / 1000,
            moved: watch::Sender::new(0), numbered: watch::Sender::new(0), touched: Notify::new(), looking: Default::default(), relays: Default::default(), looked: Default::default(), tasks: Default::default(),
            policy: RwLock::new(web::policy(config.voice.as_ref(), &[])),
        })
    }

    pub fn find(&self, domain: &str) -> Option<Arc<Peer>> {
        self.all.read().unwrap_or_else(PoisonError::into_inner).get(domain).cloned()
    }

    pub fn list(&self) -> Vec<Arc<Peer>> {
        self.all.read().unwrap_or_else(PoisonError::into_inner).values().cloned().collect()
    }

    /// How many of them can be heard now.
    pub fn up(&self) -> usize {
        self.list().iter().filter(|peer| peer.is_up()).count()
    }

    pub fn none(&self) -> bool {
        self.all.read().unwrap_or_else(PoisonError::into_inner).is_empty()
    }

    /// Someone may have come into a Space or left one.
    pub fn moved(&self) {
        self.moved.send_modify(|count| *count += 1);
    }

    /// Something was stored that other servers may want to know of.
    pub fn touched(&self) {
        self.touched.notify_one();
        self.all.read().unwrap_or_else(PoisonError::into_inner).values().for_each(|peer| peer.waiting.notify_one());
    }

    /// Lets go of everything that runs for other servers.
    pub fn close(&self) {
        lock(&self.tasks).drain(..).for_each(|task| task.abort());
        for peer in self.list() {
            lock(&peer.tasks).drain(..).for_each(|task| task.abort());
        }
    }

    pub fn policy(&self) -> HeaderValue {
        self.policy.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Which server a signed request is from. Everything about it has to be right, or it is as if from nobody.
    fn from(&self, app: &App, method: &str, path: &str, headers: &HeaderMap) -> Result<(Arc<Peer>, String)> {
        let claim = sign::read(headers).ok_or(Code::Forbidden)?;
        let peer = self.find(&claim.who).ok_or(Code::Forbidden)?;
        if !claim.good(&peer.key, method, &format!("{}{path}", origin(&app.config.origin))) {
            return Err(Code::Forbidden.into());
        }
        let digest = claim.digest.clone();
        self.once(claim)?;
        if !peer.is_up() {
            peer.awake.notify_one();
        }
        Ok((peer, digest))
    }
}

/// An address without the slash at its end, to put a path behind.
fn origin(url: &Url) -> String {
    url.origin().ascii_serialization()
}

/// Whether this is the host of an address, with its port if it has an unusual one.
fn is_at(url: &Url, host: &str) -> bool {
    origin(url).split_once("://").is_some_and(|(_, own)| own == host)
}

pub fn routes() -> Router<App> {
    Router::new()
        .route("/.well-known/purrlor", get(about))
        .route("/api/v1/relay", post(relay::asked))
        .route("/api/v1/peer/live", get(give::live))
        .route("/api/v1/peer/ask", post(give::ask).layer(DefaultBodyLimit::max(MAX_PEER_FRAME)))
        .route("/api/v1/peer/media/{hash}", get(files::lend))
}

async fn about(axum::extract::State(app): axum::extract::State<App>) -> axum::Json<AboutServer> {
    axum::Json(AboutServer {
        server: app.config.domain.clone(),
        protocols: vec![PEER_PROTOCOL],
        origin: origin(&app.config.origin),
        key: BASE64.encode(app.peers.key.verifying_key().as_bytes()),
        calls: own_calls(&app),
        relay: relay::is_relay(&app).await,
    })
}

/// Where calls of Spaces here are.
fn own_calls(app: &App) -> Option<String> {
    app.config.voice.as_ref().map(|voice| origin(&voice.address))
}

pub fn start(app: App) {
    let number = tokio::spawn(news::number(app.clone())).abort_handle();
    let own = app.clone();
    let look = tokio::spawn(async move {
        let mut often = tokio::time::interval(LOOK);
        loop {
            often.tick().await;
            if let Err(error) = look(&own).await {
                tracing::warn!("other servers: {:?}", error.0);
            }
        }
    }).abort_handle();
    // By itself, so that a relay that takes its time holds nothing up.
    let own = app.clone();
    let ask = tokio::spawn(async move {
        let mut often = tokio::time::interval(LOOK);
        loop {
            often.tick().await;
            own.look_at_relays().await;
        }
    }).abort_handle();
    lock(&app.peers.tasks).extend([number, look, ask]);
}

type Row = (Uuid, String, String, Vec<u8>, bool, bool, Option<String>, bool, bool);

/// Does what the table of peers says: begins with new ones, and clears up after those that were removed.
pub async fn look(app: &App) -> Result<()> {
    let _one = app.peers.looking.lock().await;
    let rows: Vec<Row> = sqlx::query_as("select id, domain, origin, key, everyone, theirs, calls, removed, relay is not null from peers").fetch_all(&app.db).await?;
    let mut changed = false;
    let mut there = BTreeMap::new();
    for (id, domain, origin, key, everyone, theirs, calls, removed, relayed) in rows {
        if removed {
            end(app, &domain);
            copy::forget_server(app, &domain).await?;
            crate::directory::forget(&mut *app.db.acquire().await?, &domain).await?;
            sqlx::query("delete from peers where id = $1").bind(id).execute(&app.db).await?;
            tracing::info!("{domain} is no peer any more");
            changed = true;
            continue;
        }
        there.insert(domain, (id, origin, key, (everyone, relayed), theirs, calls));
    }
    for peer in app.peers.list() {
        let same = there.get(&peer.domain).is_some_and(|(id, origin, key, everyone, ..)| (*id, origin, &key[..], *everyone) == (peer.id.0, &peer.origin, &peer.key.as_bytes()[..], (peer.everyone, peer.relayed)));
        if same {
            there.remove(&peer.domain);
        } else {
            end(app, &peer.domain);
        }
    }
    for (domain, (id, origin, key, (everyone, relayed), theirs, calls)) in there {
        let Some(key) = key.try_into().ok().and_then(|key| VerifyingKey::from_bytes(&key).ok()) else {
            tracing::warn!("{domain} has no key that can be used");
            continue;
        };
        let peer = Arc::new(Peer {
            id: Id(id), domain: domain.clone(), origin, key, everyone, relayed, theirs: AtomicBool::new(theirs), calls: Mutex::new(calls), knows: Default::default(), up: watch::Sender::new(false),
            awake: Notify::new(), waiting: Notify::new(), arrived: watch::Sender::new(0), changed: Default::default(), turns: Default::default(), tasks: Default::default(),
        });
        app.peers.all.write().unwrap_or_else(PoisonError::into_inner).insert(domain, peer.clone());
        let tasks = [
            tokio::spawn(copy::follow(app.clone(), peer.clone())).abort_handle(),
            tokio::spawn(copy::fill(app.clone(), peer.clone())).abort_handle(),
            tokio::spawn(send::outbox(app.clone(), peer.clone())).abort_handle(),
        ];
        lock(&peer.tasks).extend(tasks);
        changed = true;
    }
    if changed {
        allow_calls(app);
    }
    Ok(())
}

/// Ends every connection with a server. What was copied stays.
fn end(app: &App, domain: &str) {
    let Some(peer) = app.peers.all.write().unwrap_or_else(PoisonError::into_inner).remove(domain) else { return };
    lock(&peer.tasks).drain(..).for_each(|task| task.abort());
    peer.up.send_replace(false);
    app.hub.stop(Stop::SignedOut, |account, _| account == peer.id);
}

/// Lets pages of the web app connect to calls of the peers there are.
fn allow_calls(app: &App) {
    let mut calls: Vec<String> = app.peers.list().iter().filter_map(|peer| lock(&peer.calls).clone()).collect();
    calls.sort();
    *app.peers.policy.write().unwrap_or_else(PoisonError::into_inner) = web::policy(app.config.voice.as_ref(), &calls);
}

/// Notes what a peer said of itself when a connection began.
async fn told(app: &App, peer: &Peer, everyone: bool, calls: Option<String>) -> Result<()> {
    // It goes into the policy of our pages, so it is exactly an address of a server and nothing else.
    let calls = calls.and_then(|calls| Url::parse(&calls).ok()).filter(|calls| calls.scheme() == "wss" || (calls.scheme() == "ws" && !app.config.secure())).map(|calls| origin(&calls))
        // An address may have `;`, `,` or `*` in its host, and there those mean something.
        .filter(|calls| calls.split_once("://").is_some_and(|(_, host)| sign::is_domain(host)));
    peer.theirs.store(everyone, Ordering::Relaxed);
    let new = std::mem::replace(&mut *lock(&peer.calls), calls.clone()) != calls;
    sqlx::query("update peers set theirs = $2, calls = $3, heard_at = now() where id = $1").bind(peer.id.0).bind(everyone).bind(calls).execute(&app.db).await?;
    if new {
        allow_calls(app);
    }
    Ok(())
}

/// Stops with everything that is too old to matter.
pub async fn tidy(app: &App) -> Result<()> {
    sqlx::query("delete from outbox where at < $1").bind(now() - 7 * 24 * 60 * 60 * 1000).execute(&app.db).await?;
    sqlx::query("delete from lent where at < now() - interval '7 days'").execute(&app.db).await?;
    news::tidy(app).await
}

/// What the command line says of a server, before it is approved and after.
pub struct Known {
    pub domain: String,
    pub origin: String,
    pub fingerprint: String,
    pub everyone: bool,
    /// Whether the other side wants that too.
    pub theirs: bool,
    /// Hours since it was last heard of.
    pub quiet: Option<i64>,
    /// The relay that told of it, if no admin here approved it.
    pub relay: Option<String>,
}

/// This server as others see it.
pub fn own(config: &Config) -> Known {
    Known { domain: config.domain.clone(), origin: origin(&config.origin), fingerprint: fingerprint(key(&config.secret).verifying_key().as_bytes()), everyone: false, theirs: false, quiet: None, relay: None }
}

pub async fn known(db: &PgPool) -> sqlx::Result<Vec<Known>> {
    type Row = (String, String, Vec<u8>, bool, bool, Option<i64>, Option<String>);
    let rows: Vec<Row> = sqlx::query_as("select domain, origin, key, everyone, theirs, (extract(epoch from now() - heard_at) / 3600)::bigint, relay from peers where not removed order by domain").fetch_all(db).await?;
    Ok(rows.into_iter().map(|(domain, origin, key, everyone, theirs, quiet, relay)| Known { domain, origin, fingerprint: fingerprint(&key), everyone, theirs, quiet, relay }).collect())
}

/// Asks a server who it is.
pub async fn ask_about(config: &Config, address: &str) -> std::result::Result<AboutServer, String> {
    let address = if address.contains("://") { address.to_owned() } else { format!("https://{address}") };
    let url = Url::parse(&address).ok().filter(|url| url.has_host()).ok_or(format!("{address} is no address of a server"))?;
    let url = format!("{}/.well-known/purrlor", origin(&url));
    let answer = client(&Way::new(config, Default::default())?, config.secure())?.get(&url).timeout(PATIENCE).send().await.map_err(|error| format!("{url} doesn't answer: {error}"))?;
    let bytes = answer.bytes().await.map_err(|error| format!("{url}: {error}"))?;
    let about: AboutServer = serde_json::from_slice(&bytes).map_err(|_| format!("{url} is no Purrlor server, or one of before servers could know each other"))?;
    check(config, &about)?;
    Ok(about)
}

fn key_of(about: &AboutServer) -> Option<[u8; 32]> {
    BASE64.decode(about.key.as_bytes()).ok()?.try_into().ok()
}

fn check(config: &Config, about: &AboutServer) -> std::result::Result<(), String> {
    let fine = Url::parse(&about.origin).is_ok_and(|url| origin(&url) == about.origin && (url.scheme() == "https" || !config.secure()));
    if !sign::is_domain(&about.server) || !fine || key_of(about).is_none_or(|key| VerifyingKey::from_bytes(&key).is_err()) {
        return Err("what that server says of itself makes no sense".into());
    }
    if about.server == config.domain {
        return Err("that is this server".into());
    }
    if !about.protocols.contains(&PEER_PROTOCOL) {
        return Err(format!("{} speaks another version. Update the older of the two first", about.server));
    }
    Ok(())
}

pub fn fingerprint_of(about: &AboutServer) -> String {
    key_of(about).map(|key| fingerprint(&key)).unwrap_or_default()
}

/// Approves a server, or its new key or address. From then on no relay has a say in it.
pub async fn add(config: &Config, db: &PgPool, about: &AboutServer) -> std::result::Result<(), String> {
    check(config, about)?;
    let key = key_of(about).ok_or("no key")?;
    let done = sqlx::query("insert into peers (id, domain, origin, key) values ($1, $2, $3, $4) on conflict (domain) do update set origin = $3, key = $4, relay = null where not peers.removed")
        .bind(Id::new().0).bind(&about.server).bind(&about.origin).bind(&key[..]).execute(db).await.map_err(|error| error.to_string())?;
    if done.rows_affected() == 0 {
        return Err(format!("{} is still being removed. Try again in a moment, with the server running", about.server));
    }
    sqlx::query("delete from peer_blocks where domain = $1").bind(&about.server).execute(db).await.map_err(|error| error.to_string())?;
    Ok(())
}

/// False if there is no such peer.
pub async fn share(db: &PgPool, domain: &str, everyone: bool) -> sqlx::Result<bool> {
    Ok(sqlx::query("update peers set everyone = $2 where domain = $1 and not removed").bind(domain).bind(everyone).execute(db).await?.rows_affected() == 1)
}

/// Has nothing to do with a server any more, until an admin approves it again: no relay brings it back. The running
/// server does the rest within seconds, and one that is off when it starts. False if it was no peer.
pub async fn remove(db: &PgPool, domain: &str) -> sqlx::Result<bool> {
    let mut tx = db.begin().await?;
    let there = sqlx::query("update peers set removed = true where domain = $1 and not removed").bind(domain).execute(&mut *tx).await?.rows_affected() == 1;
    sqlx::query("insert into peer_blocks (domain) values ($1) on conflict do nothing").bind(domain).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(there)
}

fn malformed(peer: &Peer, what: &str) -> Error {
    tracing::warn!("{} says something that can't be: {what}", peer.domain);
    Code::BadRequest.into()
}
