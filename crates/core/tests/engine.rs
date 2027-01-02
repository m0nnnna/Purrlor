//! The engine and its store, given frames by hand.
#![allow(clippy::unwrap_used)]
use std::collections::BTreeMap;

use purrlor_core::{Engine, Store, Verdict, protocol::*};

const ME: &str = "@mochi:purr.example";

struct Test {
    engine: Engine,
    account: Id,
    space: Id,
    channel: Id,
}

fn message(n: i64, text: &str) -> Message {
    Message { hook: None, id: Id::new(), n, changed: n, at: n, by: "@luna:purr.example".into(), text: text.into(), reply: None, edited: false, thread: None, marks: Default::default(), deleted: false, files: vec![], embeds: vec![], mentions: Mentions::default(), secret: None }
}

fn role(id: Id, position: i64, can: &[Permission]) -> Role {
    Role { id, name: "a role".into(), color: String::new(), position, can: can.iter().copied().collect() }
}

fn channel(id: Id, name: &str, position: i64) -> Channel {
    Channel { id, name: name.into(), kind: Kind::Text, parent: None, position, topic: String::new(), slowmode: 0, nsfw: false, no_players: false, icon: None, rules: vec![] }
}

fn event(n: i64, channel: Option<Id>, change: Change) -> Event {
    let (kind, data) = change.parts();
    Event { n, at: n, by: ME.into(), channel, kind, data }
}

impl Test {
    /// Greeted, and in one Space with one channel, at number 10 of its log.
    fn new() -> Self {
        let mut test = Self { engine: Engine::new(Store::in_memory().unwrap(), "test"), account: Id::new(), space: Id::new(), channel: Id::new() };
        test.greet();
        test.take(FromServer::Snapshot {
            log: LogId::Account(test.account),
            at: Position { epoch: 1, n: 1 },
            state: Snapshot::Account { account: Account { id: test.account, name: ME.into() }, spaces: vec![test.space], levels: vec![], security: vec![], blocked: vec![], nsfw: vec![], saved: vec![], reminders: vec![], order: vec![], previews: Previews::default(), away: BTreeMap::new() },
        });
        test.snapshot(1, 10);
        test
    }

    fn greet(&mut self) -> BTreeMap<LogId, Position> {
        let FromApp::Hello { logs, .. } = self.engine.hello(None).unwrap() else { panic!() };
        self.take(FromServer::Welcome { protocol: 1, session: Id::new(), features: vec![], time: 0, limits: Limits { message: MAX_TEXT, upload: 1, video: 1 } });
        logs
    }

    fn snapshot(&mut self, epoch: i32, n: i64) {
        let state = Snapshot::Space {
            space: Space { id: self.space, name: "Cats".into(), description: String::new(), owner: Id::new(), public: false, open: false, dm: None, server: None, icon: None, news: 0 },
            roles: vec![role(self.space, 0, &[Permission::ChannelSee, Permission::MessageSend])],
            me: Member { account: self.account, name: ME.into(), roles: vec![], timeout: 0, muted: false, nick: String::new() },
            channels: vec![channel(self.channel, "general", 0)],
            counts: BTreeMap::new(),
            emotes: vec![], calls: vec![], posts: PostsAt { last: 40, seen: 30, news: 0 }, events: vec![],
        };
        self.take(FromServer::Snapshot { log: LogId::Space(self.space), at: Position { epoch, n }, state });
    }

    fn take(&mut self, frame: FromServer) {
        assert_eq!(self.engine.receive(frame, 0).unwrap(), Verdict::Go);
    }

    fn batch(&mut self, from: i64, to: i64, events: Vec<Event>) -> Verdict {
        self.engine.receive(FromServer::Batch { log: LogId::Space(self.space), epoch: 1, from, to, events, counts: BTreeMap::new() }, 0).unwrap()
    }

    /// Opens the channel and answers with these messages.
    fn open(&mut self, at: i64, joined: bool, messages: Vec<Message>) -> i64 {
        self.engine.open(self.space, self.channel).unwrap();
        self.answer_open(at, joined, messages)
    }

    fn answer_open(&mut self, at: i64, joined: bool, messages: Vec<Message>) -> i64 {
        let out = self.engine.outgoing();
        let Some(FromApp::Open { id, have, .. }) = out.iter().find(|frame| matches!(frame, FromApp::Open { .. })) else { panic!("{out:?}") };
        self.take(FromServer::Opened { id: *id, channel: self.channel, at, joined, messages, pins: Some(2) });
        *have
    }

    fn send(&mut self, text: &str) -> (Id, i64) {
        let message = Id::new();
        let seq = self.engine.act(Action::MessageSend { space: self.space, channel: self.channel, message, text: text.into(), reply: None, thread: None, poll: None, files: vec![], secret: None, nsfw: false }, 5).unwrap();
        (message, seq)
    }

    /// The texts shown, with `~` before what is on its way and `!` before what was refused.
    fn shown(&self) -> Vec<String> {
        let mark = |shown: &purrlor_core::Shown| if shown.failed.is_some() { "!" } else if shown.sending { "~" } else { "" };
        self.engine.store.messages(self.channel, None, 100).unwrap().iter().map(|shown| format!("{}{}", mark(shown), shown.message.text)).collect()
    }
}

/// The requests to do something among frames to send.
fn dos(out: Vec<FromApp>) -> Vec<(u64, String)> {
    out.into_iter().filter_map(|frame| match frame {
        FromApp::Do { id, action: Action::MessageSend { text, .. } | Action::MessageEdit { text, .. } } => Some((id, text)),
        FromApp::Do { id, action } => Some((id, format!("{action:?}").split(' ').next().unwrap().into())),
        _ => None,
    }).collect()
}

#[test]
fn a_gap_is_noticed_and_a_repeat_is_harmless() {
    let mut test = Test::new();
    test.open(10, true, vec![]);
    let (one, two) = (message(11, "one"), message(12, "two"));
    let new = |message: &Message, channel| event(message.n, Some(channel), Change::MessageNew(message.clone()));
    let channel = test.channel;
    assert_eq!(test.batch(11, 11, vec![new(&one, channel)]), Verdict::Go);
    assert_eq!(test.batch(13, 13, vec![]), Verdict::Again(Some(0)), "12 is missing");
    assert_eq!(test.shown(), ["one"], "and nothing changed");
    assert_eq!(test.batch(11, 11, vec![new(&one, channel)]), Verdict::Go);
    assert_eq!(test.batch(10, 12, vec![new(&one, channel), new(&two, channel)]), Verdict::Go);
    assert_eq!(test.shown(), ["one", "two"]);

    let hello = test.greet();
    assert_eq!(hello[&LogId::Space(test.space)], Position { epoch: 1, n: 12 });
    // The numbers aren't trusted until the server has said something about this Space.
    assert!(!test.engine.outgoing().iter().any(|frame| matches!(frame, FromApp::Open { .. })));
    test.batch(13, 12, vec![]);
    assert_eq!(test.answer_open(12, true, vec![]), 12, "it asks only for what came after");
    assert_eq!(test.shown(), ["one", "two"]);
}

#[test]
fn unsent_messages_wait_their_turn_and_survive() {
    let mut test = Test::new();
    test.open(10, true, vec![]);
    for text in ["one", "two", "three"] {
        test.send(text);
    }
    assert_eq!(test.shown(), ["~one", "~two", "~three"]);
    let first = dos(test.engine.outgoing());
    assert_eq!(first.iter().map(|(_, text)| text.as_str()).collect::<Vec<_>>(), ["one"], "one at a time");

    // The answer is lost with the connection: it goes again, with the same ID.
    test.greet();
    let again = dos(test.engine.outgoing());
    assert_eq!(again[0].1, "one");
    test.take(FromServer::Done { id: again[0].0, log: LogId::Space(test.space), n: 11 });
    assert_eq!(test.shown(), ["one", "~two", "~three"], "it stays in place without its event");
    let next = dos(test.engine.outgoing());
    assert_eq!(next[0].1, "two");

    // Too fast: it waits, and "three" doesn't overtake it.
    let slow = Failure { wait: Some(700), ..Code::SlowDown.into() };
    test.take(FromServer::Error { id: Some(next[0].0), failure: slow });
    assert_eq!((dos(test.engine.outgoing()), test.engine.next_flush()), (vec![], Some(700)));
    test.engine.flush(699).unwrap();
    assert!(test.engine.outgoing().is_empty());
    test.engine.flush(700).unwrap();
    let next = dos(test.engine.outgoing());
    assert_eq!((next[0].1.as_str(), test.engine.next_flush()), ("two", None));

    // Refused: it says so, and the rest goes on.
    test.take(FromServer::Error { id: Some(next[0].0), failure: Code::Forbidden.into() });
    assert_eq!(test.shown(), ["one", "!two", "~three"]);
    assert_eq!(dos(test.engine.outgoing())[0].1, "three");
    let refused = test.engine.store.outbox().unwrap()[0].seq;
    assert_eq!(test.engine.refused_word(refused), None);
    test.engine.retry(refused, 0).unwrap();
    assert_eq!(test.shown(), ["one", "~two", "~three"]);
    // Refused for a word: the app can say which.
    let mut blocked = Failure::from(Code::BlockedWord);
    blocked.word = Some("fleas".into());
    let id = dos(test.engine.outgoing()).first().map(|sent| sent.0);
    let id = id.unwrap_or(next[0].0);
    test.take(FromServer::Error { id: Some(id), failure: blocked });
    assert_eq!(test.engine.refused_word(refused), Some("fleas"));
}

