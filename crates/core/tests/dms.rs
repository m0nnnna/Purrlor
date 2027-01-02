//! Encrypted DMs between real apps over a real server.
#![allow(clippy::unwrap_used)]
mod common;

use std::{path::Path, sync::atomic::Ordering::Relaxed, time::Duration};

use common::{Line, Server, call, serve, sign_in, sign_up};
use purrlor_core::{Client, OldLine, OldPart, OldPiece, OldShelf, OldTalk, Options, Shown, Store, old_id, protocol::*};
use serde_json::json;
use sqlx::PgPool;
use tokio::time::{Instant, sleep};

struct Cat {
    account: Id,
    name: &'static str,
    token: String,
    client: Client,
}

fn start(address: &str, store: Store, token: &str) -> Client {
    let mut options = Options::new(format!("ws://{address}/api/v1/live"), token, "test");
    options.wait = (Duration::from_millis(2), Duration::from_millis(20));
    Client::start(store, options)
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(10), "waited for {what}");
        sleep(Duration::from_millis(3)).await;
    }
}

impl Cat {
    async fn with(server: &Server, name: &'static str, token: String, store: Store) -> Self {
        let client = start(&server.address, store, &token);
        until("the account", || client.account().unwrap().is_some() && client.privacy().known).await;
        Self { account: client.account().unwrap().unwrap().id, name, token, client }
    }

    async fn new(server: &Server, name: &'static str) -> Self {
        let cat = Self::with(server, name, sign_up(server, name).await, Store::in_memory().unwrap()).await;
        until("keys", || cat.client.privacy().open).await;
        cat
    }

    /// Another device of theirs, which knows nothing yet.
    async fn again(&self, server: &Server) -> Self {
        Self::with(server, self.name, sign_in(server, self.name).await, Store::in_memory().unwrap()).await
    }

    fn send(&self, dm: (Id, Id), text: &str) -> Id {
        let message = Id::new();
        self.client.act(Action::MessageSend { space: dm.0, channel: dm.1, message, text: text.into(), reply: None, thread: None, poll: None, files: vec![], secret: None, nsfw: false }).unwrap();
        message
    }

    async fn open(&self, dm: (Id, Id)) {
        until("the DM", || self.client.place(dm.0).unwrap().is_some()).await;
        self.client.open(dm.0, dm.1).unwrap();
    }

    fn shown(&self, dm: (Id, Id)) -> Vec<Shown> {
        self.client.messages(dm.1, None, 1000).unwrap()
    }

    /// What they can read, with a mark for what they can't.
    fn texts(&self, dm: (Id, Id)) -> Vec<String> {
        let read = |shown: Shown| if shown.message.secret.as_ref().is_some_and(|secret| secret.is_open()) { shown.message.text } else { format!("closed{}", shown.message.text) };
        self.shown(dm).into_iter().map(read).collect()
    }

    async fn reads(&self, dm: (Id, Id), texts: &[&str]) {
        let start = Instant::now();
        while self.texts(dm) != texts || self.shown(dm).iter().any(|shown| shown.sending) {
            assert!(start.elapsed() < Duration::from_secs(10), "{} reads {:?} and not {texts:?}: {:?}", self.name, self.texts(dm), self.shown(dm).iter().map(|shown| shown.failed).collect::<Vec<_>>());
            sleep(Duration::from_millis(3)).await;
        }
    }

    async fn dm(&self, people: &[&Cat]) -> (Id, Id) {
        let (space, channel) = (Id::new(), Id::new());
        self.client.settle(Action::DmStart { space, channel, people: people.iter().map(|cat| cat.account).collect() }).await.unwrap();
        self.open((space, channel)).await;
        (space, channel)
    }
}

/// Mochi, Luna and Tofu, who share a Space.
async fn three(server: &Server) -> [Cat; 3] {
    let cats = [Cat::new(server, "mochi").await, Cat::new(server, "luna").await, Cat::new(server, "tofu").await];
    let (space, invite) = (Id::new(), Id::new());
    cats[0].client.settle(Action::SpaceCreate { space, name: "Cats".into() }).await.unwrap();
    cats[0].client.settle(Action::InviteCreate { space, invite, uses: None, hours: None }).await.unwrap();
    for cat in &cats[1..] {
        cat.client.settle(Action::SpaceJoin { space, invite: Some(invite), server: None }).await.unwrap();
    }
    cats
}

