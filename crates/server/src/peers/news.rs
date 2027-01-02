//! Posts, stories, profiles and keys: what changed here, told to every server that may know it, and what others
//! tell. Posts of other servers are stored as they come, so that reading a feed waits for nobody.
use std::{collections::{BTreeSet, HashMap}, time::Duration};

use purrlor_protocol::{Account, Answer, Audience, Code, Embed, File, Id, MAX_BIO, MAX_BLOCKS, MAX_COMMENT, MAX_DISPLAY, MAX_POST_FILES, MAX_STORY, MAX_TEXT, MAX_TITLE, MAX_WARNING, News, Page, PageBlock, PageStyle, Person, Post, Profile, Remark, SIGNED_IN, STORY_LIFE, Shows, encode, hash_of, is_color, is_hash};
use sqlx::{PgConnection, types::Uuid};
use tokio::time::timeout;

use super::{Peer, files, malformed, people};
use crate::{App, error::Result, log::now, notify::Job, pages, posts, stories::live};

/// Changes in one frame.
pub const PART: usize = 25;
/// How often what changed is numbered at the least.
const OFTEN: Duration = Duration::from_secs(5);
/// What a server gets that is new here: posts of this many milliseconds, and at most this many.
const RECENT: i64 = 30 * 24 * 60 * 60 * 1000;
const MOST: i64 = 500;

/// Whether server `$1` has someone in a Space with the account.
macro_rules! near {
    ($account:literal) => {
        concat!("exists (select from members nm join members nt on nt.space = nm.space join accounts na on na.id = nt.account where nm.account = ", $account, " and na.server = $1)")
    };
}

/// Whether someone of server `$1` follows the account.
macro_rules! followed {
    ($account:literal) => {
        concat!("exists (select from follows ff join accounts fa on fa.id = ff.account where ff.person = ", $account, " and fa.server = $1)")
    };
}

/// Whether the post `p` is for server `$1`. `$2`: each side gives the other what is public.
macro_rules! gives {
    () => {
        concat!(
            "(p.home is null and not p.shut and ((p.audience in ('public', 'signed_in') and ($2 or ", followed!("p.account"), " or exists (select from posts_lent pl where pl.post = p.id and pl.server = $1)))
              or (p.audience = 'followers' and ", followed!("p.account"), ")
              or (p.open and ($2 or ", followed!("p.account"), " or exists (select from posts_lent pl where pl.post = p.id and pl.server = $1)
                or exists (select from space_follows gf join accounts fa on fa.id = gf.account where gf.space = p.space and fa.server = $1)))
              or (p.audience = 'space' and exists (select from members gm join accounts ga on ga.id = gm.account where gm.space = p.space and ga.server = $1))))"
        )
    };
}

/// Numbers what changed, for as long as the server runs. One task does this, so whoever has read up to a number
/// has missed nothing before it.
pub async fn number(app: App) {
    loop {
        let _ = timeout(OFTEN, app.peers.touched.notified()).await;
        match round(&app).await {
            Ok(0) => {}
            Ok(_) => app.peers.numbered.send_modify(|count| *count += 1),
            Err(error) => {
                tracing::warn!("numbering what changed: {:?}", error.0);
                tokio::time::sleep(OFTEN).await;
            }
        }
    }
}

async fn round(app: &App) -> Result<u64> {
    if app.peers.none() {
        return Ok(0);
    }
    let mut tx = app.db.begin().await?;
    let rows: Vec<(String, Uuid)> = sqlx::query_as("delete from touched returning what, about").fetch_all(&mut *tx).await?;
    if rows.is_empty() {
        return Ok(0);
    }
    let (what, about): (Vec<String>, Vec<Uuid>) = rows.into_iter().collect::<BTreeSet<_>>().into_iter().unzip();
    let done = sqlx::query("insert into news (n, what, about) select nextval('news_n'), * from unnest($1::text[], $2::uuid[]) on conflict (what, about) do update set n = excluded.n").bind(what).bind(about).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(done.rows_affected())
}

/// Everything a server should have that begins with nothing, in parts.
pub async fn all(app: &App, peer: &Peer) -> Result<Vec<Vec<(String, Id)>>> {
    let mut db = app.db.acquire().await?;
    let mut all: Vec<(String, Id)> = Vec::new();
    let people: Vec<Uuid> = sqlx::query_scalar(concat!("select a.id from accounts a where a.server is null and ", near!("a.id"))).bind(&peer.domain).fetch_all(&mut *db).await?;
    for account in people {
        all.extend([("person".into(), Id(account)), ("keys".into(), Id(account))]);
    }
    let posts: Vec<Uuid> = sqlx::query_scalar(concat!("select id from (select p.id, p.n from posts p where p.at > $3 and ", gives!(), " order by p.n desc limit $4) x order by n"))
        .bind(&peer.domain).bind(peer.shares()).bind(now() - RECENT).bind(MOST).fetch_all(&mut *db).await?;
    all.extend(posts.into_iter().map(|id| ("post".into(), Id(id))));
    let stories: Vec<Uuid> = sqlx::query_scalar(concat!("select s.id from stories s join accounts a on a.id = s.account where a.server is null and ", live!("s"), " order by s.at")).fetch_all(&mut *db).await?;
    all.extend(stories.into_iter().map(|id| ("story".into(), Id(id))));
    Ok(all.chunks(PART).map(<[_]>::to_vec).collect())
}

