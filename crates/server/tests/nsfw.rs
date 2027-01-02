//! What is not safe for work, by whose word, and posts that moderators hide.
#![allow(clippy::unwrap_used)]
mod common;

use common::{Server, peers::*, png, server, upload};
use purrlor_protocol::*;
use sqlx::PgPool;

struct Den {
    server: Server,
    space: Id,
    channel: Id,
    /// Whose Space it is.
    mochi: Cat,
    /// May delete others' messages there.
    luna: Cat,
    /// A member.
    tofu: Cat,
    /// The server's admin, in no Space.
    momo: Cat,
}

async fn den(db: PgPool) -> Den {
    let server = server(db).await;
    let (mut mochi, mut luna, mut tofu) = (Cat::new(&server, "mochi").await, Cat::new(&server, "luna").await, Cat::new(&server, "tofu").await);
    let mut momo = Cat::new(&server, "momo").await;
    assert!(purrlor_server::make_admin(&server.db, "momo", true).await.unwrap());
    momo.back(&server).await;
    let (space, channel) = mochi.live.space().await;
    for cat in [&mut luna, &mut tofu] {
        cat.ok(Action::SpaceJoin { space, invite: None, server: None }).await;
    }
    let role = Id::new();
    mochi.ok(Action::RoleCreate { space, role, name: "Mod".into(), color: String::new(), can: [Permission::MessageDelete].into() }).await;
    mochi.ok(Action::MemberRole { space, account: luna.id, role, has: true }).await;
    Den { server, space, channel, mochi, luna, tofu, momo }
}

fn mark(about: Reported, nsfw: bool) -> Action {
    Action::NsfwMark { about, nsfw }
}

/// Marked, and by a moderator.
async fn marks(cat: &mut Cat, post: Id) -> (bool, bool) {
    let (post, _) = cat.one(post).await.unwrap();
    (post.nsfw, post.nsfw_forced)
}

async fn has(cat: &mut Cat, feed: Feed, post: Id) -> bool {
    cat.page(feed, None).await.iter().any(|there| there.id == post)
}

