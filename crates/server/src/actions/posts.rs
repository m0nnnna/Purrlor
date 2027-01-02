//! Posts, comments, likes, follows and profiles.
use std::collections::{BTreeMap, BTreeSet};

use purrlor_protocol::{Audience, Background, Happened, MAX_BIO, MAX_COMMENT, MAX_DISPLAY, MAX_DURATION, MAX_FOLLOWS, MAX_PEOPLE, MAX_POST_FILES, MAX_SIGNATURE, MAX_TITLE, MAX_WARNING, Nsfw, Page, PageBlock, PageStyle, Person, Shows, TAG_SCALE, THREAD, Tagged, MAX_TAGGED, Taking, Told, Video, VideoChange, text::Mention};

use super::*;
use crate::{pages, posts::{audience, heeds, seen, sees}};

/// A post as those who change it need it.
#[derive(FromRow)]
struct There {
    account: Uuid,
    audience: String,
    space: Option<Uuid>,
    text: String,
    files: Option<Vec<u8>>,
    embeds: Option<Vec<u8>>,
    unembed: Vec<String>,
    original: Option<Uuid>,
    of_post: Option<Uuid>,
    bare: bool,
    title: Option<String>,
    thumbnail: Option<Vec<u8>>,
}

/// How an audience is stored.
fn columns(audience: Audience) -> Result<(&'static str, Option<Uuid>)> {
    Ok(match audience {
        Audience::Public => ("public", None),
        Audience::SignedIn => ("signed_in", None),
        Audience::Followers => ("followers", None),
        Audience::Space(space) => ("space", Some(space.0)),
        Audience::OnlyMe => ("only_me", None),
        Audience::Unknown => return Err(Code::BadRequest.into()),
    })
}

/// Takes from files who is said to be in them.
fn tags(files: &mut [File]) -> Result<Vec<Vec<Tagged>>> {
    if files.iter().any(|file| file.people.len() > MAX_TAGGED) {
        return Err(Code::TooLarge.into());
    }
    Ok(files.iter_mut().map(|file| std::mem::take(&mut file.people)).collect())
}

/// A title is one line that says something.
fn title(said: &str) -> Result<&str> {
    let said = said.trim();
    if said.chars().count() > MAX_TITLE {
        return Err(Code::TooLarge.into());
    }
    if said.is_empty() || said.chars().any(char::is_control) { Err(Code::BadRequest.into()) } else { Ok(said) }
}

/// What someone is warned of before they open a post: one line, or nothing.
fn warning(said: &str) -> Result<&str> {
    let said = said.trim();
    if said.chars().count() > MAX_WARNING {
        return Err(Code::TooLarge.into());
    }
    if said.chars().any(char::is_control) { Err(Code::BadRequest.into()) } else { Ok(said) }
}

/// How its author has a new post covered.
pub(super) struct Cover {
    pub(super) nsfw: bool,
    pub(super) warning: String,
}

/// The most people who hear of an answer because they wrote in the same thread.
const MAX_THREAD: i64 = 50;

/// What a new post shows inside it.
#[derive(Clone, Copy)]
pub(super) enum Shown {
    Nothing,
    Post(Id),
    /// A comment, on the post that comes first.
    Comment(Id, Id),
}

/// The same once it is known to be there and held.
struct Held {
    post: Option<Id>,
    /// The comment and its post.
    comment: Option<(Id, Id)>,
    /// Who wrote it, if that is for this server to tell.
    by: Option<Uuid>,
    /// Files of a comment from another server.
    files: Vec<File>,
}

/// People by account and name.
type People = Vec<(Uuid, String)>;

