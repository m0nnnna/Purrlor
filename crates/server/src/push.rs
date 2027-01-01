//! Web Push (RFC 8030, 8291, 8292), which also reaches the Android app through UnifiedPush: the server
//! encrypts a notice for one device and posts it to the address that device gave.
//!
//! That address is chosen by whoever registers it, so it is asked under the same rules as a link in a
//! message (`guard`), and nothing that comes back is read but the status.
use std::time::Duration;

use aes_gcm::{Aes128Gcm, KeyInit, aead::Aead};
use axum::{Json, Router, extract::State, http::StatusCode, routing::{get, put}};
use data_encoding::BASE64URL_NOPAD;
use hkdf::Hkdf;
use p256::{PublicKey, SecretKey, ecdsa::{Signature, SigningKey, signature::Signer}};
use purrlor_protocol::{Code, Id};
use reqwest::{Client, Url};
use serde::Deserialize;
use serde_json::json;
use sha2::Sha256;
use sqlx::types::Uuid;

use crate::{App, auth::sessions::SignedIn, error::Result, guard::{self, TestSites}, outgoing::Way};

/// The longest address a device may give.
const MAX_ENDPOINT: usize = 1024;
/// Devices one account can have pushes sent to. Past that the oldest is dropped.
const MOST: i64 = 10;
/// For one request: connecting, asking and hearing back.
const TIME: Duration = Duration::from_secs(10);
/// How long a push service keeps one for a device that is off, in seconds.
const KEEP: u32 = 24 * 60 * 60;

/// Where one device is pushed to, and the keys only it can read with.
#[derive(Clone, sqlx::FromRow)]
pub struct Subscription {
    pub id: Uuid,
    pub session: Uuid,
    pub endpoint: String,
    pub p256dh: Vec<u8>,
    pub auth: Vec<u8>,
}

/// What became of one push.
#[derive(Debug, PartialEq)]
pub enum Sent {
    Done,
    /// The device is gone: forget it.
    Gone,
    /// The push service is busy, broken or slow.
    Later,
    /// It won't take this one.
    Refused,
}

pub struct Push {
    client: Client,
    sites: TestSites,
    /// This server's VAPID key, which a subscription is tied to.
    key: SigningKey,
    public: String,
    origin: String,
}

impl Push {
    /// The VAPID key is worked out from the server's secret, so there is nothing more to keep or back up.
    pub fn new(secret: &[u8; 32], origin: &Url, way: &Way, sites: TestSites) -> std::result::Result<Self, String> {
        let key = (0u8..)
            .find_map(|round| {
                let mut bytes = [0; 32];
                Hkdf::<Sha256>::new(None, secret).expand_multi_info(&[b"purrlor push key", &[round]], &mut bytes).ok()?;
                // All but one in four billion are good keys.
                SecretKey::from_slice(&bytes).ok()
            })
            .ok_or("no push key could be made")?;
        let public = BASE64URL_NOPAD.encode(&key.public_key().to_sec1_bytes());
        let client = guard::client(way, sites.clone())?.user_agent("Purrlor").build().map_err(|error| error.to_string())?;
        Ok(Self { client, sites, key: SigningKey::from(key), public, origin: origin.origin().ascii_serialization() })
    }

    /// The address if it may be pushed to: the public web, over HTTPS.
    fn address(&self, endpoint: &str) -> Option<Url> {
        let url = guard::address(endpoint).filter(|_| endpoint.len() <= MAX_ENDPOINT)?;
        // A test build's made-up site has no certificate.
        let test = url.host_str().is_some_and(|host| self.sites.has(host));
        (url.scheme() == "https" || test).then_some(url)
    }

