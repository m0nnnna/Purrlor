//! What someone who isn't signed in may see: public posts, and the page of whoever has switched it on.
//! `docs/protocol.md`, "Signed out".
//!
//! Everything here is asked of the database again for every request, so that hiding, deleting and switching off
//! act at once. Every reason for not showing something gives the same answer, that there is nothing.
use std::{collections::{BTreeMap, HashMap, HashSet}, path::Path};

use axum::{
    Json,
    extract::{Path as Parts, Query, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use purrlor_protocol::{Address as Opens, Addresses, Badge, Code, Embed, File, Id, POSTS, Page, PageBlock, PageStyle, Person, Post, Profile, PublicPosts, PublicProfile, PublicStreams, Online, Shows, Stream, VideoList, decode, is_hash, shows};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgConnection, types::Uuid};

use crate::{
    App,
    auth::sessions::{Address, SignedIn},
    directory,
    error::Result,
    pages, posts::{self, Someone, shared, stays},
    read, streams, takedown};

/// The one rule about which post anyone on the web may see, of posts `p`.
macro_rules! public {
    () => {
        concat!("p.audience = 'public' and not p.shut and ", shared!("p.home"), " and ", stays!("p.account"), " and not exists (select from accounts h where h.id = p.account and h.public_hidden)")
    };
}

/// And whose page: one of this server, switched on by them and hidden by nobody, of accounts `a`. What another
/// server's people have switched on isn't known here, so theirs are never shown.
macro_rules! opted_in {
    () => {
        "a.server is null and a.public_page and not a.public_hidden and not a.page_shut and a.gone is null"
    };
}

/// As many videos of a list on a page a visitor gets.
const LISTED: usize = 12;
/// How long anything may keep a public file.
const FILE_AGE: u32 = 600;
/// How long an address in an answer is good for. It is checked each time it is used, whatever this says.
const ADDRESS_AGE: u64 = 24 * 60 * 60;

fn limit(app: &App, address: &str) -> Result<()> {
    app.buckets.take(format!("public {address}"), app.config.limits.public_pages)
}

/// Never kept: it has to stop being shown the moment someone says so.
fn fresh<T: Serialize>(answer: T) -> Response {
    ([(header::CACHE_CONTROL, "no-store")], Json(answer)).into_response()
}

/// Of these posts, the ones anyone may see, newest first. What one reposts is left out unless anyone may see that
/// too, and then all that is said is that something was shared.
async fn open(app: &App, db: &mut PgConnection, ids: &[Uuid]) -> Result<Vec<Post>> {
    let allowed = |ids| sqlx::query_scalar::<_, Uuid>(concat!("select p.id from posts p where p.id = any($1) and ", public!())).bind(ids);
    let ids: Vec<Uuid> = allowed(ids.to_vec()).fetch_all(&mut *db).await?;
    let mut posts = posts::plain(app, db, &ids).await?;
    // Comments are for people who are signed in, whoever shows them.
    posts.retain(|post| post.remark.is_none() || !post.text.trim().is_empty() || !post.files.is_empty());
    let originals: Vec<Uuid> = posts.iter().filter_map(|post| Some(post.original.as_ref()?.id.0)).collect();
    let originals: HashSet<Uuid> = allowed(originals).fetch_all(db).await?.into_iter().collect();
    for post in &mut posts {
        post.original = post.original.take().filter(|original| originals.contains(&original.id.0)).map(|mut original| {
            bare(&mut original);
            original
        });
        bare(post);
    }
    Ok(posts)
}

/// Takes out what is for people who are signed in: who was mentioned and is in the pictures, and what someone did themselves.
/// That it is on top of a profile only the profile says, since that may be off.
fn bare(post: &mut Post) {
    (post.liked, post.reposted, post.pinned, post.remark) = (false, None, false, None);
    post.mentions.clear();
    post.files.iter_mut().for_each(|file| file.people.clear());
}

/// Gives these people the colour each chose for their name, and says which badges they wear: what shows beside their
/// names for people who are signed in.
async fn dress<'a>(app: &App, db: &mut PgConnection, people: impl IntoIterator<Item = &'a mut Person>) -> Result<Vec<(String, Vec<Badge>)>> {
    let people: Vec<&mut Person> = people.into_iter().collect();
    let accounts: Vec<Uuid> = people.iter().map(|person| person.account.0).collect();
    let colors: HashMap<Uuid, String> = sqlx::query_as("select account, color from profiles where account = any($1) and color <> ''").bind(&accounts).fetch_all(&mut *db).await?.into_iter().collect();
    for person in people {
        person.color = colors.get(&person.account.0).cloned();
    }
    directory::worn(app, db, &accounts).await
}

