//! Posts, feeds, comments, follows and profiles.
#![allow(clippy::unwrap_used)]
mod common;

use std::{collections::{BTreeMap, BTreeSet}, sync::{Arc, Mutex}, time::{Duration, Instant}};

use common::{Live, Server, png, server, server_with, upload};
use purrlor_protocol::*;
use reqwest::{Method, StatusCode};
use serde_json::json;
use sqlx::PgPool;

struct Cat {
    id: Id,
    name: String,
    token: String,
    live: Live,
}

impl Cat {
    async fn new(server: &Server, name: &str) -> Self {
        let token = server.sign_up(name).await;
        let (live, frames) = server.hello(&token, &[], 0).await;
        let FromServer::Snapshot { state: Snapshot::Account { account, .. }, .. } = &frames[0] else { panic!("{frames:?}") };
        Self { id: account.id, name: account.name.clone(), token, live }
    }

    async fn ok(&mut self, action: Action) {
        let what = format!("{action:?}");
        self.live.act(action).await.unwrap_or_else(|code| panic!("{what}: {code:?}"));
    }

    async fn no(&mut self, action: Action) -> Code {
        let what = format!("{action:?}");
        self.live.act(action).await.err().unwrap_or_else(|| panic!("{what} worked"))
    }

    async fn post(&mut self, audience: Audience, text: &str) -> Id {
        let post = Id::new();
        self.ok(make(post, audience, text)).await;
        post
    }

    async fn repost(&mut self, audience: Audience, text: &str, repost: Id) -> Result<Id, Code> {
        let post = Id::new();
        self.live.act(Action::PostCreate { post, audience, text: text.into(), files: vec![], repost: Some(repost), video: None, nsfw: false, warning: String::new() }).await.map(|_| post)
    }

    async fn comment(&mut self, post: Id, text: &str, reply: Option<Id>) -> Id {
        let comment = Id::new();
        self.ok(Action::CommentCreate { post, comment, text: text.into(), reply, files: vec![] }).await;
        comment
    }

    async fn page(&mut self, feed: Feed, before: Option<i64>) -> (Vec<Post>, bool, i64) {
        match self.live.get(Query::Feed { feed, before, files: false, videos: false, mine: false }).await.unwrap() {
            Answer::Feed { posts, more, at, .. } => (posts, more, at),
            other => panic!("{other:?}"),
        }
    }

    async fn feed(&mut self, feed: Feed) -> Vec<String> {
        self.page(feed, None).await.0.into_iter().map(|post| post.text).collect()
    }

    async fn one(&mut self, post: Id) -> Result<(Post, Vec<Comment>), Code> {
        match self.live.get(Query::Post { post }).await? {
            Answer::Post { post, comments, .. } => Ok((*post, comments)),
            other => panic!("{other:?}"),
        }
    }

    async fn sees(&mut self, post: Id) -> bool {
        match self.one(post).await {
            Ok(_) => true,
            Err(code) => { assert_eq!(code, Code::NotFound); false }
        }
    }

    async fn activity(&mut self) -> Vec<Activity> {
        match self.live.get(Query::Activity { before: None, mentions: false }).await.unwrap() {
            Answer::Activity { activity, .. } => activity,
            other => panic!("{other:?}"),
        }
    }

    async fn profile(&mut self, name: &str) -> Result<Profile, Code> {
        match self.live.get(Query::Profile { name: name.into() }).await? {
            Answer::Profile { profile, .. } => Ok(*profile),
            other => panic!("{other:?}"),
        }
    }

    async fn follow(&mut self, account: Id) {
        self.ok(Action::FollowPerson { account, following: true }).await;
    }
}

fn make(post: Id, audience: Audience, text: &str) -> Action {
    Action::PostCreate { post, audience, text: text.into(), files: vec![], repost: None, video: None, nsfw: false, warning: String::new() }
}

struct Den {
    server: Server,
    space: Id,
    mochi: Cat,
    luna: Cat,
    /// In no Space.
    tofu: Cat,
}

async fn den(db: PgPool) -> Den {
    let server = server(db).await;
    let (mut mochi, mut luna, tofu) = (Cat::new(&server, "mochi").await, Cat::new(&server, "luna").await, Cat::new(&server, "tofu").await);
    let (space, _) = mochi.live.space().await;
    luna.ok(Action::SpaceJoin { space, invite: None, server: None }).await;
    Den { server, space, mochi, luna, tofu }
}

/// The next counts of what is new.
async fn now(live: &mut Live) -> (Option<(Feed, i64)>, Option<i64>) {
    loop {
        if let FromServer::Now { feed, activity, .. } = live.next().await {
            return (feed, activity);
        }
    }
}

/// Waits for the count of what they haven't seen to be this. It may be told more than once.
async fn unseen(live: &mut Live, count: i64) {
    while now(live).await.1 != Some(count) {}
}

async fn heard(live: &mut Live) {
    live.send(FromApp::Ping).await;
    while !matches!(live.next().await, FromServer::Pong) {}
}

#[sqlx::test]
async fn each_audience_sees_what_it_should(db: PgPool) {
    let Den { server, space, mut mochi, mut luna, mut tofu } = den(db).await;
    let (author, token) = (mochi.id, mochi.token.clone());
    tofu.follow(mochi.id).await;
    // Who sees it: the author, a member who doesn't follow, a follower who isn't a member.
    let audiences = [(Audience::Public, [true, true, true]), (Audience::SignedIn, [true, true, true]), (Audience::Followers, [true, false, true]), (Audience::Space(space), [true, true, false]), (Audience::OnlyMe, [true, false, false])];
    for (at, (audience, sees)) in audiences.into_iter().enumerate() {
        let (post, comment, text) = (Id::new(), Id::new(), format!("{audience}"));
        let shown = upload(&server, &token, &png(40, 30, 10 + at as u8)).await;
        let said = upload(&server, &token, &png(40, 30, 20 + at as u8)).await;
        mochi.ok(Action::PostCreate { post, audience, text: text.clone(), files: vec![shown.clone()], repost: None, video: None, nsfw: false, warning: String::new() }).await;
        mochi.ok(Action::CommentCreate { post, comment, text: "mine".into(), reply: None, files: vec![said.clone()] }).await;
        for (cat, sees) in [&mut mochi, &mut luna, &mut tofu].into_iter().zip(sees) {
            let who = format!("{} and {audience}", cat.name);
            assert_eq!(cat.sees(post).await, sees, "{who}");
            assert_eq!(cat.feed(Feed::Person(author)).await.contains(&text), sees, "{who}: a person's posts");
            assert_eq!(cat.feed(Feed::Everyone).await.contains(&text), audience.is_wide(), "{who}: everyone's");
            assert_eq!(cat.live.get(Query::Comments { post, before: i64::MAX }).await.is_ok(), sees, "{who}: comments");
            for file in [&shown, &said] {
                assert_eq!(cat.live.address(&file.media).await.is_some(), sees, "{who}: files");
            }
            for action in [Action::PostLike { post, liked: true }, Action::CommentCreate { post, comment: Id::new(), text: "hi".into(), reply: None, files: vec![] }] {
                assert_eq!(cat.live.act(action).await.err(), (!sees).then_some(Code::NotFound), "{who}");
            }
        }
    }
    assert!(luna.live.get(Query::Feed { feed: Feed::Space(space), before: None, files: false, videos: false, mine: false }).await.is_ok());
    assert_eq!(tofu.live.get(Query::Feed { feed: Feed::Space(space), before: None, files: false, videos: false, mine: false }).await, Err(Code::NotFound));
    assert_eq!(tofu.no(make(Id::new(), Audience::Space(space), "let me in")).await, Code::NotFound);
    assert_eq!(tofu.live.get(Query::Feed { feed: Feed::Unknown, before: None, files: false, videos: false, mine: false }).await, Err(Code::BadRequest));
    // What isn't followed any more is gone, and so is a Space's once one has left: also one's own.
    tofu.ok(Action::FollowPerson { account: mochi.id, following: false }).await;
    assert!(!tofu.feed(Feed::Person(mochi.id)).await.contains(&"followers".into()));
    let mine = luna.post(Audience::Space(space), "luna's").await;
    luna.ok(Action::SpaceLeave { space }).await;
    assert!(!luna.sees(mine).await);
    assert!(luna.feed(Feed::Person(luna.id)).await.is_empty());
    assert_eq!(luna.no(Action::PostEdit { post: mine, text: "still mine".into(), video: None }).await, Code::NotFound);
    // They may still take it away.
    luna.ok(Action::PostDelete { post: mine }).await;
    assert!(!mochi.sees(mine).await);
}

#[sqlx::test]
async fn a_post_is_checked_and_made_once(db: PgPool) {
    let Den { server, space, mut mochi, mut luna, .. } = den(db).await;
    assert_eq!(mochi.no(make(Id::new(), Audience::Public, " \n")).await, Code::BadRequest);
    assert_eq!(mochi.no(make(Id::new(), Audience::Unknown, "hi")).await, Code::BadRequest);
    assert_eq!(mochi.no(make(Id::new(), Audience::Public, &"x".repeat(MAX_TEXT + 1))).await, Code::TooLarge);
    let picture = upload(&server, &mochi.token, &png(40, 30, 1)).await;
    let words = upload(&server, &mochi.token, b"just some words").await;
    let with = |files| Action::PostCreate { post: Id::new(), audience: Audience::Public, text: String::new(), files, repost: None, video: None, nsfw: false, warning: String::new() };
    assert_eq!(mochi.no(with(vec![words])).await, Code::BadRequest, "only pictures and videos");
    assert_eq!(mochi.no(with(vec![picture.clone(); MAX_POST_FILES + 1])).await, Code::TooLarge);
    assert!(luna.live.act(with(vec![picture.clone()])).await.is_err(), "it isn't hers to show");
    mochi.ok(with(vec![picture])).await;

    let post = mochi.post(Audience::Public, "once").await;
    mochi.ok(make(post, Audience::Public, "once")).await;
    assert_eq!(luna.no(make(post, Audience::Public, "taken")).await, Code::Conflict);
    assert_eq!(mochi.feed(Feed::Everyone).await, ["once", ""]);
    mochi.ok(Action::PostDelete { post }).await;
    mochi.ok(Action::PostDelete { post }).await;
    // The first try, arriving late.
    mochi.ok(make(post, Audience::Public, "once")).await;
    assert_eq!(mochi.feed(Feed::Everyone).await, [""]);

    // In a Space it takes the permission. A DM has no posts.
    
    mochi.ok(Action::RoleChange { space, role: space, name: None, color: None, add: Permissions::default(), remove: [Permission::PostCreate, Permission::MessageReact].into_iter().collect() }).await;
    assert_eq!(luna.no(make(Id::new(), Audience::Space(space), "hi")).await, Code::Forbidden);
    let out = luna.post(Audience::Public, "hi").await;
    assert_eq!(luna.no(Action::PostAudience { post: out, audience: Audience::Space(space) }).await, Code::Forbidden);
    let theirs = mochi.post(Audience::Space(space), "from the owner").await;
    assert_eq!(luna.no(Action::PostLike { post: theirs, liked: true }).await, Code::Forbidden);
    luna.comment(theirs, "but I may talk", None).await;
    let (add, remove) = ([Permission::PostCreate].into_iter().collect(), [Permission::MessageFiles].into_iter().collect());
    mochi.ok(Action::RoleChange { space, role: space, name: None, color: None, add, remove }).await;
    let files = vec![upload(&server, &luna.token, &png(40, 30, 9)).await];
    assert_eq!(luna.no(Action::PostCreate { post: Id::new(), audience: Audience::Space(space), text: "look".into(), files: files.clone(), repost: None, video: None, nsfw: false, warning: String::new() }).await, Code::Forbidden);
    assert_eq!(luna.no(Action::CommentCreate { post: theirs, comment: Id::new(), text: "look".into(), reply: None, files: files.clone() }).await, Code::Forbidden);
    let out = Id::new();
    luna.ok(Action::PostCreate { post: out, audience: Audience::Public, text: "look".into(), files, repost: None, video: None, nsfw: false, warning: String::new() }).await;
    assert_eq!(luna.no(Action::PostAudience { post: out, audience: Audience::Space(space) }).await, Code::Forbidden, "nor by moving it there");
    luna.post(Audience::Space(space), "words are fine").await;
}

