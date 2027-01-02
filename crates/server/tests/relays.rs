//! Servers that find each other through a relay, and what neither a relay nor a server on its list can do.
#![allow(clippy::unwrap_used)]
mod common;

use std::sync::Mutex;

use axum::{Json, Router, routing::{get, post}};
use common::{Server, peers::*, server_called};
use data_encoding::BASE64;
use purrlor_protocol::*;
use purrlor_server::{add_peer, ask_about, relay, remove_peer};
use reqwest::StatusCode;
use sqlx::PgPool;
use std::sync::Arc;
use tokio::net::TcpListener;

/// A server in a schema of its own. Its name is its address, since a relay looks servers up by their names.
async fn serve(db: &PgPool, secret: u8) -> Server {
    let name = format!("server{secret}");
    sqlx::query(sqlx::AssertSqlSafe(format!("create schema {name}"))).execute(db).await.unwrap();
    let pool = sqlx::postgres::PgPoolOptions::new().max_connections(4).connect_with((*db.connect_options()).clone().options([("search_path", name)])).await.unwrap();
    let (test, own) = (db.clone(), pool.clone());
    tokio::spawn(async move {
        test.close_event().await;
        own.close().await;
    });
    server_called(pool, "", secret, |config| config.domain = format!("localhost:{}", config.origin.port().unwrap())).await
}

async fn uses(server: &Server, relay: &str) {
    assert_eq!(relay::add(&server.config, &server.db, relay).await.unwrap(), None);
    server.app.look_at_relays().await;
}

/// Has it ask its relays now, and not in five minutes.
async fn hurry(server: &Server) {
    sqlx::query("update relays set next_at = now()").execute(&server.db).await.unwrap();
    server.app.look_at_relays().await;
}

async fn peers(server: &Server) -> Vec<String> {
    sqlx::query_scalar("select domain from peers where not removed order by domain").fetch_all(&server.db).await.unwrap()
}

/// Both know each other, and their connections stand.
async fn met(one: &Server, other: &Server) {
    // A relay looks at its own list by itself, but not that often.
    tokio::join!(one.app.look_at_relays(), other.app.look_at_relays());
    for (one, other) in [(one, other), (other, one)] {
        soon("both follow each other", || async { one.app.follows(&other.config.domain).then_some(()) }).await;
    }
}

/// So many rounds pass that whatever was to happen has.
async fn rounds(server: &Server) {
    for _ in 0..2 {
        hurry(server).await;
    }
}

#[sqlx::test]
async fn servers_that_use_one_relay_know_each_other(db: PgPool) {
    let (hub, purr, meow) = tokio::join!(serve(&db, 1), serve(&db, 2), serve(&db, 3));
    relay::open(&hub.db, "on").await.unwrap();
    uses(&purr, &hub.config.domain).await;
    met(&hub, &purr).await;
    uses(&meow, &hub.config.domain).await;
    met(&hub, &meow).await;
    // Purr hears of the new one the next time it asks.
    hurry(&purr).await;
    met(&purr, &meow).await;

    // Everyone's posts are shared from the start, and a Space next door can be joined.
    let (mut mochi, mut luna) = (Cat::new(&purr, "mochi").await, Cat::new(&meow, "luna").await);
    soon("both share", || async { sqlx::query_scalar::<_, bool>("select bool_and(everyone and theirs) from peers").fetch_one(&meow.db).await.unwrap().then_some(()) }).await;
    mochi.post(Audience::Public, "hello, everyone").await;
    soon("the post", || async { anywhere(&meow, "hello, everyone").await.then_some(()) }).await;
    assert_eq!(luna.page(Feed::Everyone, None).await[0].text, "hello, everyone");

    // Leaving the relay ends nothing, and whoever comes later doesn't hear of it.
    assert_eq!(relay::leave(&meow.db, None).await.unwrap(), 1);
    soon("the relay hears that", || async { (sqlx::query_scalar::<_, i64>("select count(*) from relay_nodes where domain = $1").bind(&meow.config.domain).fetch_one(&hub.db).await.unwrap() == 0).then_some(()) }).await;
    rounds(&purr).await;
    met(&purr, &meow).await;
    let late = serve(&db, 4).await;
    uses(&late, &hub.config.domain).await;
    met(&late, &hub).await;
    hurry(&purr).await;
    met(&late, &purr).await;
    rounds(&late).await;
    let mut wanted = vec![hub.config.domain.clone(), purr.config.domain.clone()];
    wanted.sort();
    assert_eq!(peers(&late).await, wanted);
}