/// A new connection would only ask for more, and all of a person's devices share what they may ask.
#[test]
fn a_question_that_came_too_soon_is_asked_again_on_the_same_connection() {
    let mut test = Test::new();
    test.engine.outgoing();
    test.engine.open(test.space, test.channel).unwrap();
    let asked = |frames: Vec<FromApp>| frames.into_iter().filter_map(|frame| if let FromApp::Open { id, .. } = frame { Some(id) } else { None }).collect::<Vec<_>>();
    let first = asked(test.engine.outgoing());
    let slow = Failure { wait: Some(300), ..Code::SlowDown.into() };
    assert_eq!(test.engine.receive(FromServer::Error { id: Some(first[0]), failure: slow }, 0).unwrap(), Verdict::Go);
    assert_eq!((asked(test.engine.outgoing()), test.engine.next_flush()), (vec![], Some(300)));
    test.engine.flush(300).unwrap();
    assert_eq!(asked(test.engine.outgoing()).len(), 1);
}

/// What a Space on another server does can come back before "done" does.
#[test]
fn a_message_that_is_here_before_done_shows_once() {
    let mut test = Test::new();
    test.open(10, true, vec![]);
    let (id, _) = test.send("one");
    let channel = test.channel;
    let arrived = Message { id, ..message(11, "one") };
    assert_eq!(test.batch(11, 11, vec![event(11, Some(channel), Change::MessageNew(arrived))]), Verdict::Go);
    assert_eq!(test.shown(), ["one"]);
}

#[test]
fn edits_and_deletions_show_at_once() {
    let mut test = Test::new();
    let (one, two) = (message(9, "one"), message(10, "two"));
    test.open(10, true, vec![one.clone(), two.clone()]);
    let (space, channel) = (test.space, test.channel);
    test.engine.act(Action::MessageEdit { space, channel, message: one.id, text: "one!".into(), secret: None }, 0).unwrap();
    test.engine.act(Action::MessageDelete { space, channel, message: two.id }, 0).unwrap();
    assert_eq!(test.shown(), ["~one!", "~"]);
    let id = dos(test.engine.outgoing())[0].0;
    test.take(FromServer::Error { id: Some(id), failure: Code::Forbidden.into() });
    let id = dos(test.engine.outgoing())[0].0;
    test.take(FromServer::Error { id: Some(id), failure: Code::Forbidden.into() });
    assert_eq!(test.shown(), ["!one!", "!two"], "what wasn't deleted is still there");
}

#[test]
fn a_late_answer_does_not_undo_a_deletion() {
    let mut test = Test::new();
    test.open(10, true, vec![]);
    let (id, _) = test.send("oops");
    let request = dos(test.engine.outgoing())[0].0;
    let gone = Message { id, deleted: true, changed: 12, by: ME.into(), ..message(11, "") };
    test.batch(11, 12, vec![event(11, Some(test.channel), Change::MessageNew(gone))]);
    test.take(FromServer::Done { id: request, log: LogId::Space(test.space), n: 11 });
    assert_eq!(test.shown(), [""]);
}

#[test]
fn a_long_absence_keeps_no_holes() {
    let mut test = Test::new();
    let old: Vec<_> = (1..=10).map(|n| message(n, &format!("old {n}"))).collect();
    test.open(10, true, old);
    test.greet();
    test.snapshot(1, 5000);
    let new: Vec<_> = (4951..=5000).map(|n| message(n, "new")).collect();
    assert_eq!(test.answer_open(5000, false, new), 10);
    assert_eq!(test.shown().len(), 50, "the old ones would have a hole after them");

    // Scrolling back fetches the page before.
    let (space, channel) = (test.space, test.channel);
    assert!(test.engine.older(space, channel).unwrap());
    assert!(!test.engine.older(space, channel).unwrap(), "once is enough");
    let Some(FromApp::History { id, before: 4951, .. }) = test.engine.outgoing().pop() else { panic!() };
    // Meanwhile one from that page is edited: we don't hold it, so it isn't shown on its own.
    let edited = Message { changed: 5001, edited: true, ..message(4950, "edited") };
    test.batch(5001, 5001, vec![event(5001, Some(channel), Change::MessageEdited(edited.clone()))]);
    assert_eq!(test.shown().len(), 50);
    test.take(FromServer::History { id, channel, start: true, end: false, messages: vec![message(4949, "first"), edited] });
    assert_eq!(test.shown()[..2], ["first", "edited"]);
    assert!(!test.engine.older(space, channel).unwrap(), "that was the start");
}

#[test]
fn a_restored_server_starts_that_log_again_and_no_other() {
    let mut test = Test::new();
    test.open(10, true, vec![message(10, "from before")]);
    test.engine.act(Action::SpaceCreate { space: Id::new(), name: "Unsent".into() }, 0).unwrap();
    test.send("unsent");
    test.greet();
    test.snapshot(2, 8);
    assert_eq!(test.shown(), ["~unsent"]);
    assert_eq!(test.answer_open(8, true, vec![message(8, "as restored")]), 0);
    assert_eq!(test.shown(), ["as restored", "~unsent"]);
    assert_eq!(test.engine.store.position(LogId::Account(test.account)).unwrap(), Some(Position { epoch: 1, n: 1 }));
}

#[test]
fn nothing_overtakes_making_its_space() {
    let mut test = Test::new();
    let (space, channel) = (Id::new(), Id::new());
    test.engine.act(Action::SpaceCreate { space, name: "New".into() }, 0).unwrap();
    test.engine.act(Action::ChannelCreate { space, channel, name: "general".into(), kind: Kind::Text, parent: None, rules: vec![] }, 0).unwrap();
    test.engine.act(Action::MessageSend { space, channel, message: Id::new(), text: "first!".into(), reply: None, thread: None, poll: None, files: vec![], secret: None, nsfw: false }, 0).unwrap();
    test.send("elsewhere");
    let mut seen = Vec::new();
    for _ in 0..4 {
        for (id, what) in dos(test.engine.outgoing()) {
            // Once it is there, the app knows that it isn't a DM, whose messages have to be encrypted.
            if what == "SpaceCreate" {
                let elsewhere = std::mem::replace(&mut test.space, space);
                test.snapshot(1, 1);
                test.space = elsewhere;
            }
            seen.push(what);
            test.take(FromServer::Done { id, log: LogId::Space(space), n: 1 });
        }
    }
    assert_eq!(seen, ["SpaceCreate", "elsewhere", "ChannelCreate", "first!"]);
}

#[test]
fn leaving_a_space_leaves_nothing_of_it() {
    let mut test = Test::new();
    test.open(10, true, vec![message(10, "private")]);
    test.send("unsent");
    assert!(test.engine.store.place(test.space).unwrap().is_some() && test.engine.store.spaces().unwrap().len() == 1);
    test.take(FromServer::Gone { log: LogId::Space(test.space) });
    let store = &test.engine.store;
    assert!(store.place(test.space).unwrap().is_none());
    assert!(store.spaces().unwrap().is_empty() && store.outbox().unwrap().is_empty() && store.messages(test.channel, None, 9).unwrap().is_empty());
    // Asked back in: the channel is still on the screen, so it opens by itself.
    test.engine.outgoing();
    test.snapshot(1, 20);
    assert_eq!(test.answer_open(20, true, vec![]), 0);
}

#[test]
fn signing_out_leaves_no_space_behind() {
    let mut test = Test::new();
    let store = &mut test.engine.store;
    assert!(store.place(test.space).unwrap().is_some() && store.spaces().unwrap().len() == 1);
    store.erase().unwrap();
    assert!(store.place(test.space).unwrap().is_none() && store.spaces().unwrap().is_empty() && store.account().unwrap().is_none());
}

#[test]
fn someone_else_signing_in_finds_nothing() {
    let mut test = Test::new();
    test.open(10, true, vec![message(10, "private")]);
    let account = Account { id: Id::new(), name: "@luna:purr.example".into() };
    assert!(test.engine.store.place(test.space).unwrap().is_some());
    let previews = Previews { show: LinksAs::Links, dms: true };
    test.take(FromServer::Snapshot { log: LogId::Account(account.id), at: Position { epoch: 1, n: 1 }, state: Snapshot::Account { account, spaces: vec![], levels: vec![], security: vec![], blocked: vec![], nsfw: vec![], saved: vec![], reminders: vec![], order: vec![], previews, away: BTreeMap::new() } });
    assert_eq!(test.engine.store.previews().unwrap(), previews, "but what they chose themselves");
    assert!(test.engine.store.spaces().unwrap().is_empty() && test.shown().is_empty());
    assert!(test.engine.store.place(test.space).unwrap().is_none());
    assert_eq!(test.engine.store.logs().unwrap().len(), 1);
}

#[test]
fn the_server_decides_when_to_come_back() {
    let mut test = Test::new();
    let told = |failure| FromServer::Error { id: None, failure };
    for (frame, verdict) in [
        (FromServer::Going { wait: 9 }, Verdict::Again(Some(9))),
        (told(Code::SignedOut.into()), Verdict::Stop(Code::SignedOut)),
        (told(Code::TooOld.into()), Verdict::Stop(Code::TooOld)),
        (told(Code::ServerError.into()), Verdict::Again(None)),
        (FromServer::Unknown, Verdict::Go),
    ] {
        assert_eq!(test.engine.receive(frame, 0).unwrap(), verdict);
    }
}

#[test]
fn unknown_events_are_kept_and_count() {
    let mut test = Test::new();
    let odd = Event { n: 11, at: 0, by: ME.into(), channel: None, kind: "cat.sat".into(), data: Change::SpaceGone { space: test.space }.parts().1 };
    assert_eq!(test.batch(11, 11, vec![odd]), Verdict::Go);
    assert_eq!(test.engine.store.position(LogId::Space(test.space)).unwrap().unwrap().n, 11);
}