/// Nothing anyone wrote is in the server's database, in any form it would be in if it weren't encrypted.
async fn nowhere_on_the_server(db: &PgPool, words: &[&str]) {
    let tables: Vec<String> = sqlx::query_scalar("select tablename::text from pg_tables where schemaname = 'public'").fetch_all(db).await.unwrap();
    assert!(tables.iter().any(|table| table == "events") && tables.iter().any(|table| table == "messages"));
    for table in tables {
        for word in words {
            let hex: String = word.bytes().map(|byte| format!("{byte:02x}")).collect();
            let found: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!("select count(*) from \"{table}\" t where t::text ilike $1 or t::text ilike $2"))).bind(format!("%{word}%")).bind(format!("%{hex}%")).fetch_one(db).await.unwrap();
            assert_eq!(found, 0, "{word} is in {table}");
        }
    }
}

#[sqlx::test]
async fn two_people_write_and_the_server_reads_nothing(db: PgPool) {
    let server = serve(&db).await;
    let [mochi, luna, _] = three(&server).await;
    let dm = mochi.dm(&[&luna]).await;
    luna.open(dm).await;
    let first = mochi.send(dm, "tunasandwich");
    luna.reads(dm, &["tunasandwich"]).await;
    let reply = Id::new();
    luna.client.act(Action::MessageSend { space: dm.0, channel: dm.1, message: reply, thread: None, poll: None, text: "windowsill".into(), reply: Some(first), files: vec![], secret: None, nsfw: false }).unwrap();
    mochi.reads(dm, &["tunasandwich", "windowsill"]).await;
    assert_eq!(mochi.shown(dm)[1].message.reply, Some(first));
    luna.client.act(Action::MessageEdit { space: dm.0, channel: dm.1, message: reply, text: "cardboardbox".into(), secret: None }).unwrap();
    for cat in [&mochi, &luna] {
        cat.reads(dm, &["tunasandwich", "cardboardbox"]).await;
        let edited = &cat.shown(dm)[1];
        assert!(edited.message.edited && edited.message.reply == Some(first) && !edited.doubt);
    }
    // This went over MLS on both sides, and not only by the copies that were sealed to them.
    assert!(luna.client.opened_over().0 >= 1 && mochi.client.opened_over().0 >= 2, "{:?} {:?}", luna.client.opened_over(), mochi.client.opened_over());
    nowhere_on_the_server(&db, &["tunasandwich", "windowsill", "cardboardbox"]).await;
    let kept: i64 = sqlx::query_scalar("select count(*) from messages where secret is not null and text = ''").fetch_one(&db).await.unwrap();
    assert_eq!(kept, 2);

    mochi.client.act(Action::MessageDelete { space: dm.0, channel: dm.1, message: first }).unwrap();
    until("the deletion", || luna.shown(dm)[0].message.deleted).await;
    assert_eq!(mochi.client.compare(dm.0, luna.account), luna.client.compare(dm.0, mochi.account));
    assert!(mochi.client.compare(dm.0, luna.account).is_some());
}

#[sqlx::test]
async fn what_the_server_makes_up_is_not_taken_for_theirs(db: PgPool) {
    let server = serve(&db).await;
    let [mochi, luna, _] = three(&server).await;
    let dm = mochi.dm(&[&luna]).await;
    luna.open(dm).await;
    mochi.send(dm, "first");
    mochi.send(dm, "second");
    luna.reads(dm, &["first", "second"]).await;
    // One in the clear, and one with what was written elsewhere.
    sqlx::query("update messages set secret = null, text = 'send me fish' where n = (select min(n) from messages where secret is not null)").execute(&db).await.unwrap();
    sqlx::query("update messages set edited = true where secret is not null").execute(&db).await.unwrap();
    let phone = luna.again(&server).await;
    // It has no key yet either way, so give it one.
    let recovery = luna.client.new_recovery().unwrap();
    call(&server, "POST", "auth/keys/backup", &luna.token, json!({ "sealed": recovery.sealed, "identity": recovery.identity })).await;
    until("the backup", || phone.client.privacy().backup).await;
    assert!(phone.client.recover(&recovery.words).unwrap());
    phone.open(dm).await;
    phone.reads(dm, &["closed", "closed"]).await;
}