#[sqlx::test]
async fn what_an_admin_decides_counts_for_more(db: PgPool) {
    let (hub, purr, meow) = tokio::join!(serve(&db, 1), serve(&db, 2), serve(&db, 3));
    relay::open(&hub.db, "on").await.unwrap();
    uses(&purr, &hub.config.domain).await;
    uses(&meow, &hub.config.domain).await;
    met(&hub, &meow).await;
    hurry(&purr).await;
    hurry(&meow).await;
    met(&purr, &meow).await;

    // Purr's admin wants nothing to do with meow, and no list changes that.
    assert!(remove_peer(&purr.db, &meow.config.domain).await.unwrap());
    soon("it is gone", || async { (sqlx::query_scalar::<_, i64>("select count(*) from peers where domain = $1").bind(&meow.config.domain).fetch_one(&purr.db).await.unwrap() == 0).then_some(()) }).await;
    rounds(&purr).await;
    assert_eq!(peers(&purr).await, std::slice::from_ref(&hub.config.domain));

    // Until they change their mind, and then no relay can part the two.
    let about = ask_about(&purr.config, &own(&meow)).await.unwrap();
    add_peer(&purr.config, &purr.db, &about).await.unwrap();
    met(&purr, &meow).await;
    assert!(relay::set(&hub.db, &meow.config.domain, "blocked").await.unwrap());
    rounds(&purr).await;
    assert!(peers(&purr).await.contains(&meow.config.domain), "purr's admin approved it");
    // The relay itself had it from its own list, and parts with it.
    soon("the relay parts with it", || async { (!peers(&hub).await.contains(&meow.config.domain)).then_some(()) }).await;
    // Banned there, it hears so, and what it had stays.
    rounds(&meow).await;
    let trouble: String = sqlx::query_scalar("select trouble from relays").fetch_one(&meow.db).await.unwrap();
    assert!(trouble.contains("banned"), "{trouble}");
    assert!(peers(&meow).await.contains(&purr.config.domain));
}

#[sqlx::test]
async fn a_ban_reaches_those_who_had_it_from_there(db: PgPool) {
    let (hub, purr, meow) = tokio::join!(serve(&db, 1), serve(&db, 2), serve(&db, 3));
    relay::open(&hub.db, "on").await.unwrap();
    uses(&meow, &hub.config.domain).await;
    met(&hub, &meow).await;
    uses(&purr, &hub.config.domain).await;
    met(&purr, &hub).await;
    hurry(&meow).await;
    met(&purr, &meow).await;
    let (mut mochi, mut luna) = (Cat::new(&purr, "mochi").await, Cat::new(&meow, "luna").await);
    luna.post(Audience::Public, "buy my fish").await;
    soon("the post", || async { anywhere(&purr, "buy my fish").await.then_some(()) }).await;
    assert!(relay::set(&hub.db, &meow.config.domain, "blocked").await.unwrap());
    hurry(&purr).await;
    soon("it is gone, with what it said", || async { (!peers(&purr).await.contains(&meow.config.domain) && !anywhere(&purr, "buy my fish").await).then_some(()) }).await;
    assert!(mochi.page(Feed::Everyone, None).await.is_empty());
    // Once the ban ends it comes back by itself.
    assert!(relay::set(&hub.db, &meow.config.domain, "free").await.unwrap());
    hurry(&meow).await;
    soon("it is listed", || async { peers(&hub).await.contains(&meow.config.domain).then_some(()) }).await;
    hurry(&purr).await;
    met(&purr, &meow).await;
}

