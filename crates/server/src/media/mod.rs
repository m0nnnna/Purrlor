//! Files: taking them, giving them out, and deleting the ones nothing shows any more. `docs/protocol.md`,
//! "Media".
//!
//! A hash is no key to anything. A file is given to someone who can see it now: they uploaded it in the last
//! day, it is an emote of a Space of theirs, or a message in a channel they can see, a post they can see or a
//! profile shows it, or a story that is still up, or it is the picture of a stream.
pub mod picture;
mod video;

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, SystemTime},
};

use axum::{
    Json,
    body::Body,
    extract::{Path as Parts, Query, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use data_encoding::BASE64URL_NOPAD;
use futures_util::StreamExt;
use hmac::{Hmac, KeyInit, Mac};
use purrlor_protocol::{Code, File, Id, LogId, PART, Shows, is_hash, shows};
use serde::Deserialize;
use serde_json::json;
use sha2::Sha256;
use sqlx::PgConnection;
use subtle::ConstantTimeEq;
use tokio::{fs, io::AsyncWriteExt, sync::{RwLock, Semaphore}};
use tower::ServiceExt;
use tower_http::services::ServeFile;

use crate::{auth::sessions::Address, public};
use crate::{App, auth::sessions::{self, SignedIn}, error::{Error, Result}, log::now, posts::seen, read, stories::live, takedown};

/// How many pictures are decoded at once. Each may take a few hundred megabytes for a moment.
const DECODING: usize = 2;
/// Unfinished uploads of one person.
const UNFINISHED: usize = 10;
/// A part that says nothing for this long is given up.
const STALLED: Duration = Duration::from_secs(30);
/// An address lasts this long at the least, and at most twice that.
const HOUR: i64 = 3600;
/// The least an upload counts for: a tiny file can still be a picture that is work to decode.
const LEAST: u64 = 2 * 1024 * 1024;
/// The longest side a video may claim.
const MOST_SIDE: u32 = 16_384;

pub struct Files {
    folder: PathBuf,
    /// Held for reading while a file is put away and something made to refer to it, and for writing while
    /// files that nothing refers to are deleted.
    pub keeping: RwLock<()>,
    busy: Mutex<HashSet<(Id, Id)>>,
    decoding: Arc<Semaphore>,
}

impl Files {
    pub fn new(folder: &Path) -> std::result::Result<Self, String> {
        let tmp = folder.join("tmp");
        std::fs::create_dir_all(&tmp).map_err(|error| format!("{}: {error}", tmp.display()))?;
        Ok(Self { folder: folder.into(), keeping: Default::default(), busy: Default::default(), decoding: Arc::new(Semaphore::new(DECODING)) })
    }

    pub fn path(&self, hash: &str) -> PathBuf {
        self.folder.join(&hash[..2]).join(hash)
    }

    pub fn thumb(&self, hash: &str) -> PathBuf {
        self.folder.join(&hash[..2]).join(format!("{hash}.thumb"))
    }

    /// Wait for this before taking a picture apart.
    pub async fn decode(&self) -> Result<tokio::sync::OwnedSemaphorePermit> {
        self.decoding.clone().acquire_owned().await.map_err(Error::ours)
    }

    /// A new place to write something that isn't finished.
    pub fn scratch(&self) -> PathBuf {
        self.folder.join("tmp").join(Id::new().to_string())
    }
}

/// A file that has been looked at and cleaned, and waits to be put away.
pub struct Ready {
    hash: String,
    pub kind: &'static str,
    pub size: u64,
    pub width: u32,
    pub height: u32,
    blur: String,
    animated: bool,
    /// The file and its small copy, in the scratch folder.
    file: PathBuf,
    thumb: Option<PathBuf>,
}

impl Ready {
    /// A picture as an address that holds it, of at most that length, with its width and height.
    pub async fn inline(&self, app: &App, most: usize) -> Option<(String, u32, u32)> {
        let permit = app.files.decode().await.ok()?;
        let (path, kind) = (self.thumb.clone().unwrap_or_else(|| self.file.clone()), self.kind);
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let bytes = std::fs::read(path).ok()?;
            picture::inline(picture::sniff(&bytes).unwrap_or(kind), &bytes, most)
        }).await.ok().flatten()
    }
}