#[test]
fn a_damaged_store_starts_again_by_itself() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("mochi.db");
    let mut store = Store::open(&path).unwrap();
    let action = Action::SpaceCreate { space: Id::new(), name: "Cats".into() };
    store.queue(&action, 0).unwrap();
    drop(store);
    assert_eq!(Store::open(&path).unwrap().outbox().unwrap()[0].action, action, "it is still there after a restart");

    std::fs::write(&path, b"this is not a database, and it is longer than a header would be, so it can't be taken for a new one").unwrap();
    let store = Store::open(&path).unwrap();
    assert!(store.logs().unwrap().is_empty() && store.outbox().unwrap().is_empty());
    assert!(folder.path().join("mochi.db.damaged").exists(), "the old one is kept");
}

#[test]
fn closing_and_opening_quickly_leaves_no_hole() {
    let mut test = Test::new();
    let (space, channel) = (test.space, test.channel);
    test.engine.open(space, channel).unwrap();
    test.engine.close(channel);
    test.engine.open(space, channel).unwrap();
    let opens: Vec<u64> = test.engine.outgoing().iter().filter_map(|frame| if let FromApp::Open { id, .. } = frame { Some(*id) } else { None }).collect();
    // The answer to the first. The server has stopped sending the channel since, so 11 comes without its message.
    test.take(FromServer::Opened { id: opens[0], channel, at: 10, joined: true, messages: vec![], pins: None });
    test.batch(11, 11, vec![]);
    // Cut before the answer to the second. Next time, 11 has to be asked for.
    test.greet();
    test.batch(12, 11, vec![]);
    assert_eq!(test.answer_open(11, true, vec![message(11, "in between")]), 10);
    assert_eq!(test.shown(), ["in between"]);
}

#[test]
fn pins_are_counted() {
    let mut test = Test::new();
    let pinned = message(10, "on the wall");
    let id = pinned.id;
    test.open(10, true, vec![pinned]);
    let count = |test: &Test| test.engine.pins.get(&test.channel).copied();
    assert_eq!(count(&test), Some(2));
    let channel = test.channel;
    test.batch(11, 11, vec![event(11, Some(channel), Change::MessagePinned { id, pinned: true })]);
    // Said again, it is the same one.
    test.batch(11, 11, vec![event(11, Some(channel), Change::MessagePinned { id, pinned: true })]);
    assert_eq!(count(&test), Some(3));
    test.batch(12, 12, vec![event(12, Some(channel), Change::MessageDeleted { id, thread: None })]);
    assert_eq!(count(&test), Some(2), "a pinned one that is deleted isn't any more");
}

#[test]
fn roles_and_channels_follow_their_events() {
    let mut test = Test::new();
    let (space, account) = (test.space, test.account);
    let (helper, boss, group, inside, last) = (Id::new(), Id::new(), Id::new(), Id::new(), Id::new());
    let place = |test: &Test| test.engine.store.place(space).unwrap().unwrap();
    assert!(!place(&test).can(Permission::MessagePin, None, 0));

    let me = |roles: Vec<Id>| Change::MemberChanged(Member { account, name: ME.into(), roles, timeout: 0, muted: false, nick: String::new() });
    let other = Change::MemberChanged(Member { account: Id::new(), name: "@luna:purr.example".into(), roles: vec![boss], timeout: 0, muted: false, nick: String::new() });
    let events = [Change::RoleChanged(role(helper, 1, &[Permission::MessagePin])), Change::RoleChanged(role(boss, 1, &[Permission::Admin])), Change::RoleOrdered { roles: vec![boss, helper] }, me(vec![helper]), other];
    test.batch(11, 15, events.into_iter().zip(11..).map(|(change, n)| event(n, None, change)).collect());
    let now = place(&test);
    assert_eq!(now.roles.iter().map(|role| role.id).collect::<Vec<_>>(), [space, boss, helper]);
    assert!(now.can(Permission::MessagePin, None, 0) && !now.can(Permission::MessageDelete, None, 0));
    assert_eq!(now.standing().rank(), 2);
    test.batch(16, 16, vec![event(16, None, Change::RoleDeleted { role: helper })]);
    assert!(place(&test).me.roles.is_empty() && !place(&test).can(Permission::MessagePin, None, 0));
    // A message changes nothing of that, so what is drawn by it stays.
    let before = test.engine.store.places_changed();
    test.send("hello");
    assert_eq!(test.engine.store.places_changed(), before);

    // A category is followed by what is in it, wherever that came in.
    let under = |parent, channel| Channel { parent: Some(parent), ..channel };
    let new = [channel(last, "last", 30), under(group, channel(inside, "inside", 900)), Channel { kind: Kind::Category, ..channel(group, "group", 20) }, under(Id::new(), channel(Id::new(), "alone", 25))];
    test.batch(17, 20, new.into_iter().zip(17..).map(|(channel, n)| event(n, None, Change::ChannelChanged(channel))).collect());
    let names: Vec<String> = test.engine.store.channels(space).unwrap().into_iter().map(|badge| badge.channel.name).collect();
    assert_eq!(names, ["general", "group", "inside", "alone", "last"]);
}

#[test]
fn a_channel_that_was_hidden_opens_again_by_itself() {
    let mut test = Test::new();
    test.open(10, true, vec![message(10, "before")]);
    test.send("unsent");
    test.batch(11, 11, vec![event(11, None, Change::ChannelDeleted { channel: test.channel })]);
    assert!(test.shown().is_empty() && test.engine.store.outbox().unwrap().is_empty(), "nothing of it is kept");
    test.engine.outgoing();
    let back = channel(test.channel, "general", 0);
    test.batch(12, 12, vec![event(12, None, Change::ChannelChanged(back.clone()))]);
    assert_eq!(test.answer_open(12, true, vec![message(10, "before"), message(11, "meanwhile")]), 0);
    assert_eq!(test.shown(), ["before", "meanwhile"]);
    test.batch(13, 13, vec![event(13, None, Change::ChannelChanged(back))]);
    assert!(test.engine.outgoing().is_empty(), "it is open already");
}

#[test]
fn lookups_are_answered_or_refused() {
    let mut test = Test::new();
    let query = Query::Invites { space: test.space };
    let (one, two) = (test.engine.get(query.clone()).unwrap(), test.engine.get(query.clone()).unwrap());
    let answer = Answer::Invites { invites: vec![] };
    test.take(FromServer::Got { id: two, answer: answer.clone() });
    test.take(FromServer::Error { id: Some(one), failure: Code::Forbidden.into() });
    assert_eq!(test.engine.answers(), [(two, Ok(answer)), (one, Err(Code::Forbidden))]);
    test.engine.lost();
    assert_eq!(test.engine.get(query), None);
}

fn person(name: &str) -> Member {
    Member { account: Id::new(), name: format!("@{name}:purr.example"), roles: vec![], timeout: 0, muted: false, nick: String::new() }
}

/// The number of the last request for members, and after whom.
fn asked_members(out: Vec<FromApp>) -> Option<(u64, Option<Id>)> {
    out.into_iter().rev().find_map(|frame| match frame {
        FromApp::Get { id, query: Query::Members { after, .. } } => Some((id, after)),
        _ => None,
    })
}

#[test]
fn members_come_in_pages_and_stay_right() {
    let mut test = Test::new();
    let (space, luna, tofu, miso) = (test.space, person("luna"), person("tofu"), person("miso"));
    let names = |test: &mut Test| test.engine.members(space).into_iter().map(|member| member.name[1..5].to_owned()).collect::<Vec<_>>();
    assert!(names(&mut test).is_empty());
    let (id, after) = asked_members(test.engine.outgoing()).unwrap();
    assert_eq!(after, None);
    // Someone leaves and someone comes while the list is on its way.
    test.take(FromServer::Got { id, answer: Answer::Members { members: vec![luna.clone(), tofu.clone()], more: true, called: vec![] } });
    test.batch(11, 11, vec![event(11, None, Change::MemberLeft { account: luna.account })]);
    let (id, after) = asked_members(test.engine.outgoing()).unwrap();
    assert_eq!(after, Some(tofu.account));
    assert!(!test.engine.members_whole(space), "there are more");
    test.batch(12, 12, vec![event(12, None, Change::MemberJoined(miso.clone()))]);
    test.take(FromServer::Got { id, answer: Answer::Members { members: vec![miso], more: false, called: vec![] } });
    assert_eq!(names(&mut test), ["tofu", "miso"]);
    assert!(test.engine.members_whole(space));
    assert_eq!(asked_members(test.engine.outgoing()), None);

    // Reconnecting: with nothing missed the list still counts, and after a snapshot it is fetched again.
    test.greet();
    test.batch(13, 12, vec![]);
    assert_eq!(asked_members(test.engine.outgoing()), None);
    test.greet();
    test.snapshot(1, 20);
    let (id, _) = asked_members(test.engine.outgoing()).unwrap();
    assert_eq!(names(&mut test), ["tofu", "miso"], "the old one shows until then");
    // That one is lost with its connection, so the next asks once more, even if it missed nothing.
    test.greet();
    test.batch(21, 20, vec![]);
    let (next, _) = asked_members(test.engine.outgoing()).unwrap();
    assert_ne!(id, next);
    test.take(FromServer::Got { id: next, answer: Answer::Members { members: vec![luna], more: false, called: vec![] } });
    assert_eq!(names(&mut test), ["luna"]);
}