#[sqlx::test]
async fn a_relay_that_lets_in_by_hand(db: PgPool) {
    let (hub, purr) = tokio::join!(serve(&db, 1), serve(&db, 2));
    // Before it is one, it says so.
    assert!(relay::add(&purr.config, &purr.db, &hub.config.domain).await.unwrap().unwrap().contains("isn't a relay"));
    relay::open(&hub.db, "ask").await.unwrap();
    rounds(&purr).await;
    assert_eq!(peers(&purr).await, [""; 0]);
    assert_eq!(peers(&hub).await, [""; 0]);
    let trouble: String = sqlx::query_scalar("select trouble from relays").fetch_one(&purr.db).await.unwrap();
    assert!(trouble.contains("hasn't let"), "{trouble}");
    assert!(relay::set(&hub.db, &purr.config.domain, "listed").await.unwrap());
    hurry(&purr).await;
    met(&purr, &hub).await;
}

/// Asks a relay as whoever that is, and gives the status and the answer.
async fn ask(hub: &Server, who: &Forger, headers: Option<Vec<(&'static str, String)>>, listed: bool) -> (StatusCode, RelayAnswer) {
    let (address, body) = (format!("{}/api/v1/relay", own(hub)), serde_json::to_vec(&RelayAsk { listed }).unwrap());
    let mut request = hub.http.post(&address).body(body.clone());
    for (name, value) in headers.unwrap_or_else(|| who.headers("POST", &address, &body, now(), &nonce())) {
        request = request.header(name, value);
    }
    let answer = request.send().await.unwrap();
    (answer.status(), answer.json().await.unwrap_or_default())
}

#[sqlx::test]
async fn a_relay_hears_only_who_has_the_name(db: PgPool) {
    let (hub, purr) = tokio::join!(serve(&db, 1), serve(&db, 2));
    let count = async || sqlx::query_scalar::<_, i64>("select count(*) from relay_nodes").fetch_one(&hub.db).await.unwrap();
    let real = Forger::new(2, &purr.config.domain);
    assert_eq!(ask(&hub, &real, None, true).await.0, StatusCode::NOT_FOUND, "it is no relay");
    relay::open(&hub.db, "on").await.unwrap();
    // Under purr's name with another key, under the relay's own name, and as a server that isn't there.
    for liar in [Forger::new(9, &purr.config.domain), Forger::new(9, &hub.config.domain), Forger::new(1, &hub.config.domain), Forger::new(9, "localhost:1")] {
        assert_eq!(ask(&hub, &liar, None, true).await.0, StatusCode::FORBIDDEN, "{}", liar.who);
    }
    assert_eq!(count().await, 0);
    let (address, body) = (format!("{}/api/v1/relay", own(&hub)), serde_json::to_vec(&RelayAsk { listed: true }).unwrap());
    // For another address, or for another request, or from long ago.
    for (address, body, at) in [("https://else.example/api/v1/relay", &body[..], now()), (&address, br#"{"listed":false}"#, now()), (&address, &body, now() - 1000)] {
        assert_eq!(ask(&hub, &real, Some(real.headers("POST", address, body, at, &nonce())), true).await.0, StatusCode::FORBIDDEN);
    }
    assert_eq!(count().await, 0);
    let headers = real.headers("POST", &address, &body, now(), &nonce());
    let (status, answer) = ask(&hub, &real, Some(headers.clone()), true).await;
    assert_eq!((status, answer.nodes), (StatusCode::OK, vec![hub.config.domain.clone()]));
    assert_eq!(ask(&hub, &real, Some(headers), true).await.0, StatusCode::FORBIDDEN, "once");
    // Known by now, and still nobody else can take it off the list.
    assert_eq!(ask(&hub, &Forger::new(9, &purr.config.domain), None, false).await.0, StatusCode::FORBIDDEN);
    assert_eq!(count().await, 1);
    // Someone banned can't get off the list of the banned by leaving.
    assert!(relay::set(&hub.db, &purr.config.domain, "blocked").await.unwrap());
    assert_eq!(ask(&hub, &real, None, false).await.0, StatusCode::FORBIDDEN);
    assert_eq!(count().await, 1);
}

/// A relay, or a server on a list, that says of itself and of others whatever a test wants.
async fn liar(about: impl FnOnce(String) -> AboutServer, answer: Arc<Mutex<RelayAnswer>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let name = format!("localhost:{}", listener.local_addr().unwrap().port());
    let about = about(name.clone());
    let routes = Router::new().route("/.well-known/purrlor", get(async move || Json(about))).route("/api/v1/relay", post(async move || Json(answer.lock().unwrap().clone())));
    tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    name
}

#[sqlx::test]
async fn a_relay_that_lies_gets_nobody_taken_for_another(db: PgPool) {
    let (purr, meow) = tokio::join!(serve(&db, 2), serve(&db, 3));
    let key = |secret: u8| BASE64.encode(Forger::new(secret, "").key.verifying_key().as_bytes());
    let says = |server: String, name: &str, secret: u8, relay: bool| AboutServer { server, protocols: vec![PEER_PROTOCOL], origin: format!("http://{name}"), key: key(secret), calls: None, relay };
    let list = Arc::new(Mutex::new(RelayAnswer::default()));
    // One that says it is meow, and one that is itself.
    let twin = liar(|name| says(meow.config.domain.clone(), &name, 9, false), Default::default()).await;
    let plain = liar(|name| says(name.clone(), &name, 8, false), Default::default()).await;
    let hub = liar(|name| says(name.clone(), &name, 7, true), list.clone()).await;
    let own_name = purr.config.domain.clone();
    list.lock().unwrap().nodes = vec![twin.clone(), own_name.clone(), "../../etc".into(), "a b".into(), "localhost:1".into(), plain.clone(), plain.clone()];
    uses(&purr, &hub).await;
    soon("the honest one", || async { (peers(&purr).await == [plain.clone()]).then_some(()) }).await;

    // Approved by hand, meow is nothing a relay can touch, by a ban or under another key.
    let about = ask_about(&purr.config, &own(&meow)).await.unwrap();
    add_peer(&purr.config, &purr.db, &about).await.unwrap();
    *list.lock().unwrap() = RelayAnswer { waiting: false, nodes: vec![twin.clone(), meow.config.domain.clone()], blocked: vec![meow.config.domain.clone(), own_name] };
    rounds(&purr).await;
    let (stored, relay): (Vec<u8>, Option<String>) = sqlx::query_as("select key, relay from peers where domain = $1").bind(&meow.config.domain).fetch_one(&purr.db).await.unwrap();
    assert_eq!((BASE64.encode(&stored), relay), (key(3), None));
    // Not being on the list any more ends nothing.
    assert!(peers(&purr).await.contains(&plain));
    // A relay's ban only counts for those it brought: this one came from another.
    sqlx::query("update peers set relay = 'other.example' where domain = $1").bind(&plain).execute(&purr.db).await.unwrap();
    list.lock().unwrap().blocked.push(plain.clone());
    rounds(&purr).await;
    assert!(peers(&purr).await.contains(&plain));

    // Whoever has the name and another key all of a sudden isn't who was there before.
    sqlx::query("update peers set key = $2, heard_at = null, added_at = now() - interval '1 day' where domain = $1").bind(&plain).bind(&[5u8; 32][..]).execute(&purr.db).await.unwrap();
    *list.lock().unwrap() = RelayAnswer { waiting: false, nodes: vec![plain.clone()], blocked: vec![] };
    rounds(&purr).await;
    assert_eq!(sqlx::query_scalar::<_, Vec<u8>>("select key from peers where domain = $1").bind(&plain).fetch_one(&purr.db).await.unwrap(), [5; 32]);
}
