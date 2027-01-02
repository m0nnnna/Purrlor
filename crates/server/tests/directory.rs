//! What a server has for everyone: emotes, badges and bug reports.
#![allow(clippy::unwrap_used)]
mod common;

use common::{Server, peers::Cat, png, server, upload};
use purrlor_protocol::*;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;

async fn ask(server: &Server, token: &str, method: Method, path: &str, body: Value) -> (StatusCode, Value) {
    let request = server.http.request(method, format!("http://{}/api/v1/admin/{path}", server.address)).bearer_auth(token).json(&body);
    let answer = request.send().await.unwrap();
    (answer.status(), answer.json().await.unwrap_or(Value::Null))
}

async fn directory(cat: &mut Cat) -> (Directory, Vec<Badge>, bool) {
    match cat.live.get(Query::Directory { known: String::new() }).await.unwrap() {
        Answer::Directory { directory: Some(directory), given, share, .. } => (directory, given, share),
        other => panic!("{other:?}"),
    }
}

fn names(directory: &Directory) -> Vec<&str> {
    directory.emotes.iter().map(|shared| shared.emote.name.as_str()).collect()
}

fn share(emote: Id, name: &str, media: &str) -> Action {
    Action::EmoteShare { emote, name: name.into(), media: media.into(), used: Used::Both }
}

/// An admin and two others.
async fn three(server: &Server) -> (Cat, Cat, Cat) {
    let boss = Cat::new(server, "boss").await;
    assert!(purrlor_server::make_admin(&server.db, "boss", true).await.unwrap());
    (boss, Cat::new(server, "mochi").await, Cat::new(server, "tofu").await)
}

#[sqlx::test]
async fn emotes_for_everyone(db: PgPool) {
    let server = server(db).await;
    let (boss, mut mochi, mut tofu) = three(&server).await;
    let (wave, other) = (upload(&server, &mochi.token, &png(64, 64, 1)).await, upload(&server, &mochi.token, &png(64, 64, 2)).await);
    let emote = Id::new();
    tofu.no(share(emote, "wave", &wave.media), Code::NotFound).await;
    mochi.no(share(emote, "wa ve", &wave.media), Code::BadRequest).await;
    mochi.ok(share(emote, "wave", &wave.media)).await;
    mochi.ok(share(emote, "wave", &wave.media)).await;
    mochi.no(share(Id::new(), "wave", &other.media), Code::Conflict).await;

    // Anyone has it and sees its picture, and can react with it in any Space.
    let (all, _, may) = directory(&mut tofu).await;
    assert_eq!((&all.emotes[..], may), (&[Shared { emote: Emote { id: emote, name: "wave".into(), media: wave.media.clone(), used: Used::Both }, by: mochi.name.clone() }][..], true));
    assert!(tofu.live.address(&wave.media).await.is_some());
    let (space, channel) = tofu.live.space().await;
    let (message, _) = tofu.live.say(space, channel, "hello").await;
    tofu.ok(Action::MessageReact { space, channel, message, what: ":wave:".into(), on: true }).await;
    tofu.no(Action::MessageReact { space, channel, message, what: ":wove:".into(), on: true }, Code::NotFound).await;

    // The same again isn't sent again.
    let Ok(Answer::Directory { mark, .. }) = tofu.live.get(Query::Directory { known: String::new() }).await else { panic!() };
    assert!(matches!(tofu.live.get(Query::Directory { known: mark.clone() }).await, Ok(Answer::Directory { directory: None, mark: same, .. }) if same == mark));

    // Only an admin hides one. Its owner can't put it back.
    let hide = |hidden: bool| json!({ "hidden": hidden });
    assert_eq!(ask(&server, &tofu.token, Method::PUT, &format!("emotes/{emote}"), hide(true)).await.0, StatusCode::FORBIDDEN);
    assert_eq!(ask(&server, &boss.token, Method::PUT, &format!("emotes/{emote}"), hide(true)).await.0, StatusCode::NO_CONTENT);
    assert!(directory(&mut tofu).await.0.emotes.is_empty());
    mochi.ok(Action::EmoteUnshare { emote }).await;
    mochi.no(share(Id::new(), "again", &wave.media), Code::Forbidden).await;
    let (_, kept) = ask(&server, &boss.token, Method::GET, "emotes", Value::Null).await;
    assert_eq!((&kept["emotes"][0]["name"], &kept["emotes"][0]["hidden"], &kept["emotes"][0]["by"]), (&json!("wave"), &json!(true), &json!(mochi.name)));
    // Someone took its name meanwhile.
    let second = Id::new();
    mochi.ok(share(second, "wave", &other.media)).await;
    assert_eq!(ask(&server, &boss.token, Method::PUT, &format!("emotes/{emote}"), hide(false)).await.0, StatusCode::CONFLICT);
    tofu.ok(Action::EmoteUnshare { emote: second }).await;
    assert_eq!(names(&directory(&mut tofu).await.0), ["wave"], "nobody takes out someone else's");
    mochi.ok(Action::EmoteUnshare { emote: second }).await;
    assert_eq!(ask(&server, &boss.token, Method::PUT, &format!("emotes/{emote}"), hide(false)).await.0, StatusCode::NO_CONTENT);

    assert_eq!(ask(&server, &boss.token, Method::PUT, "sharing/mochi", json!({ "share": false })).await.0, StatusCode::NO_CONTENT);
    mochi.no(share(Id::new(), "more", &other.media), Code::Forbidden).await;
    assert!(!directory(&mut mochi).await.2);
}