impl Doing<'_> {
    /// Done, in no log. The answer names their own, as it is.
    pub(super) async fn done(&mut self) -> Done {
        let mine = LogId::Account(self.who.account);
        let last = sqlx::query_scalar("select last from logs where id = $1").bind(mine.to_string()).fetch_one(self.write.db()).await?;
        Ok((mine, last))
    }

    /// Holds a post until this is done, and says where they stand in its Space. Always in this order: the Space's
    /// log, the post it reposts or whose comment it does (if `both`), the post, and last the feed clock.
    async fn post(&mut self, id: Id, both: bool) -> Result<Option<(There, Option<Here>)>> {
        type Before = (Option<Uuid>, Option<Uuid>);
        let before: Option<Before> = sqlx::query_as("select space, coalesce(original, of_post) from posts where id = $1").bind(id.0).fetch_optional(self.write.db()).await?;
        let Some((space, original)) = before else { return Ok(None) };
        let here = match space {
            // Whoever isn't in it stands nowhere.
            Some(space) => match self.enter(Id(space)).await {
                Ok((here, _)) => Some(here),
                Err(error) if error.0.code == Code::NotFound => None,
                Err(error) => return Err(error),
            },
            None => None,
        };
        if both && let Some(original) = original {
            sqlx::query("select from posts where id = $1 for update").bind(original).execute(self.write.db()).await?;
        }
        let there: Option<There> = sqlx::query_as("select account, audience, space, text, files, embeds, unembed, original, of_post, bare, title, thumbnail from posts where id = $1 for update").bind(id.0).fetch_optional(self.write.db()).await?;
        match there {
            // It went to other people in between.
            Some(there) if there.space != space => Err(Error::wait(100)),
            Some(there) => Ok(Some((there, here))),
            None => Ok(None),
        }
    }

    /// What is in a Space is answered and liked by its members only, whoever else can read it.
    fn members_only(there: &There, here: Option<&Here>) -> Result<()> {
        if there.space.is_some() && here.is_none() { Err(Code::Forbidden.into()) } else { Ok(()) }
    }

    /// One they can see. The others may as well not exist.
    async fn visible(&mut self, id: Id) -> Result<(There, Option<Here>)> {
        self.visible_with(id, false).await
    }

    /// The same, holding what it reposts too if `both`.
    async fn visible_with(&mut self, id: Id, both: bool) -> Result<(There, Option<Here>)> {
        let found = self.post(id, both).await?.ok_or(Code::NotFound)?;
        if sees(self.write.db(), self.who.account, id).await? { Ok(found) } else { Err(Code::NotFound.into()) }
    }

    pub(super) async fn gone(&mut self, id: Id) -> Result<bool> {
        Ok(sqlx::query_scalar("select exists (select from posts_gone where id = $1)").bind(id.0).fetch_one(self.write.db()).await?)
    }

    /// Pictures and videos for a post or a comment.
    async fn shows(&mut self, files: Vec<File>, here: Option<&Here>) -> Result<Vec<File>> {
        let most = self.app.settings.now().upload;
        self.shows_up_to(files, here, most).await
    }

    async fn shows_up_to(&mut self, files: Vec<File>, here: Option<&Here>, most: u64) -> Result<Vec<File>> {
        if files.len() > MAX_POST_FILES {
            return Err(Code::TooLarge.into());
        }
        if let Some(here) = here.filter(|_| !files.is_empty()) {
            here.need(Permission::MessageFiles, None)?;
        }
        let files = self.files_up_to(files, most).await?;
        if files.iter().any(|file| !matches!(file.shown_as(), Shows::Picture | Shows::Video)) { Err(Code::BadRequest.into()) } else { Ok(files) }
    }

    /// Whom a text on this post mentions: those it names who can see the post.
    async fn named(&mut self, post: Id, said: &str) -> Result<People> {
        let names: BTreeSet<String> = text::mentions(said, &[]).into_iter().filter_map(|mention| match mention {
            Mention::Name(name) => Some(self.app.stored_name(&name)),
            _ => None,
        }).take(MAX_PEOPLE).collect();
        if names.is_empty() {
            return Ok(Vec::new());
        }
        Ok(sqlx::query_as(concat!("select a.id, a.name from accounts a join posts p on p.id = $1 where a.name = any($2) and ", seen!("p", "a.id"), " order by a.name"))
            .bind(post.0).bind(names.into_iter().collect::<Vec<_>>()).fetch_all(self.write.db()).await?)
    }

    /// Who is in these pictures of something on this post: those who can see it and heed whoever says so, each once in
    /// a picture. Puts them on the files, and gives them by account.
    async fn in_pictures(&mut self, post: Id, files: &mut [File], said: Vec<Vec<Tagged>>) -> Result<Vec<Uuid>> {
        let names: BTreeSet<String> = said.iter().flatten().map(|one| self.app.stored_name(&one.name)).collect();
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let people: BTreeMap<String, Uuid> = sqlx::query_as::<_, (String, Uuid)>(concat!("select a.name, a.id from accounts a join posts p on p.id = $1 where a.name = any($2) and ", seen!("p", "a.id"), " and ", heeds!("a.id", "$3")))
            .bind(post.0).bind(names.into_iter().collect::<Vec<_>>()).bind(self.who.account.0).fetch_all(self.write.db()).await?.into_iter().collect();
        let mut all = BTreeSet::new();
        for (file, said) in files.iter_mut().zip(said).filter(|(file, _)| file.shown_as() == Shows::Picture) {
            for one in said {
                let name = self.app.stored_name(&one.name);
                let Some(account) = people.get(&name) else { continue };
                let name = self.app.full_name(&name);
                if !file.people.iter().any(|there| there.name == name) {
                    file.people.push(Tagged { name, x: one.x.min(TAG_SCALE), y: one.y.min(TAG_SCALE) });
                    all.insert(*account);
                }
            }
        }
        Ok(all.into_iter().collect())
    }

    /// The column of those a text mentions.
    fn mentioned(&self, people: &People) -> Option<Vec<u8>> {
        (!people.is_empty()).then(|| encode(&people.iter().map(|(_, name)| self.app.full_name(name)).collect::<Vec<_>>()))
    }

    /// Has the servers of these people tell them of something on a post of ours. Gives those who are of this server.
    async fn told_away(&mut self, what: Happened, to: Vec<Uuid>, post: Id, comment: Option<Id>, repost: Option<Id>) -> Result<Vec<Uuid>> {
        type Row = (Uuid, String, String);
        let away: Vec<Row> = sqlx::query_as(concat!(
            "select a.id, a.server, case when $3 is null and p.account <> a.id and p.warning <> '' then 'Content warning: ' || p.warning when $3 is null and p.account <> a.id and (p.nsfw or p.nsfw_forced) then 'Marked NSFW'
                else coalesce(nullif((select r.text from posts r where r.id = $4), ''), nullif((select c.text from comments c where c.id = $3), ''), nullif(p.text, ''), p.title, '') end
             from posts p join accounts a on a.id = any($2) where p.id = $1 and p.home is null and a.server is not null and ", seen!("p", "a.id")
        )).bind(post.0).bind(&to).bind(comment.map(|id| id.0)).bind(repost.map(|id| id.0)).fetch_all(self.write.db()).await?;
        let quote: bool = !away.is_empty() && sqlx::query_scalar("select exists (select from posts where id = $1 and not bare)").bind(repost.map(|id| id.0)).fetch_one(self.write.db()).await?;
        let (about, remark) = (repost.or(comment), repost.is_some() && comment.is_some());
        if let (false, Some(by)) = (away.is_empty(), crate::peers::person(self.app, self.write.db(), self.who.account).await?) {
            for (account, server, text) in away {
                // One from before there were threads says it in the nearest words it has.
                let what = if what == Happened::Thread && !self.app.peers.find(&server).is_some_and(|peer| peer.knows(THREAD)) { Happened::Reply } else { what };
                let told = Told::Happened { id: Id::new(), account: Id(account), what, by: by.clone(), at: self.write.at, post, about, quote, remark, text: crate::posts::preview_post(&text) };
                crate::peers::tell(self.app, self.write.db(), &server, &told).await?;
            }
        }
        Ok(sqlx::query_scalar("select id from accounts where id = any($1) and server is null").bind(&to).fetch_all(self.write.db()).await?)
    }

    /// Notes something for each of these people who can see it, and has them told.
    async fn happened(&mut self, what: Happened, to: &[Uuid], post: Id, comment: Option<Id>, repost: Option<Id>) -> Result<()> {
        let mut to: Vec<Uuid> = to.iter().copied().filter(|account| *account != self.who.account.0).collect();
        if !to.is_empty() && !self.app.peers.none() {
            to = self.told_away(what, to, post, comment, repost).await?;
        }
        if to.is_empty() {
            return Ok(());
        }
        let at = self.write.at;
        let made: Vec<(i64, Uuid)> = sqlx::query_as(concat!(
            "insert into activity (id, account, at, what, by, post, comment, repost, quote, remark)
             select gen_random_uuid(), v.id, $3, $4, $5, p.id, $6, r.id, coalesce(not r.bare, false), r.of_comment is not null from posts p cross join unnest($2::uuid[]) v(id) left join posts r on r.id = $7
             where p.id = $1 and ", heeds!("v.id", "$5"), " and ", seen!("p", "v.id"), " and (r.id is null or ", seen!("r", "v.id"), ")
                and not exists (select from post_mutes u where u.account = v.id and u.post = p.id) returning n, account"
        )).bind(post.0).bind(&to).bind(at).bind(what.name()).bind(self.who.account.0).bind(comment.map(|id| id.0)).bind(repost.map(|id| id.0)).fetch_all(self.write.db()).await?;
        self.write.jobs.extend(made.into_iter().map(|(n, account)| Job::Activity { account: Id(account), post: Some(post), n, what }));
        Ok(())
    }

    async fn show(&mut self, post: Id, comment: Option<Id>, files: &[File]) -> Result<()> {
        let hashes: Vec<&str> = files.iter().map(File::hash).collect();
        sqlx::query("insert into post_media (post, comment, hash, embed) select $1, $2, hash, false from unnest($3::text[]) hash").bind(post.0).bind(comment.map(|id| id.0)).bind(hashes).execute(self.write.db()).await?;
        Ok(())
    }

    /// A picture to show before a video plays.
    async fn thumbnail(&mut self, file: File) -> Result<File> {
        let file = self.files(vec![file]).await?.pop().ok_or(Code::BadRequest)?;
        if file.shown_as() == Shows::Picture { Ok(file) } else { Err(Code::BadRequest.into()) }
    }

    pub(super) async fn post_create(&mut self, id: Id, to: Audience, (said, mut files, cover): (String, Vec<File>, Cover), shown: Shown, video: Option<Box<Video>>) -> Done {
        if said.chars().count() > MAX_TEXT {
            return Err(Code::TooLarge.into());
        }
        let ((name, space), bare) = (columns(to)?, said.trim().is_empty() && files.is_empty());
        let repost = !matches!(shown, Shown::Nothing);
        if bare && !repost {
            return Err(Code::BadRequest.into());
        }
        // There is nothing to cover on a repost without a word.
        let warned = if bare { "" } else { warning(&cover.warning)? };
        let me = self.who.account.0;
        let here = match to {
            Audience::Space(space) => {
                let (here, _) = self.enter(space).await?;
                here.need(Permission::PostCreate, None)?;
                let title = video.as_ref().map_or("", |video| &video.title);
                self.allowed(&here, None, &[&said, title, warned]).await?;
                Some(here)
            }
            _ => None,
        };
        let there: Option<Uuid> = sqlx::query_scalar("select account from posts where id = $1").bind(id.0).fetch_optional(self.write.db()).await?;
        if let Some(by) = there {
            // The answer to the first one got lost.
            return if by == me { self.done().await } else { Err(Code::Conflict.into()) };
        }
        if self.gone(id).await? {
            return self.done().await;
        }
        let shown = match shown {
            Shown::Nothing => Held { post: None, comment: None, by: None, files: Vec::new() },
            Shown::Post(post) => {
                let (post, by) = self.original(post, to).await?;
                Held { post: Some(post), comment: None, by: Some(by), files: Vec::new() }
            }
            Shown::Comment(post, comment) => self.remark(post, comment, to).await?,
        };
        if bare {
            let again: bool = sqlx::query_scalar("select exists (select from posts where account = $1 and (original = $2 or of_comment = $3) and bare)").bind(me).bind(shown.post.map(|id| id.0)).bind(shown.comment.map(|(id, _)| id.0)).fetch_one(self.write.db()).await?;
            if again {
                return Err(Code::Conflict.into());
            }
        }
        let video = match video {
            Some(video) => {
                if repost || files.len() != 1 || video.duration == 0 || video.duration > MAX_DURATION {
                    return Err(Code::BadRequest.into());
                }
                let named = title(&video.title)?.to_owned();
                // So that two at once are counted one after the other.
                self.write.lock(LogId::Account(self.who.account)).await?;
                let count: i64 = sqlx::query_scalar("select count(*) from posts where account = $1 and title is not null").bind(me).fetch_one(self.write.db()).await?;
                if count >= i64::from(self.app.settings.now().videos_most) {
                    return Err(Code::TooLarge.into());
                }
                Some((named, video.duration as i32, self.thumbnail(video.thumbnail).await?))
            }
            None => None,
        };
        let most = if video.is_some() { self.app.settings.now().video } else { self.app.settings.now().upload };
        let tagged = tags(&mut files)?;
        let mut files = self.shows_up_to(files, here.as_ref(), most).await?;
        if video.is_some() && !files.iter().all(|file| matches!(file.kind.as_str(), "video/mp4" | "video/webm")) {
            return Err(Code::BadRequest.into());
        }
        let (at, kept) = (self.write.at, (!files.is_empty()).then(|| encode(&files)));
        let open = here.as_ref().is_some_and(|here| here.space.open);
        if let Some(original) = shown.post {
            sqlx::query("update posts set reposts = reposts + 1 where id = $1 and home is null").bind(original.0).execute(self.write.db()).await?;
        }
        // From here on nobody else can post, so nothing after this waits for anyone.
        let n: i64 = sqlx::query_scalar("update feed_clock set last = greatest(last + 1, $1) returning last").bind(at).fetch_one(self.write.db()).await?;
        let (heading, duration, thumbnail) = match &video {
            Some((heading, duration, thumbnail)) => (Some(heading), Some(*duration), Some(thumbnail)),
            None => (None, None, None),
        };
        let made = sqlx::query("insert into posts (id, account, n, at, audience, space, text, files, repost, original, bare, title, duration, thumbnail, nsfw, warning, open, of_comment, of_post) values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19) on conflict (id) do nothing")
            .bind(id.0).bind(me).bind(n).bind(at).bind(name).bind(space).bind(&said).bind(kept).bind(repost).bind(shown.post.map(|id| id.0)).bind(bare)
            .bind(heading).bind(duration).bind(thumbnail.map(encode)).bind(cover.nsfw || !warned.is_empty()).bind(warned).bind(open).bind(shown.comment.map(|(id, _)| id.0)).bind(shown.comment.map(|(_, post)| post.0)).execute(self.write.db()).await?;
        if made.rows_affected() == 0 {
            return Err(Code::Conflict.into());
        }
        self.show(id, None, &files).await?;
        if let Some(thumbnail) = thumbnail {
            self.show(id, None, std::slice::from_ref(thumbnail)).await?;
        }
        self.show(id, None, &shown.files).await?;
        let people = self.named(id, &said).await?;
        if let Some(mentions) = self.mentioned(&people) {
            sqlx::query("update posts set mentions = $2 where id = $1").bind(id.0).bind(mentions).execute(self.write.db()).await?;
        }
        let pictured = self.in_pictures(id, &mut files, tagged).await?;
        if !pictured.is_empty() {
            sqlx::query("update posts set files = $2 where id = $1").bind(id.0).bind(encode(&files)).execute(self.write.db()).await?;
        }
        let people: Vec<Uuid> = people.into_iter().map(|(account, _)| account).collect();
        self.happened(Happened::Mention, &people, id, None, None).await?;
        let only: Vec<Uuid> = pictured.into_iter().filter(|account| !people.contains(account)).collect();
        self.happened(Happened::Tagged, &only, id, None, None).await?;
        if let (Some(on), Some(by)) = (shown.post.or(shown.comment.map(|(_, post)| post)), shown.by)
            && !people.contains(&by) && !only.contains(&by)
        {
            self.happened(Happened::Repost, &[by], on, shown.comment.map(|(id, _)| id), Some(id)).await?;
        }
        if !embed::wanted(&said, &[]).is_empty() {
            *self.links = Some(embed::On::Post(id));
        }
        self.write.jobs.push(Job::Post(id));
        if let Some(space) = space {
            self.tell(Id(space), Change::SpacePosts { last: n }).await?;
        }
        self.done().await
    }

    /// The post that a repost of this one shows, held, and whose it is.
    async fn original(&mut self, id: Id, to: Audience) -> Result<(Id, Uuid)> {
        // A bare repost has nothing of its own to repost.
        let id: Option<Option<Uuid>> = sqlx::query_scalar("select case when bare then original else id end from posts where id = $1").bind(id.0).fetch_optional(self.write.db()).await?;
        let id = Id(id.flatten().ok_or(Code::NotFound)?);
        type Row = (Uuid, String, Option<Uuid>, bool);
        let row: Option<Row> = sqlx::query_as("select account, audience, space, open from posts where id = $1 for update").bind(id.0).fetch_optional(self.write.db()).await?;
        let (by, name, space, open) = row.ok_or(Code::NotFound)?;
        if !sees(self.write.db(), self.who.account, id).await? {
            return Err(Code::NotFound.into());
        }
        if to.may_repost_open(audience(&name, space), open) { Ok((id, by)) } else { Err(Code::Forbidden.into()) }
    }

    /// The comment that a new post shows, with the post it is on held. One of another server's was asked for just before.
    async fn remark(&mut self, post: Id, comment: Id, to: Audience) -> Result<Held> {
        type Row = (String, Option<Uuid>, bool);
        let there: Option<Row> = sqlx::query_as("select audience, space, open from posts where id = $1 and home is null for update").bind(post.0).fetch_optional(self.write.db()).await?;
        if let Some((name, space, open)) = there {
            let by: Option<Uuid> = sqlx::query_scalar("select account from comments where id = $1 and post = $2").bind(comment.0).bind(post.0).fetch_optional(self.write.db()).await?;
            let by = by.ok_or(Code::NotFound)?;
            if !sees(self.write.db(), self.who.account, post).await? {
                return Err(Code::NotFound.into());
            }
            return if to.may_repost_open(audience(&name, space), open) { Ok(Held { post: None, comment: Some((comment, post)), by: Some(by), files: Vec::new() }) } else { Err(Code::Forbidden.into()) };
        }
        let shown = crate::posts::remarks(self.app, self.write.db(), Some(self.who.account), &[comment.0]).await?.remove(&comment.0).filter(|shown| shown.post == post).ok_or(Code::NotFound)?;
        // Held, so that it isn't let go of meanwhile.
        sqlx::query("select from comments_away where comment = $1 for share").bind(comment.0).execute(self.write.db()).await?;
        if to.may_repost_open(shown.audience, shown.open) { Ok(Held { post: None, comment: Some((comment, post)), by: None, files: shown.comment.files }) } else { Err(Code::Forbidden.into()) }
    }

    pub(super) async fn post_edit(&mut self, id: Id, said: String, video: Option<Box<VideoChange>>) -> Done {
        if said.chars().count() > MAX_TEXT {
            return Err(Code::TooLarge.into());
        }
        // An edit writes the row more than once (so does taking an embed away), and the second time the database holds the post it reposts, so that
        // is taken first, in the order everyone takes the two.
        let (there, here) = self.visible_with(id, true).await?;
        if there.account != self.who.account.0 {
            return Err(Code::Forbidden.into());
        }
        Self::members_only(&there, here.as_ref())?;
        if there.bare || (there.files.is_none() && said.trim().is_empty()) {
            return Err(Code::BadRequest.into());
        }
        let VideoChange { title: named, thumbnail } = video.map(|video| *video).unwrap_or_default();
        if there.title.is_none() && (named.is_some() || thumbnail.is_some()) {
            return Err(Code::BadRequest.into());
        }
        let named = named.as_deref().map(title).transpose()?.map(str::to_owned).filter(|named| Some(named) != there.title.as_ref());
        let old: Option<File> = there.thumbnail.and_then(|bytes| decode(&bytes).ok());
        let thumbnail = thumbnail.filter(|new| old.as_ref().is_none_or(|old| old.media != new.media));
        if there.text == said && named.is_none() && thumbnail.is_none() {
            return self.done().await;
        }
        if let Some(here) = &here {
            here.need(Permission::PostCreate, None)?;
            self.allowed(here, None, &[&said, named.as_deref().unwrap_or("")]).await?;
        }
        if let Some(thumbnail) = thumbnail {
            if let Some(here) = &here {
                here.need(Permission::MessageFiles, None)?;
            }
            let thumbnail = self.thumbnail(thumbnail).await?;
            sqlx::query("update posts set thumbnail = $2, edited = true where id = $1").bind(id.0).bind(encode(&thumbnail)).execute(self.write.db()).await?;
            if let Some(old) = old {
                let hash = old.hash().to_owned();
                sqlx::query("delete from post_media where post = $1 and comment is null and not embed and hash = $2").bind(id.0).bind(&hash).execute(self.write.db()).await?;
                self.free(vec![hash], there.account).await?;
            }
            self.show(id, None, std::slice::from_ref(&thumbnail)).await?;
        }
        if let Some(named) = named {
            sqlx::query("update posts set title = $2, edited = true where id = $1").bind(id.0).bind(named).execute(self.write.db()).await?;
        }
        if there.text == said {
            return self.done().await;
        }
        let wanted = embed::wanted(&said, &there.unembed);
        // Embeds of links that are still there stay until they are read again.
        let mut embeds: Vec<Embed> = list(there.embeds);
        embeds.retain(|embed| wanted.contains(&embed.url));
        self.freed.extend(embed::set_post(self.write, id, &embeds).await?);
        // As with messages, an edit changes who is mentioned and tells nobody.
        let people = self.named(id, &said).await?;
        let mentions = self.mentioned(&people);
        sqlx::query("update posts set text = $2, edited = true, mentions = $3 where id = $1").bind(id.0).bind(&said).bind(mentions).execute(self.write.db()).await?;
        if !wanted.is_empty() {
            *self.links = Some(embed::On::Post(id));
        }
        self.done().await
    }

    pub(super) async fn post_audience(&mut self, id: Id, new: Audience) -> Done {
        let (name, space) = columns(new)?;
        // Two Spaces are always held in the same order.
        let old: Option<Option<Uuid>> = sqlx::query_scalar("select space from posts where id = $1").bind(id.0).fetch_optional(self.write.db()).await?;
        let spaces: BTreeSet<Uuid> = old.flatten().into_iter().chain(space).collect();
        for space in spaces {
            self.write.lock(LogId::Space(Id(space))).await?;
        }
        let (there, _) = self.visible(id).await?;
        if there.account != self.who.account.0 {
            return Err(Code::Forbidden.into());
        }
        let now = audience(&there.audience, there.space);
        if new == now {
            return self.done().await;
        }
        let mut open = false;
        if let Some(space) = space {
            let (here, _) = self.enter(Id(space)).await?;
            open = here.space.open;
            here.need(Permission::PostCreate, None)?;
            if there.files.is_some() {
                here.need(Permission::MessageFiles, None)?;
            }
            self.allowed(&here, None, &[&there.text, there.title.as_deref().unwrap_or("")]).await?;
        }
        if !now.may_become(new) {
            let others: bool = sqlx::query_scalar("select exists (select from comments where post = $1 and account <> $2)").bind(id.0).bind(there.account).fetch_one(self.write.db()).await?;
            if others {
                return Err(Code::Forbidden.into());
            }
        }
        if let Some(original) = there.original.filter(|_| new != Audience::OnlyMe) {
            let (name, space, open): (String, Option<Uuid>, bool) = sqlx::query_as("select audience, space, open from posts where id = $1").bind(original).fetch_one(self.write.db()).await?;
            if !new.may_repost_open(audience(&name, space), open) {
                return Err(Code::Forbidden.into());
            }
        }
        let of_comment: Option<Uuid> = if there.of_post.is_some() && new != Audience::OnlyMe { sqlx::query_scalar("select of_comment from posts where id = $1").bind(id.0).fetch_one(self.write.db()).await? } else { None };
        if let Some(comment) = of_comment {
            let shown = crate::posts::remarks(self.app, self.write.db(), Some(self.who.account), &[comment]).await?.remove(&comment);
            if shown.is_some_and(|shown| !new.may_repost_open(shown.audience, shown.open)) {
                return Err(Code::Forbidden.into());
            }
        }
        sqlx::query("update posts set audience = $2, space = $3, open = $4 where id = $1").bind(id.0).bind(name).bind(space).bind(open).execute(self.write.db()).await?;
        // Whoever it was new for may not see it any more. Nobody hears of it twice.
        self.write.jobs.push(Job::PostGone(id));
        self.done().await
    }

    /// Whether they may delete what someone else wrote on a post, and notes it where such things are noted.
    async fn moderate(&mut self, post: Id, there: &There, here: Option<&Here>, action: &str, by: Uuid) -> Result<()> {
        if !sees(self.write.db(), self.who.account, post).await? {
            return Err(Code::NotFound.into());
        }
        let about = self.app.who_is(self.write.db(), Id(by)).await?;
        if let Some(here) = here {
            here.need(Permission::MessageDelete, None)?;
            self.note(here.space.id, action, &about, "").await?;
        } else if self.who.admin && there.space.is_none() {
            sqlx::query("insert into server_audit (by, action, about) values ($1, $2, $3)").bind(self.who.account.0).bind(action).bind(by).execute(self.write.db()).await?;
        } else {
            return Err(Code::Forbidden.into());
        }
        Ok(())
    }

    /// Lets go of files that something deleted showed, and of its writer's upload of them.
    pub(super) async fn free(&mut self, files: Vec<String>, writer: Uuid) -> Result<()> {
        sqlx::query("delete from uploads where hash = any($1) and account = $2").bind(&files).bind(writer).execute(self.write.db()).await?;
        self.freed.extend(files);
        Ok(())
    }

    pub(super) async fn post_delete(&mut self, id: Id) -> Done {
        // Gone already, or nothing they may know of.
        let Some((there, here)) = self.post(id, true).await? else { return self.done().await };
        if there.account != self.who.account.0 {
            match self.moderate(id, &there, here.as_ref(), "post.delete", there.account).await {
                Err(error) if error.0.code == Code::NotFound => return self.done().await,
                done => done?,
            }
        }
        if let Some(original) = there.original {
            sqlx::query("update posts set reposts = reposts - 1 where id = $1 and home is null").bind(original).execute(self.write.db()).await?;
        }
        let files: Vec<String> = sqlx::query_scalar("select hash from post_media where post = $1").bind(id.0).fetch_all(self.write.db()).await?;
        // A bare repost of nothing is nothing.
        let mut all: Vec<Uuid> = sqlx::query_scalar("select id from posts where (original = $1 or of_post = $1) and bare").bind(id.0).fetch_all(self.write.db()).await?;
        all.push(id.0);
        sqlx::query("insert into posts_gone (id) select unnest($1::uuid[]) on conflict do nothing").bind(&all).execute(self.write.db()).await?;
        sqlx::query("delete from posts where id = any($1)").bind(&all).execute(self.write.db()).await?;
        self.free(files, there.account).await?;
        self.write.jobs.extend(all.into_iter().map(|id| Job::PostGone(Id(id))));
        self.done().await
    }

    /// Whether they look after this post: in a Space who may delete others' messages, elsewhere an admin.
    fn moderates(&self, there: &There, here: Option<&Here>) -> bool {
        here.map_or(there.space.is_none() && self.who.admin, |here| here.can(Permission::MessageDelete, None))
    }

    pub(super) async fn post_nsfw(&mut self, id: Id, nsfw: bool) -> Done {
        let (there, here) = self.visible(id).await?;
        let (author, moderator, away): (bool, bool, bool) = sqlx::query_as("select nsfw, nsfw_forced, home is not null from posts where id = $1").bind(id.0).fetch_one(self.write.db()).await?;
        let mine = there.account == self.who.account.0;
        // The author's word and a moderator's are kept apart. Only a moderator takes back a moderator's.
        if mine && !nsfw && moderator && !self.moderates(&there, here.as_ref()) {
            return Err(Code::Forbidden.into());
        }
        let was = Nsfw { author, moderator };
        let mut new = was.after(nsfw, mine);
        // What another server says of its post isn't changed here.
        new.author |= author && away;
        if new != was || !(mine || self.moderates(&there, here.as_ref())) {
            if !mine {
                self.moderate(id, &there, here.as_ref(), if nsfw { "post.nsfw" } else { "post.nsfw_off" }, there.account).await?;
            }
            sqlx::query("update posts set nsfw = $2, nsfw_forced = $3, warning = case when $2 then warning else '' end where id = $1").bind(id.0).bind(new.author).bind(new.moderator).execute(self.write.db()).await?;
        }
        self.done().await
    }

    /// What the author warns of, which marks it too.
    pub(super) async fn post_warning(&mut self, id: Id, said: &str) -> Done {
        let (there, here) = self.visible(id).await?;
        if there.account != self.who.account.0 {
            return Err(Code::Forbidden.into());
        }
        if there.bare {
            return Err(Code::BadRequest.into());
        }
        let said = warning(said)?;
        if let Some(here) = &here {
            here.need(Permission::PostCreate, None)?;
            self.allowed(here, None, &[said]).await?;
        }
        sqlx::query("update posts set warning = $2, nsfw = nsfw or $2 <> '' where id = $1 and warning <> $2").bind(id.0).bind(said).execute(self.write.db()).await?;
        self.done().await
    }

    /// As of a post. The post's author counts as a moderator of what is under it, as in deleting it.
    pub(super) async fn comment_nsfw(&mut self, post: Id, id: Id, nsfw: bool) -> Done {
        let (there, here) = self.visible(post).await?;
        let row: Option<(Uuid, bool, bool)> = sqlx::query_as("select account, nsfw, nsfw_forced from comments where id = $1 and post = $2").bind(id.0).bind(post.0).fetch_optional(self.write.db()).await?;
        let (by, author, moderator) = row.ok_or(Code::NotFound)?;
        let (mine, own) = (by == self.who.account.0, there.account == self.who.account.0);
        if mine && !nsfw && moderator && !own && !self.moderates(&there, here.as_ref()) {
            return Err(Code::Forbidden.into());
        }
        let was = Nsfw { author, moderator };
        let new = was.after(nsfw, mine);
        if new != was || !(mine || own || self.moderates(&there, here.as_ref())) {
            if !mine && !own {
                self.moderate(post, &there, here.as_ref(), if nsfw { "comment.nsfw" } else { "comment.nsfw_off" }, by).await?;
            }
            sqlx::query("update comments set nsfw = $2, nsfw_forced = $3 where id = $1").bind(id.0).bind(new.author).bind(new.moderator).execute(self.write.db()).await?;
        }
        self.done().await
    }

    /// Takes someone else's post out of everyone's sight but its author's and the moderators', or puts it back.
    pub(super) async fn post_hide(&mut self, id: Id, hidden: bool) -> Done {
        let (there, here) = self.visible(id).await?;
        if there.account == self.who.account.0 {
            return Err(Code::Forbidden.into());
        }
        let already: bool = sqlx::query_scalar("select hidden from posts where id = $1").bind(id.0).fetch_one(self.write.db()).await?;
        if already == hidden && self.moderates(&there, here.as_ref()) {
            return self.done().await;
        }
        self.moderate(id, &there, here.as_ref(), if hidden { "post.hide" } else { "post.show" }, there.account).await?;
        sqlx::query("update posts set hidden = $2 where id = $1").bind(id.0).bind(hidden).execute(self.write.db()).await?;
        if hidden {
            // Whoever it was new for doesn't see it any more.
            self.write.jobs.push(Job::PostGone(id));
        }
        self.done().await
    }

    pub(super) async fn post_unembed(&mut self, id: Id, url: String) -> Done {
        let (there, _) = self.visible_with(id, true).await?;
        if there.account != self.who.account.0 {
            return Err(Code::Forbidden.into());
        }
        if !text::links(&there.text).contains(&url) {
            return Err(Code::BadRequest.into());
        }
        sqlx::query("update posts set unembed = unembed || $2 where id = $1 and not $2 = any(unembed) and cardinality(unembed) < 100").bind(id.0).bind(&url).execute(self.write.db()).await?;
        let mut embeds: Vec<Embed> = list(there.embeds);
        embeds.retain(|embed| embed.url != url);
        self.freed.extend(embed::set_post(self.write, id, &embeds).await?);
        self.done().await
    }

    pub(super) async fn post_like(&mut self, id: Id, liked: bool) -> Done {
        let (there, here) = self.visible(id).await?;
        let me = self.who.account.0;
        if !liked {
            let gone = sqlx::query("delete from post_likes where post = $1 and account = $2").bind(id.0).bind(me).execute(self.write.db()).await?;
            if gone.rows_affected() > 0 {
                sqlx::query("update posts set likes = likes - 1 where id = $1").bind(id.0).execute(self.write.db()).await?;
                sqlx::query("delete from activity where post = $1 and by = $2 and what = 'like' and comment is null").bind(id.0).bind(me).execute(self.write.db()).await?;
                self.write.jobs.push(Job::Unseen(Id(there.account)));
            }
            return self.done().await;
        }
        Self::members_only(&there, here.as_ref())?;
        if let Some(here) = &here {
            here.need(Permission::MessageReact, None)?;
        }
        self.not_blocked(there.account).await?;
        let new = sqlx::query("insert into post_likes (post, account) values ($1, $2) on conflict do nothing").bind(id.0).bind(me).execute(self.write.db()).await?;
        if new.rows_affected() > 0 {
            sqlx::query("update posts set likes = likes + 1 where id = $1").bind(id.0).execute(self.write.db()).await?;
            self.happened(Happened::Like, &[there.account], id, None, None).await?;
        }
        self.done().await
    }

    pub(super) async fn comment_like(&mut self, post: Id, id: Id, liked: bool) -> Done {
        let (there, here) = self.visible(post).await?;
        let me = self.who.account.0;
        let by: Option<Uuid> = sqlx::query_scalar("select account from comments where id = $1 and post = $2").bind(id.0).bind(post.0).fetch_optional(self.write.db()).await?;
        let by = by.ok_or(Code::NotFound)?;
        if !liked {
            let gone = sqlx::query("delete from comment_likes where comment = $1 and account = $2").bind(id.0).bind(me).execute(self.write.db()).await?;
            if gone.rows_affected() > 0 {
                sqlx::query("update comments set likes = likes - 1 where id = $1").bind(id.0).execute(self.write.db()).await?;
                sqlx::query("delete from activity where comment = $1 and by = $2 and what = 'like'").bind(id.0).bind(me).execute(self.write.db()).await?;
                self.write.jobs.push(Job::Unseen(Id(by)));
            }
            return self.done().await;
        }
        Self::members_only(&there, here.as_ref())?;
        if let Some(here) = &here {
            here.need(Permission::MessageReact, None)?;
        }
        self.not_blocked(by).await?;
        let at = self.write.at;
        let new = sqlx::query("insert into comment_likes (comment, account, at) values ($1, $2, $3) on conflict do nothing").bind(id.0).bind(me).bind(at).execute(self.write.db()).await?;
        if new.rows_affected() > 0 {
            sqlx::query("update comments set likes = likes + 1 where id = $1").bind(id.0).execute(self.write.db()).await?;
            self.happened(Happened::Like, &[by], post, Some(id), None).await?;
        }
        self.done().await
    }

    pub(super) async fn comment_create(&mut self, post: Id, id: Id, said: String, reply: Option<Id>, mut files: Vec<File>) -> Done {
        if said.chars().count() > MAX_COMMENT {
            return Err(Code::TooLarge.into());
        }
        if said.trim().is_empty() && files.is_empty() {
            return Err(Code::BadRequest.into());
        }
        let (there, here) = self.visible(post).await?;
        let me = self.who.account.0;
        let before: Option<(Uuid, Uuid)> = sqlx::query_as("select post, account from comments where id = $1").bind(id.0).fetch_optional(self.write.db()).await?;
        if let Some(before) = before {
            return if before == (post.0, me) { self.done().await } else { Err(Code::Conflict.into()) };
        }
        if self.gone(id).await? {
            return self.done().await;
        }
        Self::members_only(&there, here.as_ref())?;
        if let Some(here) = &here {
            here.need(Permission::MessageSend, None)?;
            self.allowed(here, None, &[&said]).await?;
        }
        self.not_blocked(there.account).await?;
        let mut answered = None;
        if let Some(reply) = reply {
            answered = sqlx::query_scalar::<_, Uuid>("select account from comments where id = $1 and post = $2").bind(reply.0).bind(post.0).fetch_optional(self.write.db()).await?;
            // One deleted while this was written: what it says still counts.
            if answered.is_none() && !self.gone(reply).await? {
                return Err(Code::BadRequest.into());
            }
        }
        let tagged = tags(&mut files)?;
        let mut files = self.shows(files, here.as_ref()).await?;
        let people = self.named(post, &said).await?;
        let pictured = self.in_pictures(post, &mut files, tagged).await?;
        let (at, kept, mentions) = (self.write.at, (!files.is_empty()).then(|| encode(&files)), self.mentioned(&people));
        let made = sqlx::query(
            "insert into comments (id, post, n, account, at, text, reply, files, mentions)
             values ($1, $2, greatest($4, 1 + coalesce((select max(n) from comments where post = $2), 0)), $3, $4, $5, $6, $7, $8) on conflict (id) do nothing",
        ).bind(id.0).bind(post.0).bind(me).bind(at).bind(&said).bind(reply.filter(|_| answered.is_some()).map(|id| id.0)).bind(kept).bind(mentions).execute(self.write.db()).await?;
        if made.rows_affected() == 0 {
            return Err(Code::Conflict.into());
        }
        sqlx::query("update posts set comments = comments + 1 where id = $1").bind(post.0).execute(self.write.db()).await?;
        self.show(post, Some(id), &files).await?;
        // Each is told once, of what concerns them most.
        let mut to = BTreeMap::from([(there.account, Happened::Comment)]);
        to.extend(pictured.into_iter().map(|account| (account, Happened::Tagged)));
        let thread = match reply.filter(|_| answered.is_some()) {
            Some(reply) => self.wrote_there(reply).await?,
            None => Vec::new(),
        };
        to.extend(thread.into_iter().map(|account| (account, Happened::Thread)));
        to.extend(people.into_iter().map(|(account, _)| (account, Happened::Mention)));
        to.extend(answered.map(|account| (account, Happened::Reply)));
        for what in [Happened::Comment, Happened::Tagged, Happened::Thread, Happened::Mention, Happened::Reply] {
            let to: Vec<Uuid> = to.iter().filter(|(_, theirs)| **theirs == what).map(|(account, _)| *account).collect();
            self.happened(what, &to, post, Some(id), None).await?;
        }
        self.done().await
    }

    /// Who wrote in the thread a comment is of: what one comment on the post was answered with, and what those answers
    /// were. Those who wrote last, if they are many.
    async fn wrote_there(&mut self, comment: Id) -> Result<Vec<Uuid>> {
        Ok(sqlx::query_scalar(
            "with recursive up as (
                select id, reply from comments where id = $1
                union select c.id, c.reply from comments c join up on c.id = up.reply
             ), thread as (
                select c.id, c.account, c.n from comments c join up on up.id = c.id where up.reply is null
                union select c.id, c.account, c.n from comments c join thread t on c.reply = t.id
             ) select account from thread where account <> $2 and not exists (select from blocks b where b.account = $2 and b.blocked = thread.account) group by account order by max(n) desc limit $3",
        ).bind(comment.0).bind(self.who.account.0).bind(MAX_THREAD).fetch_all(self.write.db()).await?)
    }

    pub(super) async fn comment_edit(&mut self, post: Id, id: Id, said: String) -> Done {
        if said.chars().count() > MAX_COMMENT {
            return Err(Code::TooLarge.into());
        }
        let (there, here) = self.visible(post).await?;
        let row: Option<(Uuid, String, bool)> = sqlx::query_as("select account, text, files is not null from comments where id = $1 and post = $2").bind(id.0).bind(post.0).fetch_optional(self.write.db()).await?;
        let (by, was, files) = row.ok_or(Code::NotFound)?;
        if by != self.who.account.0 {
            return Err(Code::Forbidden.into());
        }
        if said.trim().is_empty() && !files {
            return Err(Code::BadRequest.into());
        }
        if was == said {
            return self.done().await;
        }
        Self::members_only(&there, here.as_ref())?;
        if let Some(here) = &here {
            here.need(Permission::MessageSend, None)?;
            self.allowed(here, None, &[&said]).await?;
        }
        let people = self.named(post, &said).await?;
        let mentions = self.mentioned(&people);
        sqlx::query("update comments set text = $2, edited = true, mentions = $3 where id = $1").bind(id.0).bind(&said).bind(mentions).execute(self.write.db()).await?;
        self.done().await
    }

    /// One's own, any on one's own post, or any if one may delete others' messages there.
    pub(super) async fn comment_delete(&mut self, post: Id, id: Id) -> Done {
        let Some((there, here)) = self.post(post, false).await? else { return self.done().await };
        let by: Option<Uuid> = sqlx::query_scalar("select account from comments where id = $1 and post = $2").bind(id.0).bind(post.0).fetch_optional(self.write.db()).await?;
        let Some(by) = by else { return self.done().await };
        let (me, own) = (self.who.account, there.account == self.who.account.0);
        if by != me.0 && !(own && sees(self.write.db(), me, post).await?) {
            match self.moderate(post, &there, here.as_ref(), "comment.delete", by).await {
                Err(error) if error.0.code == Code::NotFound => return self.done().await,
                done => done?,
            }
        }
        let files: Vec<String> = sqlx::query_scalar("select hash from post_media where comment = $1").bind(id.0).fetch_all(self.write.db()).await?;
        let told: Vec<Uuid> = sqlx::query_scalar("select account from activity where comment = $1 and not seen").bind(id.0).fetch_all(self.write.db()).await?;
        let bare: Vec<Uuid> = sqlx::query_scalar("select id from posts where of_comment = $1 and bare").bind(id.0).fetch_all(self.write.db()).await?;
        sqlx::query("insert into posts_gone (id) values ($1) on conflict do nothing").bind(id.0).execute(self.write.db()).await?;
        sqlx::query("delete from comments where id = $1").bind(id.0).execute(self.write.db()).await?;
        sqlx::query("update posts set comments = comments - 1 where id = $1").bind(post.0).execute(self.write.db()).await?;
        self.free(files, by).await?;
        self.write.jobs.extend(told.into_iter().map(|account| Job::Unseen(Id(account))));
        self.write.jobs.extend(bare.into_iter().map(|id| Job::PostGone(Id(id))));
        self.done().await
    }

    pub(super) async fn follow_person(&mut self, person: Id, following: bool) -> Done {
        let me = self.who.account;
        self.write.lock(LogId::Account(me)).await?;
        if !following {
            sqlx::query("delete from follows where account = $1 and person = $2").bind(me.0).bind(person.0).execute(self.write.db()).await?;
            if sqlx::query("delete from activity where account = $2 and by = $1 and what = 'follow'").bind(me.0).bind(person.0).execute(self.write.db()).await?.rows_affected() > 0 {
                self.write.jobs.push(Job::Unseen(person));
            }
            return self.done().await;
        }
        if person == me {
            return Err(Code::BadRequest.into());
        }
        self.app.who_is(self.write.db(), person).await?;
        self.not_blocked(person.0).await?;
        let count: i64 = sqlx::query_scalar("select count(*) from follows where account = $1 and person <> $2").bind(me.0).bind(person.0).fetch_one(self.write.db()).await?;
        if count >= MAX_FOLLOWS {
            return Err(Code::TooLarge.into());
        }
        let new = sqlx::query("insert into follows (account, person) values ($1, $2) on conflict do nothing").bind(me.0).bind(person.0).execute(self.write.db()).await?;
        if new.rows_affected() > 0 {
            // Someone of another server is told by that one.
            let n: Option<i64> = sqlx::query_scalar("insert into activity (id, account, at, what, by) select gen_random_uuid(), id, $3, 'follow', $1 from accounts where id = $2 and server is null on conflict do nothing returning n")
                .bind(me.0).bind(person.0).bind(self.write.at).fetch_optional(self.write.db()).await?;
            self.write.jobs.extend(n.map(|n| Job::Activity { account: person, post: None, n, what: Happened::Follow }));
        }
        self.done().await
    }

    /// Nothing more of what happens on a post, here or elsewhere. What they haven't seen of it counts as seen.
    pub(super) async fn post_mute(&mut self, post: Id, muted: bool) -> Done {
        let me = self.who.account;
        self.write.lock(LogId::Account(me)).await?;
        if !muted {
            sqlx::query("delete from post_mutes where account = $1 and post = $2").bind(me.0).bind(post.0).execute(self.write.db()).await?;
            return self.done().await;
        }
        let there: bool = sqlx::query_scalar(concat!("select exists (select from posts p where p.id = $2 and ", seen!("p", "$1"), ") and (select count(*) from post_mutes where account = $1) < 5000")).bind(me.0).bind(post.0).fetch_one(self.write.db()).await?;
        if !there {
            return Err(Code::NotFound.into());
        }
        sqlx::query("insert into post_mutes (account, post) values ($1, $2) on conflict do nothing").bind(me.0).bind(post.0).execute(self.write.db()).await?;
        sqlx::query("update activity set seen = true where account = $1 and post = $2 and not seen").bind(me.0).bind(post.0).execute(self.write.db()).await?;
        self.write.jobs.push(Job::Unseen(me));
        self.done().await
    }

    pub(super) async fn follow_space(&mut self, space: Id, following: bool) -> Done {
        let me = self.who.account;
        if !following {
            sqlx::query("delete from space_follows where space = $1 and account = $2").bind(space.0).bind(me.0).execute(self.write.db()).await?;
            return self.done().await;
        }
        match self.enter(space).await {
            Ok((here, _)) if here.space.dm.is_some() => return Err(Code::BadRequest.into()),
            Ok(_) => {}
            // One whose posts they can read is followed from outside.
            Err(error) if error.0.code == Code::NotFound && read::space(self.app, self.write.db(), space).await?.is_some_and(|space| space.open) => self.write.lock(LogId::Account(me)).await.map(drop)?,
            Err(error) => return Err(error),
        }
        let count: i64 = sqlx::query_scalar("select count(*) from space_follows where account = $1 and space <> $2").bind(me.0).bind(space.0).fetch_one(self.write.db()).await?;
        if count >= MAX_FOLLOWS {
            return Err(Code::TooLarge.into());
        }
        sqlx::query("insert into space_follows (space, account) values ($1, $2) on conflict do nothing").bind(space.0).bind(me.0).execute(self.write.db()).await?;
        self.done().await
    }

    /// A picture for a profile, as the server knows it, or none for an empty name.
    pub(super) async fn picture(&mut self, media: String) -> Result<Option<File>> {
        if media.is_empty() {
            return Ok(None);
        }
        let file = self.files(vec![File { media, ..Default::default() }]).await?.pop();
        file.filter(|file| file.shown_as() == Shows::Picture).map(Some).ok_or_else(|| Code::BadRequest.into())
    }

    pub(super) async fn post_pin(&mut self, post: Id, pinned: bool) -> Done {
        let me = self.who.account;
        self.write.lock(LogId::Account(me)).await?;
        if !pinned {
            sqlx::query("update profiles set pinned = null where account = $1 and pinned = $2").bind(me.0).bind(post.0).execute(self.write.db()).await?;
            return self.done().await;
        }
        let there: Option<(Uuid, bool)> = sqlx::query_as("select account, bare from posts where id = $1").bind(post.0).fetch_optional(self.write.db()).await?;
        match there {
            Some((account, false)) if account == me.0 => {}
            _ => return Err(Code::NotFound.into()),
        }
        sqlx::query("insert into profiles (account, pinned) values ($1, $2) on conflict (account) do update set pinned = $2").bind(me.0).bind(post.0).execute(self.write.db()).await?;
        self.done().await
    }

    pub(super) async fn profile_change(&mut self, change: Action) -> Done {
        let Action::ProfileChange { display, bio, color, avatar, banner, page, style, plain } = change else { return Err(Code::BadRequest.into()) };
        let me = self.who.account;
        self.write.lock(LogId::Account(me)).await?;
        sqlx::query("insert into profiles (account) values ($1) on conflict do nothing").bind(me.0).execute(self.write.db()).await?;
        if let Some(display) = display {
            if display.chars().count() > MAX_DISPLAY {
                return Err(Code::TooLarge.into());
            }
            sqlx::query("update profiles set display = $2 where account = $1").bind(me.0).bind(embed::html::line(&display, MAX_DISPLAY)).execute(self.write.db()).await?;
        }
        if let Some(bio) = bio {
            sqlx::query("update profiles set bio = $2 where account = $1").bind(me.0).bind(note(&bio, MAX_BIO)?).execute(self.write.db()).await?;
        }
        if let Some(color) = color {
            roles::color(&color)?;
            sqlx::query("update profiles set color = $2 where account = $1").bind(me.0).bind(color).execute(self.write.db()).await?;
        }
        if let Some(avatar) = avatar {
            let hash = self.picture(avatar).await?.map(|file| file.hash().to_owned());
            sqlx::query("update profiles set avatar = $2 where account = $1").bind(me.0).bind(hash).execute(self.write.db()).await?;
        }
        if let Some(banner) = banner {
            let file = self.picture(banner).await?.map(|file| encode(&file));
            sqlx::query("update profiles set banner = $2 where account = $1").bind(me.0).bind(file).execute(self.write.db()).await?;
        }
        if page.is_some() || style.is_some() || plain {
            sqlx::query("update profiles set brought = false where account = $1").bind(me.0).execute(self.write.db()).await?;
        }
        let mut opens = false;
        if let Some(page) = page {
            let page = self.page(page).await?;
            let was: Option<Vec<u8>> = sqlx::query_scalar("select page from profiles where account = $1").bind(me.0).fetch_one(self.write.db()).await?;
            let before = pages::taking(&pages::read(was, None).0);
            opens = pages::taking(&page) == Some(Taking::Open) && before != Some(Taking::Open);
            sqlx::query("update profiles set page = $2 where account = $1").bind(me.0).bind((!page.0.is_empty()).then(|| encode(&page))).execute(self.write.db()).await?;
        }
        if style.is_some() || plain {
            let style = match style {
                Some(style) => Some(self.style(style).await?),
                None => None,
            };
            sqlx::query("update profiles set style = $2 where account = $1").bind(me.0).bind(style.map(|style| encode(&style))).execute(self.write.db()).await?;
        }
        // What it shows now, in place of what it did.
        type Row = (Option<String>, Option<Vec<u8>>, Option<Vec<u8>>, Option<Vec<u8>>);
        let (avatar, banner, page, style): Row = sqlx::query_as("select avatar, banner, page, style from profiles where account = $1").bind(me.0).fetch_one(self.write.db()).await?;
        let banner: Option<File> = banner.and_then(|bytes| decode(&bytes).ok());
        let (page, style) = pages::read(page, style);
        let mut shown = pages::files_of(avatar.as_deref(), banner.as_ref(), &page, style.as_deref());
        pages::with_emotes(self.write.db(), me.0, &page, &mut shown).await?;
        let gone = pages::keep_files(self.write.db(), me.0, &shown).await?;
        self.freed.extend(gone);
        if opens {
            self.opened().await?;
        }
        self.done().await
    }

    /// Tells those who wait for it that this artist takes commissions again.
    async fn opened(&mut self) -> Result<()> {
        let (me, at) = (self.who.account, self.write.at);
        let waiting: Vec<(Uuid, Option<String>)> = sqlx::query_as("select a.id, a.server from commission_waits w join accounts a on a.id = w.account where w.artist = $1 and a.gone is null").bind(me.0).fetch_all(self.write.db()).await?;
        let (here, away): (Vec<_>, Vec<_>) = waiting.into_iter().partition(|(_, server)| server.is_none());
        let here: Vec<Uuid> = here.into_iter().map(|(account, _)| account).collect();
        let made = crate::posts::opened(self.write.db(), me, &here, at).await?;
        self.write.jobs.extend(made.into_iter().map(|(n, account)| Job::Activity { account: Id(account), post: None, n, what: Happened::Open }));
        if let (false, Some(by)) = (away.is_empty(), crate::peers::person(self.app, self.write.db(), me).await?) {
            for (account, server) in away.into_iter().filter_map(|(account, server)| Some((account, server?))) {
                crate::peers::tell(self.app, self.write.db(), &server, &Told::Open { account: Id(account), by: by.clone(), at }).await?;
            }
        }
        Ok(())
    }

    /// To be told when an artist takes commissions again, or no longer.
    pub(super) async fn commission_wait(&mut self, artist: Id, on: bool) -> Done {
        let me = self.who.account;
        self.write.lock(LogId::Account(me)).await?;
        if !on {
            sqlx::query("delete from commission_waits where account = $1 and artist = $2").bind(me.0).bind(artist.0).execute(self.write.db()).await?;
            return self.done().await;
        }
        if artist == me {
            return Err(Code::BadRequest.into());
        }
        self.app.who_is(self.write.db(), artist).await?;
        self.not_blocked(artist.0).await?;
        let count: i64 = sqlx::query_scalar("select count(*) from commission_waits where account = $1 and artist <> $2").bind(me.0).bind(artist.0).fetch_one(self.write.db()).await?;
        if count >= MAX_FOLLOWS {
            return Err(Code::TooLarge.into());
        }
        sqlx::query("insert into commission_waits (account, artist) values ($1, $2) on conflict do nothing").bind(me.0).bind(artist.0).execute(self.write.db()).await?;
        self.done().await
    }

    /// The client of a commission says whether others may know that it is theirs. That holds for what it is called now.
    pub(super) async fn commission_agree(&mut self, artist: Id, commission: Id, title: &str, agree: bool) -> Done {
        let me = self.who.account;
        if !agree {
            sqlx::query("delete from commission_agreed where account = $1 and job = $2 and client = $3").bind(artist.0).bind(commission.0).bind(me.0).execute(self.write.db()).await?;
            return self.done().await;
        }
        // Not while the artist is changing it.
        self.write.lock(LogId::Account(artist)).await?;
        let page: Option<Option<Vec<u8>>> = sqlx::query_scalar("select page from profiles where account = $1").bind(artist.0).fetch_optional(self.write.db()).await?;
        let theirs = pages::read(page.flatten(), None).0.0.iter().any(|block| matches!(block, PageBlock::Commissions { jobs, .. } if jobs.iter().any(|job| job.id == commission && job.title == title && job.client.as_ref().is_some_and(|client| client.account == me))));
        if !theirs {
            return Err(Code::NotFound.into());
        }
        sqlx::query("insert into commission_agreed (account, job, client, title) values ($1, $2, $3, $4) on conflict (account, job, client) do update set title = $4").bind(artist.0).bind(commission.0).bind(me.0).bind(title).execute(self.write.db()).await?;
        self.done().await
    }

    async fn style(&mut self, mut style: Box<PageStyle>) -> Result<Box<PageStyle>> {
        if !style.is_sane() {
            return Err(Code::BadRequest.into());
        }
        if let Background::Picture { file, .. } = &mut style.background {
            *file = self.picture(std::mem::take(&mut file.media)).await?.ok_or(Code::BadRequest)?;
        }
        Ok(style)
    }

    /// A profile's page, checked, with what the server knows of its files, people and Spaces.
    async fn page(&mut self, mut page: Page) -> Result<Page> {
        pages::check(&mut page)?;
        for block in &mut page.0 {
            match block {
                PageBlock::Picture { file, .. } => self.known(file, Shows::Picture).await?,
                PageBlock::Gallery { albums, .. } => {
                    for piece in albums.iter_mut().flat_map(|album| &mut album.pieces) {
                        self.known(&mut piece.file, Shows::Picture).await?;
                    }
                }
                PageBlock::Music { records, .. } => {
                    for record in records {
                        if let Some(cover) = &mut record.cover {
                            self.known(cover, Shows::Picture).await?;
                        }
                        for track in &mut record.tracks {
                            self.known(&mut track.file, Shows::Audio).await?;
                            if track.title.is_empty() {
                                track.title.clone_from(&track.file.name);
                            }
                        }
                    }
                }
                PageBlock::Commissions { offers, jobs, .. } => {
                    for example in offers.iter_mut().filter_map(|offer| offer.example.as_mut()) {
                        self.known(example, Shows::Picture).await?;
                    }
                    for job in jobs {
                        job.agreed = false;
                        if let Some(client) = &mut job.client {
                            *client = Person { account: client.account, name: String::new(), display: String::new(), avatar: None, color: None };
                        }
                    }
                }
                PageBlock::Links { links, .. } => {
                    for emote in links.iter_mut().filter_map(|link| link.emote.as_mut()) {
                        self.known(emote, Shows::Picture).await?;
                    }
                }
                PageBlock::Divider { emote: Some(emote), .. } => self.known(emote, Shows::Picture).await?,
                PageBlock::Song { url, player, .. } => *player = embed::player_of(url),
                PageBlock::Friends { people, .. } => {
                    // Who they are is looked up each time.
                    for person in people.iter_mut() {
                        *person = Person { account: person.account, name: String::new(), display: String::new(), avatar: None, color: None };
                    }
                }
                PageBlock::Spaces { spaces, .. } => {
                    for space in spaces.iter_mut() {
                        // One that the owner is in, so that nobody puts names of others' Spaces here by guessing.
                        let there: Option<(String, Option<String>)> = sqlx::query_as("select s.name, s.home from spaces s join members m on m.space = s.id and m.account = $2 where s.id = $1 and s.dm is null").bind(space.space.0).bind(self.who.account.0).fetch_optional(self.write.db()).await?;
                        (space.name, space.server) = there.ok_or(Code::NotFound)?;
                    }
                }
                _ => {}
            }
        }
        if encode(&page).len() > pages::PAGE { Err(Code::TooLarge.into()) } else { Ok(page) }
    }

    /// One of the page's files, as the server knows it.
    async fn known(&mut self, file: &mut File, shows: Shows) -> Result<()> {
        let found = self.files(vec![std::mem::take(file)]).await?.pop().map(|file| if shows == Shows::Audio { file.as_sound() } else { file }).filter(|file| file.shown_as() == shows);
        *file = found.ok_or(Code::BadRequest)?;
        Ok(())
    }

    /// Writes in the guestbook on someone's page, by the rules on it.
    pub(super) async fn guestbook_sign(&mut self, account: Id, id: Id, text: &str) -> Done {
        let (me, text) = (self.who.account.0, note(text, MAX_SIGNATURE)?);
        if text.is_empty() {
            return Err(Code::BadRequest.into());
        }
        // One after another, so that nobody is quicker than they may be.
        self.write.lock(LogId::Account(account)).await?;
        let (followed, wait, words) = pages::guestbook_of(self.write.db(), account).await?.ok_or(Code::NotFound)?;
        self.not_blocked(account.0).await?;
        if me != account.0 {
            crate::words::check(&words, [text])?;
            let (follows, last): (bool, Option<i64>) = sqlx::query_as("select exists (select from follows where account = $1 and person = $2), (select max(at) from guestbook where account = $1 and by = $2)").bind(account.0).bind(me).fetch_one(self.write.db()).await?;
            if followed && !follows {
                return Err(Code::Forbidden.into());
            }
            if last.is_some_and(|last| last + i64::from(wait) * 1000 > self.write.at) {
                return Err(Code::SlowDown.into());
            }
        }
        let at = self.write.at;
        let new = sqlx::query("insert into guestbook (id, account, by, text, at) values ($1, $2, $3, $4, $5) on conflict (id) do nothing").bind(id.0).bind(account.0).bind(me).bind(text).bind(at).execute(self.write.db()).await?;
        if new.rows_affected() == 0 {
            // Sent twice, or somebody else's number.
            let mine: bool = sqlx::query_scalar("select exists (select from guestbook where id = $1 and account = $2 and by = $3)").bind(id.0).bind(account.0).bind(me).fetch_one(self.write.db()).await?;
            if !mine {
                return Err(Code::Conflict.into());
            }
        }
        self.done().await
    }

    /// By whoever wrote it, or whose page it is on.
    pub(super) async fn guestbook_remove(&mut self, account: Id, id: Id) -> Done {
        let me = self.who.account.0;
        sqlx::query("delete from guestbook where id = $1 and account = $2 and (by = $3 or account = $3 or $4)").bind(id.0).bind(account.0).bind(me).bind(self.who.admin).execute(self.write.db()).await?;
        self.done().await
    }

    pub(super) async fn posts_seen(&mut self, space: Id, n: i64) -> Done {
        let (mine, at) = (LogId::Account(self.who.account), self.write.at);
        Here::find(self.app, self.write.db(), self.who, space, at).await?;
        let here = self.write.lock(mine).await?;
        let last: i64 = sqlx::query_scalar("select last from feed_clock").fetch_one(self.write.db()).await?;
        let n = n.clamp(0, last);
        let moved = sqlx::query("insert into posts_seen as old (space, account, n) values ($1, $2, $3) on conflict (space, account) do update set n = $3 where old.n < $3").bind(space.0).bind(self.who.account.0).bind(n).execute(self.write.db()).await?;
        if moved.rows_affected() == 0 {
            return Ok((mine, here));
        }
        Ok((mine, self.write.add(mine, &self.who.name, None, |_| Change::PostsSeen { space, n }).await?))
    }

    pub(super) async fn activity_seen(&mut self, n: i64) -> Done {
        sqlx::query("update activity set seen = true where account = $1 and n <= $2 and not seen").bind(self.who.account.0).bind(n).execute(self.write.db()).await?;
        self.write.jobs.push(Job::Unseen(self.who.account));
        self.done().await
    }
}
