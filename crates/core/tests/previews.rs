//! Previews of links inside encrypted DMs, between two engines and a server that is made up here.
#![allow(clippy::unwrap_used)]
use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

use purrlor_core::{Engine, Store, Verdict, protocol::*};

const LINKS: &str = "https://cats.example/a https://cats.example/b https://cats.example/c";

/// What the server holds of everyone's keys.
#[derive(Default)]
struct Keys {
    accounts: BTreeMap<Id, AccountKeys>,
    devices: BTreeMap<Id, Device>,
}

struct Side {
    engine: Engine,
    me: Account,
    session: Id,
    keys: Rc<RefCell<Keys>>,
    dm: (Id, Id),
    people: Vec<Account>,
    /// What links it asked for.
    looks: Vec<(u64, Vec<String>)>,
    /// Encrypted messages on their way.
    sent: Vec<(u64, Action)>,
    now: i64,
}

impl Side {
    fn new(me: usize, people: &[Account], dm: (Id, Id), keys: &Rc<RefCell<Keys>>, previews: Previews) -> Self {
        let me = people[me].clone();
        let mut side = Self { engine: Engine::new(Store::in_memory().unwrap(), "test"), me: me.clone(), session: Id::new(), keys: keys.clone(), dm, people: people.to_vec(), looks: vec![], sent: vec![], now: 1000 };
        side.engine.hello(None).unwrap();
        side.take(FromServer::Welcome { protocol: PROTOCOL, session: side.session, features: vec![], time: 0, limits: Limits { message: MAX_TEXT, upload: 1, video: 1 } });
        let state = Snapshot::Account { account: me.clone(), spaces: vec![dm.0], levels: vec![], security: vec![], blocked: vec![], nsfw: vec![], saved: vec![], reminders: vec![], order: vec![], previews, away: BTreeMap::new() };
        side.take(FromServer::Snapshot { log: LogId::Account(me.id), at: Position { epoch: 1, n: 1 }, state });
        let state = Snapshot::Space {
            space: Space { id: dm.0, name: String::new(), description: String::new(), owner: Id::new(), public: false, open: false, dm: Some(Dm { pair: true, people: people.to_vec() }), server: None, icon: None, news: 0 },
            roles: vec![Role { id: dm.0, name: "Member".into(), color: String::new(), position: 0, can: [Permission::ChannelSee, Permission::MessageSend].into() }],
            me: Member { account: me.id, name: me.name, roles: vec![], timeout: 0, muted: false, nick: String::new() },
            channels: vec![Channel { id: dm.1, name: "dm".into(), kind: Kind::Text, parent: None, position: 0, topic: String::new(), slowmode: 0, nsfw: false, no_players: false, icon: None, rules: vec![] }],
            counts: BTreeMap::new(), emotes: vec![], calls: vec![], posts: PostsAt::default(), events: vec![],
        };
        side.take(FromServer::Snapshot { log: LogId::Space(dm.0), at: Position { epoch: 1, n: 100 }, state });
        side.engine.open(dm.0, dm.1).unwrap();
        side.serve();
        side
    }

    fn take(&mut self, frame: FromServer) {
        assert_eq!(self.engine.receive(frame, self.now).unwrap(), Verdict::Go);
    }

    /// Answers what it asks, until it asks nothing more. Messages and links are left for the test.
    fn serve(&mut self) {
        loop {
            let out = self.engine.outgoing();
            if out.is_empty() {
                return;
            }
            for frame in out {
                let done = |id| FromServer::Done { id, log: LogId::Account(self.me.id), n: 1 };
                let answer = match frame {
                    FromApp::Get { id, query: Query::Keys {} } => {
                        let keys = self.keys.borrow();
                        let device = keys.devices.get(&self.session).map(|device| device.key.clone());
                        FromServer::Got { id, answer: Answer::Keys(MyKeys { keys: keys.accounts.get(&self.me.id).cloned(), backup: None, device, packages: 100, asking: vec![], given: None, old: false }) }
                    }
                    FromApp::Get { id, query: Query::DmKeys { .. } } => {
                        let keys = self.keys.borrow();
                        // Of the other one's devices nothing is said: the copy sealed to the account does.
                        let of = |who: &Account| PersonKeys { keys: keys.accounts[&who.id].clone(), name: who.name.clone(), devices: keys.devices.values().filter(|device| device.session == self.session && device.account == who.id).map(|device| DeviceKeys { device: device.clone(), package: None }).collect() };
                        FromServer::Got { id, answer: Answer::DmKeys { people: self.people.iter().map(of).collect(), group: 0, starts: None } }
                    }
                    FromApp::Do { id, action: Action::KeysCreate { keys } } => {
                        self.keys.borrow_mut().accounts.insert(self.me.id, keys);
                        done(id)
                    }
                    FromApp::Do { id, action: Action::KeysDevice { device, .. } } => {
                        self.keys.borrow_mut().devices.insert(self.session, device);
                        done(id)
                    }
                    FromApp::Open { id, channel, .. } => FromServer::Opened { id, channel, at: 100, joined: false, messages: vec![Self::newest()], pins: None },
                    FromApp::Get { id, query: Query::LinksLook { links, .. } } => {
                        self.looks.push((id, links));
                        continue;
                    }
                    FromApp::Do { id, action: action @ (Action::MessageSend { .. } | Action::MessageEdit { .. }) } => {
                        self.sent.push((id, action));
                        continue;
                    }
                    _ => continue,
                };
                self.take(answer);
            }
        }
    }

