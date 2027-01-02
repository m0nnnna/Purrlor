//! What people do to messages, and what those who look after a Space do about it: reactions, pins, threads, polls,
//! words, reports, names and people one wants nothing to do with. Once on one server, and once between two.
#![allow(clippy::unwrap_used)]
mod common;

use common::{Server, peers::*, png, server, server_called, upload};
use purrlor_protocol::*;
use purrlor_server::{add_peer, ask_about};
use sqlx::PgPool;

struct Den {
    server: Server,
    space: Id,
    channel: Id,
    mochi: Cat,
    luna: Cat,
    tofu: Cat,
}

/// Mochi's Space, with Luna and Tofu in it.
async fn den(db: PgPool) -> Den {
    let server = server(db).await;
    let mut mochi = Cat::new(&server, "mochi").await;
    let (space, channel) = mochi.live.space().await;
    let (mut luna, mut tofu) = (Cat::new(&server, "luna").await, Cat::new(&server, "tofu").await);
    for cat in [&mut luna, &mut tofu] {
        cat.ok(Action::SpaceJoin { space, invite: None, server: None }).await;
    }
    Den { server, space, channel, mochi, luna, tofu }
}

fn send(space: Id, channel: Id, message: Id, text: &str) -> Action {
    Action::MessageSend { space, channel, message, text: text.into(), reply: None, thread: None, poll: None, files: vec![], secret: None, nsfw: false }
}

fn answer(space: Id, channel: Id, root: Id, text: &str) -> (Id, Action) {
    let id = Id::new();
    (id, Action::MessageSend { space, channel, message: id, text: text.into(), reply: None, thread: Some(root), poll: None, files: vec![], secret: None, nsfw: false })
}

fn react(space: Id, channel: Id, message: Id, what: &str, on: bool) -> Action {
    Action::MessageReact { space, channel, message, what: what.into(), on }
}

fn poll(options: &[&str], most: u32) -> Box<Poll> {
    Box::new(Poll { options: options.iter().map(|option| (*option).into()).collect(), most, hidden: false, ended: false, votes: vec![] })
}

/// A message as someone who opens the channel now gets it.
async fn read(cat: &mut Cat, space: Id, channel: Id, id: Id) -> Option<Message> {
    cat.live.open(space, channel, 0).await.2.into_iter().find(|message| message.id == id)
}

async fn thread(cat: &mut Cat, space: Id, channel: Id, message: Id, before: Option<i64>) -> Result<(Message, Vec<String>, bool), Code> {
    match cat.live.get(Query::Thread { space, channel, message, before }).await? {
        Answer::Thread { root, messages, more } => Ok((*root, messages.into_iter().map(|message| message.text).collect(), more)),
        other => panic!("{other:?}"),
    }
}

async fn list(cat: &mut Cat, query: Query) -> Vec<Id> {
    match cat.live.get(query).await.unwrap() {
        Answer::Messages { messages, .. } => messages.into_iter().map(|message| message.id).collect(),
        other => panic!("{other:?}"),
    }
}

async fn reports(cat: &mut Cat, space: Option<Id>, done: bool) -> Result<Vec<Report>, Code> {
    match cat.live.get(Query::Reports { space, done, before: None }).await? {
        Answer::Reports { reports, .. } => Ok(reports),
        other => panic!("{other:?}"),
    }
}

/// Without `message.react`, `message.pin` and so on for everyone.
fn hush(space: Id, add: &[Permission], remove: &[Permission]) -> Action {
    Action::RoleChange { space, role: space, name: None, color: None, add: add.iter().copied().collect(), remove: remove.iter().copied().collect() }
}