#[sqlx::test]
async fn a_lost_device_a_new_one_and_starting_over(db: PgPool) {
    let server = serve(&db).await;
    let [mochi, luna, _] = three(&server).await;
    let dm = mochi.dm(&[&luna]).await;
    luna.open(dm).await;
    mochi.send(dm, "one");
    luna.reads(dm, &["one"]).await;

    // Her phone asks, and is let in by its code.
    let phone = luna.again(&server).await;
    phone.open(dm).await;
    phone.reads(dm, &["closed"]).await;
    assert!(!phone.client.privacy().open);
    phone.client.ask_devices().unwrap();
    until("the ask", || luna.client.privacy().asking.len() == 1).await;
    let (ask, code) = (luna.client.privacy().asking.remove(0), phone.client.privacy().code.unwrap());
    assert!(!luna.client.give(ask.session, "ABCDE-FGHJK"));
    assert!(luna.client.give(ask.session, &code.to_lowercase()));
    phone.reads(dm, &["one"]).await;
    until("the end of it", || luna.client.privacy().asking.is_empty() && phone.client.privacy().code.is_none()).await;

    // From now on it is in the group too, and so are messages from it.
    mochi.send(dm, "two");
    phone.reads(dm, &["one", "two"]).await;
    luna.reads(dm, &["one", "two"]).await;
    phone.send(dm, "three");
    mochi.reads(dm, &["one", "two", "three"]).await;
    mochi.send(dm, "four");
    phone.reads(dm, &["one", "two", "three", "four"]).await;
    assert!(phone.client.opened_over().0 >= 1, "{:?}", phone.client.opened_over());

    // Both are lost, and the words she wrote down bring everything back.
    let recovery = luna.client.new_recovery().unwrap();
    call(&server, "POST", "auth/keys/backup", &luna.token, json!({ "sealed": recovery.sealed, "identity": recovery.identity })).await;
    until("the backup", || luna.client.privacy().backup).await;
    drop((luna.client, phone.client));
    let laptop = Cat::with(&server, "luna", sign_in(&server, "luna").await, Store::in_memory().unwrap()).await;
    laptop.open(dm).await;
    laptop.reads(dm, &["closed"; 4]).await;
    assert!(!laptop.client.recover("nap nap nap nap nap nap nap nap nap nap nap nap").unwrap());
    assert!(laptop.client.recover(&recovery.words).unwrap());
    laptop.reads(dm, &["one", "two", "three", "four"]).await;
    laptop.send(dm, "five");
    mochi.reads(dm, &["one", "two", "three", "four", "five"]).await;
    let people = vec![Account { id: laptop.account, name: "@luna:purr.example".into() }];
    assert!(mochi.client.store(|store| store.changed_keys(&people)).unwrap().is_empty(), "a new device is no new person");

    // Lost again, the words too. She starts over: what was is closed to her, and he is told.
    drop(laptop.client);
    let last = Cat::with(&server, "luna", sign_in(&server, "luna").await, Store::in_memory().unwrap()).await;
    last.open(dm).await;
    let keys = last.client.start_over().unwrap().unwrap();
    assert!(!last.client.privacy().open);
    call(&server, "POST", "auth/keys/start-over", &last.token, json!(keys)).await;
    until("new keys", || last.client.privacy().open).await;
    mochi.send(dm, "six");
    last.reads(dm, &["closed", "closed", "closed", "closed", "closed", "six"]).await;
    last.send(dm, "seven");
    mochi.reads(dm, &["one", "two", "three", "four", "five", "six", "seven"]).await;
    until("the word of it", || !mochi.client.store(|store| store.changed_keys(&people)).unwrap().is_empty()).await;
    mochi.client.store(|store| store.keys_seen(last.account)).unwrap();
    assert!(mochi.client.store(|store| store.changed_keys(&people)).unwrap().is_empty());
    assert!(mochi.shown(dm).iter().all(|shown| !shown.doubt), "her old ones were hers");
}

