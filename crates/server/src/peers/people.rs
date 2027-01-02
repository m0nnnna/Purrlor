//! People of other servers. Each has an account here that nobody can sign in to, so that everything about people
//! works for them as it is.
use std::{collections::{BTreeMap, BTreeSet, HashMap}, sync::PoisonError, time::Duration};

use purrlor_protocol::{Account, AccountKeys, Answer, Code, FromServer, Id, MAX_DISPLAY, PeerAsk, Person, PersonKeys};
use sqlx::{PgConnection, types::Uuid};
use tokio::time::Instant;

use super::{PATIENCE, Peer, send, sign::is_domain};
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

/// The keys of people here, for a server where someone writes to them.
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
    let ours: Vec<Uuid> = sqlx::query_scalar("select id from accounts where id = any($1) and server is null").bind(accounts.iter().map(|id| id.0).collect::<Vec<_>>()).fetch_all(&mut *tx).await?;
    // No device here is the one that asks.
    let people = crate::queries::keys(app, &mut tx, &ours, claim.then_some(peer.id)).await?;
    tx.commit().await?;
    Ok(Answer::DmKeys { people, group: 0, starts: None })
}

/// Asks the servers of these people for their keys, stores them and gives them. With `claim` a key package of
/// each device comes with them. People here are left out, and so are those whose server doesn't answer.
pub async fn keys_of(app: &App, accounts: &[Id], claim: bool) -> Result<Vec<PersonKeys>> {
    let servers = servers(&mut *app.db.acquire().await?, accounts).await?;
    let ask = async |(server, accounts): (String, Vec<Id>)| {
        let peer = app.peers.find(&server)?;
        let answer = send::ask(app, &peer, &PeerAsk::Keys { accounts: accounts.clone(), claim }, Duration::from_secs(5)).await.ok()?;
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

/// People that are found here, and by each other server, and by all of those.
const FOUND: usize = 20;
const EACH: usize = 10;
const MOST: usize = 50;
/// How long another server may take to find someone. Whoever looks is still typing.
const QUICK: Duration = Duration::from_millis(2500);
/// Times a second a server may look for people here, and how many at once.
const LOOKS: (f64, f64) = (20.0, 200.0);

/// What someone typed to find people by.
#[derive(Debug, PartialEq)]
struct Wanted {
    /// A part of a name, or of what someone likes to be called.
    part: String,
    /// The beginning of their server's name, if it was typed too.
    server: Option<String>,
}

impl Wanted {
    fn read(text: &str) -> Option<Self> {
        let text: String = text.trim().trim_start_matches('@').to_lowercase().chars().take(320).collect();
        let (part, server) = match text.split_once(':') {
            Some((part, server)) => (part.trim(), Some(server.trim().to_owned())),
            None => (text.as_str(), None),
        };
        (!part.is_empty()).then(|| Self { part: part.to_owned(), server })
    }

    fn may_be_of(&self, domain: &str) -> bool {
        self.server.as_deref().is_none_or(|server| domain.starts_with(server))
    }
}

/// Accounts here that fit, the best first: the very name, then those that begin so, then the rest. `viewer` doesn't find
/// themself, nor anyone when one of the two has blocked the other.
async fn matching(app: &App, db: &mut PgConnection, wanted: &Wanted, viewer: Option<Id>, ours: bool, most: usize) -> Result<Vec<Person>> {
    let found: Vec<Uuid> = sqlx::query_scalar(
        "select id from (
            select a.id, a.name, split_part(a.name, ':', 1) as short, lower(coalesce(o.display, '')) as display, coalesce(a.server, $2) as at, a.server is null as ours
            from accounts a left join profiles o on o.account = a.id
            where a.gone is null and a.vouched and (a.server is null or not $4) and a.id is distinct from $5
        ) v
        where (position($1 in short) > 0 or position($1 in display) > 0) and ($3::text is null or starts_with(at, $3))
            and not exists (select from blocks b where (b.account = v.id and b.blocked = $5) or (b.account = $5 and b.blocked = v.id))
        order by short <> $1, not starts_with(short, $1), not starts_with(display, $1), not ours, length(short), name limit $6",
    ).bind(&wanted.part).bind(&app.config.domain).bind(&wanted.server).bind(ours).bind(viewer.map(|id| id.0)).bind(most as i64).fetch_all(&mut *db).await?;
    let mut people = crate::posts::persons(app, db, &found).await?;
    people.sort_by_key(|person| found.iter().position(|id| *id == person.account.0));
    Ok(people)
}

/// People of this server and those it knows, for someone who is typing a name.
pub async fn find_here(app: &App, db: &mut PgConnection, who: &Who, text: &str) -> Result<Vec<Person>> {
    let Some(wanted) = Wanted::read(text) else { return Ok(Vec::new()) };
    matching(app, db, &wanted, Some(who.account), false, FOUND).await
}

/// Our own people, for a server where someone is typing a name.
pub async fn find_for(app: &App, peer: &Peer, text: &str) -> Result<Answer> {
    app.buckets.take(format!("look {}", peer.id), LOOKS)?;
    let people = match Wanted::read(text) {
        Some(wanted) => matching(app, &mut *app.db.acquire().await?, &wanted, None, true, EACH).await?,
        None => Vec::new(),
    };
    Ok(Answer::Found { people })
}

/// How to show our own people, for a server whose people see them.
pub async fn faces_for(app: &App, peer: &Peer, names: &[String]) -> Result<Answer> {
    if names.len() > 100 {
        return Err(Code::TooLarge.into());
    }
    app.buckets.take(format!("look {}", peer.id), LOOKS)?;
    let names: Vec<String> = names.iter().map(|name| app.stored_name(name)).collect();
    let mut db = app.db.acquire().await?;
    let found: Vec<Uuid> = sqlx::query_scalar("select id from accounts where name = any($1) and server is null and gone is null").bind(names).fetch_all(&mut *db).await?;
    Ok(Answer::Found { people: crate::posts::persons(app, &mut db, &found).await? })
}

/// How long what is known here of how someone elsewhere looks isn't asked for again.
const LOOKED: Duration = Duration::from_secs(60 * 60);

/// Asks the servers of these people how they look now, if that is a while ago. Nobody waits for it: apps that show them
/// are told when something is new.
pub fn look_again<'a>(app: &App, names: impl Iterator<Item = &'a str>) {
    let mut wanted: HashMap<String, Vec<String>> = HashMap::new();
    {
        let mut looked = app.peers.looked.lock().unwrap_or_else(PoisonError::into_inner);
        if looked.len() > 20_000 {
            looked.retain(|_, at| at.elapsed() < LOOKED);
        }
        for name in names {
            let Some((_, server)) = name.split_once(':') else { continue };
            if looked.get(name).is_none_or(|at| at.elapsed() >= LOOKED) {
                looked.insert(name.to_owned(), Instant::now());
                wanted.entry(server.to_owned()).or_default().push(app.full_name(name));
            }
        }
    }
    for (server, names) in wanted {
        let Some(peer) = app.peers.find(&server).filter(|peer| peer.is_up()) else {
            forget(app, &names);
            continue;
        };
        let app = app.clone();
        tokio::spawn(async move {
            match send::ask(&app, &peer, &PeerAsk::Faces { names: names.clone() }, QUICK).await {
                Ok(FromServer::Got { answer: Answer::Found { people }, .. }) => {
                    for person in people.into_iter().filter(|person| names.contains(&person.name)) {
                        if let Err(error) = keep_face(&app, &peer, &person).await {
                            tracing::debug!("how someone of {} looks: {error:?}", peer.domain);
                        }
                    }
                }
                // Too old to know the question, or away. Asked again in an hour, or sooner if it wasn't there.
                Ok(_) => {}
                Err(_) => forget(&app, &names),
            }
        });
    }
}

