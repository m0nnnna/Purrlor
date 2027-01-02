//! What is on the screen, and what a key does. Nothing here draws or touches the terminal: see `draw` and `main`.
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use purrlor_core::{Badge, Called, Client, Place, Shown, Status, now, protocol::{Account, Action, Answer, Code, Dm, File, Id, Kind, Level, Member, Message, Permission, Query}, text};
use ratatui::layout::{Position, Rect};
use tokio::sync::{mpsc, watch};

use crate::{cats, lines::is_closed, session::{self, Folder, In, Session}, typing::Typing, words};

/// This many messages are on the page to begin with, and come with each step back.
const PAGE: usize = 150;
/// Whoever hasn't pressed a key for this long isn't there.
const IDLE: Duration = Duration::from_secs(5 * 60);
/// How long something said at the bottom stays.
const SAID: Duration = Duration::from_secs(8);
/// What `1` to `6` react with.
pub const QUICK: [&str; 6] = ["👍", "❤️", "😂", "🐾", "😮", "😢"];
pub const HELP: &str = "/me /react /reply /open /purr · /dm name · /join link · /unlock · /quit · ↑ picks a message · Ctrl+K jumps · Tab next channel · Alt+1-9 Spaces";

/// What only the terminal can do.
#[derive(Debug, Clone, PartialEq)]
pub enum Do {
    Bell,
    Copy(String),
    /// A file or an address, with whatever the system opens it with.
    Open(String),
}

/// What came of something that took a while.
enum Told {
    SignedIn(Result<In, String>),
    Fetched(Result<(PathBuf, bool), String>),
    Say(String),
    Go(Going),
}

/// Where to go as soon as it is there.
#[derive(Clone, Copy)]
enum Going {
    Space(Id),
    /// The DM with this person.
    Person(Id),
}

/// The screen before anyone is signed in: a server, a name and a password, then a code if the account has one.
pub struct SignIn {
    pub fields: [Typing; 3],
    pub code: Typing,
    /// The field one types in.
    pub at: usize,
    pub second: Option<(String, String)>,
    pub busy: bool,
    pub wrong: String,
}

impl SignIn {
    fn new(server: &str) -> Self {
        Self { fields: [Typing::with(server), Typing::default(), Typing::default()], code: Typing::default(), at: 1, second: None, busy: false, wrong: String::new() }
    }

    fn field(&mut self) -> &mut Typing {
        if self.second.is_some() { &mut self.code } else { &mut self.fields[self.at] }
    }
}

/// A window over the chat that takes the keys.
pub enum Asks {
    Jump { typed: Typing, at: usize },
    React { message: Id, typed: Typing },
    /// The recovery key.
    Words(Typing),
}

/// A Space in the list, or the DMs, which come first.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub space: Option<Id>,
    pub name: String,
    pub unread: bool,
    pub mentions: i64,
}

/// A channel or a DM in the list.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub space: Id,
    pub channel: Id,
    pub name: String,
    pub kind: Kind,
    pub dm: bool,
    /// Of what they want to hear about.
    pub unread: bool,
    pub mentions: i64,
    /// Who is in the call there.
    pub faces: Vec<String>,
}

impl Row {
    pub fn mark(&self) -> &'static str {
        match self.kind {
            Kind::Voice => "🔊 ",
            _ if self.dm => "@",
            _ => "#",
        }
    }
}

/// What is known of the channel on the screen.
#[derive(Default)]
pub struct Here {
    pub name: String,
    pub topic: String,
    pub dm: Option<Dm>,
    pub place: Option<Place>,
    pub nsfw: bool,
    pub may_send: bool,
    pub messages: Vec<Shown>,
    pub members: Vec<Member>,
    /// Nothing comes before the first of them.
    pub start: bool,
}

/// What of the screen can be clicked.
#[derive(Clone, Copy, PartialEq)]
pub enum Spot {
    Group(Option<Id>),
    Row(Id, Id),
    Message(Id),
}

struct Ears {
    status: watch::Receiver<Status>,
    changed: watch::Receiver<u64>,
    around: watch::Receiver<u64>,
}

pub struct App {
    folder: Folder,
    downloads: PathBuf,
    pub compact: bool,
    bell: bool,
    pub session: Option<Session>,
    client: Option<Arc<Client>>,
    ears: Option<Ears>,
    tell: mpsc::UnboundedSender<Told>,
    told: mpsc::UnboundedReceiver<Told>,

    pub sign_in: SignIn,
    pub asks: Option<Asks>,
    pub me: Option<Account>,
    pub groups: Vec<Group>,
    /// The Space on the screen, or the DMs.
    pub group: Option<Id>,
    pub rows: Vec<Row>,
    /// The channel on the screen, and the Space it is in.
    pub open: Option<(Id, Id)>,
    pub here: Here,
    /// What people are called in the Space on the screen, and where there is none.
    called: Called,
    everywhere: Called,
    /// What those were made of: the Space, and how often its people and anyone's name had changed.
    made_of: Option<(Option<Id>, u64, u64)>,
    pub blocked: BTreeSet<String>,
    pub covered: BTreeSet<Id>,
    most: usize,
    /// Read up to here when the channel was opened.
    pub line: Option<i64>,
    /// How many lines are below the page.
    pub scroll: usize,
    /// The last message that was drawn, and how far one can scroll. `draw` says.
    pub last: Option<Id>,
    pub most_scroll: usize,
    pub page: usize,

    pub typed: Typing,
    /// What was begun elsewhere, by channel.
    drafts: HashMap<Id, Typing>,
    pub picked: Option<Id>,
    pub replying: Option<Id>,
    pub editing: Option<Id>,
    /// `d` was pressed once on this one.
    sure: Option<Id>,
    /// Which of a message's files was opened last.
    opened: Option<(Id, usize)>,
    said: Option<(String, Instant)>,
    going: Option<Going>,
    /// A channel was opened, or they went somewhere without one.
    landed: bool,

    touched: Instant,
    focused: bool,
    pub spots: Vec<(Rect, Spot)>,
    pub todo: Vec<Do>,
    pub over: bool,
}

