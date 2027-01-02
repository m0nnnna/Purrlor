//! Passing on what people here do and ask to the servers where those things live.
use std::{collections::BTreeSet, sync::Arc, time::Duration};

use purrlor_protocol::{Account, Action, Answer, Code, Feed, File, FromServer, Happened, Id, LogId, PeerAsk, Post, Query, Remark, Reported, Told, decode, encode};
use reqwest::Url;
use sqlx::{PgConnection, types::Uuid};
use tokio::time::{Instant, sleep, timeout, timeout_at};

use super::{PATIENCE, Peer, files, malformed, news, people, sign};
use crate::{App, auth::sessions::Who, error::{Error, Result}, here, hub::Writes, log::now, notify::Job, posts::{self, Opens}, queries, read};

/// How long the copy of something may take to arrive after its server has said that it is done.
const ARRIVES: Duration = Duration::from_secs(10);

/// Invites a second that a server which came through a relay may tell of, and how many at once.
const INVITES: (f64, f64) = (0.2, 100.0);

/// Where something lives.
pub enum Route {
    Here,
    /// Nothing here has this name. It may be a copy that is still on its way.
    Unknown,
    There(Arc<Peer>),
    /// On a server that is no peer now.
    Lost,
}

fn to(app: &App, server: Option<&str>) -> Route {
    match server {
        None => Route::Here,
        // A link to a server has its address in it, which can differ from its name.
        Some(server) if server == app.config.domain || super::is_at(&app.config.origin, server) => Route::Here,
        Some(server) => app.peers.find(server).or_else(|| app.peers.list().into_iter().find(|peer| Url::parse(&peer.origin).is_ok_and(|url| super::is_at(&url, server)))).map_or(Route::Lost, Route::There),
    }
}

async fn of_space(app: &App, space: Id) -> Result<Route> {
    let home: Option<Option<String>> = sqlx::query_scalar("select home from spaces where id = $1").bind(space.0).fetch_optional(&app.db).await?;
    Ok(home.map_or(Route::Unknown, |home| to(app, home.as_deref())))
}

async fn of_post(app: &App, post: Id) -> Result<Route> {
    let home: Option<Option<String>> = sqlx::query_scalar("select home from posts where id = $1 union all select home from posts_away where post = $1 limit 1").bind(post.0).fetch_optional(&app.db).await?;
    Ok(home.map_or(Route::Unknown, |home| to(app, home.as_deref())))
}

/// A Space whose posts people who aren't in it see: here, or known only by those.
async fn of_open(app: &App, space: Id) -> Result<Route> {
    let there = of_space(app, space).await?;
    if !matches!(there, Route::Unknown) {
        return Ok(there);
    }
    let home: Option<Option<String>> = sqlx::query_scalar("select home from space_follows where space = $1 and home is not null union all select home from posts where of_space = $1 limit 1").bind(space.0).fetch_optional(&app.db).await?;
    Ok(home.map_or(Route::Unknown, |home| to(app, home.as_deref())))
}

async fn of_person(app: &App, account: Id) -> Result<Route> {
    let server: Option<Option<String>> = sqlx::query_scalar("select server from accounts where id = $1").bind(account.0).fetch_optional(&app.db).await?;
    Ok(server.map_or(Route::Unknown, |server| to(app, server.as_deref())))
}

/// Whether an admin does this to a post of another server for this server only: what is in no Space, and not
/// their own.
pub async fn for_here(db: &mut PgConnection, who: &Who, action: &Action) -> Result<bool> {
    let post = match action {
        Action::NsfwMark { about: Reported::Post { post }, .. } | Action::PostHide { post, .. } if who.admin => post,
        _ => return Ok(false),
    };
    Ok(sqlx::query_scalar("select exists (select from posts where id = $1 and home is not null and space is null and account <> $2)").bind(post.0).bind(who.account.0).fetch_one(db).await?)
}

