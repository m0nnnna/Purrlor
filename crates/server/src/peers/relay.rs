//! Relays: how servers find each other without their admins approving each one. `docs/protocol.md`, "Relays".
//!
//! A relay only tells names. Who a server is, and by which key it is known, is asked of that server itself, over the
//! https of its own name, so a relay can't put itself in anyone's place. What an admin decided by hand always counts
//! for more than what a relay says, and only a relay's ban ever ends a connection, never a list that lacks a name.
use std::{collections::HashMap, sync::PoisonError, time::Duration};

use axum::{body::{Body, to_bytes}, extract::State, http::{HeaderMap, StatusCode}, response::{IntoResponse, Response}};
use futures_util::{StreamExt, stream};
use purrlor_protocol::{AboutServer, Code, Id, RelayAnswer, RelayAsk};
use ed25519_dalek::VerifyingKey;
use reqwest::Url;
use sqlx::PgPool;
use tokio::{net::TcpStream, time::{Instant, timeout}};

use super::{PATIENCE, check, key_of, origin, sign};
use crate::{App, auth::sessions::Address, config::Config, error::{Error, Result}, guard, log::now};

const PATH: &str = "/api/v1/relay";
/// How often a relay is asked, in seconds, give or take a fifth.
const OFTEN: f64 = 300.0;
/// The longest between two tries of one that doesn't answer.
const SELDOM: f64 = 3600.0;
/// As many servers a relay lists, and as many come here through relays.
const MOST_LISTED: i64 = 2000;
const MOST_PEERS: i64 = 500;
/// A server that hasn't asked for so many days isn't told of any more. Those that know it already go on.
const STALE_DAYS: i32 = 14;
/// One that couldn't be asked who it is gets another chance after this.
const AGAIN: Duration = Duration::from_secs(60 * 60);
/// Servers asked at the same time.
const AT_ONCE: usize = 8;
/// An answer that says who a server is, and a relay's list.
const ABOUT: usize = 64 * 1024;
const LIST: usize = 1024 * 1024;

fn broken(error: impl std::fmt::Display) -> String {
    format!("the database: {error}")
}

/// Reads an answer up to a size, so that nobody fills the memory here.
async fn read(mut answer: reqwest::Response, most: usize) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    while let Some(part) = answer.chunk().await.ok()? {
        bytes.extend_from_slice(&part);
        if bytes.len() > most {
            return None;
        }
    }
    Some(bytes)
}

/// Asks the server with this name who it is, over the https of that very name, and takes no other's word for it.
pub async fn look_up(config: &Config, http: &reqwest::Client, domain: &str) -> std::result::Result<AboutServer, String> {
    let address = format!("{}://{domain}/.well-known/purrlor", config.origin.scheme());
    if !sign::is_domain(domain) || (config.secure() && guard::address(&address).is_none()) {
        return Err(format!("{domain} isn't the name of a server on the internet"));
    }
    let asked = async {
        let Ok(answer) = http.get(&address).send().await else {
            return Err(if config.secure() && inside(domain).await {
                format!("{domain} leads to a private address from here, where servers that a relay names aren't looked for. Let the name lead to its public address here too, or approve that server with `peers add`")
            } else {
                format!("{domain} doesn't answer")
            });
        };
        read(answer, ABOUT).await.ok_or(format!("{domain} doesn't answer"))
    };
    let bytes = timeout(PATIENCE, asked).await.map_err(|_| format!("{domain} doesn't answer"))??;
    let about: AboutServer = serde_json::from_slice(&bytes).map_err(|_| format!("{domain} is no server of the new Purrlor"))?;
    check(config, &about)?;
    if about.server != domain {
        return Err(format!("{domain} says that it is {}", about.server));
    }
    if config.secure() && guard::address(&about.origin).is_none() {
        return Err(format!("{domain} says that it is at an address that isn't on the internet"));
    }
    Ok(about)
}

/// Whether a name leads into this network, as with servers at one home whose router or DNS answers for them.
async fn inside(domain: &str) -> bool {
    let host = domain.rsplit_once(':').map_or(domain, |(host, _)| host);
    tokio::net::lookup_host((host, 443)).await.is_ok_and(|found| found.into_iter().any(|address| !guard::public(address.ip())))
}