/// Who wrote these posts and what they repost.
fn writers<'a>(posts: impl IntoIterator<Item = &'a mut Post>) -> impl Iterator<Item = &'a mut Person> {
    posts.into_iter().flat_map(|post| std::iter::once(&mut post.by).chain(post.original.as_mut().map(|original| &mut original.by)))
}

/// Addresses that open files for anyone, each named after what shows it.
#[derive(Default)]
struct Files(BTreeMap<String, String>);

impl Files {
    fn add<'a>(&mut self, media: impl IntoIterator<Item = &'a String>, query: &str) {
        for media in media {
            self.0.entry(media.clone()).or_insert_with(|| query.to_owned());
        }
    }

    fn files<'a>(&mut self, files: impl IntoIterator<Item = &'a File>, query: &str) {
        self.add(files.into_iter().map(|file| &file.media), query);
    }

    fn post(&mut self, post: &Post) {
        let query = format!("post={}", post.id);
        self.add(&post.by.avatar, &query);
        self.files(&post.files, &query);
        self.files(post.video.iter().map(|video| &video.thumbnail), &query);
        self.files(post.embeds.iter().flat_map(Embed::files), &query);
        if let Some(original) = &post.original {
            self.post(original);
        }
    }

    fn stream(&mut self, stream: &Stream) {
        let query = format!("stream={}", stream.id);
        self.add(&stream.by.avatar, &query);
        self.files(&stream.cover, &query);
    }

    fn done(self) -> Addresses {
        Addresses { addresses: self.0.into_iter().map(|(media, query)| Opens { media, query }).collect(), seconds: ADDRESS_AGE }
    }
}

async fn answer(app: &App, db: &mut PgConnection, mut posts: Vec<Post>, more: bool) -> Result<PublicPosts> {
    let worn = dress(app, db, writers(&mut posts)).await?;
    let mut files = Files::default();
    posts.iter().for_each(|post| files.post(post));
    Ok(PublicPosts { posts, more, worn, files: files.done() })
}

#[derive(Deserialize)]
pub struct Before {
    before: Option<i64>,
    /// Only the posts of this person, if their page is on.
    author: Option<String>,
}

/// `GET /api/v1/public/feed`
pub async fn feed(State(app): State<App>, Address(address): Address, Query(asked): Query<Before>) -> Result<Response> {
    limit(&app, &address)?;
    let mut db = read::still(&app.db).await?;
    sqlx::query("set local statement_timeout = '3s'").execute(&mut *db).await?;
    let author = match &asked.author {
        Some(name) => Some(found(&app, &mut db, name).await?.person.account),
        None => None,
    };
    let mut ids: Vec<Uuid> = sqlx::query_scalar(concat!("select p.id from posts p where p.n < $1 and ($2::uuid is null or p.account = $2) and ", public!(), " order by p.n desc limit $3"))
        .bind(asked.before.unwrap_or(i64::MAX)).bind(author).bind(POSTS as i64 + 1).fetch_all(&mut *db).await?;
    let more = ids.len() > POSTS;
    ids.truncate(POSTS);
    let posts = open(&app, &mut db, &ids).await?;
    Ok(fresh(answer(&app, &mut db, posts, more).await?))
}

async fn one(app: &App, db: &mut PgConnection, id: &str) -> Result<Post> {
    let id: Id = id.parse().map_err(|_| Code::NotFound)?;
    Ok(open(app, db, &[id.0]).await?.pop().ok_or(Code::NotFound)?)
}