    /// The one message that is sent when the DM is opened. What is older has to be asked for.
    fn newest() -> Message {
        Message { hook: None, id: Id::new(), n: 100, changed: 100, at: 0, by: "@luna:purr.example".into(), text: String::new(), reply: None, edited: false, thread: None, marks: Marks::default(), deleted: false, files: vec![], embeds: vec![], mentions: Mentions::default(), secret: None }
    }

    fn act(&mut self, action: Action) {
        self.engine.act(action, self.now).unwrap();
        self.serve();
    }

    fn write(&mut self, text: &str) -> Id {
        let (message, (space, channel)) = (Id::new(), self.dm);
        self.act(Action::MessageSend { space, channel, message, text: text.into(), reply: None, thread: None, poll: None, files: vec![], secret: None, nsfw: false });
        message
    }

    /// Says what the links it asked for show.
    fn show(&mut self, embeds: Vec<Embed>) {
        let (id, _) = self.looks.remove(0);
        self.take(FromServer::Got { id, answer: Answer::LinksLook { embeds } });
        self.serve();
    }

    /// The message it sends next, as everyone in the DM gets it, once the server has looked at it as the real one does.
    fn send(&mut self, n: i64) -> (u64, Message) {
        let (at, by) = (self.now, self.me.name.clone());
        let (id, action) = self.sent.remove(0);
        let (message, text, secret, edited) = match action {
            Action::MessageSend { message, text, secret, .. } => (message, text, secret, false),
            Action::MessageEdit { message, text, secret, .. } => (message, text, secret, true),
            other => panic!("{other:?}"),
        };
        assert!(text.is_empty() && secret.as_ref().is_some_and(|secret| secret.body.len() <= MAX_BODY), "the server wouldn't take it");
        (id, Message { hook: None, id: message, n: 101, changed: n, at, by, text, reply: None, edited, thread: None, marks: Marks::default(), deleted: false, files: vec![], embeds: vec![], mentions: Mentions::default(), secret })
    }

    fn hear(&mut self, n: i64, by: &str, change: Change) {
        let (kind, data) = change.parts();
        let event = Event { n, at: self.now, by: by.into(), channel: Some(self.dm.1), kind, data };
        self.take(FromServer::Batch { log: LogId::Space(self.dm.0), epoch: 1, from: n, to: n, events: vec![event], counts: BTreeMap::new() });
    }

    fn done(&mut self, id: u64, n: i64) {
        self.take(FromServer::Done { id, log: LogId::Space(self.dm.0), n });
        self.serve();
    }

    /// The text of a message as this one reads it, and the length of the picture in each preview.
    fn sees(&self, message: Id) -> (String, Vec<usize>) {
        let shown = self.engine.store.message(message).unwrap().unwrap();
        (shown.text, shown.embeds.iter().map(|embed| embed.image.as_ref().map_or(0, |image| image.media.len())).collect())
    }
}

fn two() -> [Side; 2] {
    let people = ["@mochi:purr.example", "@luna:purr.example"].map(|name| Account { id: Id::new(), name: name.into() });
    let (dm, keys) = ((Id::new(), Id::new()), Rc::default());
    // Everyone's keys are there before either looks at the other's.
    let luna = Side::new(1, &people, dm, &keys, Previews::default());
    let mochi = Side::new(0, &people, dm, &keys, Previews { show: LinksAs::All, dms: true });
    [mochi, luna]
}

