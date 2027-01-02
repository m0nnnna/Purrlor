//! Link embeds. After a message is stored, the server reads what its links lead to and adds that with a
//! `message.embeds` event (a post just has them the next time it is read), pictures and all, so that a reader's app never asks the linked site anything.
//! `docs/embeds.md` has the kinds; `guard` says what is fetched at all.
mod fetch;
pub mod html;
mod providers;

pub use providers::player_of;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use purrlor_protocol::{Change, Code, Embed, EmbedKind, File, Id, LinksAs, LogId, MAX_CARRIED, MAX_EMBEDS, Previews, Shows, carried, shows, text};
use reqwest::Url;
use sqlx::{PgConnection, types::Uuid};
use tokio::{sync::{Semaphore, SemaphorePermit}, time::{Instant, timeout, timeout_at}};

use crate::{App, error::{Error, Result}, log::Write, media};
use crate::{guard::{self, TestSites}, outgoing::Way};

/// Messages whose links are being read at once, for everyone together and for one person.
const AT_ONCE: usize = 8;
const AT_ONCE_EACH: usize = 2;
/// And waiting for their turn, for one person. Past that a message just gets no embed.
const WAITING_EACH: usize = 10;
/// For one message, all its links and pictures.
const TIME: Duration = Duration::from_secs(30);

pub struct Embeds {
    fetch: fetch::Fetcher,
    #[cfg_attr(not(feature = "test-sites"), allow(dead_code))]
    pub sites: TestSites,
    running: Semaphore,
    people: Mutex<HashMap<Id, (Arc<Semaphore>, usize)>>,
}

impl Embeds {
    pub fn new(way: &Way, sites: TestSites) -> std::result::Result<Self, String> {
        Ok(Self { fetch: fetch::Fetcher::new(way, sites.clone())?, sites, running: Semaphore::new(AT_ONCE), people: Default::default() })
    }
}

/// The links of a message that are to have an embed.
pub fn wanted(said: &str, unembed: &[String]) -> Vec<String> {
    text::links(said).into_iter().take(MAX_EMBEDS).filter(|link| !unembed.contains(link)).collect()
}

/// What the links are in.
#[derive(Clone, Copy)]
pub enum On {
    Message { space: Id, message: Id },
    Post(Id),
}

/// One message of someone that waits for its links to be read, until this is dropped.
struct Waiting {
    app: App,
    account: Id,
    turns: Arc<Semaphore>,
}

impl Waiting {
    /// `None` if that person has enough waiting already.
    fn new(app: &App, account: Id) -> Option<Self> {
        let mut people = app.embeds.people.lock().unwrap_or_else(PoisonError::into_inner);
        let (turns, waiting) = people.entry(account).or_insert_with(|| (Arc::new(Semaphore::new(AT_ONCE_EACH)), 0));
        if *waiting >= WAITING_EACH {
            return None;
        }
        *waiting += 1;
        Some(Self { app: app.clone(), account, turns: turns.clone() })
    }

    /// Waits for its turn, among this person's own first. It is its turn for as long as these are held.
    async fn turn(&self) -> Result<[SemaphorePermit<'_>; 2]> {
        let mine = self.turns.acquire().await.map_err(Error::ours)?;
        Ok([mine, self.app.embeds.running.acquire().await.map_err(Error::ours)?])
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        let mut people = self.app.embeds.people.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, waiting)) = people.get_mut(&self.account) {
            *waiting -= 1;
            if *waiting == 0 {
                people.remove(&self.account);
            }
        }
    }
}

/// Reads the links of something in the background, and adds what they say when that is done.
pub fn later(app: &App, account: Id, on: On) {
    // No site hears of anyone here, if that is what an admin wants.
    if !app.settings.now().previews {
        return;
    }
    let Some(waiting) = Waiting::new(app, account) else { return };
    tokio::spawn(async move {
        let done = async {
            let _turn = waiting.turn().await?;
            add(&waiting.app, account, on).await
        }.await;
        if let Err(error) = done {
            tracing::warn!("an embed: {error:?}");
        }
    });
}

/// An embed with its files read, ready to be stored.
struct Made {
    embed: Embed,
    image: Option<media::Ready>,
    media: Option<media::Ready>,
    avatar: Option<media::Ready>,
}

/// What a site or a page says, and where its pictures are, before they are fetched.
#[derive(Default)]
pub struct Draft {
    embed: Embed,
    image: Option<String>,
    media: Option<String>,
    avatar: Option<String>,
    /// The link is this file itself.
    file: Option<Vec<u8>>,
}

