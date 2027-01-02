//! Roles, rules and channels change at random while people talk and their apps come and go. In the end each
//! app shows exactly what one that has only just arrived does.
#![allow(clippy::unwrap_used)]
mod common;

use std::{path::{Path, PathBuf}, time::Duration};

use common::{Server, fresh, serve, sign_up, view};
use purrlor_core::{Client, Options, Store, protocol::*};
use rand::{random_bool, random_range, seq::IndexedRandom};
use sqlx::PgPool;
use tokio::time::{Instant, sleep};

const ROUNDS: usize = 40;
const STEPS: usize = 12;

struct Cat {
    path: PathBuf,
    token: String,
    account: Id,
    client: Client,
}

fn start(server: &Server, path: &Path, token: &str) -> Client {
    let mut options = Options::new(format!("ws://{}/api/v1/live", server.address), token, "test");
    options.wait = (Duration::from_millis(2), Duration::from_millis(20));
    Client::start(Store::open(path).unwrap(), options)
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(10), "waited for {what}");
        sleep(Duration::from_millis(3)).await;
    }
}

fn texts(client: &Client, channel: Id) -> Vec<String> {
    client.messages(channel, None, 10_000).unwrap().into_iter().map(|shown| shown.message.text).collect()
}

fn some(most: usize) -> Permissions {
    let all: Vec<Permission> = Permission::ALL.iter().copied().filter(|permission| permission.per_channel()).collect();
    // Seeing a channel comes up most, since that is what this is about.
    (0..random_range(0..=most)).map(|_| if random_bool(0.5) { Permission::ChannelSee } else { *all.choose(&mut rand::rng()).unwrap() }).collect()
}