/// As large as a picture in a message may be.
fn previews() -> Vec<Embed> {
    let begins = "data:image/jpeg;base64,/9j/4AAQSkZJRgABAQAAAQABAAD/wAALCAAeACgBAREA";
    let media = format!("{begins}{}", "A".repeat((MAX_CARRIED - begins.len()) / 4 * 4));
    assert!(is_carried(&media) && media.len() > MAX_CARRIED - 4);
    LINKS.split(' ').map(|url| Embed { url: url.into(), title: "A cat".into(), image: Some(File { media: media.clone(), ..File::default() }), ..Embed::default() }).collect()
}

#[test]
fn three_large_previews_leave_room_for_the_message() {
    let [mut mochi, mut luna] = two();
    let message = mochi.write(LINKS);
    assert!(mochi.sent.is_empty() && mochi.looks[0].1.len() == 3, "it waits for them");
    mochi.show(previews());
    let (id, sent) = mochi.send(101);
    let large = previews()[0].image.as_ref().unwrap().media.len();
    luna.hear(101, &mochi.me.name, Change::MessageNew(sent));
    mochi.done(id, 101);
    // All three are named, and there is room for one picture. The writer sees what the other one does.
    for side in [&mochi, &luna] {
        assert_eq!(side.sees(message), (LINKS.into(), vec![large, 0, 0]), "{}", side.me.name);
    }

    let (edited, (space, channel)) = (format!("now {LINKS}"), mochi.dm);
    mochi.act(Action::MessageEdit { space, channel, message, text: edited.clone(), secret: None });
    mochi.show(previews());
    let (_, sent) = mochi.send(102);
    luna.hear(102, &mochi.me.name, Change::MessageEdited(sent));
    assert_eq!(luna.sees(message), (edited, vec![large, 0, 0]));
}

#[test]
fn previews_that_come_too_late_are_shown_to_nobody() {
    let [mut mochi, mut luna] = two();
    let message = mochi.write(LINKS);
    assert_eq!(mochi.engine.next_flush(), Some(mochi.now + 6000));
    mochi.now += 6000;
    mochi.engine.flush(mochi.now).unwrap();
    mochi.serve();
    let (id, sent) = mochi.send(101);
    luna.hear(101, &mochi.me.name, Change::MessageNew(sent));
    mochi.show(previews());
    mochi.done(id, 101);
    for side in [&mochi, &luna] {
        assert_eq!(side.sees(message), (LINKS.into(), vec![]), "{}", side.me.name);
    }
}

/// Only its writer can say what an encrypted message shows, wherever it is looked at.
#[test]
fn a_server_cant_put_a_preview_under_an_encrypted_message() {
    let [mut mochi, mut luna] = two();
    let old = mochi.write("a nap at two");
    let (id, sent) = mochi.send(20);
    let older = Message { n: 20, ..sent };
    mochi.done(id, 20);
    let new = mochi.write("a nap at three");
    let (_, sent) = mochi.send(101);
    luna.hear(101, &mochi.me.name, Change::MessageNew(sent));
    // The old one is only in a window of older messages, which isn't stored.
    let (space, channel) = luna.dm;
    assert!(luna.engine.jump(space, channel, 20));
    let out = luna.engine.outgoing();
    let Some(FromApp::History { id, .. }) = out.iter().find(|frame| matches!(frame, FromApp::History { .. })) else { panic!("{out:?}") };
    luna.take(FromServer::History { id: *id, channel, start: false, end: false, messages: vec![older] });
    let window = |luna: &Side| luna.engine.past(channel).unwrap().messages[0].clone();
    assert_eq!((window(&luna).text.as_str(), luna.engine.store.message(old).unwrap()), ("a nap at two", None));

    let made_up = Embed { url: "https://evil.example/".into(), title: "Sign in again".into(), ..Embed::default() };
    for (n, id) in [(102, old), (103, new)] {
        luna.hear(n, &mochi.me.name, Change::MessageEmbeds { id, embeds: vec![made_up.clone()] });
    }
    assert!(window(&luna).embeds.is_empty());
    assert_eq!(luna.sees(new), ("a nap at three".into(), vec![]));
    // What the server does decide is still heard.
    luna.hear(104, &mochi.me.name, Change::MessagePinned { id: old, pinned: true });
    assert!(window(&luna).marks.pinned);
}