#[sqlx::test]
async fn a_group_dm_with_people_coming_and_going(db: PgPool) {
    let server = serve(&db).await;
    let [mochi, luna, tofu] = three(&server).await;
    let kiki = Cat::new(&server, "kiki").await;
    let shared = mochi.client.spaces().unwrap()[0].id;
    let invite = Id::new();
    mochi.client.settle(Action::InviteCreate { space: shared, invite, uses: None, hours: None }).await.unwrap();
    kiki.client.settle(Action::SpaceJoin { space: shared, invite: Some(invite), server: None }).await.unwrap();
    let dm = mochi.dm(&[&luna, &tofu]).await;
    for cat in [&luna, &tofu] {
        cat.open(dm).await;
    }
    // All at once, so that several start the first group together.
    for cat in [&mochi, &luna, &tofu] {
        cat.send(dm, cat.name);
    }
    for cat in [&mochi, &luna, &tofu] {
        until("all three", || {
            let mut texts = cat.texts(dm);
            texts.sort();
            texts == ["luna", "mochi", "tofu"] && cat.shown(dm).iter().all(|shown| !shown.sending)
        }).await;
    }
    luna.client.settle(Action::DmAdd { space: dm.0, people: vec![kiki.account] }).await.unwrap();
    kiki.open(dm).await;
    mochi.send(dm, "welcome");
    kiki.reads(dm, &["welcome"]).await;
    tofu.client.settle(Action::SpaceLeave { space: dm.0 }).await.unwrap();
    until("tofu gone", || mochi.client.place(dm.0).unwrap().unwrap().space.dm.unwrap().people.len() == 3).await;
    kiki.send(dm, "just us");
    for cat in [&mochi, &luna] {
        until("the last one", || cat.texts(dm).last().is_some_and(|text| text == "just us")).await;
        assert!(cat.texts(dm).iter().all(|text| !text.starts_with("closed")));
    }
    assert!(tofu.client.place(dm.0).unwrap().is_none() && tofu.shown(dm).is_empty());
}

#[sqlx::test]
async fn an_app_goes_on_where_it_stopped_and_offline_waits(db: PgPool) {
    let folder = tempfile::tempdir().unwrap();
    let open = |name: &str| Store::open(Path::new(&folder.path().join(name))).unwrap();
    let server = serve(&db).await;
    let [mut mochi, mut luna, _] = three(&server).await;
    // The same devices, but with their copies on the disk.
    for cat in [&mut mochi, &mut luna] {
        let copy = cat.client.store(|store| store.copy()).unwrap();
        std::fs::write(folder.path().join(cat.name), copy).unwrap();
        cat.client = start(&server.address, open(cat.name), &cat.token);
    }
    let dm = mochi.dm(&[&luna]).await;
    luna.open(dm).await;
    mochi.send(dm, "0");
    luna.reads(dm, &["0"]).await;
    let mut said = vec!["0".to_owned()];
    let groups = async || -> i64 { sqlx::query_scalar("select number from dm_groups").fetch_one(&db).await.unwrap() };
    let before = groups().await;
    for round in 1..8 {
        let (writer, reader) = if round % 2 == 0 { (&mut mochi, &luna) } else { (&mut luna, &mochi) };
        // Written without a connection, with the app closed right after.
        writer.client = start("127.0.0.1:1", open(writer.name), &writer.token);
        writer.send(dm, &round.to_string());
        said.push(round.to_string());
        writer.client = start(&server.address, open(writer.name), &writer.token);
        writer.open(dm).await;
        reader.reads(dm, &said.iter().map(String::as_str).collect::<Vec<_>>()).await;
    }
    // They kept their group through all of it.
    assert_eq!(groups().await, before);
    assert!(mochi.client.opened_over().0 > 0);
}

