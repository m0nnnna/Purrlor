//! Two servers that know each other: what one gives the other, what it never does, and what is left when one of
//! them is away.
#![allow(clippy::unwrap_used)]
mod common;

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use common::{Server, channel_create, eyes::{Eyes, status}, peers::*, png, proxy::{Link, Proxy}, server_called, upload};
use purrlor_protocol::*;
use purrlor_server::{Livekit, add_peer, ask_about, remove_peer, share_with_peer};
use sqlx::PgPool;

const PURR: &str = "purr.example";
const MEOW: &str = "meow.example";

/// Two databases for two servers, side by side in the one of the test: they go away with it. With few connections
/// each, so that a server that waits for a second one while it holds the first would stand still here.
async fn beside(db: &PgPool) -> (PgPool, PgPool) {
    let open = async |name: &'static str| {
        sqlx::query(sqlx::AssertSqlSafe(format!("create schema {name}"))).execute(db).await.unwrap();
        let pool = sqlx::postgres::PgPoolOptions::new().max_connections(3).connect_with((*db.connect_options()).clone().options([("search_path", name)])).await.unwrap();
        // When a test ends the first is closed, and the database can only go once nothing uses it.
        let (test, own) = (db.clone(), pool.clone());
        tokio::spawn(async move {
            test.close_event().await;
            own.close().await;
        });
        pool
    };
    (open("purr").await, open("meow").await)
}

/// Mochi is at purr.example and Luna at meow.example.
struct Two {
    purr: Server,
    meow: Server,
}

async fn approve(one: &Server, other: &Server) {
    let about = ask_about(&one.config, &own(other)).await.unwrap();
    add_peer(&one.config, &one.db, &about).await.unwrap();
    one.app.look_at_peers().await;
}

impl Two {
    async fn new(db: PgPool) -> Self {
        let (first, second) = beside(&db).await;
        let two = Self { purr: server_called(first, PURR, 1, |_| {}).await, meow: server_called(second, MEOW, 2, |_| {}).await };
        approve(&two.purr, &two.meow).await;
        approve(&two.meow, &two.purr).await;
        two.connected().await;
        two
    }

    /// With a wire to purr.example that can be broken: this is meow.example's end of it.
    async fn through(db: PgPool) -> (Self, Arc<Link>) {
        let (first, second) = beside(&db).await;
        let proxy = Proxy::new(0).await;
        let purr = server_called(first, PURR, 1, |config| config.origin = proxy.origin.parse().unwrap()).await;
        *proxy.to.lock().unwrap() = purr.address.clone();
        let two = Self { purr, meow: server_called(second, MEOW, 2, |_| {}).await };
        approve(&two.purr, &two.meow).await;
        approve(&two.meow, &two.purr).await;
        two.connected().await;
        (two, proxy.link(MEOW))
    }

    async fn connected(&self) {
        for (one, other) in [(&self.purr, MEOW), (&self.meow, PURR)] {
            soon("both follow each other", || async { one.app.follows(other).then_some(()) }).await;
        }
    }

    /// Both share everyone's public posts.
    async fn share(&self) {
        for (one, other) in [(&self.purr, MEOW), (&self.meow, PURR)] {
            assert!(share_with_peer(&one.db, other, true).await.unwrap());
            one.app.look_at_peers().await;
        }
        for (one, other) in [(&self.purr, MEOW), (&self.meow, PURR)] {
            soon("both share", || async { sqlx::query_scalar::<_, bool>("select theirs from peers where domain = $1").bind(other).fetch_one(&one.db).await.unwrap().then_some(()) }).await;
        }
        self.connected().await;
    }
}

/// The messages of a channel as a server has them, in every detail that people see. One that was deleted before
/// the other server heard of it leaves nothing there, as with apps.
type Stored = (i64, i64, i64, String, String, bool, Option<Vec<u8>>, bool, Option<i64>);

async fn stored(server: &Server, channel: Id) -> Vec<Stored> {
    sqlx::query_as("select n, changed, at, by, text, edited, marks, pinned, replied from messages where channel = $1 and not deleted order by n").bind(channel.0).fetch_all(&server.db).await.unwrap()
}