/// Where something is done.
pub async fn route(app: &App, who: &Who, action: &Action) -> Result<Route> {
    if app.peers.none() && !matches!(action, Action::SpaceJoin { server: Some(_), .. }) {
        return Ok(Route::Here);
    }
    if let Some(space) = action.space() {
        let there = of_space(app, space).await?;
        // They are out of it already, and only asked again because no answer came.
        let out = matches!((&there, action), (Route::Unknown, Action::SpaceLeave { .. }));
        return Ok(if out { Route::Here } else { there });
    }
    if let Some(post) = action.post() {
        if for_here(&mut *app.db.acquire().await?, who, action).await? {
            return Ok(Route::Here);
        }
        return of_post(app, post).await;
    }
    match action {
        // To those who look after the Space, wherever that is. Anything else is for this server's own admins, and so
        // is a DM: the other server may be the one that is complained about.
        Action::ReportCreate { about: Reported::Message { space, .. }, .. } => {
            let dm: bool = sqlx::query_scalar("select exists (select from spaces where id = $1 and dm is not null)").bind(space.0).fetch_one(&app.db).await?;
            if dm { Ok(Route::Here) } else { of_space(app, *space).await }
        }
        Action::ReportCreate { about: Reported::Post { post } | Reported::Comment { post, .. }, .. } => {
            let space: Option<Uuid> = sqlx::query_scalar("select space from posts where id = $1 and space is not null").bind(post.0).fetch_optional(&app.db).await?;
            match space {
                Some(space) => of_space(app, Id(space)).await,
                None => Ok(Route::Here),
            }
        }
        Action::SpaceJoin { server: Some(server), .. } => Ok(to(app, Some(server))),
        Action::SpaceJoin { space, .. } => Ok(match of_space(app, *space).await? {
            Route::Unknown => Route::Here,
            there => there,
        }),
        // Both sides have to find the same one, also when they start it at the same moment.
        Action::DmStart { people, .. } if people.len() == 1 => {
            let first = people[0].min(who.account);
            of_person(app, first).await
        }
        Action::FollowPerson { account, .. } | Action::CommissionAgree { account, .. } | Action::CommissionWait { account, .. } | Action::GuestbookSign { account, .. } | Action::GuestbookRemove { account, .. } => of_person(app, *account).await,
        // Of one they aren't in, its server has to know that someone here wants its posts.
        Action::FollowSpace { space, server, .. } => {
            let inside: bool = sqlx::query_scalar("select exists (select from members where space = $1 and account = $2)").bind(space.0).bind(who.account.0).fetch_one(&app.db).await?;
            Ok(match (of_open(app, *space).await?, server) {
                (Route::There(_), _) if inside => Route::Here,
                (Route::Unknown, Some(server)) => to(app, Some(server)),
                // To be let go of here, at least.
                (Route::Lost, _) => Route::Here,
                (there, _) => there,
            })
        }
        // These are about something here, which may be a copy that is still coming.
        Action::PostsSeen { space, .. } | Action::NewsSeen { space, .. } | Action::Read { space, .. } | Action::NotifyLevel { space, .. } | Action::DmAway { space, .. } => Ok(match of_space(app, *space).await? {
            Route::Unknown => Route::Unknown,
            _ => Route::Here,
        }),
        _ => Ok(Route::Here),
    }
}

/// What someone of another server may do here at all: things with what lives here, and nothing as if they lived here.
pub fn may_come(action: &Action) -> bool {
    let theirs = matches!(action, Action::SpaceJoin { .. } | Action::FollowPerson { .. } | Action::FollowSpace { .. } | Action::CommissionAgree { .. } | Action::CommissionWait { .. } | Action::GuestbookSign { .. } | Action::GuestbookRemove { .. } | Action::ReportCreate { about: Reported::Message { .. } | Reported::Post { .. } | Reported::Comment { .. }, .. });
    theirs || action.space().is_some() || action.post().is_some() || matches!(action, Action::DmStart { people, .. } if people.len() == 1)
}

/// Where something is asked for.
pub async fn route_query(app: &App, query: &Query) -> Result<Route> {
    if app.peers.none() && !matches!(query, Query::Invite { server: Some(_), .. }) {
        return Ok(Route::Here);
    }
    match query {
        Query::Reports { space: Some(space), .. } | Query::Webhooks { space, .. } | Query::Words { space } | Query::News { space } | Query::Attending { space, .. } | Query::Message { space, .. } | Query::Versions { space, .. } | Query::Pins { space, .. } | Query::Thread { space, .. } | Query::Threads { space, .. } => of_space(app, *space).await,
        Query::Invites { space } | Query::Bans { space } | Query::Audit { space, .. } | Query::DmKeys { space, .. } | Query::Voice { space, .. } => of_space(app, *space).await,
        Query::Feed { feed: Feed::Space(space), .. } => of_open(app, *space).await,
        Query::Invite { server, .. } => Ok(to(app, server.as_deref())),
        Query::Feed { feed: Feed::Person(person), .. } | Query::Guestbook { account: person, .. } | Query::Circle { account: person, .. } | Query::Picked { account: person, .. } => of_person(app, *person).await,
        Query::Post { post } | Query::Comments { post, .. } | Query::Likes { post, .. } => of_post(app, *post).await,
        Query::Profile { name } => Ok(match app.stored_name(name).split_once(':') {
            Some((_, server)) => to(app, Some(server)),
            None => Route::Here,
        }),
        _ => Ok(Route::Here),
    }
}

pub fn may_ask(query: &Query) -> bool {
    matches!(query, Query::Reports { space: Some(_), .. } | Query::Webhooks { .. } | Query::Words { .. } | Query::News { .. } | Query::Attending { .. } | Query::Message { .. } | Query::Versions { .. } | Query::Pins { .. } | Query::Thread { .. } | Query::Threads { .. } | Query::Invites { .. } | Query::Bans { .. } | Query::Audit { .. } | Query::DmKeys { .. } | Query::Voice { .. } | Query::Invite { .. } | Query::Post { .. } | Query::Comments { .. } | Query::Likes { .. } | Query::Profile { .. } | Query::Guestbook { .. } | Query::Circle { .. } | Query::Picked { .. }
        | Query::Feed { feed: Feed::Space(_) | Feed::Person(_), .. })
}

