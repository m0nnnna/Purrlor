//! Posts through real apps on a network that keeps breaking.
#![allow(clippy::unwrap_used)]
mod common;

use std::{sync::atomic::Ordering::Relaxed, time::Duration};

use common::{Line, serve, sign_up};
use purrlor_core::{Client, Options, Store, protocol::*};
use sqlx::PgPool;
use tokio::time::{Instant, sleep};

fn start(address: &str, token: &str) -> Client {
    let mut options = Options::new(format!("ws://{address}/api/v1/live"), token, "test");
    options.wait = (Duration::from_millis(2), Duration::from_millis(20));
    Client::start(Store::in_memory().unwrap(), options)
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(20), "waited for {what}");
        sleep(Duration::from_millis(5)).await;
    }
}

/// Every post and comment made while the network breaks is there once, with its like, and whoever watches
/// hears of it.
#[sqlx::test]
async fn a_bad_network_posts_everything_once(db: PgPool) {
    const POSTS: usize = 60;
    let server = serve(&db).await;
    let (mochi, luna) = (sign_up(&server, "mochi").await, sign_up(&server, "luna").await);
    let lines = [Line::new(&server.address).await, Line::new(&server.address).await];
    let (mochi, luna) = (start(&lines[0].address, &mochi), start(&lines[1].address, &luna));
    until("the accounts", || [&mochi, &luna].iter().all(|cat| cat.account().unwrap().is_some())).await;
    luna.act(Action::FollowPerson { account: mochi.account().unwrap().unwrap().id, following: true }).unwrap();
    luna.watch(Some(Feed::Home), 0);
    let space = Id::new();
    mochi.act(Action::SpaceCreate { space, name: "Cats".into() }).unwrap();
    for at in 0..POSTS {
        let (post, comment) = (Id::new(), Id::new());
        let audience = if at % 3 == 0 { Audience::Space(space) } else { Audience::Public };
        mochi.act(Action::PostCreate { post, audience, text: at.to_string(), files: vec![], repost: None, video: None, nsfw: false, warning: String::new() }).unwrap();
        mochi.act(Action::CommentCreate { post, comment, text: "first".into(), reply: None, files: vec![] }).unwrap();
        mochi.act(Action::CommentCreate { post, comment: Id::new(), text: "second".into(), reply: Some(comment), files: vec![] }).unwrap();
        mochi.act(Action::PostLike { post, liked: true }).unwrap();
        sleep(Duration::from_millis(30)).await;
    }
    let cuts = lines.iter().map(|line| line.cuts.load(Relaxed)).sum::<usize>();
    assert!(cuts > 50, "only {cuts} cuts");
    lines.iter().for_each(|line| line.breaks.store(false, Relaxed));
    until("everything to be sent", || mochi.unsent().unwrap() == 0).await;
    assert!(mochi.store(|store| store.outbox()).unwrap().is_empty());

    let (mut posts, mut before) = (Vec::new(), None);
    loop {
        let Ok(Answer::Feed { posts: page, more, .. }) = mochi.get(Query::Feed { feed: Feed::Home, before, files: false, videos: false, mine: false }).await else { panic!() };
        before = page.last().map(|post| post.n);
        posts.extend(page);
        if !more { break }
    }
    let mut texts: Vec<usize> = posts.iter().map(|post| post.text.parse().unwrap()).collect();
    texts.sort_unstable();
    assert_eq!(texts, (0..POSTS).collect::<Vec<_>>());
    assert!(posts.iter().all(|post| (post.likes, post.comments, post.liked) == (1, 2, true)));
    let Ok(Answer::Post { comments, .. }) = mochi.get(Query::Post { post: posts[0].id }).await else { panic!() };
    assert_eq!(comments.iter().map(|comment| comment.text.as_str()).collect::<Vec<_>>(), ["first", "second"]);
    // Luna isn't in the Space.
    until("the news", || luna.new_posts() == (POSTS - POSTS.div_ceil(3)) as i64).await;
    println!("{cuts} cuts");
}

/// Sends a small file whole, as an app's page does, and gives what the server says it is.
async fn upload(server: &common::Server, token: &str, bytes: Vec<u8>) -> File {
    let url = format!("http://{}/api/v1/media?upload={}&size={}", server.address, Id::new(), bytes.len());
    let answer = reqwest::Client::new().post(url).bearer_auth(token).body(bytes).send().await.unwrap();
    assert!(answer.status().is_success(), "{}", answer.status());
    serde_json::from_value(answer.json().await.unwrap()).unwrap()
}

/// Videos, views of them and stories made while the network breaks are there once each.
#[sqlx::test]
async fn a_bad_network_publishes_videos_and_stories_once(db: PgPool) {
    const EACH: usize = 20;
    let server = serve(&db).await;
    let token = sign_up(&server, "mochi").await;
    let video = upload(&server, &token, b"\x1a\x45\xdf\xa3\x9fB\x82\x84webm and no more".to_vec()).await;
    // A picture of one grey dot.
    let thumbnail = upload(&server, &token, b"\x89\x50\x4e\x47\x0d\x0a\x1a\x0a\x00\x00\x00\x0d\x49\x48\x44\x52\x00\x00\x00\x01\x00\x00\x00\x01\x08\x02\x00\x00\x00\x90\x77\x53\xde\x00\x00\x00\x0c\x49\x44\x41\x54\x78\x9c\x63\xa8\xaf\xaf\x07\x00\x02\xfe\x01\x7e\xba\x25\x70\x25\x00\x00\x00\x00\x49\x45\x4e\x44\xae\x42\x60\x82".to_vec()).await;
    let line = Line::new(&server.address).await;
    let mochi = start(&line.address, &token);
    until("the account", || mochi.account().unwrap().is_some()).await;
    for at in 0..EACH {
        let post = Id::new();
        let part = Video { title: at.to_string(), duration: 1, thumbnail: thumbnail.clone(), views: 0 };
        mochi.act(Action::PostCreate { post, audience: Audience::Public, text: String::new(), files: vec![video.clone()], repost: None, video: Some(Box::new(part)), nsfw: false, warning: String::new() }).unwrap();
        mochi.act(Action::PostView { post }).unwrap();
        mochi.act(Action::PostView { post }).unwrap();
        let story = Id::new();
        mochi.act(Action::StoryCreate { story, text: at.to_string(), file: None }).unwrap();
        mochi.act(Action::StorySeen { story }).unwrap();
        sleep(Duration::from_millis(30)).await;
    }
    let cuts = line.cuts.load(Relaxed);
    assert!(cuts > 10, "only {cuts} cuts");
    line.breaks.store(false, Relaxed);
    until("everything to be sent", || mochi.unsent().unwrap() == 0).await;
    let Ok(Answer::Feed { posts, .. }) = mochi.get(Query::Feed { feed: Feed::Watch, before: None, files: false, videos: false, mine: false }).await else { panic!() };
    let videos: Vec<(String, i64)> = posts.into_iter().map(|post| post.video.map(|video| (video.title, video.views)).unwrap()).collect();
    assert_eq!(videos, (0..EACH).rev().map(|at| (at.to_string(), 1)).collect::<Vec<_>>());
    let Ok(Answer::Stories { people, .. }) = mochi.get(Query::Stories { home: true }).await else { panic!() };
    assert_eq!(people.len(), 1);
    assert_eq!(people[0].stories.iter().map(|story| (story.text.clone(), story.seen)).collect::<Vec<_>>(), (0..EACH).map(|at| (at.to_string(), true)).collect::<Vec<_>>());
}