/// Makes sure that someone of another server is known here, by asking theirs.
pub async fn meet(app: &App, name: &str) -> Result<()> {
    let stored = app.stored_name(name);
    let Some((_, server)) = stored.split_once(':') else { return Ok(()) };
    let known: bool = sqlx::query_scalar("select exists (select from accounts where name = $1 and vouched)").bind(&stored).fetch_one(&app.db).await?;
    if known {
        return Ok(());
    }
    let peer = app.peers.find(server).ok_or(Code::NotFound)?;
    let full = app.full_name(&stored);
    if let FromServer::Got { answer: Answer::Found { people }, .. } = send::ask(app, &peer, &PeerAsk::Faces { names: vec![full.clone()] }, PATIENCE).await?
        && let Some(person) = people.into_iter().find(|person| person.name == full)
    {
        keep_face(app, &peer, &person).await?;
    }
    Ok(())
}

fn forget(app: &App, names: &[String]) {
    let mut looked = app.peers.looked.lock().unwrap_or_else(PoisonError::into_inner);
    for name in names {
        looked.remove(&app.stored_name(name));
    }
}

async fn keep_face(app: &App, peer: &Peer, person: &Person) -> Result<()> {
    let mut tx = app.db.begin().await?;
    super::news::store_person(app, &mut tx, peer, person).await?;
    tx.commit().await?;
    Ok(())
}

