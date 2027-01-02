//! What every screen can reach: the client, where the person is, and what is open on top.
use std::{collections::BTreeMap, rc::Rc};

use dioxus::prelude::*;
use futures_channel::oneshot;
use purrlor_core::{Badge, Called, Client, Place, Status, Store, now, protocol::{Account, Action, Channel, Code, Failure, File, Feed, Id, Kind, Member, Message, PageStyle, Permission, Person, Post, Remark, Reported}};
use serde_json::{Value, json};

use crate::{host, manage::Part, page, words};

/// How close together news has to come to be a burst, and how often it is drawn then, in milliseconds.
const BURST: i64 = 50;

/// Where someone is, which is also the page's address.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum At {
    /// The home page, which is also where someone ends up when what they were at is gone.
    #[default]
    Home,
    /// Without a channel it is the list of them, on a phone.
    Space(Id, Option<Id>),
    /// The list of DMs, with none open. One that is open is a Space.
    Dms,
    /// What was brought from the old Purrlor, and which conversation of it.
    Old(Option<u32>),
    /// With the server that the Space is on, if the link says so.
    Invite(Id, Option<String>),
    /// Letting the desktop app in.
    Connect,
    /// Those one follows, everyone, or a Space's posts.
    Feed(Feed),
    /// Posts with some words or a hashtag. Without any, what is trending.
    Found(String),
    /// One post with its comments.
    Post(Id),
    /// A profile, by the account's name without its `@`.
    Person(String),
    /// What others did with one's posts.
    Activity,
    /// The videos: the newest, those of whom one follows, or those that have some words. Or what is live.
    Watch(Watching),
    /// One live stream's page, also once it is over.
    Live(Id),
    /// What was reported in a Space, or for the server's admins all of it.
    Reports(Option<Id>),
    /// What is on in a Space.
    Events(Id),
    /// What everyone in a Space should know.
    News(Id),
    /// Looking after the server, for its admins.
    Manage(Part),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Watching {
    Latest,
    Following,
    Search(String),
    /// Who is live, and replays.
    Live,
}

/// The longest words videos are looked for by.
pub const MAX_WORDS: usize = 100;

/// Words as part of an address.
pub fn encoded(words: &str) -> String {
    words.bytes().map(|byte| if byte.is_ascii_alphanumeric() { char::from(byte).to_string() } else { format!("%{byte:02X}") }).collect()
}

pub fn decoded(part: &str) -> String {
    let (mut bytes, mut rest) = (Vec::new(), part.bytes());
    while let Some(byte) = rest.next() {
        match byte {
            b'%' => {
                let pair = [rest.next().unwrap_or(0), rest.next().unwrap_or(0)];
                bytes.extend(std::str::from_utf8(&pair).ok().and_then(|pair| u8::from_str_radix(pair, 16).ok()));
            }
            byte => bytes.push(byte),
        }
    }
    String::from_utf8_lossy(&bytes).chars().take(MAX_WORDS).collect()
}

/// `<invite>` or `<invite>@other.example`, as it is in a link.
fn invite_at(text: &str) -> Option<(Id, Option<String>)> {
    let (invite, server) = text.split_once('@').map_or((text, None), |(invite, server)| (invite, Some(server)));
    let fine = server.is_none_or(|server| (1..=253).contains(&server.len()) && server.bytes().all(|byte| byte.is_ascii_alphanumeric() || b".-:".contains(&byte)));
    fine.then(|| Some((invite.parse().ok()?, server.map(str::to_lowercase))))?
}

/// The invite in a link, or in what someone pasted, and the server it is to if that isn't the one at `origin`.
pub fn invite_in(text: &str, origin: &str) -> Option<(Id, Option<String>)> {
    let text = text.trim().trim_end_matches('/');
    let (invite, server) = invite_at(text.rsplit('/').next()?)?;
    let host = |address: &str| address.split_once("://").map(|(_, rest)| rest.split('/').next().unwrap_or_default().to_lowercase());
    Some((invite, server.or_else(|| host(text).filter(|there| Some(there) != host(origin).as_ref()))))
}