/// `GET /api/v1/public/posts/<id>`
pub async fn post(State(app): State<App>, Address(address): Address, Parts(id): Parts<String>) -> Result<Response> {
    limit(&app, &address)?;
    let mut db = read::still(&app.db).await?;
    let post = one(&app, &mut db, &id).await?;
    Ok(fresh(answer(&app, &mut db, vec![post], false).await?))
}

/// `GET /api/v1/public/online`: how many people of this server have the app open. Never who.
pub async fn online(State(app): State<App>, Address(address): Address) -> Result<Response> {
    limit(&app, &address)?;
    Ok(fresh(Online { online: app.here.online() }))
}

/// `GET /api/v1/public/streams`: who is live.
pub async fn streams(State(app): State<App>, Address(address): Address, Query(asked): Query<Before>) -> Result<Response> {
    limit(&app, &address)?;
    let mut db = read::still(&app.db).await?;
    let author = match &asked.author {
        Some(name) => Some(found(&app, &mut db, name).await?.person.account),
        None => None,
    };
    let mut live = streams::public_list(&app, &mut db, author).await?;
    let worn = dress(&app, &mut db, live.iter_mut().map(|stream| &mut stream.by)).await?;
    let mut files = Files::default();
    live.iter().for_each(|stream| files.stream(stream));
    Ok(fresh(PublicStreams { live, worn, files: files.done() }))
}

/// `GET /api/v1/public/streams/<id>`: everything for a stream's page, as `get stream` gives it.
pub async fn stream(State(app): State<App>, Address(address): Address, Parts(id): Parts<String>) -> Result<Response> {
    limit(&app, &address)?;
    let id: Id = id.parse().map_err(|_| Code::NotFound)?;
    let mut db = read::still(&app.db).await?;
    let mut page = streams::public_page(&app, &mut db, id).await?;
    page.worn = dress(&app, &mut db, std::iter::once(&mut page.stream.by).chain(page.lines.iter_mut().map(|line| &mut line.by))).await?;
    let mut files = Files::default();
    files.stream(&page.stream);
    page.lines.iter().for_each(|line| files.add(&line.by.avatar, &format!("stream={id}")));
    page.files = files.done();
    Ok(fresh(page))
}

#[derive(FromRow)]
struct Found {
    #[sqlx(flatten)]
    person: Someone,
    bio: Option<String>,
    color: Option<String>,
    banner: Option<Vec<u8>>,
    page: Option<Vec<u8>>,
    style: Option<Vec<u8>>,
    pinned: Option<Uuid>,
}

/// The one question whether there is a page to show, so that nobody of a name and someone who hasn't switched
/// theirs on take the same work to answer.
async fn found(app: &App, db: &mut PgConnection, name: &str) -> Result<Found> {
    let found: Option<Found> = sqlx::query_as(concat!(
        "select a.id as account, a.name, o.display, o.avatar, o.bio, o.color, o.banner, o.page, o.style, o.pinned
         from accounts a left join profiles o on o.account = a.id where a.name = $1 and ", opted_in!(),
    )).bind(app.stored_name(name)).fetch_optional(db).await?;
    Ok(found.ok_or(Code::NotFound)?)
}

/// Puts the lists of videos back on a page for visitors, with those of its owner's that anyone may see and no more of
/// each than a list shows at first, and gives these.
async fn listed(app: &App, db: &mut PgConnection, owner: Id, lists: Vec<Vec<VideoList>>, page: &mut Page) -> Result<Vec<Post>> {
    let all: Vec<Uuid> = lists.iter().flatten().flat_map(|list| &list.posts).map(|post| post.0).collect();
    if all.is_empty() {
        return Ok(Vec::new());
    }
    let seen: HashSet<Id> = sqlx::query_scalar::<_, Uuid>(concat!("select p.id from posts p where p.id = any($1) and p.account = $2 and p.title is not null and ", public!()))
        .bind(&all).bind(owner.0).fetch_all(&mut *db).await?.into_iter().map(Id).collect();
    let mut wanted = HashSet::new();
    let blocks = page.0.iter_mut().filter_map(|block| match block { PageBlock::Videos { lists, .. } => Some(lists), _ => None });
    for (block, mut lists) in blocks.zip(lists) {
        for list in &mut lists {
            list.posts = list.posts.iter().filter(|post| seen.contains(post)).take(LISTED).copied().collect();
            wanted.extend(list.posts.iter().map(|post| post.0));
        }
        lists.retain(|list| !list.posts.is_empty());
        *block = lists;
    }
    open(app, db, &wanted.into_iter().collect::<Vec<_>>()).await
}

