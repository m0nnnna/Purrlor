//! Webhooks: who may make them, and what comes in through one.
#![allow(clippy::unwrap_used)]
mod common;

use common::{Server, peers::*, png, server, upload};
use purrlor_protocol::*;
use reqwest::StatusCode;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;

async fn say(server: &Server, path: &str, body: Value) -> StatusCode {
    reqwest::Client::new().post(format!("http://{}{path}", server.address)).json(&body).send().await.unwrap().status()
}

fn create(space: Id, channel: Id, webhook: Id, secret: &str, icon: Option<String>) -> Action {
    Action::WebhookCreate { space, channel, webhook, name: "Builds".into(), icon, token: Sha256::digest(secret).to_vec().into() }
}

async fn listed(cat: &mut Cat, space: Id, channel: Id) -> Result<Vec<Webhook>, Code> {
    cat.live.get(Query::Webhooks { space, channel }).await.map(|answer| match answer {
        Answer::Webhooks { webhooks } => webhooks,
        other => panic!("{other:?}"),
    })
}

async fn newest(cat: &mut Cat, space: Id, channel: Id) -> Message {
    let Ok(Answer::Messages { mut messages, .. }) = cat.live.get(Query::Pins { space, channel }).await else { panic!() };
    messages.remove(0)
}

#[sqlx::test]
async fn a_program_writes_into_a_channel(db: PgPool) {
    let server = server(db).await;
    let (mut mochi, mut tofu) = (Cat::new(&server, "mochi").await, Cat::new(&server, "tofu").await);
    let (space, channel) = mochi.live.space().await;
    tofu.ok(Action::SpaceJoin { space, invite: None, server: None }).await;
    let icon = upload(&server, &mochi.token, &png(20, 20, 1)).await;
    let hook = Id::new();
    tofu.no(create(space, channel, hook, "secret", None), Code::Forbidden).await;
    assert_eq!(listed(&mut tofu, space, channel).await, Err(Code::Forbidden));
    mochi.ok(create(space, channel, hook, "secret", Some(icon.media.clone()))).await;
    mochi.ok(create(space, channel, hook, "secret", Some(icon.media.clone()))).await;
    mochi.no(create(space, channel, hook, "another", None), Code::Conflict).await;
    let all = listed(&mut mochi, space, channel).await.unwrap();
    assert_eq!((all.len(), all[0].name.as_str(), all[0].icon.as_ref(), all[0].by.as_str()), (1, "Builds", Some(&icon.media), "@mochi:purr.example"));

    let path = format!("/api/v1/webhooks/{hook}/secret");
    assert_eq!(say(&server, &path, json!({ "content": "Build 42 passed" })).await, StatusCode::NO_CONTENT);
    let said: (Id, Message) = {
        let id: sqlx::types::Uuid = sqlx::query_scalar("select id from messages where text = 'Build 42 passed'").fetch_one(&server.db).await.unwrap();
        let Ok(Answer::Messages { mut messages, .. }) = tofu.live.get(Query::Message { space, channel, message: Id(id) }).await else { panic!() };
        (Id(id), messages.remove(0))
    };
    let by = said.1.hook.clone().unwrap();
    assert_eq!((by.id, by.name.as_str(), by.icon.as_ref()), (hook, "Builds", Some(&icon.media)));
    assert_eq!(said.1.by, "~webhook:purr.example", "nobody's name");
    assert!(tofu.live.address(&icon.media).await.is_some(), "whoever sees the message sees its picture");
    // Nobody can pass it off as theirs, and who keeps order can delete it.
    tofu.no(Action::MessageEdit { space, channel, message: said.0, text: "Build 42 failed".into(), secret: None }, Code::Forbidden).await;
    tofu.no(Action::MessageDelete { space, channel, message: said.0 }, Code::Forbidden).await;

    // Slack's way, and a name for one message. Nobody is mentioned by it.
    assert_eq!(say(&server, &path, json!({ "text": "@everyone look", "username": "  GitHub " })).await, StatusCode::NO_CONTENT);
    let id: sqlx::types::Uuid = sqlx::query_scalar("select id from messages where text = '@everyone look' and mentioned is null").fetch_one(&server.db).await.unwrap();
    mochi.ok(Action::MessagePin { space, channel, message: Id(id), pinned: true }).await;
    assert_eq!(newest(&mut mochi, space, channel).await.hook.unwrap().name, "GitHub");

    // Nothing else gets in, and it isn't said why.
    for (path, body, answer) in [
        (format!("/api/v1/webhooks/{hook}/wrong"), json!({ "content": "x" }), StatusCode::NOT_FOUND),
        (format!("/api/v1/webhooks/{}/secret", Id::new()), json!({ "content": "x" }), StatusCode::NOT_FOUND),
        (path.clone(), json!({ "content": "  " }), StatusCode::BAD_REQUEST),
        (path.clone(), json!({ "username": "x" }), StatusCode::BAD_REQUEST),
        (path.clone(), json!({ "content": "x".repeat(MAX_TEXT + 1) }), StatusCode::PAYLOAD_TOO_LARGE),
    ] {
        assert_eq!(say(&server, &path, body).await, answer, "{path}");
    }
    mochi.ok(Action::WebhookChange { space, channel, webhook: hook, name: Some("Ships".into()), icon: Some(String::new()) }).await;
    assert_eq!(listed(&mut mochi, space, channel).await.unwrap()[0].icon, None);
    mochi.ok(Action::MessageDelete { space, channel, message: said.0 }).await;
    mochi.ok(Action::WebhookDelete { space, channel, webhook: hook }).await;
    assert_eq!(say(&server, &path, json!({ "content": "x" })).await, StatusCode::NOT_FOUND);
}

#[sqlx::test]
async fn one_that_never_stops_is_stopped(db: PgPool) {
    let server = server(db).await;
    let mut mochi = Cat::new(&server, "mochi").await;
    let (space, channel) = mochi.live.space().await;
    let hook = Id::new();
    mochi.ok(create(space, channel, hook, "secret", None)).await;
    let path = format!("/api/v1/webhooks/{hook}/secret");
    let mut all = Vec::new();
    for number in 0..12 {
        all.push(say(&server, &path, json!({ "content": format!("{number}") })).await);
    }
    assert_eq!(all[..10], [StatusCode::NO_CONTENT; 10]);
    assert_eq!(all[11], StatusCode::TOO_MANY_REQUESTS);
    for number in 1..=MAX_WEBHOOKS {
        let more = create(space, channel, Id::new(), "secret", None);
        if number < MAX_WEBHOOKS { mochi.ok(more).await; } else { mochi.no(more, Code::TooLarge).await }
    }
}
