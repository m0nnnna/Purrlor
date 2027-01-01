//! What an admin needs to know and do from time to time: errors, numbers, and files that are taken down.
#![allow(clippy::unwrap_used)]
mod common;

use common::{Live, Server, config, png, server, upload};
use purrlor_protocol::*;
use purrlor_server::{RUNNING, admin, errors::{self, Trouble}, takedown::{self, Back}};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::{PgPool, postgres::PgPoolOptions};

async fn admin_of(server: &Server) -> String {
    let token = server.sign_up("boss").await;
    assert!(purrlor_server::make_admin(&server.db, "boss", true).await.unwrap());
    token
}

async fn ask(server: &Server, token: &str, method: Method, path: &str, body: Value) -> (StatusCode, Value) {
    let answer = server.http.request(method, format!("http://{}/api/v1/admin/{path}", server.address)).bearer_auth(token).json(&body).send().await.unwrap();
    (answer.status(), answer.json().await.unwrap_or(Value::Null))
}

async fn tell(server: &Server, from: &str, body: Value) -> StatusCode {
    server.http.post(format!("http://{}/api/v1/errors", server.address)).header("x-forwarded-for", from).json(&body).send().await.unwrap().status()
}

#[sqlx::test]
async fn errors_are_grouped_and_cleared(db: PgPool) {
    let server = server(db.clone()).await;
    let boss = admin_of(&server).await;
    let luna = server.sign_up("luna").await;

    // A browser says what went wrong. Nothing says whose it was.
    for line in [12, 99] {
        let said = json!({ "message": format!("TypeError: no row {line}"), "stack": format!("TypeError\n at draw (page.js:{line}:5)"), "where": "/u/:name", "who": "luna" });
        assert_eq!(tell(&server, "10.0.0.1", said).await, StatusCode::NO_CONTENT);
    }
    assert_eq!(tell(&server, "10.0.0.1", json!({ "message": "  " })).await, StatusCode::NO_CONTENT);
    errors::keep(&db, Trouble { message: "the database: password=hunter2".into(), reference: "abcd1234".into(), ..Trouble::default() }).await.unwrap();

    let all = errors::all(&db, None).await.unwrap();
    assert_eq!(all.iter().map(|one| (one.source.as_str(), one.message.as_str(), one.count, one.reference.as_str())).collect::<Vec<_>>(), [("server", "the database: password=…", 1, "abcd1234"), ("web", "TypeError: no row 99", 2, "")]);
    assert_eq!((all[1].place.as_str(), errors::all(&db, Some("web")).await.unwrap().len()), ("/u/:name", 1));
    assert_eq!(errors::lately(&db, 15).await.unwrap(), (1, 2));
    sqlx::query("update errors set recent = array[last - 3600000] where source = 'web'").execute(&db).await.unwrap();
    assert_eq!(errors::lately(&db, 15).await.unwrap(), (1, 0));

    // One address can't fill it, and isn't told so.
    for number in 0..30_u8 {
        let other = format!("{}: another", char::from(b'a' + number % 26));
        assert_eq!(tell(&server, "10.0.0.2", json!({ "message": other })).await, StatusCode::NO_CONTENT);
    }
    let many = errors::all(&db, Some("web")).await.unwrap().len();
    assert!((2..=14).contains(&many), "{many}");

    // Only an admin sees them, and clears them.
    assert_eq!(ask(&server, &luna, Method::GET, "health", Value::Null).await.0, StatusCode::FORBIDDEN);
    assert_eq!(ask(&server, &luna, Method::DELETE, "errors", Value::Null).await.0, StatusCode::FORBIDDEN);
    let (status, health) = ask(&server, &boss, Method::GET, "health", Value::Null).await;
    assert_eq!((status, health["errors"].as_array().unwrap().len()), (StatusCode::OK, many + 1));
    assert!(health["numbers"].as_str().unwrap().contains("POST /api/v1/errors"), "{health}");
    assert_eq!(ask(&server, &boss, Method::DELETE, "errors", Value::Null).await.0, StatusCode::NO_CONTENT);
    assert!(errors::all(&db, None).await.unwrap().is_empty());

    // So many different ones are kept, and the oldest go.
    sqlx::query("insert into errors (key, source, message, first, last, recent) select n::text, 'server', n::text, n, n, array[n] from generate_series(1, 200) n").execute(&db).await.unwrap();
    errors::keep(&db, Trouble { message: "new".into(), ..Trouble::default() }).await.unwrap();
    let all = errors::all(&db, None).await.unwrap();
    assert_eq!((all.len(), all[0].message.as_str(), all[199].message.as_str()), (200, "new", "2"));
}