async fn shown(app: &App, db: &mut PgConnection, name: &str) -> Result<PublicProfile> {
    let row = found(app, db, name).await?;
    let banner: Option<File> = row.banner.and_then(|bytes| decode(&bytes).ok());
    let mut person = row.person.person(app);
    // Of what they have on top there is only what anyone may see, or nothing.
    let mut pinned = open(app, db, row.pinned.as_slice()).await?.pop().map(|post| Box::new(Post { pinned: true, ..post }));
    let worn = dress(app, db, std::iter::once(&mut person).chain(writers(pinned.as_deref_mut()))).await?;
    let (page, style) = pages::read(row.page, row.style);
    let mature = page.mature();
    let lists: Vec<Vec<VideoList>> = page.0.iter().filter_map(|block| match block { PageBlock::Videos { lists, .. } => Some(lists.clone()), _ => None }).collect();
    let mut page = page.for_visitors();
    pages::fill(app, db, person.account, None, &mut page).await?;
    let videos = listed(app, db, person.account, lists, &mut page).await?;
    let (mut files, query) = (Files::default(), format!("of={}", person.name.trim_start_matches('@').split(':').next().unwrap_or_default()));
    files.add(&person.avatar, &query);
    files.files(&banner, &query);
    pinned.iter().map(|post| &**post).chain(&videos).for_each(|post| files.post(post));
    files.files(page.files().chain(style.as_deref().and_then(PageStyle::picture)), &query);
    let written = pages::emotes_of(&page);
    if !written.is_empty() {
        let shown: Vec<String> = sqlx::query_scalar("select hash from profile_media where account = $1 and hash = any($2) and not members").bind(person.account.0).bind(written).fetch_all(&mut *db).await?;
        files.add(&shown.iter().map(|hash| app.media_name(hash)).collect::<Vec<_>>(), &query);
    }
    for block in &page.0 {
        if let PageBlock::Friends { people, .. } = block {
            for friend in people {
                files.add(&friend.avatar, &format!("of={}", friend.name.trim_start_matches('@').split(':').next().unwrap_or_default()));
            }
        }
    }
    let profile = Profile { person, bio: row.bio.unwrap_or_default(), color: row.color.unwrap_or_default(), banner, page, style, brought: false, hidden: false, following: false, followers: None, follows: None, waiting: false, pinned };
    Ok(PublicProfile { profile, videos, mature, worn, files: files.done() })
}

/// `GET /api/v1/public/profiles/<name>`
pub async fn profile(State(app): State<App>, Address(address): Address, Parts(name): Parts<String>) -> Result<Response> {
    limit(&app, &address)?;
    let mut db = read::still(&app.db).await?;
    Ok(fresh(shown(&app, &mut db, &name).await?))
}

/// What a signed-out visitor's address of a file names: the post, stream or page that shows it.
pub enum By {
    Post(Id),
    Stream(Id),
    Of(String),
}