#[test]
fn a_copy_goes_on_where_the_store_was() {
    let mut test = Test::new();
    test.open(10, true, (1..=10).map(|n| message(n, &format!("m{n}"))).collect());
    test.send("not sent yet");
    test.engine.store.set_note("last", "here").unwrap();
    let copy = test.engine.store.copy().unwrap();
    let mut again = Store::restore(&copy).unwrap();
    assert_eq!(again.messages(test.channel, None, 50).unwrap(), test.engine.store.messages(test.channel, None, 50).unwrap());
    assert_eq!(again.place(test.space).unwrap(), test.engine.store.place(test.space).unwrap());
    assert_eq!(again.note("last").unwrap().as_deref(), Some("here"));

    // It can be written to, and smaller.
    again.trim(3, 1000).unwrap();
    let texts: Vec<String> = again.messages(test.channel, None, 50).unwrap().into_iter().map(|shown| shown.message.text).collect();
    assert_eq!(texts, ["m8", "m9", "m10", "not sent yet"]);
    let held = again.held(test.channel).unwrap().unwrap();
    assert_eq!((held.low, held.have, held.start), (8, 10, false));

    // What links show can be large, above all in DMs. Then there are fewer.
    let heavy = |n, size| Message { embeds: vec![Embed { title: "x".repeat(size), ..Embed::default() }], ..message(n, "") };
    test.batch(11, 12, [11, 12].map(|n| event(n, Some(test.channel), Change::MessageNew(heavy(n, 600)))).into());
    test.engine.store.trim(5, 1000).unwrap();
    let held = test.engine.store.held(test.channel).unwrap().unwrap();
    assert_eq!((held.low, held.have, held.start), (12, 12, false));

    // Another tab's copy leaves the sending to the first, until it takes over.
    let mut other = Store::restore(&copy).unwrap();
    other.drop_outbox().unwrap();
    other.queue(&Action::Read { space: test.space, channel: test.channel, n: 10 }, 0).unwrap();
    for _ in 0..2 {
        other.adopt(&Store::restore(&copy).unwrap()).unwrap();
    }
    assert_eq!(other.outbox().unwrap().len(), 2);

    // Damage or nothing at all is a new start and not an error.
    let mut damaged = copy.clone();
    damaged[4096..].fill(7);
    for bad in [&damaged[..], &copy[..5000], b"nonsense", b""] {
        assert_eq!(Store::restore(bad).unwrap().spaces().unwrap(), []);
    }
}

/// A link to a channel may be opened before its Space is there. The app must be able to tell that from one the
/// person isn't in.
#[test]
fn a_space_on_its_way_is_known() {
    let mut test = Test::new();
    let (space, other) = (test.space, Id::new());
    let known = |test: &Test| (test.engine.store.coming(space).unwrap(), test.engine.store.coming(other).unwrap());
    assert_eq!(known(&test), (false, false));
    let account = |n, spaces| FromServer::Snapshot {
        log: LogId::Account(test.account),
        at: Position { epoch: 1, n },
        state: Snapshot::Account { account: Account { id: test.account, name: ME.into() }, spaces, levels: vec![], security: vec![], blocked: vec![], nsfw: vec![], saved: vec![], reminders: vec![], order: vec![], previews: Previews::default(), away: BTreeMap::new() },
    };
    let (two, one) = (account(2, vec![space, other]), account(3, vec![space]));
    test.take(two);
    assert_eq!(known(&test), (false, true));
    test.take(one);
    assert_eq!(known(&test), (false, false));
    let both = FromServer::Snapshot { log: LogId::Account(test.account), at: Position { epoch: 1, n: 4 }, state: Snapshot::Account { account: Account { id: test.account, name: ME.into() }, spaces: vec![other], levels: vec![], security: vec![], blocked: vec![], nsfw: vec![], saved: vec![], reminders: vec![], order: vec![], previews: Previews::default(), away: BTreeMap::new() } };
    test.take(both);
    assert_eq!(known(&test), (false, true));
    test.take(FromServer::Gone { log: LogId::Space(other) });
    assert_eq!(known(&test), (false, false));

    // The same from the log. Until a connection has said how things are, nobody can tell what is missing.
    let log = LogId::Account(test.account);
    let word = |n, change| FromServer::Batch { log, epoch: 1, from: n, to: n, events: vec![event(n, None, change)], counts: BTreeMap::new() };
    test.greet();
    assert!(!test.engine.heard(None) && !test.engine.heard(Some(other)));
    test.take(word(5, Change::SpaceJoined { space: other }));
    assert!(test.engine.heard(None) && !test.engine.heard(Some(other)));
    assert_eq!(known(&test), (false, true));
    test.take(word(6, Change::SpaceGone { space: other }));
    assert_eq!(known(&test), (false, false));
}

#[test]
fn a_window_moves_through_a_channel() {
    let mut test = Test::new();
    test.open(10, true, (1..=10).map(|n| message(n, &format!("m{n}"))).collect());
    test.send("new");
    let store = &test.engine.store;
    let texts = |low, before| store.window(test.channel, low, before).unwrap().into_iter().map(|shown| shown.message.text).collect::<Vec<_>>();
    assert_eq!(texts(9, None), ["m9", "m10", "new"]);
    assert_eq!(texts(3, Some(5)), ["m3", "m4"]);
    let step = |from, count, older| store.step(test.channel, from, count, older).unwrap();
    assert_eq!((step(i64::MAX, 4, true), step(7, 4, true), step(3, 4, true), step(1, 4, true)), (Some(7), Some(3), Some(1), None));
    assert_eq!((step(3, 4, false), step(8, 4, false), step(10, 4, false)), (Some(7), Some(10), None));
}

fn a_file() -> File {
    File { media: format!("purr.example/{}", "a".repeat(64)), name: "cat.png".into(), kind: "image/png".into(), size: 9, width: 4, height: 3, blur: String::new(), key: None, voice: None, spoiler: false, people: vec![] }
}

fn an_embed(url: &str) -> Embed {
    Embed { url: url.into(), title: "A page".into(), ..Default::default() }
}

#[test]
fn files_embeds_and_emotes_follow_their_events() {
    let mut test = Test::new();
    test.open(10, true, vec![]);
    let (space, channel) = (test.space, test.channel);
    let with = Message { files: vec![a_file()], ..message(11, "http://a.example/ http://b.example/") };
    let embeds = vec![an_embed("http://a.example/"), an_embed("http://b.example/")];
    let emote = Emote { id: Id::new(), name: "blep".into(), media: a_file().media, used: Default::default() };
    test.batch(11, 13, vec![
        event(11, Some(channel), Change::MessageNew(with.clone())),
        event(12, Some(channel), Change::MessageEmbeds { id: with.id, embeds: embeds.clone() }),
        event(13, None, Change::EmoteChanged(emote.clone())),
    ]);
    let held = |test: &Test| test.engine.store.message(with.id).unwrap().unwrap();
    assert_eq!((held(&test).files, held(&test).embeds), (with.files.clone(), embeds));
    assert_eq!(test.engine.store.emotes(space).unwrap(), std::slice::from_ref(&emote));
    // Taking one away shows at once.
    test.engine.act(Action::MessageUnembed { space, channel, message: with.id, url: "http://a.example/".into() }, 0).unwrap();
    assert_eq!(test.engine.store.messages(channel, None, 9).unwrap()[0].message.embeds, [an_embed("http://b.example/")]);

    test.batch(14, 15, vec![event(14, Some(channel), Change::MessageDeleted { id: with.id, thread: None }), event(15, None, Change::EmoteDeleted { emote: emote.id })]);
    assert!(held(&test).files.is_empty() && held(&test).embeds.is_empty() && test.engine.store.emotes(space).unwrap().is_empty());
}

/// The history frame the engine asked for, answered.
fn page(test: &mut Test, start: bool, end: bool, messages: Vec<Message>) -> (i64, Option<i64>, Option<i64>) {
    let out = test.engine.outgoing();
    let Some(&FromApp::History { id, before, after, around, .. }) = out.iter().find(|frame| matches!(frame, FromApp::History { .. })) else { panic!("{out:?}") };
    test.take(FromServer::History { id, channel: test.channel, start, end, messages });
    (before, after, around)
}

#[test]
fn a_channel_opens_in_the_middle_and_joins_up_again() {
    let mut test = Test::new();
    let some = |from: i64, to: i64| (from..=to).map(|n| message(n, &format!("m{n}"))).collect::<Vec<_>>();
    test.snapshot(1, 1000);
    let newest = some(951, 1000);
    test.open(1000, false, newest.clone());
    let (space, channel) = (test.space, test.channel);
    assert!(test.engine.jump(space, channel, 500));
    assert!(test.engine.past(channel).unwrap().messages.is_empty());
    let middle = some(475, 525);
    let found = middle[25].clone();
    assert_eq!(page(&mut test, false, false, middle), (0, None, Some(500)));
    let window = |test: &Test| test.engine.past(channel).map(|past| (past.messages.first().unwrap().n, past.messages.last().unwrap().n));
    assert_eq!(window(&test), Some((475, 525)));
    assert_eq!(test.shown().first().unwrap(), "m951", "what is stored is as it was");

    // What happens to one of them shows.
    assert_eq!(test.batch(1001, 1001, vec![event(1001, Some(channel), Change::MessageEdited(Message { text: "new".into(), changed: 1001, ..found.clone() }))]), Verdict::Go);
    assert_eq!(test.engine.past(channel).unwrap().messages[25].text, "new");

    // Scrolling both ways. The far side is dropped, so it stays small.
    assert!(test.engine.past_more(true));
    assert!(!test.engine.past_more(true), "once is enough");
    assert_eq!(page(&mut test, false, false, some(425, 474)), (475, None, None));
    assert_eq!(window(&test), Some((425, 525)));
    for from in [526, 576] {
        assert!(test.engine.past_more(false));
        page(&mut test, false, false, some(from, from + 49));
    }
    assert_eq!(window(&test), Some((476, 625)));

    // Reaching what is stored, the two are one.
    for from in [626, 676, 726, 776, 826, 876] {
        assert!(test.engine.past_more(false));
        page(&mut test, false, false, some(from, from + 49));
    }
    assert!(test.engine.past_more(false));
    page(&mut test, false, false, [some(926, 950), newest[..10].to_vec()].concat());
    assert!(test.engine.past(channel).is_none());
    let held = test.engine.store.held(channel).unwrap().unwrap();
    assert_eq!((held.low, held.start), (811, false), "one unbroken stretch from there to the newest");
    assert_eq!(test.engine.store.window(channel, held.low, None).unwrap().len(), 190);
}

