//! Files of other servers. Their hash says what is in them, so a copy is checked when it arrives, and one is only
//! fetched when someone here looks at it: in their name, so that the other server decides whether they may.
use std::{sync::Arc, time::Duration};

use axum::{body::Body, extract::{Path, Query, Request, State}, http::{HeaderMap, HeaderValue, header}, response::{IntoResponse, Response}};
use futures_util::StreamExt;
use purrlor_protocol::{Code, File, Id, MAX_FILES, Shows, is_hash, shows};
use serde::Deserialize;
use sqlx::{PgConnection, types::Uuid};
use tokio::{fs, io::AsyncWriteExt};
use tower::ServiceExt;
use tower_http::services::ServeFile;

use super::{Peer, malformed, sign};
use crate::{App, auth::sessions::Who, error::{Error, Result}, log::now, media::{Sight, picture}, read, takedown};

/// Larger ones are passed on piece by piece while they are fetched.
const AT_ONCE: i64 = 20 * 1024 * 1024;
/// Without a byte for this long a file isn't coming.
const STALLED: Duration = Duration::from_secs(30);
/// The largest file there is any use for.
const MOST: u64 = 2 * 1024 * 1024 * 1024;

/// What browsers are told a file is: only what this server gives out itself.
fn kind(said: &str) -> &str {
    if shows(said) == Shows::Nothing { "application/octet-stream" } else { said }
}

/// Notes a file that is somewhere else, so that it can be shown. False if it can't be one.
pub async fn note(_app: &App, db: &mut PgConnection, source: &str, file: &File) -> Result<bool> {
    if !is_hash(file.hash()) || file.size > MOST || file.width > 16_384 || file.height > 16_384 || file.blur.len() > 200 {
        return Ok(false);
    }
    sqlx::query("insert into media (hash, type, size, width, height, blur, thumb, animated, here, source) values ($1, $2, $3, $4, $5, $6, false, false, false, $7) on conflict do nothing")
        .bind(file.hash()).bind(kind(&file.kind)).bind(file.size as i64).bind(file.width as i32).bind(file.height as i32).bind(&file.blur).bind(source).execute(db).await?;
    Ok(true)
}

/// What there is to give of a file someone asks for.
pub enum Brought {
    /// It was here.
    Here,
    /// It is now, and turns out to be this.
    Now(String),
    /// It comes from the other server while it is read.
    Passed(Response),
}

/// The file of another server, for someone here who may see it.
pub async fn bring(app: &App, account: Id, hash: &str, range: Option<&HeaderValue>) -> Result<Brought> {
    let Some((peer, size, lent)) = away(app, hash).await? else { return Ok(Brought::Here) };
    let who = (!lent).then_some(account);
    if size > AT_ONCE {
        let mut headers = HeaderMap::new();
        if let Some(range) = range {
            headers.insert(header::RANGE, range.clone());
        }
        let answer = get(app, &peer, hash, who, headers).await?;
        let said: String = sqlx::query_scalar("select type from media where hash = $1").bind(hash).fetch_optional(&app.db).await?.ok_or(Code::NotFound)?;
        let (app, hash) = (app.clone(), hash.to_owned());
        tokio::spawn(async move {
            if let Err(error) = fetch(&app, &peer, &hash, who).await {
                tracing::debug!("a file of {}: {:?}", peer.domain, error.0.code);
            }
        });
        let mut passed = Response::builder().status(answer.status());
        for name in [header::CONTENT_LENGTH, header::CONTENT_RANGE, header::ACCEPT_RANGES] {
            if let Some(value) = answer.headers().get(&name) {
                passed = passed.header(name, value);
            }
        }
        return passed.header(header::CONTENT_TYPE, said).body(Body::from_stream(answer.bytes_stream())).map(Brought::Passed).map_err(Error::ours);
    }
    Ok(match fetch(app, &peer, hash, who).await? {
        Some(kind) => Brought::Now(kind),
        None => Brought::Here,
    })
}