/// A file that a public post or a public page shows right now: its kind, and whether there is a small copy. Only
/// what a browser shows, and only what is here already: a visitor makes nothing be fetched from another server.
pub(crate) async fn file(app: &App, address: &str, hash: &str, by: &By) -> Result<(String, bool)> {
    app.buckets.take(format!("public-file {address}"), app.config.limits.public_files)?;
    if !is_hash(hash) {
        return Err(Code::NotFound.into());
    }
    if takedown::is_down(&app.db, hash).await? {
        return Err(Code::NotFound.into());
    }
    let found: Option<(String, bool)> = match by {
        By::Post(post) => sqlx::query_as(concat!(
            "select m.type, m.thumb from media m where m.hash = $2 and m.here and exists (
                 select from posts p left join profiles o on o.account = p.account where p.id = $1 and ", public!(), "
                 and (o.avatar = m.hash or exists (select from post_media pm where pm.post = p.id and pm.comment is null and pm.hash = m.hash)))",
        )).bind(post.0).bind(hash).fetch_optional(&app.db).await?,
        By::Stream(stream) => match streams::public_one(app, &mut *app.db.acquire().await?, *stream).await {
            Ok(_) => sqlx::query_as(
                "select m.type, m.thumb from media m where m.hash = $2 and m.here and (
                     exists (select from streams s where s.id = $1 and s.cover_hash = m.hash)
                     or exists (select from streams s join profiles o on o.account = s.account where s.id = $1 and o.avatar = m.hash)
                     or exists (select from stream_lines l join accounts a on a.id = l.account join profiles o on o.account = l.account
                                where l.stream = $1 and not l.deleted and not a.public_hidden and a.gone is null and o.avatar = m.hash))",
            ).bind(stream.0).bind(hash).fetch_optional(&app.db).await?,
            Err(error) => return Err(error),
        },
        By::Of(name) => sqlx::query_as(concat!(
            "select m.type, m.thumb from media m where m.hash = $2 and m.here and exists (
                 select from accounts a join profile_media pm on pm.account = a.id where a.name = $1 and pm.hash = m.hash and not pm.members and ", opted_in!(), ")",
        )).bind(app.stored_name(name)).bind(hash).fetch_optional(&app.db).await?,
    };
    let found = found.filter(|(kind, _)| shows(kind) != Shows::Nothing).ok_or(Code::NotFound)?;
    Ok(found)
}

/// What `file` may be kept by and for.
pub(crate) fn kept() -> String {
    format!("public, max-age={FILE_AGE}")
}

// What other sites show of a link.

/// Which page of the app a link leads to.
pub enum Link {
    Post(String),
    Stream(String),
    Person(String),
    /// Something on their page: whose, what kind of thing, and what the app calls it.
    Thing(String, String, String),
}

fn or<'a>(title: &'a str, otherwise: &'a str) -> &'a str {
    if title.is_empty() { otherwise } else { title }
}

/// A picture, a song or an album of them on a page, by the beginning of its file's hash, as the app's links have it: what it is called,
/// what is said of it, and what to show. Mature pictures and what an artist takes aren't on a page for visitors.
fn thing<'a>(page: &'a Page, what: &str, key: &str) -> Option<(&'a str, &'a str, Option<&'a File>)> {
    let is = |file: &File| key.len() == 16 && file.hash().starts_with(key);
    page.0.iter().find_map(|block| match block {
        PageBlock::Gallery { albums, .. } if what == "art" => albums.iter().flat_map(|album| &album.pieces).find(|piece| is(&piece.file)).map(|piece| (piece.title.as_str(), piece.about.as_str(), Some(&piece.file))),
        PageBlock::Gallery { albums, .. } if what == "art-album" => albums.iter().find(|album| album.pieces.iter().any(|piece| is(&piece.file))).map(|album| (or(&album.title, "Pictures"), album.about.as_str(), album.pieces.first().map(|piece| &piece.file))),
        PageBlock::Music { records, .. } if what == "music-album" => records.iter().find(|record| record.tracks.iter().any(|track| is(&track.file))).map(|record| (or(&record.title, "Songs"), record.about.as_str(), record.cover.as_ref())),
        PageBlock::Music { records, .. } if what == "music" => records.iter().find_map(|record| record.tracks.iter().find(|track| is(&track.file)).map(|track| (track.title.as_str(), track.artist.as_str(), record.cover.as_ref()))),
        _ => None,
    })
}