pub struct Flags {
    pub compact: bool,
    pub bell: bool,
    /// What the sign-in screen suggests.
    pub server: String,
    /// Where files go that aren't opened right away.
    pub downloads: PathBuf,
}

impl App {
    pub fn new(folder: Folder, flags: Flags) -> Self {
        let (tell, told) = mpsc::unbounded_channel();
        let mut app = Self {
            session: folder.session(), folder, downloads: flags.downloads, compact: flags.compact, bell: flags.bell, client: None, ears: None, tell, told,
            sign_in: SignIn::new(&flags.server), asks: None, me: None, groups: Vec::new(), group: None, rows: Vec::new(), open: None, here: Here::default(), called: Called::default(), everywhere: Called::default(), made_of: None, blocked: BTreeSet::new(), covered: BTreeSet::new(),
            most: PAGE, line: None, scroll: 0, last: None, most_scroll: 0, page: 10,
            typed: Typing::default(), drafts: HashMap::new(), picked: None, replying: None, editing: None, sure: None, opened: None, said: None, going: None, landed: false,
            touched: Instant::now(), focused: true, spots: Vec::new(), todo: Vec::new(), over: false,
        };
        if let Some(session) = app.session.clone() {
            app.start(&session);
        }
        app
    }

    fn start(&mut self, session: &Session) {
        match self.folder.start(session) {
            Ok(client) => {
                self.ears = Some(Ears { status: client.status(), changed: client.changed(), around: client.around() });
                let note = |name: &str| client.store(|store| store.note(name)).ok().flatten();
                self.group = note("tui group").and_then(|text| text.parse().ok());
                self.client = Some(Arc::new(client));
                self.refresh();
                self.settle_in();
            }
            Err(why) => self.sign_in.wrong = why,
        }
    }

    pub fn status(&self) -> Option<Status> {
        self.client.as_ref().map(|client| *client.status().borrow())
    }

    /// The server's name, which ends the names of everyone here.
    pub fn home(&self) -> &str {
        self.me.as_ref().and_then(|me| me.name.split_once(':')).map_or("", |(_, home)| home)
    }

    pub fn is_idle(&self) -> bool {
        self.touched.elapsed() >= IDLE
    }

    fn is_there(&self) -> bool {
        self.focused && !self.is_idle()
    }

    pub fn said(&self) -> Option<&str> {
        self.said.as_ref().filter(|(_, at)| at.elapsed() < SAID).map(|(text, _)| text.as_str())
    }

    fn say(&mut self, text: impl Into<String>) {
        self.said = Some((text.into(), Instant::now()));
    }

    // --- What happens.

    /// Waits for news from the server, or for something that was begun, and takes it in. Nothing is lost if it is
    /// dropped while it waits.
    pub async fn wait(&mut self) {
        enum Heard {
            Told(Option<Told>),
            Changed,
            Around,
        }
        let heard = match &mut self.ears {
            None => Heard::Told(self.told.recv().await),
            Some(Ears { status, changed, around }) => tokio::select! {
                told = self.told.recv() => Heard::Told(told),
                _ = status.changed() => Heard::Changed,
                _ = changed.changed() => Heard::Changed,
                _ = around.changed() => Heard::Around,
            },
        };
        match heard {
            Heard::Told(told) => if let Some(told) = told { self.take(told) },
            Heard::Changed => {
                self.refresh();
                self.settle_in();
            }
            // Drawn again is all it takes.
            Heard::Around => {}
        }
    }

    fn take(&mut self, told: Told) {
        match told {
            Told::SignedIn(found) => {
                self.sign_in.busy = false;
                match found {
                    Err(why) => {
                        self.sign_in.wrong = why;
                        self.sign_in.code.take();
                    }
                    Ok(In::Second { origin, ticket }) => self.sign_in.second = Some((origin, ticket)),
                    Ok(In::Done(session)) => {
                        // What was here of someone else isn't theirs.
                        self.folder.forget();
                        if self.folder.keep(&session).is_err() {
                            self.say("This device can't keep the sign-in: you'll be asked again next time.");
                        }
                        self.sign_in = SignIn::new(&session.origin);
                        self.start(&session);
                        self.session = Some(session);
                    }
                }
            }
            Told::Fetched(Ok((path, true))) => self.todo.push(Do::Open(path.display().to_string())),
            Told::Fetched(Ok((path, false))) => self.say(format!("Saved as {}", path.display())),
            Told::Fetched(Err(why)) | Told::Say(why) => self.say(why),
            Told::Go(to) => {
                self.going = Some(to);
                self.refresh();
            }
        }
    }

    /// Now and then, for what only time changes.
    pub fn tick(&mut self) {
        self.attend();
        if self.said.as_ref().is_some_and(|(_, at)| at.elapsed() >= SAID) {
            self.said = None;
        }
    }

    /// Says whether someone is here to read, and what.
    fn attend(&self) {
        if let Some(client) = &self.client {
            client.attend(self.is_there(), false, self.bell, self.open.map(|(_, channel)| channel));
        }
    }