async fn same(two: &Two, channel: Id) {
    let begun = Instant::now();
    loop {
        let (there, here) = (stored(&two.purr, channel).await, stored(&two.meow, channel).await);
        if there == here {
            return;
        }
        assert!(begun.elapsed() < Duration::from_secs(20), "the copies differ:\n{there:?}\n{here:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[sqlx::test]
async fn a_space_on_another_server_works_like_one_here(db: PgPool) {
    let two = Two::new(db).await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    let (space, channel) = mochi.live.space().await;
    for n in 0..450 {
        mochi.live.say(space, channel, &format!("before {n}")).await;
    }
    // What an invite link shows first.
    let invite = Id::new();
    mochi.ok(Action::InviteCreate { space, invite, uses: None, hours: None }).await;
    let Ok(Answer::Invite { space: shown, members: 1 }) = luna.live.get(Query::Invite { invite, server: Some(PURR.into()) }).await else { panic!() };
    assert_eq!(shown.name, "Cats");
    luna.ok(Action::SpaceJoin { space, invite: Some(invite), server: Some(PURR.into()) }).await;

    // It is there as soon as that is answered, with everything that was said before.
    let (there, _, me, channels) = luna.sees(&two.meow, space).await.expect("the Space");
    assert_eq!((there.name.as_str(), me.name.as_str(), channels.len()), ("Cats", "@luna:meow.example", 1));
    let (_, _, messages) = luna.live.open(space, channel, 0).await;
    let mut texts: Vec<String> = messages.iter().map(|message| message.text.clone()).collect();
    assert!(texts.len() >= PAGE as usize, "{}", texts.len());
    let mut before = messages[0].n;
    loop {
        let FromServer::History { messages, start, .. } = luna.live.ask(|id| FromApp::History { id, space, channel, before, after: None, around: None }).await else { panic!() };
        before = messages.first().map_or(before, |message| message.n);
        texts.splice(0..0, messages.into_iter().map(|message| message.text));
        if start {
            break;
        }
    }
    assert_eq!(texts, (0..450).map(|n| format!("before {n}")).collect::<Vec<_>>());

    // Both ways, under the same names and numbers.
    mochi.live.open(space, channel, 0).await;
    let (message, n) = luna.live.say(space, channel, "hello from afar").await;
    let last = mochi.texts(space, channel).await.pop().unwrap();
    assert_eq!(last, (n, "@luna:meow.example".into(), "hello from afar".into()));
    luna.ok(Action::MessageEdit { space, channel, message, text: "hello from meow".into(), secret: None }).await;
    let (own, _) = mochi.live.say(space, channel, "welcome @luna:meow.example").await;
    mochi.ok(Action::MessageDelete { space, channel, message: own }).await;
    let (_, n) = mochi.live.say(space, channel, "@luna:meow.example look").await;
    same(&two, channel).await;
    let texts = luna.texts(space, channel).await;
    assert_eq!(texts.last().unwrap(), &(n, "@mochi:purr.example".into(), "@luna:meow.example look".into()));

    // Not someone who has no business there, and not what isn't theirs.
    luna.no(channel_create(space, Id::new(), "mine"), Code::Forbidden).await;
    luna.no(Action::SpaceDelete { space }, Code::Forbidden).await;
    mochi.no(Action::SpaceGive { space, account: luna.id }, Code::Forbidden).await;
    let mut tofu = Cat::new(&two.meow, "tofu").await;
    tofu.no(Action::MessageSend { space, channel, message: Id::new(), text: "?".into(), reply: None, thread: None, poll: None, files: vec![], secret: None, nsfw: false }, Code::NotFound).await;
    assert!(tofu.sees(&two.meow, space).await.is_none());

    // The next one of there is in the same copy, and leaving works.
    tofu.join(space, PURR).await;
    assert!(tofu.sees(&two.meow, space).await.is_some());
    luna.ok(Action::SpaceLeave { space }).await;
    soon("luna is out", || async { luna.sees(&two.meow, space).await.is_none().then_some(()) }).await;
    mochi.ok(Action::MemberKick { space, account: tofu.id, reason: String::new() }).await;
    soon("tofu is out", || async { tofu.sees(&two.meow, space).await.is_none().then_some(()) }).await;
    // With nobody left there is no copy.
    soon("the copy is gone", || async { (!anywhere(&two.meow, "before 449").await).then_some(()) }).await;
    let left: i64 = sqlx::query_scalar("select count(*) from logs where copied").fetch_one(&two.meow.db).await.unwrap();
    assert_eq!(left, 0);
}

#[sqlx::test]
async fn another_server_never_gets_what_its_people_cannot_see(db: PgPool) {
    let two = Two::new(db).await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    let (space, channel) = mochi.live.space().await;
    let (hidden, role) = (Id::new(), Id::new());
    let see = Permissions::from([Permission::ChannelSee]);
    mochi.ok(Action::RoleCreate { space, role, name: "Friends".into(), color: String::new(), can: Permissions::default() }).await;
    let rules = vec![Rule { role: space, allow: Permissions::default(), deny: see.clone() }, Rule { role, allow: see, deny: Permissions::default() }];
    mochi.ok(Action::ChannelCreate { space, channel: hidden, name: "zanzibar".into(), kind: Kind::Text, parent: None, rules }).await;
    mochi.live.say(space, hidden, "kumquat").await;
    luna.join(space, PURR).await;
    mochi.live.say(space, hidden, "tangerine").await;
    mochi.live.say(space, channel, "in the open").await;
    soon("the open one", || async { anywhere(&two.meow, "in the open").await.then_some(()) }).await;
    for word in ["zanzibar", "kumquat", "tangerine"] {
        assert!(!anywhere(&two.meow, word).await, "{word} is at meow.example");
    }
    refused(Some(luna.live.ask(|id| FromApp::Open { id, space, channel: hidden, have: 0 }).await), Code::NotFound);

    // With the role it comes, with what was said before.
    mochi.ok(Action::MemberRole { space, account: luna.id, role, has: true }).await;
    soon("the channel", || async { (luna.sees(&two.meow, space).await?.3.len() == 2).then_some(()) }).await;
    luna.back(&two.meow).await;
    let texts: Vec<String> = luna.texts(space, hidden).await.into_iter().map(|(_, _, text)| text).collect();
    assert_eq!(texts, ["kumquat", "tangerine"]);
    // Without it the copy is deleted.
    mochi.ok(Action::MemberRole { space, account: luna.id, role, has: false }).await;
    soon("nothing is left of it", || async { (!anywhere(&two.meow, "tangerine").await && !anywhere(&two.meow, "zanzibar").await).then_some(()) }).await;
    mochi.live.say(space, hidden, "persimmon").await;
    mochi.live.say(space, channel, "still open").await;
    soon("the open one", || async { anywhere(&two.meow, "still open").await.then_some(()) }).await;
    assert!(!anywhere(&two.meow, "persimmon").await);
}

#[sqlx::test]
async fn an_outage_loses_nothing(db: PgPool) {
    let Two { mut purr, mut meow } = Two::new(db).await;
    let mut mochi = Cat::new(&purr, "mochi").await;
    let mut luna = Cat::new(&meow, "luna").await;
    let (space, channel) = mochi.live.space().await;
    luna.join(space, PURR).await;
    let (first, _) = mochi.live.say(space, channel, "one").await;
    let two = Two { purr, meow };
    same(&two, channel).await;
    Two { purr, meow } = two;

    // The home is away: everything can be read, and nothing can be done.
    purr.close();
    soon("it is noticed", || async { (!meow.app.follows(PURR)).then_some(()) }).await;
    assert_eq!(luna.texts(space, channel).await.len(), 1);
    luna.no(Action::MessageSend { space, channel, message: Id::new(), text: "lost?".into(), reply: None, thread: None, poll: None, files: vec![], secret: None, nsfw: false }, Code::HomeOffline).await;
    let n = luna.texts(space, channel).await[0].0;
    luna.ok(Action::Read { space, channel, n }).await;
    purr = purr.again().await;
    purr.app.look_at_peers().await;
    soon("it is back", || async { meow.app.follows(PURR).then_some(()) }).await;
    luna.live.say(space, channel, "two").await;

    // The follower is away, and the home goes on.
    meow.close();
    mochi.back(&purr).await;
    mochi.ok(Action::MessageEdit { space, channel, message: first, text: "one, edited".into(), secret: None }).await;
    for n in 0..30 {
        mochi.live.say(space, channel, &format!("while away {n}")).await;
    }
    let other = Id::new();
    mochi.ok(channel_create(space, other, "second")).await;
    mochi.live.say(space, other, "in the second").await;
    mochi.ok(Action::SpaceChange { space, name: Some("Dogs".into()), description: None, public: None, icon: None }).await;
    meow = meow.again().await;
    let two = Two { purr, meow };
    two.connected().await;
    same(&two, channel).await;
    same(&two, other).await;
    luna.back(&two.meow).await;
    let (there, _, _, channels) = luna.sees(&two.meow, space).await.unwrap();
    assert_eq!((there.name.as_str(), channels.len()), ("Dogs", 2));

    // Thrown out while the own server was away.
    let Two { purr, mut meow } = two;
    meow.close();
    mochi.ok(Action::MemberBan { space, account: luna.id, reason: String::new() }).await;
    meow = meow.again().await;
    soon("luna is out", || async { luna.sees(&meow, space).await.is_none().then_some(()) }).await;
    luna.back(&meow).await;
    luna.no(Action::SpaceJoin { space, invite: None, server: Some(PURR.into()) }, Code::Forbidden).await;
    drop(purr);
}

/// A request signed the way `docs/protocol.md` says, written from there and not from the server's code.
#[sqlx::test]
async fn only_a_peer_is_heard_and_only_about_its_own_people(db: PgPool) {
    let two = Two::new(db).await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    let (space, channel) = mochi.live.space().await;
    luna.join(space, PURR).await;
    let (meow, nobody) = (Forger::new(2, MEOW), Forger::new(3, MEOW));
    let by = |cat: &Cat| Account { id: cat.id, name: cat.name.clone() };
    let say = |by: Account, session: Id, text: &str| PeerAsk::Do { by, session, action: Action::MessageSend { space, channel, message: Id::new(), text: text.into(), reply: None, thread: None, poll: None, files: vec![], secret: None, nsfw: false }, known: vec![] };

    // Signed as it has to be, by the server the person is of.
    assert!(matches!(meow.ask(&two.purr, &say(by(&luna), luna.session, "real")).await, Some(FromServer::Done { .. })));
    // Another key, a server nobody approved, and no signature.
    assert_eq!(nobody.ask(&two.purr, &say(by(&luna), luna.session, "forged")).await, None);
    assert_eq!(Forger::new(3, "woof.example").ask(&two.purr, &say(by(&luna), luna.session, "forged")).await, None);
    let (address, body) = (format!("{}/api/v1/peer/ask", own(&two.purr)), encode(&say(by(&luna), luna.session, "forged")));
    assert_eq!(send(&two.purr, &address, vec![], body.clone()).await, None);
    // The same request twice, one that is old, one for another address or method, and one with something else in it.
    let headers = meow.headers("POST", &address, &body, now(), &nonce());
    assert!(send(&two.purr, &address, headers.clone(), body.clone()).await.is_some());
    assert_eq!(send(&two.purr, &address, headers, body.clone()).await, None);
    for (at, method, signed) in [(now() - 400, "POST", address.as_str()), (now() + 400, "POST", &address), (now(), "GET", &address), (now(), "POST", "http://meow.example/api/v1/peer/ask"), (now(), "POST", &address.replace("ask", "live"))] {
        assert_eq!(send(&two.purr, &address, meow.headers(method, signed, &body, at, &nonce()), body.clone()).await, None, "{at} {method} {signed}");
    }
    let headers = meow.headers("POST", &address, &body, now(), &nonce());
    assert_eq!(send(&two.purr, &address, headers, encode(&say(by(&luna), luna.session, "swapped"))).await, None);

    // As someone who isn't its own, under a name that isn't theirs, or as someone else's ID.
    refused(meow.ask(&two.purr, &say(by(&mochi), mochi.session, "as mochi")).await, Code::Forbidden);
    refused(meow.ask(&two.purr, &say(Account { id: mochi.id, name: luna.name.clone() }, luna.session, "as mochi")).await, Code::Conflict);
    refused(meow.ask(&two.purr, &say(Account { id: luna.id, name: "@tofu:meow.example".into() }, luna.session, "as tofu")).await, Code::Conflict);
    // Someone it made up may not write where they aren't a member.
    refused(meow.ask(&two.purr, &say(Account { id: Id::new(), name: "@ghost:meow.example".into() }, luna.session, "a ghost")).await, Code::NotFound);
    // Things that are only for people of the server itself.
    let by_luna = |action: Action| PeerAsk::Do { by: by(&luna), session: luna.session, action, known: vec![] };
    refused(meow.ask(&two.purr, &by_luna(Action::SpaceCreate { space: Id::new(), name: "Mine".into() })).await, Code::NotFound);
    refused(meow.ask(&two.purr, &by_luna(make(Id::new(), Audience::Public, "here?"))).await, Code::NotFound);
    for query in [Query::Keys {}, Query::Members { space, after: None }, Query::Feed { feed: Feed::Home, before: None, files: false, videos: false, mine: false }, Query::Activity { before: None, mentions: false }] {
        refused(meow.ask(&two.purr, &PeerAsk::Get { by: by(&luna), session: luna.session, query }).await, Code::NotFound);
    }
    // purr.example has something done to its own Space on meow.example, which only has a copy.
    let purr = Forger::new(1, PURR);
    let copied = PeerAsk::Do { by: by(&mochi), session: mochi.session, action: Action::MessageSend { space, channel, message: Id::new(), text: "into the copy".into(), reply: None, thread: None, poll: None, files: vec![], secret: None, nsfw: false }, known: vec![] };
    refused(purr.ask(&two.meow, &copied).await, Code::NotFound);
    refused(purr.ask(&two.meow, &PeerAsk::Before { space, channel, before: i64::MAX }).await, Code::NotFound);
    // Messages of a Space nobody of theirs is in.
    let (other, its) = mochi.live.space().await;
    refused(meow.ask(&two.purr, &PeerAsk::Before { space: other, channel: its, before: i64::MAX }).await, Code::NotFound);
    refused(meow.ask(&two.purr, &PeerAsk::Before { space, channel: its, before: i64::MAX }).await, Code::NotFound);
    let texts: Vec<String> = mochi.texts(space, channel).await.into_iter().map(|(_, _, text)| text).collect();
    assert_eq!(texts, ["real", "forged"], "only the one that was sent twice, once");
}

#[sqlx::test]
async fn nobody_is_put_into_a_space_by_its_server(db: PgPool) {
    let two = Two::new(db).await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    let tofu = Cat::new(&two.meow, "tofu").await;
    let (space, _) = mochi.live.space().await;
    luna.join(space, PURR).await;
    // Whoever runs purr.example can write anything into their own tables.
    let meow = Forger::new(2, MEOW);
    let joined = PeerAsk::Do { by: Account { id: tofu.id, name: tofu.name.clone() }, session: tofu.session, action: Action::SpaceJoin { space, invite: None, server: None }, known: vec![] };
    assert!(matches!(meow.ask(&two.purr, &joined).await, Some(FromServer::Done { .. })));
    mochi.ok(Action::SpaceChange { space, name: Some("After".into()), description: None, public: None, icon: None }).await;
    soon("the change", || async { (luna.sees(&two.meow, space).await?.0.name == "After").then_some(()) }).await;
    assert!(tofu.sees(&two.meow, space).await.is_none(), "tofu never asked to be there");
}

#[sqlx::test]
async fn files_go_with_what_they_are_in(db: PgPool) {
    let two = Two::new(db).await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    let mut tofu = Cat::new(&two.meow, "tofu").await;
    let (space, channel) = mochi.live.space().await;
    luna.join(space, PURR).await;

    let (bytes, theirs) = (png(60, 40, 1), png(50, 30, 2));
    let file = upload(&two.purr, &mochi.token, &bytes).await;
    mochi.live.attach(space, channel, "look", vec![file.clone()]).await.unwrap();
    soon("the message", || async { anywhere(&two.meow, file.hash()).await.then_some(()) }).await;
    let query = luna.live.address(&file.media).await.expect("an address");
    let answer = two.meow.fetch(&file.media, &query).await;
    assert_eq!((answer.status().as_u16(), answer.headers()["content-type"].to_str().unwrap()), (200, "image/png"));
    assert_eq!(answer.bytes().await.unwrap(), bytes);
    assert_eq!(tofu.live.address(&file.media).await, None, "tofu isn't in there");
    // Once it is here, its home may be away.
    let other = upload(&two.meow, &luna.token, &theirs).await;
    luna.live.attach(space, channel, "mine", vec![other.clone()]).await.unwrap();
    soon("it is fetched without anyone looking", || async { sqlx::query_scalar::<_, bool>("select here from media where hash = $1").bind(other.hash()).fetch_optional(&two.purr.db).await.unwrap().filter(|here| *here) }).await;
    let query = mochi.live.address(&other.media).await.expect("an address");
    assert_eq!(two.purr.fetch(&other.media, &query).await.bytes().await.unwrap(), theirs);
    // Forwarded from there into a Space that lives here.
    let (own, there) = luna.live.space().await;
    luna.live.attach(own, there, "look at this", vec![file.clone()]).await.unwrap();

    // The Space's own picture, for its people there and for who only has an invite.
    let face = upload(&two.purr, &mochi.token, &png(40, 40, 9)).await;
    mochi.ok(Action::SpaceChange { space, name: None, description: None, public: None, icon: Some(face.media.clone()) }).await;
    soon("the picture", || async { sqlx::query_scalar::<_, Option<String>>("select icon from spaces where id = $1").bind(space.0).fetch_one(&two.meow.db).await.unwrap().filter(|icon| icon == face.hash()).map(drop) }).await;
    let query = tofu.live.address(&face.media).await.expect("an address");
    assert_eq!(two.meow.fetch(&face.media, &query).await.bytes().await.unwrap(), png(40, 40, 9));

    // A channel's goes to those who are in there.
    let sign = upload(&two.purr, &mochi.token, &png(30, 30, 8)).await;
    mochi.ok(Action::ChannelChange { space, channel, name: None, topic: None, slowmode: None, nsfw: None, no_players: None, icon: Some(sign.media.clone()) }).await;
    soon("the channel's picture", || async { sqlx::query_scalar::<_, Option<String>>("select icon from channels where id = $1").bind(channel.0).fetch_one(&two.meow.db).await.expect("the channel").filter(|icon| icon == sign.hash()).map(drop) }).await;
    let query = luna.live.address(&sign.media).await.expect("an address");
    assert_eq!(two.meow.fetch(&sign.media, &query).await.bytes().await.expect("all of it"), png(30, 30, 8));
    assert_eq!(tofu.live.address(&sign.media).await, None);

    // Not one they don't have.
    let secret = upload(&two.meow, &tofu.token, &png(20, 20, 3)).await;
    assert_eq!(luna.live.attach(space, channel, "tofu's", vec![secret]).await, Err(Code::NotFound));
    // Nor one that is there but nobody showed them, however well its hash is known.
    let hidden = upload(&two.purr, &mochi.token, &png(20, 20, 4)).await;
    assert_eq!(luna.live.attach(space, channel, "mochi's", vec![hidden.clone()]).await, Err(Code::NotFound));
    let meow = Forger::new(2, MEOW);
    let action = Action::MessageSend { space, channel, message: Id::new(), text: "mochi's".into(), reply: None, thread: None, poll: None, files: vec![hidden.clone()], secret: None, nsfw: false };
    let stolen = PeerAsk::Do { by: Account { id: luna.id, name: luna.name.clone() }, session: luna.session, action, known: vec![hidden] };
    refused(meow.ask(&two.purr, &stolen).await, Code::NotFound);
}

#[sqlx::test]
async fn pages_and_guestbooks_work_between_servers(db: PgPool) {
    let two = Two::new(db).await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    let mut tofu = Cat::new(&two.purr, "tofu").await;
    let (wall, art) = (upload(&two.purr, &mochi.token, &png(20, 20, 1)).await, upload(&two.purr, &mochi.token, &png(20, 20, 2)).await);
    let style = PageStyle { background: Background::Picture { file: wall.clone(), fit: Fit::Tile }, heading: Font::Comic, ..PageStyle::default() };
    let friend = |account| Person { account, name: String::new(), display: String::new(), avatar: None, color: None };
    let page = Page(vec![
        PageBlock::Gallery { title: "Art".into(), side: Side::Left, albums: vec![Album { pieces: vec![Piece { file: art.clone(), mature: true, ..Piece::default() }], ..Album::default() }] },
        PageBlock::Friends { title: String::new(), side: Side::Right, people: vec![friend(tofu.id)] },
        PageBlock::Guestbook { title: "Say hi".into(), side: Side::Right, followed: false, wait: 0, words: vec!["dog".into()] },
    ]);
    mochi.ok(Action::ProfileChange { display: None, bio: None, color: None, avatar: None, banner: None, page: Some(page), style: Some(Box::new(style)), plain: false }).await;
    tofu.ok(Action::FollowPerson { account: mochi.id, following: true }).await;

    let Ok(Answer::Profile { profile, .. }) = luna.live.get(Query::Profile { name: "@mochi:purr.example".into() }).await else { panic!() };
    let look = profile.style.unwrap();
    assert_eq!((look.heading, look.picture().unwrap().hash()), (Font::Comic, wall.hash()));
    assert!(matches!(&profile.page.0[1], PageBlock::Friends { people, .. } if people.len() == 1 && people[0].name == tofu.name), "{:?}", profile.page);
    assert!(matches!(&profile.page.0[2], PageBlock::Guestbook { words, .. } if words.is_empty()));
    for file in [&wall, &art] {
        let query = luna.live.address(&format!("{PURR}/{}", file.hash())).await.expect("an address");
        assert_eq!(two.meow.fetch(&format!("{PURR}/{}", file.hash()), &query).await.status().as_u16(), 200);
    }
    // Written there by someone of here, read by both, and taken out again.
    let signature = Id::new();
    luna.ok(Action::GuestbookSign { account: mochi.id, signature, text: "From afar".into() }).await;
    assert!(luna.live.act(Action::GuestbookSign { account: mochi.id, signature: Id::new(), text: "a dog".into() }).await.is_err());
    for cat in [&mut mochi, &mut luna] {
        let Ok(Answer::Guestbook { signatures, .. }) = cat.live.get(Query::Guestbook { account: profile.person.account, before: None }).await else { panic!() };
        assert_eq!(signatures.iter().map(|one| (one.id, one.by.name.as_str(), one.text.as_str())).collect::<Vec<_>>(), [(signature, "@luna:meow.example", "From afar")]);
    }
    tofu.ok(Action::GuestbookRemove { account: mochi.id, signature }).await;
    let left = async |db: &PgPool| sqlx::query_scalar::<_, i64>("select count(*) from guestbook").fetch_one(db).await.unwrap();
    assert_eq!(left(&two.purr.db).await, 1, "not by anybody");
    luna.ok(Action::GuestbookRemove { account: mochi.id, signature }).await;
    assert_eq!((left(&two.purr.db).await, left(&two.meow.db).await), (0, 0));
}

/// The newest thing that happened to someone, once there is any.
async fn first(cat: &mut Cat) -> Activity {
    for _ in 0..200 {
        if let Some(one) = cat.activity().await.into_iter().next() {
            return one;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("nothing happened to {}", cat.name)
}

#[sqlx::test]
async fn circles_tags_and_commissions_work_between_servers(db: PgPool) {
    let two = Two::new(db).await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    let mut nori = Cat::new(&two.meow, "nori").await;
    assert!(luna.live.get(Query::Profile { name: "@mochi:purr.example".into() }).await.is_ok());
    luna.ok(Action::FollowPerson { account: mochi.id, following: true }).await;
    let person = |account| Some(Person { account, name: String::new(), display: String::new(), avatar: None, color: None });
    let (job, buyer) = (Id::new(), luna.id);
    let page = |taking| Action::ProfileChange { display: None, bio: None, color: None, avatar: None, banner: None, style: None, plain: false, page: Some(Page(vec![PageBlock::Commissions {
        title: String::new(), side: Side::Right, taking, note: String::new(), stages: vec!["Done".into()], offers: vec![], jobs: vec![Commission { id: job, title: "A cat".into(), stage: 0, client: person(buyer), agreed: false }],
    }])) };
    mochi.ok(page(Taking::Closed)).await;
    let look = async |cat: &mut Cat| {
        let Ok(Answer::Profile { profile, .. }) = cat.live.get(Query::Profile { name: "@mochi:purr.example".into() }).await else { panic!() };
        let PageBlock::Commissions { taking, jobs, .. } = &profile.page.0[0] else { panic!("{:?}", profile.page) };
        (profile.followers, profile.follows, profile.waiting, *taking, jobs[0].client.as_ref().map(|client| client.name.clone()))
    };
    // The artist's server knows who follows them, and tells only the client that it is for them.
    assert_eq!(look(&mut luna).await, (Some(1), Some(0), false, Taking::Closed, Some("@luna:meow.example".into())));
    assert_eq!(look(&mut nori).await, (Some(1), Some(0), false, Taking::Closed, None));
    let Ok(Answer::People { people, .. }) = nori.live.get(Query::Circle { account: mochi.id, following: false, after: None }).await else { panic!() };
    assert_eq!(people.iter().map(|person| person.name.as_str()).collect::<Vec<_>>(), ["@luna:meow.example"]);

    luna.ok(Action::CommissionAgree { account: mochi.id, commission: job, title: "A cat".into(), agree: true }).await;
    assert_eq!(look(&mut nori).await.4, Some("@luna:meow.example".into()));
    nori.ok(Action::CommissionWait { account: mochi.id, on: true }).await;
    assert!(look(&mut nori).await.2);
    mochi.ok(page(Taking::Open)).await;
    let told = first(&mut nori).await;
    assert_eq!((told.what, told.by.name.as_str()), (Happened::Open, "@mochi:purr.example"));
    assert!(luna.activity().await.is_empty());

    // Someone elsewhere is in a picture, and hears of it from their own server.
    let picture = upload(&two.purr, &mochi.token, &png(20, 20, 1)).await;
    let (post, people) = (Id::new(), vec![Tagged { name: "@luna:meow.example".into(), x: 5, y: 6 }]);
    mochi.ok(Action::PostCreate { post, audience: Audience::Public, text: "us".into(), files: vec![File { people: people.clone(), ..picture }], repost: None, video: None, nsfw: false, warning: String::new() }).await;
    let told = first(&mut luna).await;
    assert_eq!((told.what, told.post), (Happened::Tagged, post));
    assert_eq!(luna.one(post).await.unwrap().0.files[0].people, people);
}

#[sqlx::test]
async fn posts_of_followed_people_come_by_themselves(db: PgPool) {
    let two = Two::new(db).await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    let old = mochi.post(Audience::Public, "from before").await;
    mochi.ok(Action::ProfileChange { display: Some("Mochi the Cat".into()), bio: Some("I nap".into()), color: None, avatar: None, banner: None, page: None, style: None, plain: false }).await;

    let Ok(Answer::Profile { profile, .. }) = luna.live.get(Query::Profile { name: "@mochi:purr.example".into() }).await else { panic!() };
    assert_eq!((profile.person.display.as_str(), profile.bio.as_str(), profile.person.account), ("Mochi the Cat", "I nap", mochi.id));
    luna.ok(Action::FollowPerson { account: mochi.id, following: true }).await;
    assert_eq!(luna.page(Feed::Person(mochi.id), None).await.len(), 1);
    let new = mochi.post(Audience::Followers, "for those who follow").await;
    let all = mochi.post(Audience::Public, "for everyone").await;
    mochi.post(Audience::OnlyMe, "for nobody").await;
    let ids = |posts: Vec<Post>| posts.into_iter().map(|post| post.id).collect::<Vec<_>>();
    soon("the posts", || async { (sqlx::query_scalar::<_, i64>("select count(*) from posts").fetch_one(&two.meow.db).await.unwrap() == 3).then_some(()) }).await;
    assert_eq!(ids(luna.page(Feed::Home, None).await), [all, new, old]);
    assert!(!anywhere(&two.meow, "for nobody").await);
    // What everyone sees here is only of here, unless both want it.
    assert!(luna.page(Feed::Everyone, None).await.is_empty());

    // What they do with it is done there, and mochi hears of it.
    luna.ok(Action::PostLike { post: all, liked: true }).await;
    let comment = Id::new();
    luna.ok(Action::CommentCreate { post: all, comment, text: "purr".into(), reply: None, files: vec![] }).await;
    let (post, comments) = mochi.one(all).await.unwrap();
    assert_eq!((post.likes, post.comments, comments[0].by.name.as_str()), (1, 1, "@luna:meow.example"));
    // And of being followed.
    assert_eq!(mochi.activity().await.len(), 3);
    let (post, comments) = luna.one(all).await.unwrap();
    assert_eq!((post.likes, post.liked, comments.len()), (1, true, 1));
    // And luna of the answer.
    mochi.ok(Action::CommentCreate { post: all, comment: Id::new(), text: "thank you".into(), reply: Some(comment), files: vec![] }).await;
    mochi.post(Audience::Public, "look @luna:meow.example").await;
    for _ in 0..200 {
        if luna.activity().await.len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let heard: Vec<(Happened, String)> = luna.activity().await.into_iter().map(|one| (one.what, one.text)).collect();
    assert_eq!(heard, [(Happened::Mention, "look @luna:meow.example".into()), (Happened::Reply, "thank you".into())]);

    // Changes and deletions come too.
    mochi.ok(Action::PostEdit { post: all, text: "for everyone, edited".into(), video: None }).await;
    mochi.ok(Action::PostDelete { post: new }).await;
    soon("both", || async { (anywhere(&two.meow, "everyone, edited").await && !anywhere(&two.meow, "those who follow").await).then_some(()) }).await;
    // Not any more after unfollowing.
    luna.ok(Action::FollowPerson { account: mochi.id, following: false }).await;
    mochi.post(Audience::Public, "after that").await;
    mochi.post(Audience::Followers, "nor this").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!anywhere(&two.meow, "after that").await && !anywhere(&two.meow, "nor this").await);
}

#[sqlx::test]
async fn everyones_posts_are_shared_when_both_admins_want_it(db: PgPool) {
    let two = Two::new(db).await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    mochi.post(Audience::Public, "before sharing").await;
    share_with_peer(&two.meow.db, PURR, true).await.unwrap();
    two.meow.app.look_at_peers().await;
    two.connected().await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(luna.page(Feed::Everyone, None).await.is_empty(), "purr.example hasn't agreed");
    two.share().await;
    mochi.post(Audience::Public, "after sharing").await;
    mochi.post(Audience::Followers, "only for some").await;
    soon("both", || async { (anywhere(&two.meow, "before sharing").await && anywhere(&two.meow, "after sharing").await).then_some(()) }).await;
    let texts: Vec<String> = luna.page(Feed::Everyone, None).await.into_iter().map(|post| post.text).collect();
    assert_eq!(texts, ["after sharing", "before sharing"]);
    // For who is signed in, there too, and for nobody else.
    let inside = mochi.post(Audience::SignedIn, "behind the door").await;
    soon("it", || async { anywhere(&two.meow, "behind the door").await.then_some(()) }).await;
    assert_eq!(luna.page(Feed::Everyone, None).await[0].audience, Audience::SignedIn);
    for server in [&two.purr, &two.meow] {
        let feed = server.http.get(format!("http://{}/api/v1/public/feed", server.address)).send().await.unwrap().text().await.unwrap();
        assert!(feed.contains("after sharing") && !feed.contains("behind the door"), "{feed}");
        assert_eq!(server.http.get(format!("http://{}/api/v1/public/posts/{inside}", server.address)).send().await.unwrap().status(), 404);
    }
    let story = Id::new();
    luna.ok(Action::StoryCreate { story, text: "a nap".into(), file: None }).await;
    soon("the story", || async { anywhere(&two.purr, "a nap").await.then_some(()) }).await;
    assert!(!anywhere(&two.meow, "only for some").await);
    // One of them changes their mind.
    share_with_peer(&two.purr.db, MEOW, false).await.unwrap();
    two.purr.app.look_at_peers().await;
    two.connected().await;
    soon("no more", || async { (!sqlx::query_scalar::<_, bool>("select theirs from peers").fetch_one(&two.meow.db).await.unwrap()).then_some(()) }).await;
    assert!(luna.page(Feed::Everyone, None).await.is_empty());
}

#[sqlx::test]
async fn a_spaces_posts_and_what_is_on_them(db: PgPool) {
    let two = Two::new(db).await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    let mut tofu = Cat::new(&two.meow, "tofu").await;
    let (space, _) = mochi.live.space().await;
    let old = mochi.post(Audience::Space(space), "for cats").await;
    luna.join(space, PURR).await;
    assert_eq!(luna.page(Feed::Space(space), None).await.iter().map(|post| post.id).collect::<Vec<_>>(), [old]);
    // One of luna's lives where the Space does, and has her picture.
    let bytes = png(40, 30, 9);
    let file = upload(&two.meow, &luna.token, &bytes).await;
    let post = Id::new();
    luna.ok(Action::PostCreate { post, audience: Audience::Space(space), text: "from meow".into(), files: vec![file.clone()], repost: None, video: None, nsfw: false, warning: String::new() }).await;
    let there = mochi.one(post).await.unwrap().0;
    assert_eq!((there.by.name.as_str(), there.files.len()), ("@luna:meow.example", 1));
    assert_eq!(luna.one(post).await.unwrap().0.text, "from meow");
    let query = mochi.live.address(&file.media).await.expect("an address");
    assert_eq!(two.purr.fetch(&file.media, &query).await.bytes().await.unwrap(), bytes);
    // Not for someone who isn't in it, on either server.
    assert_eq!(tofu.one(post).await.err(), Some(Code::NotFound));
    assert_eq!(tofu.live.get(Query::Feed { feed: Feed::Space(space), before: None, files: false, videos: false, mine: false }).await, Err(Code::NotFound));
    tofu.no(Action::PostLike { post, liked: true }, Code::NotFound).await;
    // A comment with a picture, which is only passed through.
    let shown = upload(&two.purr, &mochi.token, &png(33, 21, 5)).await;
    mochi.ok(Action::CommentCreate { post, comment: Id::new(), text: "nice".into(), reply: None, files: vec![shown.clone()] }).await;
    let (_, comments) = luna.one(post).await.unwrap();
    assert_eq!(comments[0].files[0].hash(), shown.hash());
    let query = luna.live.address(&shown.media).await.expect("an address");
    assert_eq!(two.meow.fetch(&shown.media, &query).await.status(), 200);
    assert_eq!(tofu.live.address(&shown.media).await, None);
    // Whoever leaves sees nothing of it any more.
    luna.ok(Action::SpaceLeave { space }).await;
    soon("the copies are gone", || async { (!anywhere(&two.meow, "for cats").await && !anywhere(&two.meow, "from meow").await).then_some(()) }).await;
    assert_eq!(luna.live.address(&shown.media).await, None);
}

#[sqlx::test]
async fn pages_of_a_feed_on_another_server(db: PgPool) {
    let two = Two::new(db).await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    let mut all = Vec::new();
    for n in 0..50 {
        all.insert(0, mochi.post(Audience::Public, &format!("post {n}")).await);
    }
    let Ok(Answer::Profile { .. }) = luna.live.get(Query::Profile { name: "@mochi:purr.example".into() }).await else { panic!() };
    let (mut found, mut before) = (Vec::new(), None);
    loop {
        let page = luna.page(Feed::Person(mochi.id), before).await;
        let Some(last) = page.last() else { break };
        before = Some(last.n);
        found.extend(page.iter().map(|post| post.id));
    }
    assert_eq!(found, all);
    // Reposted here, it stays what it is.
    let repost = Id::new();
    luna.ok(Action::PostCreate { post: repost, audience: Audience::Public, text: "look".into(), files: vec![], repost: Some(all[0]), video: None, nsfw: false, warning: String::new() }).await;
    let shown = luna.one(repost).await.unwrap().0;
    assert_eq!((shown.original.as_ref().unwrap().id, shown.original.unwrap().by.name.as_str()), (all[0], "@mochi:purr.example"));
    mochi.ok(Action::PostDelete { post: all[0] }).await;
    soon("the original is gone", || async { (!anywhere(&two.meow, "post 49").await).then_some(()) }).await;
    let shown = luna.one(repost).await.unwrap().0;
    assert!(shown.repost && shown.original.is_none());
}

#[sqlx::test]
async fn what_happens_while_a_server_is_away_waits_for_it(db: PgPool) {
    let two = Two::new(db).await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    let post = mochi.post(Audience::Public, "a question").await;
    let Ok(Answer::Profile { .. }) = luna.live.get(Query::Profile { name: "@mochi:purr.example".into() }).await else { panic!() };
    luna.ok(Action::FollowPerson { account: mochi.id, following: true }).await;
    assert_eq!(luna.page(Feed::Person(mochi.id), None).await.len(), 1);
    let comment = Id::new();
    luna.ok(Action::CommentCreate { post, comment, text: "what?".into(), reply: None, files: vec![] }).await;
    let Two { purr, mut meow } = two;
    meow.close();
    soon("it is noticed", || async { (!purr.app.follows(MEOW)).then_some(()) }).await;
    mochi.ok(Action::CommentCreate { post, comment: Id::new(), text: "this".into(), reply: Some(comment), files: vec![] }).await;
    let later = mochi.post(Audience::Public, "while you were out @luna:meow.example").await;
    let waiting: i64 = sqlx::query_scalar("select count(*) from outbox").fetch_one(&purr.db).await.unwrap();
    assert_eq!(waiting, 2);
    let meow = meow.again().await;
    soon("both are told", || async { (sqlx::query_scalar::<_, i64>("select count(*) from outbox").fetch_one(&purr.db).await.unwrap() == 0).then_some(()) }).await;
    luna.back(&meow).await;
    let heard: Vec<(Happened, String)> = luna.activity().await.into_iter().map(|one| (one.what, one.text)).collect();
    assert_eq!(heard, [(Happened::Mention, "while you were out @luna:meow.example".into()), (Happened::Reply, "this".into())]);
    soon("the post", || async { sqlx::query_scalar::<_, bool>("select true from posts where id = $1").bind(later.0).fetch_optional(&meow.db).await.unwrap() }).await;
}

#[sqlx::test]
async fn calls_are_on_the_server_of_the_space(db: PgPool) {
    let (first, second) = beside(&db).await;
    let calls = Livekit { address: "wss://calls.purr.example".parse().unwrap(), inside: "http://127.0.0.1:9".parse().unwrap(), key: "key".into(), secret: "a secret of enough length, really".into() };
    let two = Two { purr: server_called(first, PURR, 1, |config| config.voice = Some(calls)).await, meow: server_called(second, MEOW, 2, |_| {}).await };
    approve(&two.purr, &two.meow).await;
    approve(&two.meow, &two.purr).await;
    two.connected().await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    let (space, _) = mochi.live.space().await;
    let channel = Id::new();
    mochi.ok(Action::ChannelCreate { space, channel, name: "sofa".into(), kind: Kind::Voice, parent: None, rules: vec![] }).await;
    luna.join(space, PURR).await;
    let Ok(Answer::Voice { address, .. }) = luna.live.get(Query::Voice { space, channel }).await else { panic!() };
    assert!(address.starts_with("wss://calls.purr.example"), "{address}");
    // Which the pages of meow.example may connect to since they know each other.
    assert!(two.meow.app.policy().contains("wss://calls.purr.example"), "{}", two.meow.app.policy());
    let mut tofu = Cat::new(&two.meow, "tofu").await;
    assert_eq!(tofu.live.get(Query::Voice { space, channel }).await, Err(Code::NotFound));
}

#[sqlx::test]
async fn a_dm_between_servers(db: PgPool) {
    let two = Two::new(db).await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    let (mochis, by_mochi) = keys(&mut mochi, 10).await;
    let (lunas, by_luna) = keys(&mut luna, 20).await;
    let dm = Id::new();
    luna.no(Action::DmStart { space: dm, channel: Id::new(), people: vec![mochi.id] }, Code::NotFound).await;
    let (cats, _) = mochi.live.space().await;
    luna.join(cats, PURR).await;

    // Whoever starts it, there is one, on one of the two servers.
    let find = async |server: &Server, cat: &Cat| {
        let mut live = server.live().await;
        live.hello(&cat.token, &[]).await;
        let (_, first) = (live.next().await, live.next().await);
        let FromServer::Snapshot { state: Snapshot::Account { spaces, .. }, .. } = first else { panic!() };
        let mut dms = Vec::new();
        for _ in spaces {
            let FromServer::Snapshot { state: Snapshot::Space { space, channels, .. }, .. } = live.next().await else { panic!() };
            if space.dm.is_some() {
                dms.push((space.id, channels[0].id));
            }
        }
        dms
    };
    luna.ok(Action::DmStart { space: dm, channel: Id::new(), people: vec![mochi.id] }).await;
    let (space, channel) = find(&two.meow, &luna).await[0];
    mochi.ok(Action::DmStart { space: Id::new(), channel: Id::new(), people: vec![luna.id] }).await;
    soon("mochi has it", || async { (find(&two.purr, &mochi).await == [(space, channel)]).then_some(()) }).await;
    assert_eq!(find(&two.meow, &luna).await, [(space, channel)]);

    // Each gets the other's keys, with a package of their device to start a group with.
    let (first, second) = (mochi.id, luna.id);
    for (cat, own, other) in [(&mut mochi, 10u8, second), (&mut luna, 20, first)] {
        let Ok(Answer::DmKeys { people, .. }) = cat.live.get(Query::DmKeys { space, claim: true }).await else { panic!() };
        assert_eq!(people.len(), 2, "own {own}");
        let theirs = people.iter().find(|person| person.keys.account == other).unwrap();
        assert_eq!(theirs.devices.iter().filter(|device| device.package.is_some()).count(), 1);
    }
    let seal = |cat: Id, keys: &AccountKeys| Seal { account: cat, to: keys.archive.clone(), sealed: bytes(1, 80) };
    for (text, from) in [("m", &by_mochi), ("l", &by_luna)] {
        let secret = Secret { body: ByteBuf::from(text.repeat(256).into_bytes()), seals: vec![seal(mochi.id, &mochis), seal(luna.id, &lunas)], mls: None, from: from.clone(), signed: bytes(0, 64) };
        let action = Action::MessageSend { space, channel, message: Id::new(), text: String::new(), reply: None, thread: None, poll: None, files: vec![], secret: Some(Box::new(secret)), nsfw: false };
        if text == "m" { mochi.ok(action).await } else { luna.ok(action).await };
    }
    same(&two, channel).await;
    for cat in [&mut mochi, &mut luna] {
        let (_, _, messages) = cat.live.open(space, channel, 0).await;
        assert_eq!(messages.len(), 2);
        for message in messages {
            let secret = message.secret.unwrap();
            assert_eq!(secret.seals.iter().map(|seal| seal.account).collect::<Vec<_>>(), [cat.id], "only one's own");
        }
    }
    // The server that only has a copy has no way in for the other.
    let copy = if sqlx::query_scalar::<_, bool>("select home is not null from spaces where id = $1").bind(space.0).fetch_one(&two.purr.db).await.unwrap() { &two.purr } else { &two.meow };
    let secrets: Vec<Vec<u8>> = sqlx::query_scalar("select secret from messages where secret is not null").fetch_all(&copy.db).await.unwrap();
    for secret in secrets {
        assert_eq!(decode::<Secret>(&secret).unwrap().seals.len(), 1);
    }
}

#[sqlx::test]
async fn a_removed_server_is_out(db: PgPool) {
    let two = Two::new(db).await;
    two.share().await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    let (space, channel) = mochi.live.space().await;
    luna.join(space, PURR).await;
    luna.live.say(space, channel, "luna was here").await;
    luna.post(Audience::Public, "a post of luna's").await;
    let (own, its) = luna.live.space().await;
    mochi.join(own, MEOW).await;
    luna.live.say(own, its, "at meow").await;
    soon("the message", || async { anywhere(&two.purr, "at meow").await.then_some(()) }).await;
    soon("the post", || async { anywhere(&two.purr, "a post of luna").await.then_some(()) }).await;

    assert!(remove_peer(&two.purr.db, MEOW).await.unwrap());
    two.purr.app.look_at_peers().await;
    assert!(!two.purr.app.follows(MEOW));
    assert!(!anywhere(&two.purr, "a post of luna").await && !anywhere(&two.purr, "at meow").await);
    assert!(mochi.sees(&two.purr, own).await.is_none());
    let members: i64 = sqlx::query_scalar("select count(*) from members where space = $1").bind(space.0).fetch_one(&two.purr.db).await.unwrap();
    assert_eq!(members, 1, "luna is out");
    mochi.back(&two.purr).await;
    assert_eq!(mochi.texts(space, channel).await.len(), 1, "what luna wrote stays");
    let meow = Forger::new(2, MEOW);
    assert_eq!(meow.ask(&two.purr, &PeerAsk::Before { space, channel, before: i64::MAX }).await, None);
    luna.no(Action::MessageSend { space, channel, message: Id::new(), text: "?".into(), reply: None, thread: None, poll: None, files: vec![], secret: None, nsfw: false }, Code::HomeOffline).await;
    luna.no(Action::SpaceJoin { space: Id::new(), invite: None, server: Some("nowhere.example".into()) }, Code::HomeOffline).await;
}

#[sqlx::test]
async fn servers_stay_in_step_while_everything_changes(db: PgPool) {
    let Two { purr, mut meow } = Two::new(db).await;
    let mut mochi = Cat::new(&purr, "mochi").await;
    let mut luna = Cat::new(&meow, "luna").await;
    let (space, channel) = mochi.live.space().await;
    luna.join(space, PURR).await;
    for round in 0..4 {
        for n in 0..25 {
            let (message, _) = mochi.live.say(space, channel, &format!("{round} {n}")).await;
            if n % 5 == 0 {
                mochi.ok(Action::MessageEdit { space, channel, message, text: format!("{round} {n} edited"), secret: None }).await;
            }
            if n % 7 == 0 {
                mochi.ok(Action::MessageDelete { space, channel, message }).await;
            }
        }
        meow.close();
        mochi.live.say(space, channel, "in between").await;
        meow = meow.again().await;
        luna.back(&meow).await;
        soon("it is back", || async { meow.app.follows(PURR).then_some(()) }).await;
        luna.live.say(space, channel, &format!("luna {round}")).await;
    }
    let two = Two { purr, meow };
    same(&two, channel).await;
    let copied: (i64, i64) = sqlx::query_as("select count(*), count(distinct n) from messages where channel = $1 and not deleted").bind(channel.0).fetch_one(&two.meow.db).await.unwrap();
    assert_eq!(copied, (92, 92));
}

async fn member(server: &Server, space: Id, account: Id) -> Option<i32> {
    sqlx::query_scalar("select 1 from members where space = $1 and account = $2").bind(space.0).bind(account.0).fetch_optional(&server.db).await.unwrap()
}

#[sqlx::test]
async fn coming_back_while_the_copy_is_behind(db: PgPool) {
    let (two, link) = Two::through(db).await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    let (space, channel) = mochi.live.space().await;
    luna.join(space, PURR).await;
    for again in ["thrown out", "left"] {
        // Her server hears of the going and of the coming back in one go.
        link.hold_live(true);
        let her = luna.id;
        let mut also = Cat::on(&two.meow, luna.token.clone()).await;
        tokio::join!(
            async {
                if again == "left" {
                    also.ok(Action::SpaceLeave { space }).await;
                } else {
                    mochi.ok(Action::MemberKick { space, account: her, reason: String::new() }).await;
                }
            },
            async {
                // Once it has been done at home.
                soon("she is gone there", || async { member(&two.purr, space, her).await.is_none().then_some(()) }).await;
                tokio::join!(luna.join(space, PURR), async {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    link.hold_live(false);
                });
            }
        );
        mochi.live.say(space, channel, again).await;
        same(&two, channel).await;
        luna.back(&two.meow).await;
        assert!(luna.sees(&two.meow, space).await.is_some(), "{again}: she is in it at home, and has no copy");
        assert!(mochi.sees(&two.purr, space).await.is_some());
    }
    // And out again for good: her server forgets that she asked.
    mochi.ok(Action::MemberKick { space, account: luna.id, reason: String::new() }).await;
    soon("she is out", || async { luna.sees(&two.meow, space).await.is_none().then_some(()) }).await;
    let asked: i64 = sqlx::query_scalar("select count(*) from joins").fetch_one(&two.meow.db).await.unwrap();
    assert_eq!(asked, 0);
}

#[sqlx::test]
async fn done_is_said_once_it_shows_here(db: PgPool) {
    let (two, link) = Two::through(db).await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    let (space, channel) = mochi.live.space().await;
    luna.join(space, PURR).await;
    link.hold_live(true);
    let released = std::sync::atomic::AtomicBool::new(false);
    tokio::join!(
        async {
            luna.live.say(space, channel, "is it there?").await;
            assert!(released.load(std::sync::atomic::Ordering::Relaxed), "done before her server had it");
            assert_eq!(luna.texts(space, channel).await.len(), 1);
        },
        async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            released.store(true, std::sync::atomic::Ordering::Relaxed);
            link.hold_live(false);
        }
    );
}

#[sqlx::test]
async fn a_dm_stays_when_a_copy_is_made_again(db: PgPool) {
    let (two, link) = Two::through(db).await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    keys(&mut mochi, 10).await;
    keys(&mut luna, 20).await;
    let (space, _) = mochi.live.space().await;
    luna.join(space, PURR).await;
    let (dm, channel) = (Id::new(), Id::new());
    soon("her keys have come", || async { sqlx::query_scalar::<_, i32>("select 1 from account_keys where account = $1").bind(luna.id.0).fetch_optional(&two.purr.db).await.unwrap() }).await;
    mochi.ok(Action::DmStart { space: dm, channel, people: vec![luna.id] }).await;
    soon("she has it", || async { luna.sees(&two.meow, dm).await }).await;
    // Nothing else in common any more, and her server has to take the whole of it again.
    luna.ok(Action::SpaceLeave { space }).await;
    let epoch = || async { sqlx::query_scalar::<_, i32>("select epoch from logs where id = $1").bind(LogId::Space(dm).to_string()).fetch_one(&two.meow.db).await.unwrap() };
    let before = epoch().await;
    sqlx::query("update spaces set epoch = -1 where id = $1").bind(dm.0).execute(&two.meow.db).await.unwrap();
    link.cut();
    soon("the copy is made again", || async { (epoch().await != before).then_some(()) }).await;
    luna.back(&two.meow).await;
    assert!(luna.sees(&two.meow, dm).await.is_some(), "her DM is gone");
}

#[sqlx::test]
async fn what_was_said_before_one_could_see_a_channel_counts_once_it_is_here(db: PgPool) {
    let two = Two::new(db).await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    let (space, _) = mochi.live.space().await;
    let (role, staff) = (Id::new(), Id::new());
    let see = Permissions::from([Permission::ChannelSee]);
    mochi.ok(Action::RoleCreate { space, role, name: "Mods".into(), color: String::new(), can: Permissions::default() }).await;
    let rules = vec![Rule { role: space, allow: Permissions::default(), deny: see.clone() }, Rule { role, allow: see, deny: Permissions::default() }];
    mochi.ok(Action::ChannelCreate { space, channel: staff, name: "staff".into(), kind: Kind::Text, parent: None, rules }).await;
    luna.join(space, PURR).await;
    let (_, n) = mochi.live.say(space, staff, "not for her yet").await;
    let mut luna = Cat::on(&two.meow, luna.token.clone()).await;
    // Her app hears of the channel first, and what was said in it is fetched after.
    let her = sqlx::query_scalar::<_, sqlx::types::Uuid>("select id from accounts where name = 'luna:meow.example'").fetch_one(&two.purr.db).await.unwrap();
    mochi.ok(Action::MemberRole { space, account: Id(her), role, has: true }).await;
    loop {
        let FromServer::Batch { counts, .. } = luna.live.next().await else { continue };
        if counts.get(&staff).is_some_and(|counts| (counts.last, counts.unread) == (n, 1)) {
            break;
        }
    }
}

#[sqlx::test]
async fn a_post_elsewhere_can_be_deleted_without_a_copy_of_it(db: PgPool) {
    let two = Two::new(db).await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    let (space, _) = mochi.live.space().await;
    luna.join(space, PURR).await;
    let post = luna.post(Audience::Space(space), "in your space").await;
    let comment = Id::new();
    luna.ok(Action::CommentCreate { post, comment, text: "and more".into(), reply: None, files: vec![] }).await;
    // As after an answer that was lost, or once the last of her server has left the Space.
    sqlx::query("delete from posts where id = $1").bind(post.0).execute(&two.meow.db).await.unwrap();
    let there = async |table: &str, id: Id| sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!("select count(*) from {table} where id = $1"))).bind(id.0).fetch_one(&two.purr.db).await.unwrap();
    luna.ok(Action::CommentDelete { post, comment }).await;
    assert_eq!(there("comments", comment).await, 0, "she was told it is gone");
    luna.ok(Action::PostDelete { post }).await;
    assert_eq!(there("posts", post).await, 0, "she was told it is gone");
}

#[sqlx::test]
async fn a_post_that_goes_while_another_server_looks(db: PgPool) {
    let two = Two::new(db).await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    let (space, _) = mochi.live.space().await;
    luna.join(space, PURR).await;
    let post = mochi.post(Audience::Public, "not for long").await;
    // The deletion is under way when the page is read, and done when it is noted who has seen what.
    let mut deleting = two.purr.db.begin().await.unwrap();
    sqlx::query("delete from posts where id = $1").bind(post.0).execute(&mut *deleting).await.unwrap();
    tokio::join!(
        async { assert!(matches!(luna.live.get(Query::Feed { feed: Feed::Person(mochi.id), before: None, files: false, videos: false, mine: false }).await, Ok(Answer::Feed { .. }))) },
        async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            deleting.commit().await.unwrap();
        }
    );
}

/// How often something is so on a server.
async fn count(server: &Server, query: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!("select count(*) from {query}"))).fetch_one(&server.db).await.unwrap()
}

