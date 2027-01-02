//! Reading posts: feeds, comments, profiles, and who hears of what. `docs/protocol.md`, "Posts and feeds".
use std::{collections::{BTreeMap, HashMap}, sync::Arc};

use purrlor_protocol::{Activity, Address, Addresses, Answer, Answered, Audience, COMMENTS, Code, Comment, Embed, Feed, File, Happened, Id, InSpace, LIKERS, MAX_FOLLOWS, POSTS, PageBlock, PageStyle, Person, Post, PostsAt, Profile, Remark, Video, decode, text};
use sqlx::{FromRow, PgConnection, types::Uuid};

use crate::{App, actions::list, auth::sessions::Who, error::Result, hub::Wire, log::now, media, pages, read::{self, FITS, Here}};

/// The one rule about who may see a post, for every query: `seen!("p", "$1")` is whether account `$1` may see
/// the post `p`. Its comments, files and what happened to it go by the same. What people who aren't signed in may
/// see is asked in `public.rs` alone.
macro_rules! seen {
    ($post:literal, $who:literal) => {
        concat!(
            "((not ", $post, ".shut or sees_hidden(", $who, ", ", $post, ".account, ", $post, ".space)) and (", $post, ".audience in ('public', 'signed_in') or (", $post, ".account = ", $who, " and ", $post, ".audience <> 'space')
              or (", $post, ".audience = 'followers' and exists (select from follows sf where sf.account = ", $who, " and sf.person = ", $post, ".account))
              or (", $post, ".audience = 'space' and (", $post, ".open or exists (select from members sm where sm.space = ", $post, ".space and sm.account = ", $who, ")))))"
        )
    };
}
pub(crate) use seen;

/// For everyone with an account, also as an open post of a Space. The indexes of everyone's feeds say it in these words.
macro_rules! wide {
    ($post:literal) => {
        concat!("(", $post, ".audience in ('public', 'signed_in') or ", $post, ".open)")
    };
}
pub(crate) use wide;

/// Whether a post or account is of this server, or of one whose public posts everyone here is to see: both
/// admins have to want that.
macro_rules! shared {
    ($server:literal) => {
        concat!("(", $server, " is null or ", $server, " = any(array(select domain from peers where everyone and theirs and not removed)))")
    };
}
pub(crate) use shared;

/// Whether someone wants to hear from someone else, which they don't once they have blocked them.
macro_rules! heeds {
    ($who:literal, $by:literal) => {
        concat!("not exists (select from blocks bl where bl.account = ", $who, " and bl.blocked = ", $by, ")")
    };
}
pub(crate) use heeds;

/// Not deactivated. Their public posts aren't offered to everyone any more.
macro_rules! stays {
    ($who:literal) => {
        concat!("not exists (select from accounts g where g.id = ", $who, " and g.gone is not null)")
    };
}
pub(crate) use stays;

/// What is read of each comment, for the person with this number.
macro_rules! commented {
    ($who:literal) => {
        concat!("c.*, exists (select from comment_likes l where l.comment = c.id and l.account = ", $who, ") as liked, (select b.id from posts b where b.of_comment = c.id and b.account = ", $who, " and b.bare) as reposted,
            a.name, o.display, o.avatar, t.account as to_account, ta.name as to_name, tp.display as to_display, tp.avatar as to_avatar")
    };
}

macro_rules! comments_of {
    () => {
        "comments c join accounts a on a.id = c.account left join profiles o on o.account = c.account
         left join comments t on t.id = c.reply left join accounts ta on ta.id = t.account left join profiles tp on tp.account = t.account"
    };
}

/// What a page of activity holds at most.
const HAPPENED: usize = 50;
/// People looked up at once.
const PEOPLE: usize = 100;
/// The most a count goes up to.
const MANY: i64 = 100;
/// Characters of what a line about something begins with.
pub const PREVIEW: usize = 160;

pub fn audience(name: &str, space: Option<Uuid>) -> Audience {
    match (name, space) {
        ("space", Some(space)) => Audience::Space(Id(space)),
        ("space", None) => Audience::Unknown,
        _ => name.parse().unwrap_or(Audience::Unknown),
    }
}

/// What a message begins with, in plain words: spoilers hidden, and not too long.
pub fn preview(said: &str) -> String {
    shortened(&text::plain(said))
}

/// The same of a post or a comment.
pub fn preview_post(said: &str) -> String {
    shortened(&text::plain_post(said))
}

fn shortened(line: &str) -> String {
    let line = line.trim();
    match line.char_indices().nth(PREVIEW) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line.into(),
    }
}

/// Someone as a row holds them.
#[derive(FromRow)]
pub(crate) struct Someone {
    pub(crate) account: Uuid,
    name: String,
    display: Option<String>,
    avatar: Option<String>,
    /// Only asked for where the answer is for how people look.
    #[sqlx(default)]
    color: Option<String>,
}

impl Someone {
    pub(crate) fn person(self, app: &App) -> Person {
        Person { account: Id(self.account), name: app.full_name(&self.name), display: self.display.unwrap_or_default(), avatar: self.avatar.map(|hash| app.media_name(&hash)), color: self.color }
    }
}

#[derive(FromRow)]
struct Row {
    id: Uuid,
    n: i64,
    at: i64,
    #[sqlx(flatten)]
    by: Someone,
    audience: String,
    space: Option<Uuid>,
    open: bool,
    of_space: Option<Uuid>,
    place: String,
    /// What the Space of an open one is called.
    called: Option<String>,
    text: String,
    edited: bool,
    files: Option<Vec<u8>>,
    embeds: Option<Vec<u8>>,
    mentions: Option<Vec<u8>>,
    repost: bool,
    bare: bool,
    original: Option<Uuid>,
    of_comment: Option<Uuid>,
    likes: i64,
    comments: i64,
    reposts: i64,
    liked: bool,
    reposted: Option<Uuid>,
    title: Option<String>,
    duration: Option<i32>,
    thumbnail: Option<Vec<u8>>,
    views: i64,
    nsfw: bool,
    nsfw_forced: bool,
    warning: String,
    shut: bool,
    pinned: bool,
    muted: bool,
}