    /// Who this is from, for the push service: the server's own address and nothing about a person.
    fn authorization(&self, to: &Url) -> String {
        let part = |value: serde_json::Value| BASE64URL_NOPAD.encode(value.to_string().as_bytes());
        let claims = json!({ "aud": to.origin().ascii_serialization(), "exp": crate::log::now() / 1000 + 12 * 60 * 60, "sub": self.origin });
        let signed = format!("{}.{}", part(json!({ "typ": "JWT", "alg": "ES256" })), part(claims));
        let signature: Signature = self.key.sign(signed.as_bytes());
        format!("vapid t={signed}.{}, k={}", BASE64URL_NOPAD.encode(&signature.to_bytes()), self.public)
    }

    /// A name for one person's notices about one thing, which says nothing to anyone else.
    pub fn topic(&self, account: Id, about: &str) -> String {
        let mut bytes = [0; 24];
        // Too short a buffer is the only way this fails.
        let _ = Hkdf::<Sha256>::new(Some(&self.key.to_bytes()), account.0.as_bytes()).expand(about.as_bytes(), &mut bytes);
        BASE64URL_NOPAD.encode(&bytes)
    }

    /// Sends one. `topic` lets a push service keep only the newest of a kind for a device that is off.
    pub async fn send(&self, to: &Subscription, topic: &str, message: &[u8]) -> Sent {
        let Some(url) = self.address(&to.endpoint) else { return Sent::Gone };
        let (salt, secret) = (rand::random::<[u8; 16]>(), std::iter::repeat_with(rand::random::<[u8; 32]>).find_map(|bytes| SecretKey::from_slice(&bytes).ok()));
        let Some(body) = secret.and_then(|secret| encrypt(&to.p256dh, &to.auth, message, &salt, &secret)) else { return Sent::Gone };
        let request = self.client.post(url.clone())
            .header("authorization", self.authorization(&url))
            .header("content-encoding", "aes128gcm")
            .header("content-type", "application/octet-stream")
            .header("ttl", KEEP)
            .header("topic", topic)
            .header("urgency", "high")
            .timeout(TIME)
            .body(body);
        match request.send().await {
            Ok(answer) => match answer.status().as_u16() {
                200..=299 => Sent::Done,
                404 | 410 => Sent::Gone,
                408 | 429 | 500..=599 => Sent::Later,
                _ => Sent::Refused,
            },
            Err(_) => Sent::Later,
        }
    }
}

/// RFC 8291 in the `aes128gcm` form of RFC 8188, as one record.
fn encrypt(to: &[u8], auth: &[u8], message: &[u8], salt: &[u8; 16], ours: &SecretKey) -> Option<Vec<u8>> {
    let theirs = PublicKey::from_sec1_bytes(to).ok()?;
    let public = ours.public_key().to_sec1_bytes();
    let shared = p256::ecdh::diffie_hellman(ours.to_nonzero_scalar(), theirs.as_affine());
    let mut input = [0; 32];
    Hkdf::<Sha256>::new(Some(auth), shared.raw_secret_bytes()).expand_multi_info(&[b"WebPush: info\0", to, &public], &mut input).ok()?;
    let keys = Hkdf::<Sha256>::new(Some(salt), &input);
    let (mut key, mut nonce) = ([0; 16], [0; 12]);
    keys.expand(b"Content-Encoding: aes128gcm\0", &mut key).ok()?;
    keys.expand(b"Content-Encoding: nonce\0", &mut nonce).ok()?;
    // 2 says this is the last record.
    let record = [message, &[2]].concat();
    let sealed = Aes128Gcm::new_from_slice(&key).ok()?.encrypt(&nonce.into(), record.as_slice()).ok()?;
    Some([&salt[..], &4096u32.to_be_bytes(), &[public.len() as u8], &public, &sealed].concat())
}

pub fn routes() -> Router<App> {
    Router::new().route("/key", get(key)).route("/subscription", put(subscribe).delete(unsubscribe))
}

/// What a device needs to subscribe. It is public.
async fn key(State(app): State<App>) -> Json<serde_json::Value> {
    Json(json!({ "key": app.push.public }))
}

#[derive(Deserialize)]
struct Asked {
    endpoint: String,
    p256dh: String,
    auth: String,
}

