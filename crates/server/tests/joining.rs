//! Making an account with a code, with a confirmed address, and with both.
#![allow(clippy::unwrap_used)]
mod common;

use std::sync::{Arc, Mutex};

use common::{PASSWORD, Server, server};
use purrlor_server::admin;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::{io::{AsyncBufReadExt, AsyncWriteExt, BufReader}, net::TcpListener};

/// A mail server that keeps what it gets: to whom, and the whole mail. It asks for no password and knows no TLS.
async fn mailbox() -> (String, Arc<Mutex<Vec<(String, String)>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("smtp://{}", listener.local_addr().unwrap());
    let all = Arc::new(Mutex::new(Vec::new()));
    let kept = all.clone();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let kept = kept.clone();
            tokio::spawn(async move {
                let (from, mut to) = stream.split();
                let mut lines = BufReader::new(from).lines();
                to.write_all(b"220 here\r\n").await.unwrap();
                let (mut whom, mut text, mut inside) = (String::new(), String::new(), false);
                while let Ok(Some(line)) = lines.next_line().await {
                    let said = if inside {
                        if line != "." {
                            text += &format!("{line}\n");
                            continue;
                        }
                        inside = false;
                        kept.lock().unwrap().push((whom.clone(), std::mem::take(&mut text)));
                        "250 kept"
                    } else if line.starts_with("RCPT TO:") {
                        whom = line[9..].trim_end_matches('>').into();
                        "250 yes"
                    } else if line == "DATA" {
                        inside = true;
                        "354 go on"
                    } else {
                        "250 yes"
                    };
                    to.write_all(format!("{said}\r\n").as_bytes()).await.unwrap();
                }
            });
        }
    });
    (address, all)
}

async fn admin_of(server: &Server) -> String {
    let token = server.sign_up("boss").await;
    assert!(purrlor_server::make_admin(&server.db, "boss", true).await.unwrap());
    token
}

async fn ask(server: &Server, token: &str, method: Method, path: &str, body: Value) -> (StatusCode, Value) {
    let answer = server.http.request(method, format!("http://{}/api/v1/admin/{path}", server.address)).bearer_auth(token).json(&body).send().await.unwrap();
    (answer.status(), answer.json().await.unwrap_or(Value::Null))
}

async fn set(server: &Server, token: &str, new: Value) -> StatusCode {
    ask(server, token, Method::PATCH, "settings", new).await.0
}

async fn about(server: &Server) -> Value {
    server.http.get(format!("http://{}/api/v1/server", server.address)).send().await.unwrap().json().await.unwrap()
}

/// Each from an address of its own, so that only what is to be slowed down is.
async fn join(server: &Server, from: u8, name: &str, more: Value) -> (StatusCode, Value) {
    let mut body = json!({ "name": name, "password": PASSWORD, "app": "test" });
    body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    let answer = server.http.post(format!("http://{}/api/v1/auth/sign-up", server.address)).header("x-forwarded-for", format!("10.1.0.{from}")).json(&body).send().await.unwrap();
    (answer.status(), answer.json().await.unwrap_or(Value::Null))
}

#[sqlx::test]
async fn with_a_code(db: PgPool) {
    let server = server(db).await;
    let boss = admin_of(&server).await;
    assert_eq!(about(&server).await["sign_up_code"], false);
    assert_eq!(set(&server, &boss, json!({ "sign_up_code": "has space" })).await, StatusCode::BAD_REQUEST);
    assert_eq!(set(&server, &boss, json!({ "sign_up_code": " catnip " })).await, StatusCode::OK);
    let said = about(&server).await;
    assert_eq!((&said["sign_up"], &said["sign_up_code"], &said["sign_up_email"]), (&json!(true), &json!(true), &json!(false)));
    assert!(!said.to_string().contains("catnip"), "only that there is one");

    for wrong in [json!({}), json!({ "code": "" }), json!({ "code": "catni" }), json!({ "code": "CATNIP" })] {
        assert_eq!(join(&server, 1, "luna", wrong).await.0, StatusCode::UNAUTHORIZED);
    }
    assert_eq!(join(&server, 1, "luna", json!({ "code": " catnip " })).await.0, StatusCode::OK);
    // Nobody tries them all.
    for _ in 0..30 {
        join(&server, 2, "felix", json!({ "code": "guess" })).await;
    }
    assert_eq!(join(&server, 2, "felix", json!({ "code": "catnip" })).await.0, StatusCode::TOO_MANY_REQUESTS);

    // The same on the command line, which the running server sees by itself.
    let new = admin::new_code(&server.db).await.unwrap();
    common::peers::soon("the new code counts", || async { (join(&server, 3, "mochi", json!({ "code": new })).await.0 == StatusCode::OK).then_some(()) }).await;
    assert_eq!(join(&server, 4, "tofu", json!({ "code": "catnip" })).await.0, StatusCode::UNAUTHORIZED);
    admin::no_code(&server.db).await.unwrap();
    common::peers::soon("none is needed", || async { (about(&server).await["sign_up_code"] == false).then_some(()) }).await;
    assert_eq!(join(&server, 4, "tofu", json!({})).await.0, StatusCode::OK);
}