#[sqlx::test]
async fn every_app_ends_up_with_what_a_new_one_sees(db: PgPool) {
    let folder = tempfile::tempdir().unwrap();
    let server = serve(&db).await;
    let mut cats = Vec::new();
    for name in ["mochi", "luna", "tofu", "miso"] {
        let (path, token) = (folder.path().join(name), sign_up(&server, name).await);
        let client = start(&server, &path, &token);
        until("the account", || client.account().unwrap().is_some()).await;
        cats.push(Cat { account: client.account().unwrap().unwrap().id, path, token, client });
    }
    let (space, invite) = (Id::new(), Id::new());
    let (mut channels, mut roles): (Vec<Id>, Vec<Id>) = ((0..4).map(|_| Id::new()).collect(), Vec::new());
    let create = |channel, name: String, kind, parent, rules| Action::ChannelCreate { space, channel, name, kind, parent, rules };
    let owner = |cats: &[Cat], action| cats[0].client.act(action).unwrap();
    owner(&cats, Action::SpaceCreate { space, name: "Cats".into() });
    owner(&cats, Action::InviteCreate { space, invite, uses: None, hours: None });
    for (at, channel) in channels.iter().enumerate() {
        owner(&cats, create(*channel, format!("channel {at}"), if at == 0 { Kind::Category } else { Kind::Text }, None, vec![]));
    }
    until("the Space", || cats[0].client.unsent().unwrap() == 0).await;
    for cat in &cats[1..] {
        cat.client.act(Action::SpaceJoin { space, invite: Some(invite), server: None }).unwrap();
        // Who isn't in yet can't be given a role.
        until("joining", || cat.client.unsent().unwrap() == 0).await;
    }

    let (mut hidden, mut kills) = (0, 0);
    for round in 0..ROUNDS {
        for cat in &cats {
            for channel in &channels[1..4] {
                cat.client.open(space, *channel).unwrap();
            }
        }
        for step in 0..STEPS {
            let pick = |from: &[Id]| from.choose(&mut rand::rng()).copied();
            let (channel, role) = (pick(&channels).unwrap(), pick(&roles).unwrap_or(space));
            let account = cats[random_range(1..cats.len())].account;
            let action = match random_range(0..12) {
                0 if roles.len() < 6 => {
                    roles.push(Id::new());
                    Action::RoleCreate { space, role: roles[roles.len() - 1], name: format!("role {round}.{step}"), color: String::new(), can: some(3) }
                }
                1 => Action::RoleChange { space, role: if random_bool(0.3) { space } else { role }, name: None, color: None, add: some(2), remove: some(2) },
                2 if role != space && random_bool(0.3) => {
                    roles.retain(|there| *there != role);
                    Action::RoleDelete { space, role }
                }
                3 | 4 if role != space => Action::MemberRole { space, account, role, has: random_bool(0.6) },
                5 | 6 => {
                    let (allow, deny) = (some(2), some(2));
                    // Often enough one that hides it.
                    let see = [Permission::ChannelSee].into_iter().filter(|_| random_bool(0.3));
                    let deny = deny.iter().chain(see).filter(|permission| !allow.has(*permission)).collect();
                    Action::ChannelRole { space, channel, role: if random_bool(0.4) { space } else { role }, allow, deny, clear: some(1) }
                }
                7 => Action::ChannelChange { space, channel, name: Some(format!("channel {round}.{step}")), topic: None, slowmode: None, nsfw: None, no_players: None, icon: None },
                8 if channel != channels[0] => Action::ChannelMove { space, channel, parent: random_bool(0.5).then_some(channels[0]), after: None },
                9 if channels.len() < 9 => {
                    channels.push(Id::new());
                    create(channels[channels.len() - 1], "new".into(), Kind::Text, None, vec![Rule { role: space, allow: some(1), deny: Permissions::default() }])
                }
                10 if channels.len() > 6 => Action::ChannelDelete { space, channel: channels.remove(random_range(4..channels.len())) },
                _ => Action::MessageSend { space, channel: channels[random_range(1..4)], message: Id::new(), text: format!("{round}.{step}"), reply: None, thread: None, poll: None, files: vec![], secret: None, nsfw: false },
            };
            owner(&cats, action);
            if random_bool(0.05) {
                let cat = &mut cats[random_range(1..4)];
                // The old one goes first, as when an app is closed.
                let (path, token) = (cat.path.clone(), cat.token.clone());
                cat.client = Client::start(Store::in_memory().unwrap(), Options::new("ws://127.0.0.1:1", "", ""));
                sleep(Duration::from_millis(random_range(0..8))).await;
                cat.client = start(&server, &path, &token);
                for channel in &channels[1..4] {
                    cat.client.open(space, *channel).unwrap();
                }
                kills += 1;
            }
            sleep(Duration::from_millis(random_range(0..4))).await;
        }
        if round % 2 == 0 {
            // However the dice fall, channels do get hidden.
            owner(&cats, Action::ChannelRole { space, channel: channels[1 + round / 2 % 3], role: space, allow: Permissions::default(), deny: [Permission::ChannelSee].into_iter().collect(), clear: Permissions::default() });
        }
        until("the owner's changes", || {
            let left = cats[0].client.store(|store| store.outbox()).unwrap();
            assert!(left.iter().all(|pending| pending.failed.is_none()), "round {round}: refused: {left:?}");
            left.is_empty()
        }).await;
        for cat in &cats {
            let new = fresh(&server, &cat.token, space).await;
            let there = view(&new, space);
            let same = Instant::now();
            while view(&cat.client, space) != there {
                assert!(same.elapsed() < Duration::from_secs(5), "round {round}\nhas {:#?}\nnot {there:#?}", view(&cat.client, space));
                sleep(Duration::from_millis(3)).await;
            }
            for channel in &channels[1..4] {
                new.open(space, *channel).unwrap();
                let there = async || {
                    let of: Vec<String> = sqlx::query_scalar("select text from messages where channel = $1 order by n").bind(channel.0).fetch_all(&db).await.unwrap();
                    of
                };
                let seen = view(&cat.client, space).1.iter().any(|badge| badge.channel.id == *channel);
                hidden += usize::from(!seen);
                let right = if seen { there().await } else { vec![] };
                // Long ones come in pages, so the ends are what has to match.
                let ends = |texts: Vec<String>| texts[texts.len().saturating_sub(40)..].to_vec();
                let right = ends(right);
                until("the messages", || ends(texts(&cat.client, *channel)) == right && ends(texts(&new, *channel)) == right).await;
            }
        }
    }
    let refused = cats[0].client.unsent().unwrap();
    println!("{ROUNDS} rounds, {kills} apps killed, a channel was hidden from someone {hidden} times, {refused} refused");
    assert!(hidden > 20 && kills > 5 && refused == 0);
}