    /// Reads what is on the screen again.
    fn refresh(&mut self) {
        let Some(client) = self.client.clone() else { return };
        if self.status() == Some(Status::Stopped(Code::SignedOut)) {
            return self.signed_out("You were signed out. Sign in again to go on.");
        }
        self.me = client.account().ok().flatten();
        let me = self.me.as_ref().map_or(Id(Default::default()), |me| me.id);
        self.name_people(&client);
        self.blocked = client.blocked().unwrap_or_default().into_iter().map(|person| person.name).collect();
        self.covered = client.store(|store| store.nsfw_mine()).unwrap_or_default().into_iter().collect();
        let unread = client.store(|store| store.unread()).unwrap_or_default();
        let dms = client.store(|store| store.listed_dms()).unwrap_or_default();
        let wanted = |space: Id| unread.get(&space).copied().unwrap_or_default();
        let written: i64 = dms.iter().map(|(space, _)| wanted(space.id).0).sum();
        self.groups = vec![Group { space: None, name: "Direct".into(), unread: written > 0, mentions: written }];
        self.groups.extend(client.spaces().unwrap_or_default().into_iter().map(|space| Group { space: Some(space.id), unread: wanted(space.id).0 > 0, mentions: wanted(space.id).1, name: words::clean(&space.name) }));
        // They may have left, or been put out.
        if !self.groups.iter().any(|group| group.space == self.group) {
            self.group = None;
        }
        let row = |space: Id, badge: Badge, name: String, dm: bool| Row {
            space, channel: badge.channel.id, name, kind: badge.channel.kind, dm,
            unread: badge.counts.unread > 0 && badge.level != Level::Nothing,
            mentions: if badge.level == Level::Nothing { 0 } else if dm { badge.counts.unread } else { badge.counts.mentions }, faces: Vec::new(),
        };
        self.rows = match self.group {
            None => dms.into_iter().map(|(space, badge)| { let name = words::title(&space, me, &self.everywhere); row(space.id, badge, name, true) }).collect(),
            Some(space) => {
                let calls = client.store(|store| store.calls(space)).unwrap_or_default();
                let called = if calls.is_empty() { Called::default() } else { client.called(Some(space)) };
                client.channels(space).unwrap_or_default().into_iter().map(|badge| {
                    let name = words::clean(&badge.channel.name);
                    let faces = calls.iter().filter(|person| person.channel == badge.channel.id).map(|person| words::clean(&called.name(&person.name))).collect();
                    Row { faces, ..row(space, badge, name, false) }
                }).collect()
            }
        };
        self.look(&client, me);
        self.arrive(&client, me);
        for notice in client.notices() {
            if let Some(message) = notice.message {
                client.shown(message);
            }
            if !notice.quiet {
                self.todo.push(Do::Bell);
                self.say(words::clean(&format!("{}: {}", notice.title, notice.body)));
            }
        }
    }

    /// Works out what people are called, if something about that is new.
    fn name_people(&mut self, client: &Client) {
        let changed = client.faces();
        client.learn(changed.iter().map(String::as_str), true);
        let people = client.store(|store| store.dm_people()).unwrap_or_default();
        client.learn(people.iter().map(|person| person.name.as_str()), false);
        let space = self.open.map(|(space, _)| space);
        let made_of = Some((space, space.map_or(people.len() as u64, |space| client.members_changed(space)), client.named()));
        if self.made_of != made_of {
            self.made_of = made_of;
            self.everywhere = client.called(None);
            self.called = space.map_or_else(|| self.everywhere.clone(), |space| client.called(Some(space)));
        }
    }

    /// The channel on the screen.
    fn look(&mut self, client: &Client, me: Id) {
        let Some((space, channel)) = self.open else {
            self.here = Here::default();
            return;
        };
        let badge = client.channels(space).unwrap_or_default().into_iter().find(|badge| badge.channel.id == channel);
        let (Some(badge), Ok(Some(place))) = (badge, client.place(space)) else {
            self.open = None;
            self.here = Here::default();
            return;
        };
        let held = client.store(|store| store.held(channel)).ok().flatten().unwrap_or_default();
        let dm = place.space.dm.clone();
        self.here = Here {
            name: if dm.is_some() { words::title(&place.space, me, &self.everywhere) } else { words::clean(&badge.channel.name) },
            topic: words::clean(&badge.channel.topic),
            nsfw: badge.channel.nsfw && client.store(|store| store.note(&door(channel))).ok().flatten().is_none(),
            may_send: place.can(Permission::MessageSend, Some(&badge.channel), now()),
            messages: client.messages(channel, None, self.most).unwrap_or_default(),
            members: if dm.is_some() { Vec::new() } else { client.members(space) },
            start: held.start,
            dm,
            place: Some(place),
        };
        // Whoever wrote here may have left, and then nothing else says what they are called.
        client.learn(self.here.messages.iter().map(|shown| shown.message.by.as_str()), false);
        let held = |id: &Id| self.here.messages.iter().any(|shown| shown.message.id == *id);
        self.picked = self.picked.filter(held);
        // Read is what someone had in front of them.
        if self.is_there() && self.scroll == 0 && !self.here.nsfw && badge.counts.unread > 0 {
            let _ = client.act(Action::Read { space, channel, n: badge.counts.last });
        }
    }

    /// Goes where something that was begun leads, once that is there.
    fn arrive(&mut self, client: &Client, me: Id) {
        let found = match self.going {
            None => return,
            Some(Going::Space(space)) => self.groups.iter().any(|group| group.space == Some(space)).then_some((Some(space), None)),
            Some(Going::Person(person)) => dm_with(client, person, me).map(|there| (None, Some(there))),
        };
        if let Some((group, there)) = found {
            (self.going, self.said) = (None, None);
            match there {
                Some((space, channel)) => self.go_to(group, space, channel),
                None => self.go_group(group),
            }
        }
    }

    /// Opens something as soon as there is anything: right after signing in nothing has come yet.
    fn settle_in(&mut self) {
        if self.open.is_some() {
            return;
        }
        if !self.landed && self.group.is_none() && self.rows.is_empty() && let Some(first) = self.groups.get(1) {
            self.group = first.space;
            self.refresh();
        }
        if self.rows.iter().any(|row| row.kind == Kind::Text) {
            self.landed = true;
            self.land();
        }
    }

    fn signed_out(&mut self, why: &str) {
        if let Some(client) = self.client.take() {
            let _ = client.store(purrlor_core::Store::erase);
        }
        self.ears = None;
        self.folder.forget();
        let origin = self.session.take().map(|session| session.origin).unwrap_or_default();
        self.sign_in = SignIn { wrong: why.into(), ..SignIn::new(&origin) };
        (self.asks, self.me, self.open, self.group, self.here) = (None, None, None, None, Here::default());
        (self.typed, self.picked, self.replying, self.editing, self.going, self.landed) = (Typing::default(), None, None, None, None, false);
        self.groups.clear();
        self.rows.clear();
        self.drafts.clear();
    }

    // --- Going about.

    fn go_group(&mut self, group: Option<Id>) {
        self.set_group(group);
        self.land();
    }

    /// Straight to one channel, past whichever would open in its Space.
    fn go_to(&mut self, group: Option<Id>, space: Id, channel: Id) {
        if self.group != group {
            self.leave();
            self.set_group(group);
        }
        self.go(space, channel);
    }