/// Where a file is that isn't here, how large it is said to be, and whether it was lent to this server.
async fn away(app: &App, hash: &str) -> Result<Option<(Arc<Peer>, i64, bool)>> {
    let row: Option<(Option<String>, i64, bool)> = sqlx::query_as("select source, size, lent from media where hash = $1 and not here").bind(hash).fetch_optional(&app.db).await?;
    let Some((source, size, lent)) = row else { return Ok(None) };
    let peer = source.and_then(|source| app.peers.find(&source)).ok_or(Code::HomeOffline)?;
    Ok(Some((peer, size, lent)))
}

/// Asks a server for a file, for one of our people or because it was lent to us.
async fn get(app: &App, peer: &Peer, hash: &str, who: Option<Id>, mut headers: HeaderMap) -> Result<reqwest::Response> {
    let whose = who.map_or(String::new(), |who| format!("?as={who}"));
    let address = format!("{}/api/v1/peer/media/{hash}{whose}", peer.origin);
    headers.extend(sign::sign(&app.peers.key, &app.config.domain, "GET", &address, b"", now() / 1000));
    let answer = tokio::time::timeout(super::PATIENCE, app.peers.http(peer).get(&address).headers(headers).send()).await.map_err(|_| Code::HomeOffline)?.map_err(|_| Code::HomeOffline)?;
    match answer.status().as_u16() {
        200 | 206 | 416 => Ok(answer),
        404 => Err(Code::NotFound.into()),
        _ => Err(Code::HomeOffline.into()),
    }
}

/// Fetches a file and puts it away, if it is what its hash says. Its kind, or `None` if it was here already.
async fn fetch(app: &App, peer: &Peer, hash: &str, who: Option<Id>) -> Result<Option<String>> {
    let _one = peer.turn(format!("file {hash}")).await;
    if away(app, hash).await?.is_none() {
        return Ok(None);
    }
    let scratch = app.files.scratch();
    let done = into(app, peer, hash, who, Some(&scratch)).await;
    let done = match done {
        Ok(()) => put_away(app, hash, &scratch).await.map(Some),
        Err(error) => Err(error),
    };
    if done.is_err() {
        let _ = fs::remove_file(&scratch).await;
    }
    done
}

/// Reads a file from its server, to a place if one is given, and makes sure that it is this one.
async fn into(app: &App, peer: &Peer, hash: &str, who: Option<Id>, place: Option<&std::path::Path>) -> Result<()> {
    let answer = get(app, peer, hash, who, HeaderMap::new()).await?;
    let mut file = match place {
        Some(place) => Some(fs::File::create(place).await.map_err(Error::ours)?),
        None => None,
    };
    let (mut hasher, mut size, mut parts) = (blake3::Hasher::new(), 0, answer.bytes_stream());
    while let Some(part) = tokio::time::timeout(STALLED, parts.next()).await.map_err(|_| Code::HomeOffline)? {
        let part = part.map_err(|_| Code::HomeOffline)?;
        size += part.len() as u64;
        if size > app.settings.now().most().max(MOST) {
            return Err(Code::TooLarge.into());
        }
        hasher.update(&part);
        if let Some(file) = &mut file {
            file.write_all(&part).await.map_err(Error::ours)?;
        }
    }
    if let Some(file) = &mut file {
        file.flush().await.map_err(Error::ours)?;
    }
    if hasher.finalize().to_hex().as_str() == hash { Ok(()) } else { Err(malformed(peer, "a file that isn't the one it is said to be")) }
}