impl Drop for Ready {
    fn drop(&mut self) {
        // Whatever wasn't moved into place.
        let _ = std::fs::remove_file(&self.file);
        if let Some(thumb) = &self.thumb {
            let _ = std::fs::remove_file(thumb);
        }
    }
}

/// Reads what was written to `file`, which is in the scratch folder and is taken over.
pub async fn prepare(app: &App, file: PathBuf) -> Result<Ready> {
    let permit = match sniffed(&file).await? {
        Some(kind) if shows(kind) == Shows::Picture => Some(app.files.decode().await?),
        _ => None,
    };
    let (small, scratch) = (app.files.scratch(), file.clone());
    let done = tokio::task::spawn_blocking(move || {
        // Held until the work is over, also if nobody waits for it any more.
        let _permit = permit;
        let mut ready = Ready { hash: String::new(), kind: "", size: 0, width: 0, height: 0, blur: String::new(), animated: false, file, thumb: None };
        let mut start = [0; 512];
        let length = std::io::Read::read(&mut std::fs::File::open(&ready.file)?, &mut start)?;
        let Some(kind) = picture::sniff(&start[..length]) else { return Ok(Err(Code::BadRequest)) };
        ready.kind = kind;
        ready.size = std::fs::metadata(&ready.file)?.len();
        let mut hasher = blake3::Hasher::new();
        if shows(kind) == Shows::Picture {
            if ready.size > picture::MOST_BYTES {
                return Ok(Err(Code::TooLarge));
            }
            let Some(made) = picture::prepare(kind, &std::fs::read(&ready.file)?) else { return Ok(Err(Code::BadRequest)) };
            std::fs::write(&ready.file, &made.bytes)?;
            hasher.update(&made.bytes);
            (ready.size, ready.width, ready.height, ready.blur, ready.animated) = (made.bytes.len() as u64, made.width, made.height, made.blur, made.animated);
            if let Some(thumb) = made.thumb {
                std::fs::write(&small, thumb)?;
                ready.thumb = Some(small);
            }
        } else {
            if matches!(kind, "video/mp4" | "video/quicktime" | "audio/mp4") && !video::clean(&mut std::fs::File::options().read(true).write(true).open(&ready.file)?)? {
                return Ok(Err(Code::BadRequest));
            }
            hasher.update_reader(std::fs::File::open(&ready.file)?)?;
        }
        ready.hash = hasher.finalize().to_hex().to_string();
        Ok::<_, std::io::Error>(Ok(ready))
    });
    // A decoder that trips over a crafted file ends its own thread's task and nothing else.
    match done.await {
        Ok(Ok(Ok(ready))) => Ok(ready),
        Ok(Ok(Err(code))) => Err(code.into()),
        Ok(Err(error)) => Err(Error::ours(format!("a file: {error}"))),
        Err(_) => {
            let _ = fs::remove_file(scratch).await;
            Err(Code::BadRequest.into())
        }
    }
}