#[sqlx::test]
async fn reactions(db: PgPool) {
    let Den { server, space, channel, mut mochi, mut luna, mut tofu } = den(db).await;
    let (id, _) = mochi.live.say(space, channel, "nap?").await;
    let first = luna.ok(react(space, channel, id, "❤️", true)).await;
    assert_eq!(luna.ok(react(space, channel, id, "❤️", true)).await, first, "asked twice, done once");
    tofu.ok(react(space, channel, id, "❤️", true)).await;
    tofu.ok(react(space, channel, id, "👍🏽", true)).await;
    luna.ok(react(space, channel, id, "❤️", false)).await;
    let marks = read(&mut mochi, space, channel, id).await.unwrap().marks;
    assert_eq!(marks.reactions, [Reaction { what: "❤️".into(), by: vec![tofu.name.clone()] }, Reaction { what: "👍🏽".into(), by: vec![tofu.name.clone()] }]);

    for what in ["", "hi", "a❤️", ":no such:", "::", "<b>"] {
        luna.no(react(space, channel, id, what, true), Code::BadRequest).await;
    }
    luna.no(react(space, channel, id, ":blep:", true), Code::NotFound).await;
    let (emote, file) = (Id::new(), upload(&server, &mochi.token, &png(40, 40, 9)).await);
    mochi.ok(Action::EmoteAdd { space, emote, name: "blep".into(), media: file.media, used: Default::default() }).await;
    luna.ok(react(space, channel, id, ":blep:", true)).await;
    // Others can join in after the emote is gone.
    mochi.ok(Action::EmoteDelete { space, emote }).await;
    tofu.ok(react(space, channel, id, ":blep:", true)).await;

    // Only so many different ones.
    for n in 0..MAX_REACTIONS - 3 {
        mochi.ok(react(space, channel, id, &char::from_u32(0x1f400 + n as u32).unwrap().to_string(), true)).await;
    }
    mochi.no(react(space, channel, id, "🎉", true), Code::TooLarge).await;
    mochi.ok(react(space, channel, id, "❤️", true)).await;

    mochi.ok(hush(space, &[], &[Permission::MessageReact])).await;
    luna.no(react(space, channel, id, "👍🏽", true), Code::Forbidden).await;
    // One's own can always be taken back.
    luna.ok(react(space, channel, id, ":blep:", false)).await;
    let mut stranger = Cat::new(&server, "stranger").await;
    stranger.no(react(space, channel, id, "❤️", true), Code::NotFound).await;
    mochi.ok(Action::MessageDelete { space, channel, message: id }).await;
    assert_eq!(read(&mut luna, space, channel, id).await.unwrap().marks, Marks::default());
    mochi.no(react(space, channel, id, "❤️", true), Code::NotFound).await;
}

#[sqlx::test]
async fn an_edit_leaves_the_marks_and_a_reader_who_was_away_gets_them(db: PgPool) {
    let Den { server: _server, space, channel, mut mochi, mut luna, .. } = den(db).await;
    let (id, n) = mochi.live.say(space, channel, "nap?").await;
    luna.ok(react(space, channel, id, "❤️", true)).await;
    mochi.ok(Action::MessagePin { space, channel, message: id, pinned: true }).await;
    mochi.ok(Action::MessageEdit { space, channel, message: id, text: "nap!".into(), secret: None }).await;
    let there = read(&mut luna, space, channel, id).await.unwrap();
    assert!(there.edited && there.marks.pinned && there.marks.has("❤️", &luna.name));
    // One who had the message as it was at first gets it again.
    let (_, joined, news) = luna.live.open(space, channel, n).await;
    assert!(joined && news == [there]);
}

#[sqlx::test]
async fn pins(db: PgPool) {
    let Den { server: _server, space, channel, mut mochi, mut luna, .. } = den(db).await;
    let pin = |message, pinned| Action::MessagePin { space, channel, message, pinned };
    let ((first, _), (second, _)) = (luna.live.say(space, channel, "one").await, luna.live.say(space, channel, "two").await);
    luna.no(pin(first, true), Code::Forbidden).await;
    mochi.ok(pin(first, true)).await;
    mochi.ok(pin(second, true)).await;
    assert_eq!(list(&mut luna, Query::Pins { space, channel }).await, [second, first]);
    let opened = luna.live.ask(|id| FromApp::Open { id, space, channel, have: 0 }).await;
    assert!(matches!(opened, FromServer::Opened { pins: Some(2), .. }), "{opened:?}");
    mochi.ok(pin(first, false)).await;
    mochi.ok(Action::MessageDelete { space, channel, message: second }).await;
    assert_eq!(list(&mut luna, Query::Pins { space, channel }).await, []);
}