async fn rows(db: &mut PgConnection, viewer: Option<Id>, ids: &[Uuid]) -> Result<Vec<Row>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    Ok(sqlx::query_as(concat!(
        "select p.*, a.name, o.display, o.avatar, (select s.name from spaces s where p.open and s.id = p.space) as called,
            exists (select from post_likes l where l.post = p.id and l.account = $1) as liked,
            (select b.id from posts b where b.original = p.id and b.account = $1 and b.bare) as reposted, coalesce(o.pinned = p.id, false) as pinned,
            exists (select from post_mutes u where u.account = $1 and u.post = p.id) as muted
         from posts p join accounts a on a.id = p.account left join profiles o on o.account = p.account
         where p.id = any($2) and (($1 is null and not p.shut) or ", seen!("p", "$1"), ")"
    )).bind(viewer.map(|viewer| viewer.0)).bind(ids).fetch_all(db).await?)
}

/// These posts for one person, newest first, with what they repost. Ones they can't see are left out.
pub(crate) async fn load(app: &App, db: &mut PgConnection, viewer: Id, ids: &[Uuid]) -> Result<Vec<Post>> {
    whole(app, db, Some(viewer), ids).await
}

/// These posts for a server that may have them, with what they repost as far as that is for as many or more.
pub(crate) async fn plain(app: &App, db: &mut PgConnection, ids: &[Uuid]) -> Result<Vec<Post>> {
    whole(app, db, None, ids).await
}

/// These people as they are shown.
pub(crate) async fn persons(app: &App, db: &mut PgConnection, ids: &[Uuid]) -> Result<Vec<Person>> {
    let rows: Vec<Someone> = sqlx::query_as("select a.id as account, a.name, o.display, o.avatar, coalesce(o.color, '') as color from accounts a left join profiles o on o.account = a.id where a.id = any($1)").bind(ids).fetch_all(db).await?;
    Ok(rows.into_iter().map(|row| row.person(app)).collect())
}

async fn whole(app: &App, db: &mut PgConnection, viewer: Option<Id>, ids: &[Uuid]) -> Result<Vec<Post>> {
    let mut found = rows(db, viewer, ids).await?;
    found.sort_by_key(|row| std::cmp::Reverse(row.n));
    let mut wanted: Vec<Uuid> = found.iter().filter_map(|row| row.original).collect();
    wanted.sort_unstable();
    wanted.dedup();
    let shown = rows(db, viewer, &wanted).await?;
    // Most show no comment, and then nothing is asked.
    let wanted: Vec<Uuid> = found.iter().chain(&shown).filter_map(|row| row.of_comment).collect();
    let remarks = if wanted.is_empty() { HashMap::new() } else { remarks(app, db, viewer, &wanted).await? };
    let remarked = |post: &mut Post, comment: Option<Uuid>| {
        let shown = comment.and_then(|id| remarks.get(&id)).filter(|shown| viewer.is_some() || shown.audience.is_wide() || shown.open || shown.audience == post.audience);
        post.remark = shown.cloned().map(Box::new);
    };
    let originals: HashMap<Uuid, Post> = shown.into_iter().map(|row| {
        let (id, comment, mut post) = (row.id, row.of_comment, post(app, row).0);
        remarked(&mut post, comment);
        (id, post)
    }).collect();
    // Someone's bare repost of what isn't there for this person shows them nothing.
    found.retain(|row| !row.bare || viewer.is_none_or(|viewer| viewer.0 == row.by.account) || row.original.is_some_and(|id| originals.contains_key(&id)) || row.of_comment.is_some_and(|id| remarks.contains_key(&id)));
    Ok(found.into_iter().map(|row| {
        let comment = row.of_comment;
        let (mut post, original) = post(app, row);
        let shown = original.and_then(|id| originals.get(&id)).filter(|shown| viewer.is_some() || shown.audience.is_wide() || shown.open.is_some() || shown.audience == post.audience);
        post.original = shown.cloned().map(Box::new);
        remarked(&mut post, comment);
        post
    }).collect())
}

#[derive(FromRow)]
struct RemarkRow {
    #[sqlx(flatten)]
    comment: CommentRow,
    audience: String,
    space: Option<Uuid>,
    open: bool,
    whose: Uuid,
}

/// Comments that posts show, as far as this person may see them, by their IDs.
pub(crate) async fn remarks(app: &App, db: &mut PgConnection, viewer: Option<Id>, ids: &[Uuid]) -> Result<HashMap<Uuid, Remark>> {
    let (who, mut all) = (viewer.map(|viewer| viewer.0), HashMap::new());
    let rows: Vec<RemarkRow> = sqlx::query_as(concat!(
        "select ", commented!("$1"), ", p.audience, p.space, p.open, p.account as whose from ", comments_of!(), " join posts p on p.id = c.post where c.id = any($2) and (($1 is null and not p.shut) or ", seen!("p", "$1"), ")"
    )).bind(who).bind(ids).fetch_all(&mut *db).await?;
    let whose: Vec<Uuid> = rows.iter().map(|row| row.whose).collect();
    let people: HashMap<Uuid, Person> = persons(app, db, &whose).await?.into_iter().map(|person| (person.account.0, Person { color: None, ..person })).collect();
    for row in rows {
        let Some(to) = people.get(&row.whose).cloned() else { continue };
        let (id, post) = (row.comment.id, Id(row.comment.post));
        all.insert(id, Remark { post, to, audience: audience(&row.audience, row.space), open: row.open, comment: comment(app, row.comment) });
    }
    if app.peers.none() {
        return Ok(all);
    }
    type Away = (Uuid, Vec<u8>, i64, Option<Uuid>);
    let away: Vec<Away> = sqlx::query_as(
        "select w.comment, w.remark, (select count(*) from posts b where b.of_comment = w.comment and b.home is null), (select b.id from posts b where b.of_comment = w.comment and b.account = $1 and b.bare)
         from comments_away w where w.comment = any($2) and ($1 is null or w.space is null or exists (select from members m where m.space = w.space and m.account = $1))",
    ).bind(who).bind(ids).fetch_all(db).await?;
    for (id, bytes, ours, reposted) in away {
        let Ok(mut remark) = decode::<Remark>(&bytes) else { continue };
        (remark.comment.reposts, remark.comment.reposted) = (remark.comment.reposts + ours, reposted.map(Id));
        all.insert(id, remark);
    }
    Ok(all)
}