#[sqlx::test]
async fn done_again_after_a_lost_answer_is_done_once(db: PgPool) {
    let (two, link) = Two::through(db).await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    let (space, channel) = mochi.live.space().await;
    // Her app is told that the other server can't be reached, though it did it, and asks again.
    let twice = async |luna: &mut Cat, action: Action| {
        // Nothing else is on its way whose answer could be the one that is lost: joining fetches the posts after.
        tokio::time::sleep(Duration::from_millis(300)).await;
        link.lose_answers(1);
        luna.no(action.clone(), Code::HomeOffline).await;
        soon("the connection is there", || async { two.meow.app.follows(PURR).then_some(()) }).await;
        luna.ok(action).await;
    };
    twice(&mut luna, Action::SpaceJoin { space, invite: None, server: Some(PURR.into()) }).await;
    let message = Id::new();
    twice(&mut luna, Action::MessageSend { space, channel, message, text: "once".into(), reply: None, thread: None, poll: None, files: vec![], secret: None, nsfw: false }).await;
    twice(&mut luna, Action::MessageEdit { space, channel, message, text: "only once".into(), secret: None }).await;
    let post = Id::new();
    twice(&mut luna, make(post, Audience::Space(space), "one post")).await;
    twice(&mut luna, Action::PostLike { post, liked: true }).await;
    twice(&mut luna, Action::CommentCreate { post, comment: Id::new(), text: "one comment".into(), reply: None, files: vec![] }).await;
    for (what, times) in [("members", 2), ("events where kind = 'member.joined'", 2), ("messages", 1), ("events where kind = 'message.edited'", 1), ("posts", 1), ("post_likes", 1), ("comments", 1), ("posts where likes = 1 and comments = 1", 1)] {
        assert_eq!(count(&two.purr, what).await, times, "{what}");
    }
    twice(&mut luna, Action::MessageDelete { space, channel, message }).await;
    twice(&mut luna, Action::PostDelete { post }).await;
    twice(&mut luna, Action::SpaceLeave { space }).await;
    // Also once nothing of the Space is left here.
    soon("the copy is gone", || async { (count(&two.meow, "spaces").await == 0).then_some(()) }).await;
    luna.ok(Action::SpaceLeave { space }).await;
    for (what, times) in [("members", 1), ("events where kind = 'member.left'", 1), ("messages where deleted", 1), ("posts", 0)] {
        assert_eq!(count(&two.purr, what).await, times, "{what}");
    }
}