#[sqlx::test]
async fn threads(db: PgPool) {
    let Den { server, space, channel, mut mochi, mut luna, mut tofu } = den(db).await;
    let (root, at) = mochi.live.say(space, channel, "where do you nap?").await;
    let (first, act) = answer(space, channel, root, "sofa");
    let n = luna.ok(act.clone()).await;
    assert_eq!(luna.ok(act).await, n);
    let (second, act) = answer(space, channel, root, "box");
    tofu.ok(act).await;
    let (there, said, more) = thread(&mut luna, space, channel, root, None).await.unwrap();
    assert_eq!((there.id, there.marks.replies.unwrap().count, said, more), (root, 2, vec!["sofa".into(), "box".into()], false));
    // An answer can be asked for by itself, which says whose thread it is in.
    let Answer::Messages { messages, .. } = luna.live.get(Query::Message { space, channel, message: first }).await.unwrap() else { panic!() };
    assert_eq!((messages[0].id, messages[0].thread), (first, Some(root)));
    assert!(matches!(luna.live.get(Query::Message { space, channel, message: Id::new() }).await, Err(Code::NotFound)));
    assert_eq!(list(&mut tofu, Query::Threads { space, channel, before: None }).await, [root]);
    // Who had only the first message learns that there is a thread.
    let (_, _, news) = mochi.live.open(space, channel, at).await;
    assert_eq!(news.iter().map(|message| message.id).collect::<Vec<_>>(), [root, first, second]);

    // One level, and of something that is there.
    let (_, act) = answer(space, channel, first, "?");
    mochi.no(act, Code::BadRequest).await;
    let (_, act) = answer(space, channel, Id::new(), "?");
    mochi.no(act, Code::NotFound).await;
    let other = Id::new();
    mochi.ok(common::channel_create(space, other, "other")).await;
    let (_, act) = answer(space, other, root, "?");
    mochi.no(act, Code::NotFound).await;

    luna.ok(Action::MessageDelete { space, channel, message: first }).await;
    let (there, said, _) = thread(&mut luna, space, channel, root, None).await.unwrap();
    assert_eq!((there.marks.replies.unwrap().count, said), (1, vec!["box".into()]));
    // What was answered outlives the question, but goes no further.
    mochi.ok(Action::MessageDelete { space, channel, message: root }).await;
    let (_, act) = answer(space, channel, root, "late");
    luna.no(act, Code::NotFound).await;
    let mut stranger = Cat::new(&server, "stranger").await;
    assert_eq!(thread(&mut stranger, space, channel, root, None).await.unwrap_err(), Code::NotFound);
}

#[sqlx::test]
async fn a_long_thread_comes_in_pages(db: PgPool) {
    let Den { server: _server, space, channel, mut mochi, .. } = den(db).await;
    let (root, _) = mochi.live.say(space, channel, "count").await;
    for n in 0..120 {
        mochi.ok(answer(space, channel, root, &n.to_string()).1).await;
    }
    let (mut all, mut before) = (Vec::new(), None);
    loop {
        let Answer::Thread { messages, more, .. } = mochi.live.get(Query::Thread { space, channel, message: root, before }).await.unwrap() else { panic!() };
        before = messages.first().map(|message| message.n);
        all.splice(0..0, messages.into_iter().map(|message| message.text));
        if !more {
            break;
        }
    }
    assert_eq!(all, (0..120).map(|n| n.to_string()).collect::<Vec<_>>());
}

