//! Signing in, second steps, and what keeps others out.
#![allow(clippy::unwrap_used)]
mod common;

use common::{PASSWORD, server, server_with};
use data_encoding::{BASE32_NOPAD, BASE64URL_NOPAD};
use hmac::{Hmac, KeyInit, Mac};
use purrlor_protocol::*;
use reqwest::{Client, Method, StatusCode, header};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use webauthn_authenticator_rs::{WebauthnAuthenticator, softpasskey::SoftPasskey};
use webauthn_rs::prelude::Url;

/// What an authenticator app would show, some 30-second steps from now.
fn code(secret: &str, ahead: i64) -> String {
    let secret = BASE32_NOPAD.decode(secret.as_bytes()).unwrap();
    let step = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64 / 30 + ahead;
    let hash = Hmac::<sha1::Sha1>::new_from_slice(&secret).unwrap().chain_update(step.to_be_bytes()).finalize().into_bytes();
    let at = usize::from(hash[19] & 15);
    format!("{:06}", (u32::from_be_bytes(hash[at..at + 4].try_into().unwrap()) & 0x7fff_ffff) % 1_000_000)
}

/// Turns an authenticator on. Gives its secret and the recovery codes.
async fn authenticator(server: &common::Server, token: &str) -> (String, Vec<String>) {
    // What follows is about the code of right now, so not in the last seconds of one.
    let into = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() % 30;
    if into > 22 {
        tokio::time::sleep(std::time::Duration::from_secs(30 - into)).await;
    }
    let start = server.ok("authenticator/start", token, Value::Null).await;
    let secret = start["secret"].as_str().unwrap().to_owned();
    let (status, _) = server.post("authenticator/finish", token, json!({ "ticket": start["ticket"], "code": "000000x" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "it isn't on until a code from it is right");
    let done = server.ok("authenticator/finish", token, json!({ "ticket": start["ticket"], "code": code(&secret, 0) })).await;
    let codes = done["recovery_codes"].as_array().unwrap().iter().map(|code| code.as_str().unwrap().into()).collect();
    (secret, codes)
}

#[sqlx::test]
async fn a_password_signs_in_and_a_wrong_one_does_not(db: PgPool) {
    let server = server(db).await;
    let token = server.sign_up("Mochi").await;
    let (_, me) = server.call(Method::GET, "me", &token, Value::Null).await;
    assert_eq!(me["name"], "@mochi:purr.example");
    for name in ["mochi", "@mochi:purr.example", "MOCHI "] {
        assert_eq!(server.login(name, PASSWORD).await.0, StatusCode::OK, "{name}");
    }
    let (wrong, nobody) = (server.login("mochi", "wrong password").await, server.login("nobody", PASSWORD).await);
    assert_eq!(wrong, (StatusCode::UNAUTHORIZED, json!({ "code": "signed_out" })));
    assert_eq!(wrong, nobody, "it doesn't say which was wrong");

    for (name, password) in [("mochi", PASSWORD), ("MOCHI", PASSWORD), ("a", PASSWORD), ("bad name", PASSWORD), ("luna:other.example", PASSWORD), ("luna", "short")] {
        let (status, _) = server.post("sign-up", "", json!({ "name": name, "password": password, "app": "test" })).await;
        assert!(status.is_client_error(), "{name}");
    }
    for token in ["", "nonsense"] {
        assert_eq!(server.call(Method::GET, "me", token, Value::Null).await.0, StatusCode::UNAUTHORIZED);
    }
}

#[sqlx::test]
async fn sign_up_can_be_closed(db: PgPool) {
    let server = server_with(db, |config| config.sign_up = false).await;
    let (status, _) = server.post("sign-up", "", json!({ "name": "mochi", "password": PASSWORD, "app": "test" })).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[sqlx::test]
async fn an_authenticator_guards_the_account(db: PgPool) {
    let server = server(db).await;
    let token = server.sign_up("mochi").await;
    let (secret, recovery) = authenticator(&server, &token).await;
    assert_eq!(recovery.len(), 10);

    // The password alone gives a ticket, which is not a session.
    let (_, half) = server.login("mochi", PASSWORD).await;
    assert_eq!((&half["session"], &half["second"]), (&Value::Null, &json!(["totp", "recovery"])));
    let ticket = half["ticket"].as_str().unwrap();
    assert_eq!(server.call(Method::GET, "me", ticket, Value::Null).await.0, StatusCode::UNAUTHORIZED);
    let second = async |ticket: &Value, code: &str| server.post("second", "", json!({ "ticket": ticket, "code": code, "app": "test" })).await;

    assert_eq!(second(&half["ticket"], &code(&secret, 0)).await.0, StatusCode::UNAUTHORIZED, "the code that turned it on is used up");
    let next = code(&secret, 1);
    let (status, done) = second(&half["ticket"], &next).await;
    assert_eq!(status, StatusCode::OK, "{done}");
    assert_eq!(second(&half["ticket"], &recovery[0]).await.0, StatusCode::NOT_FOUND, "so is the ticket");

    let (_, half) = server.login("mochi", PASSWORD).await;
    assert_eq!(second(&half["ticket"], &next).await.0, StatusCode::UNAUTHORIZED, "each code works once");
    assert_eq!(second(&half["ticket"], &recovery[0]).await.0, StatusCode::OK);
    let (_, half) = server.login("mochi", PASSWORD).await;
    assert_eq!(second(&half["ticket"], &recovery[0]).await.0, StatusCode::UNAUTHORIZED, "each recovery code too");
    let (_, me) = server.call(Method::GET, "me", &token, Value::Null).await;
    assert_eq!(me["recovery_codes_left"], 9);

    // New ones end the old ones, and turning it off ends them all.
    let fresh = server.ok("recovery-codes", &token, Value::Null).await;
    assert_eq!(second(&half["ticket"], &recovery[1]).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(second(&half["ticket"], fresh["recovery_codes"][0].as_str().unwrap()).await.0, StatusCode::OK);
    assert_eq!(server.call(Method::DELETE, "authenticator", &token, Value::Null).await.0, StatusCode::NO_CONTENT);
    assert!(server.login("mochi", PASSWORD).await.1["session"].is_string());
}

#[sqlx::test]
async fn guessing_gets_slow(db: PgPool) {
    let server = server(db).await;
    let token = server.sign_up("mochi").await;
    let from = async |address: &str, password: &str| {
        let request = server.http.post(format!("http://{}/api/v1/auth/login", server.address)).header("x-forwarded-for", format!("1.1.1.1, {address}"));
        request.json(&json!({ "name": "mochi", "password": password, "app": "test" })).send().await.unwrap().status()
    };
    for _ in 0..5 {
        assert_eq!(from("9.9.9.9", "wrong password").await, StatusCode::UNAUTHORIZED);
    }
    assert_eq!(from("9.9.9.9", PASSWORD).await, StatusCode::TOO_MANY_REQUESTS, "even the right one waits");
    assert_eq!(from("8.8.8.8", PASSWORD).await, StatusCode::OK, "and nobody else does");

    // Codes are counted for the account, wherever they come from, and all at once is no way round it.
    let (_, recovery) = authenticator(&server, &token).await;
    let (_, half) = server.login("mochi", PASSWORD).await;
    let guess = |code: String| server.post("second", "", json!({ "ticket": half["ticket"], "code": code, "app": "test" }));
    let answers = futures_util::future::join_all((0..40).map(|n| guess(format!("{n:05}x")))).await;
    assert_eq!(answers.iter().filter(|(status, _)| *status == StatusCode::UNAUTHORIZED).count(), 5);
    let (status, answer) = guess(recovery[0].clone()).await;
    assert!(status == StatusCode::TOO_MANY_REQUESTS && answer["wait"].as_u64().unwrap() > 20_000, "{status} {answer}");
}

#[sqlx::test]
async fn a_passkey_is_a_second_step(db: PgPool) {
    let server = server(db).await;
    let token = server.sign_up("mochi").await;
    let origin = Url::parse("http://localhost:8080").unwrap();
    let mut device = SoftPasskey::new(true);
    let whole = |options: &Value| json!({ "publicKey": options });

    let start = server.ok("passkeys/start", &token, Value::Null).await;
    assert_eq!(start["options"]["authenticatorSelection"]["userVerification"], "required");
    let made = device.do_registration(origin.clone(), serde_json::from_value(whole(&start["options"])).unwrap()).unwrap();
    let body = json!({ "ticket": start["ticket"], "credential": made, "name": "test key" });
    assert_eq!(server.ok("passkeys/finish", &token, body.clone()).await["recovery_codes"].as_array().unwrap().len(), 10);
    assert_eq!(server.post("passkeys/finish", &token, body).await.0, StatusCode::NOT_FOUND, "a ticket is good once");

    let (_, half) = server.login("mochi", PASSWORD).await;
    assert_eq!(half["second"], json!(["passkey", "recovery"]));
    let start = server.ok("passkey/start", "", json!({ "ticket": half["ticket"] })).await;
    let answer = device.do_authentication(origin.clone(), serde_json::from_value(whole(&start["options"])).unwrap()).unwrap();
    let done = server.ok("passkey/finish", "", json!({ "ticket": start["ticket"], "credential": answer, "app": "test" })).await;
    assert!(done["session"].is_string());

    // An old answer doesn't fit a new question.
    let start = server.ok("passkey/start", "", json!({ "ticket": half["ticket"] })).await;
    let (status, _) = server.post("passkey/finish", "", json!({ "ticket": start["ticket"], "credential": answer, "app": "test" })).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[sqlx::test]
async fn sensitive_changes_ask_again(db: PgPool) {
    let server = server(db.clone()).await;
    let token = server.sign_up("mochi").await;
    let (secret, _) = authenticator(&server, &token).await;
    let long_ago = async || sqlx::query("update sessions set confirmed_at = now() - interval '11 minutes'").execute(&db).await.unwrap();
    long_ago().await;
    for (method, path, body) in [
        (Method::POST, "password", json!({ "password": "another password" })),
        (Method::POST, "authenticator/start", Value::Null),
        (Method::DELETE, "authenticator", Value::Null),
        (Method::POST, "passkeys/start", Value::Null),
        (Method::DELETE, "passkeys/00000000-0000-0000-0000-000000000000", Value::Null),
        (Method::POST, "recovery-codes", Value::Null),
    ] {
        assert_eq!(server.call(method, path, &token, body).await, (StatusCode::FORBIDDEN, json!({ "code": "step_up" })), "{path}");
    }
    let (status, _) = server.post("step-up", &token, json!({ "password": PASSWORD })).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "a password isn't enough with a second step on");
    server.ok("step-up", &token, json!({ "code": code(&secret, 1) })).await;

    // Changing the password signs the other devices out.
    sqlx::query("update authenticators set last_step = 0").execute(&db).await.unwrap();
    let (_, half) = server.login("mochi", PASSWORD).await;
    let other = server.ok("second", "", json!({ "ticket": half["ticket"], "code": code(&secret, 0), "app": "other" })).await;
    let other = other["session"].as_str().unwrap();
    let (mut live, _) = server.hello(other, &[], 0).await;
    server.ok("password", &token, json!({ "password": "another password" })).await;
    let mut told = false;
    while let Some(frame) = live.maybe().await {
        told = matches!(frame, FromServer::Error { id: None, failure } if failure.code == Code::SignedOut);
    }
    assert!(told, "it is told why, and cut off");
    assert_eq!(server.call(Method::GET, "me", other, Value::Null).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(server.call(Method::GET, "me", &token, Value::Null).await.0, StatusCode::OK);
    assert_eq!(server.login("mochi", PASSWORD).await.0, StatusCode::UNAUTHORIZED);
}

#[sqlx::test]
async fn devices_are_listed_and_can_be_ended(db: PgPool) {
    let server = server(db.clone()).await;
    let (first, luna) = (server.sign_up("mochi").await, server.sign_up("luna").await);
    let second = server.login("mochi", PASSWORD).await.1;
    let (_, devices) = server.call(Method::GET, "sessions", &first, Value::Null).await;
    assert_eq!(devices.as_array().unwrap().len(), 2);
    let path = format!("sessions/{}", second["id"].as_str().unwrap());
    assert_eq!(server.call(Method::DELETE, &path, &luna, Value::Null).await.0, StatusCode::NOT_FOUND, "not someone else's");
    // Called something by whoever it is of.
    let name = async |token: &str, name: &str| server.call(Method::PUT, &path, token, json!({ "name": name })).await.0;
    assert_eq!(name(&luna, "Mine now").await, StatusCode::NOT_FOUND);
    assert_eq!(name(&first, &"x".repeat(61)).await, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(name(&first, " The  kitchen\ntablet ").await, StatusCode::NO_CONTENT);
    let (_, devices) = server.call(Method::GET, "sessions", &first, Value::Null).await;
    let names: Vec<&str> = devices.as_array().unwrap().iter().map(|one| one["name"].as_str().unwrap()).collect();
    assert!(names.contains(&"The kitchen tablet") && names.contains(&""), "{names:?}");
    assert_eq!(server.call(Method::DELETE, &path, &first, Value::Null).await.0, StatusCode::NO_CONTENT);
    assert_eq!(server.call(Method::GET, "me", second["session"].as_str().unwrap(), Value::Null).await.0, StatusCode::UNAUTHORIZED);
    server.ok("logout", &first, Value::Null).await;
    assert_eq!(server.call(Method::GET, "me", &first, Value::Null).await.0, StatusCode::UNAUTHORIZED);

    sqlx::query("update sessions set used_at = now() - interval '91 days'").execute(&db).await.unwrap();
    assert_eq!(server.call(Method::GET, "me", &luna, Value::Null).await.0, StatusCode::UNAUTHORIZED);
}

#[sqlx::test]
async fn a_browser_gets_a_cookie_and_other_sites_get_nothing(db: PgPool) {
    let server = server(db).await;
    server.sign_up("mochi").await;
    let browser = Client::builder().cookie_store(true).build().unwrap();
    let address = |path: &str| format!("http://{}/api/v1/auth/{path}", server.address);
    let login = json!({ "name": "mochi", "password": PASSWORD, "app": "web" });
    let answer = browser.post(address("login")).header(header::ORIGIN, "http://localhost:8080").json(&login).send().await.unwrap();
    let cookie = answer.headers()[header::SET_COOKIE].to_str().unwrap().to_owned();
    assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict"), "{cookie}");
    assert_eq!(answer.json::<Value>().await.unwrap()["session"], Value::Null, "scripts don't see the token");
    assert_eq!(browser.get(address("me")).send().await.unwrap().status(), StatusCode::OK);

    for site in ["https://evil.example", "http://localhost:8081", "null"] {
        let answer = browser.post(address("logout")).header(header::ORIGIN, site).send().await.unwrap();
        assert_eq!(answer.status(), StatusCode::FORBIDDEN, "{site}");
        let mut upgrade = tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(format!("ws://{}/api/v1/live", server.address)).unwrap();
        upgrade.headers_mut().insert("origin", site.parse().unwrap());
        assert!(tokio_tungstenite::connect_async(upgrade).await.is_err(), "{site}");
    }
}

#[sqlx::test]
async fn an_app_signs_in_through_the_browser(db: PgPool) {
    let server = server(db.clone()).await;
    let token = server.sign_up("mochi").await;
    sqlx::query("update sessions set confirmed_at = now() - interval '1 day'").execute(&db).await.unwrap();
    let challenge = BASE64URL_NOPAD.encode(&Sha256::digest(b"only the app knows"));
    let code = async || server.ok("app/code", &token, json!({ "challenge": challenge })).await["code"].clone();
    let trade = async |code: &Value, verifier: &str| server.post("app/token", "", json!({ "code": code, "verifier": verifier, "app": "desktop" })).await;

    let stolen = code().await;
    assert_eq!(trade(&stolen, "a guess").await.0, StatusCode::FORBIDDEN);
    assert_eq!(trade(&stolen, "only the app knows").await.0, StatusCode::NOT_FOUND, "one try each");
    let (status, answer) = trade(&code().await, "only the app knows").await;
    assert_eq!(status, StatusCode::OK);
    let (_, me) = server.call(Method::GET, "me", answer["session"].as_str().unwrap(), Value::Null).await;
    assert_eq!((&me["name"], &me["confirmed"]), (&json!("@mochi:purr.example"), &json!(false)), "it is as confirmed as the browser was");
}

#[sqlx::test]
async fn an_admin_can_require_a_second_step_and_help_someone_who_lost_theirs(db: PgPool) {
    let server = server(db.clone()).await;
    let (boss, luna) = (server.sign_up("boss").await, server.sign_up("luna").await);
    let everyone = json!({ "second_step_for": "everyone" });
    let require = async |token: &str| server.call(Method::PUT, "admin/settings", token, everyone.clone()).await;
    assert_eq!(require(&boss).await.0, StatusCode::FORBIDDEN);
    assert!(purrlor_server::make_admin(&db, "@Boss", true).await.unwrap());
    assert!(!purrlor_server::make_admin(&db, "boss:meow.example", true).await.unwrap(), "nobody of another server");
    assert_eq!(require(&boss).await, (StatusCode::FORBIDDEN, json!({ "code": "needs_second" })), "they need one themselves");
    authenticator(&server, &boss).await;

    let (mut live, _) = server.hello(&luna, &[], 0).await;
    assert_eq!(require(&boss).await.0, StatusCode::NO_CONTENT);
    while live.maybe().await.is_some() {}

    // All Luna can do now is set one up.
    let mut live = server.live().await;
    live.hello(&luna, &[]).await;
    assert!(matches!(live.next().await, FromServer::Error { id: None, failure } if failure.code == Code::NeedsSecond));
    assert_eq!(server.post("app/code", &luna, json!({ "challenge": "" })).await.1["code"], "needs_second");
    authenticator(&server, &luna).await;
    server.hello(&luna, &[], 0).await;
    let (status, _) = server.call(Method::DELETE, "authenticator", &luna, Value::Null).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "nor take it off again");

    // Luna loses the phone and the codes.
    assert_eq!(server.post("admin/accounts/boss/remove-second-steps", &luna, Value::Null).await.0, StatusCode::FORBIDDEN);
    assert_eq!(server.post("admin/accounts/luna/remove-second-steps", &boss, Value::Null).await.0, StatusCode::NO_CONTENT);
    assert_eq!(server.call(Method::GET, "me", &luna, Value::Null).await.0, StatusCode::UNAUTHORIZED);
    let (_, back) = server.login("luna", PASSWORD).await;
    assert_eq!(back["needs_second"], true);
    let noted: Vec<String> = sqlx::query_scalar("select action from server_audit order by id").fetch_all(&db).await.unwrap();
    assert_eq!(noted, ["second step required for everyone", "second steps removed"]);
}

#[sqlx::test]
async fn the_web_app_is_served_with_care(db: PgPool) {
    let folder = tempfile::tempdir().unwrap();
    let web = folder.path().join("web");
    std::fs::create_dir_all(web.join("app")).unwrap();
    for (name, text) in [("index.html", "<p>the app"), ("app/a-1.js", "1"), ("../outside", "secret")] {
        std::fs::write(web.join(name), text).unwrap();
    }
    let server = server_with(db, |config| config.web = Some(web)).await;
    let get = async |path: &str| {
        let answer = server.http.get(format!("http://{}{path}", server.address)).send().await.unwrap();
        let header = |name: &str| answer.headers().get(name).map(|value| value.to_str().unwrap().to_owned()).unwrap_or_default();
        (answer.status().as_u16(), header("cache-control"), header("content-security-policy"), answer.text().await.unwrap())
    };
    for path in ["/", "/invite/123", "/s/1/2"] {
        let (status, keep, policy, text) = get(path).await;
        assert_eq!((status, keep.as_str(), text.as_str()), (200, "no-cache", "<p>the app"), "{path}");
        assert!(policy.contains("script-src 'self' 'wasm-unsafe-eval';") && policy.contains("frame-ancestors 'none'"), "{policy}");
    }
    let (status, keep, ..) = get("/app/a-1.js").await;
    assert!(status == 200 && keep.contains("immutable"));
    // An old page asking for a file of the version before must not get the app's page as if it were code.
    assert_eq!(get("/app/a-0.js").await.0, 404);
    assert_eq!(get("/api/v1/nothing").await.0, 404);
    assert!(!get("/..%2foutside").await.3.contains("secret"));
    // What is shared into an installed app while its service worker is gone, by this version and by the app before it.
    for path in ["/share", "/share-target"] {
        let answer = server.http.post(format!("http://{}{path}", server.address)).body("title=x").send().await.unwrap();
        assert_eq!((answer.status().as_u16(), answer.text().await.unwrap().as_str()), (200, "<p>the app"), "{path}");
    }
    let about: serde_json::Value = serde_json::from_str(&get("/api/v1/server").await.3).unwrap();
    assert_eq!(about, serde_json::json!({ "domain": "purr.example", "protocol": 1, "sign_up": true, "sign_up_code": false, "sign_up_email": false, "old_app": false }));
    // A browser may still have the page of the app that had this address before, from after ours was made.
    let answer = server.http.get(format!("http://{}/", server.address)).header("if-modified-since", "Fri, 01 Jan 2100 00:00:00 GMT").send().await.unwrap();
    assert_eq!(answer.status(), 200);
}

/// What the old app kept in a browser names rooms of the old server. They are called here as the importer calls them.
#[sqlx::test]
async fn rooms_of_the_old_server_have_names_here(db: PgPool) {
    let server = server(db).await;
    let token = server.sign_up("mochi").await;
    let ask = async || server.post("brought", &token, json!({ "things": ["!den:old.example", "!den:old.example category c"] })).await;
    let (status, ids) = ask().await;
    assert_eq!((status, ids.as_array().unwrap().len()), (StatusCode::OK, 2));
    assert!(ids[0] != ids[1] && ids[0].as_str().unwrap().parse::<Id>().is_ok());
    assert_eq!(ask().await.1, ids, "always the same");
    assert_eq!(server.post("brought", "", json!({ "things": [] })).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(server.post("brought", &token, json!({ "things": vec!["!a:b"; 501] })).await.1["code"], "too_large");
}