#[test]
fn a_saved_copy_from_before_files_is_brought_up_to_date() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("store.db");
    drop(Store::open(&path).unwrap());
    // As version 1 left it.
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("drop table names; drop index messages_thread; drop table blocked; drop table nsfw_mine; drop table saved; drop table calendar; drop table reminders; drop table space_order; drop table versions; alter table posts_at drop column news; alter table messages drop column hook; alter table messages drop column thread; alter table messages drop column marks; alter table messages drop column secret; drop table kept; drop table pins; drop table posts_at; alter table messages drop column files; alter table messages drop column embeds; drop table emotes; alter table messages drop column mentions; alter table channels drop column mentions; alter table account drop column session; drop table levels; drop table security; drop table calls; pragma user_version = 1; insert into notes values ('at', 'here')").unwrap();
    drop(db);
    let store = Store::open(&path).unwrap();
    assert_eq!(store.note("at").unwrap().as_deref(), Some("here"));
    assert!(store.emotes(Id::new()).unwrap().is_empty() && store.messages(Id::new(), None, 9).unwrap().is_empty());
}

/// Version 3 knew of no calls.
#[test]
fn a_saved_copy_from_before_calls_is_brought_up_to_date() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("store.db");
    drop(Store::open(&path).unwrap());
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("drop table names; drop index messages_thread; drop table blocked; drop table nsfw_mine; drop table saved; drop table calendar; drop table reminders; drop table space_order; drop table versions; alter table posts_at drop column news; alter table messages drop column hook; alter table messages drop column thread; alter table messages drop column marks; alter table messages drop column secret; drop table kept; drop table pins; drop table posts_at; drop table calls; pragma user_version = 3; insert into notes values ('at', 'here')").unwrap();
    drop(db);
    let mut store = Store::open(&path).unwrap();
    assert_eq!(store.note("at").unwrap().as_deref(), Some("here"));
    let (space, person) = (Id::new(), InCall { channel: Id::new(), account: Id::new(), name: "@luna:purr.example".into(), muted: false, deaf: false, screen: false });
    store.write(|change| change.set_in_call(space, &person)).unwrap();
    assert_eq!(store.calls(space).unwrap(), [person]);
}

#[test]
fn who_is_in_a_call_follows_its_events() {
    let mut test = Test::new();
    let (lounge, attic) = (Id::new(), Id::new());
    let made = |id, name| Change::ChannelChanged(Channel { kind: Kind::Voice, ..channel(id, name, 1) });
    let luna = |channel| InCall { channel, account: Id(uuid::Uuid::from_bytes([7; 16])), name: "@luna:purr.example".into(), muted: false, deaf: false, screen: false };
    test.batch(10, 13, vec![event(11, Some(lounge), made(lounge, "Lounge")), event(12, Some(attic), made(attic, "Attic")), event(13, None, Change::VoiceJoined(luna(lounge)))]);
    assert_eq!(test.engine.store.calls(test.space).unwrap(), [luna(lounge)]);
    // From one to the other, and out.
    let out = Change::VoiceLeft { channel: lounge, account: luna(lounge).account };
    test.batch(13, 15, vec![event(14, None, out.clone()), event(15, None, Change::VoiceJoined(luna(attic)))]);
    assert_eq!(test.engine.store.calls(test.space).unwrap(), [luna(attic)]);
    // Word that they left where they aren't any more changes nothing.
    test.batch(15, 16, vec![event(16, None, out)]);
    assert_eq!(test.engine.store.calls(test.space).unwrap(), [luna(attic)]);
    // That they muted themself is the same person, said again.
    let muted = InCall { muted: true, ..luna(attic) };
    test.batch(16, 17, vec![event(17, None, Change::VoiceJoined(muted.clone()))]);
    assert_eq!(test.engine.store.calls(test.space).unwrap(), [muted]);
    // A whole Space from the server says who is there now.
    test.snapshot(2, 20);
    assert!(test.engine.store.calls(test.space).unwrap().is_empty());
}

#[test]
fn a_move_is_told_once_and_calls_are_there_if_the_server_says_so() {
    let mut test = Test::new();
    assert!(!test.engine.voice());
    test.engine.hello(None).unwrap();
    test.take(FromServer::Welcome { protocol: 1, session: Id::new(), features: vec!["voice".into()], time: 0, limits: Limits { message: MAX_TEXT, upload: 1, video: 1 } });
    assert!(test.engine.voice());
    let to = (test.space, Id::new());
    test.take(FromServer::Move { space: to.0, channel: to.1 });
    assert_eq!((test.engine.moved(), test.engine.moved()), (Some(to), None));
}

/// Version 2 knew of no mentions, levels or security notes. A copy of it is brought up to date, keeping what it
/// had, and then takes them in.
#[test]
fn a_saved_copy_from_before_notifications_is_brought_up_to_date() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("store.db");
    drop(Store::open(&path).unwrap());
    // As version 2 left it.
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("drop table names; drop index messages_thread; drop table blocked; drop table nsfw_mine; drop table saved; drop table calendar; drop table reminders; drop table space_order; drop table versions; alter table posts_at drop column news; alter table messages drop column hook; alter table messages drop column thread; alter table messages drop column marks; alter table messages drop column secret; drop table kept; drop table pins; drop table posts_at; alter table messages drop column mentions; alter table channels drop column mentions; alter table account drop column session; drop table levels; drop table security; drop table calls; pragma user_version = 2; insert into notes values ('at', 'here')").unwrap();
    db.execute("insert into messages (id, channel, n, changed, at, author, text, edited, deleted) values (?1, ?2, 1, 1, 1, '@luna:x', 'old', 0, 0)", [vec![1u8; 16], vec![2u8; 16]]).unwrap();
    drop(db);
    let mut store = Store::open(&path).unwrap();
    assert_eq!(store.note("at").unwrap().as_deref(), Some("here"));
    let old = store.messages(Id(uuid::Uuid::from_bytes([2; 16])), None, 9).unwrap();
    assert_eq!((old[0].message.text.as_str(), old[0].message.mentions.clone()), ("old", Mentions::default()));
    assert!(store.security().unwrap().is_empty() && store.unread().unwrap().is_empty() && store.level(Id::new()).unwrap().is_none());
    let space = Id::new();
    store.write(|change| change.set_level(space, None, Some(Level::All))).unwrap();
    assert_eq!(store.level(space).unwrap(), Some(Level::All));
}

#[test]
fn levels_and_mentions_are_kept() {
    let mut test = Test::new();
    let (space, channel) = (test.space, test.channel);
    let badge = |test: &Test| test.engine.store.channels(test.space).unwrap().remove(0);
    let batch = |test: &mut Test, from, events, counts: Counts| {
        let counts = BTreeMap::from([(test.channel, counts)]);
        test.take(FromServer::Batch { log: LogId::Space(test.space), epoch: 1, from, to: from, events, counts });
    };
    test.open(10, true, vec![]);
    let said = Message { mentions: Mentions { people: vec![ME.into()], roles: vec![], everyone: false }, ..message(11, "@mochi") };
    batch(&mut test, 11, vec![event(11, Some(channel), Change::MessageNew(said.clone()))], Counts { unread: 1, read: 0, last: 11, mentions: 1 });
    assert_eq!(test.engine.store.messages(channel, None, 9).unwrap()[0].message.mentions, said.mentions);
    assert_eq!(badge(&test).counts.mentions, 1);
    assert_eq!(test.engine.store.unread().unwrap().get(&space), Some(&(1, 1)));

    // A level shows at once, before the server has it. A channel goes by its Space until it has its own.
    assert_eq!((badge(&test).level, badge(&test).chosen), (Level::All, None));
    test.engine.act(Action::NotifyLevel { space, channel: None, level: Some(Level::Nothing) }, 1).unwrap();
    assert_eq!((badge(&test).level, badge(&test).chosen), (Level::Nothing, None));
    assert!(test.engine.store.unread().unwrap().is_empty(), "nothing is heard of");
    test.engine.act(Action::NotifyLevel { space, channel: Some(channel), level: Some(Level::All) }, 1).unwrap();
    assert_eq!((badge(&test).level, badge(&test).chosen), (Level::All, Some(Level::All)));
    // Reading the channel doesn't take the place of a level still waiting.
    test.engine.act(Action::Read { space, channel, n: 11 }, 2).unwrap();
    assert_eq!(test.engine.store.outbox().unwrap().len(), 3);
    assert_eq!(badge(&test).counts.mentions, 0);

    // Another device's choice arrives in the account's log.
    let log = LogId::Account(test.account);
    let events = vec![event(2, None, Change::Level { space, channel: Some(channel), level: None })];
    test.take(FromServer::Batch { log, epoch: 1, from: 2, to: 2, events, counts: BTreeMap::new() });
    assert_eq!(badge(&test).chosen, None);
    // A snapshot says them all.
    let state = Snapshot::Account { account: Account { id: test.account, name: ME.into() }, spaces: vec![space], levels: vec![LevelSet { space, channel: Some(channel), level: Level::Mentions }], security: vec![], blocked: vec![], nsfw: vec![], saved: vec![], reminders: vec![], order: vec![], previews: Previews::default(), away: BTreeMap::new() };
    test.take(FromServer::Snapshot { log, at: Position { epoch: 1, n: 3 }, state });
    assert_eq!((badge(&test).level, test.engine.store.level(space).unwrap()), (Level::Mentions, None));
}