#[sqlx::test]
async fn reposts_show_what_they_may(db: PgPool) {
    let Den { server: _server, space, mut mochi, mut luna, mut tofu, .. } = den(db).await;
    let post = mochi.post(Audience::Public, "look at this").await;
    let bare = luna.repost(Audience::Public, "", post).await.unwrap();
    assert_eq!(luna.repost(Audience::Public, "", post).await, Err(Code::Conflict), "once each");
    let quote = tofu.repost(Audience::Public, "wow", bare).await.unwrap();
    let (shown, _) = tofu.one(quote).await.unwrap();
    assert_eq!(shown.original.as_ref().map(|post| (post.id, post.text.as_str())), Some((post, "look at this")), "through a bare one to what it shows");
    let (seen, _) = luna.one(post).await.unwrap();
    assert_eq!((seen.reposts, seen.reposted), (2, Some(bare)));

    // It never goes to more people than the original.
    let ours = mochi.post(Audience::Space(space), "just us").await;
    for audience in [Audience::Public, Audience::Followers] {
        assert_eq!(luna.repost(audience, "psst", ours).await, Err(Code::Forbidden));
    }
    let inside = luna.repost(Audience::Space(space), "for us", ours).await.unwrap();
    assert_eq!(luna.no(Action::PostAudience { post: inside, audience: Audience::Public }).await, Code::Forbidden);
    assert_eq!(tofu.repost(Audience::Public, "", ours).await, Err(Code::NotFound));
    // The original went to fewer people: the repost stays, without it.
    mochi.ok(Action::PostAudience { post, audience: Audience::OnlyMe }).await;
    let (shown, _) = tofu.one(quote).await.unwrap();
    assert!(shown.repost && shown.original.is_none());
    mochi.ok(Action::PostAudience { post, audience: Audience::Public }).await;
    assert!(tofu.one(quote).await.unwrap().0.original.is_some());

    tofu.ok(Action::PostDelete { post: quote }).await;
    assert_eq!(luna.one(post).await.unwrap().0.reposts, 1);
    let quote = tofu.repost(Audience::Public, "again", post).await.unwrap();
    // With it go the reposts that said nothing.
    mochi.ok(Action::PostDelete { post }).await;
    assert!(!luna.sees(bare).await);
    let (shown, _) = tofu.one(quote).await.unwrap();
    assert!(shown.repost && shown.original.is_none() && shown.text == "again");
    // A Space that goes takes its reposts out of the count.
    let post = mochi.post(Audience::Public, "count me").await;
    luna.repost(Audience::Space(space), "", post).await.unwrap();
    assert_eq!(tofu.one(post).await.unwrap().0.reposts, 1);
    mochi.ok(Action::SpaceDelete { space }).await;
    assert_eq!(tofu.one(post).await.unwrap().0.reposts, 0);
}

#[sqlx::test]
async fn after_others_commented_it_only_goes_to_fewer(db: PgPool) {
    let Den { server: _server, space, mut mochi, mut luna, .. } = den(db).await;
    let post = mochi.post(Audience::Space(space), "ours").await;
    mochi.comment(post, "my own", None).await;
    let to = |audience| Action::PostAudience { post, audience };
    mochi.ok(to(Audience::Public)).await;
    mochi.ok(to(Audience::Space(space))).await;
    let comment = luna.comment(post, "said among us", None).await;
    assert_eq!(mochi.no(to(Audience::Public)).await, Code::Forbidden);
    assert_eq!(luna.no(to(Audience::OnlyMe)).await, Code::Forbidden);
    mochi.ok(to(Audience::OnlyMe)).await;
    assert_eq!(mochi.no(to(Audience::Public)).await, Code::Forbidden, "nor by a detour");
    assert!(!luna.sees(post).await);
    // Whoever wrote it may take it back, though they can't see it.
    luna.ok(Action::CommentDelete { post, comment }).await;
    mochi.ok(to(Audience::Public)).await;
}