    fn set_group(&mut self, group: Option<Id>) {
        self.group = group;
        self.landed = true;
        if let Some(client) = &self.client {
            client.set_note("tui group", &group.map(|space| space.to_string()).unwrap_or_default());
        }
        self.refresh();
    }

    /// Opens the channel one was in last time, or the first.
    fn land(&mut self) {
        let Some(client) = &self.client else { return };
        let last: Option<Id> = client.store(|store| store.note(&at(self.group))).ok().flatten().and_then(|text| text.parse().ok());
        let open = |row: &&Row| row.kind != Kind::Category;
        let to = self.rows.iter().find(|row| Some(row.channel) == last).or_else(|| self.rows.iter().filter(open).find(|row| row.kind == Kind::Text)).map(|row| (row.space, row.channel));
        match to {
            Some((space, channel)) => self.go(space, channel),
            None => self.leave(),
        }
    }

    fn leave(&mut self) {
        let Some((space, channel)) = self.open.take() else { return };
        if let Some(client) = &self.client {
            client.write(space, channel, false);
            let _ = client.close_channel(channel);
        }
        let typed = std::mem::take(&mut self.typed);
        if self.editing.take().is_none() && !typed.is_empty() {
            self.drafts.insert(channel, typed);
        }
        (self.here, self.picked, self.replying, self.sure, self.last) = (Here::default(), None, None, None, None);
        (self.scroll, self.most, self.line) = (0, PAGE, None);
    }

    fn go(&mut self, space: Id, channel: Id) {
        if self.open == Some((space, channel)) {
            return;
        }
        self.leave();
        let Some(client) = self.client.clone() else { return };
        self.open = Some((space, channel));
        self.typed = self.drafts.remove(&channel).unwrap_or_default();
        let counts = client.channels(space).unwrap_or_default().into_iter().find(|badge| badge.channel.id == channel).map(|badge| badge.counts).unwrap_or_default();
        self.line = (counts.unread > 0).then_some(counts.read);
        client.set_note(&at(self.group), &channel.to_string());
        // So that nobody is told of what they are about to read.
        self.attend();
        if client.open(space, channel).is_err() {
            self.say("This device has no room left to keep it.");
        }
        self.refresh();
    }

    fn step_group(&mut self, by: isize) {
        let at = self.groups.iter().position(|group| group.space == self.group).unwrap_or(0);
        if let Some(group) = self.groups.get(around(at, by, self.groups.len())) {
            self.go_group(group.space);
        }
    }

    fn step_row(&mut self, by: isize) {
        let all: Vec<(Id, Id)> = self.rows.iter().filter(|row| row.kind != Kind::Category).map(|row| (row.space, row.channel)).collect();
        let to = match self.open.and_then(|open| all.iter().position(|row| *row == open)) {
            Some(at) => around(at, by, all.len()),
            None => 0,
        };
        if let Some((space, channel)) = all.get(to) {
            self.go(*space, *channel);
        }
    }

    /// Everywhere one can jump to that fits what was typed, best first: where, and what it is called.
    pub fn jumps(&self, typed: &str) -> Vec<(Option<Id>, Id, Id, String)> {
        let Some(client) = &self.client else { return Vec::new() };
        let me = self.me.as_ref().map_or(Id(Default::default()), |me| me.id);
        let mut all: Vec<(Option<Id>, Id, Id, String, String)> = client.store(|store| store.dms()).unwrap_or_default().into_iter().map(|(space, badge)| {
            let name = words::title(&space, me, &self.everywhere);
            (None, space.id, badge.channel.id, name.clone(), format!("@{name}"))
        }).collect();
        for space in client.spaces().unwrap_or_default() {
            all.extend(client.channels(space.id).unwrap_or_default().into_iter().filter(|badge| badge.channel.kind != Kind::Category).map(|badge| {
                let name = words::clean(&badge.channel.name);
                (Some(space.id), space.id, badge.channel.id, name.clone(), format!("#{name}  {}", words::clean(&space.name)))
            }));
        }
        let mut found: Vec<_> = all.into_iter().filter_map(|(group, space, channel, name, shown)| words::fits(&name, typed).map(|cost| (cost, (group, space, channel, shown)))).collect();
        if !typed.is_empty() {
            found.sort_by_key(|(cost, _)| *cost);
        }
        found.into_iter().map(|(_, one)| one).collect()
    }

    /// Shows what comes before, by this many lines.
    fn back(&mut self, by: usize) {
        if self.scroll + by > self.most_scroll {
            // What is stored first, then what the server has.
            if self.here.messages.len() >= self.most {
                self.most += PAGE;
                self.refresh();
            } else if let (Some(client), Some((space, channel))) = (&self.client, self.open) && client.older(space, channel).is_ok_and(|asked| asked) {
                self.most += PAGE;
            }
        }
        self.scroll = (self.scroll + by).min(self.most_scroll);
    }

    fn forth(&mut self, by: usize) {
        let was = self.scroll;
        self.scroll = self.scroll.saturating_sub(by);
        if was > 0 && self.scroll == 0 {
            self.refresh();
        }
    }

    // --- Keys.

    pub fn event(&mut self, event: Event) {
        if !matches!(event, Event::FocusLost | Event::Resize(..)) {
            let away = !self.is_there();
            self.touched = Instant::now();
            self.focused = true;
            if away {
                self.attend();
                if let Some(client) = &self.client {
                    client.hurry();
                }
                self.refresh();
            }
        }
        match event {
            Event::Key(key) if key.kind != KeyEventKind::Release => self.key(key),
            Event::Paste(text) => self.paste(&text),
            Event::Mouse(mouse) => self.mouse(mouse),
            Event::FocusLost => {
                self.focused = false;
                self.attend();
            }
            _ => {}
        }
    }

    fn paste(&mut self, text: &str) {
        match &mut self.asks {
            _ if self.client.is_none() => self.sign_in.field().put(&text.replace(['\n', '\r'], "")),
            Some(Asks::Jump { typed, .. } | Asks::React { typed, .. } | Asks::Words(typed)) => typed.put(&text.replace(['\n', '\r'], " ")),
            None => {
                self.picked = None;
                self.typed.put(text);
                self.write();
            }
        }
    }

