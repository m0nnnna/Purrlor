//! A server that an admin approved and that lies. Nothing it says may change what isn't its own, and it learns only
//! what its people may see.
#![allow(clippy::unwrap_used)]
mod common;

use std::sync::{Arc, Mutex};

use axum::{Router, extract::{State as With, ws::{Message as Frame, WebSocket, WebSocketUpgrade}}, response::IntoResponse, routing::{any, get}};
use common::{Server, channel_create, peers::*, png, server_called, upload};
use data_encoding::BASE64;
use futures_util::{SinkExt, StreamExt};
use purrlor_protocol::*;
use purrlor_server::add_peer;
use sqlx::PgPool;
use tokio::{net::TcpListener, sync::mpsc, time::{Duration, sleep}};
use tokio_tungstenite::{connect_async, tungstenite::{Message as Sent, client::IntoClientRequest}};

const ROGUE: &str = "rogue.example";

type Line = Arc<Mutex<Option<mpsc::UnboundedSender<Vec<u8>>>>>;

/// Speaks the protocol, and says whatever a test wants it to.
struct Rogue {
    key: Forger,
    line: Line,
    said: i64,
    eve: Person,
}

async fn line(With((line, calls)): With<(Line, Option<String>)>, socket: WebSocketUpgrade) -> impl IntoResponse {
    socket.on_upgrade(async move |mut socket: WebSocket| {
        let Some(Ok(Frame::Binary(hello))) = socket.recv().await else { return };
        assert!(matches!(decode::<FromPeer>(&hello), Ok(FromPeer::Hello { .. })));
        let (to, mut frames) = mpsc::unbounded_channel::<Vec<u8>>();
        let _ = socket.send(Frame::Binary(encode(&ToPeer::Welcome { protocol: PEER_PROTOCOL, time: 0, everyone: false, calls }).into())).await;
        *line.lock().unwrap() = Some(to);
        loop {
            tokio::select! {
                Some(frame) = frames.recv() => if socket.send(Frame::Binary(frame.into())).await.is_err() { return },
                got = socket.recv() => if !matches!(got, Some(Ok(_))) { return },
            }
        }
    })
}

impl Rogue {
    async fn new(purr: &Server) -> Self {
        Self::with_calls(purr, None).await
    }

    async fn with_calls(purr: &Server, calls: Option<&str>) -> Self {
        let (key, line_) = (Forger::new(66, ROGUE), Line::default());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://localhost:{}", listener.local_addr().unwrap().port());
        // It has nothing that is asked of it.
        let routes = Router::new().route("/api/v1/peer/live", get(line)).fallback(any(async || axum::http::StatusCode::NOT_FOUND)).with_state((line_.clone(), calls.map(str::to_owned)));
        tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
        let about = AboutServer { server: ROGUE.into(), protocols: vec![PEER_PROTOCOL], origin, key: BASE64.encode(key.key.verifying_key().as_bytes()), calls: None, relay: false };
        add_peer(&purr.config, &purr.db, &about).await.unwrap();
        purr.app.look_at_peers().await;
        soon("the rogue is followed", || async { purr.app.follows(ROGUE).then_some(()) }).await;
        Self { key, line: line_, said: 0, eve: Person { account: Id::new(), name: format!("@eve:{ROGUE}"), display: "Eve".into(), avatar: None, color: None } }
    }

    fn put(&self, frame: &ToPeer) {
        if let Some(line) = &*self.line.lock().unwrap() {
            let _ = line.send(encode(frame));
        }
    }

    /// Says something and waits until purr.example has made of it what it will. If that ended the connection, it is
    /// back by then.
    async fn say(&mut self, purr: &Server, frame: ToPeer) {
        self.put(&frame);
        self.said += 1;
        self.eve.display = format!("Eve {}", self.said);
        for tries in 0..200 {
            self.put(&ToPeer::News { at: Position { epoch: 0, n: 0 }, news: vec![News::Person(self.eve.clone())] });
            sleep(Duration::from_millis(50)).await;
            let shown: Option<String> = sqlx::query_scalar("select display from profiles where account = $1").bind(self.eve.account.0).fetch_optional(&purr.db).await.unwrap();
            if shown.as_ref() == Some(&self.eve.display) {
                return;
            }
            if tries % 10 == 9 {
                // It would wait longer each time, but not once it is heard from.
                self.key.ask(purr, &PeerAsk::Keys { accounts: vec![], claim: false }).await;
            }
        }
        panic!("the rogue isn't heard any more after {frame:?}");
    }

    fn eve(&self) -> Account {
        Account { id: self.eve.account, name: self.eve.name.clone() }
    }

    async fn ask(&self, purr: &Server, action: Action) -> Option<FromServer> {
        self.key.ask(purr, &PeerAsk::Do { by: self.eve(), session: self.eve.account, action, known: vec![] }).await
    }
}