async fn add(app: &App, account: Id, on: On) -> Result<()> {
    let (query, id) = match on {
        On::Message { message, .. } => ("select text, unembed from messages where id = $1 and not deleted", message),
        On::Post(post) => ("select text, unembed from posts where id = $1", post),
    };
    let row: Option<(String, Vec<String>)> = sqlx::query_as(query).bind(id.0).fetch_optional(&app.db).await?;
    let Some((said, unembed)) = row else { return Ok(()) };
    let mut links = wanted(&said, &unembed);
    links.retain(|_| app.buckets.take(format!("embed {account}"), app.config.limits.embeds).is_ok());
    let all = futures_util::future::join_all(links.iter().map(|link| async move { timeout(TIME, resolve(app, link, true)).await.ok().flatten() }));
    let made: Vec<Made> = all.await.into_iter().flatten().collect();
    match on {
        On::Message { space, message } => store(app, space, message, &said, made).await,
        On::Post(post) => store_post(app, post, &said, made).await,
    }
}

pub fn name_of(show: LinksAs) -> &'static str {
    match show {
        LinksAs::All => "all",
        LinksAs::Cards => "cards",
        LinksAs::Links => "links",
    }
}

/// What someone chose about links.
pub async fn chosen(db: &mut PgConnection, account: Id) -> Result<Previews> {
    let (show, dms): (String, bool) = sqlx::query_as("select previews, preview_dms from accounts where id = $1").bind(account.0).fetch_one(db).await?;
    let show = [LinksAs::Cards, LinksAs::Links].into_iter().find(|one| name_of(*one) == show).unwrap_or_default();
    Ok(Previews { show, dms })
}

/// For one message in a DM, all its links: whoever wrote it waits.
const SOON: Duration = Duration::from_secs(5);
/// For the pictures of one message in a DM together. 64 KB is the most that goes into one, with its text.
const CARRIED: usize = 56 * 1024;

/// What links say, for a message that this server can't read and its writer wants them shown in, or for one that is
/// being written in a Space or a `post`. Nothing of it is kept.
pub async fn look(app: &App, account: Id, mut links: Vec<String>, space: Option<Id>, post: bool) -> Result<Vec<Embed>> {
    let mut db = app.db.acquire().await?;
    let may = match space {
        Some(space) => sqlx::query_scalar("select exists (select from members m join spaces s on s.id = m.space where m.space = $1 and m.account = $2 and s.dm is null)").bind(space.0).bind(account.0).fetch_one(&mut *db).await?,
        None => post || chosen(&mut db, account).await?.dms,
    };
    drop(db);
    if !may {
        return Err(Code::Forbidden.into());
    }
    let by = Instant::now() + SOON;
    if !app.settings.now().previews {
        return Ok(Vec::new());
    }
    links.truncate(MAX_EMBEDS);
    links.retain(|_| app.buckets.take(format!("embed {account}"), app.config.limits.embeds).is_ok());
    let Some(waiting) = Waiting::new(app, account).filter(|_| !links.is_empty()) else { return Ok(Vec::new()) };
    let Ok(turn) = timeout_at(by, waiting.turn()).await else { return Ok(Vec::new()) };
    let _turn = turn?;
    let most = MAX_CARRIED.min(CARRIED / links.len());
    let all = futures_util::future::join_all(links.iter().map(|link| async move {
        timeout_at(by, async {
            let made = resolve(app, link, false).await?;
            let image = match &made.image {
                Some(image) => image.inline(app, most).await.map(|(media, width, height)| File { media, width, height, kind: "image/jpeg".into(), ..File::default() }),
                None => None,
            };
            Some(Embed { image, ..made.embed })
        }).await.ok().flatten()
    }));
    Ok(all.await.into_iter().flatten().flat_map(|embed| { let url = embed.url.clone(); carried(vec![embed], &url) }).collect())
}

/// Puts the files of embeds away. Hold `keeping` until something refers to them.
async fn keep(app: &App, write: &mut Write, made: Vec<Made>, unembed: &[String]) -> Result<Vec<Embed>> {
    let mut embeds = Vec::new();
    for mut each in made.into_iter().filter(|made| !unembed.contains(&made.embed.url)) {
        for (ready, place) in [(&each.image, &mut each.embed.image), (&each.media, &mut each.embed.media), (&each.avatar, &mut each.embed.avatar)] {
            if let Some(ready) = ready {
                *place = Some(media::keep(app, write.db(), ready).await?);
            }
        }
        embeds.push(each.embed);
    }
    Ok(embeds)
}

async fn store_post(app: &App, post: Id, said: &str, made: Vec<Made>) -> Result<()> {
    let mut write = Write::begin(&app.db).await?;
    let row: Option<(String, Vec<String>)> = sqlx::query_as("select text, unembed from posts where id = $1 for update").bind(post.0).fetch_optional(write.db()).await?;
    let Some((_, unembed)) = row.filter(|row| row.0 == said) else { return Ok(()) };
    let keeping = app.files.keeping.read().await;
    let embeds = keep(app, &mut write, made, &unembed).await?;
    let old = set_post(&mut write, post, &embeds).await?;
    write.commit(app).await?;
    drop(keeping);
    media::sweep(app, &old).await
}