/// What a server may say it found: its own people and nobody else's, and nothing of theirs that opens anything.
fn believed(peer: &str, people: Vec<Person>) -> Vec<Person> {
    people.into_iter().take(EACH).filter(|person| parts(&person.name).is_some_and(|(_, server)| server == peer))
        .map(|person| Person { display: person.display.chars().filter(|each| !each.is_control()).take(MAX_DISPLAY).collect(), avatar: None, color: None, ..person }).collect()
}

/// Asks all the servers this one knows, at the same time. One that is away, slow or too old to know the question
/// finds nobody. What they say isn't kept: whoever is picked is looked up by their name.
pub async fn find_elsewhere(app: &App, who: &Who, text: &str) -> Result<Vec<Person>> {
    // A single letter would be asked of everyone, and say nothing.
    let Some(wanted) = Wanted::read(text).filter(|wanted| wanted.part.chars().count() > 1 || wanted.server.is_some()) else { return Ok(Vec::new()) };
    let ask = async |peer: std::sync::Arc<Peer>| {
        let asked = PeerAsk::Find { text: wanted.part.clone() };
        match send::ask(app, &peer, &asked, QUICK).await.ok()? {
            FromServer::Got { answer: Answer::Found { people }, .. } => Some(believed(&peer.domain, people)),
            _ => None,
        }
    };
    let peers = app.peers.list().into_iter().filter(|peer| peer.is_up() && wanted.may_be_of(&peer.domain));
    let found: Vec<Vec<Person>> = futures_util::future::join_all(peers.map(ask)).await.into_iter().flatten().collect();
    let blocked: BTreeSet<String> = sqlx::query_scalar("select a.name from blocks b join accounts a on a.id = b.blocked where b.account = $1").bind(who.account.0).fetch_all(&app.db).await?.into_iter().map(|name: String| app.full_name(&name)).collect();
    // The best of each server first, so that none of them fills the list.
    let mut turns: Vec<_> = found.into_iter().map(Vec::into_iter).collect();
    let mut people = Vec::new();
    while people.len() < MOST && !turns.is_empty() {
        turns.retain_mut(|turn| match turn.next() {
            Some(person) => {
                if !blocked.contains(&person.name) {
                    people.push(person);
                }
                true
            }
            None => false,
        });
    }
    people.truncate(MOST);
    Ok(people)
}

/// Our own public Spaces, for a server where someone looks for one.
pub async fn spaces_for(app: &App, peer: &Peer, text: &str, skip: u32) -> Result<Answer> {
    app.buckets.take(format!("look {}", peer.id), LOOKS)?;
    let (spaces, more) = crate::queries::open_spaces(app, &mut *app.db.acquire().await?, text, skip, None).await?;
    Ok(Answer::Spaces { spaces, more, servers: vec![] })
}