#[sqlx::test]
async fn polls(db: PgPool) {
    let Den { server: _server, space, channel, mut mochi, mut luna, mut tofu, .. } = den(db).await;
    let start = |id, poll| Action::MessageSend { space, channel, message: id, text: "Where?".into(), reply: None, thread: None, poll: Some(poll), files: vec![], secret: None, nsfw: false };
    let vote = |message, options: &[u32]| Action::PollVote { space, channel, message, options: options.into() };
    let mut voted = poll(&["bed", "sofa"], 1);
    voted.votes = vec![vec![luna.name.clone()], vec![]];
    for bad in [poll(&["bed"], 1), poll(&["bed", " "], 1), poll(&["bed", "sofa"], 3), poll(&["bed", "sofa"], 0), voted] {
        mochi.no(start(Id::new(), bad), Code::BadRequest).await;
    }
    let id = Id::new();
    mochi.ok(start(id, poll(&["bed", "sofa", "box"], 2))).await;
    luna.ok(vote(id, &[2, 0])).await;
    tofu.ok(vote(id, &[2])).await;
    luna.ok(vote(id, &[1, 2])).await;
    luna.no(vote(id, &[0, 1, 2]), Code::BadRequest).await;
    luna.no(vote(id, &[3]), Code::BadRequest).await;
    let said = read(&mut mochi, space, channel, id).await.unwrap().marks.poll.unwrap();
    assert_eq!(said.votes, [vec![], vec![luna.name.clone()], vec![tofu.name.clone(), luna.name.clone()]]);
    tofu.ok(vote(id, &[])).await;
    luna.no(Action::PollEnd { space, channel, message: id }, Code::Forbidden).await;
    mochi.ok(Action::PollEnd { space, channel, message: id }).await;
    tofu.no(vote(id, &[0]), Code::Forbidden).await;
    let (plain, _) = mochi.live.say(space, channel, "no poll").await;
    luna.no(vote(plain, &[0]), Code::BadRequest).await;
}

#[sqlx::test]
async fn blocked_words(db: PgPool) {
    let Den { server: _server, space, channel, mut mochi, mut luna, .. } = den(db).await;
    let words = |words: &[&str]| Action::SpaceWords { space, words: words.iter().map(|word| (*word).into()).collect() };
    luna.no(words(&["hiss"]), Code::Forbidden).await;
    mochi.ok(words(&["hiss", " HISS ", "", "bad dog"])).await;
    let Answer::Words { words: kept } = mochi.live.get(Query::Words { space }).await.unwrap() else { panic!() };
    assert_eq!(kept, ["hiss", "bad dog"]);
    assert!(matches!(luna.live.get(Query::Words { space }).await, Err(Code::Forbidden)), "nobody else is told");
    let said = luna.live.ask(|id| FromApp::Do { id, action: send(space, channel, Id::new(), "Ḣíss!") }).await;
    assert!(matches!(&said, FromServer::Error { failure, .. } if failure.code == Code::BlockedWord && failure.word.as_deref() == Some("hiss")), "{said:?}");
    let (id, _) = luna.live.say(space, channel, "hissing isn't it").await;
    luna.no(Action::MessageEdit { space, channel, message: id, text: "a bad   dog".into(), secret: None }, Code::BlockedWord).await;
    let mut asks = poll(&["purr", "hiss"], 1);
    let start = |poll| Action::MessageSend { space, channel, message: Id::new(), text: "?".into(), reply: None, thread: None, poll: Some(poll), files: vec![], secret: None, nsfw: false };
    luna.no(start(asks.clone()), Code::BlockedWord).await;
    asks.options[1] = "meow".into();
    luna.ok(start(asks)).await;
    luna.no(Action::MemberNick { space, account: luna.id, nick: "Hiss".into() }, Code::BlockedWord).await;
    luna.no(make(Id::new(), Audience::Space(space), "hiss"), Code::BlockedWord).await;
    let post = Id::new();
    luna.ok(make(post, Audience::Public, "hiss")).await;
    luna.no(Action::PostAudience { post, audience: Audience::Space(space) }, Code::BlockedWord).await;
    let (post, comment) = (Id::new(), Id::new());
    luna.ok(make(post, Audience::Space(space), "purr")).await;
    luna.ok(Action::CommentCreate { post, comment, text: "purr".into(), reply: None, files: vec![] }).await;
    luna.no(Action::CommentEdit { post, comment, text: "Hiss".into() }, Code::BlockedWord).await;
    // Whoever may delete messages may say them, to talk about them.
    mochi.live.say(space, channel, "no hiss here").await;
}