fn post(app: &App, row: Row) -> (Post, Option<Uuid>) {
    let video = row.title.zip(row.thumbnail.and_then(|bytes| decode(&bytes).ok()))
        .map(|(title, thumbnail)| Box::new(Video { title, duration: row.duration.unwrap_or(0) as u32, thumbnail, views: row.views }));
    let open = if row.open { row.space.zip(row.called) } else { row.of_space.map(|space| (space, row.place)) };
    let open = open.map(|(id, name)| Box::new(InSpace { id: Id(id), name }));
    let post = Post {
        id: Id(row.id), n: row.n, at: row.at, by: row.by.person(app), audience: audience(&row.audience, row.space), open, text: row.text, edited: row.edited,
        files: list(row.files), embeds: list(row.embeds), mentions: list(row.mentions), likes: row.likes, comments: row.comments, reposts: row.reposts,
        liked: row.liked, reposted: row.reposted.map(Id), repost: row.repost, original: None, remark: None, video,
        nsfw: row.nsfw || row.nsfw_forced, nsfw_forced: row.nsfw_forced, nsfw_own: row.nsfw && row.nsfw_forced, warning: row.warning, hidden: row.shut, pinned: row.pinned, muted: row.muted,
    };
    (post, row.original)
}

/// Gathers what opens the files of an answer.
pub(crate) struct Opens<'a> {
    app: &'a App,
    viewer: Id,
    until: i64,
    all: BTreeMap<String, String>,
}

impl<'a> Opens<'a> {
    pub(crate) fn new(app: &'a App, viewer: Id) -> Self {
        Self { app, viewer, until: media::until(), all: BTreeMap::new() }
    }

    fn add(&mut self, media: &str) {
        if !self.all.contains_key(media) {
            let query = media::address(self.app, self.viewer, purrlor_protocol::hash_of(media), self.until);
            self.all.insert(media.to_owned(), query);
        }
    }

    pub(crate) fn files<'b>(&mut self, files: impl IntoIterator<Item = &'b File>) {
        files.into_iter().for_each(|file| self.add(&file.media));
    }

    pub(crate) fn person(&mut self, person: &Person) {
        if let Some(avatar) = &person.avatar {
            self.add(avatar);
        }
    }

    pub(crate) fn post(&mut self, post: &Post) {
        self.person(&post.by);
        self.files(&post.files);
        self.files(post.video.iter().map(|video| &video.thumbnail));
        self.files(post.embeds.iter().flat_map(Embed::files));
        if let Some(original) = &post.original {
            self.post(original);
        }
        if let Some(remark) = &post.remark {
            self.comment(&remark.comment);
        }
    }

    pub(crate) fn comment(&mut self, comment: &Comment) {
        self.person(&comment.by);
        self.files(&comment.files);
    }

    pub(crate) fn done(self) -> Addresses {
        let addresses = self.all.into_iter().map(|(media, query)| Address { media, query }).collect();
        Addresses { addresses, seconds: (self.until - now() / 1000).max(0) as u64 }
    }
}

/// A post's place, ID and author.
type Place = (i64, Uuid, Uuid);

/// Which of one person's posts.
#[derive(Clone, Copy, PartialEq)]
pub enum Only {
    All,
    /// With pictures or videos.
    Files,
    Videos,
    /// Of a Space, whoever asks wrote them.
    Mine,
}

/// The home feed's query, or that of the videos in it. Everyone's newest post says how far back a page can go at
/// most: then only what is newer has to be read, and not a page of each person's posts.
macro_rules! followed {
    ($only:literal) => {
        concat!(
            "with who as materialized (select $1::uuid as account union select person from follows where account = $1),
             low as (select x.n from who
                cross join lateral (select p.n from posts p where p.account = who.account and p.n < $2", $only, " and ", seen!("p", "$1"), " order by p.n desc limit 1) x
                order by x.n desc offset $3 - 1 limit 1)
             select n, id, account from (
                select x.* from who
                    cross join lateral (select p.n, p.id, p.account from posts p where p.account = who.account and p.n < $2 and p.n >= coalesce((select n from low), 0)", $only, " and ", seen!("p", "$1"), " order by p.n desc limit $3) x
                union
                select x.* from space_follows s
                    cross join lateral (select p.n, p.id, p.account from posts p where p.space = s.space and p.n < $2", $only, " and ", seen!("p", "$1"), " and ", heeds!("$1", "p.account"), " order by p.n desc limit $3) x where s.account = $1
                union
                select x.* from space_follows s
                    cross join lateral (select p.n, p.id, p.account from posts p where p.of_space = s.space and p.n < $2", $only, " and not p.shut and ", heeds!("$1", "p.account"), " order by p.n desc limit $3) x where s.account = $1
             ) found order by n desc limit $3"
        )
    };
}