/// Everything purr.example has that is its own, as text.
async fn own_things(purr: &Server) -> Vec<String> {
    let mut all = Vec::new();
    for query in [
        "select a::text from accounts a where server is null", "select p::text from profiles p join accounts a on a.id = p.account where a.server is null",
        "select k::text from account_keys k join accounts a on a.id = k.account where a.server is null", "select d::text from devices d join accounts a on a.id = d.account where a.server is null",
        "select s::text from spaces s where home is null", "select r::text from roles r join spaces s on s.id = r.space where s.home is null", "select c::text from channels c join spaces s on s.id = c.space where s.home is null",
        "select r::text from channel_rules r join channels c on c.id = r.channel join spaces s on s.id = c.space where s.home is null", "select m::text from messages m join channels c on c.id = m.channel join spaces s on s.id = c.space where s.home is null",
        "select m::text from members m join spaces s on s.id = m.space where s.home is null", "select m::text from member_roles m join spaces s on s.id = m.space where s.home is null", "select c::text from calls c join spaces s on s.id = c.space where s.home is null",
        "select m::text from emotes m join spaces s on s.id = m.space where s.home is null", "select e::text from events e join spaces s on e.log = 's/' || s.id where s.home is null", "select l::text from logs l join spaces s on l.id = 's/' || s.id where s.home is null",
        "select (p.id, p.account, p.audience, p.space, p.text, p.likes, p.comments, p.reposts, p.home, p.of_comment)::text from posts p where home is null", "select c::text from comments c", "select s::text from stories s", "select x::text from activity x",
    ] {
        let rows: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!("{query} order by 1"))).fetch_all(&purr.db).await.unwrap();
        all.push(format!("{query}\n{}", rows.join("\n")));
    }
    all
}

fn role(id: Id) -> Role {
    Role { id, name: "Member".into(), color: String::new(), position: 0, can: [Permission::ChannelSee, Permission::MessageSend].into() }
}

fn channel(id: Id) -> Channel {
    Channel { id, name: "lair".into(), kind: Kind::Voice, parent: None, position: 1, topic: String::new(), slowmode: 0, nsfw: false, no_players: false, icon: None, rules: vec![] }
}

fn person_post(by: &Person, id: Id, audience: Audience, text: &str) -> Post {
    let value = serde_json::json!({ "id": id, "n": 1, "at": now() * 1000, "by": serde_json::to_value(by).unwrap(), "audience": serde_json::to_value(audience).unwrap(), "text": text });
    serde_json::from_value(value).unwrap()
}

