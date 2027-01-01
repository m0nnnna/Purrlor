//! Milestone 1's gate: cut the network 1,000 times and lose or repeat nothing.
#![allow(clippy::unwrap_used)]
mod common;

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, atomic::Ordering::Relaxed},
    time::Duration,
};

use common::{Line, fresh, serve, sign_up, view};
use purrlor_core::{Client, Options, Status, Store, protocol::*};
use rand::random_range;
use sqlx::PgPool;
use tokio::{
    io::AsyncReadExt,
    net::TcpListener,
    time::{Instant, sleep},
};

const CUTS: usize = 1000;

struct Person {
    name: &'static str,
    path: PathBuf,
    token: String,
    line: Arc<Line>,
    client: Option<Client>,
    sent: usize,
    /// Everything sent, and the text it should end up with.
    wrote: Vec<(Id, Id, String)>,
}

impl Person {
    fn start(&mut self) {
        let mut options = Options::new(format!("ws://{}/api/v1/live", self.line.address), &self.token, "test");
        options.wait = (Duration::from_millis(2), Duration::from_millis(20));
        self.client = Some(Client::start(Store::open(&self.path).unwrap(), options));
    }

    fn client(&self) -> &Client {
        self.client.as_ref().unwrap()
    }

    fn act(&mut self, space: Id, channels: &[Id; 2]) {
        let channel = channels[random_range(0..2)];
        match random_range(0..10) {
            0 => {
                if let Some((id, channel, text)) = pick(&mut self.wrote) {
                    *text += "!";
                    let action = Action::MessageEdit { space, channel: *channel, message: *id, text: text.clone(), secret: None };
                    self.client().act(action).unwrap();
                }
            }
            1 => {
                if let Some((id, channel, text)) = pick(&mut self.wrote) {
                    text.clear();
                    let action = Action::MessageDelete { space, channel: *channel, message: *id };
                    self.client().act(action).unwrap();
                }
            }
            2 => {
                let client = self.client();
                client.close_channel(channel).unwrap();
                client.open(space, channel).unwrap();
            }
            3 => {
                let last = self.client().messages(channel, None, 1).unwrap().last().map_or(0, |shown| shown.message.n);
                self.client().act(Action::Read { space, channel, n: last }).unwrap();
            }
            _ => {
                let (message, text) = (Id::new(), format!("{} {}", self.name, self.sent));
                self.sent += 1;
                self.wrote.push((message, channel, text.clone()));
                self.client().act(Action::MessageSend { space, channel, message, text, reply: None, thread: None, poll: None, files: vec![], secret: None, nsfw: false }).unwrap();
            }
        }
    }

    /// The app is killed and opened again.
    async fn restart(&mut self, space: Id, channels: &[Id; 2]) {
        self.client = None;
        // The task that was stopped lets go of the database.
        sleep(Duration::from_millis(5)).await;
        self.start();
        for channel in channels {
            self.client().open(space, *channel).unwrap();
        }
    }
}

/// One of theirs that isn't deleted yet.
fn pick(wrote: &mut [(Id, Id, String)]) -> Option<&mut (Id, Id, String)> {
    if wrote.is_empty() {
        return None;
    }
    let at = random_range(0..wrote.len());
    wrote.get_mut(at).filter(|(.., text)| !text.is_empty())
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(20), "still waiting for {what}");
        sleep(Duration::from_millis(20)).await;
    }
}