impl At {
    pub fn read(path: &str) -> Self {
        let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
        match parts[..] {
            ["s", space] => space.parse().map_or(Self::Home, |space| Self::Space(space, None)),
            ["s", space, "reports"] => space.parse().map_or(Self::Home, |space| Self::Reports(Some(space))),
            ["reports"] => Self::Reports(None),
            ["admin"] => Self::Manage(Part::Overview),
            ["admin", part] => Self::Manage(Part::read(part)),
            ["s", space, "news"] => space.parse().map_or(Self::Home, Self::News),
            ["s", space, "events"] => space.parse().map_or(Self::Home, Self::Events),
            // One message, which `marks::linked` goes on to.
            ["s", space, channel, _] => space.parse().map_or(Self::Home, |space| Self::Space(space, channel.parse().ok())),
            ["s", space, "posts"] => space.parse().map_or(Self::Home, |space| Self::Feed(Feed::Space(space))),
            ["s", space, channel] => space.parse().map_or(Self::Home, |space| Self::Space(space, channel.parse().ok())),
            ["invite", invite] => invite_at(invite).map_or(Self::Home, |(invite, server)| Self::Invite(invite, server)),
            ["dms"] => Self::Dms,
            ["old-messages"] => Self::Old(None),
            ["old-messages", talk] => Self::Old(talk.parse().ok()),
            ["connect"] => Self::Connect,
            ["following"] | ["home"] => Self::Feed(Feed::Home),
            ["everyone"] | ["feed"] => Self::Feed(Feed::Everyone),
            ["hidden"] => Self::Feed(Feed::Hidden),
            ["search"] => Self::Found(String::new()),
            ["search", words] => Self::Found(decoded(words)),
            ["p", post] => post.parse().map_or(Self::Home, Self::Post),
            ["u", name] if name.len() <= 320 && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"._-:".contains(&byte)) => Self::Person(name.into()),
            // One thing on their page, which `themed::Pointed` goes on to.
            ["u", name, _, _] => Self::read(&format!("/u/{name}")),
            ["activity"] => Self::Activity,
            ["watch"] => Self::Watch(Watching::Latest),
            ["watch", "following"] => Self::Watch(Watching::Following),
            ["watch", "live"] => Self::Watch(Watching::Live),
            ["live", stream] => stream.parse().map_or(Self::Home, Self::Live),
            ["watch", "search", words] => Self::Watch(Watching::Search(decoded(words))),
            _ => Self::Home,
        }
    }

    pub fn path(&self) -> String {
        match *self {
            Self::Home => "/".into(),
            Self::Dms => "/dms".into(),
            Self::Old(None) => "/old-messages".into(),
            Self::Old(Some(talk)) => format!("/old-messages/{talk}"),
            Self::Space(space, None) => format!("/s/{space}"),
            Self::Space(space, Some(channel)) => format!("/s/{space}/{channel}"),
            Self::Invite(invite, None) => format!("/invite/{invite}"),
            Self::Invite(invite, Some(ref server)) => format!("/invite/{invite}@{server}"),
            Self::Connect => "/connect".into(),
            Self::Feed(Feed::Space(space)) => format!("/s/{space}/posts"),
            Self::Feed(Feed::Everyone) => "/everyone".into(),
            Self::Feed(Feed::Hidden) => "/hidden".into(),
            Self::Feed(_) => "/following".into(),
            Self::Found(ref words) if words.is_empty() => "/search".into(),
            Self::Found(ref words) => format!("/search/{}", encoded(words)),
            Self::Post(post) => format!("/p/{post}"),
            Self::Person(ref name) => format!("/u/{name}"),
            Self::Activity => "/activity".into(),
            Self::Watch(Watching::Latest) => "/watch".into(),
            Self::Watch(Watching::Following) => "/watch/following".into(),
            Self::Watch(Watching::Live) => "/watch/live".into(),
            Self::Live(stream) => format!("/live/{stream}"),
            Self::Reports(None) => "/reports".into(),
            Self::Manage(Part::Overview) => "/admin".into(),
            Self::Manage(part) => format!("/admin/{}", part.address()),
            Self::Events(space) => format!("/s/{space}/events"),
            Self::News(space) => format!("/s/{space}/news"),
            Self::Reports(Some(space)) => format!("/s/{space}/reports"),
            Self::Watch(Watching::Search(ref words)) => format!("/watch/search/{}", encoded(words)),
        }
    }
}