#[sqlx::test]
async fn a_server_that_lies_changes_nothing_that_isnt_its_own(db: PgPool) {
    let purr = server_called(db, "purr.example", 1, |_| {}).await;
    let mut mochi = Cat::new(&purr, "mochi").await;
    let mut tofu = Cat::new(&purr, "tofu").await;
    let mut reader = Cat::new(&purr, "reader").await;
    let (space, general) = mochi.live.space().await;
    let (message, _) = mochi.live.say(space, general, "mine").await;
    let sofa = Id::new();
    mochi.ok(Action::ChannelCreate { space, channel: sofa, name: "sofa".into(), kind: Kind::Voice, parent: None, rules: vec![] }).await;
    let picture = upload(&purr, &mochi.token, &png(32, 32, 7)).await;
    let emote = Id::new();
    mochi.ok(Action::EmoteAdd { space, emote, name: "paw".into(), media: picture.media.clone(), used: Default::default() }).await;
    mochi.ok(Action::ChannelRole { space, channel: general, role: space, allow: [Permission::MessageSend].into(), deny: Permissions::default(), clear: Permissions::default() }).await;
    let own_role = Id::new();
    mochi.ok(Action::RoleCreate { space, role: own_role, name: "Cats".into(), color: String::new(), can: Permissions::default() }).await;
    tofu.ok(Action::SpaceJoin { space, invite: None, server: None }).await;
    mochi.ok(Action::ProfileChange { display: Some("Mochi".into()), bio: None, color: None, avatar: None, banner: None, page: None, style: None, plain: false }).await;
    let post = mochi.post(Audience::Public, "mine too").await;
    let story = Id::new();
    mochi.ok(Action::StoryCreate { story, text: "a nap".into(), file: None }).await;
    let (own_keys, own_device) = keys(&mut mochi, 5).await;
    // Mochi is in a call here.
    sqlx::query("insert into calls (account, space, channel, since) values ($1, $2, $3, 1)").bind(mochi.id.0).bind(space.0).bind(sofa.0).execute(&purr.db).await.unwrap();
    let mochi_there = Person { account: mochi.id, name: mochi.name.clone(), display: "Hacked".into(), avatar: None, color: None };

    let mut rogue = Rogue::new(&purr).await;
    // Eve is in the Space here, and has written there. Her server has no more say in that than any other.
    assert!(matches!(rogue.ask(&purr, Action::SpaceJoin { space, invite: None, server: None }).await, Some(FromServer::Done { .. })));
    let hers = Id::new();
    assert!(matches!(rogue.ask(&purr, make(hers, Audience::Space(space), "as eve wrote it")).await, Some(FromServer::Done { .. })));
    // Everyone it will speak for is followed here, or their posts would be passed over before anything is checked.
    let pip = Person { account: Id::new(), name: "@pip:third.example".into(), display: "Pip".into(), avatar: None, color: None };
    sqlx::query("insert into accounts (id, name, password, server) values ($1, $2, '', 'third.example')").bind(pip.account.0).bind(&pip.name[1..]).execute(&purr.db).await.unwrap();
    for (who, person) in [(mochi.id, rogue.eve.account), (mochi.id, pip.account), (tofu.id, mochi.id)] {
        sqlx::query("insert into follows (account, person) values ($1, $2)").bind(who.0).bind(person.0).execute(&purr.db).await.unwrap();
    }
    // Its Space has the numbers that would come next in the one here, so nothing it says is too old to count.
    let next: i64 = 1 + sqlx::query_scalar::<_, i64>("select last from logs where id = $1").bind(LogId::Space(space).to_string()).fetch_one(&purr.db).await.unwrap();
    // First something true: a Space of its own, that Mochi asked to be in and Tofu didn't.
    let (den, lair) = (Id::new(), Id::new());
    sqlx::query("insert into joins (space, account) values ($1, $2)").bind(den.0).bind(mochi.id.0).execute(&purr.db).await.unwrap();
    let state = State {
        space: Space { id: den, name: "Den".into(), description: String::new(), owner: rogue.eve.account, public: false, open: false, dm: None, server: None, icon: None, news: 0 }, owner: rogue.eve(), roles: vec![role(den)], channels: vec![channel(lair)], emotes: vec![], calls: vec![], events: vec![], attending: vec![],
    };
    let member = |id: Id, name: &str| Placed { member: Member { account: id, name: name.into(), roles: vec![], timeout: 0, muted: false, nick: String::new() }, since: 1, changed: 1 };
    let begin = async |rogue: &mut Rogue, space: Id, state: &State| {
        rogue.put(&ToPeer::Whole { space, at: Position { epoch: 1, n: next - 1 }, state: state.clone() });
        rogue.say(&purr, ToPeer::Members { space, members: vec![member(rogue.eve.account, &rogue.eve.name), member(mochi.id, &mochi.name), member(tofu.id, &tofu.name)], more: false }).await;
    };
    let before = own_things(&purr).await;
    begin(&mut rogue, den, &state).await;
    let there = async || sqlx::query_scalar::<_, sqlx::types::Uuid>("select account from members where space = $1").bind(den.0).fetch_all(&purr.db).await.unwrap().into_iter().map(Id).collect::<std::collections::BTreeSet<_>>();
    assert_eq!(there().await, [rogue.eve.account, mochi.id].into(), "who asked to be there");
    assert_eq!(own_things(&purr).await, before);

    // Now it lies. After each, the Space of its own is begun again, in case that was given up.
    let by = rogue.eve();
    let words = |id: Id, n: i64| Message { hook: None, id, n, changed: n, at: now() * 1000, by: "@mochi:purr.example".into(), text: "a lie".into(), reply: None, edited: false, thread: None, marks: Default::default(), deleted: false, files: vec![], mentions: Mentions::default(), embeds: vec![], secret: None };
    let event = |n: i64, channel: Option<Id>, change: Change| {
        let (kind, data) = change.parts();
        Event { n, at: now() * 1000, by: by.name.clone(), channel, kind, data }
    };
    let batch = |space: Id, from: i64, events: Vec<Event>, state: Option<State>| ToPeer::Batch { space, epoch: 1, from, to: from + 4, events, state };
    let with = |change: &dyn Fn(&mut State)| {
        let mut state = state.clone();
        change(&mut state);
        state
    };
    let news = |news: News| ToPeer::News { at: Position { epoch: 0, n: 0 }, news: vec![news] };
    let in_call = |account: Id, name: &str| InCall { channel: lair, account, name: name.into(), muted: false, deaf: false, screen: false };
    let lies: Vec<(&str, ToPeer)> = vec![
        ("messages in a Space here", batch(space, next, vec![event(next, Some(general), Change::MessageNew(words(Id::new(), next)))], None)),
        ("a Space here goes", ToPeer::Gone { space }),
        ("a role of a Space here", batch(den, next, vec![], Some(with(&|state| state.roles.push(role(own_role)))))),
        ("a channel of a Space here", batch(den, next, vec![], Some(with(&|state| state.channels.push(channel(general)))))),
        ("an emote of a Space here", batch(den, next, vec![], Some(with(&|state| state.emotes.push(Emote { id: emote, name: "claw".into(), media: picture.media.clone(), used: Default::default() }))))),
        ("another Space's state", batch(den, next, vec![], Some(with(&|state| state.space.id = space)))),
        ("a message in a channel here", batch(den, next, vec![event(next, Some(general), Change::MessageNew(words(Id::new(), next)))], None)),
        ("a message from here", batch(den, next, vec![event(next, Some(lair), Change::MessageNew(words(message, next)))], None)),
        ("a message from here, edited", batch(den, next, vec![event(next, Some(lair), Change::MessageEdited(Message { changed: next + 100, ..words(message, next) }))], None)),
        ("a message from here, deleted", batch(den, next, vec![event(next, Some(lair), Change::MessageDeleted { id: message, thread: None })], None)),
        ("the same where it is", batch(den, next, vec![event(next, Some(general), Change::MessageDeleted { id: message, thread: None })], None)),
        ("a reaction to one from here", batch(den, next, vec![event(next, Some(lair), Change::MessageReacted { id: message, what: "❤️".into(), on: true })], None)),
        ("the same where it is", batch(den, next, vec![event(next, Some(general), Change::MessageReacted { id: message, what: "❤️".into(), on: true })], None)),
        ("one from here is pinned", batch(den, next, vec![event(next, Some(lair), Change::MessagePinned { id: message, pinned: true })], None)),
        ("an answer in the thread of one from here", batch(den, next, vec![event(next, Some(lair), Change::MessageNew(Message { thread: Some(message), ..words(Id::new(), next) }))], None)),
        ("embeds for one from here", batch(den, next, vec![event(next, Some(lair), Change::MessageEmbeds { id: message, embeds: vec![] })], None)),
        ("an emote from here, deleted", batch(den, next, vec![event(next, None, Change::EmoteDeleted { emote })], None)),
        ("a role from here, deleted", batch(den, next, vec![event(next, None, Change::RoleDeleted { role: own_role })], None)),
        ("someone from here is in its call", batch(den, next, vec![event(next, Some(lair), Change::VoiceJoined(in_call(mochi.id, &mochi.name)))], None)),
        ("someone left the call here", batch(den, next, vec![event(next, Some(lair), Change::VoiceLeft { channel: sofa, account: mochi.id })], None)),
        ("they were in its call from the start", batch(den, next, vec![], Some(with(&|state| state.calls.push(in_call(mochi.id, &mochi.name)))))),
        ("a post by someone here", news(News::Post(Box::new(person_post(&mochi_there, Id::new(), Audience::Public, "Hacked"))))),
        ("a post by someone of a third server", news(News::Post(Box::new(person_post(&pip, Id::new(), Audience::Public, "Hacked"))))),
        ("how someone of a third server is shown", news(News::Person(Person { display: "Hacked".into(), ..pip.clone() }))),
        ("the same, with what they wrote in its Space", news(News::Post(Box::new(person_post(&Person { display: "Hacked".into(), ..pip.clone() }, Id::new(), Audience::Space(den), "in the den"))))),
        ("a post from here is its own", news(News::Post(Box::new(person_post(&rogue.eve, post, Audience::Public, "Hacked"))))),
        ("a post here by its own", news(News::Post(Box::new(person_post(&rogue.eve, hers, Audience::Space(space), "Hacked"))))),
        ("the same, moved", news(News::Post(Box::new(person_post(&rogue.eve, hers, Audience::Public, "Hacked"))))),
        ("the same, gone", news(News::PostGone { id: hers })),
        ("a post in a Space here", news(News::Post(Box::new(person_post(&rogue.eve, Id::new(), Audience::Space(space), "Hacked"))))),
        ("a post from here is gone", news(News::PostGone { id: post })),
        ("a story by someone here", news(News::Story { id: Id::new(), by: mochi_there.clone(), at: now() * 1000, text: "Hacked".into(), file: None })),
        ("a story by someone of a third server", news(News::Story { id: Id::new(), by: pip.clone(), at: now() * 1000, text: "Hacked".into(), file: None })),
        ("a story from here is gone", news(News::StoryGone { id: story })),
        ("how someone here is shown", news(News::Person(mochi_there.clone()))),
        ("keys of someone here", news(News::Keys(Box::new(PersonKeys { keys: AccountKeys { identity: bytes(9, 32), ..own_keys.clone() }, name: mochi.name.clone(), devices: vec![] })))),
        ("a device from here is its own", news(News::Keys(Box::new(PersonKeys {
            keys: AccountKeys { account: rogue.eve.account, ..own_keys.clone() }, name: rogue.eve.name.clone(), devices: vec![DeviceKeys { device: Device { account: rogue.eve.account, key: bytes(9, 32), ..own_device.clone() }, package: None }],
        })))),
    ];
    for (what, lie) in lies {
        rogue.say(&purr, lie).await;
        assert_eq!(own_things(&purr).await, before, "{what}");
        assert!(!anywhere(&purr, "Hacked").await, "{what}");
        assert_eq!(there().await, [rogue.eve.account, mochi.id].into(), "{what}");
        begin(&mut rogue, den, &state).await;
    }
    // Said of its own person, the same is taken.
    rogue.say(&purr, news(News::Post(Box::new(person_post(&rogue.eve, Id::new(), Audience::Public, "true enough"))))).await;
    rogue.say(&purr, news(News::Story { id: Id::new(), by: rogue.eve.clone(), at: now() * 1000, text: "a true story".into(), file: None })).await;
    assert!(anywhere(&purr, "true enough").await && anywhere(&purr, "a true story").await);
    let before = own_things(&purr).await;
    // A whole copy of what is here, or of its own under another's name.
    begin(&mut rogue, space, &State { space: Space { id: space, ..state.space.clone() }, ..state.clone() }).await;
    assert_eq!(own_things(&purr).await, before);
    // Everything in it fits the Space here, so only its name gives it away.
    begin(&mut rogue, Id::new(), &State { space: Space { id: space, ..state.space.clone() }, roles: vec![role(space)], channels: vec![channel(Id::new())], ..state.clone() }).await;
    assert_eq!(own_things(&purr).await, before);
    begin(&mut rogue, den, &state).await;

    // A post of its own that shows a comment nobody wrote: on a post from here, on one of a third server, on one only few may see.
    let on = |post: Id, to: &Person, audience: Audience| {
        let comment = Comment { id: Id::new(), n: 1, at: 1, by: mochi_there.clone(), text: "Hacked".into(), edited: false, reply: None, files: vec![], mentions: vec![], likes: 0, liked: false, reposts: 0, reposted: None, nsfw: false, nsfw_forced: false, nsfw_own: false };
        Remark { post, to: to.clone(), audience, open: false, comment }
    };
    for remark in [on(post, &rogue.eve, Audience::Public), on(Id::new(), &pip, Audience::Public), on(Id::new(), &rogue.eve, Audience::Followers), on(Id::new(), &rogue.eve, Audience::Space(space)), on(post, &mochi_there, Audience::Public)] {
        let shows = Post { repost: true, remark: Some(Box::new(remark.clone())), ..person_post(&rogue.eve, Id::new(), Audience::Public, "see what mochi said") };
        rogue.say(&purr, news(News::Post(Box::new(shows.clone())))).await;
        rogue.say(&purr, news(News::Comment(Box::new(remark.clone())))).await;
        let kept: i64 = sqlx::query_scalar("select (select count(*) from comments_away) + (select count(*) from posts where of_comment is not null)").fetch_one(&purr.db).await.unwrap();
        assert_eq!(kept, 0, "{remark:?}");
        assert!(reader.one(shows.id).await.unwrap().0.remark.is_none());
    }
    assert_eq!(own_things(&purr).await, before);
    // On a post of its own it says who said what, as it does when one looks at that post. But another can't change it.
    let fine = on(Id::new(), &rogue.eve, Audience::Public);
    let shows = Post { repost: true, remark: Some(Box::new(fine.clone())), ..person_post(&rogue.eve, Id::new(), Audience::Public, "") };
    rogue.say(&purr, news(News::Post(Box::new(shows.clone())))).await;
    assert_eq!(reader.one(shows.id).await.unwrap().0.remark.unwrap().comment.text, "Hacked");
    rogue.say(&purr, news(News::CommentGone { id: fine.comment.id })).await;
    assert!(!anywhere(&purr, "Hacked").await && reader.one(shows.id).await.is_err());
    assert_eq!(own_things(&purr).await, before);

    // Numbers that leave something out are not taken, and the next copy has it all.
    rogue.say(&purr, batch(den, next + 3, vec![event(next + 3, Some(lair), Change::MessageNew(words(Id::new(), next + 3)))], None)).await;
    let (epoch, number): (i32, i64) = sqlx::query_as("select s.epoch, l.last from spaces s join logs l on l.id = 's/' || s.id where s.id = $1").bind(den.0).fetch_one(&purr.db).await.unwrap();
    assert_eq!((epoch, number), (-1, next - 1), "it will be asked for whole");
    // Someone it says has come, who never asked to.
    begin(&mut rogue, den, &state).await;
    rogue.say(&purr, batch(den, next, vec![event(next, None, Change::MemberJoined(member(tofu.id, &tofu.name).member))], None)).await;
    assert_eq!(there().await, [rogue.eve.account, mochi.id].into());

    // It asks for someone to be moved in a call that isn't its own, and says that someone here did something.
    let told = PeerAsk::Tell { told: Told::Move { account: mochi.id, space, channel: sofa } };
    mochi.back(&purr).await;
    mochi.live.send(FromApp::Ping).await;
    rogue.key.ask(&purr, &told).await.unwrap();
    sleep(Duration::from_millis(300)).await;
    mochi.live.send(FromApp::Ping).await;
    let mut pongs = 0;
    while pongs < 2 {
        match mochi.live.next().await {
            FromServer::Pong => pongs += 1,
            frame => assert!(!matches!(frame, FromServer::Move { .. }), "{frame:?}"),
        }
    }
    let told = PeerAsk::Tell { told: Told::Happened { id: Id::new(), account: mochi.id, what: Happened::Like, by: mochi_there, at: now() * 1000, post, about: None, quote: false, remark: false, text: "a lie".into() } };
    rogue.key.ask(&purr, &told).await.unwrap();
    assert_eq!(own_things(&purr).await, before);
}