#[sqlx::test]
async fn an_author_marks_a_post_and_a_moderator_can_insist(db: PgPool) {
    let Den { server, space, mut mochi, mut luna, mut tofu, mut momo, .. } = den(db).await;
    // From the start, and changed later.
    let post = Id::new();
    tofu.ok(Action::PostCreate { post, audience: Audience::Public, text: "claws".into(), files: vec![], repost: None, video: None, nsfw: true, warning: String::new() }).await;
    assert_eq!(marks(&mut luna, post).await, (true, false));
    tofu.ok(mark(Reported::Post { post }, false)).await;
    assert_eq!(marks(&mut luna, post).await, (false, false));
    // Nobody else but the server's admin, for what is in no Space.
    for cat in [&mut mochi, &mut luna] {
        cat.no(mark(Reported::Post { post }, true), Code::Forbidden).await;
    }
    momo.ok(mark(Reported::Post { post }, true)).await;
    assert_eq!(marks(&mut tofu, post).await, (true, true));
    // The author can't take that back, also not by marking it first.
    tofu.no(mark(Reported::Post { post }, false), Code::Forbidden).await;
    momo.ok(mark(Reported::Post { post }, false)).await;
    assert_eq!(marks(&mut tofu, post).await, (false, false));
    momo.ok(mark(Reported::Post { post }, true)).await;
    tofu.ok(mark(Reported::Post { post }, true)).await;
    tofu.no(mark(Reported::Post { post }, false), Code::Forbidden).await;
    // Then the author's own stays when the moderator's goes, and is theirs to take back again.
    assert!(tofu.one(post).await.unwrap().0.nsfw_own);
    momo.ok(mark(Reported::Post { post }, false)).await;
    assert_eq!(marks(&mut tofu, post).await, (true, false));
    // A moderator insists on what its author has marked, twice as well as once.
    momo.ok(mark(Reported::Post { post }, true)).await;
    momo.ok(mark(Reported::Post { post }, true)).await;
    assert_eq!(marks(&mut tofu, post).await, (true, true));
    tofu.no(mark(Reported::Post { post }, false), Code::Forbidden).await;
    momo.ok(mark(Reported::Post { post }, false)).await;
    assert!(!tofu.one(post).await.unwrap().0.nsfw_own, "only said of what both have marked");
    tofu.ok(mark(Reported::Post { post }, false)).await;
    assert_eq!(marks(&mut tofu, post).await, (false, false));
    let noted: Vec<String> = sqlx::query_scalar("select action from server_audit order by id").fetch_all(&server.db).await.unwrap();
    assert_eq!(noted.iter().filter(|action| action.starts_with("post.")).collect::<Vec<_>>(), ["post.nsfw", "post.nsfw_off"].repeat(3));

    // In a Space it takes someone who may delete there. The server's admin doesn't even see it.
    let inside = tofu.post(Audience::Space(space), "more claws").await;
    momo.no(mark(Reported::Post { post: inside }, true), Code::NotFound).await;
    luna.ok(mark(Reported::Post { post: inside }, true)).await;
    assert_eq!(marks(&mut mochi, inside).await, (true, true));
    let Ok(Answer::Audit { lines, .. }) = mochi.live.get(Query::Audit { space, before: None }).await else { panic!() };
    assert!(lines.iter().any(|line| line.action == "post.nsfw" && line.by == luna.name));

    // A comment, by its author, the post's author and a moderator.
    let comment = Id::new();
    mochi.ok(Action::CommentCreate { post: inside, comment, text: "ow".into(), reply: None, files: vec![] }).await;
    let about = Reported::Comment { post: inside, comment };
    mochi.ok(mark(about, true)).await;
    tofu.ok(mark(about, true)).await;
    let (_, comments) = luna.one(inside).await.unwrap();
    assert_eq!((comments[0].nsfw, comments[0].nsfw_forced, comments[0].nsfw_own), (true, true, true));
    mochi.ok(mark(about, false)).await;
    let other = Id::new();
    luna.ok(Action::CommentCreate { post: inside, comment: other, text: "ow ow".into(), reply: None, files: vec![] }).await;
    let second = Reported::Comment { post: inside, comment: other };
    for (who, nsfw, is) in [(0, true, (true, false, false)), (1, true, (true, true, true)), (2, false, (true, false, false)), (1, false, (false, false, false))] {
        let who = [&mut luna, &mut mochi, &mut tofu].into_iter().nth(who).unwrap();
        who.ok(mark(second, nsfw)).await;
        let (_, comments) = who.one(inside).await.unwrap();
        let comment = comments.iter().find(|comment| comment.id == other).unwrap();
        assert_eq!((comment.nsfw, comment.nsfw_forced, comment.nsfw_own), is);
    }
    let elsewhere = Reported::Comment { post, comment };
    luna.no(mark(elsewhere, true), Code::NotFound).await;
    for about in [Reported::Story { story: post }, Reported::Person { account: tofu.id }, Reported::Unknown] {
        momo.no(mark(about, true), Code::BadRequest).await;
    }
}