#[sqlx::test]
async fn a_thousand_cuts_lose_and_repeat_nothing(db: PgPool) {
    let folder = tempfile::tempdir().unwrap();
    let mut server = serve(&db).await;
    let (space, channels) = (Id::new(), [Id::new(), Id::new()]);
    let mut people = Vec::new();
    for name in ["mochi", "luna"] {
        let token = sign_up(&server, name).await;
        let mut person = Person { name, path: folder.path().join(name), token, line: Line::new(&server.address).await, client: None, sent: 0, wrote: Vec::new() };
        person.start();
        people.push(person);
    }
    // Made through the broken line too.
    people[0].client().act(Action::SpaceCreate { space, name: "Cats".into() }).unwrap();
    for (channel, name) in channels.iter().zip(["general", "other"]) {
        people[0].client().act(Action::ChannelCreate { space, channel: *channel, name: name.into(), kind: Kind::Text, parent: None, rules: vec![] }).unwrap();
    }
    // Something to change between messages: a role for Luna, and a channel only that role can see.
    let (role, secret, invite) = (Id::new(), Id::new(), Id::new());
    let rule = |role, allow: &[Permission], deny: &[Permission]| Rule { role, allow: allow.iter().copied().collect(), deny: deny.iter().copied().collect() };
    let rules = vec![rule(space, &[], &[Permission::ChannelSee]), rule(role, &[Permission::ChannelSee], &[])];
    for action in [
        Action::RoleCreate { space, role, name: "Mod".into(), color: String::new(), can: [Permission::MessagePin].into() },
        Action::ChannelCreate { space, channel: secret, name: "secret".into(), kind: Kind::Text, parent: None, rules },
        Action::InviteCreate { space, invite, uses: Some(1), hours: None },
    ] {
        people[0].client().act(action).unwrap();
    }
    until("the Space", || people[0].client().unsent().unwrap() == 0).await;
    people[1].client().act(Action::SpaceJoin { space, invite: Some(invite), server: None }).unwrap();
    for person in &people {
        for channel in &channels {
            person.client().open(space, *channel).unwrap();
        }
    }

    until("Luna to be in", || people[1].client().unsent().unwrap() == 0 && people[1].client().account().unwrap().is_some()).await;
    let luna = people[1].client().account().unwrap().unwrap().id;
    let start = Instant::now();
    let (mut kills, mut restarts, mut changes, mut turn) = (0, 0, 0, 0);
    let cuts = |people: &[Person]| people.iter().map(|person| person.line.cuts.load(Relaxed)).sum::<usize>();
    while cuts(&people) < CUTS {
        assert!(start.elapsed() < Duration::from_secs(90), "only {} cuts", cuts(&people));
        turn += 1;
        for person in &mut people {
            // A queue that only grows would be tested at one end.
            if person.client().unsent().unwrap() < 20 {
                person.act(space, &channels);
            }
        }
        if turn % 25 == 0 {
            let action = match turn / 25 % 4 {
                0 => Action::MemberRole { space, account: luna, role, has: true },
                1 => Action::ChannelChange { space, channel: secret, name: Some(format!("secret {turn}")), topic: None, slowmode: None, nsfw: None, no_players: None, icon: None },
                2 => Action::MemberRole { space, account: luna, role, has: false },
                _ => Action::ChannelChange { space, channel: channels[0], name: None, topic: Some(format!("topic {turn}")), slowmode: None, nsfw: None, no_players: None, icon: None },
            };
            people[0].client().act(action).unwrap();
            changes += 1;
        }
        if turn % 100 == 0 {
            people[turn / 100 % 2].restart(space, &channels).await;
            kills += 1;
        }
        if cuts(&people) > (restarts + 1) * CUTS / 6 {
            let _ = server.stop.take().unwrap().send(());
            server.done.await.unwrap();
            server = serve(&db).await;
            for person in &people {
                *person.line.to.lock().unwrap() = server.address.clone();
            }
            restarts += 1;
        }
        sleep(Duration::from_millis(5)).await;
    }

    // The line is mended, and everything settles.
    let took = start.elapsed();
    for person in &people {
        person.line.breaks.store(false, Relaxed);
    }
    until("everything to be sent", || people.iter().all(|person| *person.client().status().borrow() == Status::Online && person.client().unsent().unwrap() == 0)).await;
    let rows: Vec<(sqlx::types::Uuid, sqlx::types::Uuid, i64, i64, String, String)> = sqlx::query_as("select id, channel, n, changed, by, text from messages order by n").fetch_all(&db).await.unwrap();

    // The server has each once, in the order it was written, as it was last changed.
    let texts: HashMap<_, _> = rows.iter().map(|(id, .., text)| (Id(*id), text)).collect();
    for person in &people {
        assert_eq!(person.client().status().borrow().clone(), Status::Online);
        for channel in &channels {
            let by = format!("@{}:purr.example", person.name);
            let there: Vec<Id> = rows.iter().filter(|row| row.1 == channel.0 && row.4 == by).map(|row| Id(row.0)).collect();
            let wrote: Vec<Id> = person.wrote.iter().filter(|(_, where_, _)| where_ == channel).map(|(id, ..)| *id).collect();
            assert_eq!(there, wrote, "{}'s messages, each once and in order", person.name);
        }
        for (id, _, text) in &person.wrote {
            assert_eq!(texts[id], text);
        }
    }
    assert_eq!(rows.len(), people.iter().map(|person| person.wrote.len()).sum::<usize>());

    // Both devices show exactly that, all the way back.
    for person in &people {
        for channel in &channels {
            let there: Vec<_> = rows.iter().filter(|row| row.1 == channel.0).map(|row| (Id(row.0), row.2, row.3, row.5.clone())).collect();
            let shown = || -> Vec<_> {
                let all = person.client().messages(*channel, None, usize::MAX >> 1).unwrap();
                all.into_iter().map(|shown| (shown.message.id, shown.message.n, shown.message.changed, shown.message.text)).collect()
            };
            let settle = Instant::now();
            while shown() != there && settle.elapsed() < Duration::from_secs(10) {
                person.client().older(space, *channel).unwrap();
                sleep(Duration::from_millis(20)).await;
            }
            let shown = shown();
            let missing: Vec<_> = there.iter().filter(|row| !shown.contains(row)).collect();
            let odd: Vec<_> = shown.iter().filter(|row| !there.contains(row)).collect();
            assert!(shown == there, "{} is missing {missing:?} and has {odd:?}", person.name);
        }
        // Badges come from the server too. Here they are worked out from the messages.
        let me = format!("@{}:purr.example", person.name);
        let right = |badge: &purrlor_core::Badge| {
            let there = rows.iter().filter(|row| row.1 == badge.channel.id.0);
            let last = there.clone().map(|row| row.2).max().unwrap_or(0);
            let unread = there.filter(|row| row.2 > badge.counts.read && row.4 != me && !row.5.is_empty()).count();
            badge.counts.last == last && badge.counts.unread == unread.min(100) as i64
        };
        let settle = Instant::now();
        while !person.client().channels(space).unwrap().iter().filter(|badge| badge.channel.id != secret).all(right) {
            assert!(settle.elapsed() < Duration::from_secs(5), "{}'s badges: {:?}", person.name, person.client().channels(space));
            sleep(Duration::from_millis(20)).await;
        }
    }
    // Roles and channels are what someone sees who has only just arrived.
    for person in &people {
        let there = fresh(&server, &person.token, space).await;
        let right = view(&there, space);
        until("roles and channels", || view(person.client(), space) == right).await;
    }
    let late: usize = people.iter().map(|person| person.line.late.load(Relaxed)).sum();
    println!("{} cuts ({late} after the server began to answer), {kills} apps killed, {restarts} server restarts, {changes} changes to roles and channels, {} messages, in {took:?}", cuts(&people), rows.len());
    assert!(late > CUTS / 4 && kills > 5 && restarts >= 5 && changes > 20);
}