/// Puts a file away. Hold `keeping` for reading, and make something refer to it before letting go.
pub async fn keep(app: &App, db: &mut PgConnection, ready: &Ready) -> Result<File> {
    let hash = &ready.hash;
    let path = app.files.path(hash);
    fs::create_dir_all(path.parent().ok_or_else(|| Error::ours("no folder"))?).await.map_err(Error::ours)?;
    // Always, also when it is there: how long this takes says nothing about whether someone has it.
    fs::rename(&ready.file, &path).await.map_err(Error::ours)?;
    if let Some(thumb) = &ready.thumb {
        fs::rename(thumb, app.files.thumb(hash)).await.map_err(Error::ours)?;
    }
    sqlx::query("insert into media (hash, type, size, width, height, blur, thumb, animated) values ($1, $2, $3, $4, $5, $6, $7, $8) 
        on conflict (hash) do update set type = $2, size = $3, width = $4, height = $5, blur = $6, thumb = $7, animated = $8, here = true where not media.here")
        .bind(hash).bind(ready.kind).bind(ready.size as i64).bind(ready.width as i32).bind(ready.height as i32).bind(&ready.blur).bind(ready.thumb.is_some()).bind(ready.animated)
        .execute(db).await?;
    Ok(File { media: format!("{}/{hash}", app.config.domain), name: String::new(), kind: ready.kind.into(), size: ready.size, width: ready.width, height: ready.height, blur: ready.blur.clone(), key: None, voice: None, spoiler: false, people: Vec::new() })
}

/// What one person can see, looked up once per Space.
pub struct Sight {
    account: Id,
    channels: HashMap<Id, BTreeSet<Id>>,
}

impl Sight {
    pub fn new(account: Id) -> Self {
        Self { account, channels: HashMap::new() }
    }

    /// The channels of a Space they can see, by the same rule as everything else. None if they aren't in it.
    async fn channels(&mut self, app: &App, db: &mut PgConnection, space: Id) -> Result<&BTreeSet<Id>> {
        if !self.channels.contains_key(&space) {
            let place = read::place(db, LogId::Space(space)).await?;
            let member = read::member(app, db, space, self.account).await?;
            let found = match (place, member) {
                (Some(place), Some((me, _))) => read::shape(app, db, space, &place).await?.visible(&me),
                _ => BTreeSet::new(),
            };
            self.channels.insert(space, found);
        }
        Ok(&self.channels[&space])
    }

    /// The file, if they can see it now.
    pub async fn find(&mut self, app: &App, db: &mut PgConnection, hash: &str) -> Result<Option<File>> {
        type Row = (String, i64, i32, i32, String);
        let Some((kind, size, width, height, blur)) = sqlx::query_as::<_, Row>("select type, size, width, height, blur from media where hash = $1").bind(hash).fetch_optional(&mut *db).await? else {
            return Ok(None);
        };
        if takedown::is_down(&mut *db, hash).await? {
            return Ok(None);
        }
        let mut file = File { media: format!("{}/{hash}", app.config.domain), name: String::new(), kind, size: size as u64, width: width as u32, height: height as u32, blur, key: None, voice: None, spoiler: false, people: Vec::new() };
        let own: Option<(i32, i32)> = sqlx::query_as("select width, height from uploads where account = $1 and hash = $2").bind(self.account.0).bind(hash).fetch_optional(&mut *db).await?;
        if let Some((width, height)) = own {
            if file.width == 0 {
                (file.width, file.height) = (width as u32, height as u32);
            }
            return Ok(Some(file));
        }
        let emote: bool = sqlx::query_scalar("select exists (select from emotes e join members m on m.space = e.space where e.media = $1 and m.account = $2) or exists (select from server_emotes where media = $1 and not hidden)")
            .bind(hash).bind(self.account.0).fetch_one(&mut *db).await?;
        if emote {
            return Ok(Some(file));
        }
        // Profiles, stories, streams and what a Space looks like are for everyone with an account.
        let posted: bool = sqlx::query_scalar(concat!(
            "select exists (select from profile_media where hash = $2) or exists (select from post_media x join posts p on p.id = x.post where x.hash = $2 and ", seen!("p", "$1"), ")
                or exists (select from stories s where s.hash = $2 and ", live!("s"), ")
                or exists (select from shown where account = $1 and hash = $2) or exists (select from feed_pictures where account = $1 and hash = $2)
                or exists (select from draft_media where account = $1 and hash = $2)
                or exists (select from old_message_files where account = $1 and hash = $2)
                or exists (select from spaces where icon = $2) or exists (select from webhooks where icon = $2)
                or exists (select from streams where cover_hash = $2) or exists (select from stream_setups where cover_hash = $2 and account = $1)"
        )).bind(self.account.0).bind(hash).fetch_one(&mut *db).await?;
        if posted {
            return Ok(Some(file));
        }
        let shown: Vec<(sqlx::types::Uuid, sqlx::types::Uuid)> = sqlx::query_as(
            "select c.space, c.id from message_media r join messages m on m.id = r.message join channels c on c.id = m.channel
             join members b on b.space = c.space and b.account = $2 where r.hash = $1
             union select c.space, c.id from channels c join members b on b.space = c.space and b.account = $2 where c.icon = $1",
        ).bind(hash).bind(self.account.0).fetch_all(&mut *db).await?;
        for (space, channel) in shown {
            if self.channels(app, db, Id(space)).await?.contains(&Id(channel)) {
                return Ok(Some(file));
            }
        }
        Ok(None)
    }
}

fn mac(app: &App, what: &str, parts: &[&str]) -> Hmac<Sha256> {
    // The key serves for many things, so what is signed begins with what it is for.
    let mut mac = Hmac::<Sha256>::new_from_slice(&app.config.secret).expect("any length of key will do");
    for part in [what].iter().chain(parts) {
        mac.update(part.as_bytes());
        mac.update(&[0]);
    }
    mac
}

pub(crate) fn signed(app: &App, what: &str, parts: &[&str], sig: &str) -> bool {
    let expected = mac(app, what, parts).finalize().into_bytes();
    BASE64URL_NOPAD.decode(sig.as_bytes()).is_ok_and(|sig| bool::from(sig.ct_eq(&expected)))
}

pub(crate) fn sign(app: &App, what: &str, parts: &[&str]) -> String {
    BASE64URL_NOPAD.encode(&mac(app, what, parts).finalize().into_bytes())
}

/// When an address made now stops working, in seconds. The same for a whole hour, so that a browser can keep
/// what it fetched.
pub fn until() -> i64 {
    (now() / 1000 / HOUR + 2) * HOUR
}

/// The query string that opens one file for one person.
pub fn address(app: &App, account: Id, hash: &str, until: i64) -> String {
    let (account, until) = (account.to_string(), until.to_string());
    let sig = sign(app, "media", &["get", &account, hash, &until]);
    format!("a={account}&until={until}&sig={sig}")
}

/// The query string that lets one upload through without a session.
pub fn ticket(app: &App, account: Id, upload: Id, size: u64) -> String {
    let (account, until) = (account.to_string(), (now() / 1000 + HOUR).to_string());
    let sig = sign(app, "media", &["put", &account, &upload.to_string(), &size.to_string(), &until]);
    format!("a={account}&until={until}&sig={sig}")
}

#[derive(Deserialize)]
pub struct Up {
    upload: Id,
    size: u64,
    #[serde(default)]
    at: u64,
    #[serde(default)]
    width: u32,
    #[serde(default)]
    height: u32,
    a: Option<Id>,
    until: Option<i64>,
    sig: Option<String>,
}

/// Takes a file, or a part of one. The answer is the file once it is whole, and before that how much is here.
pub async fn upload(State(app): State<App>, Query(up): Query<Up>, headers: HeaderMap, body: Body) -> Response {
    // A ticket stands for itself, and whatever cookie came with it counts for nothing.
    let ticket = up.sig.is_some();
    let account = match (&up.sig, up.a, up.until) {
        (Some(sig), Some(account), Some(until)) => {
            let good = until > now() / 1000 && signed(&app, "media", &["put", &account.to_string(), &up.upload.to_string(), &up.size.to_string(), &until.to_string()], sig);
            good.then_some(account).ok_or_else(|| Code::Forbidden.into())
        }
        (Some(_), ..) => Err(Code::Forbidden.into()),
        _ => match sessions::token(&app, &headers) {
            Some(token) => sessions::find(&app, &token).await.and_then(|who| if who.needs_second { Err(Code::NeedsSecond.into()) } else { Ok(SignedIn(who).0.account) }),
            None => Err(Code::SignedOut.into()),
        },
    };
    let answer = match account {
        Ok(account) => part(&app, account, &up, body).await,
        Err(error) => Err(error),
    };
    let mut answer = answer.into_response();
    if ticket {
        // The desktop app's page is another site. The ticket in the address is all this goes by.
        answer.headers_mut().insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    }
    answer
}

/// What a browser asks before sending from another site.
pub async fn preflight() -> impl IntoResponse {
    (StatusCode::NO_CONTENT, [(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"), (header::ACCESS_CONTROL_ALLOW_METHODS, "POST"), (header::ACCESS_CONTROL_ALLOW_HEADERS, "content-type"), (header::ACCESS_CONTROL_MAX_AGE, "86400")])
}

/// Lets go of an upload being worked on.
struct Busy<'a>(&'a Files, (Id, Id));

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.busy.lock().unwrap_or_else(PoisonError::into_inner).remove(&self.1);
    }
}

async fn part(app: &App, account: Id, up: &Up, body: Body) -> Result<Json<serde_json::Value>> {
    if up.size == 0 {
        return Err(Code::BadRequest.into());
    }
    if up.size > app.settings.now().most() {
        return Err(Code::TooLarge.into());
    }
    let key = (account, up.upload);
    if !app.files.busy.lock().unwrap_or_else(PoisonError::into_inner).insert(key) {
        return Err(Code::Conflict.into());
    }
    let _busy = Busy(&app.files, key);
    // With its size, which the first part paid for: a later part that names another size is another upload.
    let name = format!("{account}-{}-{}", up.upload, up.size);
    let path = app.files.folder.join("tmp").join(&name);
    let have = fs::metadata(&path).await.map_or(0, |found| found.len());
    if up.at != have && up.at != 0 {
        // A part got lost, or its answer. The app goes on from here.
        return Ok(Json(json!({ "have": have })));
    }
    if up.at == 0 {
        app.buckets.take_many(format!("upload {account}"), app.settings.now().uploads(&app.config.limits), up.size.max(LEAST) as f64)?;
        if have == 0 && unfinished(&app.files, account).await >= UNFINISHED {
            return Err(Code::SlowDown.into());
        }
    }
    let mut options = fs::OpenOptions::new();
    options.create(true).write(true);
    if up.at == 0 { options.truncate(true) } else { options.append(true) };
    let mut file = options.open(&path).await.map_err(Error::ours)?;
    let (mut total, mut chunks) = (up.at, body.into_data_stream());
    loop {
        // What came before a broken connection stays, and is gone on from.
        let Ok(next) = tokio::time::timeout(STALLED, chunks.next()).await else { break };
        let Some(Ok(chunk)) = next else { break };
        total += chunk.len() as u64;
        if total > up.size || total - up.at > PART {
            drop(file);
            let _ = fs::remove_file(&path).await;
            return Err(Code::TooLarge.into());
        }
        file.write_all(&chunk).await.map_err(Error::ours)?;
    }
    file.flush().await.map_err(Error::ours)?;
    drop(file);
    // Only a video may be this large. Its first part says whether it is one, so that nothing else is taken in whole.
    if up.size > app.settings.now().upload && up.at < 512 && total >= up.size.min(512) && !matches!(sniffed(&path).await?, Some("video/mp4" | "video/webm")) {
        let _ = fs::remove_file(&path).await;
        return Err(Code::TooLarge.into());
    }
    if total < up.size {
        return Ok(Json(json!({ "have": total })));
    }
    // Under a name of its own, so the upload can be sent again while this one is looked at.
    let whole = app.files.scratch();
    fs::rename(&path, &whole).await.map_err(Error::ours)?;
    let ready = prepare(app, whole).await?;
    if up.size > app.settings.now().upload && !matches!(ready.kind, "video/mp4" | "video/webm") {
        return Err(Code::TooLarge.into());
    }
    if takedown::is_down(&app.db, &ready.hash).await? {
        return Err(Code::Forbidden.into());
    }
    let _keeping = app.files.keeping.read().await;
    let mut tx = app.db.begin().await?;
    let mut file = keep(app, &mut tx, &ready).await?;
    // A video's size is only what the app says. Within reason it is believed, for this person.
    let claim = |side: u32| if side <= MOST_SIDE { side } else { 0 };
    let (width, height) = if file.width > 0 { (file.width, file.height) } else { (claim(up.width), claim(up.height)) };
    sqlx::query("insert into uploads (account, hash, width, height) values ($1, $2, $3, $4) on conflict (account, hash) do update set width = $3, height = $4, at = now()")
        .bind(account.0).bind(file.hash()).bind(width as i32).bind(height as i32).execute(&mut *tx).await?;
    tx.commit().await?;
    (file.width, file.height) = (width, height);
    Ok(Json(serde_json::to_value(file).map_err(Error::ours)?))
}

/// The kind of what a file begins as.
async fn sniffed(path: &Path) -> Result<Option<&'static str>> {
    let (mut start, mut length) = ([0; 512], 0);
    let mut file = fs::File::open(path).await.map_err(Error::ours)?;
    while length < start.len() {
        let read = tokio::io::AsyncReadExt::read(&mut file, &mut start[length..]).await.map_err(Error::ours)?;
        if read == 0 {
            break;
        }
        length += read;
    }
    Ok(picture::sniff(&start[..length]))
}