#[sqlx::test]
async fn with_a_confirmed_address(db: PgPool) {
    let server = server(db).await;
    let boss = admin_of(&server).await;
    let (there, all) = mailbox().await;
    // Nobody could confirm anything without a mail server.
    assert_eq!(set(&server, &boss, json!({ "sign_up_email": true })).await, StatusCode::BAD_REQUEST);
    assert!(admin::sign_up_email(&server.db, true).await.is_err());
    for bad in [json!({ "mail_server": "mail.example", "mail_from": "purr@cats.example" }), json!({ "mail_server": there, "mail_from": "nobody" })] {
        assert_eq!(set(&server, &boss, bad).await, StatusCode::BAD_REQUEST);
    }
    assert_eq!(set(&server, &boss, json!({ "mail_server": there, "mail_from": "purr@cats.example", "sign_up_email": true })).await, StatusCode::OK);
    let (status, tried) = ask(&server, &boss, Method::POST, "mail", json!({ "to": "boss@cats.example" })).await;
    assert_eq!((status, &tried["trouble"]), (StatusCode::OK, &Value::Null), "{tried}");
    assert_eq!(all.lock().unwrap().pop().unwrap().0, "boss@cats.example");

    for bad in [json!({}), json!({ "email": "luna" }), json!({ "email": "luna@cats.example\r\nRCPT TO:<all@cats.example>" })] {
        assert_eq!(join(&server, 1, "luna", bad).await.0, StatusCode::BAD_REQUEST);
    }
    assert_eq!(join(&server, 1, "boss", json!({ "email": "luna@cats.example" })).await.0, StatusCode::CONFLICT);
    assert!(all.lock().unwrap().is_empty());
    let (status, answer) = join(&server, 1, "luna", json!({ "email": "Luna@cats.example" })).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer.as_object().unwrap().len(), 1, "no session yet: {answer}");
    let (to, mail) = all.lock().unwrap().pop().unwrap();
    assert_eq!(to, "Luna@cats.example");
    let code = mail.lines().find_map(|line| line.strip_prefix("Subject: ")).unwrap()[..6].to_owned();
    assert!(code.bytes().all(|byte| byte.is_ascii_digit()), "{mail}");
    assert!(mail.contains("purr.example") && !mail.contains(PASSWORD));
    assert_eq!(server.login("luna", PASSWORD).await.0, StatusCode::UNAUTHORIZED, "there is no account before that");

    let confirm = async |ticket: &Value, code: &str| server.post("sign-up/confirm", "", json!({ "confirm": ticket, "code": code, "app": "test" })).await;
    let other = if code == "000000" { "000001" } else { "000000" };
    assert_eq!(confirm(&answer["confirm"], other).await.0, StatusCode::UNAUTHORIZED);
    let (status, made) = confirm(&answer["confirm"], &format!("{} {}", &code[..3], &code[3..])).await;
    assert_eq!(status, StatusCode::OK);
    let token = made["session"].as_str().unwrap();
    let (_, me) = server.call(Method::GET, "me", token, Value::Null).await;
    assert_eq!((&me["email"], &me["welcomed"]), (&json!("Luna@cats.example"), &json!(false)));
    server.ok("welcomed", token, Value::Null).await;
    assert_eq!(server.call(Method::GET, "me", token, Value::Null).await.1["welcomed"], true);
    assert_eq!(confirm(&answer["confirm"], &code).await.0, StatusCode::NOT_FOUND, "it is good once");

    // An address that is taken: whoever asks can't tell, and its owner is told.
    let (status, answer) = join(&server, 2, "felix", json!({ "email": "luna@CATS.example" })).await;
    assert_eq!((status, answer.as_object().unwrap().len()), (StatusCode::OK, 1));
    let (_, mail) = all.lock().unwrap().pop().unwrap();
    assert!(mail.contains("There is one") && mail.contains("@luna:purr.example") || mail.contains("luna"), "{mail}");
    for _ in 0..4 {
        assert_eq!(confirm(&answer["confirm"], "123456").await.0, StatusCode::UNAUTHORIZED);
    }
    assert_eq!(confirm(&answer["confirm"], "123456").await.0, StatusCode::NOT_FOUND, "five tries and no more");

    // One address isn't flooded, whoever asks.
    for from in 10..13 {
        assert_eq!(join(&server, from, &format!("cat{from}"), json!({ "email": "tofu@cats.example" })).await.0, StatusCode::OK);
    }
    assert_eq!(join(&server, 13, "cat13", json!({ "email": "Tofu@cats.example" })).await.0, StatusCode::TOO_MANY_REQUESTS);

    // An admin sees addresses, and can change one.
    let (_, people) = ask(&server, &boss, Method::GET, "people?find=luna@cats", Value::Null).await;
    assert_eq!(people["people"][0]["email"], "Luna@cats.example");
    assert_eq!(ask(&server, &boss, Method::POST, "people/luna/email", json!({ "reason": "moon@cats.example" })).await.0, StatusCode::OK);
    assert_eq!(server.call(Method::GET, "me", token, Value::Null).await.1["email"], "moon@cats.example");
    assert!(admin::email(&server.config, &server.db, "boss", "MOON@cats.example").await.unwrap_err().contains("another account"));
    admin::email(&server.config, &server.db, "luna", "").await.unwrap();
    assert_eq!(server.call(Method::GET, "me", token, Value::Null).await.1["email"], Value::Null);
}

