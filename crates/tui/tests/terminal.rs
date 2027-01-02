//! The terminal app against a real server: what one types, and what is on the screen then.
#![allow(clippy::unwrap_used)]
#[path = "../../core/tests/common/mod.rs"]
mod common;

use std::{path::Path, sync::Arc, time::Duration};

use common::{Server, call, serve, serve_with, sign_up};
use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use data_encoding::BASE32_NOPAD;
use hmac::{Hmac, KeyInit, Mac};
use purrlor_core::{Client, Options, Status, Store, protocol::*};
use purrlor_tui::{app::{App, Do, Flags}, draw::draw, session::Folder};
use ratatui::{Terminal, backend::TestBackend};
use serde_json::json;
use sqlx::PgPool;
use tokio::time::{Instant, sleep, timeout};

const NONE: KeyModifiers = KeyModifiers::NONE;
const ALT: KeyModifiers = KeyModifiers::ALT;
const CONTROL: KeyModifiers = KeyModifiers::CONTROL;

/// Someone at a terminal.
struct Seat {
    app: App,
    terminal: Terminal<TestBackend>,
    did: Vec<Do>,
    /// What the line at the bottom said, for when something fails: by then it is gone.
    said: Vec<String>,
}

impl Seat {
    fn new(folder: &Path, server: &Server, compact: bool) -> Self {
        let flags = Flags { compact, bell: true, server: format!("http://{}", server.address), downloads: folder.join("downloads") };
        std::fs::create_dir_all(&flags.downloads).unwrap();
        Self { app: App::new(Folder::open(folder).unwrap(), flags), terminal: Terminal::new(TestBackend::new(100, 30)).unwrap(), did: Vec::new(), said: Vec::new() }
    }

    async fn signed_in(folder: &Path, server: &Server, name: &str) -> Self {
        let mut seat = Self::new(folder, server, false);
        seat.write(name);
        seat.press(KeyCode::Tab, NONE);
        seat.write("correct horse");
        seat.press(KeyCode::Enter, NONE);
        seat.until("Spaces").await;
        seat
    }

    fn screen(&mut self) -> String {
        let app = &mut self.app;
        self.terminal.draw(|frame| draw(frame, app)).unwrap();
        self.did.append(&mut app.todo);
        if let Some(said) = app.said() && self.said.last().is_none_or(|last| last != said) {
            self.said.push(said.into());
        }
        let buffer = self.terminal.backend().buffer();
        (0..buffer.area.height).map(|y| (0..buffer.area.width).map(|x| buffer[(x, y)].symbol()).collect::<String>() + "\n").collect()
    }

    fn press(&mut self, code: KeyCode, with: KeyModifiers) {
        // As the program does: the screen is drawn between two keys.
        self.screen();
        self.app.event(Event::Key(KeyEvent::new(code, with)));
    }

    fn write(&mut self, text: &str) {
        text.chars().for_each(|letter| self.press(KeyCode::Char(letter), NONE));
    }

    fn say(&mut self, text: &str) {
        self.write(text);
        self.press(KeyCode::Enter, NONE);
    }

    async fn when(&mut self, what: &str, fits: impl Fn(&str) -> bool) -> String {
        let start = Instant::now();
        loop {
            let screen = self.screen();
            if fits(&screen) {
                return screen;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "{what}:\n{screen}{:?}", self.said);
            let _ = timeout(Duration::from_millis(50), self.app.wait()).await;
        }
    }

    async fn until(&mut self, text: &str) -> String {
        self.when(text, |screen| screen.contains(text)).await
    }

    /// Until nothing more comes for a moment.
    async fn quiet(&mut self) {
        while timeout(Duration::from_millis(100), self.app.wait()).await.is_ok() {
            self.screen();
        }
    }

    async fn gone(&mut self, text: &str) -> String {
        self.when(&format!("no {text}"), |screen| !screen.contains(text)).await
    }