#[test]
fn security_notes_stay_until_seen_and_not_on_the_device_that_did_it() {
    let mut test = Test::new();
    let log = LogId::Account(test.account);
    let mine = Id::new();
    test.take(FromServer::Welcome { protocol: 1, session: mine, features: vec![], time: 0, limits: Limits { message: MAX_TEXT, upload: 1, video: 1 } });
    let change = |what: &str, session| Change::Security { what: what.into(), session };
    let events = vec![event(2, None, change("password", Some(mine))), event(3, None, change("second.removed", None)), event(4, None, change("passkey.added", Some(Id::new())))];
    test.take(FromServer::Batch { log, epoch: 1, from: 2, to: 4, events, counts: BTreeMap::new() });
    let shown = |test: &Test| test.engine.store.security().unwrap().into_iter().map(|note| note.what).collect::<Vec<_>>();
    assert_eq!(shown(&test), ["second.removed", "passkey.added"]);
    test.engine.act(Action::SecuritySeen { n: 3 }, 1).unwrap();
    assert_eq!(shown(&test), ["passkey.added"]);
    test.take(FromServer::Batch { log, epoch: 1, from: 5, to: 5, events: vec![event(5, None, Change::SecuritySeen { n: 4 })], counts: BTreeMap::new() });
    assert!(shown(&test).is_empty());
}

#[test]
fn how_the_app_is_used_is_said_again_on_each_connection() {
    let mut test = Test::new();
    test.engine.outgoing();
    let channel = Some(test.channel);
    let said = FromApp::Use { active: true, here: false, notices: true, channel };
    test.engine.attend(true, false, true, channel);
    test.engine.attend(true, false, true, channel);
    assert_eq!(test.engine.outgoing(), std::slice::from_ref(&said), "once is enough");
    test.greet();
    assert!(test.engine.outgoing().contains(&said));
    let notice = Notice { title: "luna in #general · Cats".into(), ..Default::default() };
    test.take(FromServer::Notice(notice.clone()));
    assert_eq!((test.engine.notices(), test.engine.notices()), (vec![notice], vec![]));
}

#[test]
fn a_saved_copy_from_before_posts_is_brought_up_to_date() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("purrlor.db");
    let space = Id::new();
    drop(Store::open(&path).unwrap());
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("drop table names; drop index messages_thread; drop table blocked; drop table nsfw_mine; drop table saved; drop table calendar; drop table reminders; drop table space_order; drop table versions; alter table posts_at drop column news; alter table messages drop column hook; alter table messages drop column thread; alter table messages drop column marks; drop table posts_at; pragma user_version = 5; insert into notes values ('at', 'here')").unwrap();
    drop(db);
    let store = Store::open(&path).unwrap();
    assert_eq!(store.note("at").unwrap().as_deref(), Some("here"), "nothing was thrown away");
    assert_eq!(store.posts_at(space).unwrap(), PostsAt::default());
}

#[test]
fn new_posts_in_a_space_are_known_until_seen() {
    let mut test = Test::new();
    test.snapshot(1, 1);
    let (space, mine) = (test.space, LogId::Account(test.account));
    let at = |test: &Test| { let at = test.engine.store.posts_at(space).unwrap(); (at.last, at.seen) };
    assert_eq!(at(&test), (40, 30));
    let by = |n, last, name: &str| Event { by: name.into(), ..event(n, None, Change::SpacePosts { last }) };
    test.batch(2, 2, vec![by(2, 50, "@luna:purr.example")]);
    test.batch(3, 3, vec![by(3, 60, ME)]);
    assert_eq!(at(&test), (50, 30), "one's own isn't new");
    // At once on this device, and never back.
    let seq = test.engine.act(Action::PostsSeen { space, n: 50 }, 1).unwrap();
    assert_eq!(at(&test), (50, 50));
    test.take(FromServer::Batch { log: mine, epoch: 1, from: 1, to: 1, events: vec![event(1, None, Change::PostsSeen { space, n: 45 })], counts: BTreeMap::new() });
    assert_eq!(at(&test), (50, 50));
    // Refused, it is of no more use, and there is nothing to show the person.
    let id = dos(test.engine.outgoing()).last().unwrap().0;
    test.take(FromServer::Error { id: Some(id), failure: Code::NotFound.into() });
    assert!(test.engine.store.outbox().unwrap().iter().all(|pending| pending.seq != seq));
    // Leaving takes it along.
    test.take(FromServer::Gone { log: LogId::Space(space) });
    assert_eq!(at(&test), (0, 0));
}

#[test]
fn a_feed_is_watched_again_on_each_connection() {
    let mut test = Test::new();
    test.engine.outgoing();
    let said = FromApp::Watch { feed: Some(Feed::Home), after: 7 };
    test.engine.watch(Some(Feed::Home), 7);
    assert_eq!(test.engine.outgoing(), std::slice::from_ref(&said));
    test.take(FromServer::Now { feed: Some((Feed::Home, 3)), activity: None, faces: vec![] });
    test.take(FromServer::Now { feed: None, activity: Some(2), faces: vec![] });
    // About one that was on the screen before.
    test.take(FromServer::Now { feed: Some((Feed::Everyone, 9)), activity: None, faces: vec![] });
    assert_eq!((test.engine.new_posts(), test.engine.unseen()), (3, 2));
    // One seen as another comes leaves the number as it was, and there is something new all the same.
    let told = test.engine.unseen_told();
    test.take(FromServer::Now { feed: None, activity: Some(2), faces: vec![] });
    assert_eq!((test.engine.unseen(), test.engine.unseen_told()), (2, told + 1));
    test.greet();
    assert!(test.engine.outgoing().contains(&said));
    assert_eq!(test.engine.unseen(), 0, "the server says so if there is any");
    test.engine.watch(None, 0);
    assert_eq!(test.engine.new_posts(), 0);
}

#[test]
fn what_is_done_to_a_post_goes_in_order_and_holds_up_nothing_else() {
    let mut test = Test::new();
    dos(test.engine.outgoing());
    let (post, other) = (Id::new(), Id::new());
    let make = |post| Action::PostCreate { post, audience: Audience::Public, text: "hi".into(), files: vec![], repost: None, video: None, nsfw: false, warning: String::new() };
    test.engine.act(make(post), 1).unwrap();
    test.engine.act(Action::PostLike { post, liked: true }, 1).unwrap();
    test.engine.act(make(other), 1).unwrap();
    let sent = test.engine.outgoing().into_iter().filter_map(|frame| match frame { FromApp::Do { action, .. } => Some(action), _ => None }).collect::<Vec<_>>();
    assert!(sent.iter().any(|action| matches!(action, Action::PostCreate { post: id, .. } if *id == other)), "{sent:?}");
    let place = |wanted: fn(&Action) -> bool| sent.iter().position(wanted);
    let (made, liked) = (place(|action| matches!(action, Action::PostCreate { .. })), place(|action| matches!(action, Action::PostLike { .. })));
    assert!(made.is_some() && liked.is_none_or(|liked| made.unwrap() < liked), "{sent:?}");
}

#[test]
fn a_story_that_waited_a_day_is_not_sent_as_new() {
    let mut test = Test::new();
    test.engine.outgoing();
    let story = |text: &str| Action::StoryCreate { story: Id::new(), text: text.into(), file: None };
    test.engine.hello(None).unwrap();
    test.engine.act(story("yesterday's"), 1_000).unwrap();
    test.engine.act(story("just now"), STORY_LIFE).unwrap();
    test.engine.act(Action::PostCreate { post: Id::new(), audience: Audience::Public, text: "posts keep".into(), files: vec![], repost: None, video: None, nsfw: false, warning: String::new() }, 1_000).unwrap();
    assert!(dos(test.engine.outgoing()).is_empty(), "not greeted yet");
    let welcome = FromServer::Welcome { protocol: 1, session: Id::new(), features: vec![], time: 0, limits: Limits { message: MAX_TEXT, upload: 1, video: 1 } };
    test.engine.receive(welcome, STORY_LIFE + 1_000).unwrap();
    let sent: Vec<_> = test.engine.outgoing().into_iter().filter_map(|frame| match frame {
        FromApp::Do { action: Action::StoryCreate { text, .. }, .. } => Some(text),
        FromApp::Do { action: Action::PostCreate { text, .. }, .. } => Some(text),
        _ => None,
    }).collect();
    let waiting = test.engine.store.outbox().unwrap();
    let failed: Vec<_> = waiting.iter().filter(|pending| pending.failed == Some(Code::Conflict)).collect();
    assert_eq!(failed.len(), 1, "{waiting:?}");
    assert!(matches!(&failed[0].action, Action::StoryCreate { text, .. } if text == "yesterday's"));
    assert!(sent.contains(&"posts keep".into()) && !sent.contains(&"yesterday's".into()), "{sent:?}");
}

#[test]
fn a_saved_copy_from_before_threads_is_brought_up_to_date() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("purrlor.db");
    drop(Store::open(&path).unwrap());
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("drop table names; drop index messages_thread; drop table blocked; drop table nsfw_mine; drop table saved; drop table calendar; drop table reminders; drop table space_order; drop table versions; alter table posts_at drop column news; alter table messages drop column hook; alter table messages drop column thread; alter table messages drop column marks; pragma user_version = 6; insert into notes values ('at', 'here')").unwrap();
    drop(db);
    let store = Store::open(&path).unwrap();
    assert_eq!(store.note("at").unwrap().as_deref(), Some("here"), "nothing was thrown away");
    assert!(store.blocked().unwrap().is_empty() && store.thread(Id::new()).unwrap().is_empty());
}