/// Puts a post's embeds in place of what it had. Returns the hashes of the old ones' files.
pub async fn set_post(write: &mut Write, post: Id, embeds: &[Embed]) -> Result<Vec<String>> {
    let old: Vec<String> = sqlx::query_scalar("delete from post_media where post = $1 and embed returning hash").bind(post.0).fetch_all(write.db()).await?;
    let hashes: Vec<&str> = embeds.iter().flat_map(Embed::files).map(purrlor_protocol::File::hash).collect();
    sqlx::query("insert into post_media (post, hash, embed) select $1, unnest($2::text[]), true").bind(post.0).bind(hashes).execute(write.db()).await?;
    let bytes = (!embeds.is_empty()).then(|| purrlor_protocol::encode(&embeds));
    sqlx::query("update posts set embeds = $2 where id = $1").bind(post.0).bind(bytes).execute(write.db()).await?;
    Ok(old)
}

/// Writes them, if the message still says what it did.
async fn store(app: &App, space: Id, message: Id, said: &str, made: Vec<Made>) -> Result<()> {
    let log = LogId::Space(space);
    let mut write = Write::begin(&app.db).await?;
    let last = write.lock(log).await?;
    type Row = (String, Vec<String>, String, Uuid, Option<Vec<u8>>);
    let row: Option<Row> = sqlx::query_as("select text, unembed, by, channel, embeds from messages where id = $1 and not deleted").bind(message.0).fetch_optional(write.db()).await?;
    // An edit since has a reading of its own.
    let Some((_, unembed, by, channel, had)) = row.filter(|row| row.0 == said) else { return Ok(()) };
    let had: Vec<Embed> = had.and_then(|bytes| purrlor_protocol::decode(&bytes).ok()).unwrap_or_default();
    let keeping = app.files.keeping.read().await;
    let embeds = keep(app, &mut write, made, &unembed).await?;
    if embeds == had {
        return Ok(());
    }
    let old = set(&mut write, message, last + 1, &embeds).await?;
    write.add(log, &by, Some(Id(channel)), |_| Change::MessageEmbeds { id: message, embeds }).await?;
    write.commit(app).await?;
    drop(keeping);
    media::sweep(app, &old).await
}

/// Puts a message's embeds in place of what it had. Returns the hashes of the old ones' files.
pub async fn set(write: &mut Write, message: Id, changed: i64, embeds: &[Embed]) -> Result<Vec<String>> {
    let old: Vec<String> = sqlx::query_scalar("delete from message_media where message = $1 and embed returning hash").bind(message.0).fetch_all(write.db()).await?;
    for file in embeds.iter().flat_map(Embed::files) {
        sqlx::query("insert into message_media (message, hash, embed) values ($1, $2, true) on conflict do nothing").bind(message.0).bind(file.hash()).execute(write.db()).await?;
    }
    let bytes = (!embeds.is_empty()).then(|| purrlor_protocol::encode(&embeds));
    sqlx::query("update messages set embeds = $2, changed = $3 where id = $1").bind(message.0).bind(bytes).bind(changed).execute(write.db()).await?;
    Ok(old)
}

/// A fetched file, checked and cleaned like an upload. `None` if it isn't what it was taken for.
async fn file(app: &App, bytes: Vec<u8>, is: fn(Shows) -> bool) -> Option<media::Ready> {
    let path = app.files.scratch();
    tokio::fs::write(&path, &bytes).await.ok()?;
    let ready = media::prepare(app, path).await.ok()?;
    is(shows(ready.kind)).then_some(ready)
}

async fn picture(app: &App, from: Option<&str>) -> Option<media::Ready> {
    let answer = app.embeds.fetch.get(&guard::address(from?)?, "image/*", |kind| if shows(kind) == Shows::Picture { fetch::IMAGE } else { 0 }).await?;
    if answer.cut { None } else { file(app, answer.body, |is| is == Shows::Picture).await }
}

async fn playable(app: &App, from: Option<&str>) -> Option<media::Ready> {
    let limit = |kind: &str| if kind.starts_with("video/") || kind.starts_with("audio/") { fetch::MEDIA } else { 0 };
    let answer = app.embeds.fetch.get(&guard::address(from?)?, "video/*,audio/*", limit).await?;
    if answer.cut { None } else { file(app, answer.body, |is| matches!(is, Shows::Video | Shows::Audio)).await }
}