    fn click(&mut self, text: &str) {
        let screen = self.screen();
        let (row, line) = screen.lines().enumerate().find(|(_, line)| line.contains(text)).unwrap_or_else(|| panic!("{text}:\n{screen}"));
        let column = line[..line.find(text).unwrap()].chars().count();
        self.app.event(Event::Mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: column as u16, row: row as u16, modifiers: NONE }));
    }
}

/// Someone in another app.
async fn elsewhere(server: &Server, token: &str) -> Arc<Client> {
    let client = Client::start(Store::in_memory().unwrap(), Options::new(format!("ws://{}/api/v1/live", server.address), token, "elsewhere"));
    until("a connection", || *client.status().borrow() == Status::Online).await;
    Arc::new(client)
}

async fn until(what: &str, there: impl Fn() -> bool) {
    let start = Instant::now();
    while !there() {
        assert!(start.elapsed() < Duration::from_secs(10), "{what}");
        sleep(Duration::from_millis(5)).await;
    }
}

fn send(space: Id, channel: Id, text: &str) -> Action {
    Action::MessageSend { space, channel, message: Id::new(), text: text.into(), reply: None, thread: None, poll: None, files: vec![], secret: None, nsfw: false }
}

/// A Space of Mochi's with two channels and an invite.
async fn cats(mochi: &Client) -> (Id, [Id; 2], Id) {
    let (space, channels, invite) = (Id::new(), [Id::new(), Id::new()], Id::new());
    mochi.settle(Action::SpaceCreate { space, name: "Cats".into() }).await.unwrap();
    for (channel, name) in channels.into_iter().zip(["general", "naps"]) {
        mochi.settle(Action::ChannelCreate { space, channel, name: name.into(), kind: Kind::Text, parent: None, rules: vec![] }).await.unwrap();
    }
    mochi.settle(Action::InviteCreate { space, invite, uses: None, hours: None }).await.unwrap();
    (space, channels, invite)
}

