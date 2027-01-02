//! Videos, views and stories, and what tries to get round them.
#![allow(clippy::unwrap_used)]
mod common;

use common::{Live, Server, part, png, server, server_with, upload};
use purrlor_protocol::*;
use reqwest::StatusCode;
use sqlx::PgPool;

struct Cat {
    id: Id,
    token: String,
    live: Live,
}

impl Cat {
    async fn new(server: &Server, name: &str) -> Self {
        let token = server.sign_up(name).await;
        let (live, frames) = server.hello(&token, &[], 0).await;
        let FromServer::Snapshot { state: Snapshot::Account { account, .. }, .. } = &frames[0] else { panic!("{frames:?}") };
        Self { id: account.id, token, live }
    }

    async fn ok(&mut self, action: Action) {
        let what = format!("{action:?}");
        self.live.act(action).await.unwrap_or_else(|code| panic!("{what}: {code:?}"));
    }

    async fn no(&mut self, action: Action) -> Code {
        let what = format!("{action:?}");
        self.live.act(action).await.err().unwrap_or_else(|| panic!("{what} worked"))
    }

    async fn page(&mut self, query: Query) -> (Vec<Post>, bool, Addresses) {
        match self.live.get(query).await.unwrap() {
            Answer::Feed { posts, more, files, .. } => (posts, more, files),
            other => panic!("{other:?}"),
        }
    }

    async fn titles(&mut self, query: Query) -> Vec<String> {
        self.page(query).await.0.into_iter().map(|post| post.video.expect("a video").title).collect()
    }

    async fn one(&mut self, post: Id) -> Result<Post, Code> {
        match self.live.get(Query::Post { post }).await? {
            Answer::Post { post, .. } => Ok(*post),
            other => panic!("{other:?}"),
        }
    }

    async fn stories(&mut self, home: bool) -> (Vec<StoriesOf>, Addresses) {
        match self.live.get(Query::Stories { home }).await.unwrap() {
            Answer::Stories { people, files, .. } => (people, files),
            other => panic!("{other:?}"),
        }
    }

    /// Every story in the row, as whose and what it says.
    async fn told(&mut self, home: bool) -> Vec<(Id, Vec<String>)> {
        self.stories(home).await.0.into_iter().map(|of| (of.by.account, of.stories.into_iter().map(|story| story.text).collect())).collect()
    }
}

fn feed(feed: Feed) -> Query {
    Query::Feed { feed, before: None, files: false, videos: false, mine: false }
}

fn videos_of(cat: Id) -> Query {
    Query::Feed { feed: Feed::Person(cat), before: None, files: false, videos: true, mine: false }
}

fn search(text: &str) -> Query {
    Query::Videos { text: text.into(), before: None }
}

/// A WebM as far as the server looks: it begins as one. Different for each number.
fn webm(number: u8, size: usize) -> Vec<u8> {
    let mut bytes = b"\x1a\x45\xdf\xa3\x9fB\x82\x84webm".to_vec();
    bytes.resize(size.max(32), number);
    bytes
}

struct Clip {
    video: File,
    thumbnail: File,
}

async fn clip(server: &Server, cat: &Cat, number: u8) -> Clip {
    Clip { video: upload(server, &cat.token, &webm(number, 1000)).await, thumbnail: upload(server, &cat.token, &png(64, 36, number)).await }
}

fn video(post: Id, audience: Audience, title: &str, clip: &Clip) -> Action {
    let video = Video { title: title.into(), duration: 10, thumbnail: clip.thumbnail.clone(), views: 999 };
    Action::PostCreate { post, audience, text: format!("about {title}"), files: vec![clip.video.clone()], repost: None, video: Some(Box::new(video)), nsfw: false, warning: String::new() }
}

async fn publish(server: &Server, cat: &mut Cat, audience: Audience, title: &str, number: u8) -> (Id, Clip) {
    let (post, clip) = (Id::new(), clip(server, cat, number).await);
    cat.ok(video(post, audience, title, &clip)).await;
    (post, clip)
}

struct Den {
    server: Server,
    space: Id,
    /// Who publishes. Owns the Space.
    mochi: Cat,
    /// In the Space, follows nobody.
    luna: Cat,
    /// Follows mochi, in no Space.
    tofu: Cat,
}

async fn den_with(server: Server) -> Den {
    let (mut mochi, mut luna, mut tofu) = (Cat::new(&server, "mochi").await, Cat::new(&server, "luna").await, Cat::new(&server, "tofu").await);
    let (space, _) = mochi.live.space().await;
    luna.ok(Action::SpaceJoin { space, invite: None, server: None }).await;
    tofu.ok(Action::FollowPerson { account: mochi.id, following: true }).await;
    Den { server, space, mochi, luna, tofu }
}