async fn unfinished(files: &Files, account: Id) -> usize {
    let prefix = format!("{account}-");
    let Ok(mut all) = fs::read_dir(files.folder.join("tmp")).await else { return 0 };
    let mut count = 0;
    while let Ok(Some(entry)) = all.next_entry().await {
        count += usize::from(entry.file_name().to_string_lossy().starts_with(&prefix));
    }
    count
}

#[derive(Deserialize)]
pub struct Get {
    /// Whose address this is, until when, and our word that we made it.
    a: Option<Id>,
    #[serde(default)]
    until: i64,
    #[serde(default)]
    sig: String,
    /// Instead, for someone who isn't signed in: the public post, stream or page that shows the file.
    post: Option<Id>,
    stream: Option<Id>,
    of: Option<String>,
    #[serde(default)]
    size: String,
    #[serde(default)]
    name: String,
}

/// `GET /media/<server>/<hash>`, with ranges for sound and video.
pub async fn serve(State(app): State<App>, Address(address): Address, Parts((_, hash)): Parts<(String, String)>, Query(get): Query<Get>, request: Request) -> Response {
    let by = get.post.map(public::By::Post).or(get.stream.map(public::By::Stream)).or_else(|| get.of.clone().map(public::By::Of));
    let answer = match by {
        Some(by) => give_public(&app, &address, &hash, &by, &get, request).await,
        None => give(&app, &hash, get, request).await,
    };
    answer.unwrap_or_else(IntoResponse::into_response)
}