#[test]
fn a_saved_copy_from_before_covers_is_brought_up_to_date() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("purrlor.db");
    drop(Store::open(&path).unwrap());
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("drop table names; drop table nsfw_mine; drop table saved; drop table calendar; drop table reminders; drop table space_order; drop table versions; alter table posts_at drop column news; alter table messages drop column hook; pragma user_version = 7; insert into notes values ('at', 'here')").unwrap();
    drop(db);
    for _ in 0..2 {
        let store = Store::open(&path).unwrap();
        assert_eq!(store.note("at").unwrap().as_deref(), Some("here"), "nothing was thrown away");
        assert!(store.nsfw_mine().unwrap().is_empty());
    }
}

const LUNA: &str = "@luna:purr.example";

fn by(name: &str, event: Event) -> Event {
    Event { by: name.into(), ..event }
}

#[test]
fn a_reaction_shows_at_once_and_goes_if_it_is_refused() {
    let mut test = Test::new();
    let (space, channel, said) = (test.space, test.channel, message(11, "nap?"));
    test.open(11, true, vec![said.clone()]);
    let marks = |test: &Test| test.engine.store.messages(channel, None, 9).unwrap()[0].clone();
    let react = |on| Action::MessageReact { space, channel, message: said.id, what: "❤️".into(), on };
    test.engine.act(react(true), 1).unwrap();
    let there = marks(&test);
    assert!(there.message.marks.has("❤️", ME) && !there.sending && there.message.changed == 11);
    let id = dos(test.engine.outgoing())[0].0;
    test.take(FromServer::Error { id: Some(id), failure: Code::Forbidden.into() });
    assert!(marks(&test).message.marks.is_empty() && test.engine.store.outbox().unwrap().is_empty());

    test.engine.act(react(true), 1).unwrap();
    test.batch(11, 13, vec![
        by(LUNA, event(12, Some(channel), Change::MessageReacted { id: said.id, what: "❤️".into(), on: true })),
        event(13, Some(channel), Change::MessageReacted { id: said.id, what: "❤️".into(), on: true }),
    ]);
    assert_eq!(marks(&test).message.marks.reactions, [Reaction { what: "❤️".into(), by: vec![LUNA.into(), ME.into()] }], "once, though it is still on its way");
    // An edit from before the reaction, late, takes nothing away.
    test.take(FromServer::Batch { log: LogId::Space(space), epoch: 1, from: 13, to: 13, events: vec![event(13, Some(channel), Change::MessageEdited(Message { changed: 12, ..said.clone() }))], counts: BTreeMap::new() });
    assert_eq!(marks(&test).message.marks.count(), 2);
}

#[test]
fn a_vote_and_a_poll_show_at_once() {
    let mut test = Test::new();
    let (space, channel) = (test.space, test.channel);
    test.open(10, true, vec![]);
    let id = Id::new();
    let poll = Poll { options: vec!["bed".into(), "box".into()], most: 1, hidden: false, ended: false, votes: vec![] };
    test.engine.act(Action::MessageSend { space, channel, message: id, text: "Where?".into(), reply: None, thread: None, poll: Some(Box::new(poll.clone())), files: vec![], secret: None, nsfw: false }, 1).unwrap();
    let shown = |test: &Test| test.engine.store.messages(channel, None, 9).unwrap()[0].clone();
    assert!(shown(&test).sending && shown(&test).message.marks.poll == Some(poll));
    let sent = dos(test.engine.outgoing())[0].0;
    test.take(FromServer::Done { id: sent, log: LogId::Space(space), n: 11 });
    assert!(!shown(&test).sending && shown(&test).message.marks.poll.is_some());
    test.engine.act(Action::PollVote { space, channel, message: id, options: vec![1] }, 1).unwrap();
    assert_eq!(shown(&test).message.marks.poll.unwrap().of(ME), [1]);
}

#[test]
fn a_thread_is_apart_and_goes_on_by_itself() {
    let mut test = Test::new();
    let (space, channel, root) = (test.space, test.channel, message(11, "where?"));
    let answer = |n, text: &str| Message { thread: Some(root.id), ..message(n, text) };
    let (first, second) = (answer(12, "sofa"), answer(13, "box"));
    let counted = Message { changed: 13, marks: Marks { replies: Some(Replies { count: 2, at: 13 }), ..Default::default() }, ..root.clone() };
    test.open(14, true, vec![counted.clone(), first.clone(), second.clone(), message(14, "hi")]);
    assert_eq!(test.shown(), ["where?", "hi"]);
    test.engine.outgoing();
    test.engine.open_thread(space, channel, root.id).unwrap();
    let said = |test: &Test| test.engine.thread().unwrap().messages.iter().map(|message| message.text.clone()).collect::<Vec<_>>();
    assert_eq!(said(&test), ["sofa", "box"], "what is here shows before the server answers");
    let out = test.engine.outgoing();
    let [FromApp::Get { id, query: Query::Thread { before: None, .. } }] = out.as_slice() else { panic!("{out:?}") };
    // One comes while the page is on its way.
    let third = answer(15, "sun");
    test.batch(11, 15, vec![by(LUNA, event(15, Some(channel), Change::MessageNew(third.clone())))]);
    test.take(FromServer::Got { id: *id, answer: Answer::Thread { root: Box::new(counted), messages: vec![first.clone(), second], more: false } });
    assert_eq!(said(&test), ["sofa", "box", "sun"]);
    assert_eq!(test.engine.store.message(root.id).unwrap().unwrap().marks.replies.unwrap().count, 3);
    test.batch(16, 16, vec![by(LUNA, event(16, Some(channel), Change::MessageDeleted { id: first.id, thread: Some(root.id) }))]);
    assert_eq!(said(&test), ["box", "sun"]);
    assert_eq!(test.engine.thread().unwrap().about.as_ref().unwrap().marks.replies.unwrap().count, 2);

    // One's own shows there at once, and stays when the server has it.
    let mine = Id::new();
    test.engine.act(Action::MessageSend { space, channel, message: mine, text: "me".into(), reply: None, thread: Some(root.id), poll: None, files: vec![], secret: None, nsfw: false }, 1).unwrap();
    assert_eq!(test.shown(), ["where?", "hi"]);
    let sent = dos(test.engine.outgoing())[0].0;
    test.take(FromServer::Done { id: sent, log: LogId::Space(space), n: 17 });
    assert_eq!(said(&test), ["box", "sun", "me"]);
    test.batch(17, 17, vec![event(17, Some(channel), Change::MessageNew(Message { id: mine, by: ME.into(), ..answer(17, "me") }))]);
    assert_eq!(said(&test), ["box", "sun", "me"]);

    // On a new connection it is asked for again.
    test.greet();
    test.batch(18, 17, vec![]);
    assert!(test.engine.outgoing().iter().any(|frame| matches!(frame, FromApp::Get { query: Query::Thread { .. }, .. })));
    test.batch(18, 18, vec![event(18, None, Change::ChannelDeleted { channel })]);
    assert!(test.engine.thread().is_none());
}

#[test]
fn what_someone_covers_for_themselves_is_known() {
    let mut test = Test::new();
    let (mine, post) = (LogId::Account(test.account), Id::new());
    test.engine.act(Action::NsfwMine { id: post, nsfw: true }, 1).unwrap();
    assert_eq!(test.engine.store.nsfw_mine().unwrap(), [post], "at once");
    // On another device it was uncovered since.
    let event = event(2, None, Change::NsfwMine { id: post, nsfw: false });
    test.take(FromServer::Batch { log: mine, epoch: 1, from: 2, to: 2, events: vec![event], counts: BTreeMap::new() });
    assert!(test.engine.store.nsfw_mine().unwrap().is_empty());
    test.take(FromServer::Snapshot { log: mine, at: Position { epoch: 1, n: 9 }, state: Snapshot::Account { account: Account { id: test.account, name: ME.into() }, spaces: vec![test.space], levels: vec![], security: vec![], blocked: vec![], nsfw: vec![post], saved: vec![], reminders: vec![], order: vec![], previews: Previews::default(), away: BTreeMap::new() } });
    assert_eq!(test.engine.store.nsfw_mine().unwrap(), [post]);
}

/// A mark shows before the server has it, and a moderator's takes away nothing else.
#[test]
fn a_mark_shows_at_once() {
    let mut test = Test::new();
    let (space, channel, message) = (test.space, test.channel, Id::new());
    let send = Action::MessageSend { space, channel, message, text: "claws".into(), reply: None, thread: None, poll: None, files: vec![], secret: None, nsfw: true };
    test.engine.act(send, 1).unwrap();
    let marks = |test: &Test| test.engine.store.messages(channel, None, 10).unwrap()[0].message.marks.clone();
    assert!(marks(&test).nsfw && !marks(&test).nsfw_forced);
}

/// A moderator insists on what its author has marked, and lets go of it again.
#[test]
fn insisting_on_a_mark_shows_at_once() {
    let mut test = Test::new();
    let (space, channel) = (test.space, test.channel);
    let theirs = Message { marks: Marks { nsfw: true, ..Marks::default() }, ..message(7, "claws") };
    let about = Reported::Message { space, channel, message: theirs.id };
    test.open(10, true, vec![theirs]);
    for (nsfw, is) in [(true, (true, true, true)), (false, (true, false, false)), (false, (false, false, false))] {
        test.engine.act(Action::NsfwMark { about, nsfw }, 1).unwrap();
        let marks = test.engine.store.messages(channel, None, 10).unwrap()[0].message.marks.clone();
        assert_eq!((marks.nsfw, marks.nsfw_forced, marks.nsfw_own), is);
    }
}