/// How people here who are in a Space are shown, for a server that has just begun to copy it.
pub async fn of_space(app: &App, space: Id) -> Result<Vec<Vec<(String, Id)>>> {
    let rows: Vec<Uuid> = sqlx::query_scalar("select m.account from members m join accounts a on a.id = m.account join profiles o on o.account = a.id where m.space = $1 and a.server is null limit 5000").bind(space.0).fetch_all(&app.db).await?;
    let all: Vec<(String, Id)> = rows.into_iter().map(|id| ("person".into(), Id(id))).collect();
    Ok(all.chunks(200).map(<[_]>::to_vec).collect())
}

/// These things as they are now, as far as that server may know them.
pub async fn items(app: &App, peer: &Peer, part: &[(String, Id)]) -> Result<Vec<News>> {
    let mut db = app.db.acquire().await?;
    let of = |kind: &str| part.iter().filter(|(what, _)| what == kind).map(|(_, id)| id.0).collect::<Vec<Uuid>>();
    let mut news = Vec::new();

    let known: Vec<Uuid> = sqlx::query_scalar(concat!("select a.id from accounts a where a.id = any($2) and a.server is null and (", near!("a.id"), " or ", followed!("a.id"), " or $3)"))
        .bind(&peer.domain).bind(of("person")).bind(peer.shares()).fetch_all(&mut *db).await?;
    news.extend(posts::persons(app, &mut db, &known).await?.into_iter().map(News::Person));

    let near: Vec<Uuid> = sqlx::query_scalar(concat!("select a.id from accounts a where a.id = any($2) and a.server is null and ", near!("a.id"))).bind(&peer.domain).bind(of("keys")).fetch_all(&mut *db).await?;
    news.extend(crate::queries::keys(app, &mut db, &near, None).await?.into_iter().map(|keys| News::Keys(Box::new(keys))));

    let asked = of("post");
    let given: Vec<Uuid> = sqlx::query_scalar(concat!("select p.id from posts p where p.id = any($3) and ", gives!())).bind(&peer.domain).bind(peer.shares()).bind(&asked).fetch_all(&mut *db).await?;
    let mut there = posts::plain(app, &mut db, &given).await?;
    outside(app, &mut db, peer, &mut there).await?;
    // It would leave what it has as it was, which may be for more people.
    there.retain(|post| post.audience != Audience::SignedIn || peer.knows(SIGNED_IN));
    // Reposted before it was made so.
    if !peer.knows(SIGNED_IN) {
        there.iter_mut().for_each(|post| post.original = post.original.take().filter(|original| original.audience != Audience::SignedIn));
    }
    // Only an ID, which says nothing to a server that never had it.
    let gone = asked.into_iter().filter(|id| !there.iter().any(|post| post.id.0 == *id)).map(|id| News::PostGone { id: Id(id) }).collect::<Vec<_>>();
    news.extend(there.into_iter().rev().map(|post| News::Post(Box::new(post))));
    news.extend(gone);

    let asked = of("comment");
    if !asked.is_empty() {
        let held: Vec<Uuid> = sqlx::query_scalar("select comment from comments_lent where server = $1 and comment = any($2)").bind(&peer.domain).bind(&asked).fetch_all(&mut *db).await?;
        let mut there = comments(app, &mut db, &held).await?;
        news.extend(asked.into_iter().map(|id| there.remove(&id).map_or(News::CommentGone { id: Id(id) }, |remark| News::Comment(Box::new(remark)))));
    }

    let asked = of("story");
    type Row = (Uuid, Uuid, i64, String, Option<Vec<u8>>);
    let rows: Vec<Row> = sqlx::query_as(concat!("select s.id, s.account, s.at, s.text, s.file from stories s join accounts a on a.id = s.account where s.id = any($2) and a.server is null and ", live!("s"), " and ($3 or ", followed!("s.account"), ") order by s.at"))
        .bind(&peer.domain).bind(&asked).bind(peer.shares()).fetch_all(&mut *db).await?;
    news.extend(asked.into_iter().filter(|id| !rows.iter().any(|row| row.0 == *id)).map(|id| News::StoryGone { id: Id(id) }));
    for (id, account, at, text, file) in rows {
        if let Some(by) = people::person(app, &mut db, Id(account)).await? {
            news.push(News::Story { id: Id(id), by, at, text, file: file.and_then(|bytes| purrlor_protocol::decode(&bytes).ok()).map(Box::new) });
        }
    }
    Ok(news)
}