#[sqlx::test]
async fn an_author_warns_in_their_own_words(db: PgPool) {
    let Den { server: _server, space, mut mochi, mut luna, mut tofu, mut momo, .. } = den(db).await;
    let warned = |post, audience, text: &str, warning: &str| Action::PostCreate { post, audience, text: text.into(), files: vec![], repost: None, video: None, nsfw: false, warning: warning.into() };
    async fn there(cat: &mut Cat, post: Id) -> (bool, String) {
        let (post, _) = cat.one(post).await.unwrap();
        (post.nsfw, post.warning)
    }
    let post = Id::new();
    tofu.ok(warned(post, Audience::Public, "eight legs, @luna", " spiders ")).await;
    // Marked too, for apps that don't know of warnings.
    assert_eq!(there(&mut luna, post).await, (true, "spiders".into()));
    // What luna hears of it says no more than the warning. Tofu hears of their own post as it is.
    assert_eq!(luna.activity().await.iter().map(|one| (one.what, one.text.as_str())).collect::<Vec<_>>(), [(Happened::Mention, "Content warning: spiders")]);
    luna.ok(Action::PostLike { post, liked: true }).await;
    assert_eq!(tofu.activity().await[0].text, "eight legs, @luna");
    let quote = Id::new();
    luna.ok(Action::PostCreate { post: quote, audience: Audience::Public, text: "a web of lies".into(), files: vec![], repost: Some(post), video: None, nsfw: false, warning: "lies".into() }).await;
    assert_eq!(tofu.activity().await[0].text, "Content warning: lies");
    assert_eq!(luna.one(quote).await.unwrap().0.original.map(|original| original.warning), Some("spiders".into()));

    // Only the author changes it. Without words the mark stays, and without the mark there are no words.
    mochi.no(Action::PostWarning { post, text: "nothing".into() }, Code::Forbidden).await;
    tofu.ok(Action::PostWarning { post, text: "spiders and webs".into() }).await;
    assert_eq!(there(&mut luna, post).await, (true, "spiders and webs".into()));
    tofu.ok(Action::PostWarning { post, text: String::new() }).await;
    assert_eq!(there(&mut luna, post).await, (true, String::new()));
    tofu.ok(Action::PostWarning { post, text: "spiders".into() }).await;
    // A moderator's mark on top of it, and off again.
    momo.ok(mark(Reported::Post { post }, true)).await;
    momo.ok(mark(Reported::Post { post }, false)).await;
    assert_eq!(there(&mut luna, post).await, (true, "spiders".into()));
    tofu.ok(mark(Reported::Post { post }, false)).await;
    assert_eq!(there(&mut luna, post).await, (false, String::new()));
    tofu.ok(Action::PostWarning { post, text: "spiders".into() }).await;
    assert_eq!(there(&mut luna, post).await, (true, "spiders".into()));

    tofu.no(Action::PostWarning { post, text: "x".repeat(MAX_WARNING + 1) }, Code::TooLarge).await;
    tofu.no(Action::PostWarning { post, text: "two\nlines".into() }, Code::BadRequest).await;
    tofu.no(warned(Id::new(), Audience::Public, "hi", &"x".repeat(MAX_WARNING + 1)), Code::TooLarge).await;
    // A Space's words go for it as well.
    mochi.ok(Action::SpaceWords { space, words: vec!["catnip".into()] }).await;
    assert_eq!(tofu.live.act(warned(Id::new(), Audience::Space(space), "hi", "Catnip!")).await.err(), Some(Code::BlockedWord));
}

#[sqlx::test]
async fn a_message_is_marked_in_the_log(db: PgPool) {
    let Den { server: _server, space, channel, mut mochi, mut luna, mut tofu, mut momo, .. } = den(db).await;
    let message = Id::new();
    tofu.ok(Action::MessageSend { space, channel, message, text: "claws".into(), reply: None, thread: None, poll: None, files: vec![], secret: None, nsfw: true }).await;
    let about = Reported::Message { space, channel, message };
    async fn there(cat: &mut Cat, space: Id, channel: Id, id: Id) -> (bool, bool) {
        let (_, _, messages) = cat.live.open(space, channel, 0).await;
        let marks = &messages.iter().find(|message| message.id == id).unwrap().marks;
        (marks.nsfw, marks.nsfw_forced)
    }
    assert_eq!(there(&mut mochi, space, channel, message).await, (true, false));
    tofu.ok(mark(about, false)).await;
    let (other, _) = mochi.live.say(space, channel, "paws").await;
    tofu.no(mark(Reported::Message { space, channel, message: other }, true), Code::Forbidden).await;
    luna.ok(mark(about, true)).await;
    tofu.no(mark(about, false), Code::Forbidden).await;
    // An edit doesn't take it away.
    tofu.ok(Action::MessageEdit { space, channel, message, text: "just paws".into(), secret: None }).await;
    assert_eq!(there(&mut mochi, space, channel, message).await, (true, true));
    momo.no(mark(about, true), Code::NotFound).await;
    luna.ok(mark(about, false)).await;
    assert_eq!(there(&mut mochi, space, channel, message).await, (false, false));
    // Insisting on what its author marked. That stays when the moderator's word goes, and is the author's again.
    tofu.ok(mark(about, true)).await;
    luna.ok(mark(about, true)).await;
    assert_eq!(there(&mut mochi, space, channel, message).await, (true, true));
    tofu.no(mark(about, false), Code::Forbidden).await;
    luna.ok(mark(about, false)).await;
    assert_eq!(there(&mut mochi, space, channel, message).await, (true, false));
    tofu.ok(mark(about, false)).await;
    assert_eq!(there(&mut mochi, space, channel, message).await, (false, false));
    let Ok(Answer::Audit { lines, .. }) = mochi.live.get(Query::Audit { space, before: None }).await else { panic!() };
    let noted: Vec<_> = lines.iter().rev().filter(|line| line.by == luna.name).map(|line| &line.action[..]).collect();
    assert_eq!(noted, ["message.nsfw", "message.nsfw_off", "message.nsfw", "message.nsfw_off"]);
}