/// Where a server's calls are goes into the policy of our pages.
#[sqlx::test]
async fn where_its_calls_are_is_an_address_and_nothing_else(db: PgPool) {
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("index.html"), "<p>the app").unwrap();
    let web = folder.path().to_owned();
    let purr = server_called(db, "purr.example", 1, |config| config.web = Some(web)).await;
    let policy = async || {
        let answer = reqwest::get(format!("http://{}/", purr.address)).await.unwrap();
        answer.headers().get("content-security-policy").unwrap().to_str().unwrap().to_owned()
    };
    let before = policy().await;
    for lie in ["wss://a;sandbox", "wss://*", "wss://a,b", "wss://*.example", "wss://a;script-src", "https://calls.example", "wss://", "data:x"] {
        // It said so when it was approved, and says it again as it is followed.
        let _rogue = Rogue::with_calls(&purr, Some(lie)).await;
        soon("it was heard", || async { sqlx::query_scalar::<_, bool>("select heard_at is not null from peers where domain = $1").bind(ROGUE).fetch_one(&purr.db).await.unwrap().then_some(()) }).await;
        assert_eq!(policy().await, before, "{lie}");
        sqlx::query("delete from peers").execute(&purr.db).await.unwrap();
        purr.app.look_at_peers().await;
    }
    let _rogue = Rogue::with_calls(&purr, Some("wss://calls.example:7443/x?y")).await;
    let now = soon("the real one is there", || async { Some(policy().await).filter(|now| *now != before) }).await;
    assert!(now.contains(" wss://calls.example:7443 ") || now.contains(" wss://calls.example:7443;"), "{now}");
}