async fn den(db: PgPool) -> Den {
    den_with(server(db).await).await
}

/// The lists on a page that is on name only the videos that anyone may see, and those come along with their pictures.
#[sqlx::test]
async fn visitors_see_the_public_videos_listed_on_a_page(db: PgPool) {
    let Den { server, mut mochi, mut luna, .. } = den(db).await;
    let (open, clip) = publish(&server, &mut mochi, Audience::Public, "nap", 1).await;
    let (close, _) = publish(&server, &mut mochi, Audience::Followers, "secret nap", 2).await;
    let (other, _) = publish(&server, &mut luna, Audience::Public, "not mochi's", 3).await;
    let list = |title: &str, posts: Vec<Id>| VideoList { title: title.into(), posts };
    let page = Page(vec![PageBlock::Videos { title: String::new(), side: Side::Left, lists: vec![list("Naps", vec![close, open]), list("Secrets", vec![close])] }]);
    mochi.ok(Action::ProfileChange { display: None, bio: None, color: None, avatar: None, banner: None, page: Some(page), style: None, plain: false }).await;
    let (status, _) = server.call(reqwest::Method::PUT, "public-page", &mochi.token, serde_json::json!({ "on": true })).await;
    assert!(status.is_success());
    let visit = async || server.http.get(format!("http://{}/api/v1/public/profiles/mochi", server.address)).send().await.unwrap().text().await.unwrap();
    let body = visit().await;
    assert!(!body.contains(&close.to_string()) && !body.contains("ecret") && !body.contains(&other.to_string()), "{body}");
    let shown: PublicProfile = serde_json::from_str(&body).unwrap();
    assert!(matches!(&shown.profile.page.0[..], [PageBlock::Videos { lists, .. }] if *lists == [list("Naps", vec![open])]), "{body}");
    assert_eq!(shown.videos.iter().map(|post| (post.id, post.video.as_ref().unwrap().title.as_str())).collect::<Vec<_>>(), [(open, "nap")]);
    let picture = shown.files.addresses.iter().find(|address| address.media == clip.thumbnail.media).unwrap();
    assert!(server.fetch(&picture.media, &picture.query).await.status().is_success());
    // It goes with the video.
    mochi.ok(Action::PostDelete { post: open }).await;
    let shown: PublicProfile = serde_json::from_str(&visit().await).unwrap();
    assert!(shown.videos.is_empty() && matches!(&shown.profile.page.0[..], [PageBlock::Videos { lists, .. }] if lists.is_empty()));
}

#[sqlx::test]
async fn each_audience_sees_its_videos_and_no_others(db: PgPool) {
    let Den { server, space, mut mochi, mut luna, mut tofu } = den(db).await;
    luna.ok(Action::FollowSpace { space, following: true, server: None }).await;
    let author = mochi.id;
    // Who sees it: the author, a member who follows the Space, a follower who isn't a member.
    let audiences = [(Audience::Public, [true, true, true]), (Audience::Followers, [true, false, true]), (Audience::Space(space), [true, true, false]), (Audience::OnlyMe, [true, false, false])];
    for (at, (audience, sees)) in audiences.into_iter().enumerate() {
        let title = format!("kitten{at}");
        let (post, clip) = publish(&server, &mut mochi, audience, &title, at as u8 + 1).await;
        let public = audience == Audience::Public;
        for (at, (cat, sees)) in [&mut mochi, &mut luna, &mut tofu].into_iter().zip(sees).enumerate() {
            let who = format!("{at} and {audience}");
            let there = |titles: Vec<String>| titles.contains(&title);
            assert_eq!(there(cat.titles(feed(Feed::Watch)).await), public, "{who}: watch");
            // Luna follows the Space and tofu the person, so each has what they can see of those.
            let followed = [sees, sees && audience != Audience::Followers && audience != Audience::OnlyMe && (public || audience == Audience::Space(space)) && !public, sees][at];
            assert_eq!(there(cat.titles(feed(Feed::WatchFollowing)).await), followed, "{who}: following");
            assert_eq!(there(cat.titles(videos_of(author)).await), sees, "{who}: their videos");
            assert_eq!(there(cat.titles(search(&title)).await), public, "{who}: search by title");
            assert_eq!(there(cat.titles(search("about mochi")).await), public, "{who}: search by description and name");
            assert_eq!(cat.one(post).await.is_ok(), sees, "{who}: its page");
            assert_eq!(cat.live.address(&clip.video.media).await.is_some(), sees, "{who}: the video");
            assert_eq!(cat.live.address(&clip.thumbnail.media).await.is_some(), sees, "{who}: its picture");
            assert_eq!(cat.live.act(Action::PostView { post }).await.err(), (!sees).then_some(Code::NotFound), "{who}: a view");
        }
        let shown = mochi.one(post).await.unwrap();
        assert_eq!(shown.video.map(|video| (video.title, video.duration, video.views)), Some((title, 10, sees.iter().filter(|sees| **sees).count() as i64)));
    }
    // An address made while they could see it gets nothing once they can't.
    let (post, clip) = publish(&server, &mut mochi, Audience::Public, "soon hidden", 9).await;
    let (video, picture) = (luna.live.address(&clip.video.media).await.unwrap(), luna.live.address(&clip.thumbnail.media).await.unwrap());
    assert_eq!(server.fetch(&clip.video.media, &video).await.status(), StatusCode::OK);
    mochi.ok(Action::PostAudience { post, audience: Audience::OnlyMe }).await;
    assert_eq!(server.fetch(&clip.video.media, &video).await.status(), StatusCode::NOT_FOUND);
    assert_eq!(server.fetch(&clip.thumbnail.media, &picture).await.status(), StatusCode::NOT_FOUND);
    // And an ordinary post is in none of the lists of videos.
    let plain = Action::PostCreate { post: Id::new(), audience: Audience::Public, text: "kitten words".into(), files: vec![], repost: None, video: None, nsfw: false, warning: String::new() };
    mochi.ok(plain).await;
    for query in [feed(Feed::Watch), feed(Feed::WatchFollowing), videos_of(author), search("kitten")] {
        assert!(mochi.page(query).await.0.iter().all(|post| post.video.is_some()));
    }
    assert_eq!(luna.live.get(search("  ")).await, Err(Code::BadRequest));
    assert_eq!(luna.live.get(search("!!")).await, Err(Code::BadRequest));
}