/// Open posts of a Space that nobody of that server is in, as it can hold them: for everyone who is signed in there, with
/// the Space only named. Only our own people's: a server says nothing for those of another.
async fn outside(app: &App, db: &mut PgConnection, peer: &Peer, posts: &mut Vec<Post>) -> Result<()> {
    let of = |post: &Post| if let Audience::Space(space) = post.audience { post.open.is_some().then_some(space.0) } else { None };
    let spaces: Vec<Uuid> = posts.iter().flat_map(|post| [of(post), post.original.as_deref().and_then(of)]).flatten().collect::<BTreeSet<_>>().into_iter().collect();
    if spaces.is_empty() {
        return Ok(());
    }
    let inside: BTreeSet<Uuid> = sqlx::query_scalar("select distinct m.space from members m join accounts a on a.id = m.account where m.space = any($1) and a.server = $2").bind(spaces).bind(&peer.domain).fetch_all(db).await?.into_iter().collect();
    let goes = |post: &mut Post| {
        if of(post).is_none_or(|space| inside.contains(&space)) {
            return true;
        }
        post.audience = Audience::SignedIn;
        !app.stored_name(&post.by.name).contains(':')
    };
    posts.retain_mut(|post| {
        if post.original.as_deref_mut().is_some_and(|shown| !goes(shown)) {
            post.original = None;
        }
        // The post it is on is only named.
        if let Some(remark) = post.remark.as_deref_mut().filter(|remark| matches!(remark.audience, Audience::Space(space) if !inside.contains(&space.0))) {
            remark.audience = Audience::SignedIn;
        }
        goes(post)
    });
    Ok(())
}

/// Comments on posts here as any server may hold them, without anything about one person.
async fn comments(app: &App, db: &mut PgConnection, ids: &[Uuid]) -> Result<HashMap<Uuid, Remark>> {
    let ours: Vec<Uuid> = sqlx::query_scalar("select c.id from comments c join posts p on p.id = c.post where c.id = any($1) and p.home is null").bind(ids).fetch_all(&mut *db).await?;
    let mut there = posts::remarks(app, db, None, &ours).await?;
    there.retain(|_, remark| {
        // Nobody there has to be in the Space.
        if remark.open {
            (remark.audience, remark.open) = (Audience::SignedIn, false);
        }
        remark.audience.is_wide()
    });
    Ok(there)
}

/// A comment another server asks for, to show it in a post there. It hears when that changes.
pub async fn lend_comment(app: &App, peer: &Peer, post: Id, comment: Id) -> Result<Answer> {
    let mut tx = app.db.begin().await?;
    // Held, or what changes now would be told to nobody.
    sqlx::query("select from comments where id = $1 for share").bind(comment.0).execute(&mut *tx).await?;
    let remark = comments(app, &mut tx, &[comment.0]).await?.remove(&comment.0).filter(|remark| remark.post == post && (remark.audience != Audience::SignedIn || peer.knows(SIGNED_IN))).ok_or(Code::NotFound)?;
    let mut on = posts::plain(app, &mut tx, &[post.0]).await?;
    outside(app, &mut tx, peer, &mut on).await?;
    sqlx::query("insert into comments_lent (comment, server) values ($1, $2) on conflict do nothing").bind(comment.0).bind(&peer.domain).execute(&mut *tx).await?;
    tx.commit().await?;
    let post = on.pop().ok_or(Code::NotFound)?;
    Ok(Answer::Post { post: Box::new(post), comments: vec![remark.comment], more: false, files: Default::default() })
}

/// An answer for someone of another server, as that can take it. It is remembered which posts were in it, so that the
/// server hears when they change.
pub async fn lent(app: &App, peer: &Peer, answer: &mut Answer) -> Result<()> {
    let mut db = app.db.acquire().await?;
    match answer {
        Answer::Feed { posts, .. } => outside(app, &mut db, peer, posts).await?,
        Answer::Post { post, .. } => {
            let mut one = vec![(**post).clone()];
            outside(app, &mut db, peer, &mut one).await?;
            **post = one.pop().ok_or(Code::NotFound)?;
        }
        Answer::Profile { profile, .. } => {
            let mut one: Vec<Post> = profile.pinned.take().map(|post| *post).into_iter().collect();
            outside(app, &mut db, peer, &mut one).await?;
            profile.pinned = one.pop().map(Box::new);
        }
        _ => {}
    }
    drop(db);
    let ids: Vec<Uuid> = match answer {
        Answer::Feed { posts, .. } => posts.iter().map(|post| post.id.0).collect(),
        Answer::Post { post, .. } => vec![post.id.0],
        _ => return Ok(()),
    };
    // One that is being deleted right now is waited for, and then left out.
    sqlx::query("insert into posts_lent (post, server) select p.id, $2 from posts p where p.id = any($1) and p.home is null order by p.id for key share on conflict (post, server) do update set at = now()").bind(ids).bind(&peer.domain).execute(&app.db).await?;
    Ok(())
}