#[sqlx::test]
async fn nicknames(db: PgPool) {
    let Den { server, space, mut mochi, mut luna, mut tofu, .. } = den(db).await;
    let nick = |account, nick: &str| Action::MemberNick { space, account, nick: nick.into() };
    luna.ok(nick(luna.id, "Moon")).await;
    luna.no(nick(tofu.id, "Bean"), Code::Forbidden).await;
    mochi.ok(nick(tofu.id, "Bean")).await;
    luna.no(nick(luna.id, &"x".repeat(MAX_DISPLAY + 1)), Code::TooLarge).await;
    luna.no(nick(luna.id, "a\u{7}b"), Code::BadRequest).await;
    let Answer::Members { members, .. } = tofu.live.get(Query::Members { space, after: None }).await.unwrap() else { panic!() };
    let mut named: Vec<_> = members.into_iter().map(|member| member.nick).collect();
    named.sort();
    assert_eq!(named, ["", "Bean", "Moon"]);
    tofu.ok(nick(tofu.id, "")).await;
    assert_eq!(tofu.sees(&server, space).await.unwrap().2.nick, "");
}

#[sqlx::test]
async fn what_is_reported_goes_to_who_looks_after_the_place(db: PgPool) {
    let Den { server, space, channel, mut mochi, mut luna, mut tofu } = den(db).await;
    let report = |about, reason: &str| Action::ReportCreate { report: Id::new(), about, reason: reason.into(), text: "not what it said".into() };
    let (id, _) = tofu.live.say(space, channel, "hiss").await;
    let about = Reported::Message { space, channel, message: id };
    luna.ok(report(about, "rude")).await;
    luna.ok(report(about, "again")).await;
    tofu.no(report(about, "me"), Code::BadRequest).await;
    let mut stranger = Cat::new(&server, "stranger").await;
    stranger.no(report(about, "?"), Code::NotFound).await;
    assert_eq!(reports(&mut luna, Some(space), false).await, Err(Code::Forbidden));
    let there = reports(&mut mochi, Some(space), false).await.unwrap();
    let [one] = there.as_slice() else { panic!("{there:?}") };
    assert_eq!((one.by.as_str(), one.author.id, one.text.as_str(), one.reason.as_str(), one.place.as_str()), (luna.name.as_str(), tofu.id, "hiss", "rude", "#general · Cats"));
    // It is kept as it was when it was reported.
    tofu.ok(Action::MessageEdit { space, channel, message: id, text: "purr".into(), secret: None }).await;
    assert_eq!(reports(&mut mochi, Some(space), false).await.unwrap()[0].text, "hiss");

    let close = |space, report, outcome| Action::ReportClose { space, report, outcome };
    luna.no(close(Some(space), one.id, Outcome::Dismissed), Code::Forbidden).await;
    luna.no(close(None, one.id, Outcome::Dismissed), Code::Forbidden).await;
    mochi.ok(close(Some(space), one.id, Outcome::Deleted)).await;
    mochi.ok(close(Some(space), one.id, Outcome::Dismissed)).await;
    assert_eq!(reports(&mut mochi, Some(space), false).await.unwrap(), []);
    let done = reports(&mut mochi, Some(space), true).await.unwrap();
    assert_eq!(done[0].done.as_ref().map(|closed| (closed.by.as_str(), closed.outcome)), Some((mochi.name.as_str(), Outcome::Deleted)));

    // What is everyone's goes to the server's admins, and so does a person.
    let post = tofu.post(Audience::Public, "bad post").await;
    luna.ok(report(Reported::Post { post }, "")).await;
    luna.ok(report(Reported::Person { account: tofu.id }, "")).await;
    assert_eq!(reports(&mut luna, None, false).await, Err(Code::Forbidden));
    sqlx::query("update accounts set admin = true where id = $1").bind(mochi.id.0).execute(&server.db).await.unwrap();
    mochi.back(&server).await;
    let open = reports(&mut mochi, None, false).await.unwrap();
    assert_eq!(open.iter().map(|report| report.place.as_str()).collect::<Vec<_>>(), ["a profile", "a post · everyone"]);
    // A Space's posts are for the Space's moderators. The server's admins see everything here.
    let post = tofu.post(Audience::Space(space), "bad here").await;
    luna.ok(report(Reported::Post { post }, "")).await;
    assert_eq!((reports(&mut mochi, None, false).await.unwrap().len(), reports(&mut mochi, Some(space), false).await.unwrap().len()), (3, 1));
}