    fn mouse(&mut self, mouse: MouseEvent) {
        if self.client.is_none() || self.asks.is_some() {
            return;
        }
        match mouse.kind {
            MouseEventKind::ScrollUp => self.back(3),
            MouseEventKind::ScrollDown => self.forth(3),
            MouseEventKind::Down(MouseButton::Left) => {
                let spot = self.spots.iter().find(|(area, _)| area.contains(Position::new(mouse.column, mouse.row))).map(|(_, spot)| *spot);
                match spot {
                    Some(Spot::Group(space)) => self.go_group(space),
                    Some(Spot::Row(space, channel)) => self.go(space, channel),
                    Some(Spot::Message(id)) => self.picked = (self.picked != Some(id)).then_some(id),
                    None => {}
                }
            }
            _ => {}
        }
    }

    fn key(&mut self, key: KeyEvent) {
        let (control, alt) = (key.modifiers.contains(KeyModifiers::CONTROL), key.modifiers.contains(KeyModifiers::ALT));
        if control && key.code == KeyCode::Char('c') {
            self.over = true;
            return;
        }
        if self.client.is_none() {
            return self.key_sign_in(key);
        }
        if self.asks.is_some() {
            return self.key_asks(key);
        }
        if key.code != KeyCode::Char('d') {
            self.sure = None;
        }
        // It makes room for what can be done with a message.
        if matches!(key.code, KeyCode::Up | KeyCode::Down | KeyCode::Esc) {
            self.said = None;
        }
        match key.code {
            KeyCode::Char('k') if control => self.asks = Some(Asks::Jump { typed: Typing::default(), at: 0 }),
            KeyCode::Char('n') if control => self.step_group(1),
            KeyCode::Char('p') if control => self.step_group(-1),
            KeyCode::Down if control => self.step_group(1),
            KeyCode::Up if control => self.step_group(-1),
            KeyCode::Right if alt => self.step_group(1),
            KeyCode::Left if alt => self.step_group(-1),
            KeyCode::Down if alt => self.step_row(1),
            KeyCode::Up if alt => self.step_row(-1),
            KeyCode::Char(digit @ '1'..='9') if alt => if let Some(group) = self.groups.get(digit as usize - '1' as usize) { self.go_group(group.space) },
            KeyCode::Char('o') if alt => self.open_file(),
            KeyCode::Tab => self.step_row(1),
            KeyCode::BackTab => self.step_row(-1),
            KeyCode::PageUp => self.back(self.page.max(2) - 1),
            KeyCode::PageDown => self.forth(self.page.max(2) - 1),
            _ if self.here.nsfw => if let (KeyCode::Enter, Some((_, channel)), Some(client)) = (key.code, self.open, &self.client) {
                client.set_note(&door(channel), "yes");
                self.refresh();
            },
            KeyCode::Up if !alt && !control => self.pick(-1),
            KeyCode::Down if !alt && !control => self.pick(1),
            KeyCode::Enter if alt || key.modifiers.contains(KeyModifiers::SHIFT) => self.typed.put("\n"),
            KeyCode::Char('j') if control => self.typed.put("\n"),
            KeyCode::Esc => self.back_out(),
            _ if self.picked.is_some() && !control && !alt && self.key_picked(key) => {}
            KeyCode::Enter => self.send(),
            _ => if self.typed.key(key) {
                self.picked = None;
                self.write();
            }
        }
    }

    fn key_sign_in(&mut self, key: KeyEvent) {
        let sign_in = &mut self.sign_in;
        if sign_in.busy {
            return;
        }
        match key.code {
            KeyCode::Tab | KeyCode::Down if sign_in.second.is_none() => sign_in.at = (sign_in.at + 1) % 3,
            KeyCode::BackTab | KeyCode::Up if sign_in.second.is_none() => sign_in.at = (sign_in.at + 2) % 3,
            KeyCode::Esc if sign_in.second.is_some() => {
                sign_in.second = None;
                sign_in.code.take();
                sign_in.wrong.clear();
            }
            KeyCode::Esc => self.over = true,
            KeyCode::Enter => {
                if sign_in.second.is_none() && let Some(empty) = sign_in.fields.iter().position(Typing::is_empty) {
                    sign_in.at = empty;
                    return;
                }
                sign_in.busy = true;
                sign_in.wrong.clear();
                let [server, name, password] = sign_in.fields.each_ref().map(|field| field.text().to_owned());
                let (second, code, tell) = (sign_in.second.clone(), sign_in.code.text().to_owned(), self.tell.clone());
                tokio::spawn(async move {
                    let found = match second {
                        Some((origin, ticket)) => session::second(origin, &ticket, &code).await.map(In::Done),
                        None => session::sign_in(&server, name.trim(), &password).await,
                    };
                    let _ = tell.send(Told::SignedIn(found));
                });
            }
            _ => {
                sign_in.field().key(key);
            }
        }
    }

    fn key_asks(&mut self, key: KeyEvent) {
        let Some(asks) = &mut self.asks else { return };
        if key.code == KeyCode::Esc {
            self.asks = None;
            return;
        }
        match asks {
            Asks::Jump { typed, at } => match key.code {
                KeyCode::Up => *at = at.saturating_sub(1),
                KeyCode::Down => *at += 1,
                KeyCode::Enter => {
                    let (typed, at) = (typed.text().to_owned(), *at);
                    self.asks = None;
                    let all = self.jumps(&typed);
                    if let Some((group, space, channel, _)) = all.get(at.min(all.len().saturating_sub(1))).cloned() {
                        self.go_to(group, space, channel);
                    }
                }
                _ => if typed.key(key) { *at = 0 },
            },
            Asks::React { message, typed } => {
                let message = *message;
                let quick = match key.code {
                    KeyCode::Char(digit @ '1'..='6') if typed.is_empty() => Some(QUICK[digit as usize - '1' as usize].to_owned()),
                    KeyCode::Enter => Some(typed.text().trim().to_owned()),
                    _ => {
                        typed.key(key);
                        None
                    }
                };
                if let Some(what) = quick {
                    self.asks = None;
                    self.react(message, what);
                }
            }
            Asks::Words(typed) => {
                if key.code != KeyCode::Enter {
                    typed.key(key);
                    return;
                }
                let words = typed.take();
                self.asks = None;
                match self.client.as_ref().map(|client| client.recover(&words)) {
                    Some(Ok(true)) => self.say("Your messages are open on this device."),
                    Some(Ok(false)) => self.say("That isn't your recovery key. Check the words and their order."),
                    _ => self.say("This device has no room left to keep it."),
                }
            }
        }
    }