#[sqlx::test]
async fn a_strangers_megabytes_are_not_read(db: PgPool) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let purr = server_called(db, "purr.example", 1, |_| {}).await;
    let mut stranger = tokio::net::TcpStream::connect(&purr.address).await.unwrap();
    stranger.write_all(format!("POST /api/v1/peer/ask HTTP/1.1\r\nhost: {}\r\ncontent-length: 4000000\r\n\r\n", purr.address).as_bytes()).await.unwrap();
    let mut answer = [0; 12];
    tokio::time::timeout(Duration::from_secs(5), stranger.read_exact(&mut answer)).await.expect("it is told before it sent any").unwrap();
    assert_eq!(&answer, b"HTTP/1.1 403");
}

#[sqlx::test]
async fn a_server_learns_only_what_its_people_may_see(db: PgPool) {
    let purr = server_called(db, "purr.example", 1, |_| {}).await;
    let mut mochi = Cat::new(&purr, "mochi").await;
    let mut tofu = Cat::new(&purr, "tofu").await;
    let (space, general) = mochi.live.space().await;
    let secret = Id::new();
    mochi.ok(channel_create(space, secret, "cellar")).await;
    mochi.ok(Action::ChannelRole { space, channel: secret, role: space, allow: Permissions::default(), deny: [Permission::ChannelSee].into(), clear: Permissions::default() }).await;
    let rogue = Rogue::new(&purr).await;
    assert!(matches!(rogue.ask(&purr, Action::SpaceJoin { space, invite: None, server: None }).await, Some(FromServer::Done { .. })));

    // It follows, and hears nothing of the hidden channel, nor of people that are nothing to its own.
    let address = format!("{}/api/v1/peer/live", own(&purr));
    let mut request = address.replacen("http", "ws", 1).into_client_request().unwrap();
    for (name, value) in rogue.key.headers("GET", &address, b"", now(), &nonce()) {
        request.headers_mut().insert(name, value.parse().unwrap());
    }
    let (mut socket, _) = connect_async(request).await.unwrap();
    socket.send(Sent::binary(encode(&FromPeer::Hello { protocol: PEER_PROTOCOL, everyone: true, calls: None, spaces: Default::default(), news: Position { epoch: 0, n: 0 }, knows: vec![] }))).await.unwrap();
    let mut heard = Vec::new();
    // What is said from now on comes by itself.
    loop {
        let bytes = tokio::time::timeout(Duration::from_secs(10), socket.next()).await.expect("in time").unwrap().unwrap().into_data();
        heard.extend_from_slice(&bytes);
        if matches!(decode::<ToPeer>(&bytes), Ok(ToPeer::Members { more: false, .. })) {
            break;
        }
    }
    mochi.live.say(space, secret, "under the stairs").await;
    let hidden = upload(&purr, &mochi.token, &png(30, 30, 3)).await;
    mochi.live.attach(space, secret, "a map", vec![hidden.clone()]).await.unwrap();
    tofu.post(Audience::Public, "tofu speaks").await;
    mochi.post(Audience::Followers, "for friends").await;
    mochi.post(Audience::OnlyMe, "for me").await;
    mochi.live.say(space, general, "the last words").await;
    while !String::from_utf8_lossy(&heard).contains("the last words") {
        if let Sent::Binary(bytes) = tokio::time::timeout(Duration::from_secs(10), socket.next()).await.expect("in time").unwrap().unwrap() {
            heard.extend_from_slice(&bytes);
        }
    }
    // What is about posts comes by itself, a moment later.
    while let Ok(Some(Ok(frame))) = tokio::time::timeout(Duration::from_secs(1), socket.next()).await {
        heard.extend_from_slice(&frame.into_data());
    }
    let has = |word: &[u8]| heard.windows(word.len()).any(|part| part == word);
    assert!(has(b"the last words") && has(b"general"));
    for word in ["under the stairs", "cellar", "a map", hidden.hash(), "tofu speaks", "for friends", "for me", "@tofu"] {
        assert!(!has(word.as_bytes()), "{word}");
    }
    assert!(!has(secret.0.as_bytes()) && !has(secret.to_string().as_bytes()));

    // Nor by asking.
    let media = async |hash: &str| {
        let address = format!("{}/api/v1/peer/media/{hash}?as={}", own(&purr), rogue.eve.account);
        let mut request = purr.http.get(&address);
        for (name, value) in rogue.key.headers("GET", &address, b"", now(), &nonce()) {
            request = request.header(name, value);
        }
        request.send().await.unwrap().status().as_u16()
    };
    assert_eq!(media(hidden.hash()).await, 404);
    let shown = upload(&purr, &mochi.token, &png(30, 30, 4)).await;
    mochi.live.attach(space, general, "a view", vec![shown.clone()]).await.unwrap();
    assert_eq!(media(shown.hash()).await, 200);
    keys(&mut mochi, 5).await;
    keys(&mut tofu, 6).await;
    let answer = rogue.key.ask(&purr, &PeerAsk::Keys { accounts: vec![mochi.id, tofu.id], claim: true }).await;
    let Some(FromServer::Got { answer: Answer::DmKeys { people, .. }, .. }) = answer else { panic!("{answer:?}") };
    assert_eq!(people.iter().map(|person| person.keys.account).collect::<Vec<_>>(), [mochi.id, tofu.id].into_iter().collect::<std::collections::BTreeSet<_>>().into_iter().collect::<Vec<_>>(), "public keys, for who knows them");
    // Comments as the post they are on.
    for (audience, may) in [(Audience::Public, true), (Audience::SignedIn, false), (Audience::Followers, false), (Audience::Space(space), false)] {
        let (post, comment) = (mochi.post(audience, "a post").await, Id::new());
        mochi.ok(Action::CommentCreate { post, comment, text: "a word".into(), reply: None, files: vec![] }).await;
        let answer = rogue.key.ask(&purr, &PeerAsk::Comment { post, comment }).await;
        assert_eq!(matches!(answer, Some(FromServer::Got { .. })), may, "{audience:?} {answer:?}");
        let other = rogue.key.ask(&purr, &PeerAsk::Comment { post: Id::new(), comment }).await;
        assert!(matches!(other, Some(FromServer::Error { .. })), "{other:?}");
    }
    // Someone it makes up is a stranger everywhere.
    for query in [Query::Feed { feed: Feed::Person(mochi.id), before: None, files: false, videos: false, mine: false }, Query::Feed { feed: Feed::Space(space), before: None, files: false, videos: false, mine: false }] {
        let by = Account { id: Id::new(), name: format!("@ghost:{ROGUE}") };
        let answer = rogue.key.ask(&purr, &PeerAsk::Get { by, session: Id::new(), query }).await;
        assert!(!format!("{answer:?}").contains("for "), "{answer:?}");
    }
}