/// The page itself asks who may see what, so a list that didn't would give nothing away: it would fill with places that
/// show nothing.
#[sqlx::test]
async fn what_one_may_not_see_takes_no_place_on_a_page(db: PgPool) {
    let Den { server, mut mochi, mut tofu, .. } = den(db).await;
    let author = mochi.id;
    let (_, clip) = publish(&server, &mut mochi, Audience::Public, "the old one", 1).await;
    for at in 0..25 {
        mochi.ok(video(Id::new(), Audience::OnlyMe, &format!("hidden {at}"), &clip)).await;
    }
    for query in [videos_of(author), feed(Feed::WatchFollowing)] {
        assert_eq!(tofu.titles(query).await, ["the old one"]);
    }
}

#[sqlx::test]
async fn a_video_is_checked(db: PgPool) {
    let Den { server, mut mochi, mut luna, .. } = den(db).await;
    let good = clip(&server, &mochi, 1).await;
    let part = |title: &str, duration, thumbnail: &File| Some(Box::new(Video { title: title.into(), duration, thumbnail: thumbnail.clone(), views: 0 }));
    let make = |files: Vec<File>, repost, video| Action::PostCreate { post: Id::new(), audience: Audience::Public, text: String::new(), files, repost, video, nsfw: false, warning: String::new() };
    let fine = || part("Naps", 10, &good.thumbnail);
    let picture = upload(&server, &mochi.token, &png(30, 30, 7)).await;
    let words = upload(&server, &mochi.token, b"only words").await;
    let second = upload(&server, &mochi.token, &webm(2, 100)).await;
    let original = Id::new();
    mochi.ok(Action::PostCreate { post: original, audience: Audience::Public, text: "hi".into(), files: vec![], repost: None, video: None, nsfw: false, warning: String::new() }).await;
    let one = || vec![good.video.clone()];
    for (what, action, code) in [
        ("no file", make(vec![], None, fine()), Code::BadRequest),
        ("two files", make(vec![good.video.clone(), second.clone()], None, fine()), Code::BadRequest),
        ("a picture", make(vec![picture.clone()], None, fine()), Code::BadRequest),
        ("not media", make(vec![words.clone()], None, fine()), Code::BadRequest),
        ("no title", make(one(), None, part(" ", 10, &good.thumbnail)), Code::BadRequest),
        ("a title of two lines", make(one(), None, part("a\nb", 10, &good.thumbnail)), Code::BadRequest),
        ("a long title", make(one(), None, part(&"x".repeat(MAX_TITLE + 1), 10, &good.thumbnail)), Code::TooLarge),
        ("no length", make(one(), None, part("Naps", 0, &good.thumbnail)), Code::BadRequest),
        ("endless", make(one(), None, part("Naps", u32::MAX, &good.thumbnail)), Code::BadRequest),
        ("a video for a picture", make(one(), None, part("Naps", 10, &second)), Code::BadRequest),
        ("words for a picture", make(one(), None, part("Naps", 10, &words)), Code::BadRequest),
        ("a repost", make(one(), Some(original), fine()), Code::BadRequest),
    ] {
        assert_eq!(mochi.no(action).await, code, "{what}");
    }
    // What isn't theirs and they can't see is no file to them, as video or as picture.
    let theirs = clip(&server, &luna, 3).await;
    assert_eq!(mochi.no(make(vec![theirs.video.clone()], None, fine())).await, Code::NotFound);
    assert_eq!(mochi.no(make(one(), None, part("Naps", 10, &theirs.thumbnail))).await, Code::NotFound);
    mochi.ok(make(one(), None, fine())).await;
    assert_eq!(mochi.titles(feed(Feed::Watch)).await, ["Naps"]);

    let (post, _) = publish(&server, &mut mochi, Audience::Public, "Sent twice", 4).await;
    let again = mochi.one(post).await.unwrap();
    mochi.ok(video(post, Audience::Public, "Sent twice", &Clip { video: again.files[0].clone(), thumbnail: again.video.unwrap().thumbnail })).await;
    assert_eq!(mochi.titles(feed(Feed::Watch)).await, ["Sent twice", "Naps"]);
    // As many as one may have, and no more.
    sqlx::query("insert into posts (id, account, n, at, audience, text, title, duration) select gen_random_uuid(), $1, -at, at, 'only_me', '', 'old', 1 from generate_series(1, $2) at")
        .bind(mochi.id.0).bind(MAX_VIDEOS - 2).execute(&server.db).await.unwrap();
    assert_eq!(mochi.no(make(one(), None, fine())).await, Code::TooLarge);
    // Unless an admin allows more.
    sqlx::query("update accounts set admin = true where id = $1").bind(mochi.id.0).execute(&server.db).await.unwrap();
    let set = server.http.patch(format!("http://{}/api/v1/admin/settings", server.address)).bearer_auth(&mochi.token).json(&serde_json::json!({ "videos_most": MAX_VIDEOS + 1 })).send().await.unwrap();
    assert!(set.status().is_success());
    mochi.ok(make(one(), None, fine())).await;
    assert_eq!(mochi.no(make(one(), None, fine())).await, Code::TooLarge);
    let comment = Action::PostCreate { post: Id::new(), audience: Audience::Public, text: "posts still go".into(), files: vec![], repost: None, video: None, nsfw: false, warning: String::new() };
    mochi.ok(comment).await;
    luna.ok(make(vec![theirs.video.clone()], None, part("Luna's", 10, &theirs.thumbnail))).await;
}