#[sqlx::test]
async fn someone_who_is_blocked_stays_away(db: PgPool) {
    let Den { server, space, channel, mut mochi, mut luna, mut tofu } = den(db).await;
    tofu.ok(Action::FollowPerson { account: luna.id, following: true }).await;
    let (hers, his) = (luna.post(Audience::Public, "moon").await, tofu.post(Audience::Public, "bean").await);
    luna.no(Action::PersonBlock { account: luna.id, blocked: true }, Code::BadRequest).await;
    luna.ok(Action::PersonBlock { account: tofu.id, blocked: true }).await;

    tofu.no(Action::CommentCreate { post: hers, comment: Id::new(), reply: None, files: vec![], text: "hey".into() }, Code::Forbidden).await;
    tofu.no(Action::PostLike { post: hers, liked: true }, Code::Forbidden).await;
    tofu.no(Action::FollowPerson { account: luna.id, following: true }, Code::Forbidden).await;
    tofu.no(Action::DmStart { space: Id::new(), channel: Id::new(), people: vec![luna.id] }, Code::Forbidden).await;
    luna.no(Action::DmStart { space: Id::new(), channel: Id::new(), people: vec![tofu.id] }, Code::Forbidden).await;
    let ids = |posts: Vec<Post>| posts.into_iter().map(|post| post.id).collect::<Vec<_>>();
    assert_eq!(ids(luna.page(Feed::Everyone, None).await), [hers]);
    assert_eq!(ids(mochi.page(Feed::Everyone, None).await), [his, hers]);
    // Under someone else's post, only the one who blocked doesn't see it.
    let post = mochi.post(Audience::Public, "all").await;
    tofu.ok(Action::CommentCreate { post, comment: Id::new(), reply: None, files: vec![], text: "hey".into() }).await;
    assert_eq!((luna.one(post).await.unwrap().1.len(), mochi.one(post).await.unwrap().1.len()), (0, 1));

    // The app gets the list, to hide what they write where both are.
    luna.live = server.live().await;
    luna.live.hello(&luna.token.clone(), &[]).await;
    luna.live.next().await;
    let FromServer::Snapshot { state: Snapshot::Account { blocked, .. }, .. } = luna.live.next().await else { panic!() };
    assert_eq!(blocked.iter().map(|person| person.id).collect::<Vec<_>>(), [tofu.id]);
    tofu.live.say(space, channel, "still here").await;
    luna.ok(Action::PersonBlock { account: tofu.id, blocked: false }).await;
    tofu.ok(Action::PostLike { post: hers, liked: true }).await;
}