/// Before something is done here with the keys of people elsewhere or with a comment there, asks for those that aren't here.
pub async fn ready(app: &App, who: &Who, action: &Action) -> Result<()> {
    if let Some(name) = stranger(app, action) {
        people::meet(app, name).await?;
    }
    if let Action::CommentRepost { of, comment, .. } = action && let Route::There(peer) = of_post(app, *of).await? {
        fetch_comment(app, &peer, *of, *comment).await?;
    }
    let missing = missing_keys(app, who, action).await?;
    if !missing.is_empty() {
        people::keys_of(app, &missing, false).await?;
    }
    Ok(())
}

/// Someone of another server who is named in it, and may not be known here yet.
pub fn stranger<'a>(app: &App, action: &'a Action) -> Option<&'a str> {
    match action {
        Action::MemberInvite { name, .. } if app.stored_name(name).contains(':') => Some(name),
        _ => None,
    }
}

/// Asks for a comment on a post of another server, to show it in one here. Away, what is known of it still counts.
async fn fetch_comment(app: &App, peer: &Arc<Peer>, post: Id, comment: Id) -> Result<()> {
    let answer = match ask(app, peer, &PeerAsk::Comment { post, comment }, PATIENCE).await {
        Ok(FromServer::Got { answer: Answer::Post { post, mut comments, .. }, .. }) => comments.pop().map(|comment| (post, comment)),
        Ok(_) => None,
        Err(error) => {
            let known: bool = sqlx::query_scalar("select exists (select from comments_away where comment = $1)").bind(comment.0).fetch_one(&app.db).await?;
            return if known && error.0.code == Code::HomeOffline { Ok(()) } else { Err(error) };
        }
    };
    let (on, there) = answer.filter(|(on, there)| on.id == post && there.id == comment).ok_or_else(|| malformed(peer, "another comment"))?;
    let _turn = peer.turn("news".into()).await;
    let mut tx = app.db.begin().await?;
    // So that it can be opened, and is known to be that server's.
    if let Err(error) = news::store_post(app, &mut tx, peer, &on).await && error.0.code == Code::ServerError {
        return Err(error);
    }
    let remark = Remark { post, to: on.by, audience: on.audience, open: on.open.is_some(), comment: there };
    if !news::store_remark(app, &mut tx, peer, &remark).await? {
        return Err(malformed(peer, "a comment that isn't its own"));
    }
    tx.commit().await?;
    Ok(())
}

/// Whether something that is done here takes something from another server first.
pub async fn takes_more(app: &App, who: &Who, action: &Action) -> Result<bool> {
    if let Action::CommentRepost { of, .. } = action {
        return Ok(!app.peers.none() && matches!(of_post(app, *of).await?, Route::There(_)));
    }
    Ok(!missing_keys(app, who, action).await?.is_empty())
}

/// Whose keys it needs, that are on another server and not here.
async fn missing_keys(app: &App, who: &Who, action: &Action) -> Result<Vec<Id>> {
    if app.peers.none() {
        return Ok(Vec::new());
    }
    let people: Vec<Id> = match action {
        Action::DmStart { people, .. } | Action::DmAdd { people, .. } => people.iter().copied().chain([who.account]).collect(),
        Action::MessageSend { secret: Some(_), .. } | Action::MessageEdit { secret: Some(_), .. } => vec![who.account],
        _ => return Ok(Vec::new()),
    };
    let missing: Vec<Uuid> = sqlx::query_scalar("select a.id from accounts a where a.id = any($1) and a.server is not null and (not exists (select from account_keys where account = a.id) or (a.id = $2 and not exists (select from devices where session = $3)))")
        .bind(people.iter().map(|id| id.0).collect::<Vec<_>>()).bind(who.account.0).bind(who.session.0).fetch_all(&app.db).await?;
    Ok(missing.into_iter().map(Id).collect())
}

/// One signed request to a server, and its answer.
pub async fn ask(app: &App, peer: &Peer, ask: &PeerAsk, patience: Duration) -> Result<FromServer> {
    if !peer.is_up() {
        return Err(Code::HomeOffline.into());
    }
    let (address, body) = (format!("{}/api/v1/peer/ask", peer.origin), encode(ask));
    let headers = sign::sign(&app.peers.key, &app.config.domain, "POST", &address, &body, now() / 1000);
    let asked = async {
        let answer = app.peers.http(peer).post(&address).headers(headers).body(body).send().await.ok()?;
        if !answer.status().is_success() {
            tracing::warn!("{} doesn't take a request: {}", peer.domain, answer.status());
            return None;
        }
        let mut answer = answer;
        let mut bytes = Vec::new();
        while let Some(part) = answer.chunk().await.ok()? {
            bytes.extend_from_slice(&part);
            if bytes.len() > purrlor_protocol::MAX_PEER_FRAME {
                return None;
            }
        }
        Some(bytes)
    };
    let bytes = timeout(patience, asked).await.ok().flatten().ok_or(Code::HomeOffline)?;
    match decode(&bytes).map_err(|_| malformed(peer, "an answer that doesn't read"))? {
        FromServer::Error { failure, .. } => Err(Error(match failure.code {
            // About the asking server and not about the person, whose app would act on it.
            Code::SignedOut | Code::NeedsSecond | Code::StepUp | Code::TooOld | Code::Unknown => Code::HomeOffline.into(),
            _ => failure,
        })),
        answer => Ok(answer),
    }
}