/// Puts a file away that was checked. It stays as it is, or its hash would be another. What doesn't read as what it
/// begins as is given out as a file and nothing else.
async fn put_away(app: &App, hash: &str, scratch: &std::path::Path) -> Result<String> {
    let place = scratch.to_owned();
    let _permit = app.files.decode().await?;
    let looked = tokio::task::spawn_blocking(move || {
        let mut start = [0; 512];
        let length = std::io::Read::read(&mut std::fs::File::open(&place)?, &mut start)?;
        let kind = picture::sniff(&start[..length]).filter(|kind| shows(kind) != Shows::Nothing);
        if kind.is_none_or(|kind| shows(kind) != Shows::Picture) {
            return Ok((kind, None));
        }
        if std::fs::metadata(&place)?.len() > picture::MOST_BYTES {
            return Ok((None, None));
        }
        let made = kind.and_then(|kind| Some((kind, picture::prepare(kind, &std::fs::read(&place).ok()?)?)));
        Ok::<_, std::io::Error>((made.as_ref().map(|(kind, _)| *kind), made.map(|(_, made)| made)))
    });
    // Crafted to trip the decoder: nothing that is shown.
    let (kind, made) = match looked.await {
        Ok(looked) => looked.map_err(Error::ours)?,
        Err(_) => (None, None),
    };
    let kind = kind.unwrap_or("application/octet-stream");
    let size = fs::metadata(scratch).await.map_err(Error::ours)?.len();
    let _keeping = app.files.keeping.read().await;
    let path = app.files.path(hash);
    fs::create_dir_all(path.parent().ok_or_else(|| Error::ours("no folder"))?).await.map_err(Error::ours)?;
    let small = made.as_ref().and_then(|made| made.thumb.as_ref());
    if let Some(small) = small {
        fs::write(app.files.thumb(hash), small).await.map_err(Error::ours)?;
    }
    fs::rename(scratch, &path).await.map_err(Error::ours)?;
    let (width, height, animated) = made.as_ref().map_or((0, 0, false), |made| (made.width as i32, made.height as i32, made.animated));
    let kept = sqlx::query("update media set here = true, type = $2, size = $3, width = case when $4 > 0 then $4 else width end, height = case when $4 > 0 then $5 else height end, thumb = $6, animated = $7 where hash = $1")
        .bind(hash).bind(kind).bind(size as i64).bind(width).bind(height).bind(small.is_some()).bind(animated).execute(&app.db).await?;
    if kept.rows_affected() == 0 {
        // Nothing shows it any more.
        let _ = fs::remove_file(&path).await;
        let _ = fs::remove_file(app.files.thumb(hash)).await;
        return Err(Code::NotFound.into());
    }
    Ok(kind.into())
}

#[derive(Deserialize)]
pub struct For {
    #[serde(rename = "as")]
    who: Option<Id>,
}

/// `GET /api/v1/peer/media/<hash>`: a file for one of that server's people who can see it, or one that went with
/// something that someone here did there.
pub async fn lend(State(app): State<App>, Path(hash): Path<String>, Query(whom): Query<For>, request: Request) -> Response {
    lent(&app, &hash, whom.who, request).await.unwrap_or_else(IntoResponse::into_response)
}

async fn lent(app: &App, hash: &str, who: Option<Id>, request: Request) -> Result<Response> {
    let path = request.uri().path_and_query().map_or("", |path| path.as_str());
    let (peer, digest) = app.peers.from(app, "GET", path, request.headers())?;
    if digest != sign::digest(b"") {
        return Err(Code::Forbidden.into());
    }
    if !is_hash(hash) {
        return Err(Code::NotFound.into());
    }
    let mut db = read::still(&app.db).await?;
    let may = match who {
        Some(who) => {
            // Someone it doesn't speak for sees nothing through it. One we never heard of sees what is public.
            let server: Option<Option<String>> = sqlx::query_scalar("select server from accounts where id = $1").bind(who.0).fetch_optional(&mut *db).await?;
            server.is_none_or(|server| server.as_ref() == Some(&peer.domain)) && Sight::new(who).find(app, &mut db, hash).await?.is_some()
        }
        None => sqlx::query_scalar("select exists (select from lent where hash = $1 and server = $2)").bind(hash).bind(&peer.domain).fetch_one(&mut *db).await?,
    };
    let may = may && !takedown::is_down(&mut *db, hash).await?;
    drop(db);
    if !may {
        return Err(Code::NotFound.into());
    }
    // It may have come with something someone of a third server did here.
    let range = request.headers().get(header::RANGE).cloned();
    if let Brought::Passed(answer) = Box::pin(bring(app, who.unwrap_or(peer.id), hash, range.as_ref())).await? {
        return Ok(answer);
    }
    ServeFile::new(app.files.path(hash)).oneshot(request).await.map(|answer| answer.map(Body::new)).map_err(Error::ours)
}