#[sqlx::test]
async fn only_a_video_post_may_be_large(db: PgPool) {
    const SMALL: usize = 20_000;
    let server = server_with(db, |config| (config.limits.upload, config.limits.video) = (SMALL as u64, 3 * SMALL as u64)).await;
    let Den { server, space, mut mochi, .. } = den_with(server).await;
    let send = async |token: &str, bytes: Vec<u8>| part(&server, token, &format!("upload={}&size={}", Id::new(), bytes.len()), bytes).await;
    assert_eq!(send(&mochi.token, webm(1, 3 * SMALL + 1)).await.0, StatusCode::PAYLOAD_TOO_LARGE);
    let mut picture = png(30, 30, 1);
    picture.resize(SMALL + 1, 0);
    assert_eq!(send(&mochi.token, picture).await.0, StatusCode::PAYLOAD_TOO_LARGE, "not a video");
    assert_eq!(send(&mochi.token, vec![b'x'; SMALL + 1]).await.0, StatusCode::PAYLOAD_TOO_LARGE, "not a video");
    // Its first part says what it is, so the rest of something else isn't taken either.
    let name = format!("upload={}&size={}", Id::new(), 2 * SMALL);
    assert_eq!(part(&server, &mochi.token, &name, vec![b'x'; SMALL]).await.0, StatusCode::PAYLOAD_TOO_LARGE);
    let (status, file) = send(&mochi.token, webm(2, 2 * SMALL)).await;
    assert_eq!(status, StatusCode::OK, "{file}");
    let file: File = serde_json::from_value(file).unwrap();
    let thumbnail = upload(&server, &mochi.token, &png(30, 30, 2)).await;
    // It is a video's file and nothing else's.
    let (_, channel) = mochi.live.space().await;
    let as_post = Action::PostCreate { post: Id::new(), audience: Audience::Public, text: String::new(), files: vec![file.clone()], repost: None, video: None, nsfw: false, warning: String::new() };
    assert_eq!(mochi.no(as_post).await, Code::TooLarge);
    assert_eq!(mochi.no(Action::StoryCreate { story: Id::new(), text: String::new(), file: Some(Box::new(file.clone())) }).await, Code::TooLarge);
    let post = Id::new();
    mochi.ok(video(post, Audience::Public, "Long", &Clip { video: file.clone(), thumbnail })).await;
    assert_eq!(mochi.no(Action::CommentCreate { post, comment: Id::new(), text: "look".into(), reply: None, files: vec![file.clone()] }).await, Code::TooLarge);
    let other = mochi.live.space().await;
    let _ = (space, channel);
    assert_eq!(mochi.live.attach(other.0, other.1, "look", vec![file]).await, Err(Code::TooLarge));
}