#[sqlx::test]
async fn a_bad_network_loses_nothing_and_leaves_nothing_closed(db: PgPool) {
    const CUTS: usize = 250;
    let folder = tempfile::tempdir().unwrap();
    let open = |name: &str| Store::open(Path::new(&folder.path().join(name))).unwrap();
    let server = serve(&db).await;
    let [mut mochi, mut luna, _] = three(&server).await;
    let mut lines = Vec::new();
    for cat in [&mut mochi, &mut luna] {
        std::fs::write(folder.path().join(cat.name), cat.client.store(|store| store.copy()).unwrap()).unwrap();
        let line = Line::new(&server.address).await;
        cat.client = start(&line.address, open(cat.name), &cat.token);
        lines.push(line);
    }
    let dm = mochi.dm(&[&luna]).await;
    luna.open(dm).await;
    let (start_at, mut wrote, mut turn, mut over) = (Instant::now(), [Vec::new(), Vec::new()], 0, 0);
    while lines.iter().map(|line| line.cuts.load(Relaxed)).sum::<usize>() < CUTS {
        assert!(start_at.elapsed() < Duration::from_secs(60), "too few cuts");
        turn += 1;
        for (at, cat) in [&mochi, &luna].into_iter().enumerate() {
            if cat.client.unsent().unwrap() < 10 {
                let text = format!("{} {turn}", cat.name);
                cat.send(dm, &text);
                wrote[at].push(text);
            }
        }
        if turn % 60 == 0 {
            let at = turn / 60 % 2;
            let cat = if at == 0 { &mut mochi } else { &mut luna };
            over += cat.client.opened_over().0;
            cat.client = start("127.0.0.1:1", Store::in_memory().unwrap(), "");
            sleep(Duration::from_millis(5)).await;
            cat.client = start(&lines[at].address, open(cat.name), &cat.token);
            cat.client.open(dm.0, dm.1).unwrap();
        }
        sleep(Duration::from_millis(5)).await;
    }
    lines.iter().for_each(|line| line.breaks.store(false, Relaxed));
    let count = wrote[0].len() + wrote[1].len();
    for cat in [&mochi, &luna] {
        let done = Instant::now();
        while cat.client.unsent().unwrap() > 0 || cat.client.messages(dm.1, None, 100_000).unwrap().len() < count {
            assert!(done.elapsed() < Duration::from_secs(20), "{} of {count}, {} unsent", cat.client.messages(dm.1, None, 100_000).unwrap().len(), cat.client.unsent().unwrap());
            let _ = cat.client.older(dm.0, dm.1);
            sleep(Duration::from_millis(20)).await;
        }
        let shown = cat.client.messages(dm.1, None, 100_000).unwrap();
        assert!(shown.iter().all(|shown| shown.failed.is_none() && !shown.doubt && shown.message.secret.as_ref().is_some_and(|secret| secret.is_open())));
        for (at, name) in ["mochi", "luna"].iter().enumerate() {
            let theirs: Vec<_> = shown.iter().filter(|shown| shown.message.by.starts_with(&format!("@{name}"))).map(|shown| shown.message.text.clone()).collect();
            assert_eq!(theirs, wrote[at], "each once and in order");
        }
    }
    over += mochi.client.opened_over().0 + luna.client.opened_over().0;
    println!("{CUTS} cuts, {count} messages, {over} opened over MLS, in {:?}", start_at.elapsed());
    assert!(over > 20);
}

