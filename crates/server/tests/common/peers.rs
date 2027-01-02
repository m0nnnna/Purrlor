//! People on servers that know each other, and someone who signs requests as a server would.
use std::{future::Future, time::{Duration, Instant}};

use data_encoding::{BASE64, HEXLOWER};
use ed25519_dalek::{Signer, SigningKey};
use hkdf::Hkdf;
use purrlor_protocol::*;
use sha2::{Digest, Sha256};

use super::{Live, Server};

/// Something is so before long.
pub async fn soon<T, F: Future<Output = Option<T>>>(what: &str, mut look: impl FnMut() -> F) -> T {
    let begun = Instant::now();
    loop {
        if let Some(found) = look().await {
            return found;
        }
        assert!(begun.elapsed() < Duration::from_secs(20), "{what}: not in time");
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}

/// `http://localhost:4711`
pub fn own(server: &Server) -> String {
    server.config.origin.origin().ascii_serialization()
}

pub struct Cat {
    pub id: Id,
    pub name: String,
    pub token: String,
    pub session: Id,
    pub live: Live,
}

impl Cat {
    pub async fn new(server: &Server, name: &str) -> Self {
        let token = server.sign_up(name).await;
        Self::on(server, token).await
    }

    pub async fn on(server: &Server, token: String) -> Self {
        let mut live = server.live().await;
        live.hello(&token, &[]).await;
        let FromServer::Welcome { session, .. } = live.next().await else { panic!() };
        let FromServer::Snapshot { state: Snapshot::Account { account, .. }, .. } = live.next().await else { panic!() };
        Self { id: account.id, name: account.name, token, session, live }
    }

    /// The same person with a new connection.
    pub async fn back(&mut self, server: &Server) {
        *self = Self::on(server, self.token.clone()).await;
    }

    pub async fn ok(&mut self, action: Action) -> i64 {
        let what = format!("{action:?}");
        self.live.act(action).await.unwrap_or_else(|code| panic!("{what}: {code:?}"))
    }

    pub async fn no(&mut self, action: Action, code: Code) {
        let what = format!("{action:?}");
        assert_eq!(self.live.act(action).await, Err(code), "{what}");
    }

    pub async fn join(&mut self, space: Id, server: &str) {
        self.ok(Action::SpaceJoin { space, invite: None, server: Some(server.into()) }).await;
    }

    /// A Space as they have it, from the beginning.
    pub async fn sees(&self, server: &Server, space: Id) -> Option<(Space, Vec<Role>, Member, Vec<Channel>)> {
        let mut live = server.live().await;
        live.hello(&self.token, &[]).await;
        let (_, first) = (live.next().await, live.next().await);
        let FromServer::Snapshot { state: Snapshot::Account { spaces, .. }, .. } = first else { panic!("{first:?}") };
        for _ in spaces {
            match live.next().await {
                FromServer::Snapshot { state: Snapshot::Space { space: there, roles, me, channels, .. }, .. } if there.id == space => return Some((there, roles, me, channels)),
                FromServer::Snapshot { state: Snapshot::Space { .. }, .. } => {}
                // They were put out of it since the first answer.
                FromServer::Gone { .. } => {}
                other => panic!("{other:?}"),
            }
        }
        None
    }

    pub async fn texts(&mut self, space: Id, channel: Id) -> Vec<(i64, String, String)> {
        let (_, _, messages) = self.live.open(space, channel, 0).await;
        messages.into_iter().map(|message| (message.n, message.by, message.text)).collect()
    }

    pub async fn page(&mut self, feed: Feed, before: Option<i64>) -> Vec<Post> {
        match self.live.get(Query::Feed { feed, before, files: false, videos: false, mine: false }).await.unwrap() {
            Answer::Feed { posts, .. } => posts,
            other => panic!("{other:?}"),
        }
    }

    pub async fn post(&mut self, audience: Audience, text: &str) -> Id {
        let post = Id::new();
        self.ok(make(post, audience, text)).await;
        post
    }

    pub async fn one(&mut self, post: Id) -> Result<(Post, Vec<Comment>), Code> {
        self.live.get(Query::Post { post }).await.map(|answer| match answer {
            Answer::Post { post, comments, .. } => (*post, comments),
            other => panic!("{other:?}"),
        })
    }

    pub async fn activity(&mut self) -> Vec<Activity> {
        match self.live.get(Query::Activity { before: None, mentions: false }).await.unwrap() {
            Answer::Activity { activity, .. } => activity,
            other => panic!("{other:?}"),
        }
    }
}

pub fn make(post: Id, audience: Audience, text: &str) -> Action {
    Action::PostCreate { post, audience, text: text.into(), files: vec![], repost: None, video: None, nsfw: false, warning: String::new() }
}

pub struct Forger {
    pub key: SigningKey,
    pub who: String,
}

impl Forger {
    pub fn new(secret: u8, who: &str) -> Self {
        let mut key = [0; 32];
        Hkdf::<Sha256>::new(None, &[secret; 32]).expand(b"purrlor server key", &mut key).unwrap();
        Self { key: SigningKey::from_bytes(&key), who: who.into() }
    }

    pub fn headers(&self, method: &str, address: &str, body: &[u8], at: i64, nonce: &str) -> Vec<(&'static str, String)> {
        let digest = format!("sha-256=:{}:", BASE64.encode(&Sha256::digest(body)));
        let parameters = format!("(\"@method\" \"@target-uri\" \"content-digest\");created={at};nonce=\"{nonce}\";keyid=\"{}\"", self.who);
        let base = format!("\"@method\": {method}\n\"@target-uri\": {address}\n\"content-digest\": {digest}\n\"@signature-params\": {parameters}");
        let signature = BASE64.encode(&self.key.sign(base.as_bytes()).to_bytes());
        vec![("content-digest", digest), ("signature-input", format!("purrlor={parameters}")), ("signature", format!("purrlor=:{signature}:"))]
    }

    /// The answer, or nothing if the server wouldn't hear of it.
    pub async fn ask(&self, server: &Server, ask: &PeerAsk) -> Option<FromServer> {
        let (address, body) = (format!("{}/api/v1/peer/ask", own(server)), encode(ask));
        send(server, &address, self.headers("POST", &address, &body, now(), &nonce()), body).await
    }
}

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64
}