fn account(who: &Who) -> Account {
    Account { id: who.account, name: who.name.clone() }
}

/// Has something done where it lives, and waits until that shows here.
pub async fn forward(app: &App, peer: &Arc<Peer>, who: &Who, action: Action) -> Result<(LogId, i64)> {
    app.buckets.take(format!("away {}", who.account), app.config.limits.actions)?;
    if !peer.is_up() {
        return Err(Code::HomeOffline.into());
    }
    let joins = match &action {
        Action::SpaceJoin { space, .. } | Action::DmStart { space, .. } => Some(*space),
        _ => None,
    };
    if let Some(space) = joins {
        // First, or the copy could be here before it is known that they want it.
        sqlx::query("insert into joins (space, account) values ($1, $2) on conflict (space, account) do update set since = default").bind(space.0).bind(who.account.0).execute(&app.db).await?;
    }
    if let Action::PostCreate { post, .. } | Action::CommentRepost { post, .. } | Action::PostLike { post, .. } | Action::CommentCreate { post, .. } = &action {
        // Before it is asked: it may be done and the answer lost.
        sqlx::query("insert into posts_away (post, home) values ($1, $2) on conflict do nothing").bind(post.0).bind(&peer.domain).execute(&app.db).await?;
    }
    let known = files::known(app, peer, who, &action.media()).await?;
    let answer = ask(app, peer, &PeerAsk::Do { by: account(who), session: who.session, action: action.clone(), known }, PATIENCE).await;
    let (log, n) = match answer {
        Ok(FromServer::Done { log, n, .. }) => (log, n),
        Ok(_) => return Err(malformed(peer, "an answer to something else")),
        Err(error) => {
            if let Some(space) = joins && !error.0.code.may_pass() {
                sqlx::query("delete from joins j where space = $1 and account = $2 and not exists (select from members m where m.space = j.space and m.account = j.account)").bind(space.0).bind(who.account.0).execute(&app.db).await?;
            }
            return Err(error);
        }
    };
    if let LogId::Space(space) = log {
        if let Some(asked) = joins {
            if space != asked {
                sqlx::query("delete from joins where space = $1 and account = $2").bind(asked.0).bind(who.account.0).execute(&app.db).await?;
            }
            sqlx::query("insert into joins (space, account, since) values ($1, $2, $3) on conflict (space, account) do update set since = $3").bind(space.0).bind(who.account.0).bind(n).execute(&app.db).await?;
        }
        arrived(app, peer, space, n, joins.is_some()).await?;
        if joins.is_some() {
            // Taken out again while the answer was on its way.
            sqlx::query("delete from joins j using logs l where j.space = $1 and j.account = $2 and l.id = $3 and l.last >= j.since and not exists (select from members m where m.space = j.space and m.account = j.account)")
                .bind(space.0).bind(who.account.0).bind(log.to_string()).execute(&app.db).await?;
        }
    }
    after(app, peer, who, &action).await?;
    match log {
        LogId::Space(_) => Ok((log, n)),
        // Theirs there. Here they have their own.
        LogId::Account(_) => own_log(app, who).await,
    }
}

async fn own_log(app: &App, who: &Who) -> Result<(LogId, i64)> {
    let mine = LogId::Account(who.account);
    Ok((mine, sqlx::query_scalar("select last from logs where id = $1").bind(mine.to_string()).fetch_one(&app.db).await?))
}

/// Waits until the copy of a Space has what was done, the event of this number. Someone who joins waits for there
/// to be a copy, too.
async fn arrived(app: &App, peer: &Peer, space: Id, n: i64, joins: bool) -> Result<()> {
    let (until, mut arrived) = (Instant::now() + ARRIVES, peer.arrived.subscribe());
    loop {
        arrived.borrow_and_update();
        let last: Option<i64> = sqlx::query_scalar("select l.last from logs l join spaces s on s.id = $2 where l.id = $1 and s.home = $3").bind(LogId::Space(space).to_string()).bind(space.0).bind(&peer.domain).fetch_optional(&app.db).await?;
        if last.map_or(!joins, |last| last >= n) || !matches!(timeout_at(until, arrived.changed()).await, Ok(Ok(()))) {
            return Ok(());
        }
    }
}