/// Posts, stories and people a second from a server that came through a relay, and how many at once. It begins with
/// what it has of the last month.
const NEWS: (f64, f64) = (0.5, 3000.0);

/// Stores what a server tells. What makes no sense is left out, and doesn't keep the rest from coming.
pub async fn take(app: &App, peer: &Peer, items: Vec<News>) -> Result<()> {
    for item in items {
        let _turn = peer.turn("news".into()).await;
        if matches!(item, News::Post(_) | News::Story { .. } | News::Person(_)) && !peer.room(app, "news", NEWS) {
            tracing::debug!("{} says more than there is room for", peer.domain);
            continue;
        }
        match &item {
            News::Post(post) => peer.note(post.id),
            News::PostGone { id } => peer.note(*id),
            News::Person(person) => peer.note(person.account),
            _ => {}
        }
        match one(app, peer, item).await {
            Err(error) if error.0.code == Code::ServerError => return Err(error),
            Err(error) => tracing::debug!("news of {}: {:?}", peer.domain, error.0.code),
            Ok(()) => {}
        }
    }
    Ok(())
}

async fn one(app: &App, peer: &Peer, item: News) -> Result<()> {
    let mut tx = app.db.begin().await?;
    match item {
        News::Post(post) => {
            let wanted: bool = sqlx::query_scalar("select $3 or exists (select from posts where id = $1) or exists (select from follows f join accounts a on a.id = f.account where f.person = $2 and a.server is null) or exists (select from spaces where id = $4 and home = $5) or exists (select from space_follows where space = $4 and home = $5)")
                .bind(post.id.0).bind(post.by.account.0).bind(peer.shares()).bind(post.space().map(|space| space.0)).bind(&peer.domain).fetch_one(&mut *tx).await?;
            if wanted {
                let new = store_post(app, &mut tx, peer, &post).await?;
                tx.commit().await?;
                if new {
                    posts::announce(app, post.id).await?;
                }
            }
        }
        News::PostGone { id } => {
            drop(tx);
            forget_post(app, peer, id).await?;
        }
        News::Story { id, by, at, text, file } => {
            let wanted: bool = sqlx::query_scalar("select $2 or exists (select from follows f join accounts a on a.id = f.account where f.person = $1 and a.server is null)").bind(by.account.0).bind(peer.shares()).fetch_one(&mut *tx).await?;
            let fine = peer.owns(&by.name) && at <= now() + 60_000 && at > now() - STORY_LIFE && text.chars().count() <= MAX_STORY && file.as_ref().is_none_or(|file| matches!(file.shown_as(), Shows::Picture | Shows::Video));
            if wanted && fine && store_person(app, &mut tx, peer, &by).await? {
                let hash = match &file {
                    Some(file) if files::note(app, &mut tx, &peer.domain, file).await? => Some(file.hash().to_owned()),
                    Some(_) => return Err(malformed(peer, "a story's file")),
                    None => None,
                };
                sqlx::query("insert into stories (id, account, at, text, file, hash) values ($1, $2, $3, $4, $5, $6) on conflict do nothing").bind(id.0).bind(by.account.0).bind(at.min(now())).bind(text).bind(file.map(|file| encode(&*file))).bind(hash).execute(&mut *tx).await?;
                tx.commit().await?;
            }
        }
        News::Comment(remark) => {
            let held: bool = sqlx::query_scalar("select exists (select from comments_away where comment = $1 and home = $2)").bind(remark.comment.id.0).bind(&peer.domain).fetch_one(&mut *tx).await?;
            if held {
                store_remark(app, &mut tx, peer, &remark).await?;
                tx.commit().await?;
            }
        }
        News::CommentGone { id } => {
            drop_remarks(app, peer, vec![id.0], tx).await?;
        }
        News::StoryGone { id } => {
            sqlx::query("delete from stories s using accounts a where s.id = $1 and a.id = s.account and a.server = $2").bind(id.0).bind(&peer.domain).execute(&mut *tx).await?;
            tx.commit().await?;
        }
        News::Person(person) => {
            if !peer.owns(&person.name) {
                return Err(malformed(peer, "someone who isn't its own"));
            }
            store_person(app, &mut tx, peer, &person).await?;
            tx.commit().await?;
        }
        News::Keys(keys) => {
            people::store_keys(app, &mut tx, peer, &keys).await?;
            tx.commit().await?;
        }
        News::Unknown => {}
    }
    Ok(())
}