    fn back_out(&mut self) {
        if self.editing.take().is_some() {
            self.typed.take();
        } else if self.picked.take().is_none() && self.replying.take().is_none() {
            self.scroll = 0;
            self.refresh();
        }
    }

    /// The message before or after the one that is picked.
    fn pick(&mut self, by: isize) {
        let all = &self.here.messages;
        let at = self.picked.and_then(|id| all.iter().position(|shown| shown.message.id == id));
        self.picked = match at {
            None if by < 0 => all.last(),
            None => None,
            Some(0) if by < 0 => {
                let first = all.first().map(|shown| shown.message.id);
                self.back(1);
                self.picked = first;
                return;
            }
            Some(at) => all.get(at.saturating_add_signed(by)),
        }.map(|shown| shown.message.id);
    }

    fn message(&self, id: Id) -> Option<&Shown> {
        self.here.messages.iter().find(|shown| shown.message.id == id)
    }

    /// What a message is about, here or stored.
    pub fn about(&self, id: Id) -> Option<Message> {
        self.message(id).map(|shown| shown.message.clone()).or_else(|| self.client.as_ref()?.store(|store| store.message(id)).ok().flatten())
    }

    pub fn is_mine(&self, message: &Message) -> bool {
        self.me.as_ref().is_some_and(|me| me.name == message.by) && message.hook.is_none()
    }

    /// True if the key does something to the message that is picked. Any other begins a new one.
    fn key_picked(&mut self, key: KeyEvent) -> bool {
        let Some(shown) = self.picked.and_then(|id| self.message(id)).cloned() else { return false };
        let Shown { message, pending, failed, .. } = &shown;
        let id = message.id;
        // One that wasn't sent can only be sent again or dropped.
        if let (Some(_), Some(seq), Some(client)) = (failed, pending, self.client.clone()) {
            let done = match key.code {
                KeyCode::Char('s') => client.retry(*seq),
                KeyCode::Char('d') => client.drop_unsent(*seq),
                _ => return false,
            };
            if done.is_err() {
                self.say("This device has no room left to keep it.");
            }
            self.picked = None;
            return true;
        }
        if message.deleted || message.n == 0 {
            return false;
        }
        let mine = self.is_mine(message);
        match key.code {
            KeyCode::Char('r') | KeyCode::Enter => (self.replying, self.editing, self.picked) = (Some(id), None, None),
            KeyCode::Char('e' | '+') => self.asks = Some(Asks::React { message: id, typed: Typing::default() }),
            KeyCode::Char('i') if mine && message.marks.poll.is_none() && !is_closed(message) => {
                let emotes = self.open.and_then(|(space, _)| self.client.as_ref()?.emotes(space).ok()).unwrap_or_default();
                self.typed = Typing::with(text::without_emotes(&message.text, &emotes));
                (self.editing, self.replying, self.picked) = (Some(id), None, None);
            }
            KeyCode::Char('d') if mine || self.can(Permission::MessageDelete) => {
                if self.sure == Some(id) {
                    if let Some((space, channel)) = self.open {
                        self.settle(Action::MessageDelete { space, channel, message: id });
                    }
                    (self.sure, self.picked) = (None, None);
                } else {
                    self.sure = Some(id);
                    self.say("Press d again to delete it.");
                }
            }
            KeyCode::Char('i' | 'd') => self.say("It isn't yours."),
            KeyCode::Char('y') => {
                self.todo.push(Do::Copy(message.text.clone()));
                self.picked = None;
                self.say("Copied.");
            }
            KeyCode::Char('o') => self.open_file(),
            KeyCode::Char(digit @ '1'..='9') if message.marks.poll.is_some() => self.vote(message, digit as u32 - '1' as u32),
            _ => return false,
        }
        true
    }

    fn can(&self, what: Permission) -> bool {
        // The channel's own rules are the server's to check.
        self.here.place.as_ref().is_some_and(|place| place.can(what, None, now()))
    }

    fn vote(&mut self, message: &Message, option: u32) {
        let (Some(poll), Some((space, channel)), Some(me)) = (&message.marks.poll, self.open, &self.me) else { return };
        if poll.ended || poll.is_sealed() || option as usize >= poll.options.len() {
            return;
        }
        let mut chosen: Vec<u32> = (0..).zip(&poll.votes).filter(|(_, by)| by.contains(&me.name)).map(|(at, _)| at).collect();
        if let Some(at) = chosen.iter().position(|one| *one == option) {
            chosen.remove(at);
        } else if poll.most == 1 {
            chosen = vec![option];
        } else if chosen.len() < poll.most as usize {
            chosen.push(option);
        } else {
            return self.say(format!("At most {} of them.", poll.most));
        }
        chosen.sort_unstable();
        self.settle(Action::PollVote { space, channel, message: message.id, options: chosen });
    }

    // --- Doing things.

    /// Does something, and says why if it can't be done.
    fn settle(&self, action: Action) {
        let (Some(client), tell) = (self.client.clone(), self.tell.clone()) else { return };
        tokio::spawn(async move {
            if let Err((code, word)) = client.settle_saying(action).await {
                let _ = tell.send(Told::Say(word.map_or_else(|| words::why(code).into(), |word| format!("“{}” isn't allowed here.", words::clean(&word)))));
            }
        });
    }

    fn write(&self) {
        if let (Some(client), Some((space, channel))) = (&self.client, self.open) {
            client.write(space, channel, !self.typed.is_empty() && self.editing.is_none() && !self.typed.text().starts_with('/'));
        }
    }

    /// This device can't read or write DMs until it is let in.
    pub fn is_locked(&self) -> bool {
        self.client.as_ref().map(|client| client.privacy()).is_some_and(|privacy| privacy.known && !privacy.open)
    }

    /// What another device of theirs has to be told to let this one in.
    pub fn code(&self) -> Option<String> {
        self.client.as_ref()?.privacy().code
    }