/// Someone who looks after the emotes hides and removes them, and does nothing else that admins do.
#[sqlx::test]
async fn emotes_are_looked_after(db: PgPool) {
    let server = server(db).await;
    let (boss, mut mochi, mut tofu) = three(&server).await;
    let mut all = Vec::new();
    for (number, name) in ["one", "two", "three"].into_iter().enumerate() {
        let media = upload(&server, &mochi.token, &png(64, 64, number as u8 + 1)).await.media;
        let emote = Id::new();
        mochi.ok(share(emote, name, &media)).await;
        all.push((emote, media));
    }
    let keeps = |cat: &Cat, on: bool| { let token = cat.token.clone(); let server = &server; async move { ask(server, &token, Method::PUT, "emotes/keepers/tofu", json!({ "keeps": on })).await.0 } };
    assert_eq!(keeps(&mochi, true).await, StatusCode::FORBIDDEN);
    assert_eq!(ask(&server, &tofu.token, Method::GET, "emotes", Value::Null).await.0, StatusCode::FORBIDDEN);
    assert_eq!(keeps(&boss, true).await, StatusCode::NO_CONTENT);
    assert!(matches!(tofu.live.get(Query::Directory { known: String::new() }).await, Ok(Answer::Directory { keeps: true, .. })));
    assert!(matches!(mochi.live.get(Query::Directory { known: String::new() }).await, Ok(Answer::Directory { keeps: false, .. })));
    let (status, seen) = ask(&server, &tofu.token, Method::GET, "emotes", Value::Null).await;
    assert_eq!((status, &seen["keepers"], &seen["admin"]), (StatusCode::OK, &json!(["tofu"]), &json!(false)));
    assert_eq!(keeps(&tofu, true).await, StatusCode::FORBIDDEN, "only admins say who");
    assert!(!ask(&server, &tofu.token, Method::PATCH, "settings", json!({ "sign_up": false })).await.0.is_success());
    let stop = |name: &str, share: bool| { let (path, token, server) = (format!("sharing/{name}"), tofu.token.clone(), &server); async move { ask(server, &token, Method::PUT, &path, json!({ "share": share })).await.0 } };
    assert_eq!((stop("mochi", false).await, stop("mochi", true).await), (StatusCode::NO_CONTENT, StatusCode::NO_CONTENT));
    assert_eq!((stop("boss", false).await, stop("tofu", false).await), (StatusCode::FORBIDDEN, StatusCode::FORBIDDEN));
    assert_eq!(ask(&server, &tofu.token, Method::GET, "people", Value::Null).await.0, StatusCode::FORBIDDEN);

    // One hidden, and then all: what was hidden can't be shared again, the others can.
    assert_eq!(ask(&server, &tofu.token, Method::PUT, &format!("emotes/{}", all[0].0), json!({ "hidden": true })).await.0, StatusCode::NO_CONTENT);
    assert_eq!(ask(&server, &mochi.token, Method::DELETE, "emotes/of/mochi", Value::Null).await.0, StatusCode::FORBIDDEN);
    assert_eq!(ask(&server, &tofu.token, Method::DELETE, "emotes/of/mochi", Value::Null).await.0, StatusCode::NO_CONTENT);
    assert_eq!(ask(&server, &tofu.token, Method::DELETE, "emotes/of/mochi", Value::Null).await.0, StatusCode::NOT_FOUND);
    assert!(directory(&mut mochi).await.0.emotes.is_empty());
    mochi.no(share(Id::new(), "again", &all[0].1), Code::Forbidden).await;
    mochi.ok(share(Id::new(), "again", &all[1].1)).await;

    assert_eq!(keeps(&boss, false).await, StatusCode::NO_CONTENT);
    assert_eq!(ask(&server, &tofu.token, Method::DELETE, "emotes/of/mochi", Value::Null).await.0, StatusCode::FORBIDDEN);
}