/// Stores how someone is shown. Only their own server has a say in that; false if they aren't who is said.
pub async fn store_person(app: &App, db: &mut PgConnection, peer: &Peer, person: &Person) -> Result<bool> {
    // One at a time for each server: the same post can come as news and in an answer at the same moment.
    sqlx::query("select pg_advisory_xact_lock(hashtextextended('peer ' || $1, 0))").bind(&peer.domain).execute(&mut *db).await?;
    if !people::note_one(app, db, &peer.domain, &Account { id: person.account, name: person.name.clone() }).await? {
        return Ok(false);
    }
    if !peer.owns(&person.name) {
        return Ok(true);
    }
    let display: String = person.display.chars().filter(|c| !c.is_control()).take(MAX_DISPLAY).collect();
    let avatar = match &person.avatar {
        Some(avatar) if files::note(app, db, &peer.domain, &File { media: avatar.clone(), kind: "image/png".into(), ..Default::default() }).await? => Some(hash_of(avatar)),
        _ => None,
    };
    sqlx::query("with old as (select avatar from profiles where account = $1) delete from profile_media x using old where x.account = $1 and x.hash = old.avatar and old.avatar is distinct from $2").bind(person.account.0).bind(avatar).execute(&mut *db).await?;
    // Most of what comes doesn't say it, and then it stays as it was.
    let color = person.color.as_deref().map(|color| if is_color(color) { color } else { "" });
    let changed = sqlx::query("insert into profiles (account, display, avatar, color) values ($1, $2, $3, coalesce($4, '')) on conflict (account) do update set display = $2, avatar = $3, color = coalesce($4, profiles.color) where (profiles.display, profiles.avatar, profiles.color) is distinct from ($2, $3, coalesce($4, profiles.color))")
        .bind(person.account.0).bind(display).bind(avatar).bind(color).execute(&mut *db).await?.rows_affected() > 0;
    if changed {
        // This isn't in the database yet for others. Whoever asks too early keeps the old one until they ask again.
        let (app, name) = (app.clone(), app.stored_name(&person.name));
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(500)).await;
            app.faced(&name).await;
        });
    }
    if let Some(avatar) = avatar {
        sqlx::query("insert into profile_media (account, hash) values ($1, $2) on conflict do nothing").bind(person.account.0).bind(avatar).execute(db).await?;
    }
    Ok(true)
}

/// Stores a whole profile, for when its server is away.
pub async fn store_profile(app: &App, db: &mut PgConnection, peer: &Peer, profile: &Profile) -> Result<()> {
    if !peer.owns(&profile.person.name) || profile.bio.chars().count() > MAX_BIO || profile.color.len() > 20 || encode(&profile.page).len() > 2 * pages::PAGE || !store_person(app, db, peer, &profile.person).await? {
        return Err(malformed(peer, "a profile"));
    }
    let mut page = Page::default();
    for block in &profile.page.0 {
        // Each by itself, so that one this server wouldn't take doesn't keep the rest from showing.
        let mut one = Page(vec![block.clone()]);
        if pages::check(&mut one).is_ok() {
            page.0.append(&mut one.0);
        }
    }
    page.0.truncate(MAX_BLOCKS);
    for block in &mut page.0 {
        match block {
            // Players come only from the link itself, as here.
            PageBlock::Song { url, player, .. } => *player = crate::embed::player_of(url),
            PageBlock::Spaces { spaces, .. } => spaces.iter_mut().for_each(|space| space.server = Some(space.server.take().unwrap_or_else(|| peer.domain.clone()))),
            PageBlock::Friends { people, .. } => people.retain(|person| person.display.chars().count() <= MAX_DISPLAY && person.name.len() <= 400),
            // Everyone here is shown this copy, so only names that everyone may know are in it.
            PageBlock::Commissions { jobs, .. } => jobs.iter_mut().filter(|job| !job.agreed || job.client.as_ref().is_some_and(|client| client.display.chars().count() > MAX_DISPLAY || client.name.len() > 400)).for_each(|job| (job.client, job.agreed) = (None, false)),
            _ => {}
        }
    }
    let style = profile.style.clone().filter(|style| style.is_sane());
    let mut noted: BTreeSet<String> = BTreeSet::new();
    for file in page.files().chain(&profile.banner).chain(style.as_deref().and_then(PageStyle::picture)) {
        if files::note(app, db, &peer.domain, file).await? {
            noted.insert(file.hash().into());
        }
    }
    let avatar = profile.person.avatar.as_deref().filter(|avatar| is_hash(hash_of(avatar)));
    noted.extend(avatar.map(|avatar| hash_of(avatar).to_owned()));
    let (hashes, members) = pages::files_of(avatar, profile.banner.as_ref(), &page, style.as_deref());
    let shown = hashes.into_iter().zip(members).filter(|(hash, _)| noted.contains(hash)).unzip();
    let account = profile.person.account.0;
    let color = if is_color(&profile.color) { &profile.color } else { "" };
    sqlx::query("insert into profiles (account) values ($1) on conflict do nothing").bind(account).execute(&mut *db).await?;
    sqlx::query("update profiles set bio = $2, color = $3, banner = $4, page = $5, style = $6 where account = $1").bind(account).bind(&profile.bio).bind(color).bind(profile.banner.as_ref().map(encode)).bind((!page.0.is_empty()).then(|| encode(&page))).bind(style.as_ref().map(encode)).execute(&mut *db).await?;
    pages::keep_files(db, account, &shown).await?;
    Ok(())
}