pub fn nonce() -> String {
    Id::new().to_string().replace('-', "")
}

pub async fn send(server: &Server, address: &str, headers: Vec<(&'static str, String)>, body: Vec<u8>) -> Option<FromServer> {
    let mut request = server.http.post(address).body(body);
    for (name, value) in headers {
        request = request.header(name, value);
    }
    let answer = request.send().await.unwrap();
    if !answer.status().is_success() {
        assert_eq!(answer.status(), 403);
        return None;
    }
    Some(decode(&answer.bytes().await.unwrap()).unwrap())
}

pub fn refused(answer: Option<FromServer>, code: Code) {
    match answer {
        Some(FromServer::Error { failure, .. }) => assert_eq!(failure.code, code),
        other => panic!("{other:?}"),
    }
}

pub fn bytes(with: u8, count: usize) -> ByteBuf {
    ByteBuf::from(vec![with; count])
}

pub async fn keys(cat: &mut Cat, seed: u8) -> (AccountKeys, Device) {
    let keys = AccountKeys { account: cat.id, identity: bytes(seed, 32), archive: bytes(seed + 1, 32), signed: bytes(0, 64) };
    let device = Device { account: cat.id, session: cat.session, key: bytes(seed, 32), identity: keys.identity.clone(), signed: bytes(0, 64) };
    cat.ok(Action::KeysCreate { keys: keys.clone() }).await;
    cat.ok(Action::KeysDevice { device: device.clone(), packages: vec![bytes(seed, 10)], last: Some(bytes(seed, 99)) }).await;
    (keys, device)
}


/// Whether a word is anywhere in what a server has stored.
pub async fn anywhere(server: &Server, word: &str) -> bool {
    let tables: Vec<String> = sqlx::query_scalar("select tablename::text from pg_tables where schemaname = current_schema()").fetch_all(&server.db).await.unwrap();
    for table in tables {
        // Bytes show as hex.
        let hex = HEXLOWER.encode(word.as_bytes());
        let found: bool = sqlx::query_scalar(sqlx::AssertSqlSafe(format!("select exists (select from {table} t where t::text like '%{word}%' or t::text like '%{hex}%')"))).fetch_one(&server.db).await.unwrap();
        if found {
            return true;
        }
    }
    false
}