#[sqlx::test]
async fn what_is_told_twice_is_heard_once(db: PgPool) {
    let (two, link) = Two::through(db).await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    let (space, _) = luna.live.space().await;
    mochi.join(space, MEOW).await;
    let post = mochi.post(Audience::Space(space), "in your space").await;
    // meow.example tells purr.example of the like, doesn't hear that it arrived, and tells it again.
    link.lose_answers(1);
    luna.ok(Action::PostLike { post, liked: true }).await;
    soon("it was told again", || async { (count(&two.meow, "outbox").await == 0).then_some(()) }).await;
    assert_eq!(count(&two.purr, "activity where what = 'like'").await, 1);
}

#[sqlx::test]
async fn all_the_news_again_changes_nothing(db: PgPool) {
    let (two, link) = Two::through(db).await;
    two.share().await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    mochi.ok(Action::ProfileChange { display: Some("Mochi".into()), bio: None, color: None, avatar: None, banner: None, page: None, style: None, plain: false }).await;
    let (space, _) = mochi.live.space().await;
    luna.join(space, PURR).await;
    keys(&mut mochi, 10).await;
    let post = mochi.post(Audience::Public, "news").await;
    mochi.ok(Action::StoryCreate { story: Id::new(), text: "a nap".into(), file: None }).await;
    soon("the post is there", || async { (count(&two.meow, "posts").await == 1).then_some(()) }).await;
    luna.ok(Action::PostLike { post, liked: true }).await;
    let all = "select (select count(*) from posts) || ' ' || (select likes from posts) || ' ' || (select count(*) from post_likes) || ' ' || (select count(*) from stories) || ' ' || (select count(*) from profiles where display = 'Mochi') || ' ' || (select count(*) from account_keys) || ' ' || (select count(*) from devices)";
    let holds = async || sqlx::query_scalar::<_, String>(all).fetch_one(&two.meow.db).await.ok();
    soon("it is all there", || async { (holds().await.as_deref() == Some("1 1 1 1 1 1 1")).then_some(()) }).await;
    for _ in 0..2 {
        // As a server does that begins with nothing: it is told of everything.
        sqlx::query("update peers set epoch = 0, news = 0").execute(&two.meow.db).await.unwrap();
        link.cut();
        soon("it has heard it all", || async { (count(&two.meow, "peers where news > 0").await == 1).then_some(()) }).await;
        assert_eq!(holds().await.as_deref(), Some("1 1 1 1 1 1 1"));
    }
}

