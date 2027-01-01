//! Taking along everything that is one's own, and closing one's account.
#![allow(clippy::unwrap_used)]
mod common;

use std::collections::BTreeMap;

use common::{Live, PASSWORD, Server, png, server, upload};
use purrlor_protocol::*;
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;

async fn cat(server: &Server, name: &str) -> (Id, String, Live) {
    let token = server.sign_up(name).await;
    let (live, frames) = server.hello(&token, &[], 0).await;
    let FromServer::Snapshot { state: Snapshot::Account { account, .. }, .. } = &frames[0] else { panic!("{frames:?}") };
    (account.id, token, live)
}

async fn post(live: &mut Live, audience: Audience, text: &str, files: Vec<File>) -> Id {
    let post = Id::new();
    live.act(Action::PostCreate { post, audience, text: text.into(), files, repost: None, video: None, nsfw: false, warning: String::new() }).await.unwrap();
    post
}

/// What is in a ZIP file, by its list at the end, with the sums checked.
fn unzip(zip: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let small = |at: usize| usize::from(u16::from_le_bytes(zip[at..at + 2].try_into().unwrap()));
    let large = |at: usize| u32::from_le_bytes(zip[at..at + 4].try_into().unwrap()) as usize;
    let end = zip.len() - 22;
    assert_eq!(&zip[end..end + 4], b"PK\x05\x06");
    assert_eq!(large(end + 12) + large(end + 16), end, "the list ends where the end begins");
    let (mut at, mut found) = (large(end + 16), BTreeMap::new());
    for _ in 0..small(end + 10) {
        assert_eq!(&zip[at..at + 4], b"PK\x01\x02");
        let (sum, size, name, more, there) = (large(at + 16), large(at + 24), small(at + 28), small(at + 30), large(at + 42));
        let called = &zip[at + 46..at + 46 + name];
        assert_eq!(&zip[there..there + 4], b"PK\x03\x04");
        assert_eq!(&zip[there + 30..there + 30 + name], called);
        let start = there + 30 + name + small(there + 28);
        let bytes = zip[start..start + size].to_vec();
        assert_eq!(crc32fast::hash(&bytes) as usize, sum);
        found.insert(String::from_utf8(called.to_vec()).unwrap(), bytes);
        at += 46 + name + more;
    }
    assert_eq!(at, end);
    found
}

async fn download(server: &Server, path: &str) -> (StatusCode, Vec<u8>) {
    let answer = server.http.get(format!("http://{}{path}", server.address)).send().await.unwrap();
    (answer.status(), answer.bytes().await.unwrap().to_vec())
}