/// Mochi's Space at purr.example, with Luna from meow.example.
async fn apart(db: &PgPool) -> (Server, Server, Cat, Cat, Id, Id) {
    let open = async |name: &'static str| {
        sqlx::query(sqlx::AssertSqlSafe(format!("create schema {name}"))).execute(db).await.unwrap();
        let pool = sqlx::postgres::PgPoolOptions::new().max_connections(3).connect_with((*db.connect_options()).clone().options([("search_path", name)])).await.unwrap();
        let (test, own) = (db.clone(), pool.clone());
        tokio::spawn(async move {
            test.close_event().await;
            own.close().await;
        });
        pool
    };
    let (purr, meow) = (server_called(open("purr").await, "purr.example", 1, |_| {}).await, server_called(open("meow").await, "meow.example", 2, |_| {}).await);
    for (one, other) in [(&purr, &meow), (&meow, &purr)] {
        let about = ask_about(&one.config, &own(other)).await.unwrap();
        add_peer(&one.config, &one.db, &about).await.unwrap();
        one.app.look_at_peers().await;
    }
    for (one, other) in [(&purr, "meow.example"), (&meow, "purr.example")] {
        soon("both follow each other", || async { one.app.follows(other).then_some(()) }).await;
    }
    let (mut mochi, mut luna) = (Cat::new(&purr, "mochi").await, Cat::new(&meow, "luna").await);
    let (space, channel) = mochi.live.space().await;
    luna.join(space, "purr.example").await;
    (purr, meow, mochi, luna, space, channel)
}