#[sqlx::test]
async fn numbers_are_for_whoever_has_the_token(db: PgPool) {
    let set = config(&tempfile::tempdir().unwrap());
    assert!(admin::numbers(&set, &db).await.unwrap_err().contains("isn't running"));
    let options = db.connect_options().as_ref().clone().application_name(RUNNING);
    let server = server(PgPoolOptions::new().max_connections(10).connect_with(options).await.unwrap()).await;
    let token = server.sign_up("mochi").await;
    let (mut live, _) = server.hello(&token, &[], 0).await;
    let (space, channel) = live.space().await;
    live.say(space, channel, "a secret thing").await;
    assert_eq!(live.act(Action::MessageDelete { space, channel, message: Id::new() }).await.unwrap_err(), Code::NotFound);
    live.get(Query::Keys {}).await.unwrap();

    let fetch = async |token: &str| {
        let answer = server.http.get(format!("http://{}/api/v1/metrics", server.address)).bearer_auth(token).send().await.unwrap();
        (answer.status(), answer.text().await.unwrap())
    };
    let key = admin::numbers_token(&set, &db, false).await.unwrap();
    assert_eq!(key, admin::numbers_token(&set, &db, false).await.unwrap());
    for wrong in ["", "x", &token] {
        assert_eq!(fetch(wrong).await.0, StatusCode::NOT_FOUND);
    }
    let (status, said) = fetch(&key).await;
    assert_eq!(status, StatusCode::OK);
    for line in [
        r#"purrlor_actions_total{action="MessageSend",result="Ok"} 1"#, r#"purrlor_actions_total{action="MessageDelete",result="NotFound"} 1"#, r#"purrlor_queries_total{query="Keys",result="Ok"} 1"#,
        r#"purrlor_action_seconds_count{action="MessageSend"} 1"#, r#"purrlor_action_seconds_bucket{action="MessageSend",le="+Inf"} 1"#, "purrlor_connected 1", r#"purrlor_http_requests_total{route="GET /api/v1/metrics",status="4xx"} 3"#,
    ] {
        assert!(said.contains(&format!("{line}\n")), "{line} isn't in\n{said}");
    }
    assert!(!said.contains("secret") && !said.contains(&space.to_string()) && !said.contains("mochi"), "only how much, never what or whose");

    let words = admin::numbers(&set, &db).await.unwrap();
    assert!(words.starts_with("up 0 min") && words.contains("MessageSend: half within"), "{words}");

    let new = admin::numbers_token(&set, &db, true).await.unwrap();
    assert_eq!((fetch(&key).await.0, fetch(&new).await.0), (StatusCode::NOT_FOUND, StatusCode::OK));
}

struct Cat {
    id: Id,
    token: String,
    live: Live,
}

async fn cat(server: &Server, name: &str) -> Cat {
    let token = server.sign_up(name).await;
    let (live, frames) = server.hello(&token, &[], 0).await;
    let FromServer::Snapshot { state: Snapshot::Account { account, .. }, .. } = &frames[0] else { panic!("{frames:?}") };
    Cat { id: account.id, token, live }
}