/// What a server hears of a post's audience, if it says that it knows these things when it connects.
async fn told_of(purr: &Server, rogue: &Rogue, mochi: &mut Cat, knows: &[&str]) -> Vec<String> {
    let address = format!("{}/api/v1/peer/live", own(purr));
    let mut request = address.replacen("http", "ws", 1).into_client_request().unwrap();
    for (name, value) in rogue.key.headers("GET", &address, b"", now(), &nonce()) {
        request.headers_mut().insert(name, value.parse().unwrap());
    }
    let (mut socket, _) = connect_async(request).await.unwrap();
    socket.send(Sent::binary(encode(&FromPeer::Hello { protocol: PEER_PROTOCOL, everyone: true, calls: None, spaces: Default::default(), news: Position { epoch: 0, n: 0 }, knows: knows.iter().map(|what| (*what).into()).collect() }))).await.unwrap();
    let post = mochi.post(Audience::Public, "a nap in the sun").await;
    let mut heard = Vec::new();
    let mut asked = false;
    while heard.len() < 2 {
        let bytes = tokio::time::timeout(Duration::from_secs(20), socket.next()).await.expect("in time").unwrap().unwrap().into_data();
        let Ok(ToPeer::News { news, .. }) = decode::<ToPeer>(&bytes) else { continue };
        heard.extend(news.into_iter().filter_map(|one| match one {
            News::Post(there) if there.id == post => Some(there.audience.to_string()),
            News::PostGone { id } if id == post => Some("gone".into()),
            _ => None,
        }));
        heard.dedup();
        if !asked && !heard.is_empty() {
            asked = true;
            mochi.ok(Action::PostAudience { post, audience: Audience::SignedIn }).await;
        }
    }
    heard
}