/// What someone's own server keeps of something they did elsewhere.
async fn after(app: &App, peer: &Arc<Peer>, who: &Who, action: &Action) -> Result<()> {
    match action {
        Action::FollowPerson { account, following } => {
            if *following {
                sqlx::query("insert into follows (account, person) select $1, id from accounts where id = $2 on conflict do nothing").bind(who.account.0).bind(account.0).execute(&app.db).await?;
                later(app, who, Query::Feed { feed: Feed::Person(*account), before: None, files: false, videos: false, mine: false });
            } else {
                sqlx::query("delete from follows where account = $1 and person = $2").bind(who.account.0).bind(account.0).execute(&app.db).await?;
            }
        }
        Action::FollowSpace { space, following, .. } => {
            if *following {
                sqlx::query("insert into space_follows (space, account, home) values ($1, $2, $3) on conflict do nothing").bind(space.0).bind(who.account.0).bind(&peer.domain).execute(&app.db).await?;
                later(app, who, Query::Feed { feed: Feed::Space(*space), before: None, files: false, videos: false, mine: false });
            } else {
                sqlx::query("delete from space_follows where space = $1 and account = $2").bind(space.0).bind(who.account.0).execute(&app.db).await?;
            }
        }
        Action::CommissionWait { account, on } => {
            let query = if *on { "insert into commission_waits (account, artist) select $1, id from accounts where id = $2 on conflict do nothing" } else { "delete from commission_waits where account = $1 and artist = $2" };
            sqlx::query(query).bind(who.account.0).bind(account.0).execute(&app.db).await?;
        }
        Action::SpaceJoin { space, .. } => later(app, who, Query::Feed { feed: Feed::Space(*space), before: None, files: false, videos: false, mine: false }),
        Action::PostCreate { post, .. } | Action::CommentRepost { post, .. } => {
            // So that it is there when they look.
            let _ = answer(app, peer, who, Query::Post { post: *post }).await;
        }
        Action::PostLike { post, liked: true } => { sqlx::query("insert into post_likes (post, account) select id, $2 from posts where id = $1 for key share on conflict do nothing").bind(post.0).bind(who.account.0).execute(&app.db).await?; }
        Action::PostLike { post, .. } => { sqlx::query("delete from post_likes where post = $1 and account = $2").bind(post.0).bind(who.account.0).execute(&app.db).await?; }
        Action::PostDelete { post } => news::forget_post(app, peer, *post).await?,
        _ => {}
    }
    Ok(())
}

/// Fetches a page of posts, which keeps them here.
fn later(app: &App, who: &Who, query: Query) {
    let (app, who) = (app.clone(), who.clone());
    tokio::spawn(async move {
        if let Ok(Route::There(peer)) = route_query(&app, &query).await
            && let Err(error) = answer(&app, &peer, &who, query).await
        {
            tracing::debug!("posts of {}: {:?}", peer.domain, error.0.code);
        }
    });
}

/// Asks the server where something lives, and keeps what it shows.
pub async fn answer(app: &App, peer: &Arc<Peer>, who: &Who, query: Query) -> Result<Answer> {
    app.buckets.take(format!("read {}", who.account), app.config.limits.reads)?;
    let about = match &query {
        Query::Comments { post, .. } => Some(*post),
        _ => None,
    };
    let asked = PeerAsk::Get { by: account(who), session: who.session, query: query.clone() };
    let mut tries = 0;
    loop {
        let mark = peer.mark();
        return match ask(app, peer, &asked, PATIENCE).await {
            Ok(FromServer::Got { answer, .. }) => {
                // No news is taken while this is stored.
                let _turn = peer.turn("news".into()).await;
                // News that came while this was on its way is newer than it, and is all there will be of that.
                let stale = peer.changed_since(mark, &named(&answer));
                tries += 1;
                if !stale.is_empty() && tries < 3 {
                    continue;
                }
                localised(app, peer, who, about, answer, &stale).await
            }
            Ok(_) => Err(malformed(peer, "an answer to something else")),
            // What was copied can still be read.
            Err(error) if error.0.code == Code::HomeOffline && matches!(query, Query::Feed { .. } | Query::Post { .. } | Query::Profile { .. }) => queries::answer(app, who, query).await,
            Err(error) => Err(error),
        };
    }
}

/// The posts and people an answer says how they are.
fn named(answer: &Answer) -> Vec<Id> {
    let post = |post: &Post| [Some((post.id, post.by.account)), post.original.as_ref().map(|shown| (shown.id, shown.by.account))].into_iter().flatten().flat_map(|(id, by)| [id, by]);
    match answer {
        Answer::Feed { posts, .. } => posts.iter().flat_map(post).collect(),
        Answer::Post { post: one, comments, .. } => post(one).chain(comments.iter().map(|comment| comment.by.account)).collect(),
        Answer::Comments { comments, .. } => comments.iter().map(|comment| comment.by.account).collect(),
        Answer::Profile { profile, .. } => profile.pinned.iter().flat_map(|pinned| post(pinned)).chain([profile.person.account]).collect(),
        _ => Vec::new(),
    }
}