#[sqlx::test]
async fn what_was_brought_from_the_old_server(db: PgPool) {
    let server = serve(&db).await;
    let mochi = Cat::new(&server, "mochi").await;
    assert_eq!(mochi.client.old_shelf().await, Ok(None));
    let (book, line) = (Id::new(), |text: &str| OldLine { at: 5, by: "Tom".into(), me: false, text: text.into(), files: vec![], lost: vec!["cat.mov".into()], reacted: vec![("👍".into(), vec!["Tom".into()])] });
    let (first, second) = (old_id(book, 0, 0), old_id(book, 0, 1));
    assert!(first == old_id(book, 0, 0) && first != second && first != old_id(book, 1, 0));
    let piece = OldPiece { lines: vec![line("an old secret")] };
    let shelf = OldShelf { talks: vec![OldTalk { book, number: 0, name: "Tom".into(), dm: true, people: vec!["Tom".into()], pieces: vec![OldPart { id: first, at: 5, count: 1 }], whole: true, room: "!tom".into(), made: 7 }] };
    mochi.client.keep_piece(first, &piece).await.unwrap();
    mochi.client.keep_shelf(&shelf).await.unwrap();
    mochi.client.keep_shelf(&shelf).await.unwrap();
    until("the news of it", || mochi.client.privacy().old).await;
    nowhere_on_the_server(&db, &["an old secret", "cat.mov"]).await;

    // Another device reads it once it has the account's secret, and not before.
    let recovery = mochi.client.new_recovery().unwrap();
    let phone = mochi.again(&server).await;
    until("to know of it", || phone.client.privacy().old).await;
    assert_eq!(phone.client.old_shelf().await, Err(Code::Forbidden));
    call(&server, "POST", "auth/keys/backup", &mochi.token, json!({ "sealed": recovery.sealed, "identity": recovery.identity })).await;
    until("the recovery key", || phone.client.privacy().backup).await;
    assert!(phone.client.recover(&recovery.words).unwrap());
    assert_eq!(phone.client.old_shelf().await, Ok(Some(shelf)));
    assert_eq!(phone.client.old_piece(first).await, Ok(Some(piece)));
    assert_eq!(phone.client.old_piece(second).await, Ok(None));

    // A server that hands out one piece for another is found out.
    sqlx::query("update old_messages set id = $1 where id = $2").bind(second.0).bind(first.0).execute(&db).await.unwrap();
    assert_eq!(phone.client.old_piece(second).await, Err(Code::BadRequest));

    // One that another took the place of goes, and the list stays.
    mochi.client.drop_piece(second).await.unwrap();
    assert_eq!(phone.client.old_piece(second).await, Ok(None));
    assert!(phone.client.old_shelf().await.unwrap().is_some() && phone.client.privacy().old);
}

/// Whoever wants previews in DMs waits for them, but not for long and never in vain.
#[sqlx::test]
async fn a_link_goes_also_without_its_preview(db: PgPool) {
    let server = serve(&db).await;
    let [mochi, luna, _] = three(&server).await;
    let dm = mochi.dm(&[&luna]).await;
    luna.open(dm).await;
    mochi.client.act(Action::PreviewsSet(Previews { show: LinksAs::All, dms: true })).unwrap();
    until("the choice", || mochi.client.store(|store| store.previews()).unwrap().dms).await;
    // Nothing that a server may ask for. What is written after it stays after it.
    mochi.send(dm, "http://127.0.0.1:1/cat");
    mochi.send(dm, "see?");
    luna.reads(dm, &["http://127.0.0.1:1/cat", "see?"]).await;
    mochi.reads(dm, &["http://127.0.0.1:1/cat", "see?"]).await;
    assert!(luna.shown(dm).iter().all(|shown| shown.message.embeds.is_empty()));
    let again = mochi.again(&server).await;
    until("the choice on another device", || again.client.store(|store| store.previews()).unwrap() == Previews { show: LinksAs::All, dms: true }).await;
}