#[sqlx::test(migrations = "../server/migrations")]
async fn a_talk_from_signing_in_to_signing_out(db: PgPool) {
    let server = serve(&db).await;
    let (mochi, _) = (elsewhere(&server, &sign_up(&server, "mochi").await).await, sign_up(&server, "luna").await);
    let (space, [general, naps], invite) = cats(&mochi).await;
    let folder = tempfile::tempdir().unwrap();
    let mut luna = Seat::new(folder.path(), &server, false);
    assert!(luna.screen().contains("a cozy terminal"));
    luna.write("luna");
    luna.press(KeyCode::Tab, NONE);
    luna.write("wrong horse");
    assert!(!luna.screen().contains("wrong horse"), "a password on the screen");
    luna.press(KeyCode::Enter, NONE);
    luna.until("don't go together").await;
    luna.press(KeyCode::Char('u'), CONTROL);
    luna.write("correct horse");
    luna.press(KeyCode::Enter, NONE);
    luna.until("You are in no Space yet").await;

    // Into a Space by its link, and a few words.
    luna.say(&format!("/join http://{}/invite/{invite}", server.address));
    luna.until("Write to general").await;
    mochi.act(send(space, general, "Hello **there**, have you seen https://cats.example?")).unwrap();
    luna.until("Hello there, have you seen").await;
    luna.say("hi :3");
    mochi.open(space, general).unwrap();
    until("her message", || mochi.messages(general, None, 9).unwrap().iter().any(|shown| shown.message.text == "hi :3")).await;
    let first = mochi.messages(general, None, 9).unwrap()[0].message.id;

    // She types, and that shows with him.
    luna.write("hm");
    until("her typing", || mochi.writers(general).len() == 1).await;
    luna.press(KeyCode::Char('u'), CONTROL);
    mochi.write(space, general, true);
    luna.until("mochi is typing").await;

    // His message picked: answered, reacted to, its link opened, its text copied.
    luna.press(KeyCode::Up, NONE);
    luna.press(KeyCode::Up, NONE);
    assert!(luna.screen().contains("o open") && !luna.screen().contains("i edit"));
    luna.press(KeyCode::Char('o'), NONE);
    luna.press(KeyCode::Char('e'), NONE);
    luna.press(KeyCode::Char('4'), NONE);
    luna.until("🐾").await;
    until("her reaction", || mochi.messages(general, None, 9).unwrap()[0].message.marks.reactions.iter().any(|reaction| reaction.what == "🐾")).await;
    luna.press(KeyCode::Up, NONE);
    luna.press(KeyCode::Up, NONE);
    luna.press(KeyCode::Char('y'), NONE);
    luna.press(KeyCode::Up, NONE);
    luna.press(KeyCode::Up, NONE);
    luna.press(KeyCode::Char('r'), NONE);
    assert!(luna.screen().contains("↳ mochi, Esc stops"));
    luna.say("yes!");
    luna.until("↳ mochi: Hello there").await;
    until("her answer", || mochi.messages(general, None, 9).unwrap().last().is_some_and(|shown| shown.message.reply == Some(first))).await;
    assert!(luna.did.contains(&Do::Open("https://cats.example".into())), "{:?}", luna.did);
    assert!(luna.did.contains(&Do::Copy("Hello **there**, have you seen https://cats.example?".into())));

    // Her own: changed, then deleted with two presses.
    luna.quiet().await;
    luna.press(KeyCode::Up, NONE);
    luna.press(KeyCode::Char('i'), NONE);
    assert!(luna.screen().contains("✎ editing"));
    luna.say(" Lots.");
    luna.until("yes! Lots. (edited)").await;
    luna.quiet().await;
    luna.press(KeyCode::Up, NONE);
    luna.press(KeyCode::Char('d'), NONE);
    luna.until("Press d again").await;
    luna.press(KeyCode::Char('d'), NONE);
    luna.until("deleted").await;
    until("its end", || mochi.messages(general, None, 9).unwrap().iter().any(|shown| shown.message.deleted)).await;
    // His isn't hers to change.
    luna.click("Hello there");
    luna.press(KeyCode::Char('i'), NONE);
    luna.until("It isn't yours").await;
    luna.press(KeyCode::Esc, NONE);

    // A mention elsewhere rings, and the number by the channel goes once she has been there.
    luna.did.clear();
    mochi.act(send(space, naps, "@luna come and nap")).unwrap();
    luna.until("=O.O=").await;
    let start = Instant::now();
    while !luna.did.contains(&Do::Bell) {
        assert!(start.elapsed() < Duration::from_secs(10), "no bell");
        let _ = timeout(Duration::from_millis(50), luna.app.wait()).await;
        luna.screen();
    }
    luna.write("half a thou");
    luna.press(KeyCode::Char('k'), CONTROL);
    luna.write("nps");
    luna.until("› #naps  Cats").await;
    luna.press(KeyCode::Enter, NONE);
    luna.until("come and nap").await;
    luna.gone("=O.O=").await;
    // What she had begun waits for her there.
    luna.press(KeyCode::Tab, NONE);
    luna.until("half a thou").await;
    luna.press(KeyCode::Char('u'), CONTROL);

    // A cat keeps its shape.
    luna.say("/purr");
    until("a cat", || mochi.messages(general, None, 20).unwrap().last().is_some_and(|shown| shown.message.text.starts_with("```\n"))).await;
    luna.say("/meow");
    luna.until("There is no /meow").await;

    // She is back where she was the next time, without a password.
    luna.press(KeyCode::Char('c'), CONTROL);
    assert!(luna.app.over);
    drop(luna);
    let mut luna = Seat::new(folder.path(), &server, true);
    let screen = luna.until("<mochi> Hello there").await;
    assert!(screen.contains("<luna> hi :3"), "{screen}");

    // He likes to be called something else, and that goes for what he wrote before and for mentioning him.
    mochi.settle(Action::ProfileChange { display: Some("Mochi the Cat".into()), bio: None, color: None, avatar: None, banner: None, page: None, style: None, plain: false }).await.unwrap();
    luna.until("<Mochi the Cat> Hello there").await;
    luna.quiet().await;
    luna.say("@mochi the cat: you awake?");
    until("the mention", || mochi.messages(general, None, 9).unwrap().last().is_some_and(|shown| shown.message.text == "@mochi: you awake?" && shown.message.mentions.people == ["@mochi:purr.example"])).await;

    // Without a server it can still be left behind.
    drop(server);
    drop(luna);
    let folder = Folder::open(folder.path()).unwrap();
    assert!(folder.session().is_some());
    assert_eq!(App::log_out(&folder).await, Some(false), "the server is gone");
    assert!(folder.session().is_none());
}