#[sqlx::test]
async fn a_download_has_everything_of_theirs_and_nothing_of_others(db: PgPool) {
    let server = server(db).await;
    let ((_, token, mut mochi), (luna_id, luna_token, mut luna)) = (cat(&server, "mochi").await, cat(&server, "luna").await);
    let (space, channel) = luna.space().await;
    mochi.act(Action::SpaceJoin { space, invite: None, server: None }).await.unwrap();
    luna.say(space, channel, "luna said this").await;
    mochi.say(space, channel, "mochi said that").await;
    let (gone, _) = mochi.say(space, channel, "taken back").await;
    mochi.act(Action::MessageDelete { space, channel, message: gone }).await.unwrap();
    let bytes = png(8, 8, 4);
    let picture = upload(&server, &token, &bytes).await;
    mochi.attach(space, channel, "look", vec![picture.clone()]).await.unwrap();
    let mine = post(&mut mochi, Audience::Followers, "for followers", vec![]).await;
    let theirs = post(&mut luna, Audience::Public, "luna posted", vec![]).await;
    for (live, text) in [(&mut mochi, "mochi comments"), (&mut luna, "luna comments")] {
        live.act(Action::CommentCreate { post: theirs, comment: Id::new(), text: text.into(), reply: None, files: vec![] }).await.unwrap();
    }
    mochi.act(Action::FollowPerson { account: luna_id, following: true }).await.unwrap();

    let path = server.ok("data", &token, json!({ "files": true })).await["path"].as_str().unwrap().to_owned();
    let (status, zip) = download(&server, &path).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(download(&server, &path).await.0, StatusCode::NOT_FOUND, "an address is good for once");
    let all = unzip(&zip);
    let read = |name: &str| serde_json::from_slice::<Value>(&all[name]).unwrap();
    let account = read("account.json");
    assert_eq!((account["name"].as_str(), &account["follows"], account["spaces"][0]["id"].as_str()), (Some("@mochi:purr.example"), &json!(["@luna:purr.example"]), Some(space.to_string().as_str())));
    assert_eq!(read("posts.json")["posts"][0]["id"], json!(mine));
    assert_eq!(read("comments.json")["comments"][0]["text"], "mochi comments");
    let said = all.keys().find(|name| name.starts_with("messages/")).unwrap();
    let said = read(said);
    let texts: Vec<&str> = said["messages"].as_array().unwrap().iter().map(|message| message["text"].as_str().unwrap()).collect();
    assert_eq!(texts, ["mochi said that", "look"]);
    assert_eq!(all[said["messages"][1]["files"][0]["file"].as_str().unwrap()], bytes);
    let everything = String::from_utf8_lossy(&zip).into_owned();
    assert!(["luna said", "luna posted", "luna comments", "taken back"].iter().all(|text| !everything.contains(text)));

    // Without the files, it still says which there are.
    let path = server.ok("data", &token, json!({})).await["path"].as_str().unwrap().to_owned();
    let all = unzip(&download(&server, &path).await.1);
    assert!(all.keys().all(|name| !name.starts_with("media/")) && all.contains_key("posts.json"));

    // Only who confirmed that it's them, and not again and again.
    server.ok("data", &token, json!({})).await;
    assert_eq!(server.post("data", &token, json!({})).await.0, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(server.post("data", "", json!({})).await.0, StatusCode::UNAUTHORIZED);
    sqlx::query("update sessions set confirmed_at = now() - interval '11 minutes'").execute(&server.db).await.unwrap();
    for path in ["data", "close"] {
        let (status, answer) = server.post(path, &luna_token, json!({})).await;
        assert_eq!((status, answer["code"].as_str()), (StatusCode::FORBIDDEN, Some("step_up")), "{path}");
    }
}

#[sqlx::test]
async fn closing_ones_own_account(db: PgPool) {
    let server = server(db).await;
    for posts in [true, false] {
        let (name, other) = if posts { ("mochi", "luna") } else { ("tofu", "nori") };
        let ((id, token, mut live), (_, _, mut luna)) = (cat(&server, name).await, cat(&server, other).await);
        let (space, channel) = luna.space().await;
        live.act(Action::SpaceJoin { space, invite: None, server: None }).await.unwrap();
        live.say(space, channel, "stays").await;
        let mine = post(&mut live, Audience::Public, "for all", vec![]).await;
        let there = post(&mut live, Audience::Space(space), "for the Space", vec![]).await;
        let (status, _) = server.post("close", &token, json!({ "posts": posts })).await;
        assert_eq!(status, StatusCode::NO_CONTENT);

        assert_eq!(server.login(name, PASSWORD).await.0, StatusCode::UNAUTHORIZED);
        assert!(!server.post("sign-up", "", json!({ "name": name, "password": PASSWORD, "app": "test" })).await.0.is_success(), "nobody else gets the name");
        let (_, _, messages) = luna.open(space, channel, 0).await;
        assert!(messages.iter().any(|message| message.text == "stays"));
        let left: Vec<sqlx::types::Uuid> = sqlx::query_scalar("select id from posts where account = $1 order by n").bind(id.0).fetch_all(&server.db).await.unwrap();
        assert_eq!(left, if posts { vec![] } else { vec![mine.0, there.0] });
        let still: i64 = sqlx::query_scalar("select count(*) from members where account = $1").bind(id.0).fetch_one(&server.db).await.unwrap();
        assert_eq!(still, 0);
    }
}

/// Or nobody could look after the server any more.
#[sqlx::test]
async fn the_last_admin_stays(db: PgPool) {
    let server = server(db).await;
    let ((_, token, _live), _) = (cat(&server, "boss").await, cat(&server, "luna").await);
    purrlor_server::make_admin(&server.db, "boss", true).await.unwrap();
    let (status, answer) = server.post("close", &token, json!({})).await;
    assert_eq!((status, answer["code"].as_str()), (StatusCode::CONFLICT, Some("conflict")));
    assert_eq!(server.login("boss", PASSWORD).await.0, StatusCode::OK);
    purrlor_server::make_admin(&server.db, "luna", true).await.unwrap();
    assert_eq!(server.post("close", &token, json!({})).await.0, StatusCode::NO_CONTENT);
}