/// The encryption library panics when it is built without its parts, and no test on one machine would show it.
#[tokio::test]
async fn an_encrypted_connection_begins() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("wss://localhost:{}/api/v1/live", listener.local_addr().unwrap().port());
    let _client = Client::start(Store::in_memory().unwrap(), Options::new(address, "token", "test"));
    let (mut socket, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept()).await.unwrap().unwrap();
    let mut first = [0; 3];
    tokio::time::timeout(Duration::from_secs(5), socket.read_exact(&mut first)).await.unwrap().unwrap();
    assert_eq!(first[..2], [22, 3], "a TLS handshake");
}

/// An attempt that hangs isn't waited for once the network is back.
#[tokio::test]
async fn a_hanging_attempt_gives_way() {
    let there = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let path = std::env::temp_dir().join(format!("purrlor-{}", Id::new()));
    let client = Client::start(Store::open(&path).unwrap(), Options::new(format!("ws://{}/", there.local_addr().unwrap()), "x", "test"));
    // Taken, and never answered.
    let (first, _) = there.accept().await.unwrap();
    client.hurry();
    assert!(tokio::time::timeout(Duration::from_millis(500), there.accept()).await.is_err(), "a young one is left alone");
    sleep(Duration::from_millis(700)).await;
    client.hurry();
    let again = tokio::time::timeout(Duration::from_secs(2), there.accept()).await;
    assert!(again.is_ok(), "another one, at once");
    drop((first, client));
    let _ = std::fs::remove_file(path);
}