#[sqlx::test]
async fn a_video_is_changed_by_its_author_alone(db: PgPool) {
    let Den { server, mut mochi, mut luna, .. } = den(db).await;
    let (post, clip) = publish(&server, &mut mochi, Audience::Public, "Before", 1).await;
    // Past the day in which an upload is one's own to open.
    sqlx::query("delete from uploads").execute(&server.db).await.unwrap();
    let new = upload(&server, &mochi.token, &png(64, 36, 90)).await;
    let change = |title: Option<&str>, thumbnail: Option<&File>| Action::PostEdit { post, text: "about Before".into(), video: Some(Box::new(VideoChange { title: title.map(Into::into), thumbnail: thumbnail.cloned() })) };
    assert_eq!(luna.no(change(Some("Mine now"), None)).await, Code::Forbidden);
    assert_eq!(mochi.no(change(Some(""), None)).await, Code::BadRequest);
    assert_eq!(mochi.no(change(None, Some(&clip.video))).await, Code::BadRequest);
    // An edit that says nothing of the video leaves it.
    mochi.ok(Action::PostEdit { post, text: "new words".into(), video: None }).await;
    assert_eq!(mochi.one(post).await.unwrap().video.unwrap().title, "Before");
    mochi.ok(change(Some("After"), Some(&new))).await;
    let shown = mochi.one(post).await.unwrap();
    let kept = shown.video.unwrap();
    assert_eq!((shown.text.as_str(), shown.edited, kept.title.as_str(), kept.thumbnail.media.as_str(), kept.duration), ("about Before", true, "After", new.media.as_str(), 10));
    assert!(luna.live.address(&new.media).await.is_some());
    assert!(luna.live.address(&clip.thumbnail.media).await.is_none(), "the old picture is gone");
    assert_eq!(server.stored().await, 2);
    assert_eq!(mochi.titles(search("after")).await, ["After"]);
    assert!(mochi.titles(search("before words")).await.is_empty() && !mochi.titles(search("before")).await.is_empty(), "found by what it says now");
    // Something that isn't a video has no title to change.
    let plain = Id::new();
    mochi.ok(Action::PostCreate { post: plain, audience: Audience::Public, text: "hi".into(), files: vec![], repost: None, video: None, nsfw: false, warning: String::new() }).await;
    assert_eq!(mochi.no(Action::PostEdit { post: plain, text: "hi".into(), video: Some(Box::new(VideoChange { title: Some("A video".into()), thumbnail: None })) }).await, Code::BadRequest);
    mochi.ok(Action::PostDelete { post }).await;
    assert_eq!(server.stored().await, 0, "the video and its picture went with it");
    assert!(mochi.titles(feed(Feed::Watch)).await.is_empty());
    mochi.ok(video(post, Audience::Public, "Late", &Clip { video: clip.video.clone(), thumbnail: new })).await;
    assert!(mochi.titles(feed(Feed::Watch)).await.is_empty(), "a late resend brings nothing back");
}

#[sqlx::test]
async fn a_view_is_counted_once_a_day_and_none_is_lost(db: PgPool) {
    let Den { server, mut mochi, mut luna, .. } = den(db).await;
    let (post, _) = publish(&server, &mut mochi, Audience::Public, "Naps", 1).await;
    let views = async |cat: &mut Cat| cat.one(post).await.unwrap().video.unwrap().views;
    assert_eq!(views(&mut luna).await, 0, "looking at it isn't watching it");
    for _ in 0..3 {
        luna.ok(Action::PostView { post }).await;
    }
    assert_eq!(views(&mut luna).await, 1);
    // The next day.
    sqlx::query("update post_views set day = day - 1").execute(&server.db).await.unwrap();
    server.app.tidy().await.unwrap();
    let kept: i64 = sqlx::query_scalar("select count(*) from post_views").fetch_one(&server.db).await.unwrap();
    assert_eq!(kept, 0, "who watched what is kept for the day and no longer");
    luna.ok(Action::PostView { post }).await;
    luna.ok(Action::PostView { post }).await;
    assert_eq!(views(&mut luna).await, 2);
    // All at once.
    let mut cats = Vec::new();
    for at in 0..6 {
        cats.push(Cat::new(&server, &format!("kit{at}")).await);
    }
    let all: Vec<_> = cats.into_iter().map(|mut cat| tokio::spawn(async move {
        for _ in 0..5 {
            cat.ok(Action::PostView { post }).await;
        }
    })).collect();
    for each in all {
        each.await.unwrap();
    }
    assert_eq!(views(&mut luna).await, 8);
    let plain = Id::new();
    mochi.ok(Action::PostCreate { post: plain, audience: Audience::Public, text: "hi".into(), files: vec![], repost: None, video: None, nsfw: false, warning: String::new() }).await;
    assert_eq!(luna.no(Action::PostView { post: plain }).await, Code::BadRequest);
    assert_eq!(luna.no(Action::PostView { post: Id::new() }).await, Code::NotFound);
}