#[sqlx::test]
async fn what_is_taken_down_is_given_to_nobody(db: PgPool) {
    let server = server(db.clone()).await;
    let boss = admin_of(&server).await;
    let (mut mochi, mut luna) = (cat(&server, "mochi").await, cat(&server, "luna").await);
    let bytes: Vec<Vec<u8>> = [10, 90, 170, 250].map(|shade| png(20, 20, shade)).into();
    let mut files = Vec::new();
    for bytes in &bytes {
        files.push(upload(&server, &mochi.token, bytes).await);
    }
    let [posted, private, hung, said] = &files[..] else { panic!() };
    let create = |post: Id, audience: Audience, file: &File| Action::PostCreate { post, audience, text: "look".into(), files: vec![file.clone()], repost: None, video: None, nsfw: false, warning: String::new() };
    let post = Id::new();
    mochi.live.act(create(post, Audience::Public, posted)).await.unwrap();
    mochi.live.act(create(Id::new(), Audience::OnlyMe, private)).await.unwrap();
    let album = Album { title: "Paws".into(), pieces: vec![Piece { file: hung.clone(), ..Piece::default() }], ..Album::default() };
    let page = Page(vec![PageBlock::Gallery { title: "Art".into(), side: Side::Left, albums: vec![album] }]);
    mochi.live.act(Action::ProfileChange { display: None, bio: None, color: None, avatar: None, banner: None, page: Some(page), style: None, plain: false }).await.unwrap();
    let (space, channel) = mochi.live.space().await;
    mochi.live.attach(space, channel, "here", vec![said.clone()]).await.unwrap();

    let query = luna.live.address(&posted.media).await.unwrap();
    let public = format!("post={post}");
    assert_eq!((server.fetch(&posted.media, &query).await.status(), server.fetch(&posted.media, &public).await.status()), (StatusCode::OK, StatusCode::OK));

    // Taken down by its address: addresses from before give nothing either, and nobody gets new ones.
    let address = format!("https://purr.example/media/{}?{query}", posted.media);
    assert_eq!(ask(&server, &luna.token, Method::POST, "files", json!({ "file": address })).await.0, StatusCode::FORBIDDEN);
    assert_eq!(ask(&server, &boss, Method::POST, "files", json!({ "file": "https://purr.example/p/x" })).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(ask(&server, &boss, Method::POST, "files", json!({ "file": address, "reason": "not\u{7} theirs" })).await, (StatusCode::OK, json!({ "taken": 1 })));
    assert_eq!(ask(&server, &boss, Method::POST, "files", json!({ "file": address })).await, (StatusCode::OK, json!({ "taken": 0 })));
    assert_eq!((server.fetch(&posted.media, &query).await.status(), server.fetch(&posted.media, &public).await.status()), (StatusCode::NOT_FOUND, StatusCode::NOT_FOUND));
    assert_eq!((luna.live.address(&posted.media).await, mochi.live.address(&posted.media).await), (None, None));

    // The same one can't be uploaded again, by anyone, nor used again by who has it.
    let id = Id::new();
    let (status, _) = common::part(&server, &luna.token, &format!("upload={id}&size={}", bytes[0].len()), bytes[0].clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(mochi.live.attach(space, channel, "again", vec![posted.clone()]).await.is_err());

    // It can be given back while its bytes are there.
    let (_, listed) = ask(&server, &boss, Method::GET, "files", Value::Null).await;
    assert_eq!((&listed["files"][0]["hash"], &listed["files"][0]["by"], &listed["files"][0]["reason"]), (&json!(posted.hash()), &json!("boss"), &json!("not theirs")));
    assert_eq!(ask(&server, &boss, Method::DELETE, &format!("files/{}", posted.hash()), Value::Null).await.0, StatusCode::NO_CONTENT);
    assert_eq!(ask(&server, &boss, Method::DELETE, &format!("files/{}", posted.hash()), Value::Null).await.0, StatusCode::NOT_FOUND);
    assert_eq!(server.fetch(&posted.media, &query).await.status(), StatusCode::OK);

    // One album, and then everything they show to everyone: not what only they see, nor what is in a channel.
    let set = config(&tempfile::tempdir().unwrap());
    assert_eq!(admin::files_of(&set, &db, "@mochi", Some(" paws")).await.unwrap(), (mochi.id, vec![hung.hash().to_owned()]));
    assert!(admin::files_of(&set, &db, "mochi", Some("Tails")).await.is_err() && admin::files_of(&set, &db, "luna", None).await.is_err());
    let (_, mut all) = admin::files_of(&set, &db, "mochi", None).await.unwrap();
    all.sort();
    let mut both = vec![posted.hash().to_owned(), hung.hash().to_owned()];
    both.sort();
    assert_eq!(all, both);
    assert_eq!(ask(&server, &boss, Method::POST, "files", json!({ "person": "mochi" })).await, (StatusCode::OK, json!({ "taken": 2 })));
    assert!(mochi.live.address(&private.media).await.is_some() && mochi.live.address(&said.media).await.is_some());

    // Deleted for good: its bytes are gone, and giving it back only lets people upload it again.
    assert_eq!(ask(&server, &boss, Method::DELETE, "files", Value::Null).await, (StatusCode::OK, json!({ "deleted": 2 })));
    assert_eq!(takedown::give_back(&db, None, posted.hash(), "").await.unwrap(), Back::Deleted);
    assert_ne!(server.fetch(&posted.media, &query).await.status(), StatusCode::OK);
    upload(&server, &mochi.token, &bytes[0]).await;
    assert_eq!(server.fetch(&posted.media, &query).await.status(), StatusCode::OK);
    assert_eq!(server.fetch(&hung.media, "of=mochi").await.status(), StatusCode::NOT_FOUND);

    let log: Vec<String> = admin::audit(&db, 20).await.unwrap().into_iter().map(|(_, by, what, about, why)| format!("{by} {what} {about} {why}").trim().to_owned()).collect();
    assert!(log.contains(&format!("boss file taken down: {}  not theirs", posted.hash())) && log.contains(&"boss 2 files taken down mochi".to_owned()), "{log:?}");
}