struct Card {
    title: String,
    description: String,
    /// The address of the page. None for one that isn't shown, so that all of those are alike.
    at: Option<String>,
    image: Option<String>,
    color: Option<String>,
}

impl Card {
    fn nothing() -> Self {
        Self { title: "Sign in to see this page".into(), description: "This page isn’t shown to people who aren’t signed in.".into(), at: None, image: None, color: None }
    }
}

async fn card(app: &App, link: &Link) -> Result<Card> {
    let origin = app.config.origin.origin().ascii_serialization();
    let mut db = read::still(&app.db).await?;
    let called = |display: &str, name: &str| if display.is_empty() { name.to_owned() } else { format!("{display} ({name})") };
    Ok(match link {
        Link::Post(id) => {
            let post = one(app, &mut db, id).await?;
            if post.nsfw || post.original.as_ref().is_some_and(|original| original.nsfw && post.text.is_empty()) {
                let title = format!("{} on Purrlor", called(&post.by.display, &post.by.name));
                let warning = if post.nsfw { &post.warning } else { post.original.as_ref().map_or(&post.warning, |original| &original.warning) };
                let description = if warning.is_empty() { "This post is marked NSFW.".into() } else { format!("Content warning: {warning}") };
                return Ok(Card { title, description, at: Some(format!("{origin}/p/{}", post.id)), image: None, color: None });
            }
            let picture = post.files.iter().find(|file| shows(&file.kind) == Shows::Picture).or(post.video.as_ref().map(|video| &video.thumbnail));
            let image = picture.map(|file| &file.media).or(post.by.avatar.as_ref()).map(|media| format!("{origin}/media/{media}?post={}", post.id));
            let title = post.video.as_ref().map_or_else(|| format!("{} on Purrlor", called(&post.by.display, &post.by.name)), |video| video.title.clone());
            Card { title, description: posts::preview_post(&post.text), at: Some(format!("{origin}/p/{}", post.id)), image, color: None }
        }
        Link::Stream(id) => {
            let stream = streams::public_one(app, &mut db, id.parse().map_err(|_| Code::NotFound)?).await?;
            let who = called(&stream.by.display, &stream.by.name);
            let title = if !stream.title.is_empty() { stream.title.clone() } else if stream.now.live { format!("{who} is live") } else { format!("A stream of {who}") };
            let description = if stream.now.live { format!("{who} is live on Purrlor") } else { format!("A stream of {who} on Purrlor") };
            let image = stream.cover.as_ref().map(|file| &file.media).or(stream.by.avatar.as_ref()).map(|media| format!("{origin}/media/{media}?stream={}", stream.id));
            Card { title, description, at: Some(format!("{origin}/live/{}", stream.id)), image, color: None }
        }
        Link::Person(name) | Link::Thing(name, ..) => {
            let PublicProfile { profile, .. } = shown(app, &mut db, name).await?;
            let short = profile.person.name.trim_start_matches('@').split(':').next().unwrap_or_default().to_owned();
            if let Link::Thing(_, what, key) = link && let Some((title, about, picture)) = thing(&profile.page, what, key) {
                let who = called(&profile.person.display, &profile.person.name);
                let image = picture.map(|file| &file.media).or(profile.person.avatar.as_ref()).map(|media| format!("{origin}/media/{media}?of={short}"));
                let title = if title.is_empty() { format!("A picture by {who}") } else { format!("{title} · {who}") };
                return Ok(Card { title, description: posts::preview(about), at: Some(format!("{origin}/u/{short}/{what}/{key}")), image, color: Some(profile.color).filter(|color| !color.is_empty()) });
            }
            let image = profile.person.avatar.as_ref().map(|media| format!("{origin}/media/{media}?of={short}"));
            Card {
                title: format!("{} on Purrlor", called(&profile.person.display, &profile.person.name)), description: posts::preview(&profile.bio),
                at: Some(format!("{origin}/u/{short}")), image, color: Some(profile.color).filter(|color| !color.is_empty()),
            }
        }
    })
}