/// A file of a public post or page, to anyone. See `crate::public`.
async fn give_public(app: &App, address: &str, hash: &str, by: &public::By, get: &Get, request: Request) -> Result<Response> {
    let (kind, thumb) = public::file(app, address, hash, by).await?;
    let mut answer = send(app, hash, kind, get.size == "thumb" && thumb, &get.name, FILE_AGE_LEFT, request).await?;
    if let Ok(kept) = HeaderValue::from_str(&public::kept()) {
        answer.headers_mut().insert(header::CACHE_CONTROL, kept);
    }
    Ok(answer)
}

async fn give(app: &App, hash: &str, get: Get, request: Request) -> Result<Response> {
    let left = get.until - now() / 1000;
    let a = get.a.ok_or(Code::NotFound)?;
    if !is_hash(hash) || left <= 0 || !signed(app, "media", &["get", &a.to_string(), hash, &get.until.to_string()], &get.sig) {
        return Err(Code::NotFound.into());
    }
    // Also with a good address: someone who has lost access since it was made gets nothing.
    let mut db = read::still(&app.db).await?;
    let file = Sight::new(a).find(app, &mut db, hash).await?.ok_or(Code::NotFound)?;
    drop(db);
    // One of another server is fetched when someone first looks at it.
    let range = request.headers().get(header::RANGE).cloned();
    let file = match crate::peers::bring(app, a, hash, range.as_ref()).await? {
        crate::peers::Brought::Here => file,
        crate::peers::Brought::Now(kind) => File { kind, ..file },
        crate::peers::Brought::Passed(answer) => return Ok(dressed(answer, &file.kind, left, &get.name)),
    };
    let thumb: bool = sqlx::query_scalar("select thumb from media where hash = $1").bind(hash).fetch_optional(&app.db).await?.ok_or(Code::NotFound)?;
    send(app, hash, file.kind, get.size == "thumb" && thumb, &get.name, left, request).await
}

