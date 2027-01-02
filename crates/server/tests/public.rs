//! What someone who isn't signed in may see, mostly by trying to see more, and what an admin does from the
//! command line.
#![allow(clippy::unwrap_used)]
mod common;

use std::time::Duration;

use common::{Live, PASSWORD, Server, png, server, server_with, upload};
use purrlor_protocol::*;
use purrlor_server::{RUNNING, admin};
use reqwest::{Method, StatusCode, header};
use serde_json::{Value, json};
use sqlx::{PgPool, postgres::PgPoolOptions};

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

impl Cat {
    async fn ok(&mut self, action: Action) {
        let what = format!("{action:?}");
        self.live.act(action).await.unwrap_or_else(|code| panic!("{what}: {code:?}"));
    }

    async fn post(&mut self, audience: Audience, text: &str, files: Vec<File>) -> Id {
        let post = Id::new();
        self.ok(Action::PostCreate { post, audience, text: text.into(), files, repost: None, video: None, nsfw: false, warning: String::new() }).await;
        post
    }

    async fn repost(&mut self, text: &str, of: Id) -> Id {
        let post = Id::new();
        self.ok(Action::PostCreate { post, audience: Audience::Public, text: text.into(), files: vec![], repost: Some(of), video: None, nsfw: false, warning: String::new() }).await;
        post
    }

    async fn profile(&mut self, bio: &str, avatar: Option<String>) {
        self.ok(Action::ProfileChange { display: Some("Mochi <3".into()), bio: Some(bio.into()), color: Some("#aa00bb".into()), avatar, banner: None, page: None, style: None, plain: false }).await;
    }
}

/// Asks as someone with no account, and gives the status and the body as it came.
async fn visit(server: &Server, path: &str) -> (StatusCode, String) {
    let answer = server.http.get(format!("http://{}{path}", server.address)).send().await.unwrap();
    (answer.status(), answer.text().await.unwrap())
}