#[sqlx::test]
async fn the_mail_servers_password_stays_here(db: PgPool) {
    let server = server(db).await;
    let boss = admin_of(&server).await;
    let (there, all) = mailbox().await;
    let new = json!({ "mail_server": there, "mail_user": "purr", "mail_password": "very secret", "mail_from": "purr@cats.example" });
    assert_eq!(set(&server, &boss, new).await, StatusCode::OK);
    let (_, overview) = ask(&server, &boss, Method::GET, "overview", Value::Null).await;
    assert_eq!(overview["settings"]["mail_password"], "********");
    let (_, log) = ask(&server, &boss, Method::GET, "audit", Value::Null).await;
    assert!(!format!("{overview}{log}").contains("very secret"));
    let kept: Vec<u8> = sqlx::query_scalar("select mail_password from settings").fetch_one(&server.db).await.unwrap();
    assert!(!String::from_utf8_lossy(&kept).contains("secret"));
    // Sent back as it is shown, it stays what it was.
    assert_eq!(set(&server, &boss, json!({ "mail_password": "********", "mail_from": "cats@cats.example" })).await, StatusCode::OK);
    assert_eq!(sqlx::query_scalar::<_, Vec<u8>>("select mail_password from settings").fetch_one(&server.db).await.unwrap(), kept);
    // It isn't said to another server, or to one that doesn't encrypt.
    assert_eq!(set(&server, &boss, json!({ "mail_server": "smtp://other.example" })).await, StatusCode::BAD_REQUEST);
    let (_, tried) = ask(&server, &boss, Method::POST, "mail", json!({ "to": "boss@cats.example" })).await;
    assert!(tried["trouble"].as_str().is_some_and(|why| !why.is_empty() && !why.contains("very secret")), "{tried}");
    assert!(all.lock().unwrap().is_empty());
    assert_eq!(set(&server, &boss, json!({ "mail_server": "" })).await, StatusCode::OK);
    assert_eq!(sqlx::query_scalar::<_, Option<Vec<u8>>>("select mail_password from settings").fetch_one(&server.db).await.unwrap(), None);
}