/// Another server's answer as one of this server: stored, so that what is in it may be seen, and with addresses
/// that open it here.
async fn localised(app: &App, peer: &Peer, who: &Who, about: Option<Id>, answer: Answer, stale: &BTreeSet<Id>) -> Result<Answer> {
    let mut opens = Opens::new(app, who.account);
    let mut tx = app.db.begin().await?;
    let answer = match answer {
        Answer::Feed { posts, more, at, .. } => {
            if posts.len() > purrlor_protocol::POSTS {
                return Err(malformed(peer, "too many posts"));
            }
            let posts = kept(app, &mut tx, peer, who, posts, stale).await?;
            posts.iter().for_each(|post| opens.post(post));
            Answer::Feed { posts, more, at, files: opens.done() }
        }
        Answer::Post { post, mut comments, more, .. } => {
            let post = kept(app, &mut tx, peer, who, vec![*post], stale).await?.pop().ok_or(Code::NotFound)?;
            opens.post(&post);
            own_comments(app, &mut tx, (peer, who), post.id, &mut comments).await?;
            comments.iter().for_each(|comment| opens.comment(comment));
            Answer::Post { post: Box::new(post), comments, more, files: opens.done() }
        }
        Answer::Comments { mut comments, more, .. } => {
            let post = about.ok_or_else(|| malformed(peer, "comments nobody asked for"))?;
            own_comments(app, &mut tx, (peer, who), post, &mut comments).await?;
            comments.iter().for_each(|comment| opens.comment(comment));
            Answer::Comments { comments, more, files: opens.done() }
        }
        // For likes, and for who follows whom.
        Answer::People { mut people, .. } => {
            people.truncate(purrlor_protocol::LIKERS);
            for person in &people {
                news::store_person(app, &mut tx, peer, person).await?;
                opens.person(person);
            }
            Answer::People { people, files: opens.done() }
        }
        Answer::Profile { profile, .. } => {
            news::store_profile(app, &mut tx, peer, &profile).await?;
            let pinned = kept(app, &mut tx, peer, who, profile.pinned.iter().map(|post| (**post).clone()).collect(), stale).await?.pop().filter(|post| post.by.account == profile.person.account);
            sqlx::query("update profiles set pinned = $2 where account = $1").bind(profile.person.account.0).bind(pinned.map(|post| post.id.0)).execute(&mut *tx).await?;
            let name = profile.person.name.clone();
            tx.commit().await?;
            let mut db = read::still(&app.db).await?;
            let mut answer = posts::profile(app, &mut db, who, &name).await?;
            if let Answer::Profile { profile: shown, .. } = &mut answer {
                (shown.followers, shown.follows) = (profile.followers.map(|count| count.max(0)), profile.follows.map(|count| count.max(0)));
                // What is for this person alone isn't stored for the others.
                crate::pages::mine(&mut shown.page, &profile.page, who.account);
            }
            return Ok(answer);
        }
        Answer::Guestbook { mut signatures, more, .. } => {
            signatures.truncate(purrlor_protocol::SIGNATURES);
            signatures.retain(|one| one.text.chars().count() <= purrlor_protocol::MAX_SIGNATURE);
            for one in &signatures {
                news::store_person(app, &mut tx, peer, &one.by).await?;
                opens.person(&one.by);
            }
            Answer::Guestbook { signatures, more, files: opens.done() }
        }
        Answer::Invite { space, members } => {
            let space = super::copy::as_here(app, &mut tx, peer, &space).await?;
            tx.commit().await?;
            return Ok(Answer::Invite { space, members });
        }
        answer @ (Answer::Messages { .. } | Answer::Thread { .. }) => {
            let (root, mut messages, more) = match answer {
                Answer::Thread { root, messages, more } => (Some(root), messages, more),
                Answer::Messages { messages, more } => (None, messages, more),
                _ => return Err(malformed(peer, "an answer to something else")),
            };
            // Of another server's message only what could be kept here is shown, and its files to this person alone.
            if root.as_ref().is_some_and(|root| !super::copy::sane(root)) {
                return Err(malformed(peer, "a thread that can't be shown"));
            }
            messages.retain(super::copy::sane);
            let shown: Vec<File> = messages.iter().chain(root.as_deref()).flat_map(|message| message.files.iter().chain(message.embeds.iter().flat_map(|embed| embed.files()))).cloned().collect();
            for file in shown {
                if files::note(app, &mut tx, &peer.domain, &file).await? {
                    sqlx::query("insert into shown (account, hash, at) values ($1, $2, $3) on conflict (account, hash) do update set at = $3").bind(who.account.0).bind(file.hash()).bind(now()).execute(&mut *tx).await?;
                }
            }
            match root {
                Some(root) => Answer::Thread { root, messages, more },
                None => Answer::Messages { messages, more },
            }
        }
        answer @ (Answer::Words { .. } | Answer::News { .. } | Answer::Versions { .. } | Answer::Reports { .. } | Answer::Invites { .. } | Answer::Bans { .. } | Answer::Audit { .. } | Answer::DmKeys { .. } | Answer::Attending { .. }) => return Ok(answer),
        Answer::Voice { address, token } => {
            // Only where that server said its calls are: anything else the page couldn't reach anyway.
            let there = super::lock(&peer.calls).clone();
            let fine = Url::parse(&address).is_ok_and(|url| Some(url.origin().ascii_serialization()) == there);
            return if fine { Ok(Answer::Voice { address, token }) } else { Err(malformed(peer, "calls somewhere else")) };
        }
        _ => return Err(malformed(peer, "an answer to something else")),
    };
    tx.commit().await?;
    Ok(answer)
}