async fn watched(live: &mut Live) -> (Feed, i64) {
    loop {
        if let FromServer::Now { feed: Some(feed), .. } = live.next().await {
            return feed;
        }
    }
}

#[sqlx::test]
async fn new_videos_are_told_to_who_watches(db: PgPool) {
    let Den { server, mut mochi, mut luna, mut tofu, .. } = den(db).await;
    luna.live.send(FromApp::Watch { feed: Some(Feed::Watch), after: i64::MAX - 1 }).await;
    tofu.live.send(FromApp::Watch { feed: Some(Feed::WatchFollowing), after: i64::MAX - 1 }).await;
    for cat in [&mut luna, &mut tofu] {
        cat.live.send(FromApp::Ping).await;
        while !matches!(cat.live.next().await, FromServer::Pong) {}
    }
    mochi.ok(Action::PostCreate { post: Id::new(), audience: Audience::Public, text: "words".into(), files: vec![], repost: None, video: None, nsfw: false, warning: String::new() }).await;
    luna.live.quiet().await;
    tofu.live.quiet().await;
    publish(&server, &mut mochi, Audience::Followers, "for followers", 1).await;
    assert_eq!(watched(&mut tofu.live).await, (Feed::WatchFollowing, 1));
    luna.live.quiet().await;
    publish(&server, &mut mochi, Audience::Public, "for all", 2).await;
    assert_eq!(watched(&mut luna.live).await, (Feed::Watch, 1));
    assert_eq!(watched(&mut tofu.live).await, (Feed::WatchFollowing, 2));
    // Also when it is asked about afterwards.
    let mut late = server.hello(&luna.token, &[], 1).await.0;
    late.send(FromApp::Watch { feed: Some(Feed::Watch), after: 0 }).await;
    assert_eq!(watched(&mut late).await, (Feed::Watch, 1));
}

/// Videos published while others page through them turn up once each.
#[sqlx::test]
async fn pages_of_videos_miss_and_repeat_nothing(db: PgPool) {
    const EACH: usize = 25;
    let Den { server, mochi, mut luna, mut tofu, .. } = den(db).await;
    tofu.ok(Action::FollowPerson { account: luna.id, following: true }).await;
    let mut posting = Vec::new();
    for (number, mut cat) in [mochi, Cat::new(&server, "ada").await].into_iter().enumerate() {
        let clip = clip(&server, &cat, number as u8 + 1).await;
        posting.push(tokio::spawn(async move {
            for at in 0..EACH {
                cat.ok(video(Id::new(), Audience::Public, &format!("{number}-{at}"), &clip)).await;
            }
        }));
    }
    for each in posting {
        for query in [Feed::Watch, Feed::WatchFollowing] {
            let (mut before, mut last) = (None, i64::MAX);
            loop {
                let (posts, more, _) = luna.page(Query::Feed { feed: query, before, files: false, videos: false, mine: false }).await;
                for post in &posts {
                    assert!(post.n < last);
                    last = post.n;
                }
                before = posts.last().map(|post| post.n);
                if !more { break }
            }
        }
        each.await.unwrap();
    }
    let (mut titles, mut before) = (Vec::new(), None);
    loop {
        let (posts, more, _) = luna.page(Query::Videos { text: "about".into(), before }).await;
        before = posts.last().map(|post| post.n);
        titles.extend(posts.into_iter().map(|post| post.video.unwrap().title));
        if !more { break }
    }
    titles.sort_unstable();
    titles.dedup();
    assert_eq!(titles.len(), 2 * EACH);
}

const DAY: i64 = 86_400_000;

async fn age(server: &Server, story: Id, by: i64) {
    sqlx::query("update stories set at = at - $2 where id = $1").bind(story.0).bind(by).execute(&server.db).await.unwrap();
}