/// What one link says about itself: the site's own answer if there is one, else the page, else the file it is.
/// `whole` is with everything that plays and the writer's picture. A message in a DM can't carry those.
async fn resolve(app: &App, link: &str, whole: bool) -> Option<Made> {
    let url = guard::address(link)?;
    let fetch = &app.embeds.fetch;
    let mut draft = None;
    if let Some(site) = providers::site(&url) {
        draft = providers::resolve(fetch, &url, &site).await;
        if draft.is_none() && let Some(base) = providers::fallback(&site) {
            draft = page(app, &url, Some(base), whole).await;
        }
    }
    let mut draft = match draft {
        Some(draft) => draft,
        None => page(app, &url, None, whole).await?,
    };
    draft.embed.url = link.to_owned();
    let kind = draft.embed.kind;
    let is_file = matches!(kind, EmbedKind::Image | EmbedKind::Video | EmbedKind::Audio);
    if !is_file && draft.embed.title.is_empty() && draft.embed.description.is_empty() {
        return None;
    }
    let own = draft.file.take();
    let (image, media) = match (kind, own) {
        (EmbedKind::Image, Some(bytes)) => (file(app, bytes, |is| is == Shows::Picture).await, None),
        (EmbedKind::Video | EmbedKind::Audio, Some(bytes)) => (None, file(app, bytes, |is| matches!(is, Shows::Video | Shows::Audio)).await),
        _ => (picture(app, draft.image.as_deref()).await, playable(app, draft.media.as_deref().filter(|_| whole)).await),
    };
    // A kind that is a file is nothing without it.
    if (kind == EmbedKind::Image && image.is_none()) || (whole && matches!(kind, EmbedKind::Video | EmbedKind::Audio) && media.is_none()) {
        return None;
    }
    let avatar = picture(app, draft.avatar.as_deref().filter(|_| whole)).await;
    Some(Made { embed: draft.embed, image, media, avatar })
}

/// A page, or the file the link turns out to be. `base` is what is known already.
async fn page(app: &App, url: &Url, base: Option<Draft>, whole: bool) -> Option<Draft> {
    let accept = "text/html,application/xhtml+xml,image/*,video/*,audio/*;q=0.8";
    // What plays is only named then, like a file that is too large.
    let limit = |kind: &str| if whole || fetch::is_page(kind) || shows(kind) == Shows::Picture { fetch::page_or_file(kind) } else { fetch::page_or_file(kind).min(1) };
    let answer = app.embeds.fetch.get(url, accept, limit).await?;
    let host = answer.url.host_str()?.to_owned();
    let bare = host.strip_prefix("www.").unwrap_or(&host).to_owned();
    if !fetch::is_page(&answer.kind) {
        let mut draft = Draft::default();
        draft.embed.kind = match answer.kind.split('/').next() {
            Some("image") => EmbedKind::Image,
            Some("video") => EmbedKind::Video,
            _ => EmbedKind::Audio,
        };
        if answer.cut {
            // Too large to copy: a card that names it.
            let name = answer.url.path_segments().and_then(|mut parts| parts.rfind(|part| !part.is_empty())).unwrap_or(&host);
            (draft.embed.kind, draft.embed.title, draft.embed.site) = (EmbedKind::Card, html::line(name, 256), html::line(&bare, 64));
        } else {
            draft.file = Some(answer.body);
        }
        return Some(draft);
    }
    let meta = html::read(&html::text(&answer.body, answer.charset.as_deref()));
    let absolute = |link: &Option<String>| answer.url.join(link.as_deref()?).ok().map(String::from);
    let (image, video) = (absolute(&meta.image), absolute(&meta.video));
    let known = base.is_some();
    let mut draft = base.unwrap_or_default();
    if !known && providers::is_media_page(&host) {
        draft.embed.title.clone_from(&meta.title);
        let video = video.filter(|video| meta.video_type.contains("mp4") || meta.video_type.contains("webm") || video.contains(".mp4") || video.contains(".webm"));
        let gif = image.as_deref().is_some_and(|image| image.split('?').next().is_some_and(|path| path.ends_with(".gif")));
        if let Some(video) = video.filter(|_| !gif) {
            (draft.embed.kind, draft.media, draft.image) = (EmbedKind::Video, Some(video), image);
            return Some(draft);
        }
        if image.is_some() {
            (draft.embed.kind, draft.image) = (EmbedKind::Image, image);
            return Some(draft);
        }
    }
    if meta.title.is_empty() && !known {
        return None;
    }
    if draft.embed.site.is_empty() {
        draft.embed.site = if meta.site.is_empty() { html::line(&bare, 64) } else { meta.site };
    }
    if draft.embed.color.is_empty() {
        draft.embed.color = meta.color;
    }
    (draft.embed.title, draft.embed.description, draft.image, draft.embed.sensitive) = (meta.title, meta.description, image, meta.adult);
    Some(draft)
}