#[sqlx::test]
async fn badges(db: PgPool) {
    let server = server(db).await;
    let (boss, mut mochi, mut tofu) = three(&server).await;
    let mut all = Vec::new();
    for text in ["STAR", "MOD", "OG", "1ST", "CAT!", "MORE"] {
        let (status, made) = ask(&server, &boss.token, Method::POST, "badges", json!({ "text": text, "color": "#AA66FF" })).await;
        assert_eq!(status, StatusCode::OK);
        all.push(made["id"].as_str().unwrap().parse::<Id>().unwrap());
    }
    assert_eq!(ask(&server, &boss.token, Method::POST, "badges", json!({ "text": "TOO LONG", "color": "#aa66ff" })).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(ask(&server, &mochi.token, Method::POST, "badges", json!({ "text": "MINE", "color": "#aa66ff" })).await.0, StatusCode::FORBIDDEN);
    for (number, badge) in all.iter().enumerate() {
        let (status, _) = ask(&server, &boss.token, Method::PUT, &format!("badges/{badge}/mochi"), json!({ "has": true })).await;
        assert_eq!(status, if number < 5 { StatusCode::NO_CONTENT } else { StatusCode::PAYLOAD_TOO_LARGE });
    }
    let worn = |directory: &Directory| directory.worn.clone();
    assert_eq!(worn(&directory(&mut tofu).await.0), [(mochi.name.clone(), all[..5].to_vec())]);
    // In the order they like, and only those they like. Nobody wears what they weren't given.
    mochi.ok(Action::BadgesWear { badges: vec![all[2], all[0], all[5]] }).await;
    let (seen, given, _) = directory(&mut mochi).await;
    assert_eq!((worn(&seen), given.len()), (vec![(mochi.name.clone(), vec![all[2], all[0]])], 5));
    assert_eq!(seen.badges.len(), 6);
    tofu.ok(Action::BadgesWear { badges: vec![all[1]] }).await;
    assert_eq!(ask(&server, &boss.token, Method::PUT, &format!("badges/{}/mochi", all[2]), json!({ "has": false })).await.0, StatusCode::NO_CONTENT);
    assert_eq!(ask(&server, &boss.token, Method::DELETE, &format!("badges/{}", all[1]), Value::Null).await.0, StatusCode::NO_CONTENT);
    let (_, shown) = ask(&server, &boss.token, Method::GET, "badges", Value::Null).await;
    assert_eq!((shown["badges"].as_array().unwrap().len(), &shown["badges"].as_array().unwrap().iter().find(|badge| badge["text"] == "STAR").unwrap()["people"]), (5, &json!(["mochi"])));
    assert_eq!(worn(&directory(&mut tofu).await.0), [(mochi.name.clone(), vec![all[0]])]);
}

#[sqlx::test]
async fn bugs(db: PgPool) {
    let server = server(db).await;
    let (mut boss, mut mochi, _) = three(&server).await;
    boss.back(&server).await;
    boss.live.send(FromApp::Use { active: true, here: false, notices: true, channel: None }).await;
    boss.live.send(FromApp::Ping).await;
    while !matches!(boss.live.next().await, FromServer::Pong) {}
    let (space, channel) = mochi.live.space().await;
    let report = |space, project: &str, text: &str| Action::BugReport { report: Id::new(), space, project: project.into(), text: text.into(), app: "browser, 3.0.0\u{1b}[2J".into() };
    mochi.no(report(None, "kittens", "x"), Code::NotFound).await;
    mochi.no(report(None, "purrlor", "  "), Code::BadRequest).await;
    mochi.no(report(None, "purrlor", &"x".repeat(MAX_BUG + 1)), Code::TooLarge).await;
    mochi.no(report(Some(Id::new()), "purrlor", "x"), Code::NotFound).await;
    mochi.ok(report(Some(space), "Purrlor", "the emoji are gone\non my phone")).await;
    let notice = loop {
        if let FromServer::Notice(notice) = boss.live.next().await {
            break notice;
        }
    };
    assert_eq!((notice.title.as_str(), notice.body.as_str(), notice.url.as_str()), ("Bug report: purrlor", "mochi: the emoji are gone on my phone", "/admin/bugs"));
    assert!(mochi.texts(space, channel).await.is_empty(), "the channel has nothing of it");

    assert_eq!(ask(&server, &boss.token, Method::PATCH, "settings", json!({ "bug_projects": "Ultimit, purrlor -no" })).await.1["bug_projects"], "ultimit, purrlor");
    mochi.ok(report(None, "ultimit", "it is too hard")).await;
    let see = async |path: &str| ask(&server, &boss.token, Method::GET, path, Value::Null).await.1;
    let all = see("bugs").await;
    assert_eq!((all["bugs"].as_array().unwrap().len(), &all["projects"], &all["bugs"][1]["app"]), (2, &json!(["purrlor", "ultimit"]), &json!("browser, 3.0.0[2J")));
    let bug = all["bugs"][1]["id"].as_str().unwrap().to_owned();
    assert_eq!(ask(&server, &boss.token, Method::PUT, &format!("bugs/{bug}"), json!({ "open": false, "reason": "fixed" })).await.0, StatusCode::NO_CONTENT);
    assert_eq!(ask(&server, &boss.token, Method::PUT, &format!("bugs/{bug}"), json!({ "open": false })).await.0, StatusCode::NOT_FOUND, "it is already");
    assert_eq!((see("bugs?open=true").await["bugs"].as_array().unwrap().len(), see("bugs?project=purrlor").await["bugs"][0]["reason"].clone()), (1, json!("fixed")));
    assert_eq!(ask(&server, &boss.token, Method::PUT, &format!("bugs/{bug}"), json!({ "open": true })).await.0, StatusCode::NO_CONTENT);
    assert_eq!(see("bugs?open=true").await["bugs"].as_array().unwrap().len(), 2);
    assert_eq!(ask(&server, &mochi.token, Method::GET, "bugs", Value::Null).await.0, StatusCode::FORBIDDEN);
}