async fn feed(server: &Server, query: &str) -> PublicPosts {
    let (status, body) = visit(server, &format!("/api/v1/public/feed{query}")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    serde_json::from_str(&body).unwrap()
}

fn texts(posts: &PublicPosts) -> Vec<&str> {
    posts.posts.iter().map(|post| post.text.as_str()).collect()
}

async fn switch(server: &Server, token: &str, on: bool) {
    let (status, _) = server.call(Method::PUT, "public-page", token, json!({ "on": on })).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
}

/// The status of a file asked for by the query an answer gave for it, or by one made up.
async fn file(server: &Server, media: &str, query: &str) -> StatusCode {
    server.fetch(media, query).await.status()
}

fn query_of(files: &Addresses, media: &str) -> Option<String> {
    files.addresses.iter().find(|address| address.media == media).map(|address| address.query.clone())
}

#[sqlx::test]
async fn only_public_posts_are_there(db: PgPool) {
    let server = server(db).await;
    let (mut mochi, mut luna) = (cat(&server, "mochi").await, cat(&server, "luna").await);
    let (space, _) = mochi.live.space().await;
    luna.ok(Action::SpaceJoin { space, invite: None, server: None }).await;
    let public = mochi.post(Audience::Public, "for all, @luna", vec![]).await;
    let hidden = [
        mochi.post(Audience::SignedIn, "for who is signed in", vec![]).await,
        mochi.post(Audience::Followers, "for followers", vec![]).await,
        mochi.post(Audience::OnlyMe, "for me", vec![]).await,
        // Even of a Space anyone may join.
        mochi.post(Audience::Space(space), "for the Space", vec![]).await,
    ];
    luna.ok(Action::PostLike { post: public, liked: true }).await;
    luna.ok(Action::CommentCreate { post: public, comment: Id::new(), text: "a secret comment".into(), reply: None, files: vec![] }).await;
    mochi.ok(Action::StoryCreate { story: Id::new(), text: "a story".into(), file: None }).await;

    let shown = feed(&server, "").await;
    assert_eq!(texts(&shown), ["for all, @luna"]);
    let post = &shown.posts[0];
    assert_eq!((post.likes, post.comments, post.liked, post.mentions.len()), (1, 1, false, 0));
    let (status, body) = visit(&server, &format!("/api/v1/public/posts/{public}")).await;
    assert!(status == StatusCode::OK && !body.contains("secret comment") && !body.contains(&luna.id.to_string()), "{body}");

    let nothing = visit(&server, &format!("/api/v1/public/posts/{}", Id::new())).await;
    assert_eq!(nothing.0, StatusCode::NOT_FOUND);
    for post in hidden {
        assert_eq!(visit(&server, &format!("/api/v1/public/posts/{post}")).await, nothing);
    }
    assert_eq!(visit(&server, "/api/v1/public/posts/nonsense").await, nothing);
    // The rest of the server stays behind signing in.
    for path in ["/api/v1/auth/me", "/api/v1/auth/public-page"] {
        assert_eq!(visit(&server, path).await.0, StatusCode::UNAUTHORIZED);
    }
}

#[sqlx::test]
async fn a_repost_shows_only_what_is_public_itself(db: PgPool) {
    let server = server(db).await;
    let (mut mochi, mut luna) = (cat(&server, "mochi").await, cat(&server, "luna").await);
    let original = mochi.post(Audience::Public, "the original", vec![]).await;
    let quote = luna.repost("look", original).await;
    let shown = feed(&server, "").await;
    assert_eq!(shown.posts[0].original.as_ref().unwrap().text, "the original");

    for audience in [Audience::SignedIn, Audience::Followers] {
        mochi.ok(Action::PostAudience { post: original, audience }).await;
        let (_, body) = visit(&server, &format!("/api/v1/public/posts/{quote}")).await;
        assert!(!body.contains("the original") && !body.contains(&mochi.id.to_string()) && !body.contains(&original.to_string()), "{body}");
        let post = serde_json::from_str::<PublicPosts>(&body).unwrap().posts.remove(0);
        assert!(post.repost && post.original.is_none());
    }
}

#[sqlx::test]
async fn a_page_is_there_only_when_its_owner_switched_it_on(db: PgPool) {
    let server = server(db).await;
    let mut mochi = cat(&server, "mochi").await;
    mochi.profile("cats and naps", None).await;
    mochi.post(Audience::Public, "for all", vec![]).await;
    mochi.post(Audience::Followers, "for followers", vec![]).await;
    mochi.post(Audience::SignedIn, "for who is signed in", vec![]).await;

    let nobody = visit(&server, "/api/v1/public/profiles/nobody").await;
    assert_eq!(nobody.0, StatusCode::NOT_FOUND);
    assert_eq!(visit(&server, "/api/v1/public/profiles/mochi").await, nobody, "off by default");
    assert_eq!(visit(&server, "/api/v1/public/feed?author=mochi").await, visit(&server, "/api/v1/public/feed?author=nobody").await);
    let (status, answer) = server.call(Method::GET, "public-page", &mochi.token, Value::Null).await;
    assert_eq!((status, &answer["on"]), (StatusCode::OK, &json!(false)));

    switch(&server, &mochi.token, true).await;
    let (status, body) = visit(&server, "/api/v1/public/profiles/mochi").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let shown: PublicProfile = serde_json::from_str(&body).unwrap();
    assert_eq!((shown.profile.bio.as_str(), shown.profile.following), ("cats and naps", false));
    for name in ["@mochi", "@Mochi:purr.example"] {
        assert_eq!(visit(&server, &format!("/api/v1/public/profiles/{name}")).await.0, StatusCode::OK);
    }
    assert_eq!(texts(&feed(&server, "?author=mochi").await), ["for all"]);

    switch(&server, &mochi.token, false).await;
    assert_eq!(visit(&server, "/api/v1/public/profiles/mochi").await, nobody);
}

#[sqlx::test]
async fn someone_of_another_server_has_no_page_here(db: PgPool) {
    let server = server(db).await;
    // As a copy of theirs would be kept, with everything said for it that could be said.
    sqlx::query("insert into accounts (id, name, password, server, vouched, public_page) values (gen_random_uuid(), 'luna:other.example', '', 'other.example', true, true)")
        .execute(&server.db).await.unwrap();
    assert_eq!(visit(&server, "/api/v1/public/profiles/luna:other.example").await.0, StatusCode::NOT_FOUND);
    // And their posts only while that server is one we share everyone's posts with.
    sqlx::query("insert into posts (id, n, account, at, audience, text, home) select gen_random_uuid(), 1000000, id, 1, 'public', 'from afar', 'other.example' from accounts where server = 'other.example'")
        .execute(&server.db).await.unwrap();
    assert!(feed(&server, "").await.posts.is_empty());
}

#[sqlx::test]
async fn files_open_only_by_what_shows_them_publicly(db: PgPool) {
    let server = server(db).await;
    let mut mochi = cat(&server, "mochi").await;
    let open = upload(&server, &mochi.token, &png(8, 8, 1)).await;
    let kept = upload(&server, &mochi.token, &png(8, 8, 2)).await;
    let face = upload(&server, &mochi.token, &png(8, 8, 3)).await;
    let paper = upload(&server, &mochi.token, b"some words, not a picture").await;
    mochi.profile("hello", Some(face.media.clone())).await;
    let public = mochi.post(Audience::Public, "a picture", vec![open.clone()]).await;
    // However a post came to name it: a file that a browser would only save.
    sqlx::query("insert into post_media (post, hash, embed) values ($1, $2, false)").bind(public.0).bind(paper.hash()).execute(&server.db).await.unwrap();
    let followers = mochi.post(Audience::Followers, "another", vec![kept.clone()]).await;

    // Comments are counted and no more, and so are their pictures.
    let said = upload(&server, &mochi.token, &png(8, 8, 5)).await;
    mochi.ok(Action::CommentCreate { post: public, comment: Id::new(), text: "see".into(), reply: None, files: vec![said.clone()] }).await;
    assert_eq!(file(&server, &said.media, &format!("post={public}")).await, StatusCode::NOT_FOUND);

    let shown = feed(&server, "").await;
    let query = query_of(&shown.files, &open.media).unwrap();
    assert_eq!(query, format!("post={public}"));
    let answer = server.fetch(&open.media, &query).await;
    assert_eq!(answer.status(), StatusCode::OK);
    assert_eq!(answer.headers()[header::CACHE_CONTROL], "public, max-age=600");
    assert!(answer.headers()[header::CONTENT_SECURITY_POLICY].to_str().unwrap().contains("sandbox"));
    assert_eq!(answer.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert_eq!(file(&server, &open.media, &format!("{query}&size=thumb")).await, StatusCode::OK);
    // Their picture, beside their post.
    assert_eq!(file(&server, &face.media, &query).await, StatusCode::OK);
    // What a browser would only save.
    assert_eq!(file(&server, &paper.media, &query).await, StatusCode::NOT_FOUND);

    // A hash by itself, or with a post or page that doesn't show it to everyone.
    let tries = [String::new(), query.clone(), format!("post={followers}"), format!("post={}", Id::new()), "of=mochi".into(), "of=nobody".into()];
    for query in tries {
        let status = file(&server, &kept.media, &query).await;
        assert!(status == StatusCode::NOT_FOUND || status == StatusCode::BAD_REQUEST, "{query}: {status}");
    }
    assert_eq!(file(&server, &face.media, "of=mochi").await, StatusCode::NOT_FOUND, "their page is off");
    switch(&server, &mochi.token, true).await;
    assert_eq!(file(&server, &face.media, "of=mochi").await, StatusCode::OK);
    assert_eq!(file(&server, &open.media, "of=mochi").await, StatusCode::NOT_FOUND, "the page doesn't show it");

    mochi.ok(Action::PostAudience { post: public, audience: Audience::Followers }).await;
    assert_eq!(file(&server, &open.media, &query).await, StatusCode::NOT_FOUND, "no longer public");
}

#[sqlx::test]
async fn visitors_see_a_page_as_it_looks_but_not_what_is_for_members(db: PgPool) {
    let server = server(db).await;
    let (mut mochi, mut luna, mut tofu) = (cat(&server, "mochi").await, cat(&server, "luna").await, cat(&server, "tofu").await);
    let (wall, art, spicy) = (upload(&server, &mochi.token, &png(8, 8, 1)).await, upload(&server, &mochi.token, &png(8, 8, 2)).await, upload(&server, &mochi.token, &png(8, 8, 3)).await);
    let friend = |account| Person { account, name: String::new(), display: String::new(), avatar: None, color: None };
    let page = Page(vec![
        PageBlock::Gallery { title: "Art".into(), side: Side::Right, albums: vec![Album { pieces: vec![Piece { file: art.clone(), ..Piece::default() }, Piece { file: spicy.clone(), mature: true, ..Piece::default() }], ..Album::default() }] },
        PageBlock::Friends { title: String::new(), side: Side::Right, people: vec![friend(luna.id), friend(tofu.id)] },
        PageBlock::Guestbook { title: String::new(), side: Side::Right, followed: false, wait: 0, words: vec!["dog".into()] },
    ]);
    let style = PageStyle { background: Background::Picture { file: wall.clone(), fit: Fit::Fill }, ..PageStyle::default() };
    mochi.ok(Action::ProfileChange { display: None, bio: None, color: None, avatar: None, banner: None, page: Some(page), style: Some(Box::new(style)), plain: false }).await;
    luna.ok(Action::FollowPerson { account: mochi.id, following: true }).await;
    tofu.ok(Action::FollowPerson { account: mochi.id, following: true }).await;
    switch(&server, &mochi.token, true).await;
    switch(&server, &luna.token, true).await;
    let (_, body) = visit(&server, "/api/v1/public/profiles/mochi").await;
    let shown: PublicProfile = serde_json::from_str(&body).unwrap();
    let hashes: Vec<&str> = shown.profile.page.files().map(File::hash).collect();
    assert_eq!(hashes, [art.hash()], "nothing mature");
    assert_eq!(shown.mature, 1, "but that there is");
    assert!(!body.contains(spicy.hash()) && !body.contains("dog"), "{body}");
    // Luna's own page is on, tofu's isn't.
    assert!(matches!(&shown.profile.page.0[1], PageBlock::Friends { people, .. } if people.len() == 1 && people[0].account == luna.id), "{body}");
    assert_eq!(shown.profile.style.unwrap().picture().unwrap().hash(), wall.hash());
    for (file_, status) in [(&wall, StatusCode::OK), (&art, StatusCode::OK), (&spicy, StatusCode::NOT_FOUND)] {
        assert_eq!(file(&server, &file_.media, "of=mochi").await, status);
    }
}

#[sqlx::test]
async fn hidden_by_an_admin_and_deactivated_show_nothing(db: PgPool) {
    let server = server(db.clone()).await;
    let mut mochi = cat(&server, "mochi").await;
    let face = upload(&server, &mochi.token, &png(8, 8, 4)).await;
    mochi.profile("hello", Some(face.media.clone())).await;
    let post = mochi.post(Audience::Public, "for all", vec![]).await;
    switch(&server, &mochi.token, true).await;
    let nobody = visit(&server, "/api/v1/public/profiles/nobody").await;
    let none = visit(&server, &format!("/api/v1/public/posts/{}", Id::new())).await;

    admin::page(&server.config, &db, "@mochi", "hide", "spam").await.unwrap();
    assert_eq!(visit(&server, "/api/v1/public/profiles/mochi").await, nobody);
    assert_eq!(visit(&server, &format!("/api/v1/public/posts/{post}")).await, none);
    assert!(feed(&server, "").await.posts.is_empty());
    assert_eq!(file(&server, &face.media, "of=mochi").await, StatusCode::NOT_FOUND);
    assert_eq!(file(&server, &face.media, &format!("post={post}")).await, StatusCode::NOT_FOUND);
    assert_eq!(admin::pages(&db).await.unwrap(), [("mochi".into(), true, true, false)]);

    admin::page(&server.config, &db, "mochi", "unhide", "").await.unwrap();
    assert_eq!(feed(&server, "").await.posts.len(), 1);
    assert_eq!(visit(&server, "/api/v1/public/profiles/mochi").await.0, StatusCode::OK);

    // Only the page: what they post for everyone stays.
    admin::page(&server.config, &db, "mochi", "off", "").await.unwrap();
    assert_eq!(visit(&server, "/api/v1/public/profiles/mochi").await, nobody);
    assert_eq!(visit(&server, "/api/v1/public/feed?author=mochi").await, nobody);
    assert_eq!(file(&server, &face.media, "of=mochi").await, StatusCode::NOT_FOUND);
    assert_eq!((feed(&server, "").await.posts.len(), file(&server, &face.media, &format!("post={post}")).await), (1, StatusCode::OK));
    assert_eq!(server.call(Method::GET, "public-page", &mochi.token, json!(null)).await.1, json!({ "on": true, "shut": true }));
    switch(&server, &mochi.token, true).await;
    assert_eq!(visit(&server, "/api/v1/public/profiles/mochi").await, nobody, "their own switch doesn't undo it");
    admin::page(&server.config, &db, "mochi", "on", "").await.unwrap();
    assert_eq!(visit(&server, "/api/v1/public/profiles/mochi").await.0, StatusCode::OK);

    sqlx::query("update accounts set gone = 1 where name = 'mochi'").execute(&db).await.unwrap();
    assert_eq!(visit(&server, "/api/v1/public/profiles/mochi").await, nobody);
    assert!(feed(&server, "").await.posts.is_empty());
}

#[sqlx::test]
async fn names_look_as_they_do_to_everyone_else(db: PgPool) {
    let server = server(db.clone()).await;
    let (mut mochi, mut luna) = (cat(&server, "mochi").await, cat(&server, "luna").await);
    mochi.profile("", None).await;
    let give = async |who: &str, text: &str, place: Option<i32>| {
        sqlx::query("with made as (insert into badges (id, text, color, at) values (gen_random_uuid(), $2, '#aa66ff', 0) returning id) insert into badge_given (badge, account, place) select made.id, a.id, $3 from made, accounts a where a.name = $1")
            .bind(who).bind(text).bind(place).execute(&db).await.unwrap();
    };
    give("mochi", "STAR", Some(2)).await;
    give("mochi", "1ST", Some(1)).await;
    give("mochi", "OFF", None).await;
    give("luna", "MOON", Some(1)).await;
    let worn = |all: &[(String, Vec<Badge>)]| all.iter().map(|(name, badges)| format!("{name} {}", badges.iter().map(|badge| badge.text.as_str()).collect::<Vec<_>>().join(" "))).collect::<Vec<_>>();
    assert!(feed(&server, "").await.worn.is_empty(), "nobody is here yet");

    let original = mochi.post(Audience::Public, "for all", vec![]).await;
    let shown = feed(&server, "").await;
    assert_eq!(worn(&shown.worn), ["@mochi:purr.example 1ST STAR"], "in their order, without the one that isn't worn or anyone who isn't there");
    assert_eq!(shown.posts[0].by.color.as_deref(), Some("#aa00bb"));
    let quote = luna.repost("look", original).await;
    let (_, body) = visit(&server, &format!("/api/v1/public/posts/{quote}")).await;
    let shown: PublicPosts = serde_json::from_str(&body).unwrap();
    assert_eq!(worn(&shown.worn), ["@luna:purr.example MOON", "@mochi:purr.example 1ST STAR"]);
    assert_eq!((shown.posts[0].by.color.as_deref(), shown.posts[0].original.as_ref().unwrap().by.color.as_deref()), (None, Some("#aa00bb")));
    // Nothing of whoever wrote something that isn't for everyone.
    mochi.ok(Action::PostAudience { post: original, audience: Audience::Followers }).await;
    let (_, body) = visit(&server, &format!("/api/v1/public/posts/{quote}")).await;
    assert!(body.contains("MOON") && !body.contains("STAR") && !body.contains("#aa00bb"), "{body}");

    switch(&server, &mochi.token, true).await;
    let (_, body) = visit(&server, "/api/v1/public/profiles/mochi").await;
    let shown: PublicProfile = serde_json::from_str(&body).unwrap();
    assert_eq!((worn(&shown.worn), shown.profile.color.as_str()), (vec!["@mochi:purr.example 1ST STAR".to_owned()], "#aa00bb"));
}

#[sqlx::test]
async fn the_post_on_top_of_a_page_is_there_if_anyone_may_see_it(db: PgPool) {
    let server = server(db.clone()).await;
    let (mut mochi, mut luna) = (cat(&server, "mochi").await, cat(&server, "luna").await);
    let picture = upload(&server, &mochi.token, &png(8, 8, 5)).await;
    let theirs = luna.post(Audience::Public, "the original", vec![]).await;
    let (space, _) = mochi.live.space().await;
    let (public, quote) = (mochi.post(Audience::Public, "on top", vec![picture.clone()]).await, mochi.repost("look", theirs).await);
    let others = [mochi.post(Audience::Followers, "for followers", vec![]).await, mochi.post(Audience::OnlyMe, "for me", vec![]).await, mochi.post(Audience::Space(space), "for the Space", vec![]).await];
    let page = async || visit(&server, "/api/v1/public/profiles/mochi").await;
    let pinned = async || serde_json::from_str::<PublicProfile>(&page().await.1).unwrap();
    let nobody = visit(&server, "/api/v1/public/profiles/nobody").await;

    // While their page is off, nothing says that there is one on top: not the post either.
    mochi.ok(Action::PostPin { post: public, pinned: true }).await;
    assert_eq!(page().await, nobody);
    for path in ["/api/v1/public/feed".to_owned(), format!("/api/v1/public/posts/{public}")] {
        let (_, body) = visit(&server, &path).await;
        assert!(body.contains("on top") && !body.contains("pinned"), "{body}");
    }

    switch(&server, &mochi.token, true).await;
    let shown = pinned().await;
    let post = shown.profile.pinned.unwrap();
    assert!(post.id == public && post.pinned);
    let query = query_of(&shown.files, &picture.media).unwrap();
    assert_eq!((file(&server, &picture.media, &query).await, file(&server, &picture.media, "of=mochi").await), (StatusCode::OK, StatusCode::NOT_FOUND));

    // One that isn't for everyone is as if there were none, to the letter.
    mochi.ok(Action::PostPin { post: public, pinned: false }).await;
    let none = page().await;
    assert!(none.0 == StatusCode::OK && !none.1.contains("pinned"), "{none:?}");
    for post in others {
        mochi.ok(Action::PostPin { post, pinned: true }).await;
        assert_eq!(page().await, none);
    }

    // Marked, it says so, and the app covers it, as in the feed.
    mochi.ok(Action::PostPin { post: public, pinned: true }).await;
    mochi.ok(Action::NsfwMark { about: Reported::Post { post: public }, nsfw: true }).await;
    assert!(pinned().await.profile.pinned.unwrap().nsfw);
    // Hidden by a moderator, made for fewer people, or deleted.
    let hide = async |hidden: bool| { sqlx::query("update posts set hidden = $2 where id = $1").bind(public.0).bind(hidden).execute(&db).await.unwrap(); };
    hide(true).await;
    assert_eq!(page().await, none);
    hide(false).await;
    assert!(pinned().await.profile.pinned.is_some());
    mochi.ok(Action::PostAudience { post: public, audience: Audience::Followers }).await;
    assert_eq!(page().await, none);
    assert_eq!(file(&server, &picture.media, &query).await, StatusCode::NOT_FOUND);
    mochi.ok(Action::PostAudience { post: public, audience: Audience::Public }).await;
    mochi.ok(Action::PostDelete { post: public }).await;
    assert_eq!(page().await, none);

    // What it quotes is there only if that is for everyone too.
    mochi.ok(Action::PostPin { post: quote, pinned: true }).await;
    assert_eq!(pinned().await.profile.pinned.unwrap().original.unwrap().text, "the original");
    luna.ok(Action::PostAudience { post: theirs, audience: Audience::OnlyMe }).await;
    let (_, body) = page().await;
    assert!(body.contains("look") && !body.contains("the original") && !body.contains(&theirs.to_string()) && !body.contains(&luna.id.to_string()), "{body}");

    // And nothing of someone whose page an admin has hidden.
    admin::page(&server.config, &db, "mochi", "hide", "").await.unwrap();
    assert_eq!(page().await, nobody);
    admin::page(&server.config, &db, "mochi", "unhide", "").await.unwrap();
    switch(&server, &mochi.token, false).await;
    assert_eq!(page().await, nobody);
}

#[sqlx::test]
async fn links_say_only_what_anyone_may_see(db: PgPool) {
    let web = tempfile::tempdir().unwrap();
    let index = "<!doctype html>\n<html>\n<head>\n<meta name=\"description\" content=\"A server.\">\n<title>Purrlor</title>\n</head>\n<body></body>\n</html>\n";
    std::fs::write(web.path().join("index.html"), index).unwrap();
    let server = server_with(db, |config| config.web = Some(web.path().into())).await;
    let mut mochi = cat(&server, "mochi").await;
    mochi.profile("<b>bio</b>", None).await;
    let public = mochi.post(Audience::Public, "\"><script>alert(1)</script>", vec![]).await;
    let followers = mochi.post(Audience::Followers, "not for you", vec![]).await;

    let answer = server.http.get(format!("http://{}/p/{public}", server.address)).send().await.unwrap();
    let policy = answer.headers()[header::CONTENT_SECURITY_POLICY].clone();
    let plain = server.http.get(format!("http://{}/home", server.address)).send().await.unwrap();
    assert_eq!(plain.headers()[header::CONTENT_SECURITY_POLICY], policy, "the policy is the app's own");
    let page = answer.text().await.unwrap();
    assert!(!page.contains("<script>alert") && page.contains("&lt;script&gt;alert") && page.contains("og:title"), "{page}");
    assert!(page.contains("Mochi &lt;3 (@mochi:purr.example) on Purrlor"), "{page}");

    // Of a post with a warning, the warning alone.
    let warned = Id::new();
    mochi.ok(Action::PostCreate { post: warned, audience: Audience::Public, text: "eight legs".into(), files: vec![], repost: None, video: None, nsfw: false, warning: "<spiders>".into() }).await;
    let (_, page) = visit(&server, &format!("/p/{warned}")).await;
    assert!(page.contains("Content warning: &lt;spiders&gt;") && !page.contains("eight legs"), "{page}");

    let none = visit(&server, &format!("/p/{}", Id::new())).await;
    assert!(none.0 == StatusCode::OK && none.1.contains("Sign in to see this page"), "{none:?}");
    assert_eq!(visit(&server, &format!("/p/{followers}")).await, none);
    assert_eq!(visit(&server, "/u/mochi").await, visit(&server, "/u/nobody").await);
    assert_eq!(visit(&server, "/u/mochi").await, none);
    switch(&server, &mochi.token, true).await;
    let (_, page) = visit(&server, "/u/mochi").await;
    assert!(page.contains("&lt;b&gt;bio&lt;/b&gt;") && page.contains("content=\"#aa00bb\"") && !page.contains("<b>"), "{page}");

    // One picture on a page: its own title and picture. One that is mature, or isn't there, says no more than the page.
    let (art, spicy) = (upload(&server, &mochi.token, &png(8, 8, 2)).await, upload(&server, &mochi.token, &png(8, 8, 3)).await);
    let piece = |file: &File, title: &str, mature| Piece { file: file.clone(), title: title.into(), mature, ..Piece::default() };
    let blocks = Page(vec![PageBlock::Gallery { title: String::new(), side: Side::Left, albums: vec![Album { pieces: vec![piece(&art, "Nap <3", false), piece(&spicy, "Secret", true)], ..Album::default() }] }]);
    mochi.ok(Action::ProfileChange { display: None, bio: None, color: None, avatar: None, banner: None, page: Some(blocks), style: None, plain: false }).await;
    let of = async |file: &File| visit(&server, &format!("/u/mochi/art/{}", &file.hash()[..16])).await.1;
    let card = of(&art).await;
    assert!(card.contains("og:title\" content=\"Nap &lt;3 · Mochi &lt;3 (@mochi:purr.example)\"") && card.contains(&format!("/media/{}?of=mochi", art.media)), "{card}");
    for other in [of(&spicy).await, visit(&server, "/u/mochi/art/0123456789abcdef").await.1, visit(&server, "/u/mochi/art/").await.1] {
        assert!(!other.contains("Secret") && !other.contains(spicy.hash()), "{other}");
    }
    // The album, by any picture in it that visitors see.
    let album = async |file: &File| visit(&server, &format!("/u/mochi/art-album/{}", &file.hash()[..16])).await.1;
    let card = album(&art).await;
    assert!(card.contains("og:title\" content=\"Pictures · Mochi &lt;3 (@mochi:purr.example)\"") && card.contains(&format!("/media/{}?of=mochi", art.media)), "{card}");
    assert!(!album(&spicy).await.contains("Pictures ·"));
}

#[sqlx::test]
async fn visitors_are_slowed_down(db: PgPool) {
    let server = server_with(db, |config| (config.limits.public_pages, config.limits.public_files) = ((0.001, 3.0), (0.001, 2.0))).await;
    for _ in 0..3 {
        assert_eq!(visit(&server, "/api/v1/public/feed").await.0, StatusCode::OK);
    }
    for path in ["/api/v1/public/feed", "/api/v1/public/profiles/mochi", &format!("/api/v1/public/posts/{}", Id::new())] {
        assert_eq!(visit(&server, path).await.0, StatusCode::TOO_MANY_REQUESTS, "{path}");
    }
    let media = format!("purr.example/{}", "0".repeat(64));
    for status in [StatusCode::NOT_FOUND, StatusCode::NOT_FOUND, StatusCode::TOO_MANY_REQUESTS] {
        assert_eq!(file(&server, &media, "of=mochi").await, status);
    }
}

/// A server that says it is one, as the program does, so that the commands leave their work to it.
async fn running(db: &PgPool) -> Server {
    let options = db.connect_options().as_ref().clone().application_name(RUNNING);
    server(PgPoolOptions::new().max_connections(10).connect_with(options).await.unwrap()).await
}

async fn hung_up(live: &mut Live) {
    tokio::time::timeout(Duration::from_secs(5), async { while live.maybe().await.is_some() {} }).await.expect("disconnected");
}

async fn me(server: &Server, token: &str) -> StatusCode {
    server.call(Method::GET, "me", token, Value::Null).await.0
}

#[sqlx::test]
async fn a_new_password_from_the_command_line_ends_every_session(db: PgPool) {
    let server = running(&db).await;
    let mut mochi = cat(&server, "mochi").await;
    let mut luna = cat(&server, "luna").await;
    let password = admin::password(&server.config, &db, "@Mochi", "forgot it").await.unwrap();
    hung_up(&mut mochi.live).await;
    assert_eq!(me(&server, &mochi.token).await, StatusCode::UNAUTHORIZED);
    assert_eq!(server.login("mochi", PASSWORD).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(server.login("mochi", &password).await.0, StatusCode::OK);
    assert_eq!(me(&server, &luna.token).await, StatusCode::OK);
    luna.live.send(FromApp::Ping).await;
    let left: Vec<String> = sqlx::query_scalar("select secret from orders where secret <> ''").fetch_all(&db).await.unwrap();
    assert!(left.is_empty());
    assert!(admin::password(&server.config, &db, "nobody", "").await.is_err());
    let audit = admin::audit(&db, 10).await.unwrap();
    assert_eq!((audit[0].1.as_str(), audit[0].2.as_str(), audit[0].3.as_str(), audit[0].4.as_str()), ("command line", "password reset", "mochi", "forgot it"));
}

/// Without a server running the command does it itself.
#[sqlx::test]
async fn deactivating_closes_an_account_for_good(db: PgPool) {
    for up in [true, false] {
        let name = if up { "mochi" } else { "tofu" };
        let server = if up { running(&db).await } else { server(db.clone()).await };
        let (mut gone, mut luna) = (cat(&server, name).await, cat(&server, if up { "luna" } else { "nori" }).await);
        let (space, _) = luna.live.space().await;
        gone.ok(Action::SpaceJoin { space, invite: None, server: None }).await;
        let (own, _) = gone.live.space().await;
        gone.profile("bye", None).await;
        gone.post(Audience::Public, "for all", vec![]).await;
        switch(&server, &gone.token, true).await;

        let left = admin::deactivate(&server.config, &db, name, "asked to").await.unwrap();
        assert!(left.starts_with("1 Spaces"), "{left}");
        if up {
            hung_up(&mut gone.live).await;
        }
        assert_eq!(me(&server, &gone.token).await, StatusCode::UNAUTHORIZED);
        assert_eq!(server.login(name, PASSWORD).await.0, StatusCode::UNAUTHORIZED);
        assert!(!server.post("sign-up", "", json!({ "name": name, "password": PASSWORD, "app": "test" })).await.0.is_success());
        let still: Vec<sqlx::types::Uuid> = sqlx::query_scalar("select space from members where account = $1").bind(gone.id.0).fetch_all(&db).await.unwrap();
        assert_eq!(still, [own.0]);
        let display: String = sqlx::query_scalar("select display from profiles where account = $1").bind(gone.id.0).fetch_one(&db).await.unwrap();
        assert_eq!(display, "");
        assert!(feed(&server, "").await.posts.is_empty());
        assert_eq!(visit(&server, &format!("/api/v1/public/profiles/{name}")).await.0, StatusCode::NOT_FOUND);
        assert!(admin::password(&server.config, &db, name, "").await.is_err());
        match luna.live.get(Query::Feed { feed: Feed::Everyone, before: None, files: false, videos: false, mine: false }).await.unwrap() {
            Answer::Feed { posts, .. } => assert!(posts.is_empty()),
            other => panic!("{other:?}"),
        }
    }
}

#[sqlx::test]
async fn second_steps_admins_and_accounts_from_the_command_line(db: PgPool) {
    let server = running(&db).await;
    let name = admin::create(&server.config, &db, "Boss", "a long password".into(), true).await.unwrap();
    assert_eq!(name, "boss");
    assert!(admin::create(&server.config, &db, "boss", "a long password".into(), true).await.is_err());
    assert!(admin::create(&server.config, &db, "other", "short".into(), false).await.is_err());
    assert_eq!(server.login("boss", "a long password").await.0, StatusCode::OK);

    let mut mochi = cat(&server, "mochi").await;
    sqlx::query("insert into authenticators (account, secret, last_step) values ($1, $2, 0)").bind(mochi.id.0).bind(vec![1_u8; 20]).execute(&db).await.unwrap();
    admin::second(&server.config, &db, "mochi", "lost the phone").await.unwrap();
    hung_up(&mut mochi.live).await;
    assert_eq!(me(&server, &mochi.token).await, StatusCode::UNAUTHORIZED);
    let (status, answer) = server.login("mochi", PASSWORD).await;
    assert!(status == StatusCode::OK && answer["second"].is_null(), "{answer}");

    admin::mark_admin(&server.config, &db, "mochi", true).await.unwrap();
    let token = answer["session"].as_str().unwrap().to_owned();
    let (mut live, _) = server.hello(&token, &[], 0).await;
    admin::mark_admin(&server.config, &db, "mochi", false).await.unwrap();
    hung_up(&mut live).await;
    assert_eq!(me(&server, &token).await, StatusCode::OK);

    // The server notices a moment after the app that the connection is gone.
    let mut said = admin::status(&db).await.unwrap();
    for _ in 0..50 {
        if said.contains("connected  0") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        said = admin::status(&db).await.unwrap();
    }
    assert!(said.contains("people     2") && said.contains("admins     1") && said.contains("connected  0"), "{said}");
    assert_eq!(admin::people(&db).await.unwrap().len(), 2);
}