/// What `dressed` is told of a public file, whose caching is said over it.
const FILE_AGE_LEFT: i64 = 0;

async fn send(app: &App, hash: &str, kind: String, small: bool, name: &str, left: i64, request: Request) -> Result<Response> {
    let (path, kind) = if small {
        let path = app.files.thumb(hash);
        let mut start = [0; 8];
        tokio::io::AsyncReadExt::read_exact(&mut fs::File::open(&path).await.map_err(Error::ours)?, &mut start).await.map_err(Error::ours)?;
        (path, if start.starts_with(b"\x89PNG") { "image/png" } else { "image/jpeg" }.to_owned())
    } else {
        (app.files.path(hash), kind)
    };
    let shown = shows(&kind) != Shows::Nothing;
    let mime = if shown { kind.parse().map_err(Error::ours)? } else { mime::APPLICATION_OCTET_STREAM };
    let answer = ServeFile::new_with_mime(path, &mime).oneshot(request).await.map_err(Error::ours)?.map(Body::new);
    Ok(dressed(answer, &kind, left, name))
}

/// A file on its way to a browser, with what keeps it from doing anything there.
fn dressed(mut answer: Response, kind: &str, left: i64, name: &str) -> Response {
    let shown = shows(kind) != Shows::Nothing;
    let headers = answer.headers_mut();
    let mut set = |name, value: String| {
        if let Ok(value) = HeaderValue::from_str(&value) {
            headers.insert(name, value);
        }
    };
    set(header::X_CONTENT_TYPE_OPTIONS, "nosniff".into());
    // Nothing runs, whatever it is. A video opened by itself may still play.
    set(header::CONTENT_SECURITY_POLICY, "default-src 'none'; img-src 'self'; media-src 'self'; style-src 'unsafe-inline'; frame-ancestors 'none'; sandbox".into());
    set(header::REFERRER_POLICY, "no-referrer".into());
    // The desktop app's page is another site, and opens a DM's files itself. The address is all this goes by.
    set(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*".into());
    set(header::CACHE_CONTROL, format!("private, max-age={left}"));
    set(header::CONTENT_DISPOSITION, disposition(if shown { "inline" } else { "attachment" }, name));
    answer
}

/// What a browser is to do with a file, and what to call it.
pub(crate) fn disposition(how: &str, name: &str) -> String {
    let name: String = name.chars().take(200).flat_map(|letter| letter.to_string().into_bytes()).map(|byte| if byte.is_ascii_alphanumeric() || b".-_".contains(&byte) { char::from(byte).to_string() } else { format!("%{byte:02X}") }).collect();
    if name.is_empty() { how.into() } else { format!("{how}; filename*=UTF-8''{name}") }
}

/// Whether nothing shows the file `m` and nobody is about to.
macro_rules! unused {
    () => {
        "not exists (select from uploads where hash = m.hash) and not exists (select from lent where hash = m.hash) and not exists (select from shown where hash = m.hash) and not exists (select from message_media where hash = m.hash)
         and not exists (select from emotes where media = m.hash) and not exists (select from server_emotes where media = m.hash) and not exists (select from post_media where hash = m.hash)
         and not exists (select from profile_media where hash = m.hash) and not exists (select from draft_media where hash = m.hash) and not exists (select from feed_pictures where hash = m.hash) and not exists (select from spaces where icon = m.hash) and not exists (select from channels where icon = m.hash) and not exists (select from webhooks where icon = m.hash)
         and not exists (select from stories where hash = m.hash) and not exists (select from old_files where hash = m.hash and keep)
         and not exists (select from old_message_files where hash = m.hash)
         and not exists (select from streams where cover_hash = m.hash) and not exists (select from stream_setups where cover_hash = m.hash)"
    };
}

/// Deletes those of these files that nothing shows and nobody is about to.
pub async fn sweep(app: &App, hashes: &[String]) -> Result<()> {
    if hashes.is_empty() {
        return Ok(());
    }
    let _alone = app.files.keeping.write().await;
    let gone: Vec<String> = sqlx::query_scalar(concat!("delete from media m where hash = any($1) and ", unused!(), " returning hash")).bind(hashes).fetch_all(&app.db).await?;
    remove(&app.files, &gone).await;
    Ok(())
}

async fn remove(files: &Files, hashes: &[String]) {
    for hash in hashes {
        let _ = fs::remove_file(files.path(hash)).await;
        let _ = fs::remove_file(files.thumb(hash)).await;
    }
}

/// Every hour: what was uploaded a day ago and isn't shown anywhere goes, and so do uploads never finished.
pub async fn tidy(app: &App) -> Result<u64> {
    sqlx::query("delete from uploads where at < now() - interval '1 day'").execute(&app.db).await?;
    let gone = {
        let _alone = app.files.keeping.write().await;
        let gone: Vec<String> = sqlx::query_scalar(concat!("delete from media m where ", unused!(), " returning hash")).fetch_all(&app.db).await?;
        remove(&app.files, &gone).await;
        gone.len() as u64
    };
    let old = SystemTime::now() - Duration::from_secs(24 * 60 * 60);
    let mut all = fs::read_dir(app.files.folder.join("tmp")).await.map_err(Error::ours)?;
    while let Some(entry) = all.next_entry().await.map_err(Error::ours)? {
        if entry.metadata().await.and_then(|found| found.modified()).is_ok_and(|at| at < old) {
            let _ = fs::remove_file(entry.path()).await;
        }
    }
    Ok(gone)
}
