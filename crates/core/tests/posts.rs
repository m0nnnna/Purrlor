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
        mochi.act(Action::PostCreate { post, audience, text: at.to_string(), files: vec![], repost: None }).unwrap();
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
        let Ok(Answer::Feed { posts: page, more, .. }) = mochi.get(Query::Feed { feed: Feed::Home, before, files: false }).await else { panic!() };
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