    fn send(&mut self) {
        let text = self.typed.text().trim_end().to_owned();
        if text.trim().is_empty() {
            return;
        }
        if self.editing.is_none() && text.starts_with('/') && !text.starts_with("/me ") {
            if let Some(more) = text.strip_prefix("//") {
                return self.post(format!("/{more}"));
            }
            self.typed.take();
            return self.command(&text);
        }
        self.post(text);
    }

    /// Sends a text, or has it take the place of the one that is edited.
    fn post(&mut self, text: String) {
        let (Some(client), Some((space, channel))) = (self.client.clone(), self.open) else { return self.say("Open a channel first: Tab, or Ctrl+K.") };
        if self.here.dm.is_some() && self.is_locked() {
            return self.say("This device can't write in DMs yet: /unlock with your recovery key.");
        }
        if !self.here.may_send {
            return self.say("You can only read here.");
        }
        let roles = self.here.place.as_ref().map(|place| place.roles.iter().map(|role| role.name.as_str()).collect::<Vec<_>>()).unwrap_or_default();
        // The people as they are now, and not when the screen was last drawn.
        let text = if self.here.dm.is_some() { text } else {
            let (members, called) = (client.members(space), client.called(Some(space)));
            text::with_people(&text, members.iter().map(|member| (member.name.as_str(), member.nick.as_str())), &called, &roles)
        };
        let text = text::with_emotes(&text, &client.emotes(space).unwrap_or_default());
        let action = match self.editing {
            Some(message) => Action::MessageEdit { space, channel, message, text, secret: None },
            None => Action::MessageSend { space, channel, message: Id::new(), text, reply: self.replying, thread: None, poll: None, files: Vec::new(), secret: None, nsfw: false },
        };
        if client.act(action).is_err() {
            return self.say("This device has no room left to keep it.");
        }
        self.typed.take();
        self.write();
        (self.editing, self.replying, self.picked, self.scroll, self.line) = (None, None, None, 0, None);
        self.refresh();
    }

    fn react(&mut self, message: Id, what: String) {
        let (Some((space, channel)), Some(me)) = (self.open, &self.me) else { return };
        if what.is_empty() {
            return;
        }
        let there = self.message(message).is_some_and(|shown| shown.message.marks.reactions.iter().any(|reaction| reaction.what == what && reaction.by.contains(&me.name)));
        self.settle(Action::MessageReact { space, channel, message, what, on: !there });
        self.picked = None;
    }

    /// The message that is picked, or the last that fits.
    fn target(&self, fits: impl Fn(&Message) -> bool) -> Option<&Message> {
        let picked = self.picked.and_then(|id| self.message(id));
        picked.or_else(|| self.here.messages.iter().rev().find(|shown| shown.message.n > 0 && !shown.message.deleted && fits(&shown.message))).map(|shown| &shown.message)
    }

    /// Opens the next file of a message, or the link in it.
    fn open_file(&mut self) {
        let Some(message) = self.target(|message| !message.files.is_empty()).cloned() else { return self.say("There is nothing to open.") };
        if message.files.is_empty() {
            return match text::links(&message.text).into_iter().next() {
                Some(link) => self.todo.push(Do::Open(link)),
                None => self.say("There is nothing to open."),
            };
        }
        let at = self.opened.filter(|(id, _)| *id == message.id).map_or(0, |(_, at)| (at + 1) % message.files.len());
        self.opened = Some((message.id, at));
        self.say(format!("Fetching {}…", words::clean(&message.files[at].name)));
        self.fetch(message.files[at].clone());
    }

    fn fetch(&self, file: File) {
        let (Some(client), Some(session), tell) = (self.client.clone(), &self.session, self.tell.clone()) else { return };
        let (origin, downloads) = (session.origin.clone(), self.downloads.clone());
        tokio::spawn(async move {
            connected(&client).await;
            let found = match client.get(Query::Media { media: vec![file.media.clone()] }).await {
                Ok(Answer::Media { addresses, .. }) => match addresses.into_iter().find(|address| address.media == file.media) {
                    Some(address) => session::fetch(&origin, &address.query, &file, &downloads).await,
                    None => Err(words::why(Code::NotFound).into()),
                },
                Ok(_) => Err(words::why(Code::Unknown).into()),
                Err(code) => Err(words::why(code).into()),
            };
            let _ = tell.send(Told::Fetched(found));
        });
    }