#[sqlx::test]
async fn what_someone_covers_for_themselves_is_theirs_alone(db: PgPool) {
    let Den { server, mut luna, mut tofu, .. } = den(db).await;
    let post = tofu.post(Audience::Public, "claws").await;
    luna.ok(Action::NsfwMine { id: post, nsfw: true }).await;
    luna.ok(Action::NsfwMine { id: post, nsfw: true }).await;
    assert_eq!(marks(&mut luna, post).await, (false, false), "nobody else hears of it, and the post doesn't say so");
    let covered = async |cat: &Cat| {
        let (_, frames) = server.hello(&cat.token, &[], 0).await;
        let FromServer::Snapshot { state: Snapshot::Account { nsfw, .. }, .. } = &frames[0] else { panic!("{frames:?}") };
        nsfw.clone()
    };
    assert_eq!((covered(&luna).await, covered(&tofu).await), (vec![post], vec![]));
    luna.ok(Action::NsfwMine { id: post, nsfw: false }).await;
    assert_eq!(covered(&luna).await, []);
}

#[sqlx::test]
async fn a_hidden_post_is_gone_for_everyone_else(db: PgPool) {
    let Den { server, space, mut mochi, mut luna, mut tofu, mut momo, .. } = den(db).await;
    let mut milo = Cat::new(&server, "milo").await;
    let file = upload(&server, &tofu.token, &png(30, 20, 3)).await;
    let post = Id::new();
    tofu.ok(Action::PostCreate { post, audience: Audience::Public, text: "claws".into(), files: vec![file.clone()], repost: None, video: None, nsfw: false, warning: String::new() }).await;
    milo.ok(Action::FollowPerson { account: tofu.id, following: true }).await;
    let (bare, quoting) = (Id::new(), Id::new());
    for (id, text) in [(bare, ""), (quoting, "look")] {
        mochi.ok(Action::PostCreate { post: id, audience: Audience::Public, text: text.into(), files: vec![], repost: Some(post), video: None, nsfw: false, warning: String::new() }).await;
    }
    tofu.no(Action::PostHide { post, hidden: true }, Code::Forbidden).await;
    luna.no(Action::PostHide { post, hidden: true }, Code::Forbidden).await;
    momo.ok(Action::PostHide { post, hidden: true }).await;
    for feed in [Feed::Home, Feed::Everyone, Feed::Person(tofu.id)] {
        assert!(!has(&mut milo, feed, post).await, "{feed}");
        assert!(!has(&mut milo, feed, bare).await, "{feed}");
    }
    assert_eq!(milo.one(post).await.err(), Some(Code::NotFound));
    let quoted = milo.one(quoting).await.unwrap().0;
    assert!(quoted.repost && quoted.original.is_none());
    milo.no(Action::PostLike { post, liked: true }, Code::NotFound).await;
    assert_eq!(milo.live.address(&file.media).await, None, "nor its picture");
    let web = server.http.get(format!("http://{}/api/v1/public/feed", server.address)).send().await.unwrap().text().await.unwrap();
    assert!(!web.contains("claws"), "{web}");
    // The author and the admin still have it, and it says so.
    assert!(tofu.one(post).await.unwrap().0.hidden && momo.one(post).await.unwrap().0.hidden);
    assert!(has(&mut momo, Feed::Hidden, post).await && !has(&mut tofu, Feed::Hidden, post).await && !has(&mut milo, Feed::Hidden, post).await);
    momo.ok(Action::PostHide { post, hidden: false }).await;
    assert!(milo.one(post).await.is_ok() && has(&mut milo, Feed::Home, post).await && has(&mut milo, Feed::Everyone, bare).await);

    // In a Space, whoever may delete there: by their role, by owning it, and by nothing else.
    let inside = tofu.post(Audience::Space(space), "more claws").await;
    let mut paws = Cat::new(&server, "paws").await;
    paws.ok(Action::SpaceJoin { space, invite: None, server: None }).await;
    momo.ok(Action::SpaceJoin { space, invite: None, server: None }).await;
    paws.no(Action::PostHide { post: inside, hidden: true }, Code::Forbidden).await;
    luna.ok(Action::PostHide { post: inside, hidden: true }).await;
    for (cat, sees) in [(&mut mochi, true), (&mut luna, true), (&mut tofu, true), (&mut paws, false), (&mut momo, false)] {
        assert_eq!((has(cat, Feed::Space(space), inside).await, cat.one(inside).await.is_ok()), (sees, sees), "{}", cat.name);
    }
    assert!(has(&mut luna, Feed::Hidden, inside).await && !has(&mut momo, Feed::Hidden, inside).await);
    mochi.ok(Action::PostHide { post: inside, hidden: false }).await;
    assert!(paws.one(inside).await.is_ok());
}