#[sqlx::test]
async fn an_answer_from_before_the_news_is_not_kept(db: PgPool) {
    let (two, link) = Two::through(db).await;
    two.share().await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    let (space, _) = mochi.live.space().await;
    luna.join(space, PURR).await;
    let post = mochi.post(Audience::Public, "for everyone, for now").await;
    soon("it is there", || async { (count(&two.meow, "posts").await == 1).then_some(()) }).await;
    link.hold_answers(true);
    let feed = Query::Feed { feed: Feed::Person(mochi.id), before: None, files: false, videos: false, mine: false };
    tokio::join!(async { drop(luna.live.get(feed).await) }, async {
        // The page is on its way, with the post as it was.
        tokio::time::sleep(Duration::from_millis(500)).await;
        mochi.ok(Action::PostAudience { post, audience: Audience::OnlyMe }).await;
        soon("the news is there first", || async { (count(&two.meow, "posts").await == 0).then_some(()) }).await;
        link.hold_answers(false);
    });
    assert_eq!(count(&two.meow, "posts").await, 0, "it isn't for them any more");
}

#[sqlx::test]
async fn either_of_two_on_two_servers_can_start_their_dm(db: PgPool) {
    let two = Two::new(db).await;
    // Luna is the older account, so their DM lives on her server.
    let mut luna = Cat::new(&two.meow, "luna").await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    keys(&mut mochi, 10).await;
    keys(&mut luna, 20).await;
    let (space, _) = mochi.live.space().await;
    luna.join(space, PURR).await;
    let dm = Id::new();
    luna.ok(Action::DmStart { space: dm, channel: Id::new(), people: vec![mochi.id] }).await;
    soon("he has it", || async { mochi.sees(&two.purr, dm).await }).await;
}

#[sqlx::test]
async fn older_messages_that_change_while_they_are_fetched(db: PgPool) {
    changed_while_fetched(db, false).await;
}

#[sqlx::test]
async fn older_messages_that_are_marked_while_they_are_fetched(db: PgPool) {
    changed_while_fetched(db, true).await;
}

async fn changed_while_fetched(db: PgPool, marks: bool) {
    let (two, link) = Two::through(db).await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    let (space, _) = mochi.live.space().await;
    let (role, staff) = (Id::new(), Id::new());
    let see = Permissions::from([Permission::ChannelSee]);
    mochi.ok(Action::RoleCreate { space, role, name: "Mods".into(), color: String::new(), can: Permissions::default() }).await;
    let rules = vec![Rule { role: space, allow: Permissions::default(), deny: see.clone() }, Rule { role, allow: see, deny: Permissions::default() }];
    mochi.ok(Action::ChannelCreate { space, channel: staff, name: "staff".into(), kind: Kind::Text, parent: None, rules }).await;
    let (changed, _) = mochi.live.say(space, staff, "as first said").await;
    let (gone, _) = mochi.live.say(space, staff, "not to be kept").await;
    let (liked, _) = mochi.live.say(space, staff, "liked").await;
    let (pinned, _) = mochi.live.say(space, staff, "pinned").await;
    let (root, _) = mochi.live.say(space, staff, "answered").await;
    let asked = Id::new();
    let poll = purrlor_protocol::Poll { options: vec!["Tuna".into(), "Salmon".into()], most: 1, hidden: false, votes: vec![], ended: false };
    mochi.ok(Action::MessageSend { space, channel: staff, message: asked, text: "Which?".into(), reply: None, thread: None, poll: Some(Box::new(poll)), files: vec![], secret: None, nsfw: false }).await;
    luna.join(space, PURR).await;
    soon("there is nothing else to fetch", || async { (count(&two.meow, "channels where held_from > 0").await == 0).then_some(()) }).await;
    // The page of what was said before she could see it is on its way while that changes.
    link.hold_answers(true);
    mochi.ok(Action::MemberRole { space, account: luna.id, role, has: true }).await;
    soon("she sees the channel", || async { (count(&two.meow, "channels where name = 'staff'").await == 1).then_some(()) }).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    if !marks {
        mochi.ok(Action::MessageEdit { space, channel: staff, message: changed, text: "as it is now".into(), secret: None }).await;
        mochi.ok(Action::MessageDelete { space, channel: staff, message: gone }).await;
    } else {
        mochi.ok(Action::MessageReact { space, channel: staff, message: liked, what: "❤️".into(), on: true }).await;
        mochi.ok(Action::MessagePin { space, channel: staff, message: pinned, pinned: true }).await;
        mochi.ok(Action::PollVote { space, channel: staff, message: asked, options: vec![1] }).await;
        mochi.ok(Action::MessageSend { space, channel: staff, message: Id::new(), text: "in the thread".into(), reply: None, thread: Some(root), poll: None, files: vec![], secret: None, nsfw: false }).await;
    }
    let last = mochi.live.say(space, staff, "since").await.1;
    soon("she has heard of that", || async { (count(&two.meow, &format!("logs where id = 's/{space}' and last >= {last}")).await == 1).then_some(()) }).await;
    link.hold_answers(false);
    soon("the older ones are there", || async { (count(&two.meow, "channels where name = 'staff' and held_from = 0").await == 1).then_some(()) }).await;
    same(&two, staff).await;
}

#[sqlx::test]
async fn nothing_is_written_into_a_copy_that_came_while_it_was_being_done(db: PgPool) {
    let two = Two::new(db).await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    let (space, channel, her) = (Id::new(), Id::new(), luna.id);
    let log = format!("s/{space}");
    // Held, so that what she does waits between being found to be of nowhere and being done.
    sqlx::query("insert into logs (id, copied) values ($1, true)").bind(&log).execute(&two.meow.db).await.unwrap();
    let mut held = two.meow.db.begin().await.unwrap();
    sqlx::query("select from logs where id = $1 for update").bind(&log).execute(&mut *held).await.unwrap();
    let say = Action::MessageSend { space, channel, message: Id::new(), text: "for your eyes".into(), reply: None, thread: None, poll: None, files: vec![], secret: None, nsfw: false };
    tokio::join!(luna.no(say, Code::HomeOffline), async {
        soon("it waits", || async { (count(&two.meow, "pg_stat_activity where datname = current_database() and wait_event_type = 'Lock'").await == 1).then_some(()) }).await;
        // The copy arrives.
        sqlx::query("insert into spaces (id, name, owner, home) values ($1, 'Far', $2, $3)").bind(space.0).bind(her.0).bind(PURR).execute(&mut *held).await.unwrap();
        sqlx::query("insert into roles (id, space, name, color, position, can) values ($1, $1, 'Member', '', 0, array['channel.see', 'message.send'])").bind(space.0).execute(&mut *held).await.unwrap();
        sqlx::query("insert into members (space, account, since) values ($1, $2, 0)").bind(space.0).bind(her.0).execute(&mut *held).await.unwrap();
        sqlx::query("insert into channels (id, space, name, position) values ($1, $2, 'general', 0)").bind(channel.0).bind(space.0).execute(&mut *held).await.unwrap();
        held.commit().await.unwrap();
    });
    assert_eq!(count(&two.meow, "messages").await, 0);
}