/// What an authenticator app shows for this secret now.
fn code(secret: &str) -> String {
    let secret = BASE32_NOPAD.decode(secret.as_bytes()).unwrap();
    let step = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() / 30;
    let hash = Hmac::<sha1::Sha1>::new_from_slice(&secret).unwrap().chain_update(step.to_be_bytes()).finalize().into_bytes();
    let at = usize::from(hash[19] & 15);
    format!("{:06}", (u32::from_be_bytes(hash[at..at + 4].try_into().unwrap()) & 0x7fff_ffff) % 1_000_000)
}

#[sqlx::test(migrations = "../server/migrations")]
async fn an_account_with_a_second_step_asks_for_a_code(db: PgPool) {
    let server = serve(&db).await;
    let token = sign_up(&server, "luna").await;
    let start = call(&server, "POST", "auth/authenticator/start", &token, json!({})).await;
    let done = call(&server, "POST", "auth/authenticator/finish", &token, json!({ "ticket": start["ticket"], "code": code(start["secret"].as_str().unwrap()) })).await;
    let recovery = done["recovery_codes"][0].as_str().unwrap().to_owned();

    let folder = tempfile::tempdir().unwrap();
    let mut luna = Seat::new(folder.path(), &server, false);
    luna.write("luna");
    luna.press(KeyCode::Tab, NONE);
    luna.write("correct horse");
    luna.press(KeyCode::Enter, NONE);
    luna.until("From your authenticator app").await;
    luna.say("000000");
    luna.until("That code isn't right").await;
    luna.say(&recovery);
    luna.until("You are in no Space yet").await;
}

#[sqlx::test(migrations = "../server/migrations")]
async fn a_session_that_ended_leaves_nothing(db: PgPool) {
    let server = serve(&db).await;
    sign_up(&server, "luna").await;
    let folder = tempfile::tempdir().unwrap();
    let mut luna = Seat::signed_in(folder.path(), &server, "luna").await;
    luna.until("You are in no Space yet").await;
    assert!(folder.path().join("store.sqlite").exists());
    let other = common::sign_in(&server, "luna").await;
    let all = call(&server, "GET", "auth/sessions", &other, json!(null)).await;
    let this = all.as_array().unwrap().iter().find(|session| session["app"].as_str().unwrap().starts_with("Terminal")).unwrap();
    call(&server, "DELETE", &format!("auth/sessions/{}", this["id"].as_str().unwrap()), &other, json!(null)).await;
    luna.until("You were signed out").await;
    assert!(!folder.path().join("store.sqlite").exists() && !folder.path().join("session.json").exists());
}

/// Until the server has someone's keys too, and not only their device.
async fn told(db: &PgPool, name: &str) {
    let start = Instant::now();
    while sqlx::query("select 1 from account_keys k join accounts a on a.id = k.account where a.name = $1").bind(name).fetch_optional(db).await.unwrap().is_none() {
        assert!(start.elapsed() < Duration::from_secs(10), "no keys");
        sleep(Duration::from_millis(5)).await;
    }
}

