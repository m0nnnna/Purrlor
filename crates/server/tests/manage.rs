//! What a server's admins see and change in the app.
#![allow(clippy::unwrap_used)]
mod common;

use common::{PASSWORD, Server, peers::own, server, server_called};
use purrlor_protocol::*;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;

/// `../admin` since `call` is about signing in.
async fn ask(server: &Server, token: &str, method: Method, path: &str, body: Value) -> (StatusCode, Value) {
    let mut request = server.http.request(method, format!("http://{}/api/v1/admin/{path}", server.address)).bearer_auth(token);
    if !body.is_null() {
        request = request.json(&body);
    }
    let answer = request.send().await.unwrap();
    (answer.status(), answer.json().await.unwrap_or(Value::Null))
}

async fn see(server: &Server, token: &str, path: &str) -> Value {
    let (status, answer) = ask(server, token, Method::GET, path, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{path}: {answer}");
    answer
}

async fn admin(server: &Server) -> String {
    let token = server.sign_up("boss").await;
    assert!(purrlor_server::make_admin(&server.db, "boss", true).await.unwrap());
    token
}

async fn log(server: &Server, token: &str) -> Vec<String> {
    let lines = see(server, token, "audit").await;
    lines["lines"].as_array().unwrap().iter().rev().map(|line| {
        let say = |what: &str| line[what].as_str().unwrap_or("-").to_owned();
        format!("{}: {} {} {}", say("by"), say("action"), say("about"), say("reason")).trim().to_owned()
    }).collect()
}

#[sqlx::test]
async fn only_admins_and_only_after_confirming(db: PgPool) {
    let server = server(db).await;
    let (boss, luna) = (admin(&server).await, server.sign_up("luna").await);
    let all = [
        (Method::GET, "overview", Value::Null), (Method::GET, "people", Value::Null), (Method::GET, "servers", Value::Null), (Method::GET, "audit", Value::Null),
        (Method::PATCH, "settings", json!({ "sign_up": false })), (Method::POST, "people", json!({ "name": "new" })), (Method::POST, "people/boss/password", json!({})),
        (Method::POST, "servers/ask", json!({ "address": "x.example" })), (Method::POST, "servers", json!({ "address": "x.example" })),
        (Method::PUT, "servers/x.example", json!({ "everyone": true })), (Method::DELETE, "servers/x.example", Value::Null),
        (Method::POST, "relays", json!({ "domain": "x.example" })), (Method::DELETE, "relays/x.example", Value::Null),
        (Method::PUT, "relay", json!({ "open": "on" })), (Method::PUT, "relay/x.example", json!({ "state": "blocked" })),
    ];
    for (method, path, body) in &all {
        assert_eq!(ask(&server, "", method.clone(), path, body.clone()).await.0, StatusCode::UNAUTHORIZED, "{method} {path}");
        let (status, answer) = ask(&server, &luna, method.clone(), path, body.clone()).await;
        assert_eq!((status, answer["code"].as_str()), (StatusCode::FORBIDDEN, Some("forbidden")), "{method} {path}");
    }
    // Later, an admin still sees all of it, but proves that it is them before changing anything.
    sqlx::query("update sessions set confirmed_at = now() - interval '11 minutes'").execute(&server.db).await.unwrap();
    for (method, path, body) in &all {
        let (status, answer) = ask(&server, &boss, method.clone(), path, body.clone()).await;
        if *method == Method::GET {
            assert_eq!(status, StatusCode::OK, "{path}");
        } else {
            assert_eq!((status, answer["code"].as_str()), (StatusCode::FORBIDDEN, Some("step_up")), "{method} {path}");
        }
    }
    // Another site can't do it through an admin's browser.
    let elsewhere = server.http.patch(format!("http://{}/api/v1/admin/settings", server.address)).bearer_auth(&boss).header("origin", "https://evil.example").json(&json!({ "sign_up": false })).send().await.unwrap();
    assert_eq!(elsewhere.status(), StatusCode::FORBIDDEN);
    assert!(log(&server, &boss).await.is_empty());
}

#[sqlx::test]
async fn settings_count_at_once_and_after_a_restart(db: PgPool) {
    let mut server = server(db).await;
    let boss = admin(&server).await;
    let before = see(&server, &boss, "overview").await;
    assert_eq!((&before["settings"]["sign_up"], &before["settings"]["calls"], &before["calls_answer"], &before["streams_answer"]), (&json!(true), &json!(false), &Value::Null, &Value::Null));
    assert_eq!((&before["counts"]["people"], &before["counts"]["admins"]), (&json!(1), &json!(1)));

    let (mut live, _) = server.hello(&boss, &[], 0).await;
    let (status, now) = ask(&server, &boss, Method::PATCH, "settings", json!({ "sign_up": false, "upload_mb": 7 })).await;
    assert_eq!((status, &now["sign_up"], &now["upload_mb"], &now["video_mb"]), (StatusCode::OK, &json!(false), &json!(7), &before["settings"]["video_mb"]));
    assert!(matches!(live.next().await, FromServer::Going { .. }), "apps come back and hear of the new limit");
    let mut live = server.live().await;
    live.hello(&boss, &[]).await;
    let FromServer::Welcome { limits, .. } = live.next().await else { panic!() };
    assert_eq!(limits.upload, 7 << 20);
    let no = server.post("sign-up", "", json!({ "name": "late", "password": PASSWORD, "app": "test" })).await;
    assert_eq!(no.0, StatusCode::FORBIDDEN);

    for wrong in [json!({ "videos_most": 0 }), json!({ "upload_mb": 0 }), json!({ "upload_mb": 5000 }), json!({ "sign_up": "yes" }), json!({ "secret": "x" })] {
        assert_eq!(ask(&server, &boss, Method::PATCH, "settings", wrong.clone()).await.0, StatusCode::BAD_REQUEST, "{wrong}");
    }
    // There is nothing beside this server that could do it.
    for wrong in [json!({ "calls": true }), json!({ "streams": true })] {
        assert_eq!(ask(&server, &boss, Method::PATCH, "settings", wrong.clone()).await.0, StatusCode::NOT_FOUND, "{wrong}");
    }
    assert_eq!(log(&server, &boss).await, ["boss: signing up turned off -", "boss: largest file set to 7 MB -"]);
    let (_, now) = ask(&server, &boss, Method::PATCH, "settings", json!({ "videos_most": 3, "previews": false })).await;
    assert_eq!((&now["videos_most"], &now["previews"]), (&json!(3), &json!(false)));

    server.close();
    let server = server.again().await;
    assert_eq!(see(&server, &boss, "overview").await["settings"], now);
    // From the command line, beside the running server.
    purrlor_server::admin::sign_ups(&server.db, true).await.unwrap();
    for _ in 0..50 {
        if see(&server, &boss, "overview").await["settings"]["sign_up"] == true {
            server.sign_up("late").await;
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("the server never saw it");
}

#[sqlx::test]
async fn people_are_looked_after(db: PgPool) {
    let server = server(db).await;
    let boss = admin(&server).await;
    let luna = server.sign_up("luna").await;
    let act = async |path: &str, body: Value| ask(&server, &boss, Method::POST, path, body).await;

    // A new account, with a password that works.
    let (status, new) = act("people", json!({ "name": "@Tofu" })).await;
    assert_eq!((status, &new["name"]), (StatusCode::OK, &json!("tofu")));
    assert_eq!(server.login("tofu", new["password"].as_str().unwrap()).await.0, StatusCode::OK);
    assert_eq!(act("people", json!({ "name": "tofu" })).await.0, StatusCode::CONFLICT);
    assert_eq!(act("people", json!({ "name": "to fu" })).await.0, StatusCode::BAD_REQUEST);

    let names = async |query: &str| see(&server, &boss, query).await["people"].as_array().unwrap().iter().map(|person| person["name"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
    assert_eq!(names("people").await, ["boss", "luna", "tofu"]);
    assert_eq!(names("people?find=UN").await, ["luna"]);
    // By email address, as someone writes who has forgotten their name.
    sqlx::query("update accounts set email = 'Luna@cats.example' where name = 'luna'").execute(&server.db).await.unwrap();
    assert_eq!(names("people?find=luna%40CATS.example").await, ["luna"]);
    assert_eq!(names("people?find=%25").await, Vec::<String>::new(), "a sign that stands for any letters elsewhere");
    assert_eq!(names("people?after=boss").await, ["luna", "tofu"]);

    // Luna is an admin for a while.
    let (mut live, _) = server.hello(&luna, &[], 0).await;
    assert_eq!(act("people/luna/admin", json!({ "reason": "helps out" })).await.0, StatusCode::OK);
    assert!(matches!(live.next().await, FromServer::Going { .. }));
    see(&server, &luna, "people").await;
    assert_eq!(act("people/luna/not-admin", json!({})).await.0, StatusCode::OK);
    assert_eq!(ask(&server, &luna, Method::GET, "people", Value::Null).await.0, StatusCode::FORBIDDEN);

    // Nobody does these to themselves, or to someone who isn't there.
    for what in ["not-admin", "password", "second", "deactivate"] {
        assert_eq!(act(&format!("people/boss/{what}"), json!({})).await.0, StatusCode::FORBIDDEN, "{what}");
        assert_eq!(act(&format!("people/nobody/{what}"), json!({})).await.0, StatusCode::NOT_FOUND, "{what}");
    }
    assert_eq!(act("people/luna/explode", json!({})).await.0, StatusCode::NOT_FOUND);

    let (status, new) = act("people/luna/password", json!({ "reason": "forgot it" })).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(server.call(Method::GET, "me", &luna, Value::Null).await.0, StatusCode::UNAUTHORIZED, "signed out");
    assert_eq!(server.login("luna", PASSWORD).await.0, StatusCode::UNAUTHORIZED);
    let (status, back) = server.login("luna", new["password"].as_str().unwrap()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(act("people/luna/hide", json!({})).await.0, StatusCode::OK);
    assert_eq!(see(&server, &boss, "people?find=luna").await["people"][0]["hidden"], true);
    assert_eq!(act("people/luna/deactivate", json!({ "reason": "asked\nfor it" })).await, (StatusCode::OK, json!({ "left": "" })));
    assert_eq!(server.call(Method::GET, "me", back["session"].as_str().unwrap(), Value::Null).await.0, StatusCode::UNAUTHORIZED);
    let gone = see(&server, &boss, "people?find=luna").await["people"][0].clone();
    assert_eq!((&gone["gone"], &gone["seen"]), (&json!(true), &Value::Null));
    assert_eq!(act("people/luna/admin", json!({})).await.0, StatusCode::NOT_FOUND, "deactivated is for good");
    assert_eq!(log(&server, &boss).await, [
        "boss: account created tofu", "boss: made admin luna helps out", "boss: no longer admin luna", "boss: password reset luna forgot it", "boss: public page hidden luna", "boss: deactivated luna askedfor it",
    ]);
}

#[sqlx::test]
async fn the_log_and_people_come_in_pages(db: PgPool) {
    let server = server(db).await;
    let boss = admin(&server).await;
    sqlx::query("insert into server_audit (action) select 'number ' || n from generate_series(1, 120) n").execute(&server.db).await.unwrap();
    sqlx::query("insert into accounts (id, name, password) select gen_random_uuid(), 'cat' || lpad(n::text, 3, '0'), '' from generate_series(1, 60) n").execute(&server.db).await.unwrap();
    let (mut seen, mut before) = (0, String::new());
    loop {
        let page = see(&server, &boss, &format!("audit{before}")).await;
        let lines = page["lines"].as_array().unwrap();
        seen += lines.len();
        before = format!("?before={}", lines.last().unwrap()["id"]);
        if page["more"] == false {
            break;
        }
    }
    assert_eq!(seen, 120);
    let first = see(&server, &boss, "people").await;
    let last = first["people"].as_array().unwrap().last().unwrap()["name"].as_str().unwrap().to_owned();
    let second = see(&server, &boss, &format!("people?after={last}")).await;
    assert_eq!((&first["more"], &second["more"], second["people"].as_array().unwrap().len()), (&json!(true), &json!(false), 11));
}

/// A database of its own inside the test's.
async fn schema(db: &PgPool, name: &'static str) -> PgPool {
    sqlx::query(sqlx::AssertSqlSafe(format!("create schema {name}"))).execute(db).await.unwrap();
    let pool = sqlx::postgres::PgPoolOptions::new().max_connections(3).connect_with((*db.connect_options()).clone().options([("search_path", name)])).await.unwrap();
    // When the test ends the first is closed, and the database can only go once nothing uses it.
    let (test, own) = (db.clone(), pool.clone());
    tokio::spawn(async move {
        test.close_event().await;
        own.close().await;
    });
    pool
}

#[sqlx::test(migrations = false)]
async fn servers_and_relays(db: PgPool) {
    let (here, there) = (server_called(schema(&db, "purr").await, "purr.example", 7, |_| {}).await, server_called(schema(&db, "meow").await, "meow.example", 8, |_| {}).await);
    let boss = admin(&here).await;
    let alone = see(&here, &boss, "servers").await;
    assert_eq!((&alone["own"]["domain"], &alone["servers"], &alone["open"]), (&json!("purr.example"), &json!([]), &json!("off")));
    let address = own(&there);

    let (_, about) = ask(&here, &boss, Method::POST, "servers/ask", json!({ "address": address })).await;
    assert_eq!(about["domain"], "meow.example");
    let (_, wrong) = ask(&here, &boss, Method::POST, "servers", json!({ "address": address, "fingerprint": "00" })).await;
    assert!(wrong["trouble"].as_str().unwrap().contains("another key"), "{wrong}");
    let (_, nobody) = ask(&here, &boss, Method::POST, "servers/ask", json!({ "address": "http://localhost:1" })).await;
    assert!(nobody["trouble"].is_string(), "{nobody}");
    assert_eq!(see(&here, &boss, "servers").await["servers"], json!([]));

    let (status, done) = ask(&here, &boss, Method::POST, "servers", json!({ "address": address, "fingerprint": about["fingerprint"] })).await;
    assert_eq!((status, done), (StatusCode::OK, json!({})));
    assert_eq!(ask(&here, &boss, Method::PUT, "servers/meow.example", json!({ "everyone": true })).await.0, StatusCode::NO_CONTENT);
    let known = see(&here, &boss, "servers").await["servers"][0].clone();
    assert_eq!((&known["domain"], &known["everyone"], &known["relay"]), (&json!("meow.example"), &json!(true), &Value::Null));
    assert_eq!(ask(&here, &boss, Method::DELETE, "servers/meow.example", Value::Null).await.0, StatusCode::NO_CONTENT);
    assert_eq!(ask(&here, &boss, Method::DELETE, "servers/else.example", Value::Null).await.0, StatusCode::NOT_FOUND);
    assert_eq!(see(&here, &boss, "servers").await["servers"], json!([]));

    assert_eq!(ask(&here, &boss, Method::PUT, "relay", json!({ "open": "maybe" })).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(ask(&here, &boss, Method::PUT, "relay", json!({ "open": "ask" })).await.0, StatusCode::NO_CONTENT);
    assert_eq!(ask(&here, &boss, Method::PUT, "relay/else.example", json!({ "state": "blocked" })).await.0, StatusCode::NO_CONTENT);
    assert_eq!(ask(&here, &boss, Method::PUT, "relay/other.example", json!({ "state": "listed" })).await.0, StatusCode::CONFLICT, "it doesn't wait");
    assert!(ask(&here, &boss, Method::POST, "relays", json!({ "domain": "purr.example" })).await.1["trouble"].is_string());
    let all = see(&here, &boss, "servers").await;
    assert_eq!((&all["open"], &all["nodes"][0]["state"]), (&json!("ask"), &json!("blocked")));
    assert_eq!(log(&here, &boss).await, [
        "boss: approved the server meow.example -", "boss: everyone's public posts shared with meow.example -", "boss: removed the server meow.example -", "boss: is a relay for those let in -", "boss: banned from the relay: else.example -",
    ]);
}