/// What is open on top of everything.
#[derive(Debug, Clone, PartialEq)]
pub enum Open {
    /// The welcome guide.
    Welcome,
    /// What plays, and what comes after it.
    Music,
    NewSpace,
    NewChannel(Id, Option<Id>),
    Space(Id),
    Channel(Id, Id),
    Member(Id, Id),
    /// What to be told about in a channel.
    Notify(Id, Id),
    Me,
    /// What others see of whether one is there.
    Status,
    /// Someone to write to.
    NewDm,
    /// The people in a DM.
    Dm(Id),
    /// What opens this person's DMs: the recovery key, and their other devices.
    Keys,
    Ask(Ask),
    /// A picture, as large as there is room.
    View(File),
    /// A message to send on, and the Space it is in.
    Forward(Box<Message>, Id),
    Saved,
    /// The messages to be reminded of.
    Reminders,
    /// When to be reminded of one: its Space, its channel and itself.
    Remind(Id, Id, Id),
    /// Planning something in a Space, or changing what is.
    Event(Id, Option<Id>),
    /// Looking through a Space, starting in one channel or in all.
    Search(Id, Option<Id>),
    /// Reposting a post with words of one's own.
    Repost(Rc<Post>),
    /// The same of a comment.
    Quote(Rc<Remark>),
    /// Who a post of one's own is for.
    Audience(Rc<Post>),
    /// One's own profile and page.
    EditProfile,
    /// Who and which Spaces one follows.
    Following,
    /// The profile editor, at the page.
    EditPage,
    /// The profile editor, with the look of someone else's page to try on.
    TryLook(Rc<PageStyle>),
    /// Who follows this person, or whom they follow.
    Circle(Person, bool),
    /// Who liked a post, or a comment of it.
    Likes(Id, Option<Id>),
    /// Putting a video on WATCH.
    Upload,
    /// Changing a video of one's own.
    EditVideo(Rc<Post>),
    NewStory,
    /// Going live, and how that goes.
    GoLive,
    /// Telling people of one's stream: which, and its title.
    ShareStream(Id, String),
    /// A channel's pinned messages.
    Pins(Id, Id),
    /// What a message said before it was edited.
    Versions(Id, Id, Id),
    /// The server's Terms of Service.
    Terms,
    /// Telling the moderators about something: what it is called, and for a DM's message what it said, which the
    /// server can't read.
    Report(Reported, String, Option<String>),
}

/// A message someone wants to be taken to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Found {
    pub channel: Id,
    pub message: Id,
    pub n: i64,
    /// The message whose thread it is in.
    pub thread: Option<Id>,
    /// The server has been asked for what is around it.
    pub asked: bool,
}

