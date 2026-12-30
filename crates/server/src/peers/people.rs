//! People of other servers. Each has an account here that nobody can sign in to, so that everything about people
//! works for them as it is.
use std::collections::BTreeMap;

use purrlor_protocol::{Account, AccountKeys, Answer, Code, FromServer, Id, PeerAsk, Person, PersonKeys};
use sqlx::{PgConnection, types::Uuid};

use super::{Peer, send, sign::is_domain};
use crate::{App, auth::sessions::Who, error::Result, log::Write};

/// `@luna:other.example` as its two parts, if it is a name at all.
fn parts(name: &str) -> Option<(&str, &str)> {
    let (name, server) = name.strip_prefix('@')?.split_once(':')?;
    let fine = (1..=64).contains(&name.len()) && name.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"._-".contains(&byte));
    (fine && is_domain(server)).then_some((name, server))
}

/// Makes sure there are accounts for these people, and gives those that are who they are said to be. `from` is
/// the server that says so: about its own people it has the last word, and about ours it has none.
pub async fn note(app: &App, db: &mut PgConnection, from: &str, people: &[Account]) -> Result<Vec<Id>> {
    let (mut ids, mut names, mut servers, mut ours) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    // In one order, so that two of these can't wait for each other.
    for (id, name) in people.iter().map(|person| (person.id, person.name.as_str())).collect::<BTreeMap<_, _>>() {
        match parts(name) {
            Some((name, server)) if server == app.config.domain => ours.push((id.0, name.to_owned())),
            Some((_, server)) => {
                ids.push(id.0);
                names.push(name[1..].to_owned());
                servers.push(server.to_owned());
            }
            None => {}
        }
    }
    let mut found = Vec::new();
    if !ids.is_empty() {
        // Someone else may have told of a person under another ID. Their own server knows better.
        sqlx::query("delete from accounts a using unnest($1::uuid[], $2::text[], $3::text[]) v(id, name, server) where a.name = v.name and a.id <> v.id and v.server = $4 and not a.vouched")
            .bind(&ids).bind(&names).bind(&servers).bind(from).execute(&mut *db).await?;
        sqlx::query("insert into accounts (id, name, password, server, vouched) select id, name, '', server, server = $4 from unnest($1::uuid[], $2::text[], $3::text[]) v(id, name, server) on conflict do nothing")
            .bind(&ids).bind(&names).bind(&servers).bind(from).execute(&mut *db).await?;
        sqlx::query("insert into logs (id) select 'a/' || id from accounts where id = any($1) and server is not null on conflict do nothing").bind(&ids).execute(&mut *db).await?;
        sqlx::query("update accounts set vouched = true where id = any($1) and server = $2 and not vouched").bind(&ids).bind(from).execute(&mut *db).await?;
        let there: Vec<Uuid> = sqlx::query_scalar("select a.id from accounts a join unnest($1::uuid[], $2::text[]) v(id, name) on v.id = a.id and v.name = a.name").bind(&ids).bind(&names).fetch_all(&mut *db).await?;
        found.extend(there.into_iter().map(Id));
    }
    if !ours.is_empty() {
        let (ids, names): (Vec<Uuid>, Vec<String>) = ours.into_iter().unzip();
        let there: Vec<Uuid> = sqlx::query_scalar("select a.id from accounts a join unnest($1::uuid[], $2::text[]) v(id, name) on v.id = a.id and v.name = a.name where a.server is null").bind(ids).bind(names).fetch_all(&mut *db).await?;
        found.extend(there.into_iter().map(Id));
    }
    Ok(found)
}

pub async fn note_one(app: &App, db: &mut PgConnection, from: &str, person: &Account) -> Result<bool> {
    Ok(!note(app, db, from, std::slice::from_ref(person)).await?.is_empty())
}

/// New people a second from a server that came through a relay, and how many at once.
const COME: (f64, f64) = (0.2, 1000.0);

/// Someone a peer speaks for, as the rest of the server takes people.
pub async fn stand_in(app: &App, peer: &Peer, by: &Account, session: Id) -> Result<Who> {
    if !peer.owns(&by.name) {
        return Err(Code::Forbidden.into());
    }
    let there: Option<String> = sqlx::query_scalar("select name from accounts where id = $1 and vouched").bind(by.id.0).fetch_optional(&app.db).await?;
    if there.is_none_or(|name| app.full_name(&name) != by.name) {
        if !peer.room(app, "people", COME) {
            return Err(Code::SlowDown.into());
        }
        let mut tx = app.db.begin().await?;
        if !note_one(app, &mut tx, &peer.domain, by).await? {
            return Err(Code::Conflict.into());
        }
        tx.commit().await?;
    }
    Ok(Who { account: by.id, name: by.name.clone(), admin: false, session, confirmed: false, has_second: true, needs_second: false })
}