/// Connects to a server that nobody here chose, wherever on the public internet its name leads, and nowhere else.
pub async fn reach(address: &Url) -> Option<TcpStream> {
    let (host, port) = (address.host_str()?, address.port_or_known_default()?);
    let found: Vec<_> = tokio::net::lookup_host((host.trim_start_matches('[').trim_end_matches(']'), port)).await.ok()?.collect();
    if found.is_empty() || !found.iter().all(|address| guard::public(address.ip())) {
        return None;
    }
    let stream = TcpStream::connect(&found[..]).await.ok()?;
    let _ = stream.set_nodelay(true);
    Some(stream)
}

// ---- Being a relay ----

/// `POST /api/v1/relay`
pub async fn asked(State(app): State<App>, Address(address): Address, headers: HeaderMap, body: Body) -> Response {
    match answer(&app, &address, &headers, body).await {
        Ok(answer) => axum::Json(answer).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn is_open(db: &PgPool) -> sqlx::Result<String> {
    sqlx::query_scalar("select open from relay_own").fetch_one(db).await
}

/// Whether this server is a relay, for those that ask about it.
pub async fn is_relay(app: &App) -> bool {
    is_open(&app.db).await.is_ok_and(|open| open != "off")
}

async fn answer(app: &App, address: &str, headers: &HeaderMap, body: Body) -> Result<RelayAnswer> {
    app.buckets.take(format!("relay {address}"), (0.5, 60.0))?;
    let open = is_open(&app.db).await?;
    if open == "off" {
        return Err(Code::NotFound.into());
    }
    let claim = sign::read(headers).ok_or(Code::Forbidden)?;
    let body = to_bytes(body, 4096).await.map_err(|_| Code::TooLarge)?;
    if claim.digest != sign::digest(&body) || claim.who == app.config.domain {
        return Err(Code::Forbidden.into());
    }
    let there: Option<(Option<Vec<u8>>, String)> = sqlx::query_as("select key, state from relay_nodes where domain = $1").bind(&claim.who).fetch_optional(&app.db).await?;
    if there.as_ref().is_some_and(|(_, state)| state == "blocked") {
        return Err(Code::Forbidden.into());
    }
    let here = format!("{}{PATH}", origin(&app.config.origin));
    let known = there.as_ref().and_then(|(key, _)| VerifyingKey::from_bytes(&key.clone()?.try_into().ok()?).ok()).filter(|key| claim.good(key, "POST", &here));
    let key = match known {
        Some(key) => key,
        // A new one, or one that lost its key. Whoever has the name says what the key is.
        None => {
            app.buckets.take(format!("relay who {address}"), (1.0 / 60.0, 10.0))?;
            let about = look_up(&app.config, &app.peers.guarded, &claim.who).await.map_err(|why| {
                tracing::info!("wants to use this relay: {why}");
                Code::Forbidden
            })?;
            key_of(&about).and_then(|key| VerifyingKey::from_bytes(&key).ok()).filter(|key| claim.good(key, "POST", &here)).ok_or(Code::Forbidden)?
        }
    };
    let who = claim.who.clone();
    app.peers.once(claim)?;
    let ask: RelayAsk = serde_json::from_slice(&body).map_err(|_| Code::BadRequest)?;
    if !ask.listed {
        sqlx::query("delete from relay_nodes where domain = $1 and state <> 'blocked'").bind(&who).execute(&app.db).await?;
        return Ok(RelayAnswer::default());
    }
    if there.is_none() {
        let listed: i64 = sqlx::query_scalar("select count(*) from relay_nodes where state <> 'blocked'").fetch_one(&app.db).await?;
        if listed >= MOST_LISTED {
            tracing::warn!("the relay's list is full, and {who} isn't on it");
            return Err(Code::Conflict.into());
        }
        tracing::info!("{who} uses this server as its relay{}", if open == "ask" { ", and waits to be let in" } else { "" });
    }
    let state: String = sqlx::query_scalar("insert into relay_nodes (domain, key, state, heard_at) values ($1, $2, $3, now()) on conflict (domain) do update set key = $2, heard_at = now() returning state")
        .bind(&who).bind(&key.as_bytes()[..]).bind(if open == "ask" { "waiting" } else { "listed" }).fetch_one(&app.db).await?;
    match state.as_str() {
        "listed" => {}
        "waiting" => return Ok(RelayAnswer { waiting: true, ..Default::default() }),
        _ => return Err(Code::Forbidden.into()),
    }
    let mut nodes = listed(&app.db).await?;
    nodes.retain(|node| *node != who);
    nodes.insert(0, app.config.domain.clone());
    let blocked = sqlx::query_scalar("select domain from relay_nodes where state = 'blocked' order by domain").fetch_all(&app.db).await?;
    Ok(RelayAnswer { waiting: false, nodes, blocked })
}

/// Those this relay tells of.
async fn listed(db: &PgPool) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar("select domain from relay_nodes where state = 'listed' and heard_at > now() - make_interval(days => $1) order by since, domain").bind(STALE_DAYS).fetch_all(db).await
}

// ---- Using one ----

/// Asks relays when it is time to, and gets to know the servers they tell of.
#[derive(Default)]
pub struct Relays {
    /// Servers that couldn't be asked who they are, and when.
    failed: std::sync::Mutex<HashMap<String, Instant>>,
    /// Not again while it goes on.
    asking: tokio::sync::Mutex<()>,
}

impl Relays {
    pub async fn round(&self, app: &App) -> Result<()> {
        let _one = self.asking.lock().await;
        let due: Vec<(String, i32, bool)> = sqlx::query_as("select domain, tries, leaving from relays where next_at <= now() order by next_at").fetch_all(&app.db).await?;
        for (relay, tries, leaving) in due {
            let asked = tell(app, &relay, !leaving).await;
            if leaving {
                // If it can't be told now, it finds out by never hearing from us again.
                sqlx::query("delete from relays where domain = $1 and leaving").bind(&relay).execute(&app.db).await?;
                continue;
            }
            let (trouble, wait) = match &asked {
                Ok(answer) if answer.waiting => ("its admin hasn't let this server in yet".into(), OFTEN),
                Ok(_) => (String::new(), OFTEN),
                Err(why) => (why.clone(), (30.0 * f64::from(1 << tries.clamp(0, 10))).min(SELDOM)),
            };
            let wait = wait * (0.8 + f64::from(rand::random::<u8>()) / 640.0);
            sqlx::query("update relays set next_at = now() + make_interval(secs => $2), tries = case when $3 = '' then 0 else tries + 1 end, trouble = $3, heard_at = case when $4 then now() else heard_at end where domain = $1")
                .bind(&relay).bind(wait).bind(&trouble).bind(asked.is_ok()).execute(&app.db).await?;
            match asked {
                Ok(answer) => self.take(app, &relay, answer).await?,
                Err(why) => tracing::info!("the relay {relay}: {why}"),
            }
        }
        if is_relay(app).await {
            // This server is on its own list.
            let blocked = sqlx::query_scalar("select domain from relay_nodes where state = 'blocked'").fetch_all(&app.db).await?;
            let nodes = listed(&app.db).await?;
            let own = app.config.domain.clone();
            self.take(app, &own, RelayAnswer { waiting: false, nodes, blocked }).await?;
        }
        Ok(())
    }

    /// Does what a relay's answer says.
    async fn take(&self, app: &App, relay: &str, answer: RelayAnswer) -> Result<()> {
        // Its ban counts for those it told of, and for nobody whom an admin here chose.
        let gone: Vec<String> = sqlx::query_scalar("update peers set removed = true where relay = $1 and domain = any($2) and not removed returning domain").bind(relay).bind(&answer.blocked).fetch_all(&app.db).await?;
        for domain in &gone {
            tracing::warn!("the relay {relay} has banned {domain}, which is no peer here any more");
        }
        let known: Vec<String> = sqlx::query_scalar(
            "select domain from peers where relay is null or removed or coalesce(heard_at, added_at) > now() - interval '1 hour' union select domain from peer_blocks",
        ).fetch_all(&app.db).await?;
        let (mut there, blocked): (i64, _) = (sqlx::query_scalar("select count(*) from peers where relay is not null").fetch_one(&app.db).await?, &answer.blocked);
        let new: Vec<String> = {
            let mut failed = self.failed.lock().unwrap_or_else(PoisonError::into_inner);
            failed.retain(|_, when| when.elapsed() < AGAIN);
            answer.nodes.iter().take(MOST_LISTED as usize + 1)
                .filter(|node| sign::is_domain(node) && **node != app.config.domain && !known.contains(node) && !blocked.contains(node) && !failed.contains_key(*node)).cloned().collect()
        };
        let (mut asked, mut changed) = (stream::iter(new.into_iter().map(async |node| (look_up(&app.config, &app.peers.guarded, &node).await, node))).buffer_unordered(AT_ONCE), !gone.is_empty());
        while let Some((about, node)) = asked.next().await {
            let later = || self.failed.lock().unwrap_or_else(PoisonError::into_inner).insert(node.clone(), Instant::now());
            let about = match about {
                Ok(about) => about,
                Err(why) => {
                    later();
                    tracing::info!("the relay {relay} tells of a server: {why}");
                    continue;
                }
            };
            let Some(key) = key_of(&about) else { continue };
            // It may have moved. Under another key it is another server, which only an admin here can approve.
            let moved = sqlx::query("update peers set origin = $2 where domain = $1 and key = $3 and relay is not null and origin <> $2").bind(&node).bind(&about.origin).bind(&key[..]).execute(&app.db).await?.rows_affected();
            if moved > 0 {
                tracing::info!("{node} is at {} now", about.origin);
            }
            if sqlx::query_scalar("select exists (select from peers where domain = $1 and key <> $2 and relay is not null)").bind(&node).bind(&key[..]).fetch_one(&app.db).await? {
                tracing::warn!("{node} has another key now. If its admin says that this is right, approve it again with `peers add`");
            }
            if there >= MOST_PEERS {
                later();
                continue;
            }
            // An admin may have decided something meanwhile.
            let made = sqlx::query("insert into peers (id, domain, origin, key, everyone, relay) select $1, $2, $3, $4, true, $5 where not exists (select from peer_blocks where domain = $2) on conflict (domain) do nothing")
                .bind(Id::new().0).bind(&node).bind(&about.origin).bind(&key[..]).bind(relay).execute(&app.db).await?.rows_affected();
            if made > 0 {
                there += 1;
                changed = true;
                tracing::info!("{node} is a peer now, through the relay {relay}");
            } else {
                // It is there already, and doesn't come to talk.
                later();
            }
        }
        if changed {
            super::look(app).await?;
        }
        Ok(())
    }
}

/// Tells a relay that this server is there, or that it isn't any more, and hears who else is.
async fn tell(app: &App, relay: &str, listed: bool) -> std::result::Result<RelayAnswer, String> {
    let about = look_up(&app.config, &app.peers.guarded, relay).await?;
    if !about.relay {
        return Err(format!("{relay} isn't a relay"));
    }
    let address = format!("{}{PATH}", about.origin);
    let body = serde_json::to_vec(&RelayAsk { listed }).map_err(|error| error.to_string())?;
    let mut headers = sign::sign(&app.peers.key, &app.config.domain, "POST", &address, &body, now() / 1000);
    headers.insert(axum::http::header::CONTENT_TYPE, axum::http::HeaderValue::from_static("application/json"));
    let asked = async {
        // It asks us who we are before it answers.
        let answer = app.peers.guarded.post(&address).headers(headers).body(body).send().await.map_err(|_| format!("{relay} doesn't answer"))?;
        match answer.status() {
            StatusCode::OK => {}
            StatusCode::FORBIDDEN => return Err(format!("{relay} doesn't let this server in: it is banned there, or https://{} doesn't lead here", app.config.domain)),
            status => return Err(format!("{relay} answers with {status}")),
        }
        read(answer, LIST).await.ok_or(format!("{relay} says too much"))
    };
    let bytes = timeout(2 * PATIENCE, asked).await.map_err(|_| format!("{relay} doesn't answer"))??;
    serde_json::from_slice(&bytes).map_err(|_| format!("{relay} gives an answer that doesn't read"))
}

// ---- The command line ----

/// What the command line shows.
pub struct Overview {
    pub chosen: bool,
    pub open: String,
    /// The relays used: name, minutes since they answered, what is wrong.
    pub used: Vec<(String, Option<i64>, String)>,
    /// Servers that use this one: name, state, hours since they asked.
    pub nodes: Vec<(String, String, Option<i64>)>,
}

pub async fn overview(db: &PgPool) -> sqlx::Result<Overview> {
    let (open, chosen) = sqlx::query_as("select open, chosen from relay_own").fetch_one(db).await?;
    Ok(Overview {
        open, chosen,
        used: sqlx::query_as("select domain, (extract(epoch from now() - heard_at) / 60)::bigint, trouble from relays where not leaving order by domain").fetch_all(db).await?,
        nodes: sqlx::query_as("select domain, state, (extract(epoch from now() - heard_at) / 3600)::bigint from relay_nodes order by state, domain").fetch_all(db).await?,
    })
}

/// Whether what someone typed is a server's name, in the letters it is known by.
pub fn name(text: &str) -> std::result::Result<String, String> {
    let name = text.trim().trim_start_matches("https://").trim_end_matches('/').to_lowercase();
    if sign::is_domain(&name) { Ok(name) } else { Err(format!("{text} isn't the name of a server")) }
}

/// Uses this one from now on, beside others. What is wrong with it now comes back, and it is asked again.
pub async fn add(config: &Config, db: &PgPool, relay: &str) -> std::result::Result<Option<String>, String> {
    let relay = name(relay)?;
    if relay == config.domain {
        return Err("that is this server. To be a relay, say `relay on`".into());
    }
    let mut tx = db.begin().await.map_err(broken)?;
    sqlx::query("insert into relays (domain) values ($1) on conflict (domain) do update set leaving = false, next_at = now(), tries = 0").bind(&relay).execute(&mut *tx).await.map_err(broken)?;
    sqlx::query("update relay_own set chosen = true").execute(&mut *tx).await.map_err(broken)?;
    tx.commit().await.map_err(broken)?;
    Ok(match look_up(config, &super::guarded(config)?, &relay).await {
        Ok(about) if about.relay => None,
        Ok(_) => Some(format!("{relay} isn't a relay")),
        Err(why) => Some(why),
    })
}

/// Stops using one, or all.
pub async fn leave(db: &PgPool, relay: Option<&str>) -> sqlx::Result<u64> {
    let left = sqlx::query("update relays set leaving = true, next_at = now() where ($1::text is null or domain = $1) and not leaving").bind(relay).execute(db).await?.rows_affected();
    if relay.is_none() {
        sqlx::query("update relay_own set chosen = true").execute(db).await?;
    }
    Ok(left)
}

/// Is a relay, `on` for everyone or `ask` for those let in by hand, or `off`.
pub async fn open(db: &PgPool, how: &str) -> sqlx::Result<()> {
    sqlx::query("update relay_own set open = $1, chosen = true").bind(how).execute(db).await.map(|_| ())
}

/// Lets a server in that waits, or bans one, or ends its ban. False if there was nothing to do.
pub async fn set(db: &PgPool, node: &str, state: &str) -> sqlx::Result<bool> {
    let done = match state {
        "listed" => sqlx::query("update relay_nodes set state = 'listed' where domain = $1 and state = 'waiting'"),
        "blocked" => sqlx::query("insert into relay_nodes (domain, state) values ($1, 'blocked') on conflict (domain) do update set state = 'blocked' where relay_nodes.state <> 'blocked'"),
        _ => sqlx::query("delete from relay_nodes where domain = $1 and state = 'blocked'"),
    };
    Ok(done.bind(node).execute(db).await?.rows_affected() > 0)
}

impl super::Peers {
    /// Counts a request once: its time has to be about now, and its value one that wasn't there before.
    pub(super) fn once(&self, claim: sign::Claim) -> std::result::Result<(), Error> {
        let at = now() / 1000;
        if (at - claim.at).abs() > purrlor_protocol::PEER_CLOCK || claim.at < self.since {
            return Err(Code::Forbidden.into());
        }
        let mut seen = super::lock(&self.seen);
        if seen.len() % 1024 == 1023 {
            seen.retain(|_, then| at - *then <= 2 * purrlor_protocol::PEER_CLOCK);
        }
        if seen.insert(claim.nonce, claim.at).is_some() {
            return Err(Code::Forbidden.into());
        }
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn names_as_people_type_them() {
        assert_eq!(name(" https://Purr.Example/ ").unwrap(), "purr.example");
        for bad in ["", "purr example", "https://purr.example/x", "@mochi:purr.example"] {
            assert!(name(bad).is_err(), "{bad}");
        }
    }

    /// A relay could name anything, and a name could lead anywhere.
    #[tokio::test]
    async fn nothing_inside_is_reached() {
        let own = TcpStreamHere::listen().await;
        assert!(reach(&own.address("localhost")).await.is_none());
        assert!(reach(&own.address("127.0.0.1")).await.is_none());
        assert!(reach(&own.address("[::1]")).await.is_none());
    }

    struct TcpStreamHere(tokio::net::TcpListener);

    impl TcpStreamHere {
        async fn listen() -> Self {
            Self(tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap())
        }

        fn address(&self, host: &str) -> Url {
            Url::parse(&format!("https://{host}:{}", self.0.local_addr().unwrap().port())).unwrap()
        }
    }
}