#[test]
fn who_is_blocked_is_known() {
    let mut test = Test::new();
    let (mine, luna) = (LogId::Account(test.account), Account { id: Id::new(), name: LUNA.into() });
    let told = |n, blocked| FromServer::Batch { log: mine, epoch: 1, from: n, to: n, events: vec![event(n, None, Change::PersonBlocked { person: luna.clone(), blocked })], counts: BTreeMap::new() };
    test.take(told(2, true));
    assert_eq!(test.engine.store.blocked().unwrap(), std::slice::from_ref(&luna));
    test.engine.act(Action::PersonBlock { account: luna.id, blocked: false }, 1).unwrap();
    assert!(test.engine.store.blocked().unwrap().is_empty(), "at once");
    test.take(told(3, true));
    test.take(FromServer::Snapshot { log: mine, at: Position { epoch: 1, n: 9 }, state: Snapshot::Account { account: Account { id: test.account, name: ME.into() }, spaces: vec![test.space], levels: vec![], security: vec![], blocked: vec![], nsfw: vec![], saved: vec![], reminders: vec![], order: vec![], previews: Previews::default(), away: BTreeMap::new() } });
    assert!(test.engine.store.blocked().unwrap().is_empty());
}

#[test]
fn a_saved_copy_from_before_saved_messages_is_brought_up_to_date() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("purrlor.db");
    drop(Store::open(&path).unwrap());
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("drop table names; drop table saved; drop table calendar; drop table reminders; drop table space_order; drop table versions; alter table posts_at drop column news; alter table messages drop column hook; pragma user_version = 8; insert into notes values ('at', 'here')").unwrap();
    drop(db);
    let store = Store::open(&path).unwrap();
    assert_eq!(store.note("at").unwrap().as_deref(), Some("here"), "nothing was thrown away");
    assert!(store.saved().unwrap().is_empty());
}

#[test]
fn what_is_on_and_who_comes_is_known() {
    let mut test = Test::new();
    let (space, log) = (test.space, LogId::Space(test.space));
    let plan = |title: &str, start| Plan { title: title.into(), text: String::new(), start, end: None, channel: None, place: String::new(), party: None };
    let (nap, film) = (Id::new(), Id::new());
    let made = |id, plan| Change::EventChanged(CalendarEvent { id, plan, by: LUNA.into(), going: 0, interested: 0, mine: None });
    let told = |n, change| FromServer::Batch { log, epoch: 1, from: n, to: n, events: vec![event(n, None, change)], counts: BTreeMap::new() };
    test.snapshot(1, 1);
    test.take(told(2, made(nap, plan("Nap", 2000))));
    test.take(told(3, made(film, plan("Film", 1000))));
    let titles = |test: &Test| test.engine.store.calendar(space).unwrap().into_iter().map(|event| (event.plan.title, event.going, event.mine)).collect::<Vec<_>>();
    assert_eq!(titles(&test), [("Film".into(), 0, None), ("Nap".into(), 0, None)], "soonest first");
    test.engine.act(Action::EventAnswer { space, event: nap, coming: Some(Coming::Going) }, 1).unwrap();
    assert_eq!(titles(&test)[1], ("Nap".into(), 0, Some(Coming::Going)), "at once");
    let (me, luna) = (test.account, Id::new());
    test.take(told(4, Change::EventAnswered { event: nap, account: me, coming: Some(Coming::Going), going: 1, interested: 0 }));
    test.take(told(5, Change::EventAnswered { event: nap, account: luna, coming: Some(Coming::Interested), going: 1, interested: 1 }));
    // What changes about it takes nobody's word back.
    test.take(told(6, Change::EventChanged(CalendarEvent { id: nap, plan: plan("Long nap", 3000), by: LUNA.into(), going: 1, interested: 1, mine: None })));
    assert_eq!(titles(&test)[1], ("Long nap".into(), 1, Some(Coming::Going)));
    assert_eq!(test.engine.store.going(0).unwrap().len(), 1);
    assert!(test.engine.store.going(i64::MAX).unwrap().is_empty(), "it is over");
    test.take(told(7, Change::EventDeleted { event: nap }));
    assert_eq!(titles(&test).len(), 1);

    let reminder = |message, at| Reminder { message, space, channel: test.channel, at };
    let (one, two) = (reminder(Id::new(), 9), reminder(Id::new(), 5));
    test.engine.act(Action::ReminderSet(one), 1).unwrap();
    test.engine.act(Action::ReminderSet(two), 1).unwrap();
    assert_eq!(test.engine.store.reminders().unwrap(), [two, one]);
    test.engine.act(Action::ReminderDrop { message: two.message }, 1).unwrap();
    assert_eq!(test.engine.store.reminders().unwrap(), [one]);
}

#[test]
fn a_saved_copy_from_before_names_is_brought_up_to_date() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("purrlor.db");
    drop(Store::open(&path).unwrap());
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("drop table names; pragma user_version = 10; insert into notes values ('at', 'here')").unwrap();
    drop(db);
    let mut store = Store::open(&path).unwrap();
    assert_eq!(store.note("at").unwrap().as_deref(), Some("here"), "nothing was thrown away");
    assert!(store.names(None).unwrap().is_empty());
    store.name_people(None, &[(ME, "Mochi!")]).unwrap();
    drop(store);
    assert_eq!(Store::open(&path).unwrap().names(None).unwrap(), [(ME.to_owned(), "Mochi!".to_owned())].into());
}

/// What the engine asks for about how people look.
fn asked_faces(out: Vec<FromApp>) -> Vec<(u64, Vec<String>)> {
    out.into_iter().filter_map(|frame| match frame {
        FromApp::Get { id, query: Query::Faces { names } } => Some((id, names)),
        _ => None,
    }).collect()
}

fn looks(name: &str, display: &str) -> Person {
    Person { account: Id::new(), name: format!("@{name}:purr.example"), display: display.into(), avatar: None, color: None }
}

#[test]
fn people_are_called_what_they_like_to_be() {
    let mut test = Test::new();
    let (space, luna, tofu) = (test.space, person("luna"), Member { nick: "Boss".into(), ..person("tofu") });
    let called = |test: &Test, name: &str| test.engine.called(space).unwrap().name(&format!("@{name}:purr.example")).into_owned();
    test.engine.members(space);
    let (id, _) = asked_members(test.engine.outgoing()).unwrap();
    assert_eq!(called(&test, "luna"), "luna");
    test.take(FromServer::Got { id, answer: Answer::Members { called: vec![(luna.account, "Luna Cat".into()), (tofu.account, "Tofu".into())], members: vec![luna.clone(), tofu.clone()], more: false } });
    assert_eq!((called(&test, "luna"), called(&test, "tofu"), called(&test, "left")), ("Luna Cat".into(), "Boss".into(), "left".into()));
    assert_eq!(test.engine.named(), 1);

    // Someone new is asked about, once, and nothing that is the same counts as news.
    let miso = person("miso");
    test.batch(11, 11, vec![event(11, None, Change::MemberJoined(miso.clone()))]);
    let asked = asked_faces(test.engine.outgoing());
    assert_eq!(asked.iter().map(|(_, names)| names.clone()).collect::<Vec<_>>(), [[miso.name.clone()]]);
    test.take(FromServer::Got { id: asked[0].0, answer: Answer::People { people: vec![looks("miso", "luna cat")], files: Default::default() } });
    assert_eq!((called(&test, "luna"), called(&test, "miso"), test.engine.named()), ("Luna Cat (@luna)".into(), "luna cat (@miso)".into(), 2));
    test.batch(12, 12, vec![event(12, None, Change::MemberChanged(Member { nick: "Soup".into(), ..miso }))]);
    assert_eq!((called(&test, "luna"), called(&test, "miso")), ("Luna Cat".into(), "Soup".into()));

    // At the next start it is known before the server says anything: of those who were shown.
    test.engine.learn([luna.name.as_str(), "Webhook"].into_iter(), true);
    let asked = asked_faces(test.engine.outgoing());
    assert_eq!(asked[0].1, [luna.name]);
    test.take(FromServer::Got { id: asked[0].0, answer: Answer::People { people: vec![looks("luna", "Luna Cat")], files: Default::default() } });
    let copy = test.engine.store.copy().unwrap();
    test.engine = Engine::new(Store::restore(&copy).unwrap(), "test");
    assert_eq!((called(&test, "luna"), called(&test, "tofu"), called(&test, "miso")), ("Luna Cat".into(), "Boss".into(), "Soup".into()));
    test.engine.store.erase().unwrap();
    assert!(test.engine.store.names(None).unwrap().is_empty() && test.engine.store.names(Some(space)).unwrap().is_empty());
}

/// The first image people tried had version 9.
#[test]
fn a_saved_copy_from_before_calendars_is_brought_up_to_date() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("purrlor.db");
    drop(Store::open(&path).unwrap());
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("drop table names; drop table calendar; drop table reminders; drop table space_order; drop table versions; alter table posts_at drop column news; pragma user_version = 9; insert into notes values ('at', 'here')").unwrap();
    drop(db);
    let store = Store::open(&path).unwrap();
    assert_eq!(store.note("at").unwrap().as_deref(), Some("here"), "nothing was thrown away");
    assert!(store.reminders().unwrap().is_empty() && store.calendar(Id::new()).unwrap().is_empty() && store.spaces().unwrap().is_empty());
}

#[test]
fn news_and_the_order_of_spaces_are_known_at_once() {
    let mut test = Test::new();
    test.snapshot(1, 1);
    let (space, mine) = (test.space, LogId::Account(test.account));
    test.engine.act(Action::NewsSeen { space, at: 7 }, 1).unwrap();
    let at = test.engine.store.posts_at(space).unwrap();
    assert_eq!((at.last, at.news), (40, 7), "and the rest stays");
    test.take(FromServer::Batch { log: mine, epoch: 1, from: 1, to: 1, events: vec![event(1, None, Change::NewsSeen { space, at: 5 })], counts: BTreeMap::new() });
    assert_eq!(test.engine.store.posts_at(space).unwrap().news, 7, "never back");
    test.engine.act(Action::SpacesOrder { spaces: vec![Id::new(), space] }, 1).unwrap();
    assert_eq!(test.engine.store.spaces().unwrap().len(), 1);
}