/// Which server each of these accounts is of. Those of this one are left out.
pub async fn servers(db: &mut PgConnection, accounts: &[Id]) -> Result<BTreeMap<String, Vec<Id>>> {
    let rows: Vec<(Uuid, String)> = sqlx::query_as("select id, server from accounts where id = any($1) and server is not null").bind(accounts.iter().map(|id| id.0).collect::<Vec<_>>()).fetch_all(db).await?;
    let mut all: BTreeMap<String, Vec<Id>> = BTreeMap::new();
    for (id, server) in rows {
        all.entry(server).or_default().push(Id(id));
    }
    Ok(all)
}

/// How this server shows one of its own people or someone it knows, or `None`.
pub async fn person(app: &App, db: &mut PgConnection, account: Id) -> Result<Option<Person>> {
    Ok(crate::posts::persons(app, db, &[account.0]).await?.pop())
}

/// Stores the public keys and the devices of someone of a peer, in place of what was here.
pub async fn store_keys(app: &App, db: &mut PgConnection, peer: &Peer, theirs: &PersonKeys) -> Result<()> {
    let PersonKeys { keys: AccountKeys { account, identity, archive, signed }, name, devices } = theirs;
    let sized = (identity.len(), archive.len(), signed.len()) == (32, 32, 64) && devices.iter().all(|each| each.device.account == *account && (each.device.key.len(), each.device.signed.len()) == (32, 64));
    if !peer.owns(name) || !sized || devices.len() > 1000 {
        return Err(Code::BadRequest.into());
    }
    if !note_one(app, db, &peer.domain, &Account { id: *account, name: name.clone() }).await? {
        return Err(Code::Conflict.into());
    }
    sqlx::query("insert into account_keys (account, identity, archive, signed) values ($1, $2, $3, $4) on conflict (account) do update set identity = $2, archive = $3, signed = $4")
        .bind(account.0).bind(&identity[..]).bind(&archive[..]).bind(&signed[..]).execute(&mut *db).await?;
    let (mut sessions, mut held, mut signs) = (Vec::new(), Vec::new(), Vec::new());
    for each in devices {
        sessions.push(each.device.session.0);
        held.push(each.device.key.to_vec());
        signs.push(each.device.signed.to_vec());
    }
    sqlx::query("delete from devices where account = $1 and here is null and not session = any($2)").bind(account.0).bind(&sessions).execute(&mut *db).await?;
    // A session that someone else has here isn't taken over.
    sqlx::query("insert into devices (session, account, key, signed) select session, $1, key, signed from unnest($2::uuid[], $3::bytea[], $4::bytea[]) v(session, key, signed)
        on conflict (session) do update set key = excluded.key, signed = excluded.signed where devices.account = $1 and devices.here is null")
        .bind(account.0).bind(&sessions).bind(&held).bind(&signs).execute(db).await?;
    Ok(())
}

/// The keys of people here, for a server that has someone in a Space with them.
pub async fn own_keys(app: &App, peer: &Peer, accounts: &[Id], claim: bool) -> Result<Answer> {
    if accounts.len() > 100 {
        return Err(Code::TooLarge.into());
    }
    if claim {
        // Packages are used up. One server can't take them all from everyone.
        for account in accounts {
            app.buckets.take(format!("claim {} {account}", peer.id), app.config.limits.claims)?;
        }
    }
    let mut tx = app.db.begin().await?;
    let near: Vec<Uuid> = sqlx::query_scalar("select a.id from accounts a where a.id = any($1) and a.server is null and exists (select from members m join members t on t.space = m.space join accounts o on o.id = t.account where m.account = a.id and o.server = $2)")
        .bind(accounts.iter().map(|id| id.0).collect::<Vec<_>>()).bind(&peer.domain).fetch_all(&mut *tx).await?;
    // No device here is the one that asks.
    let people = crate::queries::keys(app, &mut tx, &near, claim.then_some(peer.id)).await?;
    tx.commit().await?;
    Ok(Answer::DmKeys { people, group: 0, starts: None })
}

/// Asks the servers of these people for their keys, stores them and gives them. With `claim` a key package of
/// each device comes with them. People here are left out, and so are those whose server doesn't answer.
pub async fn keys_of(app: &App, accounts: &[Id], claim: bool) -> Result<Vec<PersonKeys>> {
    let servers = servers(&mut *app.db.acquire().await?, accounts).await?;
    let ask = async |(server, accounts): (String, Vec<Id>)| {
        let peer = app.peers.find(&server)?;
        let answer = send::ask(app, &peer, &PeerAsk::Keys { accounts: accounts.clone(), claim }, std::time::Duration::from_secs(5)).await.ok()?;
        let FromServer::Got { answer: Answer::DmKeys { people, .. }, .. } = answer else { return None };
        Some((peer, people.into_iter().filter(|person| accounts.contains(&person.keys.account)).collect::<Vec<_>>()))
    };
    let mut all = Vec::new();
    for (peer, people) in futures_util::future::join_all(servers.into_iter().map(ask)).await.into_iter().flatten() {
        let mut write = Write::begin(&app.db).await?;
        for person in people {
            store_keys(app, write.db(), &peer, &person).await?;
            all.push(person);
        }
        write.commit(app).await?;
    }
    Ok(all)
}