#[sqlx::test]
async fn all_of_it_between_two_servers(db: PgPool) {
    let (_purr, meow, mut mochi, mut luna, space, channel) = apart(&db).await;
    let (id, _) = mochi.live.say(space, channel, "nap?").await;
    soon("it is there", || async { sqlx::query("select from messages where id = $1").bind(id.0).fetch_optional(&meow.db).await.unwrap() }).await;
    luna.ok(react(space, channel, id, "❤️", true)).await;
    mochi.ok(react(space, channel, id, "❤️", true)).await;
    mochi.ok(Action::MessagePin { space, channel, message: id, pinned: true }).await;
    let (_, act) = answer(space, channel, id, "yes");
    luna.ok(act).await;
    let asks = Id::new();
    luna.ok(Action::MessageSend { space, channel, message: asks, text: "Where?".into(), reply: None, thread: None, poll: Some(poll(&["bed", "box"], 1)), files: vec![], secret: None, nsfw: false }).await;
    mochi.ok(Action::PollVote { space, channel, message: asks, options: vec![1] }).await;
    luna.ok(Action::PollVote { space, channel, message: asks, options: vec![0] }).await;
    luna.ok(Action::PollEnd { space, channel, message: asks }).await;
    luna.ok(Action::MemberNick { space, account: luna.id, nick: "Moon".into() }).await;

    // The copy is what the original is.
    let theirs = mochi.live.open(space, channel, 0).await.2;
    assert!(theirs[0].marks.pinned && theirs[0].marks.replies.is_some_and(|replies| replies.count == 1) && theirs[0].marks.count() == 2);
    let mut last = Vec::new();
    for _ in 0..100 {
        last = luna.live.open(space, channel, 0).await.2;
        if last == theirs {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(last, theirs);
    soon("the name is there", || async { (luna.sees(&meow, space).await.unwrap().2.nick == "Moon").then_some(()) }).await;
    assert_eq!(list(&mut luna, Query::Pins { space, channel }).await, [id]);
    assert_eq!(thread(&mut luna, space, channel, id, None).await.unwrap().1, ["yes"]);
    assert_eq!(list(&mut luna, Query::Threads { space, channel, before: None }).await, [id]);

    // Its moderators hear of a report, and words count for people of other servers too.
    let report = |about| Action::ReportCreate { report: Id::new(), about, reason: "rude".into(), text: String::new() };
    luna.ok(report(Reported::Message { space, channel, message: id })).await;
    assert_eq!(reports(&mut mochi, Some(space), false).await.unwrap()[0].by, luna.name);
    assert_eq!(reports(&mut luna, Some(space), false).await, Err(Code::Forbidden));
    mochi.ok(Action::SpaceWords { space, words: vec!["hiss".into()] }).await;
    luna.no(send(space, channel, Id::new(), "hiss"), Code::BlockedWord).await;
    // Someone of another server is one's own server's admins' to know of.
    luna.ok(report(Reported::Person { account: mochi.id })).await;
    let count: i64 = sqlx::query_scalar("select count(*) from reports where space is null").fetch_one(&meow.db).await.unwrap();
    assert_eq!(count, 1);
}

#[sqlx::test]
async fn blocking_reaches_over_servers(db: PgPool) {
    let (purr, _meow, mut mochi, mut luna, ..) = apart(&db).await;
    mochi.ok(Action::PersonBlock { account: luna.id, blocked: true }).await;
    luna.no(Action::DmStart { space: Id::new(), channel: Id::new(), people: vec![mochi.id] }, Code::Forbidden).await;
    luna.no(Action::FollowPerson { account: mochi.id, following: true }, Code::Forbidden).await;
    let dms: i64 = sqlx::query_scalar("select count(*) from spaces where dm is not null").fetch_one(&purr.db).await.unwrap();
    assert_eq!(dms, 0);
}

/// What a message said before it was edited can be read by whoever can read it, until it is deleted.
#[sqlx::test]
async fn earlier_versions(db: PgPool) {
    let Den { server: _server, space, channel, mut mochi, mut luna, .. } = den(db.clone()).await;
    let message = Id::new();
    mochi.ok(send(space, channel, message, "One nap")).await;
    let all = async |cat: &mut Cat| match cat.live.get(Query::Versions { space, channel, message }).await {
        Ok(Answer::Versions { versions }) => Ok(versions),
        Ok(other) => panic!("{other:?}"),
        Err(code) => Err(code),
    };
    assert_eq!(all(&mut luna).await.unwrap().len(), 1);
    for text in ["Two naps", "Three naps", "Three naps"] {
        mochi.ok(Action::MessageEdit { space, channel, message, text: text.into(), secret: None }).await;
    }
    let versions = all(&mut luna).await.unwrap();
    assert_eq!(versions.iter().map(|one| &one.text[..]).collect::<Vec<_>>(), ["One nap", "Two naps", "Three naps"]);
    assert!(versions.is_sorted_by_key(|one| one.at) && versions[0].at > 0);
    // Only some are kept, the first among them.
    for count in 0..60 {
        mochi.ok(Action::MessageEdit { space, channel, message, text: format!("{count} naps"), secret: None }).await;
    }
    let versions = all(&mut luna).await.unwrap();
    assert_eq!((versions.len(), &versions[0].text[..], &versions[51].text[..]), (52, "One nap", "59 naps"));
    // Not in a channel one can't see, and not once it is gone.
    mochi.ok(Action::ChannelRole { space, channel, role: space, allow: Permissions::default(), deny: [Permission::ChannelSee].into(), clear: Permissions::default() }).await;
    assert_eq!(all(&mut luna).await, Err(Code::NotFound));
    mochi.ok(Action::MessageDelete { space, channel, message }).await;
    assert_eq!(all(&mut mochi).await, Err(Code::NotFound));
    let left: i64 = sqlx::query_scalar("select count(*) from message_versions").fetch_one(&db).await.unwrap();
    assert_eq!(left, 0);
}

/// A picture that its sender covered. Nothing else can be.
#[sqlx::test]
async fn a_covered_picture(db: PgPool) {
    let Den { server, mut mochi, space, channel, .. } = den(db).await;
    let covered = |file: File| File { spoiler: true, ..file };
    let (picture, notes) = (upload(&server, &mochi.token, &png(4, 4, 1)).await, upload(&server, &mochi.token, b"Buy tuna.").await);
    let id = mochi.live.attach(space, channel, "look", vec![covered(picture.clone()), covered(notes), picture]).await.unwrap();
    let marks = |message: &Message| message.files.iter().map(|file| file.spoiler).collect::<Vec<_>>();
    let said = read(&mut mochi, space, channel, id).await.unwrap();
    assert_eq!((marks(&said), said.marks.nsfw), (vec![true, false, false], false));
    mochi.ok(Action::MessageEdit { space, channel, message: id, text: "don't".into(), secret: None }).await;
    assert_eq!(marks(&read(&mut mochi, space, channel, id).await.unwrap()), [true, false, false]);
}