/// Nobody shares a Space here: a name is enough.
#[sqlx::test]
async fn a_dm_to_a_name_on_another_server(db: PgPool) {
    let two = Two::new(db).await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    keys(&mut mochi, 10).await;
    keys(&mut luna, 20).await;
    let there = async |server: &Server, cat: &Cat| {
        let mut live = server.live().await;
        live.hello(&cat.token, &[]).await;
        let (_, first) = (live.next().await, live.next().await);
        let FromServer::Snapshot { state: Snapshot::Account { spaces, .. }, .. } = first else { panic!() };
        spaces.len()
    };
    // Each looks the other up and starts it: there is one.
    for (from, name) in [(&mut luna, format!("mochi:{PURR}")), (&mut mochi, format!("luna:{MEOW}"))] {
        let Ok(Answer::Profile { profile, .. }) = from.live.get(Query::Profile { name }).await else { panic!() };
        from.ok(Action::DmStart { space: Id::new(), channel: Id::new(), people: vec![profile.person.account] }).await;
    }
    for (server, cat) in [(&two.purr, &mochi), (&two.meow, &luna)] {
        let mut tries = 0;
        while there(server, cat).await != 1 {
            tries += 1;
            assert!(tries < 100, "it is on both sides");
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    }
    // Not from someone who is blocked.
    let mut tofu = Cat::new(&two.meow, "tofu").await;
    keys(&mut tofu, 30).await;
    let Ok(Answer::Profile { profile, .. }) = mochi.live.get(Query::Profile { name: format!("tofu:{MEOW}") }).await else { panic!() };
    mochi.ok(Action::PersonBlock { account: profile.person.account, blocked: true }).await;
    let Ok(Answer::Profile { profile, .. }) = tofu.live.get(Query::Profile { name: format!("mochi:{PURR}") }).await else { panic!() };
    let _ = tofu.live.act(Action::DmStart { space: Id::new(), channel: Id::new(), people: vec![profile.person.account] }).await;
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(there(&two.purr, &mochi).await, 1);
}

#[sqlx::test]
async fn people_are_found_as_their_name_is_typed(db: PgPool) {
    let mut two = Two::new(db).await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut lunar = Cat::new(&two.purr, "lunar").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    let mut tofu = Cat::new(&two.meow, "tofu").await;
    let find = async |cat: &mut Cat, text: &str, elsewhere: bool| -> Vec<String> {
        match cat.live.get(Query::Find { text: text.into(), elsewhere }).await {
            Ok(Answer::Found { people }) => people.into_iter().map(|person| person.name).collect(),
            other => panic!("{other:?}"),
        }
    };
    let named = |name: &str, server: &str| format!("@{name}:{server}");
    // Here: a part is enough, the very name comes first, and one never finds oneself.
    assert_eq!(find(&mut mochi, "LUN", false).await, [named("lunar", PURR)]);
    assert_eq!(find(&mut mochi, "nar", false).await, [named("lunar", PURR)]);
    assert!(find(&mut mochi, "mochi", false).await.is_empty() && find(&mut mochi, " ", false).await.is_empty() && find(&mut mochi, "%", false).await.is_empty());
    // There: nobody of the two has met, and each server finds only its own.
    assert_eq!(find(&mut mochi, "lu", true).await, [named("luna", MEOW)]);
    assert_eq!(find(&mut luna, "@moc", true).await, [named("mochi", PURR)]);
    assert!(find(&mut mochi, "l", true).await.is_empty(), "one letter isn't asked of everyone");
    assert_eq!(find(&mut mochi, "l:meow", true).await, [named("luna", MEOW)]);
    assert!(find(&mut mochi, "luna:purr", true).await.is_empty(), "nor another server than the one that was typed");
    // Looking alone leaves nothing behind.
    assert_eq!(sqlx::query_scalar::<_, i64>("select count(*) from accounts where server is not null").fetch_one(&two.purr.db).await.unwrap(), 0);

    // By what they like to be called, which their server knows.
    tofu.ok(Action::ProfileChange { display: Some("Sleepy One".into()), bio: None, color: None, avatar: None, banner: None, page: None, style: None, plain: false }).await;
    assert_eq!(find(&mut mochi, "sleepy", true).await, [named("tofu", MEOW)]);

    // Someone who is known here is found here at once, after those of this server that fit as well.
    let Ok(Answer::Profile { profile, .. }) = mochi.live.get(Query::Profile { name: format!("luna:{MEOW}") }).await else { panic!() };
    assert_eq!(find(&mut mochi, "lun", false).await, [named("lunar", PURR), named("luna", MEOW)]);
    assert_eq!(find(&mut mochi, "luna", false).await, [named("luna", MEOW), named("lunar", PURR)]);
    assert_eq!(find(&mut mochi, "lun:meow", false).await, [named("luna", MEOW)]);

    // Not those who were blocked, nor who blocked them.
    mochi.ok(Action::PersonBlock { account: profile.person.account, blocked: true }).await;
    assert_eq!(find(&mut mochi, "luna", false).await, [named("lunar", PURR)]);
    assert!(find(&mut mochi, "luna", true).await.is_empty());
    mochi.ok(Action::PersonBlock { account: lunar.id, blocked: true }).await;
    assert!(find(&mut mochi, "luna", false).await.is_empty() && find(&mut lunar, "mochi", false).await.is_empty());

    // A server that is away finds nobody, and says so soon.
    two.meow.close();
    let begun = Instant::now();
    assert!(find(&mut lunar, "luna", true).await.is_empty());
    assert!(begun.elapsed() < Duration::from_secs(5));
}

#[sqlx::test]
async fn a_picture_of_someone_elsewhere_comes_and_changes(db: PgPool) {
    let two = Two::new(db).await;
    two.share().await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    let name = format!("@luna:{MEOW}");
    // They know each other from a Space. Nobody posted anything.
    let (space, _) = mochi.live.space().await;
    let invite = Id::new();
    mochi.ok(Action::InviteCreate { space, invite, uses: None, hours: None }).await;
    luna.ok(Action::SpaceJoin { space, invite: Some(invite), server: Some(PURR.into()) }).await;
    let face = upload(&two.meow, &luna.token, &png(64, 64, 9)).await;
    luna.ok(Action::ProfileChange { display: None, bio: None, color: Some("#ff8fab".into()), avatar: Some(face.media.clone()), banner: None, page: None, style: None, plain: false }).await;
    let mut there = None;
    for _ in 0..100 {
        let Ok(Answer::People { people, .. }) = mochi.live.get(Query::Faces { names: vec![name.clone()] }).await else { panic!() };
        there = people.into_iter().next().and_then(|person| Some((person.avatar?, person.color?)));
        if there.is_some() {
            break;
        }
        // The app is told, and asks again. Here it asks anyway.
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // It is fetched from here, like all files.
    assert_eq!(there, Some((format!("{PURR}/{}", face.hash()), "#ff8fab".to_owned())));
    // A post of theirs says nothing of the colour, which doesn't take it away.
    luna.post(Audience::Public, "A nap").await;
    soon("the post is there", || async { anywhere(&two.purr, "A nap").await.then_some(()) }).await;
    let Ok(Answer::People { people, .. }) = mochi.live.get(Query::Faces { names: vec![name.clone()] }).await else { panic!() };
    assert_eq!(people[0].color.as_deref(), Some("#ff8fab"));
    // A server can say anything.
    sqlx::query("update profiles set color = 'red;top:0'").execute(&two.meow.db).await.unwrap();
    assert_eq!(mochi.live.get(Query::Profile { name: name.clone() }).await.map(|answer| if let Answer::Profile { profile, .. } = answer { (profile.color, profile.person.color) } else { panic!() }), Ok((String::new(), Some(String::new()))));
}

/// The open posts of a Space are followed from a server that nobody is in it from.
#[sqlx::test]
async fn an_open_space_is_followed_from_another_server(db: PgPool) {
    let two = Two::new(db).await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    let mut tofu = Cat::new(&two.meow, "tofu").await;
    let (space, _) = mochi.live.space().await;
    mochi.post(Audience::Space(space), "for members").await;
    luna.no(Action::FollowSpace { space, following: true, server: Some(PURR.into()) }, Code::NotFound).await;
    mochi.ok(Action::SpaceOpen { space, open: true }).await;
    mochi.post(Audience::Space(space), "before").await;
    luna.ok(Action::FollowSpace { space, following: true, server: Some(PURR.into()) }).await;
    let texts = |posts: Vec<Post>| posts.into_iter().map(|post| post.text).collect::<Vec<_>>();
    soon("what was there", || async { anywhere(&two.meow, "before").await.then_some(()) }).await;
    let open = mochi.post(Audience::Space(space), "after").await;
    soon("what comes", || async { anywhere(&two.meow, "after").await.then_some(()) }).await;
    let home = luna.page(Feed::Home, None).await;
    assert!(home.iter().all(|post| post.audience == Audience::SignedIn && post.open.as_ref().is_some_and(|open| open.id == space && !open.name.is_empty())));
    assert_eq!(texts(home), ["after", "before"]);
    assert_eq!(texts(luna.page(Feed::Space(space), None).await), ["after", "before"], "asked of its server");
    let Ok(Answer::Follows { spaces, open: named, .. }) = luna.live.get(Query::Follows {}).await else { panic!() };
    assert!(spaces == [space] && named[0].id == space && !named[0].name.is_empty());
    assert!(!anywhere(&two.meow, "for members").await);
    luna.no(Action::PostLike { post: open, liked: true }, Code::Forbidden).await;
    // Once someone there is in it, they have it as a member, and who isn't still sees the open ones.
    tofu.join(space, PURR).await;
    soon("all of it", || async { anywhere(&two.meow, "for members").await.then_some(()) }).await;
    assert_eq!(texts(tofu.page(Feed::Space(space), None).await), ["after", "before", "for members"]);
    assert_eq!(texts(luna.page(Feed::Home, None).await), ["after", "before"]);
    tofu.ok(Action::SpaceLeave { space }).await;
    // Closed: gone there too.
    mochi.ok(Action::SpaceOpen { space, open: false }).await;
    soon("gone", || async { (!anywhere(&two.meow, "after").await).then_some(()) }).await;
    assert!(luna.page(Feed::Home, None).await.is_empty());
    luna.ok(Action::FollowSpace { space, following: false, server: None }).await;
    let Ok(Answer::Follows { spaces, .. }) = luna.live.get(Query::Follows {}).await else { panic!() };
    assert!(spaces.is_empty());
}

/// What a moderator marks and hides, on the other server too, and what an admin decides for their own server only.
#[sqlx::test]
async fn marked_and_hidden_between_servers(db: PgPool) {
    let two = Two::new(db).await;
    two.share().await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    let mut momo = Cat::new(&two.meow, "momo").await;
    let mut boss = Cat::new(&two.purr, "boss").await;
    for (server, cat) in [(&two.meow, &mut momo), (&two.purr, &mut boss)] {
        assert!(purrlor_server::make_admin(&server.db, cat.name[1..].split(':').next().unwrap(), true).await.unwrap());
        cat.back(server).await;
    }
    let post = mochi.post(Audience::Public, "claws").await;
    soon("it is there", || async { anywhere(&two.meow, "claws").await.then_some(()) }).await;
    // Meow's admin decides for Meow. The next news of the post doesn't undo it.
    momo.ok(Action::NsfwMark { about: Reported::Post { post }, nsfw: true }).await;
    luna.no(Action::PostHide { post, hidden: true }, Code::Forbidden).await;
    momo.ok(Action::PostHide { post, hidden: true }).await;
    mochi.ok(Action::PostEdit { post, text: "claws and paws".into(), video: None }).await;
    soon("the edit is there", || async { anywhere(&two.meow, "claws and paws").await.then_some(()) }).await;
    assert!(luna.page(Feed::Everyone, None).await.is_empty() && luna.one(post).await.is_err());
    let here = mochi.one(post).await.unwrap().0;
    assert!(!here.nsfw && !here.hidden, "Purr hears nothing of it");
    momo.ok(Action::PostHide { post, hidden: false }).await;
    let there = luna.one(post).await.unwrap().0;
    assert!(there.nsfw && !there.hidden);
    momo.ok(Action::NsfwMark { about: Reported::Post { post }, nsfw: false }).await;
    assert!(!luna.one(post).await.unwrap().0.nsfw);
    // Purr's admin decides for everyone, since it is at home there.
    boss.ok(Action::NsfwMark { about: Reported::Post { post }, nsfw: true }).await;
    let marked = async || sqlx::query_scalar::<_, bool>("select nsfw from posts where id = $1").bind(post.0).fetch_optional(&two.meow.db).await.unwrap();
    soon("marked there too", || async { marked().await.is_some_and(|nsfw| nsfw).then_some(()) }).await;
    boss.ok(Action::PostHide { post, hidden: true }).await;
    soon("gone there too", || async { marked().await.is_none().then_some(()) }).await;
    boss.ok(Action::PostHide { post, hidden: false }).await;
    soon("back again", || async { marked().await }).await;
    // A warning goes along, and what someone there is told of the post says nothing else.
    let warned = Id::new();
    mochi.ok(Action::PostCreate { post: warned, audience: Audience::Public, text: "eight legs @luna:meow.example".into(), files: vec![], repost: None, video: None, nsfw: false, warning: "spiders".into() }).await;
    soon("the warning", || async { sqlx::query_scalar::<_, String>("select warning from posts where id = $1 and nsfw").bind(warned.0).fetch_optional(&two.meow.db).await.unwrap().filter(|warning| warning == "spiders") }).await;
    soon("the mention", || async { sqlx::query_scalar::<_, String>("select said from activity where post = $1").bind(warned.0).fetch_optional(&two.meow.db).await.unwrap().filter(|said| said == "Content warning: spiders") }).await;
    mochi.ok(Action::PostWarning { post: warned, text: "legs".into() }).await;
    soon("the new one", || async { sqlx::query_scalar::<_, String>("select warning from posts where id = $1").bind(warned.0).fetch_optional(&two.meow.db).await.unwrap().filter(|warning| warning == "legs") }).await;

    // In a Space at Purr with someone from Meow. Whoever is hidden there still has it, and nobody else at Meow.
    let (space, channel) = mochi.live.space().await;
    luna.join(space, PURR).await;
    momo.join(space, PURR).await;
    let inside = luna.post(Audience::Space(space), "from meow").await;
    mochi.ok(Action::PostHide { post: inside, hidden: true }).await;
    soon("hidden", || async { sqlx::query_scalar::<_, bool>("select shut from posts where id = $1").bind(inside.0).fetch_optional(&two.meow.db).await.unwrap().is_none_or(|shut| shut).then_some(()) }).await;
    assert!(luna.one(inside).await.unwrap().0.hidden);
    assert!(momo.one(inside).await.is_err() && !momo.page(Feed::Space(space), None).await.iter().any(|post| post.id == inside), "also not once luna has had it brought");
    // A message there.
    let (message, _) = luna.live.say(space, channel, "scratch").await;
    mochi.ok(Action::NsfwMark { about: Reported::Message { space, channel, message }, nsfw: true }).await;
    soon("marked at Meow", || async {
        let marks: Option<Vec<u8>> = sqlx::query_scalar("select marks from messages where id = $1").bind(message.0).fetch_one(&two.meow.db).await.unwrap();
        marks.and_then(|marks| decode::<Marks>(&marks).ok()).is_some_and(|marks| marks.nsfw && marks.nsfw_forced).then_some(())
    }).await;
    luna.no(Action::NsfwMark { about: Reported::Message { space, channel, message }, nsfw: false }, Code::Forbidden).await;
    // Once luna says so too, that stays when mochi takes back theirs, and is luna's to take back.
    let mark = |nsfw| Action::NsfwMark { about: Reported::Message { space, channel, message }, nsfw };
    luna.ok(mark(true)).await;
    mochi.ok(mark(false)).await;
    soon("only luna's at Meow", || async {
        let marks: Option<Vec<u8>> = sqlx::query_scalar("select marks from messages where id = $1").bind(message.0).fetch_one(&two.meow.db).await.unwrap();
        marks.and_then(|marks| decode::<Marks>(&marks).ok()).is_some_and(|marks| marks.nsfw && !marks.nsfw_forced && !marks.nsfw_own).then_some(())
    }).await;
    luna.ok(mark(false)).await;
}

#[sqlx::test]
async fn who_is_there_between_servers(db: PgPool) {
    let two = Two::new(db).await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    let (space, channel) = mochi.live.space().await;
    luna.join(space, PURR).await;
    let (mut here, mut there) = (Eyes::new(&two.purr, &mochi.token).await, Eyes::new(&two.meow, &luna.token).await);
    here.sees("@luna:meow.example", Presence::Online).await;
    there.sees("@mochi:purr.example", Presence::Online).await;
    luna.ok(status(Presence::Away, "On another server")).await;
    here.until("their words", |eyes| eyes.people.get("@luna:meow.example").is_some_and(|here| here.state == Presence::Away && here.text == "On another server")).await;

    here.open(space, channel).await;
    there.open(space, channel).await;
    luna.live.send(FromApp::Typing { space, channel, on: true }).await;
    here.until("luna writes", |eyes| eyes.typing.iter().any(|(name, _, on)| name == "@luna:meow.example" && *on)).await;
    mochi.live.send(FromApp::Typing { space, channel, on: true }).await;
    there.until("mochi writes", |eyes| eyes.typing.iter().any(|(name, _, on)| name == "@mochi:purr.example" && *on)).await;
    let (_, n) = mochi.live.say(space, channel, "hello").await;
    soon("the message", || async { (stored(&two.meow, channel).await.len() == 1).then_some(()) }).await;
    luna.ok(Action::Read { space, channel, n }).await;
    here.until("luna has read it", |eyes| eyes.reads.get("@luna:meow.example") == Some(&n)).await;
    let (_, n) = luna.live.say(space, channel, "hi").await;
    mochi.ok(Action::Read { space, channel, n }).await;
    there.until("mochi has read it", |eyes| eyes.reads.get("@mochi:purr.example") == Some(&n)).await;

    // A server says how its own people are and nobody else's.
    let meow = Forger::new(2, MEOW);
    let lies = Told::Here { people: vec![Here { name: "@mochi:purr.example".into(), state: Presence::Away, text: "Lies".into() }] };
    meow.ask(&two.purr, &PeerAsk::Tell { told: lies }).await;
    meow.ask(&two.purr, &PeerAsk::Tell { told: Told::Typing { space, channel, name: "@mochi:purr.example".into(), words: String::new(), on: true } }).await;
    here.typing.clear();
    here.wait().await;
    assert!(here.typing.is_empty() && here.people.values().all(|here| here.text != "Lies"));
    drop((luna, there));
    here.sees("@luna:meow.example", Presence::Offline).await;
}

#[sqlx::test]
async fn what_a_webhook_says_is_seen_elsewhere(db: PgPool) {
    use sha2::{Digest, Sha256};
    let two = Two::new(db).await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    let (space, channel) = mochi.live.space().await;
    luna.join(space, PURR).await;
    let icon = upload(&two.purr, &mochi.token, &png(20, 20, 1)).await;
    let (hook, token) = (Id::new(), Sha256::digest("secret").to_vec());
    mochi.ok(Action::WebhookCreate { space, channel, webhook: hook, name: "Builds".into(), icon: Some(icon.media.clone()), token: token.into() }).await;
    let said = reqwest::Client::new().post(format!("http://{}/api/v1/webhooks/{hook}/secret", two.purr.address)).json(&serde_json::json!({ "content": "It is done" })).send().await.unwrap();
    assert_eq!(said.status().as_u16(), 204);
    let id = soon("the message", || async { sqlx::query_scalar::<_, sqlx::types::Uuid>("select id from messages where text = 'It is done' and hook is not null").fetch_optional(&two.meow.db).await.unwrap() }).await;
    let Ok(Answer::Messages { messages, .. }) = luna.live.get(Query::Message { space, channel, message: Id(id) }).await else { panic!() };
    assert_eq!(messages[0].hook.as_ref().map(|hook| hook.name.as_str()), Some("Builds"));
    let query = luna.live.address(&icon.media).await.expect("an address");
    assert_eq!(two.meow.fetch(&icon.media, &query).await.status().as_u16(), 200);
}

#[sqlx::test]
async fn a_pinned_post_and_hashtags_of_elsewhere(db: PgPool) {
    let two = Two::new(db).await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    let post = Id::new();
    mochi.ok(Action::PostCreate { post, audience: Audience::Public, text: "On top, with a #tag".into(), files: vec![], repost: None, video: None, nsfw: false, warning: String::new() }).await;
    mochi.ok(Action::PostPin { post, pinned: true }).await;
    let name = || Query::Profile { name: "@mochi:purr.example".into() };
    let Ok(Answer::Profile { profile, .. }) = luna.live.get(name()).await else { panic!() };
    assert_eq!(profile.pinned.map(|post| post.text).as_deref(), Some("On top, with a #tag"));
    luna.ok(Action::FollowPerson { account: mochi.id, following: true }).await;
    let Ok(Answer::Feed { posts, .. }) = luna.live.get(Query::Posts { text: "#tag".into(), before: None, following: false }).await else { panic!() };
    assert_eq!(posts.len(), 1, "her server finds tags in it too");
    mochi.ok(Action::PostPin { post, pinned: false }).await;
    let Ok(Answer::Profile { profile, .. }) = luna.live.get(name()).await else { panic!() };
    assert_eq!(profile.pinned, None);
}

#[sqlx::test]
async fn comments_elsewhere_are_liked(db: PgPool) {
    let two = Two::new(db).await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    let (post, comment) = (Id::new(), Id::new());
    mochi.ok(Action::PostCreate { post, audience: Audience::Public, text: "hi".into(), files: vec![], repost: None, video: None, nsfw: false, warning: String::new() }).await;
    let Ok(Answer::Profile { .. }) = luna.live.get(Query::Profile { name: "@mochi:purr.example".into() }).await else { panic!() };
    let Ok(Answer::Feed { posts, .. }) = luna.live.get(Query::Feed { feed: Feed::Person(mochi.id), before: None, files: false, videos: false, mine: false }).await else { panic!() };
    assert_eq!(posts.len(), 1);
    luna.ok(Action::CommentCreate { post, comment, text: "purr".into(), reply: None, files: vec![] }).await;
    mochi.ok(Action::CommentLike { post, comment, liked: true }).await;
    luna.ok(Action::CommentLike { post, comment, liked: true }).await;
    let Ok(Answer::Post { comments, .. }) = luna.live.get(Query::Post { post }).await else { panic!() };
    assert_eq!((comments[0].likes, comments[0].liked), (2, true));
    let Ok(Answer::People { people, .. }) = luna.live.get(Query::Likes { post, comment: Some(comment) }).await else { panic!() };
    assert_eq!(people.into_iter().map(|person| person.name).collect::<Vec<_>>(), [luna.name.clone(), mochi.name.clone()]);
    let told = soon("she hears of it", || async { sqlx::query_scalar::<_, String>("select what from activity where about = $1 or comment = $1").bind(comment.0).fetch_optional(&two.meow.db).await.unwrap() }).await;
    assert_eq!(told, "like");
}

#[sqlx::test]
async fn comments_elsewhere_are_reposted(db: PgPool) {
    let two = Two::new(db).await;
    let (mut mochi, mut luna) = (Cat::new(&two.purr, "mochi").await, Cat::new(&two.meow, "luna").await);
    let mut tofu = Cat::new(&two.meow, "tofu").await;
    let post = mochi.post(Audience::Public, "a question").await;
    let comment = Id::new();
    let bytes = png(41, 31, 9);
    let file = upload(&two.purr, &mochi.token, &bytes).await;
    mochi.ok(Action::CommentCreate { post, comment, text: "an answer".into(), reply: None, files: vec![file.clone()] }).await;
    let Ok(Answer::Profile { .. }) = luna.live.get(Query::Profile { name: "@mochi:purr.example".into() }).await else { panic!() };
    assert_eq!(luna.page(Feed::Person(mochi.id), None).await.len(), 1);
    // Mochi hears of what Luna posts, and has it there.
    mochi.live.get(Query::Profile { name: "@luna:meow.example".into() }).await.unwrap();
    mochi.ok(Action::FollowPerson { account: luna.id, following: true }).await;

    let show = |audience, text: &str| { let post_ = Id::new(); (post_, Action::CommentRepost { post: post_, of: post, comment, audience, text: text.into(), files: vec![], nsfw: false, warning: String::new() }) };
    let (bare, share) = show(Audience::Public, "");
    luna.ok(share).await;
    let (quote, share) = show(Audience::Public, "hear hear");
    luna.ok(share).await;
    // There, for someone who has never seen that post.
    for id in [bare, quote] {
        let remark = tofu.one(id).await.unwrap().0.remark.unwrap();
        assert_eq!((remark.comment.text.as_str(), remark.comment.by.name.as_str(), remark.post, remark.comment.reposts), ("an answer", "@mochi:purr.example", post, 2));
    }
    let query = tofu.live.address(&file.media).await.expect("an address");
    assert_eq!(two.meow.fetch(&file.media, &query).await.bytes().await.unwrap(), bytes);
    // Under the post, where its own server counts only what is its own.
    let shown = luna.one(post).await.unwrap().1;
    assert_eq!((shown[0].reposts, shown[0].reposted), (2, Some(bare)));
    assert_eq!(mochi.one(post).await.unwrap().1[0].reposts, 0);
    // And where the comment is.
    let there = soon("the quote", || async { sqlx::query_scalar::<_, bool>("select true from posts where id = $1 and of_comment is not null").bind(quote.0).fetch_optional(&two.purr.db).await.unwrap() }).await;
    assert!(there);
    assert_eq!(mochi.one(quote).await.unwrap().0.remark.unwrap().comment.text, "an answer");

    // Someone there quotes one for people of meow.example, which has it with the post.
    let (back, answer) = (Id::new(), Id::new());
    luna.ok(Action::CommentCreate { post, comment: answer, text: "a second one".into(), reply: None, files: vec![] }).await;
    luna.ok(Action::FollowPerson { account: mochi.id, following: true }).await;
    mochi.ok(Action::CommentRepost { post: back, of: post, comment: answer, audience: Audience::Public, text: String::new(), files: vec![], nsfw: false, warning: String::new() }).await;
    soon("the repost", || async { sqlx::query_scalar::<_, bool>("select true from posts where id = $1 and of_comment is not null").bind(back.0).fetch_optional(&two.meow.db).await.unwrap() }).await;
    assert_eq!(luna.one(back).await.unwrap().0.remark.unwrap().comment.text, "a second one");
    // Who wrote it is told at home.
    let heard = soon("luna hears", || async { sqlx::query_as::<_, (String, bool, bool)>("select what, quote, remark from activity where account = $1 and what = 'repost'").bind(luna.id.0).fetch_optional(&two.meow.db).await.unwrap() }).await;
    assert_eq!(heard, ("repost".into(), false, true));

    // What changes there changes here, and what goes takes the bare one along.
    mochi.ok(Action::CommentEdit { post, comment, text: "a better one".into() }).await;
    soon("the edit", || async { anywhere(&two.meow, "a better one").await.then_some(()) }).await;
    assert_eq!(tofu.one(quote).await.unwrap().0.remark.unwrap().comment.text, "a better one");
    mochi.ok(Action::CommentDelete { post, comment }).await;
    soon("it goes", || async { (!anywhere(&two.meow, "a better one").await).then_some(()) }).await;
    assert_eq!(tofu.one(bare).await.err(), Some(Code::NotFound));
    let left = tofu.one(quote).await.unwrap().0;
    assert!(left.repost && left.remark.is_none() && left.text == "hear hear");
    // So does one on a post that is for fewer now.
    let word = Id::new();
    mochi.ok(Action::CommentCreate { post, comment: word, text: "third".into(), reply: None, files: vec![] }).await;
    let last = Id::new();
    luna.ok(Action::CommentRepost { post: last, of: post, comment: word, audience: Audience::Public, text: String::new(), files: vec![], nsfw: false, warning: String::new() }).await;
    let (only, name) = (Id::new(), Id::new());
    mochi.ok(make(only, Audience::Followers, "for a few")).await;
    mochi.ok(Action::CommentCreate { post: only, comment: name, text: "quietly".into(), reply: None, files: vec![] }).await;
    luna.no(Action::CommentRepost { post: Id::new(), of: only, comment: name, audience: Audience::Public, text: String::new(), files: vec![], nsfw: false, warning: String::new() }, Code::NotFound).await;
    mochi.ok(Action::PostDelete { post }).await;
    soon("the post goes", || async { (!anywhere(&two.meow, "third").await).then_some(()) }).await;
    assert_eq!(luna.one(last).await.err(), Some(Code::NotFound));
}

#[sqlx::test]
async fn a_calendar_elsewhere(db: PgPool) {
    let two = Two::new(db).await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    let (space, _) = mochi.live.space().await;
    let start = sqlx::query_scalar::<_, i64>("select (extract(epoch from now()) * 1000)::bigint + 36000000").fetch_one(&two.purr.db).await.unwrap();
    let plan = |title: &str| Box::new(Plan { title: title.into(), text: String::new(), start, end: None, channel: None, place: String::new(), party: None });
    let (before, after) = (Id::new(), Id::new());
    mochi.ok(Action::EventCreate { space, event: before, plan: plan("Before"), tell: None }).await;
    luna.join(space, PURR).await;
    mochi.ok(Action::EventCreate { space, event: after, plan: plan("After"), tell: None }).await;
    mochi.ok(Action::EventAnswer { space, event: after, coming: Some(Coming::Going) }).await;
    for event in [before, after] {
        luna.ok(Action::EventAnswer { space, event, coming: Some(Coming::Going) }).await;
    }
    let rows = async |server: &Server| -> Vec<(String, i64, i64)> {
        sqlx::query_as("select title, going, (select count(*) from calendar_answers where event = id) from calendar order by title").fetch_all(&server.db).await.unwrap()
    };
    // Who of purr.example comes stays there, apart from how many.
    let wanted = [("After".to_owned(), 2, 1), ("Before".to_owned(), 1, 1)];
    soon("the calendar", || async { (rows(&two.meow).await == wanted).then_some(()) }).await;
    let answer = luna.live.get(Query::Attending { space, event: after }).await;
    let Ok(Answer::Attending { going, .. }) = answer else { panic!("{answer:?}") };
    assert_eq!(going.iter().map(|one| one.name.as_str()).collect::<Vec<_>>(), [mochi.name.as_str(), luna.name.as_str()]);
    mochi.ok(Action::EventChange { space, event: after, plan: plan("Afterwards") }).await;
    mochi.ok(Action::EventDelete { space, event: before }).await;
    soon("the changes", || async { (rows(&two.meow).await == [("Afterwards".to_owned(), 2, 1)]).then_some(()) }).await;
    luna.ok(Action::SpaceLeave { space }).await;
    soon("who left", || async { (rows(&two.purr).await == [("Afterwards".to_owned(), 1, 1)]).then_some(()) }).await;
}

#[sqlx::test]
async fn spaces_news_and_marks_elsewhere(db: PgPool) {
    let two = Two::new(db).await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    let (space, channel) = mochi.live.space().await;
    mochi.ok(Action::SpaceChange { space, name: Some("Harbour cats".into()), description: None, public: Some(true), icon: None }).await;
    let (closed, _) = mochi.live.space().await;
    mochi.ok(Action::SpaceChange { space: closed, name: Some("Harbour secrets".into()), description: None, public: Some(false), icon: None }).await;
    let found = async |cat: &mut Cat, text: &str, elsewhere| match cat.live.get(Query::Spaces { text: text.into(), elsewhere, server: None, skip: 0 }).await {
        Ok(Answer::Spaces { spaces, .. }) => spaces.into_iter().map(|(space, people)| (space.id, space.server, people)).collect::<Vec<_>>(),
        other => panic!("{other:?}"),
    };
    assert!(found(&mut luna, "harbour", false).await.is_empty());
    assert_eq!(found(&mut luna, "HARBOUR", true).await, [(space, Some(PURR.to_owned()), 1)]);
    assert!(found(&mut luna, "nothing like it", true).await.is_empty());
    // A page of one server's, and the next.
    let page = async |cat: &mut Cat, server: &str, skip| match cat.live.get(Query::Spaces { text: "harbour".into(), elsewhere: true, server: Some(server.into()), skip }).await {
        Ok(Answer::Spaces { spaces, more, servers }) => (spaces.len(), more, servers),
        other => panic!("{other:?}"),
    };
    assert_eq!(page(&mut luna, PURR, 0).await, (1, false, vec![PURR.to_owned()]));
    assert_eq!(page(&mut luna, PURR, 1).await, (0, false, vec![PURR.to_owned()]));
    assert_eq!(page(&mut luna, "nowhere.example", 0).await, (0, false, vec![PURR.to_owned()]));
    luna.join(space, PURR).await;
    // What is said about it there shows here.
    mochi.ok(Action::ChannelChange { space, channel, name: None, topic: None, slowmode: None, nsfw: Some(true), no_players: Some(true), icon: None }).await;
    mochi.ok(Action::NewsWrite { space, text: "Tuna is in".into(), tell: false }).await;
    let at: i64 = sqlx::query_scalar("select news from spaces where id = $1").bind(space.0).fetch_one(&two.purr.db).await.unwrap();
    soon("the copy", || async {
        let there: (i64, bool, bool) = sqlx::query_as("select s.news, c.nsfw, c.no_players from spaces s join channels c on c.space = s.id where c.id = $1").bind(channel.0).fetch_one(&two.meow.db).await.unwrap();
        (there == (at, true, true)).then_some(())
    }).await;
    let answer = luna.live.get(Query::News { space }).await;
    assert!(matches!(&answer, Ok(Answer::News { news: Some(news) }) if news.text == "Tuna is in" && news.by == mochi.name), "{answer:?}");
    luna.ok(Action::NewsSeen { space, at }).await;
    let seen: i64 = sqlx::query_scalar("select news from posts_seen where space = $1 and account = $2").bind(space.0).bind(luna.id.0).fetch_one(&two.meow.db).await.unwrap();
    assert_eq!(seen, at);
}

/// The emotes and badges of a server are seen on those it knows, and a bug report goes to the server it is about.
#[sqlx::test]
async fn what_is_for_everyone_goes_around(db: PgPool) {
    let two = Two::new(db).await;
    let (mut mochi, mut luna) = (Cat::new(&two.purr, "mochi").await, Cat::new(&two.meow, "luna").await);
    let file = upload(&two.meow, &luna.token, &png(64, 64, 1)).await;
    luna.ok(Action::EmoteShare { emote: Id::new(), name: "moon".into(), media: file.media.clone(), used: Used::Emote }).await;
    let badge = Id::new();
    sqlx::query("insert into badges (id, text, color, at) values ($1, 'MOON', '#aa66ff', 1)").bind(badge.0).execute(&two.meow.db).await.unwrap();
    sqlx::query("insert into badge_given (badge, account, place) values ($1, $2, 1)").bind(badge.0).bind(luna.id.0).execute(&two.meow.db).await.unwrap();
    // One that says something of another server's people isn't believed.
    sqlx::query("insert into badge_given (badge, account, place) select $1, id, 1 from accounts where name like '%:purr.example'").bind(badge.0).execute(&two.meow.db).await.unwrap();

    let mut mochi = {
        let _ = mochi.live.get(Query::Directory { known: String::new() }).await;
        tokio::sync::Mutex::new(mochi)
    };
    let directory = soon("the emotes of the other server", || async {
        let Ok(Answer::Directory { directory: Some(directory), .. }) = mochi.lock().await.live.get(Query::Directory { known: String::new() }).await else { panic!() };
        (!directory.emotes.is_empty()).then_some(directory)
    }).await;
    let shared = &directory.emotes[0];
    assert_eq!((shared.emote.name.as_str(), &shared.by, shared.emote.media.as_str()), ("moon", &luna.name, format!("{PURR}/{}", file.hash()).as_str()));
    assert_eq!((&directory.badges[..], &directory.worn[..]), (&[Badge { id: badge, text: "MOON".into(), color: "#aa66ff".into() }][..], &[(luna.name.clone(), vec![badge])][..]));
    // Its picture comes over when someone looks at it.
    let mochi = mochi.get_mut();
    let query = mochi.live.address(&shared.emote.media).await.unwrap();
    assert_eq!(two.purr.fetch(&shared.emote.media, &query).await.bytes().await.unwrap().len() as u64, file.size);

    let (space, _) = luna.live.space().await;
    mochi.join(space, MEOW).await;
    mochi.ok(Action::BugReport { report: Id::new(), space: Some(space), project: "purrlor".into(), text: "no cats".into(), app: String::new() }).await;
    let bugs = async |server: &Server| sqlx::query_as::<_, (String, String, String)>("select by, text, space from bug_reports").fetch_all(&server.db).await.unwrap();
    assert_eq!((bugs(&two.meow).await, bugs(&two.purr).await), (vec![(mochi.name.clone(), "no cats".into(), "Cats".into())], vec![]));

    remove_peer(&two.purr.db, MEOW).await.unwrap();
    two.purr.app.look_at_peers().await;
    let Ok(Answer::Directory { directory: Some(left), .. }) = mochi.live.get(Query::Directory { known: String::new() }).await else { panic!() };
    assert_eq!((left.badges.len(), left.worn.len(), left.emotes.len()), (0, 0, 0));
}

#[sqlx::test]
async fn each_server_tells_its_own_people(db: PgPool) {
    let two = Two::new(db).await;
    let (mut mochi, mut luna) = (Cat::new(&two.purr, "mochi").await, Cat::new(&two.meow, "luna").await);
    let (space, channel) = luna.live.space().await;
    mochi.join(space, MEOW).await;
    mochi.ok(Action::HearingSet { hearing: Hearing { words: vec!["tuna".into()], ..Hearing::default() } }).await;
    let first = Id::new();
    let send = |message, text: &str, reply| Action::MessageSend { space, channel, message, text: text.into(), reply, thread: None, poll: None, files: vec![], secret: None, nsfw: false };
    mochi.ok(send(first, "hello", None)).await;
    // What she listens for is her own server's business, and so is being answered.
    luna.ok(send(Id::new(), "fresh tuna", None)).await;
    luna.ok(send(Id::new(), "hi", Some(first))).await;
    let mochi = tokio::sync::Mutex::new(mochi);
    let all = soon("both are on the page", || async {
        let all = mochi.lock().await.activity().await;
        (all.len() == 2).then_some(all)
    }).await;
    assert_eq!(all.iter().map(|one| (one.what, one.text.as_str(), &one.by.name)).collect::<Vec<_>>(), [(Happened::Answered, "hi", &luna.name), (Happened::Word, "fresh tuna", &luna.name)]);
    assert!(luna.activity().await.is_empty());

    // Following someone there tells them.
    let mut mochi = mochi.into_inner();
    mochi.ok(Action::FollowPerson { account: luna.id, following: true }).await;
    let all = luna.activity().await;
    assert_eq!(all.iter().map(|one| (one.what, &one.by.name)).collect::<Vec<_>>(), [(Happened::Follow, &mochi.name)]);
    mochi.ok(Action::FollowPerson { account: luna.id, following: false }).await;
    assert!(luna.activity().await.is_empty());
    // A post of another server can be muted here.
    let post = luna.post(Audience::Public, "a @mochi post").await;
    assert!(!mochi.page(Feed::Person(luna.id), None).await[0].muted);
    mochi.ok(Action::PostMute { post, muted: true }).await;
    assert!(mochi.one(post).await.unwrap().0.muted);
}

#[sqlx::test]
async fn someone_elsewhere_is_invited_by_name(db: PgPool) {
    let two = Two::new(db).await;
    let mut mochi = Cat::new(&two.purr, "mochi").await;
    let mut luna = Cat::new(&two.meow, "luna").await;
    let mut nori = Cat::new(&two.meow, "nori").await;
    let (space, _) = mochi.live.space().await;
    mochi.ok(Action::SpaceChange { space, name: None, description: None, public: Some(false), icon: None }).await;
    let ask = |name: &str| (Id::new(), name.to_owned());
    let (invite, name) = ask("@luna:meow.example");
    mochi.no(Action::MemberInvite { space, invite, name: "@nobody:meow.example".into() }, Code::NotFound).await;
    // Nobody of purr has heard of her before.
    mochi.ok(Action::MemberInvite { space, invite, name }).await;
    let told = first(&mut luna).await;
    assert_eq!((told.what, told.by.name.as_str(), told.about, told.space, told.server.as_deref(), told.text.as_str()), (Happened::Invited, "@mochi:purr.example", Some(invite), Some(space), Some(PURR), "Cats"));
    assert!(luna.sees(&two.meow, space).await.is_none(), "told, and not put into it");
    let join = || Action::SpaceJoin { space, invite: Some(invite), server: Some(PURR.into()) };
    nori.no(join(), Code::NotFound).await;
    luna.ok(join()).await;
    luna.ok(Action::InviteDrop { invite }).await;
    assert!(luna.activity().await.is_empty());

    // From a member there, to somebody of their own server, who doesn't want to.
    let (invite, name) = ask("@nori:meow.example");
    luna.ok(Action::MemberInvite { space, invite, name }).await;
    let told = first(&mut nori).await;
    assert_eq!((told.by.name.as_str(), told.server.as_deref()), ("@luna:meow.example", Some(PURR)));
    nori.ok(Action::InviteDrop { invite }).await;
    let left = async || sqlx::query_scalar::<_, i64>("select count(*) from invites where person is not null and used = 0").fetch_one(&two.purr.db).await.unwrap();
    soon("purr knows", || async { (left().await == 0).then_some(()) }).await;
    // Again, and withdrawn.
    let (invite, name) = ask("@nori:meow.example");
    mochi.ok(Action::MemberInvite { space, invite, name }).await;
    first(&mut nori).await;
    mochi.ok(Action::InviteDelete { space, invite }).await;
    soon("it is off", || async { (sqlx::query_scalar::<_, i64>("select count(*) from activity where what = 'invited'").fetch_one(&two.meow.db).await.unwrap() == 0).then_some(()) }).await;
}