/// A question before something that can't be undone.
#[derive(Debug, Clone, PartialEq)]
pub struct Ask {
    pub title: String,
    pub text: String,
    pub yes: String,
    pub action: Action,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Note {
    pub id: u64,
    pub text: String,
    pub bad: bool,
}

type Confirming = Rc<std::cell::Cell<Option<oneshot::Sender<bool>>>>;

/// Whether anyone is at the computer, whichever window is in front there.
#[cfg_attr(not(feature = "desktop"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Desk {
    /// In the last minute.
    pub here: bool,
    /// In the last five.
    pub lately: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub struct App {
    pub client: Signal<Option<Rc<Handle>>>,
    /// Goes up when the store may have changed.
    tick: Signal<u64>,
    /// Goes up when the account, a Space or this person's place in one may have changed. Every message and post drawn
    /// asks for those, and would be drawn again each time anything at all happens.
    places: Signal<u64>,
    /// What people are called outside of Spaces.
    names: Signal<Rc<Called>>,
    pub status: Signal<Status>,
    pub at: Signal<At>,
    pub open: Signal<Option<Open>>,
    pub goto: Signal<Option<Found>>,
    /// The thread on the screen: its channel and the message it began with.
    pub thread: Signal<Option<(Id, Id)>>,
    pub notes: Signal<Vec<Note>>,
    /// The page is in front of someone.
    pub looking: Signal<bool>,
    /// Nobody has touched anything for a while.
    pub idle: Signal<bool>,
    /// What the computer itself says of who is at it. Nothing in a browser and on a phone.
    pub desk: Signal<Option<Desk>>,
    /// Whether this device shows notifications: "on", "off", or why it can't.
    pub notify: Signal<&'static str>,
    /// Goes up when how messages sound here was changed.
    pub sounds: Signal<u32>,
    /// Whether what's new goes along the bottom.
    pub ticker: Signal<bool>,
    /// Everything is closer together, after IRC.
    pub dense: Signal<bool>,
    /// There is room for one pane only.
    pub narrow: Signal<bool>,
    pub members: Signal<bool>,
    /// Someone is asked to confirm it's them.
    pub confirming: Signal<Option<Confirming>>,
    pub fresh: Signal<Fresh>,
    pub everyone: Signal<Rc<crate::everyone::Everyone>>,
}

/// Secrets that were just made, are shown once, and have to be kept somewhere else. They are here and not in the
/// window that shows them: someone goes to another app to write them down, and finds them when they come back.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Fresh {
    /// The words of a recovery key that isn't turned on yet, and what the server is to keep for it.
    pub recovery: Option<(Vec<String>, Value)>,
    pub codes: Vec<String>,
    /// An authenticator app being added: its ticket, key and address.
    pub authenticator: Option<(String, String, String)>,
}

/// A Space's members by name, and what they are called there.
#[derive(Clone, Default)]
pub struct Crowd(pub Rc<BTreeMap<String, Member>>, pub Rc<Called>);

impl PartialEq for Crowd {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0) && Rc::ptr_eq(&self.1, &other.1)
    }
}

/// The members of the Space someone is in. Only looks at them all when something about them changed.
pub fn use_crowd() -> Memo<Crowd> {
    use_context()
}

pub fn provide_crowd() {
    let app = use_app();
    let space = use_memo(move || if let At::Space(space, _) = (app.at)() { Some(space) } else { None });
    let changed = use_memo(move || {
        app.tick.read();
        space().and_then(|space| app.client.read().as_ref().map(|handle| (space, handle.0.members_changed(space), handle.0.named())))
    });
    let crowd = use_memo(move || changed().map_or_else(|| Crowd(Rc::default(), app.names.read().clone()), |(space, ..)| app.crowd(space)));
    use_context_provider(|| crowd);
}

/// The colour of someone's name: that of their highest role that has one.
pub fn color(place: &Place, member: &Member) -> Option<String> {
    place.roles.iter().rev().find(|role| !role.color.is_empty() && member.roles.contains(&role.id)).map(|role| role.color.clone())
}

/// The client, which has no equality of its own.
pub struct Handle(pub Rc<Client>);

impl PartialEq for Handle {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

pub fn use_app() -> App {
    use_context()
}

impl App {
    /// Call once, in the outermost component.
    pub fn provide() -> Self {
        let app = Self {
            client: use_signal(|| None),
            tick: use_signal(|| 0),
            places: use_signal(|| 0),
            names: use_signal(Default::default),
            status: use_signal(|| Status::Connecting),
            at: use_signal(|| At::read(&host::path())),
            open: use_signal(|| None),
            goto: use_signal(|| None),
            thread: use_signal(|| None),
            notes: use_signal(Vec::new),
            looking: use_signal(|| true),
            idle: use_signal(|| false),
            desk: use_signal(|| None),
            notify: use_signal(|| "off"),
            sounds: use_signal(|| 0),
            ticker: use_signal(|| true),
            dense: use_signal(|| false),
            narrow: use_signal(|| false),
            members: use_signal(|| true),
            confirming: use_signal(|| None),
            fresh: use_signal(Fresh::default),
            everyone: use_signal(Default::default),
        };
        use_context_provider(|| app)
    }