/// Spaces that the servers this one knows let anyone join, asked for like people. Those with the most people first. Of
/// each a few, or a whole page of the one that is meant.
pub async fn spaces_elsewhere(app: &App, text: &str, only: Option<&str>, skip: u32) -> Result<Answer> {
    let text: String = text.trim().chars().take(100).collect();
    let ask = async |peer: std::sync::Arc<Peer>| match send::ask(app, &peer, &PeerAsk::Spaces { text: text.clone(), skip: if only.is_some() { skip } else { 0 } }, QUICK).await.ok()? {
        FromServer::Got { answer: Answer::Spaces { spaces, more, .. }, .. } => Some((peer, spaces, more)),
        _ => None,
    };
    let peers: Vec<_> = app.peers.list().into_iter().filter(|peer| peer.is_up()).collect();
    let mut servers: Vec<String> = peers.iter().map(|peer| peer.domain.clone()).collect();
    servers.sort_unstable();
    let found: Vec<_> = futures_util::future::join_all(peers.into_iter().filter(|peer| only.is_none_or(|only| peer.domain == only)).map(ask)).await.into_iter().flatten().collect();
    let (mut all, mut more, each) = (Vec::new(), false, if only.is_some() { MOST } else { EACH });
    let mut tx = app.db.begin().await?;
    for (peer, spaces, further) in found {
        more |= further || spaces.len() > each;
        let fine = spaces.into_iter().take(each).filter(|(space, _)| space.public && space.dm.is_none() && space.server.is_none() && !space.name.trim().is_empty());
        for (space, people) in fine {
            // One that says it is one of ours, or another server's, isn't what it says.
            let other: Option<bool> = sqlx::query_scalar("select home is distinct from $2 from spaces where id = $1").bind(space.id.0).bind(&peer.domain).fetch_optional(&mut *tx).await?;
            if other == Some(true) {
                continue;
            }
            let plain = |text: &str, most: usize| text.chars().filter(|each| !each.is_control()).take(most).collect::<String>();
            let space = purrlor_protocol::Space { name: plain(&space.name, 100), description: plain(&space.description, 1000), ..space };
            all.push((super::copy::as_here(app, &mut tx, &peer, &space).await?, people.max(0)));
        }
    }
    tx.commit().await?;
    all.sort_by_key(|(_, people)| std::cmp::Reverse(*people));
    more |= all.len() > MOST;
    all.truncate(MOST);
    Ok(Answer::Spaces { spaces: all, more, servers })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_typed_is_read_as_a_name() {
        let read = |text: &str| Wanted::read(text).map(|wanted| (wanted.part, wanted.server));
        assert_eq!(read(" @Lun "), Some(("lun".into(), None)));
        assert_eq!(read("luna:other.ex"), Some(("luna".into(), Some("other.ex".into()))));
        assert_eq!(read("luna:"), Some(("luna".into(), Some(String::new()))));
        assert_eq!((read(""), read(" @ "), read(":other.example")), (None, None, None));
        assert!(Wanted::read("luna:oth").is_some_and(|wanted| wanted.may_be_of("other.example") && !wanted.may_be_of("purr.example")));
    }

    #[test]
    fn a_server_finds_only_its_own_people() {
        let person = |name: &str, display: &str| Person { account: Id::new(), name: name.into(), display: display.into(), avatar: Some("other.example/x".into()), color: Some("red".into()) };
        let told = vec![person("@luna:other.example", &format!("Lu\u{202e}\n{}", "x".repeat(MAX_DISPLAY))), person("@mochi:purr.example", ""), person("@luna:sub.other.example", ""), person("luna:other.example", ""), person("@LUNA:other.example", ""), person("@a b:other.example", "")];
        let shown = believed("other.example", told);
        assert_eq!(shown.iter().map(|person| person.name.as_str()).collect::<Vec<_>>(), ["@luna:other.example"]);
        assert!(shown[0].avatar.is_none() && shown[0].color.is_none() && shown[0].display.chars().count() == MAX_DISPLAY && !shown[0].display.contains('\n'));
        assert_eq!(believed("other.example", (0..100).map(|n| person(&format!("@luna{n}:other.example"), "")).collect()).len(), EACH);
    }
}