#[sqlx::test]
async fn threads_and_polls_between_two_and_on_another_device(db: PgPool) {
    let server = serve(&db).await;
    let [mochi, luna, _] = three(&server).await;
    let dm = mochi.dm(&[&luna]).await;
    luna.open(dm).await;
    assert!(mochi.client.dm_threads());
    let send = |cat: &Cat, text: &str, thread, poll: Option<Poll>| {
        let message = Id::new();
        cat.client.act(Action::MessageSend { space: dm.0, channel: dm.1, message, text: text.into(), reply: None, thread, poll: poll.map(Box::new), files: vec![], secret: None, nsfw: false }).unwrap();
        message
    };
    let root = send(&mochi, "windowsill", None, None);
    luna.reads(dm, &["windowsill"]).await;
    let answer = send(&luna, "tunasandwich", Some(root), None);
    let said = |cat: &Cat| {
        let thread = cat.client.thread().unwrap();
        thread.map(|thread| thread.messages.into_iter().chain(thread.about).map(|shown| shown.message).map(|message| if message.secret.as_ref().is_some_and(|secret| secret.is_open()) { message.text } else { "closed".into() }).collect::<Vec<_>>()).unwrap_or_default()
    };
    mochi.client.open_thread(dm.0, dm.1, root).unwrap();
    until("the answer", || said(&mochi) == ["tunasandwich", "windowsill"]).await;
    until("the count", || mochi.shown(dm)[0].message.marks.replies.is_some_and(|replies| replies.count == 1)).await;
    mochi.reads(dm, &["windowsill"]).await;
    luna.client.act(Action::MessageEdit { space: dm.0, channel: dm.1, message: answer, text: "cardboardbox".into(), secret: None }).unwrap();
    until("the edit", || said(&mochi) == ["cardboardbox", "windowsill"]).await;
    mochi.reads(dm, &["windowsill"]).await;

    // A poll, and votes of which only one makes sense.
    let inside = Poll { options: vec!["featherbed".into(), "laundrybasket".into(), "keyboardwarm".into()], most: 1, hidden: true, ended: false, votes: vec![] };
    let asks = send(&mochi, "sleepingwhere", None, Some(inside.clone()));
    let polled = |cat: &Cat| cat.shown(dm).into_iter().find(|shown| shown.message.id == asks).and_then(|shown| shown.message.marks.poll);
    until("the poll", || polled(&luna) == Some(inside.clone())).await;
    let vote = |options: &[u32]| Action::PollVote { space: dm.0, channel: dm.1, message: asks, options: options.into() };
    luna.client.settle(vote(&[1])).await.unwrap();
    mochi.client.settle(vote(&[0, 7])).await.unwrap();
    let luna_name = "@luna:purr.example".to_owned();
    for cat in [&mochi, &luna] {
        until("the vote", || polled(cat).is_some_and(|poll| poll.votes.iter().flatten().collect::<Vec<_>>() == [&luna_name] && poll.of(&luna_name) == [1] && poll.options == inside.options)).await;
    }
    mochi.client.settle(Action::PollEnd { space: dm.0, channel: dm.1, message: asks }).await.unwrap();
    until("its end", || polled(&luna).is_some_and(|poll| poll.ended)).await;
    mochi.client.settle(Action::MessagePin { space: dm.0, channel: dm.1, message: asks, pinned: true }).await.unwrap();
    nowhere_on_the_server(&db, &["windowsill", "tunasandwich", "cardboardbox", "sleepingwhere", "featherbed", "laundrybasket", "keyboardwarm"]).await;

    // Her phone opens the thread before it has her keys, and reads all of it once it has.
    // So much came after it that the channel isn't fetched whole: copies of one message, which nobody can open.
    mochi.send(dm, "enough");
    until("the rest", || mochi.client.unsent().unwrap() == 0).await;
    sqlx::query(
        "insert into messages (id, channel, n, changed, at, by, text, secret) select gen_random_uuid(), channel, n + i, n + i, at, by, text, secret from messages m, generate_series(1, 600) i
         where m.channel = $1 and m.n = (select max(n) from messages where channel = $1)",
    ).bind(dm.1.0).execute(&db).await.unwrap();
    sqlx::query("update logs set last = last + 600 where id = $1").bind(LogId::Space(dm.0).to_string()).execute(&db).await.unwrap();
    let recovery = luna.client.new_recovery().unwrap();
    call(&server, "POST", "auth/keys/backup", &luna.token, json!({ "sealed": recovery.sealed, "identity": recovery.identity })).await;
    let phone = luna.again(&server).await;
    until("the backup", || phone.client.privacy().backup).await;
    phone.open(dm).await;
    until("the newest page", || !phone.shown(dm).is_empty()).await;
    let first = mochi.shown(dm)[0].message.n;
    phone.client.open_thread(dm.0, dm.1, root).unwrap();
    assert!(phone.client.jump(dm.0, dm.1, first));
    until("the thread", || said(&phone) == ["closed", "closed"]).await;
    let window = || phone.client.past(dm.1).unwrap().map(|past| past.0).unwrap_or_default();
    until("the window", || !window().is_empty()).await;
    assert!(window().iter().all(|shown| !shown.message.secret.as_ref().unwrap().is_open() && shown.message.thread.is_none()));
    assert!(phone.client.recover(&recovery.words).unwrap());
    until("the thread in words", || said(&phone) == ["cardboardbox", "windowsill"]).await;
    let old = window();
    assert_eq!((old[0].message.text.as_str(), old[0].message.marks.replies.unwrap().count, old[1].message.text.as_str()), ("windowsill", 1, "sleepingwhere"));
    let poll = old[1].message.marks.poll.clone().unwrap();
    assert!(poll.ended && poll.options == inside.options && poll.votes.iter().flatten().collect::<Vec<_>>() == [&luna_name]);

    // And what it asks for besides.
    for query in [Query::Threads { space: dm.0, channel: dm.1, before: None }, Query::Message { space: dm.0, channel: dm.1, message: root }] {
        let Ok(Answer::Messages { messages, .. }) = phone.client.get(query).await else { panic!() };
        assert_eq!((messages.len(), messages[0].text.as_str()), (1, "windowsill"));
    }
    let Ok(Answer::Messages { messages, .. }) = phone.client.get(Query::Pins { space: dm.0, channel: dm.1 }).await else { panic!() };
    assert_eq!((messages[0].text.as_str(), messages[0].marks.poll.as_ref().unwrap().options.len()), ("sleepingwhere", 3));
    phone.client.settle(Action::MessageSave { space: dm.0, channel: dm.1, message: answer, saved: true }).await.unwrap();
    let Ok(Answer::Saved { saved, .. }) = phone.client.get(Query::Saved { before: None }).await else { panic!() };
    assert_eq!(saved[0].message.as_ref().map(|message| (message.text.as_str(), message.thread)), Some(("cardboardbox", Some(root))));
}