    /// Starts using a store, and follows what happens to it. Ends when another one is started.
    pub async fn follow(mut self, store: Store) {
        let client = Rc::new(Client::start(store, host::options()));
        client.set_second(host::is_second());
        if host::WEB {
            client.set_unsafe();
        }
        self.status.set(Status::Connecting);
        self.open.set(None);
        self.goto.set(None);
        self.thread.set(None);
        let before = self.now();
        self.client.set(Some(Rc::new(Handle(client.clone()))));
        if let Some(before) = before {
            before.close();
        }
        spawn(host::keep_saved(client.clone()));
        let (mut changed, mut status) = (client.changed(), client.status());
        let (mut last, mut close, mut places, mut named) = (0, 0, None, None);
        loop {
            // One thing after the other is drawn at once. A burst, such as every Space on a new device, isn't drawn
            // piece by piece: each time looks everything up again.
            let now = purrlor_core::now();
            close = if now - last < BURST { close + 1 } else { 0 };
            if close > 3 {
                purrlor_core::sleep(std::time::Duration::from_millis(BURST as u64)).await;
            }
            last = purrlor_core::now();
            let now = *status.borrow_and_update();
            if *self.status.peek() != now {
                self.status.set(now);
            }
            changed.borrow_and_update();
            let there = client.store(|store| store.places_changed());
            let called = Some((client.named(), there));
            if named != called {
                named = called;
                self.names.set(Rc::new(client.called(None)));
            }
            if now == Status::Online {
                // Their names are on the list of DMs, and nobody else asks for them.
                let people = client.store(|store| store.dm_people()).unwrap_or_default();
                client.learn(people.iter().map(|person| person.name.as_str()), false);
            }
            *self.tick.write() += 1;
            if places.replace(there) != Some(there) {
                *self.places.write() += 1;
            }
            let news = futures_util::future::select(Box::pin(changed.changed()), Box::pin(status.changed())).await;
            let replaced = self.client.peek().as_ref().is_none_or(|there| !Rc::ptr_eq(&there.0, &client));
            if replaced || matches!(news, futures_util::future::Either::Left((Err(_), _)) | futures_util::future::Either::Right((Err(_), _))) {
                return;
            }
        }
    }

    /// The client, without looking again when something changes.
    pub fn now(&self) -> Option<Rc<Client>> {
        self.client.peek().as_ref().map(|handle| handle.0.clone())
    }

    /// Looks something up in the store, and again whenever it may have changed.
    pub fn look<T: Default>(&self, work: impl FnOnce(&mut Store) -> Result<T, purrlor_core::Broken>) -> T {
        self.tick.read();
        self.client.read().as_ref().and_then(|handle| handle.0.store(work).ok()).unwrap_or_default()
    }

    /// Whether something that isn't here is really gone: the server has said how this Space is now, or without one,
    /// which Spaces there are. A link to something new must not end up somewhere else before that. Without a
    /// connection there is nobody to ask.
    pub fn sure(&self, space: Option<Id>) -> bool {
        self.tick.read();
        (self.status)() == Status::Offline || self.now().is_some_and(|client| client.heard(space))
    }

    /// Draws or runs again whenever the store may have changed.
    pub fn changed(&self) {
        self.tick.read();
    }

    /// Changes something that only this device keeps, and has everything drawn again that shows it.
    pub fn set(mut self, work: impl FnOnce(&mut Store) -> Result<(), purrlor_core::Broken>) {
        if let Some(client) = self.now() {
            let _ = client.store(work);
            *self.tick.write() += 1;
        }
    }

    pub fn account(&self) -> Option<Account> {
        self.look_at_places(|store| store.account())
    }

    pub fn place(&self, space: Id) -> Option<Place> {
        self.look_at_places(|store| store.place(space))
    }

    fn look_at_places<T: Default>(&self, work: impl FnOnce(&mut Store) -> Result<T, purrlor_core::Broken>) -> T {
        self.places.read();
        self.client.read().as_ref().and_then(|handle| handle.0.store(work).ok()).unwrap_or_default()
    }