fn sane(post: &Post) -> bool {
    post.text.chars().count() <= MAX_TEXT && post.files.len() <= MAX_POST_FILES && post.files.iter().all(File::has_sane_people) && post.embeds.len() <= 20 && post.mentions.len() <= 100 && post.at > 0 && post.warning.chars().count() <= MAX_WARNING
        && post.video.as_ref().is_none_or(|video| video.title.chars().count() <= MAX_TITLE && !video.title.trim().is_empty())
}

/// Stores a comment on a post of a peer, to show it in posts here. False if it isn't that server's to say.
pub async fn store_remark(app: &App, db: &mut PgConnection, peer: &Peer, remark: &Remark) -> Result<bool> {
    let comment = &remark.comment;
    let fine = comment.text.chars().count() <= MAX_COMMENT && comment.files.len() <= MAX_POST_FILES && comment.files.iter().all(File::has_sane_people) && comment.mentions.len() <= 100;
    let space = match remark.audience {
        Audience::Public | Audience::SignedIn => None,
        Audience::Space(space) => Some(space.0),
        _ => return Ok(false),
    };
    // Of a post that is known to be somewhere else, or here, it has nothing to say.
    let may = match space {
        Some(space) => sqlx::query_scalar("select exists (select from spaces where id = $1 and home = $2)").bind(space).bind(&peer.domain).fetch_one(&mut *db).await?,
        None => peer.owns(&remark.to.name) || sqlx::query_scalar("select exists (select from posts where id = $1 and home = $2)").bind(remark.post.0).bind(&peer.domain).fetch_one(&mut *db).await?,
    };
    let elsewhere: bool = sqlx::query_scalar("select exists (select from posts where id = $1 and home is distinct from $2) or exists (select from comments where id = $3) or exists (select from comments_away where comment = $3 and (home <> $2 or post <> $1))")
        .bind(remark.post.0).bind(&peer.domain).bind(comment.id.0).fetch_one(&mut *db).await?;
    if !may || elsewhere || !fine || !store_person(app, db, peer, &remark.to).await? || !store_person(app, db, peer, &comment.by).await? {
        return Ok(false);
    }
    for file in &comment.files {
        if !files::note(app, db, &peer.domain, file).await? {
            return Ok(false);
        }
    }
    let mut kept = remark.clone();
    (kept.comment.liked, kept.comment.reposted, kept.comment.reply) = (false, None, None);
    (kept.comment.likes, kept.comment.reposts) = (kept.comment.likes.max(0), kept.comment.reposts.max(0));
    sqlx::query("insert into comments_away (comment, post, home, space, remark) values ($1, $2, $3, $4, $5) on conflict (comment) do update set space = $4, remark = $5")
        .bind(comment.id.0).bind(remark.post.0).bind(&peer.domain).bind(space.filter(|_| !remark.open)).bind(encode(&kept)).execute(&mut *db).await?;
    sqlx::query("insert into posts_away (post, home) values ($1, $2) on conflict do nothing").bind(remark.post.0).bind(&peer.domain).execute(db).await?;
    Ok(true)
}

/// Lets go of comments that aren't there any more, and of the posts that show nothing without them.
async fn drop_remarks(app: &App, peer: &Peer, gone: Vec<Uuid>, mut tx: sqlx::Transaction<'_, sqlx::Postgres>) -> Result<()> {
    let bare: Vec<Uuid> = sqlx::query_scalar("select p.id from posts p join comments_away w on w.comment = p.of_comment where w.comment = any($1) and w.home = $2 and p.bare").bind(&gone).bind(&peer.domain).fetch_all(&mut *tx).await?;
    sqlx::query("delete from comments_away where comment = any($1) and home = $2").bind(&gone).bind(&peer.domain).execute(&mut *tx).await?;
    tx.commit().await?;
    for id in bare {
        app.notifier.tell(Job::PostGone(Id(id)));
    }
    app.peers.touched();
    Ok(())
}