fn tell(story: Id, text: &str, file: Option<&File>) -> Action {
    Action::StoryCreate { story, text: text.into(), file: file.cloned().map(Box::new) }
}

#[sqlx::test]
async fn a_row_of_stories_is_in_order_and_remembers_what_was_seen(db: PgPool) {
    let Den { server: _server, mut mochi, mut luna, mut tofu, .. } = den(db).await;
    let ids = [Id::new(), Id::new(), Id::new(), Id::new()];
    mochi.ok(tell(ids[0], "mochi 1", None)).await;
    mochi.ok(tell(ids[1], "mochi 2", None)).await;
    luna.ok(tell(ids[2], "luna", None)).await;
    tofu.ok(tell(ids[3], "tofu", None)).await;
    let (mochis, tofus) = (vec!["mochi 1".to_owned(), "mochi 2".to_owned()], vec!["tofu".to_owned()]);
    // Their own first, then who they follow. Everyone's row has all, newest first.
    assert_eq!(tofu.told(true).await, [(tofu.id, tofus.clone()), (mochi.id, mochis.clone())]);
    assert_eq!(tofu.told(false).await, [(tofu.id, tofus.clone()), (luna.id, vec!["luna".into()]), (mochi.id, mochis.clone())]);
    // Seen ones go last, on every device, once all of a person's are.
    tofu.ok(Action::StorySeen { story: ids[2] }).await;
    tofu.ok(Action::StorySeen { story: ids[2] }).await;
    tofu.ok(Action::StorySeen { story: ids[0] }).await;
    assert_eq!(tofu.told(false).await.iter().map(|(by, _)| *by).collect::<Vec<_>>(), [tofu.id, mochi.id, luna.id]);
    let (people, _) = tofu.stories(false).await;
    assert_eq!(people[1].stories.iter().map(|story| story.seen).collect::<Vec<_>>(), [true, false]);
    assert!(people[1].stories.iter().all(|story| story.seconds > 86_000 && story.seconds <= 86_400));
    // Nobody else's marks show.
    assert!(mochi.stories(false).await.0.iter().flat_map(|of| &of.stories).all(|story| !story.seen));
    tofu.ok(Action::StorySeen { story: Id::new() }).await;
}

#[sqlx::test]
async fn a_story_is_gone_after_a_day_by_every_way_in(db: PgPool) {
    let Den { server, mut mochi, mut luna, .. } = den(db).await;
    let (story, words) = (Id::new(), Id::new());
    let file = upload(&server, &mochi.token, &png(40, 30, 1)).await;
    mochi.ok(tell(story, "up", Some(&file))).await;
    mochi.ok(tell(words, "words", None)).await;
    let (people, files) = luna.stories(false).await;
    assert_eq!(people[0].stories[0].file.as_ref().map(|file| file.media.as_str()), Some(file.media.as_str()));
    let theirs = files.addresses.iter().find(|address| address.media == file.media).unwrap().query.clone();
    let own = mochi.live.address(&file.media).await.unwrap();
    for address in [&theirs, &own] {
        assert_eq!(server.fetch(&file.media, address).await.status(), StatusCode::OK);
    }
    // A day later, and nothing has been cleared away yet.
    age(&server, story, DAY).await;
    age(&server, words, DAY).await;
    for cat in [&mut mochi, &mut luna] {
        assert!(cat.told(false).await.is_empty() && cat.told(true).await.is_empty());
        assert!(cat.live.address(&file.media).await.is_none());
    }
    for address in [&theirs, &own] {
        assert_eq!(server.fetch(&file.media, address).await.status(), StatusCode::NOT_FOUND);
    }
    luna.ok(Action::StorySeen { story }).await;
    let marks: i64 = sqlx::query_scalar("select count(*) from stories_seen").fetch_one(&server.db).await.unwrap();
    assert_eq!(marks, 0);
    // Sent again late, it isn't made anew: before it is cleared away, and after.
    mochi.ok(tell(words, "words", None)).await;
    assert!(luna.told(false).await.is_empty());
    server.app.tidy().await.unwrap();
    assert_eq!(server.stored().await, 0, "the file went with it");
    let left: i64 = sqlx::query_scalar("select count(*) from stories").fetch_one(&server.db).await.unwrap();
    assert_eq!(left, 0);
    mochi.ok(tell(words, "words", None)).await;
    mochi.ok(tell(story, "up", None)).await;
    assert!(luna.told(false).await.is_empty());
}