    fn command(&mut self, text: &str) {
        let (name, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
        let rest = rest.trim();
        match name {
            "/quit" | "/q" => self.over = true,
            "/help" => self.said = Some((HELP.into(), Instant::now() + SAID)),
            "/me" => self.say("/me and what you do."),
            "/purr" => self.post(cats::any()),
            "/open" => self.open_file(),
            "/react" => match self.target(|_| true).map(|message| message.id) {
                Some(id) if !rest.is_empty() => self.react(id, rest.into()),
                _ => self.say("/react and an emoji, for the message that is picked or the last one."),
            },
            "/reply" => match self.target(|message| !self.is_mine(message)).map(|message| message.id) {
                Some(id) if !rest.is_empty() => {
                    self.replying = Some(id);
                    self.post(rest.into());
                }
                _ => self.say("/reply and a text, for the message that is picked or the last one."),
            },
            "/join" => self.join(rest),
            "/dm" => self.find(rest),
            "/unlock" if !self.is_locked() => self.say("This device can read your DMs already."),
            "/unlock" if rest == "ask" => match self.client.as_ref().map(|client| client.ask_devices()) {
                Some(Ok(())) => self.say("Open Purrlor on a device that can read your DMs, and let this one in."),
                _ => self.say("This device has no room left to keep it."),
            },
            "/unlock" => self.asks = Some(Asks::Words(Typing::default())),
            _ => self.say(format!("There is no {}. /help says what there is, and // sends a text that begins with /.", words::cut(name, 20))),
        }
    }

    fn join(&mut self, link: &str) {
        let origin = self.session.as_ref().map(|session| session.origin.clone()).unwrap_or_default();
        let (Some((invite, server)), Some(client), tell) = (invite_in(link, &origin), self.client.clone(), self.tell.clone()) else { return self.say("/join and an invite link.") };
        self.say("Looking it up…");
        tokio::spawn(async move {
            connected(&client).await;
            let found = match client.get(Query::Invite { invite, server: server.clone() }).await {
                Ok(Answer::Invite { space, .. }) => match client.settle(Action::SpaceJoin { space: space.id, invite: Some(invite), server }).await {
                    Ok(()) | Err(Code::Conflict) => Ok(space.id),
                    Err(code) => Err(code),
                },
                Ok(_) => Err(Code::Unknown),
                Err(code) => Err(code),
            };
            let _ = tell.send(match found {
                Ok(space) => Told::Go(Going::Space(space)),
                Err(Code::NotFound) => Told::Say("That invite doesn't work any more.".into()),
                Err(code) => Told::Say(words::why(code).into()),
            });
        });
    }

    /// Goes to the DM with someone, which is begun if there is none.
    fn find(&mut self, name: &str) {
        let name = name.trim_start_matches('@').to_lowercase();
        let (Some(client), Some(me), tell) = (self.client.clone(), self.me.clone(), self.tell.clone()) else { return };
        if name.is_empty() {
            return self.say("/dm and someone's name.");
        }
        let full = if name.contains(':') { format!("@{name}") } else { format!("@{name}:{}", self.home()) };
        tokio::spawn(async move {
            connected(&client).await;
            let found = match client.get(Query::Find { text: name.clone(), elsewhere: false }).await {
                Ok(Answer::Found { people }) => people.into_iter().find(|person| person.name.to_lowercase() == full).ok_or_else(|| format!("There is nobody called {}.", words::clean(&name))),
                Ok(_) => Err(words::why(Code::Unknown).into()),
                Err(code) => Err(words::why(code).into()),
            };
            let person = match found {
                Ok(person) => person.account,
                Err(why) => return drop(tell.send(Told::Say(why))),
            };
            if dm_with(&client, person, me.id).is_none() {
                let begun = client.settle(Action::DmStart { space: Id::new(), channel: Id::new(), people: vec![person] }).await;
                if let Err(code) = begun {
                    let why = if code == Code::NotFound { "They can't get direct messages yet." } else { words::why(code) };
                    return drop(tell.send(Told::Say(why.into())));
                }
            }
            let _ = tell.send(Told::Go(Going::Person(person)));
        });
    }

    // --- For drawing.

    /// What someone is called in the Space on the screen.
    pub fn called(&self, name: &str) -> String {
        words::clean(&self.called.name(name))
    }

    /// Who is typing here.
    pub fn writers(&self) -> Vec<String> {
        let (Some(client), Some((_, channel))) = (&self.client, self.open) else { return Vec::new() };
        client.writers(channel).into_iter().filter(|writer| !self.blocked.contains(&writer.name)).map(|writer| self.called(&writer.name)).collect()
    }

    /// How many of this Space are there now, if the server says.
    pub fn there(&self) -> usize {
        let people: BTreeMap<String, _> = self.client.as_ref().map(|client| client.people().0).unwrap_or_default();
        self.here.members.iter().filter(|member| people.contains_key(&member.name)).count()
    }

    /// Ends the session, for `--logout`. False if the server couldn't be told.
    pub async fn log_out(folder: &Folder) -> Option<bool> {
        let session = folder.session()?;
        let told = session::sign_out(&session).await;
        folder.forget();
        Some(told)
    }
}

/// Gives a connection that is about to be there the time it takes.
async fn connected(client: &Client) {
    let mut status = client.status();
    purrlor_core::within(Duration::from_secs(5), status.wait_for(|status| *status == Status::Online)).await;
}

fn around(at: usize, by: isize, all: usize) -> usize {
    (at as isize + by).rem_euclid(all.max(1) as isize) as usize
}

/// The note that says that someone wants to see an NSFW channel, and the one with where they were.
fn door(channel: Id) -> String {
    format!("nsfw {channel}")
}

fn at(group: Option<Id>) -> String {
    format!("tui at {}", group.map_or_else(|| "dms".into(), |space| space.to_string()))
}

fn dm_with(client: &Client, person: Id, me: Id) -> Option<(Id, Id)> {
    let dms = client.store(|store| store.dms()).ok()?;
    dms.into_iter().find(|(space, _)| space.dm.as_ref().is_some_and(|dm| dm.pair && dm.people.iter().any(|there| there.id == person && (person != me || dm.people.len() == 1)))).map(|(space, badge)| (space.id, badge.channel.id))
}

/// The invite in a link, `…/invite/<id>` or `…/invite/<id>@other.example`, and the server it is to if that isn't ours.
fn invite_in(text: &str, origin: &str) -> Option<(Id, Option<String>)> {
    let text = text.trim().trim_end_matches('/');
    let last = text.rsplit('/').next()?;
    let (invite, server) = last.split_once('@').map_or((last, None), |(invite, server)| (invite, Some(server.to_lowercase())));
    if server.as_ref().is_some_and(|server| !(1..=253).contains(&server.len()) || !server.bytes().all(|byte| byte.is_ascii_alphanumeric() || b".-:".contains(&byte))) {
        return None;
    }
    let host = |address: &str| address.split_once("://").map(|(_, rest)| rest.split('/').next().unwrap_or_default().to_lowercase());
    Some((invite.parse().ok()?, server.or_else(|| host(text).filter(|there| Some(there) != host(origin).as_ref()))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invites_say_where_to() {
        let id = Id::new();
        let here = "https://purr.example";
        assert_eq!(invite_in(&format!(" https://purr.example/invite/{id}/ "), here), Some((id, None)));
        assert_eq!(invite_in(&id.to_string(), here), Some((id, None)));
        assert_eq!(invite_in(&format!("https://other.example/invite/{id}"), here), Some((id, Some("other.example".into()))));
        assert_eq!(invite_in(&format!("https://purr.example/invite/{id}@third.example"), here), Some((id, Some("third.example".into()))));
        assert_eq!(invite_in(&format!("{id}@bad host"), here), None);
        assert_eq!(invite_in("hello", here), None);
    }

    #[test]
    fn steps_go_round() {
        assert_eq!((around(0, -1, 3), around(2, 1, 3), around(0, 1, 0)), (2, 0, 0));
    }
}