fn escape(text: &str) -> String {
    let mut safe = String::with_capacity(text.len());
    for letter in text.chars() {
        match letter {
            '&' => safe.push_str("&amp;"),
            '<' => safe.push_str("&lt;"),
            '>' => safe.push_str("&gt;"),
            '"' => safe.push_str("&quot;"),
            '\'' => safe.push_str("&#39;"),
            letter if letter.is_control() => safe.push(' '),
            letter => safe.push(letter),
        }
    }
    safe
}

/// The app's page with the tags in it that other sites read. Tags only: it needs nothing the policy wouldn't allow.
fn tagged(page: &str, card: &Card) -> String {
    let meta = |kind: &str, name: &str, content: &str| format!("<meta {kind}=\"{name}\" content=\"{}\">\n", escape(content));
    let color = card.color.as_deref().filter(|color| color.len() == 7 && color.starts_with('#') && color[1..].bytes().all(|byte| byte.is_ascii_hexdigit()));
    let mut tags = format!("<title>{}</title>\n", escape(&card.title));
    tags += &meta("name", "description", &card.description);
    tags += &meta("property", "og:site_name", "Purrlor");
    tags += &meta("property", "og:title", &card.title);
    tags += &meta("property", "og:description", &card.description);
    if let Some(at) = &card.at {
        tags += &meta("property", "og:type", "article");
        tags += &meta("property", "og:url", at);
    }
    if let Some(image) = &card.image {
        tags += &meta("property", "og:image", image);
        tags += &meta("name", "twitter:card", "summary");
    }
    if let Some(color) = color {
        tags += &meta("name", "theme-color", color);
    }
    // What the page says of itself already gives way.
    let replaced = |line: &&str| line.starts_with("<title>") || line.starts_with("<meta name=\"description\"") || (color.is_some() && line.starts_with("<meta name=\"theme-color\""));
    let page: String = page.lines().filter(|line| !replaced(line)).flat_map(|line| [line, "\n"]).collect();
    page.replacen("</head>", &format!("{tags}</head>"), 1)
}

/// The app's page for a link to a post or a person. Someone asking too often just gets the page.
pub async fn page(app: &App, folder: &Path, address: &str, link: Link) -> Result<String> {
    let page = tokio::fs::read_to_string(folder.join("index.html")).await.map_err(crate::Error::ours)?;
    if limit(app, address).is_err() {
        return Ok(page);
    }
    let card = match card(app, &link).await {
        Ok(card) => card,
        // Nothing there, or nothing for them to see.
        Err(error) if error.0.code == Code::NotFound => Card::nothing(),
        Err(error) => return Err(error),
    };
    Ok(tagged(&page, &card))
}

// Their own switch.

#[derive(Serialize, Deserialize, FromRow)]
pub struct Switch {
    on: bool,
    /// Whether an admin says no, whatever this says.
    #[serde(default)]
    shut: bool,
}

pub async fn switch(State(app): State<App>, SignedIn(who): SignedIn) -> Result<Json<Switch>> {
    Ok(Json(sqlx::query_as("select public_page as \"on\", page_shut or public_hidden as shut from accounts where id = $1").bind(who.account.0).fetch_one(&app.db).await?))
}

pub async fn set_switch(State(app): State<App>, SignedIn(who): SignedIn, Json(new): Json<Switch>) -> Result<StatusCode> {
    sqlx::query("update accounts set public_page = $2 where id = $1").bind(who.account.0).bind(new.on).execute(&app.db).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_people_wrote_stays_words() {
        let card = Card { title: "\"><script>alert(1)</script>".into(), description: "a\n'b' & c".into(), at: None, image: None, color: Some("red\">".into()) };
        let page = tagged("<head>\n<meta name=\"description\" content=\"x\">\n<title>Purrlor</title>\n</head>\n", &card);
        assert!(!page.contains("<script>") && !page.contains("content=\"x\"") && !page.contains("theme-color"));
        assert!(page.contains("<title>&quot;&gt;&lt;script&gt;alert(1)&lt;/script&gt;</title>"));
        assert!(page.contains("a &#39;b&#39; &amp; c"));
    }
}