/// The comment a post of a peer shows, and the post that is on: if it is here, or that peer's to say.
async fn remark_of(app: &App, db: &mut PgConnection, peer: &Peer, remark: &Remark) -> Result<Option<(Uuid, Uuid)>> {
    let pair = (remark.comment.id.0, remark.post.0);
    let here: bool = sqlx::query_scalar("select exists (select from comments c join posts p on p.id = c.post where c.id = $1 and c.post = $2 and p.home is null)").bind(pair.0).bind(pair.1).fetch_one(&mut *db).await?;
    if here || store_remark(app, db, peer, remark).await? {
        return Ok(Some(pair));
    }
    // Of a third server's only what is here already.
    let known: bool = sqlx::query_scalar("select exists (select from comments_away where comment = $1 and post = $2)").bind(pair.0).bind(pair.1).fetch_one(db).await?;
    Ok(known.then_some(pair))
}

/// Stores a post of a peer, or how it is now. True if it is new here.
pub async fn store_post(app: &App, db: &mut PgConnection, peer: &Peer, post: &Post) -> Result<bool> {
    let (name, space) = match post.audience {
        Audience::Public => ("public", None),
        Audience::SignedIn => ("signed_in", None),
        Audience::Followers => ("followers", None),
        Audience::Space(space) => ("space", Some(space.0)),
        Audience::OnlyMe | Audience::Unknown => return Err(malformed(peer, "a post for nobody")),
    };
    // In a Space there others write too. Anywhere else a server speaks only for its own people.
    let may = match space {
        Some(space) => sqlx::query_scalar("select exists (select from spaces where id = $1 and home = $2)").bind(space).bind(&peer.domain).fetch_one(&mut *db).await?,
        None => peer.owns(&post.by.name),
    };
    if !may || !sane(post) || !store_person(app, db, peer, &post.by).await? {
        return Err(malformed(peer, "a post"));
    }
    let there: Option<Option<String>> = sqlx::query_scalar("select home from posts where id = $1").bind(post.id.0).fetch_optional(&mut *db).await?;
    if there.as_ref().is_some_and(|home| home.as_ref() != Some(&peer.domain)) {
        return Err(malformed(peer, "a post that is somewhere else"));
    }
    // Its Space, if it says one that isn't here or somewhere else.
    let mut from = post.open.as_deref().filter(|_| post.audience == Audience::SignedIn);
    if let Some(named) = from && sqlx::query_scalar("select exists (select from spaces where id = $1 and home is distinct from $2)").bind(named.id.0).bind(&peer.domain).fetch_one(&mut *db).await? {
        from = None;
    }
    let place: String = from.map(|from| from.name.chars().filter(|each| !each.is_control()).take(100).collect()).unwrap_or_default();
    let mut original = None;
    if let Some(shown) = &post.original {
        // One of its own comes with it. Of anyone else's it only counts if it is here.
        let here: bool = sqlx::query_scalar("select exists (select from posts where id = $1)").bind(shown.id.0).fetch_one(&mut *db).await?;
        if shown.original.is_none() && (peer.owns(&shown.by.name) || space.is_some()) && (shown.audience.is_wide() || shown.open.is_some() || (space.is_some() && shown.audience == post.audience)) {
            // Not a reason to go without the repost.
            if let Err(error) = Box::pin(store_post(app, db, peer, shown)).await && error.0.code == Code::ServerError {
                return Err(error);
            }
        }
        let now: bool = here || sqlx::query_scalar("select exists (select from posts where id = $1)").bind(shown.id.0).fetch_one(&mut *db).await?;
        original = now.then_some(shown.id.0);
    }
    let remark = match &post.remark {
        Some(remark) if post.repost && original.is_none() => remark_of(app, db, peer, remark).await?,
        _ => None,
    };
    let (kept, embeds, mentions) = ((!post.files.is_empty()).then(|| encode(&post.files)), (!post.embeds.is_empty()).then(|| encode(&post.embeds)), (!post.mentions.is_empty()).then(|| encode(&post.mentions)));
    let (title, duration, thumbnail, views) = post.video.as_ref().map_or((None, None, None, 0), |video| (Some(video.title.trim()), Some(video.duration.min(i32::MAX as u32) as i32), Some(encode(&video.thumbnail)), video.views.max(0)));
    let (likes, comments, reposts) = (post.likes.max(0), post.comments.max(0), post.reposts.max(0));
    if there.is_none() {
        // Where it belongs by its own server's clock, or next to that, and never ahead of ours.
        let last: i64 = sqlx::query_scalar("select last from feed_clock for update").fetch_one(&mut *db).await?;
        let at = post.n.clamp(1, last.max(now()));
        let n: i64 = sqlx::query_scalar("select g from generate_series($1::bigint, $1::bigint + 100000) g where not exists (select from posts where n = g) limit 1").bind(at).fetch_one(&mut *db).await?;
        sqlx::query("update feed_clock set last = greatest(last, $1)").bind(n).execute(&mut *db).await?;
        sqlx::query("insert into posts (id, account, n, at, audience, space, text, repost, bare, home) values ($1, $2, $3, $4, $5, $6, '', $7, $8, $9)")
            .bind(post.id.0).bind(post.by.account.0).bind(n).bind(post.at.min(now())).bind(name).bind(space).bind(post.repost).bind(post.repost && post.text.trim().is_empty() && post.files.is_empty()).bind(&peer.domain).execute(&mut *db).await?;
    }
    sqlx::query("update posts set audience = $2, space = $3, text = $4, edited = $5, files = $6, embeds = $7, mentions = $8, original = coalesce($9, original), likes = $10, comments = $11, reposts = $12, title = $13, duration = $14, thumbnail = $15, views = $16, nsfw = $18, hidden_there = $19, warning = $20, open = $21, of_space = $22, place = $23, of_comment = $24, of_post = $25 where id = $1 and account = $17")
        .bind(post.id.0).bind(name).bind(space).bind(&post.text).bind(post.edited).bind(kept).bind(embeds).bind(mentions).bind(original.filter(|_| post.repost)).bind(likes).bind(comments).bind(reposts)
        .bind(title).bind(duration).bind(thumbnail).bind(views).bind(post.by.account.0).bind(post.nsfw || !post.warning.is_empty()).bind(post.hidden).bind(post.warning.trim()).bind(space.is_some() && post.open.is_some()).bind(from.map(|from| from.id.0)).bind(place).bind(remark.map(|(id, _)| id)).bind(remark.map(|(_, post)| post)).execute(&mut *db).await?;
    let shown: Vec<&File> = post.files.iter().chain(post.remark.iter().filter(|_| remark.is_some()).flat_map(|remark| &remark.comment.files)).chain(post.video.iter().map(|video| &video.thumbnail)).chain(post.embeds.iter().flat_map(Embed::files)).collect();
    files::show(app, db, &peer.domain, post.id.0, &shown, false).await?;
    Ok(there.is_none())
}