/// What a server that does something for someone here has to know of the files in it. It may fetch them after this.
pub async fn known(app: &App, peer: &Peer, who: &Who, media: &[&str]) -> Result<Vec<File>> {
    let mut db = app.db.acquire().await?;
    let (mut sight, mut files) = (Sight::new(who.account), Vec::new());
    for media in media.iter().take(MAX_FILES) {
        let hash = purrlor_protocol::hash_of(media);
        let file = if is_hash(hash) { sight.find(app, &mut db, hash).await? } else { None };
        let file = file.ok_or(Code::NotFound)?;
        sqlx::query("insert into lent (hash, server) values ($1, $2) on conflict (hash, server) do update set at = now()").bind(hash).bind(&peer.domain).execute(&mut *db).await?;
        files.push(file);
    }
    Ok(files)
}

/// Takes in what a server says of the files that go with something one of its people does here.
pub async fn receive(app: &App, peer: &Arc<Peer>, who: &Who, known: &[File], media: &[&str]) -> Result<()> {
    let hashes: Vec<&str> = media.iter().map(|media| purrlor_protocol::hash_of(media)).collect();
    if hashes.len() > MAX_FILES {
        return Err(Code::TooLarge.into());
    }
    for file in known.iter().filter(|file| hashes.contains(&file.hash())) {
        let hash = file.hash();
        if !is_hash(hash) || file.size > app.settings.now().most() {
            return Err(Code::TooLarge.into());
        }
        let mut db = app.db.acquire().await?;
        if Sight::new(who.account).find(app, &mut db, hash).await?.is_some() {
            continue;
        }
        app.buckets.take_many(format!("upload {}", who.account), app.settings.now().uploads(&app.config.limits), file.size.max(1024) as f64)?;
        let there: bool = sqlx::query_scalar("select exists (select from media where hash = $1)").bind(hash).fetch_one(&mut *db).await?;
        drop(db);
        if there {
            // Someone else here has it. Knowing its hash gets nobody anything: they have to have the file too.
            into(app, peer, hash, None, None).await?;
        }
        let _keeping = app.files.keeping.read().await;
        let mut tx = app.db.begin().await?;
        if !note(app, &mut tx, &peer.domain, file).await? {
            return Err(Code::BadRequest.into());
        }
        if !there {
            sqlx::query("update media set lent = true where hash = $1 and not here and source = $2").bind(hash).bind(&peer.domain).execute(&mut *tx).await?;
        }
        sqlx::query("insert into uploads (account, hash, width, height) values ($1, $2, $3, $4) on conflict (account, hash) do update set at = now()")
            .bind(who.account.0).bind(hash).bind(file.width as i32).bind(file.height as i32).execute(&mut *tx).await?;
        tx.commit().await?;
        // It is to be here also when that server is away.
        let (app, peer, hash) = (app.clone(), peer.clone(), hash.to_owned());
        tokio::spawn(async move {
            if let Err(error) = fetch(&app, &peer, &hash, None).await {
                tracing::debug!("a file of {}: {:?}", peer.domain, error.0.code);
            }
        });
    }
    Ok(())
}

/// Notes which files a post, or a comment of it that isn't copied, shows.
pub async fn show(app: &App, db: &mut PgConnection, source: &str, post: Uuid, files: &[&File], passing: bool) -> Result<()> {
    if passing {
        let hashes: Vec<&str> = files.iter().map(|file| file.hash()).collect();
        sqlx::query("delete from post_media where post = $1 and passing and hash = any($2)").bind(post).bind(hashes).execute(&mut *db).await?;
    } else {
        sqlx::query("delete from post_media where post = $1 and not passing").bind(post).execute(&mut *db).await?;
    }
    for file in files {
        if note(app, db, source, file).await? {
            sqlx::query("insert into post_media (post, hash, embed, passing) values ($1, $2, false, $3)").bind(post).bind(file.hash()).bind(passing).execute(&mut *db).await?;
        }
    }
    Ok(())
}