/// Stores posts, and gives them as they are for someone here, where the other server had them.
async fn kept(app: &App, db: &mut PgConnection, peer: &Peer, who: &Who, posts: Vec<Post>, stale: &BTreeSet<Id>) -> Result<Vec<Post>> {
    let (mut ids, mut liked, mut places) = (Vec::new(), Vec::new(), Vec::new());
    for post in &posts {
        // Of someone else's only what is here can be shown.
        // Of one that has changed since, what the news left is what there is.
        if !stale.contains(&post.id) && let Err(error) = news::store_post(app, db, peer, post).await && error.0.code == Code::ServerError {
            return Err(error);
        }
        ids.push(post.id.0);
        places.push((post.id, post.n));
        if post.liked {
            liked.push(post.id.0);
        }
    }
    sqlx::query("update posts set shown_at = now() where id = any($1) and home = $2").bind(&ids).bind(&peer.domain).execute(&mut *db).await?;
    sqlx::query("insert into post_likes (post, account) select id, $2 from posts where id = any($1) and home = $3 order by id for key share on conflict do nothing").bind(&liked).bind(who.account.0).bind(&peer.domain).execute(&mut *db).await?;
    let mut found = posts::load(app, db, who.account, &ids).await?;
    Ok(places.into_iter().filter_map(|(id, n)| {
        let at = found.iter().position(|post| post.id == id)?;
        // Its number there, which is what the next page is asked for with.
        Some(Post { n, ..found.swap_remove(at) })
    }).collect())
}

async fn own_comments(app: &App, db: &mut PgConnection, (peer, who): (&Peer, &Who), post: Id, comments: &mut Vec<purrlor_protocol::Comment>) -> Result<()> {
    comments.truncate(purrlor_protocol::COMMENTS);
    let there: bool = sqlx::query_scalar("select exists (select from posts where id = $1 and home = $2)").bind(post.0).bind(&peer.domain).fetch_one(&mut *db).await?;
    if !there {
        return Err(Code::NotFound.into());
    }
    for comment in comments.iter_mut() {
        news::store_person(app, db, peer, &comment.by).await?;
        for file in comment.files.iter_mut().filter(|file| !file.has_sane_people()) {
            file.people.clear();
        }
    }
    // Their server doesn't count what people here do, so that comes on top.
    type Ours = (Uuid, i64, Option<Uuid>);
    let ours: Vec<Ours> = sqlx::query_as("select of_comment, count(*), (array_agg(id) filter (where bare and account = $2))[1] from posts where of_comment = any($1) and home is null group by of_comment")
        .bind(comments.iter().map(|comment| comment.id.0).collect::<Vec<_>>()).bind(who.account.0).fetch_all(&mut *db).await?;
    for comment in comments.iter_mut() {
        let ours = ours.iter().find(|ours| ours.0 == comment.id.0);
        (comment.reposts, comment.reposted) = (comment.reposts.max(0) + ours.map_or(0, |ours| ours.1), ours.and_then(|ours| ours.2).map(Id));
    }
    let shown: Vec<&File> = comments.iter().flat_map(|comment| &comment.files).collect();
    files::show(app, db, &peer.domain, post.0, &shown, true).await
}

/// Leaves something for another server to be told, with the change it is about.
pub async fn tell(app: &App, db: &mut PgConnection, server: &str, told: &Told) -> Result<()> {
    if app.peers.find(server).is_some() {
        sqlx::query("insert into outbox (peer, at, data) select id, $2, $3 from peers where domain = $1 and not removed").bind(server).bind(now()).bind(encode(told)).execute(db).await?;
    }
    Ok(())
}

/// Tells a server what waits for it, in order, for as long as it is a peer.
pub async fn outbox(app: App, peer: Arc<Peer>) {
    loop {
        let _ = peer.up.subscribe().wait_for(|up| *up).await;
        let row: std::result::Result<Option<(i64, Vec<u8>)>, _> = sqlx::query_as("select id, data from outbox where peer = $1 order by id limit 1").bind(peer.id.0).fetch_optional(&app.db).await;
        let Ok(Some((id, data))) = row else {
            let _ = timeout(Duration::from_secs(5), peer.waiting.notified()).await;
            continue;
        };
        if let Ok(told) = decode::<Told>(&data) {
            match ask(&app, &peer, &PeerAsk::Tell { told }, PATIENCE).await {
                Err(error) if matches!(error.0.code, Code::HomeOffline | Code::SlowDown | Code::ServerError) => {
                    sleep(Duration::from_secs(3)).await;
                    continue;
                }
                Err(error) => tracing::warn!("{} doesn't want to know: {:?}", peer.domain, error.0.code),
                Ok(_) => {}
            }
        }
        if sqlx::query("delete from outbox where id = $1").bind(id).execute(&app.db).await.is_err() {
            sleep(Duration::from_secs(3)).await;
        }
    }
}