#[sqlx::test(migrations = "../server/migrations")]
async fn direct_messages_open_with_the_recovery_key(db: PgPool) {
    let server = serve(&db).await;
    let mochi = elsewhere(&server, &sign_up(&server, "mochi").await).await;
    let token = sign_up(&server, "luna").await;
    until("his keys", || mochi.privacy().known && mochi.privacy().open).await;
    let phone = elsewhere(&server, &token).await;
    until("her keys", || phone.privacy().known && phone.privacy().open).await;
    told(&db, "luna").await;
    let recovery = phone.new_recovery().unwrap();
    call(&server, "POST", "auth/keys/backup", &token, json!({ "sealed": recovery.sealed, "identity": recovery.identity })).await;
    until("the backup", || phone.privacy().backup).await;
    let (space, channel) = (Id::new(), Id::new());
    let luna = phone.account().unwrap().unwrap().id;
    mochi.settle(Action::DmStart { space, channel, people: vec![luna] }).await.unwrap();
    until("the DM", || mochi.place(space).unwrap().is_some()).await;
    mochi.act(send(space, channel, "between us")).unwrap();

    let folder = tempfile::tempdir().unwrap();
    let mut seat = Seat::signed_in(folder.path(), &server, "luna").await;
    seat.until("@mochi").await;
    seat.click("@mochi");
    seat.until("This device can't open it").await;
    seat.say("hello?");
    seat.until("can't write in DMs yet").await;
    seat.press(KeyCode::Char('u'), CONTROL);
    seat.say("/unlock");
    seat.say("nap nap nap nap nap nap nap nap nap nap nap nap");
    seat.until("That isn't your recovery key").await;
    seat.say("/unlock");
    seat.app.event(Event::Paste(format!("{}\n", recovery.words)));
    seat.press(KeyCode::Enter, NONE);
    seat.until("between us").await;
    seat.say("just us");
    mochi.open(space, channel).unwrap();
    until("her answer", || mochi.messages(channel, None, 9).unwrap().iter().any(|shown| shown.message.text == "just us" && !shown.doubt)).await;

    // And one that she begins.
    sign_up(&server, "biscuit").await;
    seat.say("/dm nobody");
    seat.until("There is nobody called nobody").await;
    seat.say("/dm @biscuit");
    seat.until("They can't get direct messages yet").await;
    let biscuit = elsewhere(&server, &common::sign_in(&server, "biscuit").await).await;
    until("its keys", || biscuit.privacy().known && biscuit.privacy().open).await;
    told(&db, "biscuit").await;
    seat.say("/dm @biscuit");
    seat.until("Write to biscuit").await;
    seat.say("hi biscuit");
    until("a DM", || biscuit.store(|store| store.dms()).unwrap().iter().any(|(_, badge)| badge.counts.unread == 1)).await;
}

/// One grey dot.
const DOT: &[u8] = &[137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 0, 0, 0, 0, 58, 126, 155, 85, 0, 0, 0, 10, 73, 68, 65, 84, 120, 218, 99, 104, 0, 0, 0, 130, 0, 129, 218, 69, 8, 59, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130];