#[sqlx::test]
async fn deleting_leaves_nothing(db: PgPool) {
    let Den { server, space, mut mochi, mut luna, mut tofu } = den(db).await;
    let (shown, said) = (upload(&server, &mochi.token, &png(400, 300, 1)).await, upload(&server, &luna.token, &png(400, 300, 2)).await);
    let (post, comment) = (Id::new(), Id::new());
    mochi.ok(Action::PostCreate { post, audience: Audience::Public, text: String::new(), files: vec![shown], repost: None, video: None, nsfw: false, warning: String::new() }).await;
    luna.ok(Action::CommentCreate { post, comment, text: String::new(), reply: None, files: vec![said] }).await;
    luna.ok(Action::PostLike { post, liked: true }).await;
    assert_eq!(mochi.activity().await.len(), 2);
    assert_eq!(tofu.no(Action::CommentDelete { post, comment }).await, Code::Forbidden);
    assert_eq!(tofu.no(Action::PostDelete { post }).await, Code::Forbidden);
    let before = server.stored().await;
    // One's own post is one's own to tidy.
    mochi.ok(Action::CommentDelete { post, comment }).await;
    luna.ok(Action::CommentCreate { post, comment, text: "late".into(), reply: None, files: vec![] }).await;
    let (now, comments) = tofu.one(post).await.unwrap();
    assert_eq!((now.comments, comments.len(), now.likes), (0, 0, 1));
    mochi.ok(Action::PostDelete { post }).await;
    assert!(mochi.activity().await.is_empty());
    for table in ["select count(*) from post_likes", "select count(*) from comments", "select count(*) from post_media"] {
        assert_eq!(sqlx::query_scalar::<_, i64>(table).fetch_one(&server.db).await.unwrap(), 0, "{table}");
    }
    // The one who deleted Luna's comment isn't who uploaded its picture, but nothing shows it now.
    for _ in 0..50 {
        if server.stored().await == before - 2 { break }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(server.stored().await, before - 2);

    // Moderators delete in their Space, and it is noted. Elsewhere it takes an admin.
    let (inside, outside) = (luna.post(Audience::Space(space), "rude").await, luna.post(Audience::Public, "rude").await);
    let comment = luna.comment(inside, "ruder", None).await;
    let hidden = luna.post(Audience::OnlyMe, "secret").await;
    mochi.ok(Action::CommentDelete { post: inside, comment }).await;
    mochi.ok(Action::PostDelete { post: inside }).await;
    assert!(!luna.sees(inside).await);
    let Answer::Audit { lines, .. } = mochi.live.get(Query::Audit { space, before: None }).await.unwrap() else { panic!() };
    let noted: Vec<&str> = lines.iter().map(|line| line.action.as_str()).collect();
    assert!(noted.contains(&"post.delete") && noted.contains(&"comment.delete"), "{noted:?}");
    assert_eq!(mochi.no(Action::PostDelete { post: outside }).await, Code::Forbidden);
    assert!(purrlor_server::make_admin(&server.db, "tofu", true).await.unwrap());
    let (mut admin, _) = server.hello(&tofu.token, &[], 0).await;
    admin.act(Action::PostDelete { post: outside }).await.unwrap();
    assert!(!luna.sees(outside).await);
    // What they can't see they can't tell from what isn't there.
    admin.act(Action::PostDelete { post: hidden }).await.unwrap();
    assert!(luna.sees(hidden).await);
}

#[sqlx::test]
async fn comments_come_in_pages_and_answer_each_other(db: PgPool) {
    let Den { server: _server, mut mochi, mut luna, .. } = den(db).await;
    let post = mochi.post(Audience::Public, "talk").await;
    let first = luna.comment(post, "0", None).await;
    for at in 1..COMMENTS + 5 {
        luna.comment(post, &at.to_string(), None).await;
    }
    let reply = mochi.comment(post, "to the first", Some(first)).await;
    let Answer::Post { post: seen, comments, more, .. } = luna.live.get(Query::Post { post }).await.unwrap() else { panic!() };
    assert_eq!((seen.comments as usize, comments.len(), more), (COMMENTS + 6, COMMENTS, true));
    let last = comments.last().unwrap();
    assert_eq!((last.id, last.reply.as_ref().map(|to| (to.comment, to.by.name.clone()))), (reply, Some((first, luna.name.clone()))));
    let Answer::Comments { comments: older, more, .. } = luna.live.get(Query::Comments { post, before: comments[0].n }).await.unwrap() else { panic!() };
    assert!(!more);
    let all: Vec<String> = older.iter().chain(&comments).map(|comment| comment.text.clone()).take(COMMENTS + 5).collect();
    assert_eq!(all, (0..COMMENTS + 5).map(|at| at.to_string()).collect::<Vec<_>>());

    let other = mochi.post(Audience::Public, "elsewhere").await;
    let to = |post, reply| Action::CommentCreate { post, comment: Id::new(), text: "hm".into(), reply: Some(reply), files: vec![] };
    assert_eq!(luna.no(to(other, first)).await, Code::BadRequest);
    assert_eq!(luna.no(Action::CommentEdit { post, comment: reply, text: "no".into() }).await, Code::Forbidden);
    luna.ok(Action::CommentEdit { post, comment: first, text: "zero".into() }).await;
    luna.ok(Action::CommentDelete { post, comment: first }).await;
    luna.ok(to(post, first)).await;
    let (_, comments) = luna.one(post).await.unwrap();
    assert!(comments.iter().all(|comment| comment.reply.is_none()), "what they answered is gone");
}

#[sqlx::test]
async fn the_home_feed_is_who_one_follows(db: PgPool) {
    let Den { server, space, mut mochi, mut luna, mut tofu } = den(db).await;
    tofu.post(Audience::Public, "stranger").await;
    mochi.post(Audience::Public, "one").await;
    mochi.post(Audience::Space(space), "two").await;
    luna.post(Audience::OnlyMe, "three").await;
    assert_eq!(luna.feed(Feed::Home).await, ["three"]);
    luna.follow(mochi.id).await;
    assert_eq!(luna.feed(Feed::Home).await, ["three", "two", "one"]);
    // Followed twice over, it is still one post.
    luna.ok(Action::FollowSpace { space, following: true, server: None }).await;
    assert_eq!(luna.feed(Feed::Home).await, ["three", "two", "one"]);
    luna.ok(Action::FollowPerson { account: mochi.id, following: false }).await;
    assert_eq!(luna.feed(Feed::Home).await, ["three", "two"]);
    let Answer::Follows { people, spaces, .. } = luna.live.get(Query::Follows {}).await.unwrap() else { panic!() };
    assert_eq!((people.len(), spaces), (0, vec![space]));
    luna.ok(Action::SpaceLeave { space }).await;
    luna.ok(Action::SpaceJoin { space, invite: None, server: None }).await;
    assert_eq!(luna.feed(Feed::Home).await, ["three"], "leaving ended it");
    assert_eq!(luna.no(Action::FollowPerson { account: luna.id, following: true }).await, Code::BadRequest);
    assert_eq!(luna.no(Action::FollowPerson { account: Id::new(), following: true }).await, Code::NotFound);
    assert_eq!(tofu.no(Action::FollowSpace { space, following: true, server: None }).await, Code::NotFound);
    // Only those with something to look at.
    let picture = upload(&server, &tofu.token, &png(40, 30, 1)).await;
    tofu.ok(Action::PostCreate { post: Id::new(), audience: Audience::Public, text: "a picture".into(), files: vec![picture.clone()], repost: None, video: None, nsfw: false, warning: String::new() }).await;
    let Answer::Feed { posts, files, .. } = luna.live.get(Query::Feed { feed: Feed::Person(tofu.id), before: None, files: true, videos: false, mine: false }).await.unwrap() else { panic!() };
    assert_eq!(posts.len(), 1);
    assert_eq!(server.fetch(&picture.media, &files.addresses[0].query).await.status(), StatusCode::OK, "it comes with what opens it");
}

/// The posts of a Space that shows them are read and followed from outside, and answered from inside. What was written
/// for members stays theirs.
#[sqlx::test]
async fn an_open_space_shows_its_posts_to_others(db: PgPool) {
    let Den { server, space, mut mochi, mut luna, mut tofu } = den(db).await;
    let closed = mochi.post(Audience::Space(space), "for us").await;
    // Only its managers decide, and only of one that anyone may join.
    assert_eq!(luna.no(Action::SpaceOpen { space, open: true }).await, Code::Forbidden);
    let set = |public| Action::SpaceChange { space, name: None, description: None, public: Some(public), icon: None };
    mochi.ok(set(false)).await;
    assert_eq!(mochi.no(Action::SpaceOpen { space, open: true }).await, Code::BadRequest);
    mochi.ok(set(true)).await;
    mochi.ok(Action::SpaceOpen { space, open: true }).await;
    let open = mochi.post(Audience::Space(space), "for all @tofu").await;
    // Tofu isn't in it, and sees that one alone, wherever posts are.
    for feed in [Feed::Everyone, Feed::Space(space), Feed::Person(mochi.id)] {
        assert_eq!(tofu.feed(feed).await, ["for all @tofu"], "{feed}");
    }
    let (posts, ..) = tofu.page(Feed::Everyone, None).await;
    assert_eq!(posts[0].open.as_deref().map(|open| (open.id, !open.name.is_empty())), Some((space, true)));
    assert_eq!(tofu.one(closed).await.err(), Some(Code::NotFound));
    let Answer::Feed { posts, .. } = tofu.live.get(Query::Posts { text: "for".into(), before: None, following: false }).await.unwrap() else { panic!() };
    assert_eq!(posts.iter().map(|post| post.id).collect::<Vec<_>>(), [open]);
    assert_eq!(tofu.activity().await.len(), 1, "a mention they can read");
    assert!(tofu.feed(Feed::Home).await.is_empty());
    tofu.ok(Action::FollowSpace { space, following: true, server: None }).await;
    assert_eq!(tofu.feed(Feed::Home).await, ["for all @tofu"]);
    let Answer::Follows { spaces, open: named, .. } = tofu.live.get(Query::Follows {}).await.unwrap() else { panic!() };
    assert_eq!((spaces, named.len(), named[0].id), (vec![space], 1, space));
    // To answer it one joins.
    let comment = Id::new();
    luna.ok(Action::CommentCreate { post: open, comment, text: "yes".into(), reply: None, files: vec![] }).await;
    assert_eq!(tofu.one(open).await.unwrap().1.len(), 1);
    assert_eq!(tofu.no(Action::PostLike { post: open, liked: true }).await, Code::Forbidden);
    assert_eq!(tofu.no(Action::CommentLike { post: open, comment, liked: true }).await, Code::Forbidden);
    assert_eq!(tofu.no(Action::CommentCreate { post: open, comment: Id::new(), text: "me too".into(), reply: None, files: vec![] }).await, Code::Forbidden);
    // Shared on, but not to the web.
    let share = |audience| Action::PostCreate { post: Id::new(), audience, text: "look".into(), files: vec![], repost: Some(open), video: None, nsfw: false, warning: String::new() };
    assert_eq!(tofu.no(share(Audience::Public)).await, Code::Forbidden);
    tofu.ok(share(Audience::SignedIn)).await;
    assert_eq!(server.http.get(format!("http://{}/api/v1/public/feed", server.address)).send().await.unwrap().text().await.unwrap().matches("for all").count(), 0);

    // Closed again: gone for others at once, and it doesn't come back with the next one.
    mochi.ok(Action::SpaceOpen { space, open: false }).await;
    assert_eq!(tofu.feed(Feed::Home).await, ["look"]);
    assert!(tofu.one(open).await.is_err() && tofu.activity().await.is_empty());
    assert_eq!(tofu.feed(Feed::Everyone).await, ["look"]);
    assert_eq!(luna.feed(Feed::Space(space)).await, ["for all @tofu", "for us"]);
    mochi.ok(Action::SpaceOpen { space, open: true }).await;
    mochi.post(Audience::Space(space), "again").await;
    assert_eq!(tofu.feed(Feed::Space(space)).await, ["again"]);
    // No longer a public Space, which ends it too, and doesn't begin by itself.
    mochi.ok(set(false)).await;
    mochi.ok(set(true)).await;
    assert_eq!(tofu.live.get(Query::Feed { feed: Feed::Space(space), before: None, files: false, videos: false, mine: false }).await.err(), Some(Code::NotFound));
    mochi.post(Audience::Space(space), "ours").await;
    assert_eq!(tofu.feed(Feed::Everyone).await, ["look"]);
    tofu.ok(Action::FollowSpace { space, following: false, server: None }).await;
}

#[sqlx::test]
async fn comments_are_reposted_and_quoted(db: PgPool) {
    let Den { server, space, mut mochi, mut luna, mut tofu } = den(db).await;
    let show = |of: Id, comment: Id, audience: Audience, text: &str| { let post = Id::new(); (post, Action::CommentRepost { post, of, comment, audience, text: text.into(), files: vec![], nsfw: false, warning: String::new() }) };
    let post = mochi.post(Audience::Public, "a question").await;
    let comment = luna.comment(post, "# An answer", None).await;
    let other = luna.comment(post, "another", None).await;
    let (bare, share) = show(post, comment, Audience::Public, "");
    tofu.ok(share.clone()).await;
    // Sent again after a lost answer it is the same one, and there is one of them at most.
    tofu.ok(share).await;
    assert_eq!(tofu.no(show(post, comment, Audience::Public, " ").1).await, Code::Conflict);
    let (quote, say) = show(post, comment, Audience::SignedIn, "well said");
    tofu.ok(say).await;
    // Each with the comment, who it answers, and its counts.
    for id in [bare, quote] {
        let (there, _) = mochi.one(id).await.unwrap();
        let remark = there.remark.unwrap();
        assert!(there.repost && there.original.is_none());
        assert_eq!((remark.comment.text.as_str(), remark.comment.by.name.as_str(), remark.to.name.as_str(), remark.post, remark.audience), ("# An answer", "@luna:purr.example", "@mochi:purr.example", post, Audience::Public));
        assert_eq!((remark.comment.reposts, remark.comment.reposted), (2, None));
    }
    let comments = tofu.one(post).await.unwrap().1;
    assert_eq!(comments.iter().map(|comment| (comment.reposts, comment.reposted)).collect::<Vec<_>>(), [(2, Some(bare)), (0, None)]);
    assert_eq!(mochi.one(post).await.unwrap().0.reposts, 0, "the post itself wasn't");
    // A quote of the quote shows both, and a feed has them too.
    let over = mochi.repost(Audience::SignedIn, "look", quote).await.unwrap();
    let feed = luna.page(Feed::Everyone, None).await.0;
    let of = |id: Id| feed.iter().find(|post| post.id == id).unwrap();
    assert_eq!(of(over).original.as_ref().unwrap().remark.as_ref().unwrap().comment.id, comment);
    assert_eq!(of(bare).remark.as_ref().unwrap().comment.id, comment);
    // Its author hears of it, and not the one whose post it is on.
    let heard: Vec<_> = luna.activity().await.into_iter().map(|one| (one.what, one.post, one.about, one.quote, one.remark, one.text)).collect();
    assert_eq!(heard, [(Happened::Repost, post, Some(quote), true, true, "well said".into()), (Happened::Repost, post, Some(bare), false, true, "An answer".into())]);
    assert_eq!(mochi.activity().await.iter().filter(|one| one.what == Happened::Repost).count(), 0);
    let Ok(Answer::Activity { activity, .. }) = luna.live.get(Query::Activity { before: None, mentions: true }).await else { panic!() };
    assert_eq!(activity, [], "nobody spoke to her");
    // Of a post it is said the same way.
    luna.repost(Audience::Public, "mine now", post).await.unwrap();
    luna.repost(Audience::Public, "", post).await.unwrap();
    assert_eq!(mochi.activity().await.into_iter().filter(|one| one.what == Happened::Repost).map(|one| (one.quote, one.remark, one.text)).collect::<Vec<_>>(), [(false, false, "a question".into()), (true, false, "mine now".into())]);
    // Visitors aren't shown comments.
    let public = server.http.get(format!("http://{}/api/v1/public/feed", server.address)).send().await.unwrap().text().await.unwrap();
    assert!(public.contains("a question") && !public.contains("An answer") && !public.contains(&bare.to_string()), "{public}");

    // It goes no further than the post it is on.
    let few = mochi.post(Audience::Followers, "for friends").await;
    let word = mochi.comment(few, "psst", None).await;
    assert_eq!(tofu.no(show(few, word, Audience::Public, "").1).await, Code::NotFound);
    assert_eq!(mochi.no(show(few, word, Audience::Public, "").1).await, Code::Forbidden);
    let inside = mochi.post(Audience::Space(space), "for the den").await;
    let word = luna.comment(inside, "ours", None).await;
    assert_eq!(luna.no(show(inside, word, Audience::Public, "").1).await, Code::Forbidden);
    let (ours, share) = show(inside, word, Audience::Space(space), "");
    luna.ok(share).await;
    assert_eq!(mochi.one(ours).await.unwrap().0.remark.unwrap().comment.text, "ours");
    assert!(!tofu.sees(ours).await);
    assert_eq!(tofu.no(show(post, Id::new(), Audience::Public, "").1).await, Code::NotFound);
    assert_eq!(tofu.no(show(inside, comment, Audience::Public, "").1).await, Code::NotFound);
    assert_eq!(luna.no(Action::PostAudience { post: ours, audience: Audience::Public }).await, Code::Forbidden);
    tofu.ok(Action::PostAudience { post: quote, audience: Audience::Public }).await;
    mochi.ok(Action::PostAudience { post: inside, audience: Audience::Space(space) }).await;

    // Taken back, edited, gone.
    tofu.ok(Action::PostDelete { post: bare }).await;
    assert_eq!(tofu.one(post).await.unwrap().1.iter().map(|comment| (comment.reposts, comment.reposted)).collect::<Vec<_>>(), [(1, None), (0, None)]);
    let (again, share) = show(post, comment, Audience::Public, "");
    tofu.ok(share).await;
    luna.ok(Action::CommentEdit { post, comment, text: "better".into() }).await;
    assert_eq!(mochi.one(again).await.unwrap().0.remark.unwrap().comment.text, "better");
    luna.ok(Action::CommentDelete { post, comment }).await;
    assert!(!mochi.sees(again).await && !tofu.sees(again).await);
    let (left, _) = mochi.one(quote).await.unwrap();
    assert!(left.repost && left.remark.is_none() && left.text == "well said");
    assert_eq!(luna.activity().await.iter().filter(|one| one.what == Happened::Repost).count(), 0);
    // With the post the comment goes too.
    let (last, share) = show(post, other, Audience::Public, "");
    tofu.ok(share).await;
    mochi.ok(Action::PostDelete { post }).await;
    assert!(!tofu.sees(last).await);
    // A Space goes with what was shared in it.
    let wide = mochi.post(Audience::Public, "wide").await;
    let word = mochi.comment(wide, "hear", None).await;
    luna.ok(show(wide, word, Audience::Space(space), "").1).await;
    assert_eq!(mochi.one(wide).await.unwrap().1[0].reposts, 1);
    mochi.ok(Action::SpaceDelete { space }).await;
    assert_eq!(mochi.one(wide).await.unwrap().1[0].reposts, 0);
}

/// Everything posted while others read turns up exactly once, in order, whichever way it is read.
#[sqlx::test]
async fn pages_miss_and_repeat_nothing_while_people_post(db: PgPool) {
    const EACH: usize = 40;
    let server = server(db).await;
    let mut cats = Vec::new();
    for name in ["a", "b", "c", "d", "e", "f"] {
        cats.push(Cat::new(&server, &format!("cat{name}")).await);
    }
    let mut reader = cats.pop().unwrap();
    let posting: Vec<_> = cats.into_iter().map(|mut cat| tokio::spawn(async move {
        for _ in 0..EACH {
            cat.post(Audience::Public, "meow").await;
        }
    })).collect();
    // Reads what is new since the last time, over and over.
    let (mut seen, mut had, total) = (Vec::new(), 0, posting.len() * EACH);
    while seen.len() < total {
        let (mut new, mut before, mut top) = (Vec::new(), None, None);
        loop {
            let (posts, more, at) = reader.page(Feed::Everyone, before).await;
            top.get_or_insert(at);
            before = posts.last().map(|post| post.n);
            let fresh: Vec<_> = posts.iter().filter(|post| post.n > had).map(|post| (post.n, post.id)).collect();
            let through = fresh.len() < posts.len();
            new.extend(fresh);
            if through || !more { break }
        }
        new.retain(|(n, _)| *n <= top.unwrap());
        had = top.unwrap();
        new.reverse();
        seen.extend(new);
    }
    for each in posting {
        each.await.unwrap();
    }
    assert_eq!(seen.len(), total);
    assert!(seen.is_sorted() && seen.iter().map(|(_, id)| *id).collect::<BTreeSet<_>>().len() == total);
}

#[sqlx::test]
async fn a_watched_feed_says_what_is_new(db: PgPool) {
    let Den { server: _server, space, mut mochi, mut luna, mut tofu, .. } = den(db).await;
    luna.follow(mochi.id).await;
    let (_, _, at) = luna.page(Feed::Home, None).await;
    // Posted between reading and watching.
    let early = mochi.post(Audience::Followers, "early").await;
    luna.live.send(FromApp::Watch { feed: Some(Feed::Home), after: at }).await;
    assert_eq!(now(&mut luna.live).await, (Some((Feed::Home, 1)), None));
    mochi.post(Audience::Space(space), "ours").await;
    assert_eq!(now(&mut luna.live).await, (Some((Feed::Home, 2)), None));
    tofu.post(Audience::Public, "a stranger's").await;
    luna.post(Audience::Public, "my own").await;
    mochi.post(Audience::OnlyMe, "a secret").await;
    mochi.ok(Action::PostDelete { post: early }).await;
    assert_eq!(now(&mut luna.live).await, (Some((Feed::Home, 1)), None), "none of those counted");
    // Not one's to watch: nothing comes, and nothing breaks.
    tofu.live.send(FromApp::Watch { feed: Some(Feed::Space(space)), after: 0 }).await;
    heard(&mut tofu.live).await;
    mochi.post(Audience::Space(space), "still ours").await;
    assert_eq!(now(&mut luna.live).await, (Some((Feed::Home, 2)), None));
    tofu.live.quiet().await;
    luna.live.send(FromApp::Watch { feed: None, after: 0 }).await;
    heard(&mut luna.live).await;
    mochi.post(Audience::Public, "unwatched").await;
    luna.live.quiet().await;
}

#[sqlx::test]
async fn a_space_has_new_posts_until_they_are_seen(db: PgPool) {
    let Den { server, space, mut mochi, mut luna, mut tofu } = den(db).await;
    let at = async |cat: &Cat| {
        let (_live, frames) = server.hello(&cat.token, &[], 1).await;
        let Some(FromServer::Snapshot { state: Snapshot::Space { posts, .. }, .. }) = frames.into_iter().nth(1) else { panic!() };
        posts
    };
    let post = mochi.post(Audience::Space(space), "news").await;
    let n = luna.one(post).await.unwrap().0.n;
    assert_eq!(at(&luna).await, PostsAt { last: n, seen: 0, news: 0 });
    assert_eq!(at(&mochi).await.last, 0, "one's own isn't new");
    tofu.ok(Action::SpaceJoin { space, invite: None, server: None }).await;
    assert_eq!(at(&tofu).await, PostsAt { last: n, seen: n, news: 0 }, "nor what was there before");
    luna.ok(Action::PostsSeen { space, n: i64::MAX }).await;
    assert_eq!(at(&luna).await, PostsAt { last: n, seen: n, news: 0 }, "never further than there is");
    luna.ok(Action::PostsSeen { space, n: 1 }).await;
    assert_eq!(at(&luna).await.seen, n);
}

#[sqlx::test]
async fn people_hear_once_what_concerns_them(db: PgPool) {
    let Den { server, space, mut mochi, mut luna, mut tofu } = den(db).await;
    let post = mochi.post(Audience::Space(space), "hello @luna and @tofu").await;
    let (shown, _) = luna.one(post).await.unwrap();
    assert_eq!(shown.mentions, [luna.name.clone()], "Tofu can't see it");
    assert!(tofu.activity().await.is_empty());
    assert_eq!(luna.activity().await[0].what, Happened::Mention);

    let mine = mochi.post(Audience::Public, "mine").await;
    let first = luna.comment(mine, "one", None).await;
    // It is a comment on Mochi's post too, but heard of once.
    luna.comment(mine, "@mochi yes", None).await;
    mochi.comment(mine, "@luna right", Some(first)).await;
    tofu.ok(Action::PostLike { post: mine, liked: true }).await;
    tofu.ok(Action::PostLike { post: mine, liked: true }).await;
    luna.repost(Audience::OnlyMe, "for later", mine).await.unwrap();
    luna.repost(Audience::Public, "nice", mine).await.unwrap();
    let what = |all: Vec<Activity>| all.into_iter().map(|each| (each.what, each.text)).collect::<Vec<_>>();
    assert_eq!(what(mochi.activity().await), [(Happened::Repost, "nice".into()), (Happened::Like, "mine".into()), (Happened::Mention, "@mochi yes".into()), (Happened::Comment, "one".into())]);
    assert_eq!(luna.activity().await[0].what, Happened::Reply);
    let noted: i64 = sqlx::query_scalar("select count(*) from activity where what = 'repost'").fetch_one(&server.db).await.unwrap();
    assert_eq!(noted, 1, "a repost for nobody is noted for nobody");

    // The count is there on arriving, goes with an unlike, and with having seen it.
    let (mut live, _) = server.hello(&mochi.token, &[], 1).await;
    unseen(&mut live, 4).await;
    tofu.ok(Action::PostLike { post: mine, liked: false }).await;
    unseen(&mut live, 3).await;
    let n = mochi.activity().await[1].n;
    mochi.ok(Action::ActivitySeen { n }).await;
    unseen(&mut live, 1).await;
    // What happened on what they can't see any more isn't theirs to read.
    luna.ok(Action::SpaceLeave { space }).await;
    assert!(luna.activity().await.iter().all(|each| each.post != post));
}

/// Who wrote in a thread of comments hears of the next one there, and nobody else does.
#[sqlx::test]
async fn a_thread_tells_who_wrote_in_it(db: PgPool) {
    let Den { server, mut mochi, mut luna, mut tofu, .. } = den(db).await;
    let (mut felix, mut nova) = (Cat::new(&server, "felix").await, Cat::new(&server, "nova").await);
    let post = mochi.post(Audience::Public, "hello").await;
    let first = luna.comment(post, "one", None).await;
    let second = tofu.comment(post, "two", Some(first)).await;
    felix.comment(post, "elsewhere", None).await;
    for cat in [&mut mochi, &mut luna, &mut tofu, &mut felix] {
        let n = cat.activity().await.first().map_or(0, |one| one.n);
        cat.ok(Action::ActivitySeen { n }).await;
    }
    let new = async |cat: &mut Cat| cat.activity().await.into_iter().filter(|one| !one.seen).map(|one| (one.what, one.text)).collect::<Vec<_>>();
    // An answer to the answer, which is in the thread of the first one.
    nova.comment(post, "three", Some(second)).await;
    assert_eq!(new(&mut tofu).await, [(Happened::Reply, "three".into())]);
    assert_eq!(new(&mut luna).await, [(Happened::Thread, "three".into())]);
    assert_eq!(new(&mut mochi).await, [(Happened::Comment, "three".into())]);
    assert!(new(&mut felix).await.is_empty() && new(&mut nova).await.is_empty());
    // Being named counts for more, and who muted the post, or blocked whoever writes, hears nothing.
    tofu.ok(Action::PostMute { post, muted: true }).await;
    nova.ok(Action::PersonBlock { account: luna.id, blocked: true }).await;
    luna.comment(post, "four @mochi", Some(first)).await;
    assert_eq!(new(&mut mochi).await[0], (Happened::Mention, "four @mochi".into()));
    assert!(new(&mut nova).await.is_empty() && new(&mut tofu).await.is_empty());
    assert_eq!(new(&mut luna).await.len(), 1, "nothing of their own");
}

#[sqlx::test]
async fn edits_mention_without_telling(db: PgPool) {
    let Den { server: _server, mut mochi, mut luna, .. } = den(db).await;
    let post = mochi.post(Audience::Public, "hello").await;
    assert_eq!(luna.no(Action::PostEdit { post, text: "mine".into(), video: None }).await, Code::Forbidden);
    assert_eq!(mochi.no(Action::PostEdit { post, text: " ".into(), video: None }).await, Code::BadRequest);
    mochi.ok(Action::PostEdit { post, text: "hello @luna".into(), video: None }).await;
    let (shown, _) = luna.one(post).await.unwrap();
    assert!(shown.edited && shown.mentions == [luna.name.clone()]);
    assert!(luna.activity().await.is_empty());
    let bare = luna.repost(Audience::Public, "", post).await.unwrap();
    assert_eq!(luna.no(Action::PostEdit { post: bare, text: "words".into(), video: None }).await, Code::BadRequest);
}

#[sqlx::test]
async fn profiles_show_what_was_put_there(db: PgPool) {
    let Den { server, mut mochi, mut luna, .. } = den(db).await;
    let empty = |display: Option<&str>| Action::ProfileChange { display: display.map(Into::into), bio: None, color: None, avatar: None, banner: None, page: None, style: None, plain: false };
    let (face, wide, art) = (upload(&server, &mochi.token, &png(64, 64, 1)).await, upload(&server, &mochi.token, &png(300, 100, 2)).await, upload(&server, &mochi.token, &png(100, 100, 3)).await);
    let page = Page(vec![
        PageBlock::Text { title: "Hi".into(), side: Side::Left, text: "I nap".into() },
        PageBlock::Links { title: String::new(), side: Side::Left, links: vec![PageLink { title: "Home".into(), url: "https://cats.example/".into(), color: String::new(), emote: None }] },
        PageBlock::Gallery { title: String::new(), side: Side::Right, albums: vec![Album { pieces: vec![Piece { file: art.clone(), ..Piece::default() }], ..Album::default() }] },
    ]);
    mochi.ok(Action::ProfileChange { display: Some("  Mochi\u{202e} the\nCat ".into()), bio: Some("Naps".into()), color: Some("#ff8800".into()), avatar: Some(face.media.clone()), banner: Some(wide.media.clone()), page: Some(page.clone()), style: None, plain: false }).await;
    let seen = luna.profile("@mochi:purr.example").await.unwrap();
    assert!(!seen.person.display.contains(['\u{202e}', '\n']), "{:?}", seen.person.display);
    assert_eq!((seen.bio.as_str(), seen.color.as_str(), seen.person.avatar.as_ref(), seen.page.0.len()), ("Naps", "#ff8800", Some(&face.media), 3));
    assert_eq!(seen.page.0[2].files()[0].hash(), art.hash());
    for file in [&face, &wide, &art] {
        assert!(luna.live.address(&file.media).await.is_some());
    }
    assert_eq!(luna.profile("nobody").await, Err(Code::NotFound));
    assert_eq!(luna.profile("@mochi:else.example").await, Err(Code::NotFound));
    let post = mochi.post(Audience::Public, "hi").await;
    assert_eq!(luna.one(post).await.unwrap().0.by, Person { color: None, ..seen.person }, "posts show it, and leave the colour to who asks for people");
    // What isn't said stays, and what an old picture was for is gone.
    mochi.ok(empty(Some(""))).await;
    mochi.ok(Action::ProfileChange { display: None, bio: None, color: None, avatar: Some(String::new()), banner: None, page: None, style: None, plain: false }).await;
    let seen = luna.profile("mochi").await.unwrap();
    assert!(seen.person.display.is_empty() && seen.person.avatar.is_none() && seen.banner.is_some() && seen.bio == "Naps");
    assert!(luna.live.address(&face.media).await.is_none());

    let change = |page| Action::ProfileChange { display: None, bio: None, color: None, avatar: None, banner: None, page: Some(Page(page)), style: None, plain: false };
    let link = |url: &str| change(vec![PageBlock::Links { title: String::new(), side: Side::Left, links: vec![PageLink { title: "x".into(), url: url.into(), color: String::new(), emote: None }] }]);
    assert_eq!(mochi.no(link("javascript:alert(1)")).await, Code::BadRequest);
    assert_eq!(mochi.no(change(vec![PageBlock::Text { title: "x".into(), side: Side::Left, text: "y".into() }; MAX_BLOCKS + 1])).await, Code::TooLarge);
    assert_eq!(mochi.no(change(vec![PageBlock::Gallery { title: String::new(), side: Side::Left, albums: vec![] }])).await, Code::BadRequest);
    let unshown = upload(&server, &mochi.token, &png(100, 100, 4)).await;
    assert!(luna.live.act(change(vec![PageBlock::Picture { side: Side::Left, file: unshown, caption: String::new(), link: String::new() }])).await.is_err(), "someone else's upload");
    assert_eq!(mochi.no(empty(Some(&"x".repeat(MAX_DISPLAY + 1)))).await, Code::TooLarge);
    assert_eq!(mochi.no(Action::ProfileChange { display: None, bio: None, color: Some("red; x".into()), avatar: None, banner: None, page: None, style: None, plain: false }).await, Code::BadRequest);
    let Answer::People { people, .. } = luna.live.get(Query::People { accounts: vec![mochi.id, luna.id, Id::new()] }).await.unwrap() else { panic!() };
    assert_eq!(people.len(), 2);
    assert_eq!(luna.live.get(Query::People { accounts: vec![mochi.id; 101] }).await, Err(Code::TooLarge));
}

fn page_of(page: Vec<PageBlock>) -> Action {
    Action::ProfileChange { display: None, bio: None, color: None, avatar: None, banner: None, page: Some(Page(page)), style: None, plain: false }
}

fn look(style: Option<PageStyle>) -> Action {
    let plain = style.is_none();
    Action::ProfileChange { display: None, bio: None, color: None, avatar: None, banner: None, page: None, style: style.map(Box::new), plain }
}

#[sqlx::test]
async fn a_page_has_its_own_look_and_parts(db: PgPool) {
    let Den { server, space, mut mochi, mut luna, mut tofu } = den(db).await;
    let (wall, art, spicy) = (upload(&server, &mochi.token, &png(64, 64, 1)).await, upload(&server, &mochi.token, &png(64, 64, 2)).await, upload(&server, &mochi.token, &png(64, 64, 3)).await);
    let style = PageStyle { back: "#101010".into(), background: Background::Picture { file: wall.clone(), fit: Fit::Tile }, heading: Font::Pixel, effect: Effect::Hearts, ..PageStyle::default() };
    mochi.ok(look(Some(style.clone()))).await;
    let someone = |account| Person { account, name: "@somebody:else.example".into(), display: "Not them".into(), avatar: None, color: None };
    let song = |url: &str| PageBlock::Song { title: String::new(), side: Side::Left, url: url.into(), player: Some(Player { provider: "evil".into(), id: "1".into() }) };
    mochi.ok(page_of(vec![
        PageBlock::Gallery { title: "Art".into(), side: Side::Right, albums: vec![Album { title: "Paws".into(), pieces: vec![Piece { file: art.clone(), ..Piece::default() }, Piece { file: spicy.clone(), mature: true, ..Piece::default() }], ..Album::default() }] },
        song("https://youtu.be/dQw4w9WgXcQ"),
        PageBlock::Friends { title: "Top 8".into(), side: Side::Right, people: vec![someone(luna.id), someone(tofu.id)] },
        PageBlock::Spaces { title: String::new(), side: Side::Left, spaces: vec![PageSpace { space, name: "Something else".into(), server: Some("else.example".into()) }] },
        PageBlock::Divider { side: Side::Left, stroke: Stroke::Dots, emote: None },
    ])).await;
    luna.follow(mochi.id).await;
    let seen = tofu.profile("mochi").await.unwrap();
    let shown = seen.style.unwrap();
    assert_eq!((shown.picture().unwrap().hash(), shown.heading, shown.effect), (wall.hash(), Font::Pixel, Effect::Hearts));
    for file in [&wall, &art, &spicy] {
        assert!(tofu.live.address(&file.media).await.is_some());
    }
    // The server says what it knows better: the player for a link, who a friend is and whether they follow back, and what a Space is.
    assert!(matches!(&seen.page.0[1], PageBlock::Song { player: Some(player), .. } if player.provider == "youtube" && player.id == "dQw4w9WgXcQ"));
    assert!(matches!(&seen.page.0[2], PageBlock::Friends { people, .. } if people.len() == 1 && people[0].name == luna.name && people[0].display.is_empty()));
    assert!(matches!(&seen.page.0[3], PageBlock::Spaces { spaces, .. } if spaces[0].server.is_none() && spaces[0].name != "Something else"));
    // Nobody shows off with a Space they aren't in, or with somebody else's upload or sound that is a picture.
    assert_eq!(tofu.no(page_of(vec![PageBlock::Spaces { title: String::new(), side: Side::Left, spaces: vec![PageSpace { space, name: "x".into(), server: None }] }])).await, Code::NotFound);
    let track = Track { file: art.clone(), title: "Purr".into(), ..Track::default() };
    assert_eq!(mochi.no(page_of(vec![PageBlock::Music { title: String::new(), side: Side::Left, records: vec![Record { tracks: vec![track], ..Record::default() }] }])).await, Code::BadRequest);
    assert_eq!(mochi.no(page_of(vec![song("http://plain.example/")])).await, Code::BadRequest);
    assert_eq!(mochi.no(look(Some(PageStyle { accent: "red;background:url(x)".into(), ..PageStyle::default() }))).await, Code::BadRequest);
    // Another picture takes the first one's place, and a plain look takes both away.
    mochi.ok(look(None)).await;
    assert!(luna.profile("mochi").await.unwrap().style.is_none());
    assert!(luna.live.address(&wall.media).await.is_none() && luna.live.address(&art.media).await.is_some());

    // What came from the old Purrlor says so to its owner alone, until it is changed.
    sqlx::query("update profiles set brought = true where account = $1").bind(mochi.id.0).execute(&server.db).await.unwrap();
    assert!(mochi.profile("mochi").await.unwrap().brought && !luna.profile("mochi").await.unwrap().brought);
    mochi.ok(Action::ProfileChange { display: None, bio: Some("New".into()), color: None, avatar: None, banner: None, page: None, style: None, plain: false }).await;
    assert!(mochi.profile("mochi").await.unwrap().brought, "words about oneself aren't the page");
    mochi.ok(look(Some(style))).await;
    assert!(!mochi.profile("mochi").await.unwrap().brought);
}

#[sqlx::test]
async fn a_page_can_wait_until_it_is_ready(db: PgPool) {
    let Den { server, mut mochi, mut luna, .. } = den(db).await;
    let draft = async |cat: &Cat, method: Method, body: serde_json::Value| server.call(method, "page-draft", &cat.token, body).await;
    assert_eq!(draft(&mochi, Method::GET, json!(null)).await, (StatusCode::OK, json!(null)));
    let (art, wall, hers) = (upload(&server, &mochi.token, &png(64, 64, 1)).await, upload(&server, &mochi.token, &png(64, 64, 2)).await, upload(&server, &luna.token, &png(64, 64, 3)).await);
    let picture = |file: &File| PageBlock::Picture { side: Side::Left, file: file.clone(), caption: String::new(), link: String::new() };
    let style = PageStyle { background: Background::Picture { file: wall.clone(), fit: Fit::Fill }, ..PageStyle::default() };
    // Half a page is fine as long as nobody else sees it.
    let link = PageBlock::Links { title: "Mine".into(), side: Side::Left, links: vec![PageLink { title: "No address yet".into(), ..PageLink::default() }] };
    let friend = PageBlock::Friends { title: String::new(), side: Side::Right, people: vec![Person { account: luna.id, name: String::new(), display: String::new(), avatar: None, color: None }] };
    let begun = PageDraft { page: Page(vec![picture(&art), picture(&hers), link.clone(), friend]), style: Some(Box::new(style)), at: 5, files: Addresses::default() };
    let (status, at) = draft(&mochi, Method::PUT, json!(begun)).await;
    assert!(status.is_success() && at.as_i64().unwrap() > 5, "{status} {at}");
    // It is there for its owner, whose files last as long as it does.
    sqlx::query("delete from uploads").execute(&server.db).await.unwrap();
    server.app.tidy().await.unwrap();
    let there: PageDraft = serde_json::from_value(draft(&mochi, Method::GET, json!(null)).await.1).unwrap();
    assert_eq!((there.at, there.page.0.len(), &there.page.0[2], there.style), (at.as_i64().unwrap(), 4, &link, begun.style.clone()));
    assert!(matches!(&there.page.0[3], PageBlock::Friends { people, .. } if people[0].name == luna.name), "who they are is looked up");
    assert!(there.files.addresses.iter().any(|one| one.media == art.media));
    assert!(mochi.live.address(&art.media).await.is_some() && mochi.live.address(&wall.media).await.is_some());
    assert!(mochi.live.address(&hers.media).await.is_none() && luna.live.address(&art.media).await.is_none(), "nobody gets to see a file by drafting with it");
    assert_eq!(draft(&luna, Method::GET, json!(null)).await.1, json!(null));
    assert!(luna.profile("mochi").await.unwrap().page.0.is_empty());
    // What is no longer in it goes, and so does everything with it.
    draft(&mochi, Method::PUT, json!(PageDraft { page: Page(vec![picture(&art)]), ..PageDraft::default() })).await;
    assert!(mochi.live.address(&wall.media).await.is_none() && mochi.live.address(&art.media).await.is_some());
    // Shown to everyone, it is the page that keeps them.
    mochi.ok(page_of(vec![picture(&art)])).await;
    assert_eq!(draft(&mochi, Method::DELETE, json!(null)).await.0, StatusCode::NO_CONTENT);
    assert_eq!(draft(&mochi, Method::GET, json!(null)).await.1, json!(null));
    assert!(luna.live.address(&art.media).await.is_some());
    let long = PageBlock::Text { title: String::new(), side: Side::Left, text: "x".repeat(300 * 1024) };
    assert_eq!(draft(&mochi, Method::PUT, json!(PageDraft { page: Page(vec![long]), ..PageDraft::default() })).await.0, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(server.call(Method::GET, "page-draft", "", json!(null)).await.0, StatusCode::UNAUTHORIZED);
}

#[sqlx::test]
async fn emotes_are_on_pages_too(db: PgPool) {
    let Den { server, mut mochi, mut luna, .. } = den(db).await;
    let (paw, song) = (upload(&server, &mochi.token, &png(32, 32, 1)).await, upload(&server, &mochi.token, b"ID3 not a picture, whatever it says it is").await);
    let link = |emote: &File| PageBlock::Links { title: String::new(), side: Side::Left, links: vec![PageLink { title: "Home".into(), url: "https://cats.example/".into(), color: String::new(), emote: Some(emote.clone()) }] };
    let line = |stroke, emote| PageBlock::Divider { side: Side::Left, stroke, emote };
    mochi.ok(page_of(vec![link(&paw), line(Stroke::Emotes, Some(paw.clone())), line(Stroke::Line, None)])).await;
    let seen = luna.profile("mochi").await.unwrap();
    assert!(matches!(&seen.page.0[0], PageBlock::Links { links, .. } if links[0].emote.as_ref().unwrap().width == 32));
    assert!(luna.live.address(&paw.media).await.is_some());
    for wrong in [link(&song), line(Stroke::Emotes, None), line(Stroke::Dots, Some(paw.clone()))] {
        assert_eq!(mochi.no(page_of(vec![wrong])).await, Code::BadRequest);
    }
    // Those in its texts come along if they are one's own to use, and stay after they are gone from there.
    let written = |file: &File| page_of(vec![PageBlock::Text { title: String::new(), side: Side::Left, text: format!("I nap <:nap:{}>", hash_of(&file.media)) }]);
    let (nap, theirs) = (upload(&server, &mochi.token, &png(32, 32, 7)).await, upload(&server, &luna.token, &png(32, 32, 8)).await);
    mochi.ok(written(&nap)).await;
    assert!(luna.live.address(&nap.media).await.is_none());
    let emote = Id::new();
    mochi.ok(Action::EmoteShare { emote, name: "nap".into(), media: nap.media.clone(), used: Default::default() }).await;
    mochi.ok(written(&nap)).await;
    mochi.ok(Action::EmoteUnshare { emote }).await;
    mochi.ok(written(&nap)).await;
    assert!(luna.live.address(&nap.media).await.is_some());
    mochi.ok(written(&theirs)).await;
    assert!(mochi.live.address(&theirs.media).await.is_none());
}

#[sqlx::test]
async fn a_page_an_admin_hid_is_its_owners_alone(db: PgPool) {
    let Den { server, mut mochi, mut luna, .. } = den(db).await;
    mochi.ok(page_of(vec![PageBlock::Text { title: "Me".into(), side: Side::Left, text: "Buy this".into() }])).await;
    mochi.ok(look(Some(PageStyle { back: "#101010".into(), ..PageStyle::default() }))).await;
    sqlx::query("update accounts set public_hidden = true where id = $1").bind(mochi.id.0).execute(&server.db).await.unwrap();
    let (own, other) = (mochi.profile("mochi").await.unwrap(), luna.profile("mochi").await.unwrap());
    assert!(own.hidden && own.page.0.len() == 1 && own.style.is_some());
    assert!(!other.hidden && other.page.0.is_empty() && other.style.is_none() && other.person.name == mochi.name);
    sqlx::query("update accounts set public_hidden = false").execute(&server.db).await.unwrap();
    assert!(!mochi.profile("mochi").await.unwrap().hidden && luna.profile("mochi").await.unwrap().page.0.len() == 1);
}

#[sqlx::test]
async fn guestbooks_go_by_their_owners_rules(db: PgPool) {
    let Den { server: _server, mut mochi, mut luna, mut tofu, .. } = den(db).await;
    let sign = |account, text: &str| Action::GuestbookSign { account, signature: Id::new(), text: text.into() };
    let book = |followed, wait| page_of(vec![PageBlock::Guestbook { title: String::new(), side: Side::Right, followed, wait, words: vec!["dog".into()] }]);
    let read = async |cat: &mut Cat, account| match cat.live.get(Query::Guestbook { account, before: None }).await {
        Ok(Answer::Guestbook { signatures, .. }) => Ok(signatures.into_iter().map(|one| (one.id, one.by.name, one.text)).collect::<Vec<_>>()),
        Ok(other) => panic!("{other:?}"),
        Err(code) => Err(code),
    };
    assert_eq!(luna.no(sign(mochi.id, "hi")).await, Code::NotFound, "without one");
    assert_eq!(read(&mut luna, mochi.id).await, Err(Code::NotFound));
    mochi.ok(book(false, 0)).await;
    luna.ok(sign(mochi.id, "Nice page")).await;
    assert_eq!(luna.no(sign(mochi.id, "DOG lover")).await, luna.no(sign(mochi.id, "dog")).await);
    assert_eq!(luna.no(sign(mochi.id, "  ")).await, Code::BadRequest);
    assert_eq!(luna.no(sign(mochi.id, &"x".repeat(MAX_SIGNATURE + 1))).await, Code::TooLarge);
    // Only the owner is told which words those are.
    let words = |profile: Profile| profile.page.0.iter().find_map(|block| if let PageBlock::Guestbook { words, .. } = block { Some(words.len()) } else { None }).unwrap();
    assert_eq!((words(mochi.profile("mochi").await.unwrap()), words(luna.profile("mochi").await.unwrap())), (1, 0));
    // Not twice in a row, and only by people the owner follows.
    mochi.ok(book(false, 600)).await;
    assert_eq!(luna.no(sign(mochi.id, "again")).await, Code::SlowDown);
    mochi.ok(book(true, 0)).await;
    assert_eq!(tofu.no(sign(mochi.id, "hi")).await, Code::Forbidden);
    mochi.follow(tofu.id).await;
    tofu.ok(sign(mochi.id, "Me too")).await;
    let all = read(&mut luna, mochi.id).await.unwrap();
    assert_eq!(all.iter().map(|(_, by, text)| (by.as_str(), text.as_str())).collect::<Vec<_>>(), [(tofu.name.as_str(), "Me too"), (luna.name.as_str(), "Nice page")]);
    // Taken out by who wrote it or whose it is, and by nobody else.
    let remove = |signature| Action::GuestbookRemove { account: mochi.id, signature };
    let (first, second) = (all[1].0, all[0].0);
    tofu.ok(remove(first)).await;
    assert_eq!(read(&mut luna, mochi.id).await.unwrap().len(), 2);
    luna.ok(remove(first)).await;
    mochi.live.act(remove(second)).await.unwrap();
    assert!(read(&mut luna, mochi.id).await.unwrap().is_empty());
    // Whom the owner has blocked writes nothing.
    mochi.ok(Action::PersonBlock { account: tofu.id, blocked: true }).await;
    assert_eq!(tofu.no(sign(mochi.id, "hello?")).await, Code::Forbidden);
}

#[sqlx::test]
async fn posting_has_a_pace(db: PgPool) {
    let server = server_with(db, |config| (config.limits.posts, config.limits.comments) = ((0.001, 2.0), (0.001, 1.0))).await;
    let mut mochi = Cat::new(&server, "mochi").await;
    let post = mochi.post(Audience::Public, "1").await;
    mochi.post(Audience::Public, "2").await;
    assert_eq!(mochi.no(make(Id::new(), Audience::Public, "3")).await, Code::SlowDown);
    mochi.comment(post, "1", None).await;
    assert_eq!(mochi.no(Action::CommentCreate { post, comment: Id::new(), text: "2".into(), reply: None, files: vec![] }).await, Code::SlowDown);
}

/// With 100,000 posts by 2,000 people, of whom this one follows 500, any page still comes at once.
#[sqlx::test]
async fn a_hundred_thousand_posts_are_no_slower(db: PgPool) {
    let Den { server, space, mut mochi, mut luna, .. } = den(db).await;
    mochi.post(Audience::Space(space), "ours").await;
    for query in [
        "insert into accounts (id, name, password) select gen_random_uuid(), 'kitten' || at, '' from generate_series(1, 2000) at",
        "insert into posts (id, account, n, at, audience, text, title, duration) select gen_random_uuid(), a.id, at, at, case when at % 10 = 0 then 'only_me' when at % 3 = 0 then 'followers' else 'public' end, 'meow ' || at,
         case when at % 20 < 2 then 'nap ' || at end, case when at % 20 < 2 then 9 end
         from generate_series(1, 100000) at join (select id, row_number() over () - 1 as place from accounts where name like 'kitten%') a on a.place = at * 7919 % 2000",
        // One in ten quotes an older one.
        "insert into posts (id, account, n, at, audience, text, repost, original) select gen_random_uuid(), q.account, 100000 + q.n, 100000 + q.n, 'public', 'look ' || q.n, true, q.id from posts q where q.n % 10 = 1 and q.audience = 'public' and q.text like 'meow %'",
        "insert into follows (account, person) select l.id, k.id from accounts l, (select id from accounts where name like 'kitten%' limit 500) k where l.name = 'luna'",
        // As PostgreSQL does by itself after so many: until then each search also reads a list of what isn't in its index yet.
        "vacuum analyze",
    ] {
        sqlx::query(query).execute(&server.db).await.unwrap();
    }
    let busy = Id(sqlx::query_scalar("select account from posts where n = 5000").fetch_one(&server.db).await.unwrap());
    luna.ok(Action::FollowSpace { space, following: true, server: None }).await;
    for feed in [Feed::Home, Feed::Everyone, Feed::Space(space), Feed::Person(busy)] {
        for before in [None, Some(50_000)] {
            let mut best = Duration::MAX;
            for _ in 0..3 {
                let start = Instant::now();
                let (posts, ..) = luna.page(feed, before).await;
                best = best.min(start.elapsed());
                assert!(posts.len() == POSTS || matches!(feed, Feed::Space(_) | Feed::Person(_)), "{feed}: {}", posts.len());
                assert!(posts.iter().all(|post| post.audience != Audience::OnlyMe) && posts.is_sorted_by(|a, b| a.n > b.n));
            }
            println!("{feed} before {before:?}: {best:?}");
            assert!(best < Duration::from_millis(100), "{feed} before {before:?} took {best:?}");
        }
    }
    // The home feed is what one gets by looking at every post, on each of its pages.
    let mut before = None;
    for _ in 0..10 {
        let (posts, ..) = luna.page(Feed::Home, before).await;
        let all: Vec<i64> = sqlx::query_scalar(
            "select n from posts p where n < $2 and (p.space = $3 or p.audience in ('public', 'followers') and exists (select from follows where account = $1 and person = p.account)) order by n desc limit $4",
        ).bind(luna.id.0).bind(before.unwrap_or(i64::MAX)).bind(space.0).bind(POSTS as i64).fetch_all(&server.db).await.unwrap();
        assert_eq!(posts.iter().map(|post| post.n).collect::<Vec<_>>(), all);
        before = all.last().copied();
    }
    // The videos among them, one in ten, and finding them.
    let videos = |feed, before| Query::Feed { feed, before, files: false, videos: matches!(feed, Feed::Person(_)), mine: false };
    let mut queries: Vec<Query> = [Feed::Watch, Feed::WatchFollowing, Feed::Person(busy)].into_iter().flat_map(|feed| [videos(feed, None), videos(feed, Some(50_000))]).collect();
    queries.extend(["nap", "nap 5000", "kitten7", "nothing"].map(|text| Query::Videos { text: text.into(), before: None }));
    // Posts by their own words and by those of one they quote: rare ones, common ones and both.
    queries.extend(["meow", "nothing", "50021", "look meow", "look 50021", "meow nothing", "kitten7 meow look"].map(|text| Query::Posts { text: text.into(), before: None, following: false }));
    queries.push(Query::Posts { text: "look meow".into(), before: Some(150_000), following: false });
    queries.extend(["meow", "nothing", "50021", "look meow"].map(|text| Query::Posts { text: text.into(), before: None, following: true }));
    assert_eq!(luna.find("meow look 50021").await, ["look 50021"]);
    for query in queries {
        let mut best = Duration::MAX;
        for _ in 0..3 {
            let start = Instant::now();
            let Answer::Feed { .. } = luna.live.get(query.clone()).await.unwrap() else { panic!() };
            best = best.min(start.elapsed());
        }
        println!("{query:?}: {best:?}");
        assert!(best < Duration::from_millis(150), "{query:?} took {best:?}");
    }
}

/// Everyone does everything to the same few posts at once: nothing gets stuck, and every count is right after.
#[sqlx::test]
async fn counts_hold_when_everyone_acts_at_once(db: PgPool) {
    let Den { server, space, mochi, luna, .. } = den(db).await;
    let mut cats = vec![mochi, luna];
    for name in ["ada", "bo", "cy", "di"] {
        let mut cat = Cat::new(&server, name).await;
        cat.ok(Action::SpaceJoin { space, invite: None, server: None }).await;
        cats.push(cat);
    }
    // The posts and comments there are lately. A new one takes the place of another.
    let ids = |count| Arc::new(Mutex::new((0..count).map(|_| Id::new()).collect::<Vec<_>>()));
    let (posts, comments) = (ids(8), ids(8));
    let done = Arc::new(Mutex::new(BTreeMap::<String, usize>::new()));
    let all: Vec<_> = cats.into_iter().map(|mut cat| {
        let (posts, comments, done) = (posts.clone(), comments.clone(), done.clone());
        tokio::spawn(async move {
            for _ in 0..300 {
                let of = |all: &Mutex<Vec<Id>>| { let all = all.lock().unwrap(); all[rand::random_range(0..all.len())] };
                let new = |all: &Mutex<Vec<Id>>| { let (mut all, id) = (all.lock().unwrap(), Id::new()); let at = rand::random_range(0..all.len()); all[at] = id; id };
                let (post, comment) = (of(&posts), of(&comments));
                let audience = [Audience::Public, Audience::Followers, Audience::Space(space), Audience::OnlyMe][rand::random_range(0..4)];
                let action = match rand::random_range(0..12) {
                    0 | 1 => make(new(&posts), Audience::Public, "hi @mochi @ada"),
                    2 => Action::PostCreate { post: new(&posts), audience: Audience::Public, text: "look".into(), files: vec![], repost: Some(of(&posts)), video: None, nsfw: false, warning: String::new() },
                    3 => Action::PostCreate { post: Id::new(), audience, text: String::new(), files: vec![], repost: Some(post), video: None, nsfw: false, warning: String::new() },
                    4 | 5 => Action::PostLike { post, liked: rand::random() },
                    6 | 7 => Action::CommentCreate { post, comment: new(&comments), text: "@bo hm".into(), reply: rand::random::<bool>().then(|| of(&comments)), files: vec![] },
                    8 => Action::CommentDelete { post, comment },
                    9 => Action::PostAudience { post, audience },
                    10 => Action::PostEdit { post, text: format!("changed {}", rand::random::<u8>()), video: None },
                    _ => Action::PostDelete { post },
                };
                let what = format!("{action:?}");
                match cat.live.act(action).await {
                    Ok(_) => *done.lock().unwrap().entry(what.split(' ').next().unwrap().into()).or_default() += 1,
                    Err(code) => assert!(matches!(code, Code::NotFound | Code::Forbidden | Code::Conflict | Code::BadRequest | Code::SlowDown), "{what}: {code:?}"),
                }
            }
        })
    }).collect();
    for each in all {
        each.await.unwrap();
    }
    let wrong: i64 = sqlx::query_scalar(
        "select count(*) from posts p where likes <> (select count(*) from post_likes where post = p.id) or comments <> (select count(*) from comments where post = p.id)
            or reposts <> (select count(*) from posts where original = p.id) or (bare and original is null)",
    ).fetch_one(&server.db).await.unwrap();
    assert_eq!(wrong, 0);
    let left: i64 = sqlx::query_scalar("select count(*) from posts").fetch_one(&server.db).await.unwrap();
    println!("{left} posts left, done: {:?}", done.lock().unwrap());
    assert!(left > 20 && done.lock().unwrap().len() == 7 && done.lock().unwrap().values().all(|count| *count > 5), "it did too little");
}

/// Changing a repost and taking it away lock the two posts in the same order, or they can wait for each other.
#[sqlx::test]
async fn a_repost_is_changed_while_something_holds_what_it_reposts(db: PgPool) {
    let Den { server, mut mochi, .. } = den(db).await;
    let (original, repost) = (Id::new(), Id::new());
    mochi.ok(make(original, Audience::Public, "a nap")).await;
    mochi.ok(Action::PostCreate { post: repost, audience: Audience::Public, text: "look".into(), files: vec![], repost: Some(original), video: None, nsfw: false, warning: String::new() }).await;
    let mut held = server.db.begin().await.unwrap();
    sqlx::query("select from posts where id = $1 for update").bind(original.0).execute(&mut *held).await.unwrap();
    tokio::join!(mochi.ok(Action::PostEdit { post: repost, text: "look at that".into(), video: None }), async {
        let waits = "select exists (select from pg_stat_activity where datname = current_database() and wait_event_type = 'Lock')";
        while !sqlx::query_scalar::<_, bool>(waits).fetch_one(&server.db).await.unwrap() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        // What waits for the one holds nothing of the other.
        sqlx::query("select from posts where id = $1 for update nowait").bind(repost.0).execute(&mut *held).await.unwrap();
        held.commit().await.unwrap();
    });
}

/// Who changed how they look, of those this one asked for.
async fn faced(live: &mut Live) -> Vec<String> {
    loop {
        if let FromServer::Now { faces, .. } = live.next().await && !faces.is_empty() {
            return faces;
        }
    }
}

async fn faces(cat: &mut Cat, names: &[&str]) -> Vec<(String, Option<String>)> {
    match cat.live.get(Query::Faces { names: names.iter().map(|name| (*name).into()).collect() }).await.unwrap() {
        Answer::People { people, files } => {
            assert!(people.iter().filter_map(|person| person.avatar.as_ref()).all(|media| files.addresses.iter().any(|address| address.media == *media)), "each can be opened");
            people.into_iter().map(|person| (person.name, person.avatar)).collect()
        }
        other => panic!("{other:?}"),
    }
}

#[sqlx::test]
async fn a_new_picture_is_heard_of_by_whoever_shows_the_old_one(db: PgPool) {
    let mut den = den(db).await;
    let face = upload(&den.server, &den.mochi.token, &png(64, 64, 9)).await;
    let mochi = "@mochi:purr.example".to_owned();
    assert_eq!(faces(&mut den.tofu, &[&mochi, "@nobody:purr.example"]).await, [(mochi.clone(), None)]);
    assert_eq!(faces(&mut den.mochi, &[&mochi]).await, [(mochi.clone(), None)]);
    let change = |avatar: String| Action::ProfileChange { display: None, bio: None, color: None, avatar: Some(avatar), banner: None, page: None, style: None, plain: false };
    den.mochi.ok(change(face.media.clone())).await;
    // Also someone who shares no Space with them, and their own app.
    assert_eq!(faced(&mut den.tofu.live).await, std::slice::from_ref(&mochi));
    assert_eq!(faced(&mut den.mochi.live).await, std::slice::from_ref(&mochi));
    assert_eq!(faces(&mut den.tofu, &[&mochi]).await, [(mochi.clone(), Some(face.media))]);
    // The colour of their name is heard of the same way.
    let paint = |color: &str| Action::ProfileChange { display: None, bio: None, color: Some(color.into()), avatar: None, banner: None, page: None, style: None, plain: false };
    let painted = async |cat: &mut Cat| match cat.live.get(Query::Faces { names: vec![mochi.clone()] }).await.unwrap() {
        Answer::People { mut people, .. } => people.remove(0).color,
        other => panic!("{other:?}"),
    };
    assert_eq!(painted(&mut den.tofu).await.as_deref(), Some(""));
    assert_eq!(den.mochi.no(paint("red;position:fixed")).await, Code::BadRequest);
    for color in ["#ff8fab", ""] {
        den.mochi.ok(paint(color)).await;
        assert_eq!(faced(&mut den.tofu.live).await, std::slice::from_ref(&mochi));
        assert_eq!(faced(&mut den.mochi.live).await, std::slice::from_ref(&mochi));
        assert_eq!(painted(&mut den.tofu).await.as_deref(), Some(color));
    }
    // Not whoever doesn't show them, and not for what isn't seen beside a name.
    den.mochi.ok(Action::ProfileChange { display: None, bio: Some("Naps".into()), color: None, avatar: None, banner: None, page: None, style: None, plain: false }).await;
    for live in [&mut den.luna.live, &mut den.tofu.live] {
        live.send(FromApp::Ping).await;
        loop {
            match live.next().await {
                FromServer::Pong => break,
                FromServer::Now { faces, .. } => assert!(faces.is_empty()),
                _ => {}
            }
        }
    }
    let many: Vec<String> = (0..101).map(|n| format!("@{n}:purr.example")).collect();
    assert_eq!(den.tofu.live.get(Query::Faces { names: many }).await.unwrap_err(), Code::TooLarge);
}

impl Cat {
    async fn find(&mut self, text: &str) -> Vec<String> {
        match self.live.get(Query::Posts { text: text.into(), before: None, following: false }).await.unwrap() {
            Answer::Feed { posts, .. } => posts.into_iter().map(|post| post.text).collect(),
            other => panic!("{other:?}"),
        }
    }

    async fn trends(&mut self) -> Vec<(String, i64)> {
        match self.live.get(Query::Tags {}).await.unwrap() {
            Answer::Tags { tags } => tags.into_iter().map(|trend| (trend.tag, trend.posts)).collect(),
            other => panic!("{other:?}"),
        }
    }
}

#[sqlx::test]
async fn posts_are_found_by_words_and_tags(db: PgPool) {
    let Den { server: _server, space, mut mochi, mut luna, mut tofu } = den(db).await;
    mochi.post(Audience::Public, "A sunny #Nap by the window").await;
    mochi.post(Audience::Public, "C# isn't a tag, nor is issue #1").await;
    mochi.post(Audience::Followers, "A secret nap").await;
    mochi.post(Audience::Space(space), "A #nap for the den").await;
    mochi.post(Audience::OnlyMe, "My own #nap").await;
    let edited = mochi.post(Audience::Public, "#мяу and #cats").await;
    assert_eq!(tofu.find("#nap").await, ["A sunny #Nap by the window"]);
    assert_eq!(luna.find(" #NAP ").await, ["A #nap for the den", "A sunny #Nap by the window"], "what each may see");
    assert_eq!(mochi.find("#nap").await.len(), 3);
    assert_eq!(tofu.find("nap sun").await, ["A sunny #Nap by the window"], "the beginnings of words, and all of them");
    assert_eq!(tofu.find("nap").await.len(), 1);
    assert_eq!(tofu.find("mochi window").await.len(), 1, "or of who wrote it");
    assert_eq!(tofu.find("#МЯУ").await.len(), 1);
    assert_eq!(tofu.find("#1").await.len(), 1, "no tag, so a word");
    assert_eq!(tofu.live.get(Query::Posts { text: " ".into(), before: None, following: false }).await.err(), Some(Code::BadRequest));
    tofu.follow(mochi.id).await;
    assert_eq!(tofu.find("secret").await, ["A secret nap"]);
    // Only among those whose posts are in the home feed: whom one follows and oneself.
    luna.post(Audience::Public, "No #nap for me").await;
    let near = async |cat: &mut Cat, text: &str| {
        let Answer::Feed { posts, .. } = cat.live.get(Query::Posts { text: text.into(), before: None, following: true }).await.unwrap() else { panic!() };
        posts.into_iter().map(|post| post.text).collect::<Vec<_>>()
    };
    assert_eq!(near(&mut tofu, "#nap").await, ["A sunny #Nap by the window"]);
    assert_eq!(near(&mut tofu, "nap").await, ["A secret nap", "A sunny #Nap by the window"]);
    assert_eq!(near(&mut luna, "nap").await, ["No #nap for me"]);
    // And one's own in a Space.
    luna.post(Audience::Space(space), "Mine in the den").await;
    for (cat, wanted) in [(&mut luna, vec!["Mine in the den"]), (&mut mochi, vec!["A #nap for the den"])] {
        let Answer::Feed { posts, more, .. } = cat.live.get(Query::Feed { feed: Feed::Space(space), before: None, files: false, videos: false, mine: true }).await.unwrap() else { panic!() };
        assert_eq!((posts.iter().map(|post| post.text.as_str()).collect::<Vec<_>>(), more), (wanted, false));
    }
    assert_eq!(tofu.live.get(Query::Feed { feed: Feed::Space(space), before: None, files: false, videos: false, mine: true }).await.err(), Some(Code::NotFound));
    // Only what everyone can see is trending, each post once.
    luna.post(Audience::Public, "#cats #Cats #nap").await;
    luna.post(Audience::Public, "#cats").await;
    assert_eq!(tofu.trends().await, [("cats".to_owned(), 3), ("nap".into(), 3), ("мяу".into(), 1)]);
    mochi.ok(Action::PostEdit { post: edited, text: "no tags".into(), video: None }).await;
    assert!(tofu.find("#мяу").await.is_empty());
    tofu.ok(Action::PersonBlock { account: luna.id, blocked: true }).await;
    assert_eq!(tofu.trends().await, [("nap".to_owned(), 1)]);
}

/// What someone quotes is found by the words there too, by those who could find that one itself.
#[sqlx::test]
async fn a_repost_is_found_by_what_it_quotes(db: PgPool) {
    let Den { server, space, mut mochi, mut luna, mut tofu } = den(db).await;
    let original = mochi.post(Audience::Public, "A heron by the pond").await;
    luna.repost(Audience::Public, "", original).await.unwrap();
    luna.repost(Audience::Public, "look at that", original).await.unwrap();
    let both = vec!["look at that", "A heron by the pond"];
    assert_eq!(tofu.find("heron").await, both, "and not the one without words");
    assert_eq!(tofu.find("look heron").await, ["look at that"], "each word in either");
    assert_eq!(tofu.find("luna pond").await, ["look at that"]);
    assert!(tofu.find("heron zebra").await.is_empty() && tofu.find("look zebra").await.is_empty());
    assert_eq!(tofu.find("look").await, ["look at that"], "once");

    // As the original is now.
    mochi.ok(Action::PostEdit { post: original, text: "A stork by the pond".into(), video: None }).await;
    assert!(tofu.find("heron").await.is_empty());
    assert_eq!(tofu.find("stork").await, ["look at that", "A stork by the pond"]);

    // For fewer people: the repost is still there for everyone, and nothing says what it is of.
    mochi.ok(Action::PostAudience { post: original, audience: Audience::Followers }).await;
    assert!(tofu.find("stork").await.is_empty() && tofu.find("look stork").await.is_empty() && luna.find("stork").await.is_empty());
    assert_eq!(tofu.find("look").await, ["look at that"]);
    assert_eq!(mochi.find("stork").await.len(), 2);
    tofu.follow(mochi.id).await;
    assert_eq!(tofu.find("look stork").await, ["look at that"], "now he may see it");

    // In a Space, for those who are in it.
    let inside = mochi.post(Audience::Space(space), "A kingfisher").await;
    luna.repost(Audience::Space(space), "wow", inside).await.unwrap();
    assert_eq!(mochi.find("kingfisher").await, ["wow", "A kingfisher"]);
    assert!(tofu.find("kingfisher").await.is_empty() && tofu.find("wow kingfisher").await.is_empty());

    // Of someone who is blocked, or that is hidden or gone.
    let other = mochi.post(Audience::Public, "An egret").await;
    luna.repost(Audience::Public, "hm", other).await.unwrap();
    assert_eq!(tofu.find("egret").await, ["hm", "An egret"]);
    tofu.ok(Action::PersonBlock { account: mochi.id, blocked: true }).await;
    assert!(tofu.find("egret").await.is_empty() && tofu.find("hm egret").await.is_empty());
    tofu.ok(Action::PersonBlock { account: mochi.id, blocked: false }).await;
    assert_eq!(tofu.find("hm egret").await, ["hm"]);
    sqlx::query("update posts set hidden = true where id = $1").bind(other.0).execute(&server.db).await.unwrap();
    for cat in [&mut tofu, &mut luna, &mut mochi] {
        assert!(cat.find("egret").await.is_empty());
    }
    mochi.ok(Action::PostDelete { post: other }).await;
    assert_eq!(tofu.find("hm").await, ["hm"]);
    assert!(tofu.find("egret").await.is_empty());
}

#[sqlx::test]
async fn one_post_is_on_top_of_a_profile(db: PgPool) {
    let Den { server: _server, mut mochi, mut luna, .. } = den(db).await;
    let (first, second) = (mochi.post(Audience::Public, "first").await, mochi.post(Audience::OnlyMe, "second").await);
    mochi.ok(Action::PostPin { post: first, pinned: true }).await;
    let pinned = |profile: Profile| profile.pinned.map(|post| (post.text, post.pinned));
    assert_eq!(pinned(luna.profile("mochi").await.unwrap()), Some(("first".into(), true)));
    assert_eq!(luna.no(Action::PostPin { post: first, pinned: true }).await, Code::NotFound, "only one's own");
    mochi.ok(Action::PostPin { post: second, pinned: true }).await;
    assert!(!mochi.one(first).await.unwrap().0.pinned, "there is one");
    assert_eq!(pinned(mochi.profile("mochi").await.unwrap()), Some(("second".into(), true)));
    assert_eq!(pinned(luna.profile("mochi").await.unwrap()), None, "she may not see it");
    mochi.ok(Action::PostPin { post: first, pinned: false }).await;
    assert!(mochi.one(second).await.unwrap().0.pinned, "another one's pin isn't taken off");
    mochi.ok(Action::PostDelete { post: second }).await;
    assert_eq!(pinned(mochi.profile("mochi").await.unwrap()), None);
}

#[sqlx::test]
async fn comments_are_liked_and_it_shows_by_whom(db: PgPool) {
    let Den { server: _server, space, mut mochi, mut luna, mut tofu } = den(db).await;
    let post = mochi.post(Audience::Public, "hi").await;
    let comment = luna.comment(post, "purr", None).await;
    let like = |liked| Action::CommentLike { post, comment, liked };
    for cat in [&mut mochi, &mut tofu] {
        cat.ok(like(true)).await;
        cat.ok(like(true)).await;
    }
    let counts = |comments: Vec<Comment>| (comments[0].likes, comments[0].liked);
    assert_eq!(counts(mochi.one(post).await.unwrap().1), (2, true));
    assert_eq!(counts(luna.one(post).await.unwrap().1), (2, false));
    let told: Vec<_> = luna.activity().await.into_iter().map(|one| (one.what, one.about, one.text)).collect();
    assert_eq!(told, [(Happened::Like, Some(comment), "purr".to_owned()), (Happened::Like, Some(comment), "purr".into())]);
    mochi.ok(Action::PostLike { post, liked: true }).await;
    luna.ok(Action::PostLike { post, liked: true }).await;
    luna.ok(Action::PostLike { post, liked: false }).await;
    async fn likers(cat: &mut Cat, post: Id, comment: Option<Id>) -> Result<Vec<String>, Code> {
        cat.live.get(Query::Likes { post, comment }).await.map(|answer| match answer {
            Answer::People { people, .. } => people.into_iter().map(|person| person.name).collect(),
            other => panic!("{other:?}"),
        })
    }
    assert_eq!(likers(&mut luna, post, Some(comment)).await.unwrap(), [tofu.name.clone(), mochi.name.clone()], "the latest first");
    assert_eq!(likers(&mut luna, post, None).await.unwrap(), [mochi.name.clone()]);
    mochi.ok(like(false)).await;
    assert_eq!((counts(mochi.one(post).await.unwrap().1), luna.activity().await.len()), ((1, false), 1));
    luna.ok(Action::PersonBlock { account: tofu.id, blocked: true }).await;
    assert_eq!(likers(&mut luna, post, Some(comment)).await.unwrap(), [""; 0]);
    assert_eq!(tofu.no(Action::CommentLike { post, comment: Id::new(), liked: true }).await, Code::NotFound);
    // Who can't see the post can neither like what is under it nor learn who did.
    let hidden = mochi.post(Audience::Space(space), "ours").await;
    let under = luna.comment(hidden, "yes", None).await;
    assert_eq!(tofu.no(Action::CommentLike { post: hidden, comment: under, liked: true }).await, Code::NotFound);
    assert_eq!(likers(&mut tofu, hidden, Some(under)).await, Err(Code::NotFound));
    assert_eq!(likers(&mut luna, post, Some(under)).await.unwrap(), [""; 0], "a comment of another post");
}

#[sqlx::test]
async fn who_follows_whom_and_what_one_likes(db: PgPool) {
    let Den { server: _server, space, mut mochi, mut luna, mut tofu } = den(db).await;
    luna.follow(mochi.id).await;
    tofu.follow(mochi.id).await;
    tofu.follow(luna.id).await;
    let (mochi_id, luna_id) = (mochi.id, luna.id);
    let circle = async |cat: &mut Cat, account, following, after| match cat.live.get(Query::Circle { account, following, after }).await.unwrap() {
        Answer::People { people, .. } => people.into_iter().map(|person| person.name).collect::<Vec<_>>(),
        other => panic!("{other:?}"),
    };
    assert_eq!(circle(&mut mochi, mochi_id, false, None).await, [luna.name.clone(), tofu.name.clone()]);
    assert_eq!(circle(&mut mochi, mochi_id, false, Some(luna_id)).await, [tofu.name.clone()]);
    assert_eq!(circle(&mut mochi, tofu.id, true, None).await, [luna.name.clone(), mochi.name.clone()]);
    let shown = mochi.profile("tofu").await.unwrap();
    assert_eq!((shown.followers, shown.follows), (Some(0), Some(2)));
    let shown = luna.profile("mochi").await.unwrap();
    assert_eq!((shown.followers, shown.follows, shown.following), (Some(2), Some(0), true));
    // Nobody is shown whom they have blocked.
    mochi.ok(Action::PersonBlock { account: tofu.id, blocked: true }).await;
    assert!(!circle(&mut mochi, luna.id, false, None).await.contains(&tofu.name));

    let open = mochi.post(Audience::Public, "one").await;
    let closed = mochi.post(Audience::Space(space), "two").await;
    for post in [closed, open] {
        luna.ok(Action::PostLike { post, liked: true }).await;
    }
    assert_eq!(luna.feed(Feed::Liked).await, ["two", "one"]);
    assert_eq!(mochi.feed(Feed::Liked).await, Vec::<String>::new(), "only one's own");
    luna.ok(Action::PostLike { post: open, liked: false }).await;
    luna.ok(Action::SpaceLeave { space }).await;
    assert_eq!(luna.feed(Feed::Liked).await, Vec::<String>::new(), "nor what they can't see any more");
}

#[sqlx::test]
async fn people_are_said_to_be_in_pictures(db: PgPool) {
    let Den { server, space, mut mochi, mut luna, mut tofu } = den(db).await;
    let picture = upload(&server, &mochi.token, &png(20, 20, 1)).await;
    let tag = |name: &str, x, y| Tagged { name: name.into(), x, y };
    let with = |people| vec![File { people, ..picture.clone() }];
    let make = |audience, text: &str, files| { let post = Id::new(); (post, Action::PostCreate { post, audience, text: text.into(), files, repost: None, video: None, nsfw: false, warning: String::new() }) };

    // Each once, where they are, and nobody who doesn't exist.
    let (post, action) = make(Audience::Public, "us", with(vec![tag("luna", 5000, 20_000), tag("@luna:purr.example", 1, 1), tag("@nobody:purr.example", 1, 1), tag("mochi", 0, 7)]));
    mochi.ok(action).await;
    let people = mochi.one(post).await.unwrap().0.files[0].people.clone();
    assert_eq!(people, [tag("@luna:purr.example", 5000, TAG_SCALE), tag("@mochi:purr.example", 0, 7)]);
    assert_eq!(luna.activity().await.iter().map(|one| (one.what, one.post)).collect::<Vec<_>>(), [(Happened::Tagged, post)]);
    assert!(mochi.activity().await.is_empty());

    // Someone who is also mentioned is told that, and whoever can't see it isn't in it.
    let (_, action) = make(Audience::Space(space), "hi @luna", with(vec![tag("luna", 1, 1), tag("tofu", 1, 1)]));
    mochi.ok(action).await;
    assert_eq!(luna.activity().await[0].what, Happened::Mention);
    assert!(tofu.activity().await.is_empty());
    // Nor whoever wants nothing of the one who says so.
    tofu.ok(Action::PersonBlock { account: mochi.id, blocked: true }).await;
    let (blocked, action) = make(Audience::Public, "them", with(vec![tag("tofu", 1, 1)]));
    mochi.ok(action).await;
    assert!(mochi.one(blocked).await.unwrap().0.files[0].people.is_empty());

    let comment = Id::new();
    mochi.ok(Action::CommentCreate { post, comment, text: String::new(), reply: None, files: with(vec![tag("luna", 3, 4)]) }).await;
    let there = luna.activity().await.remove(0);
    assert_eq!((there.what, there.about), (Happened::Tagged, Some(comment)));
    let many = (0..=MAX_TAGGED).map(|at| tag(&format!("cat{at}"), 1, 1)).collect();
    let (_, action) = make(Audience::Public, "all", with(many));
    assert_eq!(mochi.no(action).await, Code::TooLarge);
}

#[sqlx::test]
async fn artists_take_commissions(db: PgPool) {
    let Den { server, mut mochi, mut luna, mut tofu, .. } = den(db).await;
    let example = upload(&server, &mochi.token, &png(20, 20, 1)).await;
    let (artist, buyer) = (mochi.id, luna.id);
    let client = |account| Some(Person { account, name: String::new(), display: String::new(), avatar: None, color: None });
    let job = Id::new();
    let block = |taking, title: &str, stage| PageBlock::Commissions {
        title: "Art".into(), side: Side::Right, taking, note: "Two at\na time".into(), stages: vec!["Waiting".into(), "Done".into()],
        offers: vec![Offer { name: "Icon".into(), price: "from 20".into(), about: String::new(), example: Some(example.clone()), places: 3, free: 1 }],
        jobs: vec![Commission { id: job, title: title.into(), stage, client: client(buyer), agreed: true }],
    };
    let page = |block| Action::ProfileChange { display: None, bio: None, color: None, avatar: None, banner: None, page: Some(Page(vec![block])), style: None, plain: false };
    mochi.ok(page(block(Taking::Closed, "Two cats", 0))).await;
    let shown = |profile: Profile| match &profile.page.0[0] {
        PageBlock::Commissions { taking, note, offers, jobs, .. } => (*taking, note.clone(), offers.len(), jobs[0].client.as_ref().map(|client| client.name.clone()), jobs[0].agreed),
        other => panic!("{other:?}"),
    };
    let named = Some(luna.name.clone());
    // Who it is for is between the two, until the client agrees. The artist can't say so for them.
    assert_eq!(shown(mochi.profile("mochi").await.unwrap()), (Taking::Closed, "Two at a time".into(), 1, named.clone(), false));
    assert_eq!(shown(luna.profile("mochi").await.unwrap()).3, named);
    assert_eq!(shown(tofu.profile("mochi").await.unwrap()).3, None);
    let agree = |title: &str, agree| Action::CommissionAgree { account: artist, commission: job, title: title.into(), agree };
    assert_eq!(tofu.no(agree("Two cats", true)).await, Code::NotFound);
    assert_eq!(luna.no(agree("One cat", true)).await, Code::NotFound);
    luna.ok(agree("Two cats", true)).await;
    assert_eq!((shown(tofu.profile("mochi").await.unwrap()).3, shown(tofu.profile("mochi").await.unwrap()).4), (named.clone(), true));
    // That was for what it was called then.
    mochi.ok(page(block(Taking::Closed, "Three cats", 1))).await;
    assert_eq!(shown(tofu.profile("mochi").await.unwrap()).3, None);
    mochi.ok(page(block(Taking::Closed, "Two cats", 1))).await;
    luna.ok(agree("Two cats", false)).await;
    assert_eq!(shown(tofu.profile("mochi").await.unwrap()).3, None);

    // Those who wait for it are told when it opens, once until they have seen it.
    assert_eq!(mochi.no(Action::CommissionWait { account: mochi.id, on: true }).await, Code::BadRequest);
    tofu.ok(Action::CommissionWait { account: mochi.id, on: true }).await;
    assert!(tofu.profile("mochi").await.unwrap().waiting && !luna.profile("mochi").await.unwrap().waiting);
    for taking in [Taking::Open, Taking::Open, Taking::Waitlist, Taking::Open] {
        mochi.ok(page(block(taking, "Two cats", 0))).await;
    }
    let told = tofu.activity().await;
    assert_eq!(told.iter().map(|one| (one.what, one.by.account)).collect::<Vec<_>>(), [(Happened::Open, mochi.id)]);
    assert!(luna.activity().await.is_empty());
    tofu.ok(Action::ActivitySeen { n: told[0].n }).await;
    mochi.ok(page(block(Taking::Closed, "Two cats", 0))).await;
    mochi.ok(page(block(Taking::Open, "Two cats", 0))).await;
    let again = tofu.activity().await;
    assert!(again.len() == 1 && again[0].n > told[0].n);
    tofu.ok(Action::CommissionWait { account: mochi.id, on: false }).await;
    assert!(!tofu.profile("mochi").await.unwrap().waiting);

    // What makes no sense.
    let PageBlock::Commissions { title, side, taking, note, stages, offers, jobs } = block(Taking::Open, "Two cats", 0) else { panic!() };
    let of = |offers: Vec<Offer>, stages: Vec<String>, jobs: Vec<Commission>| page(PageBlock::Commissions { title: title.clone(), side, taking, note: note.clone(), stages, offers, jobs });
    assert_eq!(mochi.no(of(vec![Offer { free: 4, ..offers[0].clone() }], stages.clone(), vec![])).await, Code::BadRequest);
    assert_eq!(mochi.no(of(vec![Offer { price: " ".into(), ..offers[0].clone() }], stages.clone(), vec![])).await, Code::BadRequest);
    assert_eq!(mochi.no(of(vec![], stages.clone(), vec![Commission { stage: 2, ..jobs[0].clone() }])).await, Code::BadRequest);
    assert_eq!(mochi.no(of(vec![], stages.clone(), vec![jobs[0].clone(), jobs[0].clone()])).await, Code::BadRequest);
    assert_eq!(mochi.no(of(vec![offers[0].clone(); MAX_OFFERS + 1], stages.clone(), vec![])).await, Code::TooLarge);
}