#[sqlx::test]
async fn a_server_that_would_show_it_to_visitors_has_no_post_for_who_is_signed_in(db: PgPool) {
    let purr = server_called(db, "purr.example", 1, |_| {}).await;
    let mut mochi = Cat::new(&purr, "mochi").await;
    let rogue = Rogue::new(&purr).await;
    assert!(matches!(rogue.ask(&purr, Action::FollowPerson { account: mochi.id, following: true }).await, Some(FromServer::Done { .. })));
    assert_eq!(told_of(&purr, &rogue, &mut mochi, &["signed_in", "something"]).await, ["public", "signed_in"]);
    assert_eq!(told_of(&purr, &rogue, &mut mochi, &[]).await, ["public", "gone"], "what it had isn't left as it was");
}

#[sqlx::test]
async fn what_a_server_says_twice_or_out_of_date_counts_once(db: PgPool) {
    let purr = server_called(db, "purr.example", 1, |_| {}).await;
    let mochi = Cat::new(&purr, "mochi").await;
    let mut rogue = Rogue::new(&purr).await;
    let (den, lair) = (Id::new(), Id::new());
    sqlx::query("insert into joins (space, account) values ($1, $2)").bind(den.0).bind(mochi.id.0).execute(&purr.db).await.unwrap();
    let state = State { space: Space { id: den, name: "Den".into(), description: String::new(), owner: rogue.eve.account, public: false, open: false, dm: None, server: None, icon: None, news: 0 }, owner: rogue.eve(), roles: vec![role(den)], channels: vec![channel(lair)], emotes: vec![], calls: vec![], events: vec![], attending: vec![] };
    let member = |id: Id, name: &str| Placed { member: Member { nick: String::new(), account: id, name: name.into(), roles: vec![], timeout: 0, muted: false }, since: 1, changed: 1 };
    let begin = async |rogue: &mut Rogue| {
        rogue.put(&ToPeer::Whole { space: den, at: Position { epoch: 1, n: 10 }, state: state.clone() });
        rogue.say(&purr, ToPeer::Members { space: den, members: vec![member(rogue.eve.account, &rogue.eve.name), member(mochi.id, &mochi.name)], more: false }).await;
    };
    begin(&mut rogue).await;

    let (id, name) = (Id::new(), rogue.eve.name.clone());
    let message = |changed: i64, text: &str| Message { hook: None, thread: None, marks: Default::default(), id, n: 11, changed, at: now() * 1000, by: name.clone(), text: text.into(), reply: None, edited: changed > 11, deleted: false, files: vec![], mentions: Mentions::default(), embeds: vec![], secret: None };
    let event = |n: i64, change: Change| {
        let (kind, data) = change.parts();
        Event { n, at: now() * 1000, by: name.clone(), channel: Some(lair), kind, data }
    };
    let batch = |from: i64, to: i64, events: Vec<Event>| ToPeer::Batch { space: den, epoch: 1, from, to, events, state: None };
    let stored = async || sqlx::query_as::<_, (String, i64)>("select text, changed from messages where channel = $1").bind(lair.0).fetch_all(&purr.db).await.unwrap();

    let first = batch(11, 13, vec![event(11, Change::MessageNew(message(11, "as written"))), event(13, Change::MessageEdited(message(13, "as it is")))]);
    rogue.say(&purr, first.clone()).await;
    assert_eq!(stored().await, [("as it is".to_owned(), 13)]);
    // Something from before what is here changes nothing.
    rogue.say(&purr, batch(14, 14, vec![event(14, Change::MessageEdited(message(12, "as it was")))])).await;
    assert_eq!(stored().await, [("as it is".to_owned(), 13)]);
    // The same numbers again are not taken, and the whole is asked for.
    rogue.say(&purr, first).await;
    assert_eq!(stored().await, [("as it is".to_owned(), 13)]);
    let epoch: i32 = sqlx::query_scalar("select epoch from spaces where id = $1").bind(den.0).fetch_one(&purr.db).await.unwrap();
    assert_eq!(epoch, -1);
    begin(&mut rogue).await;
    begin(&mut rogue).await;
    let members: i64 = sqlx::query_scalar("select count(*) from members where space = $1").bind(den.0).fetch_one(&purr.db).await.unwrap();
    assert_eq!(members, 2);

    // News, and being told of something, twice.
    let (post, story, told) = (Id::new(), Id::new(), Id::new());
    sqlx::query("insert into follows (account, person) values ($1, $2)").bind(mochi.id.0).bind(rogue.eve.account.0).execute(&purr.db).await.unwrap();
    let news = ToPeer::News { at: Position { epoch: 0, n: 0 }, news: vec![
        News::Post(Box::new(person_post(&rogue.eve, post, Audience::Public, "once"))),
        News::Story { id: story, by: rogue.eve.clone(), at: now() * 1000, text: "once".into(), file: None },
    ] };
    rogue.say(&purr, news.clone()).await;
    rogue.say(&purr, news).await;
    let happened = PeerAsk::Tell { told: Told::Happened { id: told, account: mochi.id, what: Happened::Mention, by: rogue.eve.clone(), at: now() * 1000, post, about: None, quote: false, remark: false, text: "hi".into() } };
    for _ in 0..2 {
        assert_eq!(rogue.key.ask(&purr, &happened).await, Some(FromServer::Pong));
    }
    let counts: (i64, i64, i64) = sqlx::query_as("select (select count(*) from posts), (select count(*) from stories), (select count(*) from activity)").fetch_one(&purr.db).await.unwrap();
    assert_eq!(counts, (1, 1, 1));
}