/// The newest posts of a feed before a number, newest first. Each part of the home feed is read from an index
/// that is in order already, and only as far as a page goes, so that it doesn't matter how much there is.
async fn newest(db: &mut PgConnection, viewer: Id, feed: Feed, before: i64, only: Only, most: i64) -> Result<Vec<Place>> {
    let (query, whose) = match feed {
        Feed::Home => (followed!(""), None),
        Feed::Everyone => (concat!("select n, id, account from posts where ", wide!("posts"), " and not shut and ", shared!("home"), " and ", stays!("posts.account"), " and n < $2 and ", heeds!("$1", "posts.account"), " order by n desc limit $3"), None),
        Feed::Space(space) if only == Only::Mine => (concat!("select p.n, p.id, p.account from posts p where p.account = $1 and p.space = $4 and p.n < $2 and ", seen!("p", "$1"), " order by p.n desc limit $3"), Some(space)),
        Feed::Space(space) => (concat!("with inside as materialized (select from members where space = $4 and account = $1)
            select n, id, account from (
                (select n, id, account from posts where space = $4 and n < $2 and (open or exists (select from inside)) and (not shut or sees_hidden($1, account, space)) and ", heeds!("$1", "posts.account"), " order by n desc limit $3)
                union all (select n, id, account from posts where of_space = $4 and n < $2 and not shut and ", heeds!("$1", "posts.account"), " order by n desc limit $3)
            ) found order by n desc limit $3"), Some(space)),
        Feed::Watch => (concat!("select p.n, p.id, p.account from posts p where p.title is not null and ", wide!("p"), " and not p.shut and ", shared!("p.home"), " and ", stays!("p.account"), " and p.n < $2 and ", heeds!("$1", "p.account"), " and ", seen!("p", "$1"), " order by p.n desc limit $3"), None),
        Feed::WatchFollowing => (followed!(" and p.title is not null"), None),
        Feed::Person(person) if only == Only::Videos => (concat!("select p.n, p.id, p.account from posts p where p.account = $4 and p.title is not null and p.n < $2 and ", seen!("p", "$1"), " order by p.n desc limit $3"), Some(person)),
        Feed::Person(person) if only == Only::Files => (concat!("select p.n, p.id, p.account from posts p where p.account = $4 and p.files is not null and p.n < $2 and ", seen!("p", "$1"), " order by p.n desc limit $3"), Some(person)),
        Feed::Person(person) => (concat!("select p.n, p.id, p.account from posts p where p.account = $4 and p.n < $2 and ", seen!("p", "$1"), " order by p.n desc limit $3"), Some(person)),
        Feed::Liked => (concat!("select p.n, p.id, p.account from posts p join post_likes l on l.post = p.id and l.account = $1 where p.n < $2 and ", seen!("p", "$1"), " order by p.n desc limit $3"), None),
        Feed::Hidden => (concat!("select p.n, p.id, p.account from posts p where p.shut and p.account <> $1 and p.n < $2 and ", seen!("p", "$1"), " order by p.n desc limit $3"), None),
        Feed::Unknown => return Err(Code::BadRequest.into()),
    };
    let mut query = sqlx::query_as(query).bind(viewer.0).bind(before).bind(most);
    if let Some(whose) = whose {
        query = query.bind(whose.0);
    }
    Ok(query.fetch_all(db).await?)
}

/// `not_found` for the posts of a Space they aren't in, if it doesn't show them to others.
async fn may_read(app: &App, db: &mut PgConnection, who: &Who, feed: Feed) -> Result<()> {
    let Feed::Space(space) = feed else { return Ok(()) };
    let Err(error) = Here::find(app, &mut *db, who, space, now()).await else { return Ok(()) };
    let open: bool = error.0.code == Code::NotFound && sqlx::query_scalar("select exists (select from spaces where id = $1 and open_posts) or exists (select from posts where of_space = $1)").bind(space.0).fetch_one(db).await?;
    if open { Ok(()) } else { Err(error) }
}

pub async fn feed(app: &App, db: &mut PgConnection, who: &Who, feed: Feed, before: Option<i64>, only: Only) -> Result<Answer> {
    // However it is asked, it may not take long.
    sqlx::query("set local statement_timeout = '3s'").execute(&mut *db).await?;
    may_read(app, db, who, feed).await?;
    let at: i64 = sqlx::query_scalar("select last from feed_clock").fetch_one(&mut *db).await?;
    let places = newest(db, who.account, feed, before.unwrap_or(i64::MAX), only, POSTS as i64 + 1).await?;
    page(app, db, who, places, at).await
}

/// A page of posts, from one more than fit it.
pub async fn page(app: &App, db: &mut PgConnection, who: &Who, places: Vec<Place>, at: i64) -> Result<Answer> {
    let mut more = places.len() > POSTS;
    let ids: Vec<Uuid> = places.iter().take(POSTS).map(|place| place.1).collect();
    let (mut posts, mut size, mut opens) = (Vec::new(), 0, Opens::new(app, who.account));
    for post in load(app, db, who.account, &ids).await? {
        size += post.weight();
        if size > FITS && !posts.is_empty() {
            more = true;
            break;
        }
        opens.post(&post);
        posts.push(post);
    }
    Ok(Answer::Feed { posts, more, at, files: opens.done() })
}

#[derive(FromRow)]
struct CommentRow {
    id: Uuid,
    post: Uuid,
    n: i64,
    at: i64,
    #[sqlx(flatten)]
    by: Someone,
    text: String,
    edited: bool,
    files: Option<Vec<u8>>,
    mentions: Option<Vec<u8>>,
    reply: Option<Uuid>,
    to_account: Option<Uuid>,
    to_name: Option<String>,
    to_display: Option<String>,
    to_avatar: Option<String>,
    likes: i64,
    liked: bool,
    reposts: i64,
    reposted: Option<Uuid>,
    nsfw: bool,
    nsfw_forced: bool,
}

fn comment(app: &App, row: CommentRow) -> Comment {
    let to = row.to_account.zip(row.to_name).map(|(account, name)| Someone { account, name, display: row.to_display, avatar: row.to_avatar, color: None });
    let reply = row.reply.zip(to).map(|(comment, to)| Answered { comment: Id(comment), by: to.person(app) });
    Comment { id: Id(row.id), n: row.n, at: row.at, by: row.by.person(app), text: row.text, edited: row.edited, reply, files: list(row.files), mentions: list(row.mentions), likes: row.likes, liked: row.liked, reposts: row.reposts, reposted: row.reposted.map(Id), nsfw: row.nsfw || row.nsfw_forced, nsfw_forced: row.nsfw_forced, nsfw_own: row.nsfw && row.nsfw_forced }
}

/// A page of a post's comments, oldest first, and whether there are some before them. Those of people they have
/// blocked are left out. It doesn't check that
/// they can see the post.
async fn some_comments(app: &App, db: &mut PgConnection, viewer: Id, post: Id, before: i64) -> Result<(Vec<Comment>, bool)> {
    let mut rows: Vec<CommentRow> = sqlx::query_as(concat!(
        "select ", commented!("$4"), " from ", comments_of!(), " where c.post = $1 and c.n < $2 and ", heeds!("$4", "c.account"), " order by c.n desc limit $3",
    )).bind(post.0).bind(before).bind(COMMENTS as i64 + 1).bind(viewer.0).fetch_all(db).await?;
    let more = rows.len() > COMMENTS;
    rows.truncate(COMMENTS);
    Ok((rows.into_iter().rev().map(|row| comment(app, row)).collect(), more))
}

pub async fn one(app: &App, db: &mut PgConnection, who: &Who, id: Id) -> Result<Answer> {
    let post = load(app, db, who.account, &[id.0]).await?.pop().ok_or(Code::NotFound)?;
    let (comments, more) = some_comments(app, db, who.account, id, i64::MAX).await?;
    let mut opens = Opens::new(app, who.account);
    opens.post(&post);
    comments.iter().for_each(|comment| opens.comment(comment));
    Ok(Answer::Post { post: Box::new(post), comments, more, files: opens.done() })
}

/// Whether someone may see a post.
pub async fn sees(db: &mut PgConnection, viewer: Id, post: Id) -> Result<bool> {
    Ok(sqlx::query_scalar(concat!("select exists (select from posts p where p.id = $2 and ", seen!("p", "$1"), ")")).bind(viewer.0).bind(post.0).fetch_one(db).await?)
}

pub async fn comments(app: &App, db: &mut PgConnection, who: &Who, post: Id, before: i64) -> Result<Answer> {
    if !sees(db, who.account, post).await? {
        return Err(Code::NotFound.into());
    }
    let (comments, more) = some_comments(app, db, who.account, post, before).await?;
    let mut opens = Opens::new(app, who.account);
    comments.iter().for_each(|comment| opens.comment(comment));
    Ok(Answer::Comments { comments, more, files: opens.done() })
}

/// Who likes a post or one of its comments, the latest first.
pub async fn likes(app: &App, db: &mut PgConnection, who: &Who, post: Id, comment: Option<Id>) -> Result<Answer> {
    if !sees(db, who.account, post).await? {
        return Err(Code::NotFound.into());
    }
    let query = match comment {
        None => concat!("select a.id as account, a.name, o.display, o.avatar from post_likes l join accounts a on a.id = l.account left join profiles o on o.account = a.id where l.post = $1 and $2::uuid is null and ", heeds!("$3", "l.account"), " order by l.at desc, a.id limit $4"),
        Some(_) => concat!("select a.id as account, a.name, o.display, o.avatar from comment_likes l join comments c on c.id = l.comment join accounts a on a.id = l.account left join profiles o on o.account = a.id where c.post = $1 and c.id = $2 and ", heeds!("$3", "l.account"), " order by l.at desc, a.id limit $4"),
    };
    let rows: Vec<Someone> = sqlx::query_as(query).bind(post.0).bind(comment.map(|id| id.0)).bind(who.account.0).bind(LIKERS as i64).fetch_all(db).await?;
    let people: Vec<Person> = rows.into_iter().map(|row| row.person(app)).collect();
    let mut opens = Opens::new(app, who.account);
    people.iter().for_each(|person| opens.person(person));
    Ok(Answer::People { people, files: opens.done() })
}

/// Who follows someone, or whom they follow, by name.
pub async fn circle(app: &App, db: &mut PgConnection, who: &Who, account: Id, following: bool, after: Option<Id>) -> Result<Answer> {
    let query = if following {
        concat!("select a.id as account, a.name, o.display, o.avatar from follows f join accounts a on a.id = f.person left join profiles o on o.account = a.id where f.account = $1 and a.gone is null and ", heeds!("$2", "a.id"), " and a.name > coalesce((select name from accounts where id = $3), '') order by a.name limit $4")
    } else {
        concat!("select a.id as account, a.name, o.display, o.avatar from follows f join accounts a on a.id = f.account left join profiles o on o.account = a.id where f.person = $1 and a.gone is null and ", heeds!("$2", "a.id"), " and a.name > coalesce((select name from accounts where id = $3), '') order by a.name limit $4")
    };
    let rows: Vec<Someone> = sqlx::query_as(query).bind(account.0).bind(who.account.0).bind(after.map(|id| id.0)).bind(LIKERS as i64).fetch_all(db).await?;
    let (people, files) = shown(app, who.account, rows);
    Ok(Answer::People { people, files })
}

/// Videos of one person that are on their page.
pub async fn picked(app: &App, db: &mut PgConnection, who: &Who, account: Id, ids: &[Id]) -> Result<Answer> {
    if ids.len() > POSTS {
        return Err(Code::TooLarge.into());
    }
    let ids: Vec<Uuid> = ids.iter().map(|id| id.0).collect();
    let mut posts = load(app, db, who.account, &ids).await?;
    posts.retain(|post| post.by.account == account && post.video.is_some());
    let at: i64 = sqlx::query_scalar("select last from feed_clock").fetch_one(db).await?;
    let mut opens = Opens::new(app, who.account);
    posts.iter().for_each(|post| opens.post(post));
    Ok(Answer::Feed { posts, more: false, at, files: opens.done() })
}

/// Notes for these people of this server that an artist takes commissions again. Whoever hasn't seen that since the
/// last time isn't told twice.
pub async fn opened(db: &mut PgConnection, artist: Id, to: &[Uuid], at: i64) -> Result<Vec<(i64, Uuid)>> {
    sqlx::query("delete from activity where account = any($1) and by = $2 and what = 'open' and seen").bind(to).bind(artist.0).execute(&mut *db).await?;
    Ok(sqlx::query_as(concat!("insert into activity (id, account, at, what, by) select gen_random_uuid(), a.id, $3, 'open', $2 from accounts a where a.id = any($1) and a.server is null and ", heeds!("a.id", "$2"), " on conflict do nothing returning n, account"))
        .bind(to).bind(artist.0).bind(at).fetch_all(db).await?)
}

/// Notes for someone of this server that they are invited to a Space, in place of what was noted of it before. Not if
/// they are in it, or have blocked whoever does it.
#[allow(clippy::too_many_arguments)]
pub async fn invited(db: &mut PgConnection, person: Id, by: Id, invite: Id, space: Id, name: &str, home: Option<&str>, at: i64) -> Result<Option<i64>> {
    sqlx::query("delete from activity where account = $1 and invited = $2").bind(person.0).bind(space.0).execute(&mut *db).await?;
    Ok(sqlx::query_scalar(concat!("insert into activity (id, account, at, what, by, about, invited, said, home) select gen_random_uuid(), a.id, $3, 'invited', $2, $4, $5, $6, $7 from accounts a where a.id = $1 and a.server is null and ", heeds!("a.id", "$2"), " and not exists (select from members where space = $5 and account = $1) returning n"))
        .bind(person.0).bind(by.0).bind(at).bind(invite.0).bind(space.0).bind(preview(name)).bind(home).fetch_optional(db).await?)
}

#[derive(FromRow)]
struct ProfileRow {
    #[sqlx(flatten)]
    person: Someone,
    bio: Option<String>,
    color: Option<String>,
    banner: Option<Vec<u8>>,
    page: Option<Vec<u8>>,
    style: Option<Vec<u8>>,
    brought: Option<bool>,
    hidden: bool,
    server: Option<String>,
    following: bool,
    waiting: bool,
    followers: i64,
    follows: i64,
    pinned: Option<Uuid>,
}

pub async fn profile(app: &App, db: &mut PgConnection, who: &Who, name: &str) -> Result<Answer> {
    let name = app.stored_name(name);
    let row: Option<ProfileRow> = sqlx::query_as(
        "select a.id as account, a.name, o.display, o.avatar, o.bio, o.color, o.banner, o.page, o.style, o.brought, o.pinned, a.public_hidden as hidden, a.server, exists (select from follows where account = $1 and person = a.id) as following,
            exists (select from commission_waits where account = $1 and artist = a.id) as waiting,
            (select count(*) from follows f join accounts x on x.id = f.account where f.person = a.id and x.gone is null) as followers,
            (select count(*) from follows f join accounts x on x.id = f.person where f.account = a.id and x.gone is null) as follows
         from accounts a left join profiles o on o.account = a.id where a.name = $2",
    ).bind(who.account.0).bind(name).fetch_optional(&mut *db).await?;
    let row = row.ok_or(Code::NotFound)?;
    let banner: Option<File> = row.banner.and_then(|bytes| decode(&bytes).ok());
    let person = row.person.person(app);
    // A page that an admin hid is there for its owner alone. The others get the plain profile.
    let own = person.account == who.account;
    let (mut page, style) = if row.hidden && !own { Default::default() } else { pages::read(row.page, row.style) };
    // Someone else's server has filled theirs in.
    if row.server.is_none() {
        pages::fill(app, db, person.account, Some(who.account), &mut page).await?;
    }
    // What is known here of someone elsewhere is only what people here have to do with it.
    let (followers, follows) = if row.server.is_none() { (Some(row.followers), Some(row.follows)) } else { (None, None) };
    let pinned = load(app, db, who.account, row.pinned.as_slice()).await?.pop().map(Box::new);
    let (brought, hidden) = (row.brought.unwrap_or(false) && own, row.hidden && own);
    let profile = Profile { person, bio: row.bio.unwrap_or_default(), color: row.color.unwrap_or_default(), banner, page, style, brought, hidden, following: row.following, followers, follows, waiting: row.waiting, pinned };
    let mut opens = Opens::new(app, who.account);
    if let Some(pinned) = &profile.pinned {
        opens.post(pinned);
    }
    opens.person(&profile.person);
    opens.files(&profile.banner);
    opens.files(profile.page.files().chain(profile.style.as_deref().and_then(PageStyle::picture)));
    for block in &profile.page.0 {
        match block {
            PageBlock::Friends { people, .. } => people.iter().for_each(|person| opens.person(person)),
            PageBlock::Commissions { jobs, .. } => jobs.iter().filter_map(|job| job.client.as_ref()).for_each(|person| opens.person(person)),
            _ => {}
        }
    }
    Ok(Answer::Profile { profile: Box::new(profile), files: opens.done() })
}

fn shown(app: &App, viewer: Id, rows: Vec<Someone>) -> (Vec<Person>, Addresses) {
    let mut opens = Opens::new(app, viewer);
    let people: Vec<Person> = rows.into_iter().map(|row| row.person(app)).collect();
    people.iter().for_each(|person| opens.person(person));
    (people, opens.done())
}

pub async fn people(app: &App, db: &mut PgConnection, who: &Who, accounts: &[Id]) -> Result<Answer> {
    if accounts.len() > PEOPLE {
        return Err(Code::TooLarge.into());
    }
    let rows = sqlx::query_as("select a.id as account, a.name, o.display, o.avatar, coalesce(o.color, '') as color from accounts a left join profiles o on o.account = a.id where a.id = any($1) order by a.name")
        .bind(accounts.iter().map(|id| id.0).collect::<Vec<_>>()).fetch_all(db).await?;
    let (people, files) = shown(app, who.account, rows);
    Ok(Answer::People { people, files })
}

/// The same by name. What is known here of someone from another server may be old, so that one is asked too, and the
/// app is told if there is something newer.
pub async fn faces(app: &App, db: &mut PgConnection, who: &Who, names: &[String]) -> Result<Answer> {
    if names.len() > PEOPLE {
        return Err(Code::TooLarge.into());
    }
    let names: Vec<String> = names.iter().map(|name| app.stored_name(name)).collect();
    let rows: Vec<Someone> = sqlx::query_as("select a.id as account, a.name, o.display, o.avatar, coalesce(o.color, '') as color from accounts a left join profiles o on o.account = a.id where a.name = any($1) and a.vouched")
        .bind(&names).fetch_all(db).await?;
    crate::peers::look_again(app, rows.iter().map(|row| row.name.as_str()));
    let (people, files) = shown(app, who.account, rows);
    Ok(Answer::People { people, files })
}

pub async fn follows(app: &App, db: &mut PgConnection, who: &Who) -> Result<Answer> {
    let rows = sqlx::query_as("select a.id as account, a.name, o.display, o.avatar from follows f join accounts a on a.id = f.person left join profiles o on o.account = a.id where f.account = $1 order by a.name limit $2")
        .bind(who.account.0).bind(MAX_FOLLOWS).fetch_all(&mut *db).await?;
    // One they aren't in is named as long as anyone may know of it.
    let spaces: Vec<(Uuid, bool, Option<String>)> = sqlx::query_as(
        "select f.space, exists (select from members m where m.space = f.space and m.account = $1),
            coalesce((select name from spaces s where s.id = f.space and s.public), (select place from posts p where p.of_space = f.space order by p.n desc limit 1))
         from space_follows f where f.account = $1 order by f.space",
    ).bind(who.account.0).fetch_all(db).await?;
    let (people, files) = shown(app, who.account, rows);
    let open = spaces.iter().filter(|(_, inside, _)| !inside).map(|(space, _, name)| InSpace { id: Id(*space), name: name.clone().unwrap_or_default() }).collect();
    Ok(Answer::Follows { people, spaces: spaces.into_iter().map(|(space, ..)| Id(space)).collect(), open, files })
}

#[derive(FromRow)]
struct Line {
    n: i64,
    id: Uuid,
    at: i64,
    what: String,
    #[sqlx(flatten)]
    by: Someone,
    post: Uuid,
    about: Option<Uuid>,
    space: Option<Uuid>,
    channel: Option<Uuid>,
    home: Option<String>,
    quote: bool,
    remark: bool,
    text: String,
    seen: bool,
}

/// What someone may still know of what others did: what is on a post they can't see any more isn't theirs to know, nor
/// what was said in a Space they have left.
macro_rules! known {
    () => {
        concat!("x.account = $1 and ", heeds!("$1", "x.by"), " and (x.post is null or ", seen!("p", "$1"), ") and (x.repost is null or ", seen!("r", "$1"), ")
            and (x.space is null or exists (select from members there where there.space = x.space and there.account = $1))")
    };
}

/// What others did with someone's posts and comments and said to them, from tables that hold it only while it is so.
macro_rules! happened {
    ($more:literal) => {
        concat!(
            "select x.n, x.id, x.at, x.what, x.by as account, a.name, o.display, o.avatar, coalesce(x.post, x.id) as post, coalesce(x.repost, x.comment, x.message, x.about) as about, coalesce(x.space, x.invited) as space, x.channel, x.home, x.quote, x.remark,
                case when x.said is not null then x.said
                    when x.quote and r.warning <> '' then 'Content warning: ' || r.warning when x.quote and (r.nsfw or r.nsfw_forced) then 'Marked NSFW' when x.quote and r.text <> '' then r.text
                    when c.id is null and p.account <> x.account and p.warning <> '' then 'Content warning: ' || p.warning
                    when (c.id is not null and c.account <> x.account and (c.nsfw or c.nsfw_forced)) or (c.id is null and p.account <> x.account and (p.nsfw or p.nsfw_forced)) then 'Marked NSFW'
                    when c.id is not null then c.text else coalesce(nullif(p.text, ''), p.title, '') end as text, x.seen
             from activity x join accounts a on a.id = x.by left join posts p on p.id = x.post left join profiles o on o.account = x.by
             left join comments c on c.id = x.comment left join posts r on r.id = x.repost
             where ", known!(), " ", $more
        )
    };
}

fn line(app: &App, row: Line) -> Activity {
    let text = if row.channel.is_some() || row.what == Happened::Invited.name() { preview(&row.text) } else { preview_post(&row.text) };
    Activity { id: Id(row.id), n: row.n, at: row.at, what: Happened::from_name(&row.what), by: row.by.person(app), post: Id(row.post), about: row.about.map(Id), space: row.space.map(Id), channel: row.channel.map(Id), server: row.home, quote: row.quote, remark: row.remark, text, seen: row.seen }
}

pub async fn activity(app: &App, db: &mut PgConnection, who: &Who, before: Option<i64>, mentions: bool) -> Result<Answer> {
    let mut rows: Vec<Line> = sqlx::query_as(happened!("and x.n < $2 and (not $4 or x.what = any($5)) order by x.n desc limit $3")).bind(who.account.0).bind(before.unwrap_or(i64::MAX)).bind(HAPPENED as i64 + 1).bind(mentions).bind(Happened::MENTIONS.map(Happened::name)).fetch_all(db).await?;
    let more = rows.len() > HAPPENED;
    rows.truncate(HAPPENED);
    let activity: Vec<Activity> = rows.into_iter().map(|row| line(app, row)).collect();
    let mut opens = Opens::new(app, who.account);
    activity.iter().for_each(|each| opens.person(&each.by));
    Ok(Answer::Activity { activity, more, files: opens.done() })
}

/// What someone hasn't seen of what happened on one post from a number on, newest first: either likes and
/// reposts, or the rest. On no post, who follows them, or invites them and takes commissions.
pub async fn unseen_on(app: &App, db: &mut PgConnection, account: Id, post: Option<Id>, from: i64, quiet: bool) -> Result<Vec<Activity>> {
    let Some(post) = post else {
        let rows: Vec<Line> = sqlx::query_as(happened!("and not x.seen and x.n >= $2 and x.what = any($4) order by x.n desc limit $3")).bind(account.0).bind(from).bind(MANY).bind(if quiet { vec!["follow"] } else { vec!["open", "invited"] }).fetch_all(db).await?;
        return Ok(rows.into_iter().map(|row| line(app, row)).collect());
    };
    let rows: Vec<Line> = sqlx::query_as(happened!("and not x.seen and x.post = $2 and x.n >= $3 and (x.what = any($5)) = $6 order by x.n desc limit $4")).bind(account.0).bind(post.0).bind(from).bind(MANY).bind([Happened::Like.name(), Happened::Repost.name()]).bind(quiet).fetch_all(db).await?;
    Ok(rows.into_iter().map(|row| line(app, row)).collect())
}

/// How much they haven't seen, up to a hundred.
pub async fn unseen(db: &mut PgConnection, account: Id) -> Result<i64> {
    Ok(sqlx::query_scalar(concat!(
        "select count(*) from (select from activity x left join posts p on p.id = x.post left join posts r on r.id = x.repost where not x.seen and ", known!(), " limit $2) few"
    )).bind(account.0).bind(MANY).fetch_one(db).await?)
}

/// How far a Space's posts are for one member.
pub async fn posts_at(db: &mut PgConnection, account: Id, space: Id) -> Result<PostsAt> {
    let (last, seen, news) = sqlx::query_as(
        concat!("select coalesce((select n from posts where space = $1 and account <> $2 and not shut and ", heeds!("$2", "posts.account"), " order by n desc limit 1), 0), coalesce((select n from posts_seen where space = $1 and account = $2), 0), coalesce((select news from posts_seen where space = $1 and account = $2), 0)"),
    ).bind(space.0).bind(account.0).fetch_one(db).await?;
    Ok(PostsAt { last, seen, news })
}

/// Starts telling a connection of new posts in a feed, beginning with those after a number.
pub async fn watch(app: &App, wire: &Arc<Wire>, who: &Who, feed: Option<Feed>, after: i64) -> Result<()> {
    // First, so that one that comes while this reads isn't missed. Counting it twice does nothing.
    wire.watch(feed);
    let Some(feed) = feed else { return Ok(()) };
    let mut db = read::still(&app.db).await?;
    sqlx::query("set local statement_timeout = '3s'").execute(&mut *db).await?;
    may_read(app, &mut db, who, feed).await?;
    for (_, id, account) in newest(&mut db, who.account, feed, i64::MAX, Only::All, MANY).await?.into_iter().take_while(|place| place.0 > after) {
        if account != who.account.0 {
            wire.fresh(feed, Id(id));
        }
    }
    Ok(())
}

/// Tells those who watch a feed that a post is in, with one query however many they are.
pub async fn announce(app: &App, post: Id) -> Result<()> {
    let watching: Vec<(Arc<Wire>, Feed)> = app.hub.wires().into_iter().filter_map(|wire| wire.watching().map(|feed| (wire, feed))).collect();
    if watching.is_empty() {
        return Ok(());
    }
    let mut accounts: Vec<Uuid> = watching.iter().map(|(wire, _)| wire.account.0).collect();
    accounts.sort_unstable();
    accounts.dedup();
    type Theirs = (Uuid, Uuid, Option<Uuid>, bool, bool, bool);
    let rows: Vec<Theirs> = sqlx::query_as(concat!(
        "select v.id, p.account, coalesce(p.space, p.of_space), ", wide!("p"), " and ", shared!("p.home"), ",
            exists (select from follows where account = v.id and person = p.account) or exists (select from space_follows where account = v.id and space = coalesce(p.space, p.of_space)), p.title is not null
         from posts p cross join unnest($2::uuid[]) v(id) where p.id = $1 and p.account <> v.id and ", heeds!("v.id", "p.account"), " and ", seen!("p", "v.id")
    )).bind(post.0).bind(&accounts).fetch_all(&app.db).await?;
    let of: HashMap<Uuid, Theirs> = rows.into_iter().map(|row| (row.0, row)).collect();
    for (wire, feed) in watching {
        let Some((_, by, space, public, followed, video)) = of.get(&wire.account.0) else { continue };
        let there = match feed {
            Feed::Home => *followed,
            Feed::Everyone => *public,
            Feed::Space(id) => *space == Some(id.0),
            Feed::Person(id) => *by == id.0,
            Feed::Watch => *video && *public,
            Feed::WatchFollowing => *video && *followed,
            Feed::Liked | Feed::Hidden | Feed::Unknown => false,
        };
        if there {
            wire.fresh(feed, post);
        }
    }
    Ok(())
}