/// Something another server tells of one of our people.
pub async fn heard(app: &App, peer: &Arc<Peer>, told: Told) -> Result<()> {
    match told {
        Told::Happened { id, account, what, by, at, post, about, quote, remark, text } => {
            let name: Option<String> = sqlx::query_scalar("select name from accounts where id = $1 and server is null").bind(account.0).fetch_optional(&app.db).await?;
            let name = app.full_name(&name.ok_or(Code::NotFound)?);
            // The rest happens on no post of theirs, and is noted here.
            if !matches!(what, Happened::Like | Happened::Repost | Happened::Comment | Happened::Reply | Happened::Thread | Happened::Mention | Happened::Tagged) {
                return Ok(());
            }
            let there: bool = sqlx::query_scalar("select exists (select from posts where id = $1 and home = $2)").bind(post.0).bind(&peer.domain).fetch_one(&app.db).await?;
            if !there {
                // As them: whether they may see it is for its server to say.
                let who = Who { account, name, admin: false, session: Id::new(), confirmed: false, has_second: true, needs_second: false };
                answer(app, peer, &who, Query::Post { post }).await?;
            }
            let mut tx = app.db.begin().await?;
            if !news::store_person(app, &mut tx, peer, &by).await? {
                return Err(Code::Conflict.into());
            }
            let made: Option<i64> = sqlx::query_scalar("insert into activity (id, account, at, what, by, post, about, said, quote, remark) select $1, $2, $3, $4, $5, id, $7, $8, $10, $11 from posts where id = $6 and home = $9 and not exists (select from blocks where account = $2 and blocked = $5) and not exists (select from post_mutes where account = $2 and post = $6) on conflict (id) where said is not null do nothing returning n")
                .bind(id.0).bind(account.0).bind(at.min(now())).bind(what.name()).bind(by.account.0).bind(post.0).bind(about.map(|id| id.0)).bind(posts::preview(&text)).bind(&peer.domain).bind(quote).bind(remark).fetch_optional(&mut *tx).await?;
            tx.commit().await?;
            if let Some(n) = made {
                app.notifier.tell(Job::Activity { account, post: Some(post), n, what });
            }
        }
        Told::Open { account, by, at } => {
            let mut tx = app.db.begin().await?;
            // Only who waits here is told, and only by the artist's own server.
            let waits: bool = sqlx::query_scalar("select exists (select from commission_waits w join accounts a on a.id = w.account where w.account = $1 and w.artist = $2 and a.server is null)").bind(account.0).bind(by.account.0).fetch_one(&mut *tx).await?;
            if !waits || !peer.owns(&by.name) || !news::store_person(app, &mut tx, peer, &by).await? {
                return Ok(());
            }
            let made = posts::opened(&mut tx, by.account, &[account.0], at.min(now())).await?;
            tx.commit().await?;
            for (n, _) in made {
                app.notifier.tell(Job::Activity { account, post: None, n, what: Happened::Open });
            }
        }
        Told::Invited { account, invite, space, name, by, at } => {
            if !peer.room(app, "invites", INVITES) {
                return Err(Code::SlowDown.into());
            }
            let mut tx = app.db.begin().await?;
            if !people::note_one(app, &mut tx, &peer.domain, &by).await? {
                return Err(Code::Conflict.into());
            }
            let n = posts::invited(&mut tx, account, by.id, invite, space, &name, Some(&peer.domain), at.min(now())).await?;
            tx.commit().await?;
            if let Some(n) = n {
                app.notifier.tell(Job::Activity { account, post: None, n, what: Happened::Invited });
            }
        }
        Told::Uninvited { account, invite } => {
            // From the Space's server about one of our people, or the other way round.
            sqlx::query("delete from activity x using accounts a where x.account = $1 and x.what = 'invited' and x.about = $2 and x.home = $3 and a.id = x.account and a.server is null").bind(account.0).bind(invite.0).bind(&peer.domain).execute(&app.db).await?;
            sqlx::query("delete from invites i using accounts a where i.id = $2 and i.person = $1 and a.id = i.person and a.server = $3").bind(account.0).bind(invite.0).bind(&peer.domain).execute(&app.db).await?;
        }
        Told::Move { account, space, channel } => {
            let fine: bool = sqlx::query_scalar("select exists (select from spaces s join members m on m.space = s.id join accounts a on a.id = m.account join calls c on c.account = m.account and c.space = s.id where s.id = $1 and s.home = $2 and m.account = $3 and a.server is null)")
                .bind(space.0).bind(&peer.domain).bind(account.0).fetch_one(&app.db).await?;
            if fine {
                for wire in app.hub.wires().iter().filter(|wire| wire.account == account) {
                    wire.go(space, channel);
                }
            }
        }
        Told::Here { people } => {
            let theirs = people.into_iter().filter(|here| peer.owns(&here.name)).collect();
            here::heard(app, peer, theirs).await?;
        }
        Told::Typing { space, channel, name, words, on } => here::typing_there(app, peer, space, Writes { channel, name, words, on }).await?,
        Told::Reads { space, channel, reads } => here::read_there(app, peer, space, channel, reads).await?,
        Told::Unknown => {}
    }
    Ok(())
}