    pub fn channels(&self, space: Id) -> Vec<Badge> {
        self.look(|store| store.channels(space))
    }

    /// Everyone in a Space, by name. Give it to screens through a memo.
    pub fn crowd(&self, space: Id) -> Crowd {
        let Some(client) = self.now() else { return Crowd::default() };
        let members = client.members(space);
        Crowd(Rc::new(members.into_iter().map(|member| (member.name.clone(), member)).collect()), Rc::new(client.called(Some(space))))
    }

    /// What someone is called where there is no Space to ask. In one it is [`crate::people::called`].
    pub fn called(&self, name: &str) -> String {
        self.names.read().name(name).into_owned()
    }

    pub fn names(&self) -> Rc<Called> {
        self.names.read().clone()
    }

    /// What everyone in a Space is called, where it may be another than the one on the screen.
    pub fn called_in(&self, space: Id) -> Called {
        self.tick.read();
        self.now().map(|client| client.called(Some(space))).unwrap_or_default()
    }

    /// Does something that shows by itself, or shows that it is waiting.
    pub fn act(&self, action: Action) {
        if matches!(action, Action::MessageSend { .. }) {
            crate::hearing::Sounds::sent(*self);
        }
        if let Some(client) = self.now() && client.act(action).is_err() {
            self.say_bad("This device has no room left to keep it.");
        }
    }

    /// Does something and says why if it can't be done. True if it was.
    pub async fn settle(&self, action: Action) -> bool {
        let Some(client) = self.now() else { return false };
        match client.settle_saying(action).await {
            Ok(()) => true,
            Err((code, word)) => {
                self.say_bad(words::refused(code, word.as_deref()));
                false
            }
        }
    }

    /// How messages sound here was changed: the server has to hear whether this device wants to be told.
    pub fn notify_again(mut self) {
        self.sounds += 1;
    }

    pub fn go(mut self, at: At) {
        if *self.at.peek() != at {
            if let At::Space(space, Some(channel)) = at {
                self.remember(space, channel);
            }
            page::call("go", &[json!(at.path()), json!(false)]);
            self.at.set(at);
        }
    }

    /// The same in place of where they are, so that going back doesn't lead through it.
    pub fn turn(mut self, at: At) {
        if *self.at.peek() != at {
            page::call("go", &[json!(at.path()), json!(true)]);
            self.at.set(at);
        }
    }

    /// Waits for something that was just made. It is there once the server's news of it has come.
    pub async fn when_there<T>(&self, there: impl Fn() -> Option<T>) -> Option<T> {
        let mut changed = self.now()?.changed();
        let come = async { while there().is_none() && changed.changed().await.is_ok() {} };
        purrlor_core::within(std::time::Duration::from_secs(10), come).await;
        there()
    }

    /// Goes to something that was just made.
    pub async fn go_when_there(&self, space: Id, channel: Option<Id>) {
        let there = || match channel {
            Some(channel) => self.channels(space).iter().any(|badge| badge.channel.id == channel),
            None => self.place(space).is_some(),
        };
        if self.when_there(|| there().then_some(())).await.is_some() {
            if channel.is_none() && crate::news::fresh(*self, space) {
                return self.go(At::News(space));
            }
            let channel = channel.or_else(|| if *self.narrow.peek() { None } else { self.last_in(space) });
            self.go(At::Space(space, channel));
        }
    }

    /// Goes there without a step for the back button.
    pub fn move_to(mut self, at: At) {
        page::call("go", &[json!(at.path()), json!(true)]);
        self.at.set(at);
    }

    /// Back to where they came from, or there if they came from nowhere in the app.
    pub fn back(&self, otherwise: At) {
        page::call("back", &[json!(otherwise.path())]);
    }

    fn remember(&self, space: Id, channel: Id) {
        if let Some(client) = self.now() {
            // What they come back to is a Space, and the DMs keep their own.
            let _ = client.store(|store| {
                let last = if store.dm(space)?.is_some() { "last dm" } else { "last" };
                store.set_note(&format!("last {space}"), &channel.to_string())?;
                store.set_note(last, &space.to_string())
            });
        }
    }