#[sqlx::test]
async fn a_story_is_checked_and_deleted_by_its_author_or_an_admin(db: PgPool) {
    let Den { server, mut mochi, mut luna, tofu, .. } = den(db).await;
    let story = Id::new();
    let words = upload(&server, &mochi.token, b"only words").await;
    let theirs = upload(&server, &luna.token, &png(20, 20, 3)).await;
    assert_eq!(mochi.no(tell(story, " ", None)).await, Code::BadRequest);
    assert_eq!(mochi.no(tell(story, &"x".repeat(MAX_STORY + 1), None)).await, Code::TooLarge);
    assert_eq!(mochi.no(tell(story, "", Some(&words))).await, Code::BadRequest);
    assert_eq!(mochi.no(tell(story, "", Some(&theirs))).await, Code::NotFound);
    let file = upload(&server, &mochi.token, &webm(1, 100)).await;
    mochi.ok(tell(story, "", Some(&file))).await;
    mochi.ok(tell(story, "", Some(&file))).await;
    assert_eq!(luna.no(tell(story, "taken", None)).await, Code::Conflict);
    assert_eq!(luna.told(false).await.len(), 1);
    luna.ok(Action::StorySeen { story }).await;
    assert_eq!(luna.no(Action::StoryDelete { story }).await, Code::Forbidden);
    let address = luna.live.address(&file.media).await.unwrap();
    mochi.ok(Action::StoryDelete { story }).await;
    mochi.ok(Action::StoryDelete { story }).await;
    assert_eq!(server.fetch(&file.media, &address).await.status(), StatusCode::NOT_FOUND);
    assert_eq!(server.stored().await, 2, "its file went with it, the others' stayed");
    mochi.ok(tell(story, "back again", None)).await;
    assert!(luna.told(false).await.is_empty(), "a late resend brings nothing back");

    let story = Id::new();
    mochi.ok(tell(story, "rude", None)).await;
    assert!(purrlor_server::make_admin(&server.db, "tofu", true).await.unwrap());
    let (mut admin, _) = server.hello(&tofu.token, &[], 0).await;
    admin.act(Action::StoryDelete { story }).await.unwrap();
    assert!(luna.told(false).await.is_empty());
    let noted: String = sqlx::query_scalar("select action from server_audit").fetch_one(&server.db).await.unwrap();
    assert_eq!(noted, "story.delete");

    for at in 0..MAX_STORIES {
        mochi.ok(tell(Id::new(), &at.to_string(), None)).await;
    }
    assert_eq!(mochi.no(tell(Id::new(), "one more", None)).await, Code::TooLarge);
}

#[sqlx::test]
async fn stories_have_a_pace(db: PgPool) {
    let server = server_with(db, |config| config.limits.stories = (0.001, 2.0)).await;
    let mut mochi = Cat::new(&server, "mochi").await;
    mochi.ok(tell(Id::new(), "1", None)).await;
    mochi.ok(tell(Id::new(), "2", None)).await;
    assert_eq!(mochi.no(tell(Id::new(), "3", None)).await, Code::SlowDown);
}

#[sqlx::test]
async fn a_page_has_lists_of_videos(db: PgPool) {
    let Den { server, space, mut mochi, mut luna, .. } = den(db).await;
    let (first, _) = publish(&server, &mut mochi, Audience::Public, "First", 1).await;
    let (second, _) = publish(&server, &mut mochi, Audience::OnlyMe, "Second", 2).await;
    let (theirs, _) = publish(&server, &mut luna, Audience::Public, "Theirs", 3).await;
    let plain = Id::new();
    mochi.ok(Action::PostCreate { post: plain, audience: Audience::Space(space), text: "no video".into(), files: vec![], repost: None, video: None, nsfw: false, warning: String::new() }).await;
    let page = |lists| Action::ProfileChange { display: None, bio: None, color: None, avatar: None, banner: None, page: Some(Page(vec![PageBlock::Videos { title: "Films".into(), side: Side::Right, lists }])), style: None, plain: false };
    let all = vec![first, second, theirs, plain, Id::new()];
    mochi.ok(page(vec![VideoList { title: "Naps".into(), posts: all.clone() }])).await;
    let (account, list) = (mochi.id, all.clone());
    let picked = async |cat: &mut Cat| match cat.live.get(Query::Picked { account, posts: list.clone() }).await.unwrap() {
        Answer::Feed { posts, .. } => posts.into_iter().map(|post| post.id).collect::<Vec<_>>(),
        other => panic!("{other:?}"),
    };
    // Only videos, only the owner's, and only what each may see.
    assert_eq!((picked(&mut mochi).await, picked(&mut luna).await), (vec![second, first], vec![first]));
    assert_eq!(mochi.live.act(page(vec![VideoList::default()])).await, Err(Code::BadRequest));
    assert_eq!(mochi.live.act(page(vec![VideoList { title: String::new(), posts: vec![first; MAX_LISTED + 1] }])).await, Err(Code::TooLarge));
}