#[sqlx::test(migrations = "../server/migrations")]
async fn files_come_as_they_were_sent(db: PgPool) {
    let media = tempfile::tempdir().unwrap();
    let server = serve_with(&db, |config| config.media = media.path().into()).await;
    let token = sign_up(&server, "luna").await;
    let luna = elsewhere(&server, &token).await;
    let (space, [general, _], _) = cats(&luna).await;
    let mut files = Vec::new();
    for (bytes, name) in [(b"naps, mostly\n".as_slice(), "../plans\u{1b}[2J.sh"), (DOT, "dot.sh")] {
        let to = format!("http://{}/api/v1/media?upload={}&size={}", server.address, Id::new(), bytes.len());
        let put = reqwest::Client::new().post(to).bearer_auth(&token).body(bytes).send().await.unwrap();
        files.push(File { name: name.into(), ..put.json().await.unwrap() });
    }
    luna.settle(Action::MessageSend { space, channel: general, message: Id::new(), text: String::new(), reply: None, thread: None, poll: None, files, secret: None, nsfw: false }).await.unwrap();

    let folder = tempfile::tempdir().unwrap();
    let mut seat = Seat::signed_in(folder.path(), &server, "luna").await;
    seat.until("13 B").await;
    // What could do anything is only put aside, and nowhere else than it should be.
    seat.press(KeyCode::Char('o'), ALT);
    seat.until("Saved as").await;
    let kept: Vec<_> = std::fs::read_dir(folder.path().join("downloads")).unwrap().map(|file| file.unwrap().path()).collect();
    assert_eq!(kept.len(), 1);
    assert_eq!(std::fs::read(&kept[0]).unwrap(), b"naps, mostly\n");
    assert!(!seat.did.iter().any(|what| matches!(what, Do::Open(_))));

    // A picture is opened as what it is, whatever it is called.
    seat.press(KeyCode::Char('o'), ALT);
    let start = Instant::now();
    let path = loop {
        if let Some(Do::Open(path)) = seat.did.iter().find(|what| matches!(what, Do::Open(_))) {
            break path.clone();
        }
        assert!(start.elapsed() < Duration::from_secs(10), "{}{:?}", seat.screen(), seat.said);
        let _ = timeout(Duration::from_millis(50), seat.app.wait()).await;
        seat.screen();
    };
    assert!(path.ends_with("/file.png"), "{path}");
    assert!(!std::fs::read(&path).unwrap().is_empty());
    std::fs::remove_dir_all(Path::new(&path).parent().unwrap()).unwrap();
}

#[sqlx::test(migrations = "../server/migrations")]
async fn a_long_talk_goes_back_to_its_start(db: PgPool) {
    let server = serve(&db).await;
    let luna = elsewhere(&server, &sign_up(&server, "luna").await).await;
    let (space, [general, _], _) = cats(&luna).await;
    for at in 0..400 {
        luna.act(send(space, general, &format!("number {at}."))).unwrap();
    }
    until("all of it", || luna.unsent().unwrap() == 0).await;
    let folder = tempfile::tempdir().unwrap();
    let mut seat = Seat::signed_in(folder.path(), &server, "luna").await;
    seat.until("number 399.").await;
    let start = Instant::now();
    while !seat.screen().contains("This is where general begins") {
        assert!(start.elapsed() < Duration::from_secs(10), "{}", seat.screen());
        seat.press(KeyCode::PageUp, NONE);
        let _ = timeout(Duration::from_millis(20), seat.app.wait()).await;
    }
    let before = seat.screen();
    assert!(before.contains("number 0.") && before.contains("more"), "{before}");
    // Someone who reads further up stays there when something new comes.
    luna.act(send(space, general, "one more")).unwrap();
    until("sent", || luna.unsent().unwrap() == 0).await;
    sleep(Duration::from_millis(100)).await;
    let _ = timeout(Duration::from_millis(200), seat.app.wait()).await;
    assert!(seat.screen().contains("number 0."), "{}", seat.screen());
    seat.press(KeyCode::Esc, NONE);
    seat.until("one more").await;

    // Any size will do, if only to say that it is too small.
    for (width, height) in [(1, 1), (30, 8), (50, 12), (51, 13), (200, 60)] {
        seat.terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        for key in [KeyCode::Char('x'), KeyCode::Up, KeyCode::PageUp, KeyCode::Esc] {
            seat.press(key, NONE);
        }
        seat.press(KeyCode::Char('k'), CONTROL);
        seat.screen();
        seat.press(KeyCode::Esc, NONE);
    }
}