    /// What waits for them personally: what is unread in a DM, and mentions everywhere else. It is the number on the
    /// icon of an installed app.
    #[cfg(any(feature = "desktop", target_family = "wasm"))]
    pub fn waiting(&self) -> i64 {
        let counts = self.look(|store| store.unread());
        let dms: Vec<_> = self.look(|store| store.dms()).into_iter().map(|(space, _)| space.id).collect();
        counts.into_iter().map(|(space, (unread, mentions))| if dms.contains(&space) { unread } else { mentions }).sum()
    }

    pub fn note(&self, name: &str) -> Option<String> {
        self.now().and_then(|client| client.store(|store| store.note(name)).ok().flatten())
    }

    pub fn set_note(&self, name: &str, text: &str) {
        if let Some(client) = self.now() {
            if !name.starts_with("draft") {
                host::soon();
            }
            client.set_note(name, text);
        }
    }

    /// The channel someone was in last in a Space, or its first.
    pub fn last_in(&self, space: Id) -> Option<Id> {
        let channels = self.channels(space);
        let texts = || channels.iter().map(|badge| &badge.channel).filter(|channel| channel.kind == Kind::Text);
        let last = self.note(&format!("last {space}")).and_then(|id| id.parse().ok());
        last.filter(|last| texts().any(|channel| channel.id == *last)).or_else(|| texts().next().map(|channel| channel.id))
    }

    /// To a Space: straight to a channel, or on a phone to the list of them.
    pub fn go_to(&self, space: Id) {
        // News they haven't seen comes first, and once.
        if crate::news::fresh(*self, space) {
            return self.go(At::News(space));
        }
        let channel = if *self.narrow.peek() { None } else { self.last_in(space) };
        self.go(At::Space(space, channel));
    }

    pub fn show(mut self, open: Open) {
        self.open.set(Some(open));
    }

    pub fn close(mut self) {
        self.open.set(None);
    }

    pub fn say(self, text: impl Into<String>) {
        self.tell(text.into(), false);
    }

    pub fn say_bad(self, text: impl Into<String>) {
        self.tell(text.into(), true);
    }

    fn tell(mut self, text: String, bad: bool) {
        let id = self.notes.peek().last().map_or(0, |note| note.id + 1);
        self.notes.write().push(Note { id, text, bad });
        dioxus::core::spawn_forever(async move {
            purrlor_core::sleep(std::time::Duration::from_secs(if bad { 7 } else { 4 })).await;
            self.notes.write().retain(|note| note.id != id);
        });
    }

    /// Copies the link to a place in the app, or hands it to what the phone shares with. True if that was done.
    pub async fn hand_on(self, place: &At, title: &str) -> bool {
        let url = format!("{}{}", host::origin(), place.path());
        let news = page::Listening::new("handOn", &json!({ "url": url, "title": title }).to_string()).next().await.unwrap_or_default();
        if news["copied"] == true {
            self.say("Copied.");
        } else if news["shared"] != true {
            self.say_bad(format!("The link couldn't be copied. It is {url}"));
            return false;
        }
        true
    }

    /// A request about the account. If the server wants to know it's really them, they are asked, and it is
    /// tried once more. `None` if it failed, which has been said.
    pub async fn ask(mut self, method: &str, path: &str, body: Option<Value>) -> Option<Value> {
        let mut answer = host::request(method, path, body.clone()).await;
        if matches!(&answer, Err(Failure { code: Code::StepUp, .. })) {
            let (yes, sure) = oneshot::channel();
            self.confirming.set(Some(Rc::new(std::cell::Cell::new(Some(yes)))));
            let sure = sure.await.unwrap_or(false);
            self.confirming.set(None);
            if !sure {
                return None;
            }
            answer = host::request(method, path, body).await;
        }
        answer.map_err(|failure| self.say_bad(words::failure(&failure))).ok()
    }
}

/// Whether to offer something. The server always checks again.
pub fn may(place: &Place, permission: Permission, channel: Option<&Channel>) -> bool {
    place.can(permission, channel, now())
}