/// Pushes for this session go there from now on. The answer is the same whether or not anyone had that
/// address before.
async fn subscribe(State(app): State<App>, SignedIn(who): SignedIn, Json(asked): Json<Asked>) -> Result<StatusCode> {
    app.buckets.take(format!("push {}", who.account), (0.2, 20.0))?;
    let bytes = |text: &str| BASE64URL_NOPAD.decode(text.trim_end_matches('=').as_bytes()).ok();
    let p256dh = bytes(&asked.p256dh).filter(|key| key.len() == 65 && PublicKey::from_sec1_bytes(key).is_ok()).ok_or(Code::BadRequest)?;
    let auth = bytes(&asked.auth).filter(|auth| auth.len() == 16).ok_or(Code::BadRequest)?;
    app.push.address(&asked.endpoint).ok_or(Code::BadRequest)?;
    let mut tx = app.db.begin().await?;
    sqlx::query("select from accounts where id = $1 for update").bind(who.account.0).execute(&mut *tx).await?;
    // The same device signed in again, perhaps as someone else, must not go on getting the old notices. Its
    // secret says it is the same one: knowing an address alone removes nothing of anyone else's.
    sqlx::query("delete from push_subscriptions where endpoint = $1 and (auth = $2 or account = $3)").bind(&asked.endpoint).bind(&auth).bind(who.account.0).execute(&mut *tx).await?;
    sqlx::query(
        "insert into push_subscriptions (id, account, session, endpoint, p256dh, auth) values ($1, $2, $3, $4, $5, $6)
         on conflict (session) do update set endpoint = $4, p256dh = $5, auth = $6, made_at = now()",
    ).bind(Id::new().0).bind(who.account.0).bind(who.session.0).bind(&asked.endpoint).bind(p256dh).bind(auth).execute(&mut *tx).await?;
    sqlx::query("delete from push_subscriptions where id in (select id from push_subscriptions where account = $1 order by made_at desc, id desc offset $2)")
        .bind(who.account.0).bind(MOST).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn unsubscribe(State(app): State<App>, SignedIn(who): SignedIn) -> Result<StatusCode> {
    sqlx::query("delete from push_subscriptions where session = $1").bind(who.session.0).execute(&app.db).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(text: &str) -> Vec<u8> {
        BASE64URL_NOPAD.decode(text.as_bytes()).expect("base64")
    }

    /// The example of RFC 8291, section 5.
    #[test]
    fn a_message_is_encrypted_as_the_standard_says() {
        let ours = SecretKey::from_slice(&bytes("yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw")).expect("a key");
        let theirs = bytes("BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4");
        let salt = bytes("DGv6ra1nlYgDCS1FRnbzlw").try_into().expect("16 bytes");
        let sealed = encrypt(&theirs, &bytes("BTBZMqHH6r4Tts7J_aSIgg"), b"When I grow up, I want to be a watermelon", &salt, &ours).expect("sealed");
        assert_eq!(
            BASE64URL_NOPAD.encode(&sealed),
            "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN",
        );
    }

    fn push(sites: TestSites) -> Push {
        Push::new(&[7; 32], &Url::parse("https://purr.example/").expect("an address"), &Way::default(), sites).expect("a key")
    }

    #[test]
    fn only_https_and_the_public_web() {
        let push = push(TestSites::default());
        for bad in ["http://push.example/x", "https://127.0.0.1/x", "https://localhost/x", "https://10.0.0.1/x", "https://[::1]/x", "https://printer.local/x", "https://push.example:22/x", "https://a:b@push.example/x", "ftp://push.example/x"] {
            assert!(push.address(bad).is_none(), "{bad}");
        }
        assert!(push.address("https://push.example/x").is_some());
        assert!(push.address(&format!("https://push.example/{}", "x".repeat(MAX_ENDPOINT))).is_none());
    }

    /// The same secret gives the same key, so subscriptions outlive a restart.
    #[test]
    fn the_key_stays() {
        assert_eq!(push(TestSites::default()).public, push(TestSites::default()).public);
    }
}