/// Deletes the copy of a post, and what shows nothing without it.
pub async fn forget_post(app: &App, peer: &Peer, id: Id) -> Result<()> {
    let mut tx = app.db.begin().await?;
    let there: bool = sqlx::query_scalar("select exists (select from posts where id = $1 and home = $2 for update)").bind(id.0).bind(&peer.domain).fetch_one(&mut *tx).await?;
    if !there {
        return Ok(());
    }
    let mut all: Vec<Uuid> = sqlx::query_scalar("select id from posts where original = $1 and bare").bind(id.0).fetch_all(&mut *tx).await?;
    sqlx::query("insert into posts_gone (id) select id from posts where id = any($1) and home is null on conflict do nothing").bind(&all).execute(&mut *tx).await?;
    all.push(id.0);
    sqlx::query("delete from posts where id = any($1)").bind(&all).execute(&mut *tx).await?;
    tx.commit().await?;
    for id in all {
        app.notifier.tell(Job::PostGone(Id(id)));
    }
    app.peers.touched();
    Ok(())
}

/// Lets go of copies that nobody here has a use for.
pub async fn tidy(app: &App) -> Result<()> {
    sqlx::query(
        "delete from posts p where p.home is not null and p.shown_at < now() - interval '14 days' and p.audience <> 'space'
            and not p.hidden and not p.nsfw_forced
            and not exists (select from follows f join accounts a on a.id = f.account where f.person = p.account and a.server is null)
            and not exists (select from space_follows where space = p.of_space)
            and not exists (select from peers where domain = p.home and everyone and theirs)
            and not exists (select from posts r where r.original = p.id or r.of_post = p.id)
            and not exists (select from activity x where x.post = p.id and x.at > $1)",
    ).bind(now() - RECENT).execute(&app.db).await?;
    sqlx::query("delete from comments_away w where not exists (select from posts where of_comment = w.comment)").execute(&app.db).await?;
    sqlx::query("delete from posts_lent where at < now() - interval '60 days'").execute(&app.db).await?;
    Ok(())
}

/// Deletes the posts, stories and profiles of a server that is no peer any more. What its people wrote on things
/// here stays under their names.
pub async fn forget_server(app: &App, domain: &str) -> Result<()> {
    let mut tx = app.db.begin().await?;
    for query in [
        "delete from posts where home = $1",
        "delete from posts_lent where server = $1",
        "delete from comments_away where home = $1",
        "delete from comments_lent where server = $1",
        "delete from posts_away where home = $1",
        "delete from lent where server = $1",
        "delete from stories s using accounts a where a.id = s.account and a.server = $1",
        "delete from space_follows f using accounts a where a.id = f.account and (a.server = $1 or f.home = $1)",
        "delete from follows f using accounts a where a.server = $1 and (f.person = a.id or f.account = a.id)",
        "delete from profile_media m using accounts a where a.id = m.account and a.server = $1",
        "delete from profiles o using accounts a where a.id = o.account and a.server = $1",
        "delete from devices d using accounts a where a.id = d.account and a.server = $1",
        "update accounts set vouched = false where server = $1",
    ] {
        sqlx::query(query).bind(domain).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(())
}