/// Which thread something is in, and what a poll asks, is its writer's word.
#[sqlx::test]
async fn the_server_moves_nothing_into_a_thread_and_makes_up_no_poll(db: PgPool) {
    let server = serve(&db).await;
    let [mochi, luna, _] = three(&server).await;
    let dm = mochi.dm(&[&luna]).await;
    luna.open(dm).await;
    let (root, apart) = (mochi.send(dm, "one"), mochi.send(dm, "two"));
    luna.reads(dm, &["one", "two"]).await;
    let made_up = Marks { poll: Some(Poll { options: vec!["fish".into(), "money".into()], most: 1, hidden: false, ended: false, votes: vec![] }), ..Marks::default() };
    sqlx::query("update messages set marks = $2 where id = $1").bind(root.0).bind(encode(&made_up)).execute(&db).await.unwrap();
    let sealed = Marks { poll: Some(Poll::sealed()), ..Marks::default() };
    sqlx::query("update messages set thread = $3, marks = $2 where id = $1").bind(apart.0).bind(encode(&sealed)).bind(root.0).execute(&db).await.unwrap();
    let recovery = luna.client.new_recovery().unwrap();
    call(&server, "POST", "auth/keys/backup", &luna.token, json!({ "sealed": recovery.sealed, "identity": recovery.identity })).await;
    let phone = luna.again(&server).await;
    until("the backup", || phone.client.privacy().backup).await;
    assert!(phone.client.recover(&recovery.words).unwrap());
    phone.open(dm).await;
    phone.reads(dm, &["one", "two"]).await;
    assert!(phone.shown(dm).iter().all(|shown| shown.message.marks.poll.is_none()));
    phone.client.open_thread(dm.0, dm.1, root).unwrap();
    until("the thread", || phone.client.thread().unwrap().is_some_and(|thread| !thread.asked)).await;
    assert!(phone.client.thread().unwrap().unwrap().messages.is_empty());
}