/// A link to something marked shows other sites nothing of it.
#[sqlx::test]
async fn a_link_to_something_marked_gives_nothing_away(db: PgPool) {
    let Den { server, mut tofu, .. } = den(db).await;
    let post = Id::new();
    tofu.ok(Action::PostCreate { post, audience: Audience::Public, text: "claws".into(), files: vec![], repost: None, video: None, nsfw: true, warning: String::new() }).await;
    let page = server.http.get(format!("http://{}/p/{post}", server.address)).send().await.unwrap().text().await.unwrap();
    assert!(!page.contains("claws"), "{page}");
}

#[sqlx::test]
async fn messages_are_saved_for_oneself(db: PgPool) {
    let Den { server, space, channel, mut mochi, mut luna, mut tofu, .. } = den(db).await;
    let (first, _) = tofu.live.say(space, channel, "the good sardines").await;
    let (second, _) = tofu.live.say(space, channel, "the warm radiator").await;
    let save = |message, saved| Action::MessageSave { space, channel, message, saved };
    for message in [first, second, second] {
        luna.ok(save(message, true)).await;
    }
    let listed = async |cat: &mut Cat, before| {
        let Ok(Answer::Saved { saved, more }) = cat.live.get(Query::Saved { before }).await else { panic!() };
        assert!(!more);
        saved.into_iter().map(|one| (one.id, one.message.map(|message| message.text))).collect::<Vec<_>>()
    };
    let text = |text: &str| Some(text.to_owned());
    assert_eq!(listed(&mut luna, None).await, [(second, text("the warm radiator")), (first, text("the good sardines"))]);
    assert_eq!(listed(&mut luna, Some(second)).await, [(first, text("the good sardines"))]);
    assert_eq!(listed(&mut tofu, None).await, [], "nobody else has it");
    let (_, frames) = server.hello(&luna.token, &[], 0).await;
    let FromServer::Snapshot { state: Snapshot::Account { saved, .. }, .. } = &frames[0] else { panic!("{frames:?}") };
    assert_eq!(saved.len(), 2, "her other devices know");
    // What is deleted, or in a channel she can't see any more, isn't shown by it.
    tofu.ok(Action::MessageDelete { space, channel, message: first }).await;
    assert_eq!(listed(&mut luna, None).await, [(second, text("the warm radiator")), (first, None)]);
    mochi.ok(Action::ChannelRole { space, channel, role: space, allow: Permissions::default(), deny: [Permission::ChannelSee].into(), clear: Permissions::default() }).await;
    assert_eq!(listed(&mut luna, None).await, [(second, None), (first, None)]);
    luna.ok(save(first, false)).await;
    assert_eq!(listed(&mut luna, None).await, [(second, None)]);
}
