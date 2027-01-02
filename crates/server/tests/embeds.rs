//! Link embeds, against pages on this machine. No test reaches a real site: every name here is made up and
//! led to a little server of the test's own, which only a build for tests can do.
#![allow(clippy::unwrap_used)]
mod common;

use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{Router, extract::State, http::{HeaderMap, StatusCode, Uri, header}, response::IntoResponse};
use common::{Live, Server, png, server};
use purrlor_protocol::*;
use sqlx::PgPool;
use tokio::net::TcpListener;

/// What the pages were asked: the path and the request's headers.
type Seen = Arc<Mutex<Vec<(String, HeaderMap)>>>;

const PAGE: &str = "<html><head><meta property='og:title' content='A cat'><meta property='og:description' content='<script>alert(1)</script> &amp; more'>\
    <meta property='og:site_name' content='Cats'><meta name='theme-color' content='#AABBCC'><meta property='og:image' content='/cat.png'></head></html>";

async fn answer(State((seen, private)): State<(Seen, SocketAddr)>, uri: Uri, headers: HeaderMap) -> axum::response::Response {
    seen.lock().unwrap().push((uri.path().into(), headers));
    let html = |body: String| ([(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::SET_COOKIE, "track=me")], body).into_response();
    let to = |place: String| (StatusCode::FOUND, [(header::LOCATION, place)]).into_response();
    let kind = |kind: &'static str, body: Vec<u8>| ([(header::CONTENT_TYPE, kind)], body).into_response();
    match uri.path() {
        "/page" | "/other" => html(PAGE.replace("A cat", if uri.path() == "/page" { "A cat" } else { "Another" })),
        "/cat.png" => kind("image/png", png(400, 300, 3)),
        "/moved" => to("/page".into()),
        "/loop" => to("/loop".into()),
        // What a hostile site would try.
        "/to-loopback" => to(format!("http://{private}/secret")),
        "/to-name" => to(format!("http://localhost:{}/secret", private.port())),
        "/to-metadata" => to("http://169.254.169.254/latest/meta-data/".into()),
        "/to-file" => to("file:///etc/passwd".into()),
        "/picture-elsewhere" => html(format!("<head><title>Sneaky</title><meta property=og:image content='http://{private}/secret'></head>")),
        "/huge" => html(format!("<head><title>Huge</title></head><body>{}", "x".repeat(3 * 1024 * 1024))),
        "/svg" => kind("image/svg+xml", b"<svg xmlns='http://www.w3.org/2000/svg'/>".to_vec()),
        "/html-as-picture" => kind("image/png", b"<html><script>alert(1)</script>".to_vec()),
        "/big.png" => kind("image/png", vec![0; 9 * 1024 * 1024]),
        "/direct.png" => kind("image/png", png(50, 50, 4)),
        "/clip.mp4" => kind("video/mp4", vec![0; 3 * 1024 * 1024]),
        "/gif" => html("<head><title>A nap</title><meta property=og:image content='/cat.png'><meta property=og:video content='/slow.mp4'></head>".into()),
        "/slow" | "/slow.mp4" => {
            tokio::time::sleep(Duration::from_secs(60)).await;
            html(PAGE.into())
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

/// A little site, known to the server as `cats.test`, and another address on this machine that nothing may reach.
async fn site(server: &Server) -> Seen {
    let seen = Seen::default();
    let private = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let behind = private.local_addr().unwrap();
    for (listener, known) in [(TcpListener::bind("127.0.0.1:0").await.unwrap(), true), (private, false)] {
        if known {
            // The other name is one whose pages are about the video in them.
            ["cats.test", "giphy.com"].iter().for_each(|name| server.app.add_test_site(name, listener.local_addr().unwrap()));
        }
        let app = Router::new().fallback(answer).with_state((seen.clone(), behind));
        tokio::spawn(async move { axum::serve(listener, app).await });
    }
    seen
}

struct Den {
    server: Server,
    space: Id,
    channel: Id,
    token: String,
    mochi: Live,
    seen: Seen,
}

async fn den(db: PgPool) -> Den {
    let server = server(db).await;
    let token = server.sign_up("mochi").await;
    let (mut mochi, _) = server.hello(&token, &[], 0).await;
    let (space, channel) = mochi.space().await;
    mochi.open(space, channel, 0).await;
    let seen = site(&server).await;
    Den { server, space, channel, token, mochi, seen }
}

fn asked(seen: &Seen) -> Vec<String> {
    seen.lock().unwrap().iter().map(|(path, _)| path.clone()).collect()
}

#[sqlx::test]
async fn a_page_is_read_and_its_picture_kept_here(db: PgPool) {
    let mut den = den(db).await;
    let (message, _) = den.mochi.say(den.space, den.channel, "look http://cats.test/moved and <http://cats.test/other>").await;
    let embeds = den.mochi.embeds(message).await;
    let [embed] = &embeds[..] else { panic!("{embeds:?}") };
    assert_eq!((embed.url.as_str(), embed.kind, embed.title.as_str(), embed.site.as_str(), embed.color.as_str()), ("http://cats.test/moved", EmbedKind::Card, "A cat", "Cats", "#aabbcc"));
    // Text is text: whatever it looks like, a screen shows these letters.
    assert_eq!(embed.description, "<script>alert(1)</script> & more");
    let image = embed.image.as_ref().unwrap();
    assert!(image.media.starts_with("purr.example/") && image.width == 400 && !image.blur.is_empty());
    let query = den.mochi.address(&image.media).await.unwrap();
    assert!(den.server.fetch(&image.media, &query).await.status().is_success());
    // Nothing of ours went along: no cookie back, no login, and a name that says nothing.
    for (path, headers) in den.seen.lock().unwrap().iter() {
        assert!(!headers.contains_key("cookie") && !headers.contains_key("authorization") && !headers.contains_key("referer"), "{path}: {headers:?}");
        assert_eq!(headers["user-agent"], "Mozilla/5.0 (compatible; LinkPreview/1.0)");
    }
    assert!(!asked(&den.seen).contains(&"/other".to_owned()), "a quiet link is left alone");
    let (_, _, messages) = den.mochi.open(den.space, den.channel, 0).await;
    assert_eq!(messages.last().unwrap().embeds, embeds);
}

#[sqlx::test]
async fn nothing_inside_is_reached(db: PgPool) {
    let mut den = den(db).await;
    for path in ["to-loopback", "to-name", "to-metadata", "to-file", "loop", "svg", "html-as-picture"] {
        den.mochi.say(den.space, den.channel, &format!("http://cats.test/{path}")).await;
        // One at a time, or those past the waiting line get no reading at all and prove nothing.
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    for direct in ["http://127.0.0.1/secret", "http://[::1]/secret", "http://localhost/secret", "http://2130706433/", "http://cats.test:22/page"] {
        den.mochi.say(den.space, den.channel, direct).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // A page may name a picture anywhere; it is fetched by the same rules.
    let (message, _) = den.mochi.say(den.space, den.channel, "http://cats.test/picture-elsewhere").await;
    let embeds = den.mochi.embeds(message).await;
    assert!(embeds[0].image.is_none() && embeds[0].title == "Sneaky", "{embeds:?}");
    tokio::time::sleep(Duration::from_millis(500)).await;
    let all = asked(&den.seen);
    assert!(!all.iter().any(|path| path == "/secret"), "{all:?}");
    assert_eq!(all.iter().filter(|path| *path == "/loop").count(), 6, "five redirects and no more");
    assert_eq!(den.server.stored().await, 0);
    let made: i64 = sqlx::query_scalar("select count(*) from messages where embeds is not null").fetch_one(&den.server.db).await.unwrap();
    assert_eq!(made, 1);
}

#[sqlx::test]
async fn sizes_are_held_to(db: PgPool) {
    let mut den = den(db).await;
    let (message, _) = den.mochi.say(den.space, den.channel, "http://cats.test/huge http://cats.test/big.png http://cats.test/direct.png http://cats.test/page").await;
    let embeds = den.mochi.embeds(message).await;
    let kinds: Vec<_> = embeds.iter().map(|embed| (embed.kind, embed.title.as_str())).collect();
    assert_eq!(kinds, [(EmbedKind::Card, "Huge"), (EmbedKind::Card, "big.png"), (EmbedKind::Image, "")], "three at most");
    assert!(!asked(&den.seen).contains(&"/page".to_owned()));
    assert_eq!(embeds[2].image.as_ref().unwrap().width, 50);
}

#[sqlx::test]
async fn a_slow_site_holds_nothing_up(db: PgPool) {
    let mut den = den(db).await;
    let start = Instant::now();
    den.mochi.say(den.space, den.channel, "http://cats.test/slow").await;
    let (message, _) = den.mochi.say(den.space, den.channel, "http://cats.test/page").await;
    assert_eq!(den.mochi.embeds(message).await.len(), 1);
    assert!(start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());
}

#[sqlx::test]
async fn edits_removals_and_deletes(db: PgPool) {
    let mut den = den(db).await;
    let (space, channel) = (den.space, den.channel);
    let (message, _) = den.mochi.say(space, channel, "http://cats.test/page").await;
    let file = den.mochi.embeds(message).await[0].image.clone().unwrap();
    let stored = den.server.media.path().join(&file.hash()[..2]).join(file.hash());
    assert!(stored.exists());

    den.mochi.act(Action::MessageEdit { space, channel, message, text: "now http://cats.test/other".into(), secret: None }).await.unwrap();
    let embeds = den.mochi.embeds(message).await;
    assert_eq!(embeds[0].title, "Another");

    // Only the sender takes one away, and it stays away when the message is edited.
    let other = den.server.sign_up("tofu").await;
    let (mut tofu, _) = den.server.hello(&other, &[], 0).await;
    tofu.act(Action::SpaceJoin { space, invite: None, server: None }).await.unwrap();
    let unembed = || Action::MessageUnembed { space, channel, message, url: "http://cats.test/other".into() };
    assert_eq!(tofu.act(unembed()).await, Err(Code::Forbidden));
    den.mochi.act(unembed()).await.unwrap();
    assert!(!stored.exists(), "nothing else showed the picture");
    let before = asked(&den.seen).len();
    den.mochi.act(Action::MessageEdit { space, channel, message, text: "still http://cats.test/other".into(), secret: None }).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(asked(&den.seen).len(), before);

    let (message, _) = den.mochi.say(space, channel, "http://cats.test/page").await;
    den.mochi.embeds(message).await;
    den.mochi.act(Action::MessageDelete { space, channel, message }).await.unwrap();
    assert!(!stored.exists());
    // Its events, embeds and all, are gone, also for someone catching up.
    let held: i64 = sqlx::query_scalar("select count(*) from events where message = $1").bind(message.0).fetch_one(&den.server.db).await.unwrap();
    assert_eq!(held, 0);
    let (_, _, messages) = den.mochi.open(space, channel, 0).await;
    assert!(messages.iter().all(|message| message.embeds.is_empty()), "{messages:?}");
}

#[sqlx::test]
async fn hidden_channels_keep_their_embeds_to_themselves(db: PgPool) {
    let mut den = den(db).await;
    let secret = Id::new();
    let everyone = Rule { role: den.space, allow: Permissions::default(), deny: [Permission::ChannelSee].into() };
    den.mochi.act(Action::ChannelCreate { space: den.space, channel: secret, name: "secret".into(), kind: Kind::Text, parent: None, rules: vec![everyone] }).await.unwrap();
    let other = den.server.sign_up("tofu").await;
    let (mut tofu, _) = den.server.hello(&other, &[], 0).await;
    tofu.act(Action::SpaceJoin { space: den.space, invite: None, server: None }).await.unwrap();
    while let Ok(FromServer::Batch { .. }) = tokio::time::timeout(Duration::from_millis(200), tofu.next()).await {}

    den.mochi.open(den.space, secret, 0).await;
    let (message, _) = den.mochi.say(den.space, secret, "http://cats.test/page").await;
    let image = den.mochi.embeds(message).await[0].image.clone().unwrap();
    // They hear that the log went on, and nothing of what happened in it.
    while let Ok(frame) = tokio::time::timeout(Duration::from_millis(300), tofu.next()).await {
        assert!(matches!(&frame, FromServer::Batch { events, counts, .. } if events.is_empty() && counts.is_empty()), "{frame:?}");
    }
    assert_eq!(tofu.address(&image.media).await, None);
    let (_again, frames) = den.server.hello(&den.token, &[], 1).await;
    assert!(!format!("{frames:?}").contains("cats.test"));
}

#[sqlx::test]
async fn links_in_posts_have_embeds_too(db: PgPool) {
    let Den { server, mut mochi, seen, .. } = den(db).await;
    let post = Id::new();
    mochi.act(Action::PostCreate { post, audience: Audience::Public, text: "see http://cats.test/page and http://cats.test/other".into(), files: vec![], repost: None, video: None, nsfw: false, warning: String::new() }).await.unwrap();
    let mut read = async || {
        let Ok(Answer::Post { post, files, .. }) = mochi.get(Query::Post { post }).await else { panic!() };
        (post.embeds, files)
    };
    let mut found = read().await;
    for _ in 0..100 {
        if found.0.len() == 2 { break }
        tokio::time::sleep(Duration::from_millis(50)).await;
        found = read().await;
    }
    let (embeds, files) = found;
    assert_eq!(embeds.iter().map(|embed| embed.title.as_str()).collect::<Vec<_>>(), ["A cat", "Another"]);
    let picture = embeds[0].image.clone().unwrap();
    let query = &files.addresses.iter().find(|address| address.media == picture.media).unwrap().query;
    assert_eq!(server.fetch(&picture.media, query).await.status(), StatusCode::OK);
    // The author takes one away, and it doesn't come back with an edit. A link that goes takes its embed along.
    let first = "http://cats.test/page";
    mochi.act(Action::PostUnembed { post, url: first.into() }).await.unwrap();
    let asked_before = asked(&seen).len();
    mochi.act(Action::PostEdit { post, text: format!("only {first}"), video: None }).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let Ok(Answer::Post { post: now, .. }) = mochi.get(Query::Post { post }).await else { panic!() };
    assert!(now.embeds.is_empty(), "{:?}", now.embeds);
    assert_eq!(asked(&seen).len(), asked_before);
    assert_eq!(server.stored().await, 0, "and nothing keeps their pictures");
}

/// For a message in a DM, which the server can't read. Only whoever wants that has it look.
#[sqlx::test]
async fn links_for_a_dm_are_looked_up_and_not_kept(db: PgPool) {
    let mut den = den(db).await;
    let look = |links: &[&str]| Query::LinksLook { links: links.iter().map(|link| (*link).into()).collect(), space: None, post: false };
    assert_eq!(den.mochi.get(look(&["http://cats.test/page"])).await.unwrap_err(), Code::Forbidden);
    assert!(asked(&den.seen).is_empty());
    // For what is being written in a Space nobody has to allow it, but only in one they are in, and no DM is one.
    let luna = den.server.sign_up("luna").await;
    let (mut luna, _) = den.server.hello(&luna, &[], 0).await;
    let (space, _) = den.mochi.space().await;
    let ahead = |space| Query::LinksLook { links: vec!["http://cats.test/page".into()], space: Some(space), post: false };
    let Ok(Answer::LinksLook { embeds }) = den.mochi.get(ahead(space)).await else { panic!() };
    // The same for a post, which everyone may write.
    let in_post = Query::LinksLook { links: vec!["http://cats.test/page".into()], space: None, post: true };
    assert!(matches!(den.mochi.get(in_post).await, Ok(Answer::LinksLook { embeds: there }) if there == embeds));
    assert_eq!(embeds.iter().map(|embed| embed.title.as_str()).collect::<Vec<_>>(), ["A cat"]);
    assert_eq!(luna.get(ahead(space)).await.unwrap_err(), Code::Forbidden);
    sqlx::query("update spaces set dm = 'pair' where id = $1").bind(space.0).execute(&den.server.db).await.expect("as if it were one");
    assert_eq!(den.mochi.get(ahead(space)).await.unwrap_err(), Code::Forbidden);
    den.mochi.act(Action::PreviewsSet(Previews { show: LinksAs::Cards, dms: true })).await.unwrap();
    let Ok(Answer::LinksLook { embeds }) = den.mochi.get(look(&["http://cats.test/page", "http://cats.test/direct.png", "http://cats.test/to-loopback", "http://cats.test/other"])).await else { panic!() };
    let [page, picture] = &embeds[..] else { panic!("{embeds:?}") };
    assert_eq!((page.title.as_str(), page.kind, picture.kind), ("A cat", EmbedKind::Card, EmbedKind::Image));
    for embed in [page, picture] {
        let image = embed.image.as_ref().unwrap();
        assert!(is_carried(&image.media) && image.width <= 480, "{}", image.media);
    }
    assert!(!asked(&den.seen).iter().any(|path| path == "/secret" || path == "/other"), "nothing private, and three links at most");
    let kept: i64 = sqlx::query_scalar("select count(*) from media").fetch_one(&den.server.db).await.unwrap();
    assert_eq!(kept, 0);
    // A message can't carry what plays or the writer's picture, so nobody waits for them.
    let Ok(Answer::LinksLook { embeds }) = den.mochi.get(look(&["http://giphy.com/gif", "http://cats.test/clip.mp4"])).await else { panic!() };
    let [gif, clip] = &embeds[..] else { panic!("{embeds:?}") };
    assert_eq!((gif.title.as_str(), gif.kind, gif.image.is_some(), clip.title.as_str(), clip.kind), ("A nap", EmbedKind::Card, true, "clip.mp4", EmbedKind::Card));
    assert!(!asked(&den.seen).iter().any(|path| path == "/slow.mp4"));
    // The choice is there on their other devices, and said once.
    let (_, state) = den.server.hello(&den.token, &[], 0).await;
    assert!(format!("{state:?}").contains("Previews { show: Cards, dms: true }"), "{state:?}");
}

/// If an admin wants that, no site hears of anyone here: not for messages, posts, DMs or what is being written.
#[sqlx::test]
async fn a_server_that_looks_at_no_links(db: PgPool) {
    let mut den = den(db).await;
    den.mochi.act(Action::PreviewsSet(Previews { show: LinksAs::All, dms: true })).await.unwrap();
    sqlx::query("update accounts set admin = true").execute(&den.server.db).await.unwrap();
    let set = async |on: bool| {
        let sent = den.server.http.patch(format!("http://{}/api/v1/admin/settings", den.server.address)).bearer_auth(&den.token).json(&serde_json::json!({ "previews": on })).send().await.unwrap();
        assert!(sent.status().is_success());
    };
    set(false).await;
    den.mochi.say(den.space, den.channel, "http://cats.test/page").await;
    for space in [None, Some(den.space)] {
        let Ok(Answer::LinksLook { embeds }) = den.mochi.get(Query::LinksLook { links: vec!["http://cats.test/page".into()], space, post: false }).await else { panic!() };
        assert!(embeds.is_empty());
    }
    den.mochi.act(Action::PostCreate { post: Id::new(), audience: Audience::Public, text: "http://cats.test/page".into(), files: vec![], warning: String::new(), repost: None, video: None, nsfw: false }).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(asked(&den.seen).is_empty());
    set(true).await;
    let (message, _) = den.mochi.say(den.space, den.channel, "http://cats.test/page").await;
    assert_eq!(den.mochi.embeds(message).await.len(), 1);
}

/// Sites that answer slowly cost only whoever links to them.
#[sqlx::test]
async fn one_persons_slow_links_hold_up_nobody_else(db: PgPool) {
    let den = den(db).await;
    let other = den.server.sign_up("luna").await;
    let (mut luna, _) = den.server.hello(&other, &[], 0).await;
    let wants = Action::PreviewsSet(Previews { show: LinksAs::All, dms: true });
    let mut devices = Vec::new();
    for _ in 0..4 {
        devices.push(den.server.hello(&den.token, &[], 0).await.0);
    }
    devices[0].act(wants.clone()).await.unwrap();
    luna.act(wants).await.unwrap();
    let slow = Query::LinksLook { links: (0..3).map(|n| format!("http://cats.test/slow?{n}")).collect(), space: None, post: false };
    let all = futures_util::future::join_all(devices.iter_mut().map(|device| device.get(slow.clone())));
    let hers = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let from = Instant::now();
        let Ok(Answer::LinksLook { embeds }) = luna.get(Query::LinksLook { links: vec!["http://cats.test/page".into()], space: None, post: false }).await else { panic!() };
        assert!(embeds.len() == 1 && from.elapsed() < Duration::from_secs(3), "{} after {:?}", embeds.len(), from.elapsed());
    };
    let (answers, ()) = tokio::join!(all, hers);
    assert!(answers.iter().all(|answer| matches!(answer, Ok(Answer::LinksLook { embeds }) if embeds.is_empty())), "{answers:?}");
}
