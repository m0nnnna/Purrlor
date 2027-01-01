//! What someone does with all that is theirs: download it, or close the account. `docs/protocol.md`, "One's own data".
use std::{collections::BTreeMap, io};

use axum::{
    Json,
    body::{Body, Bytes},
    extract::{Path, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use crc32fast::Hasher;
use purrlor_protocol::{Action, Code, File, Id, Page, PageDraft, PageStyle, Poll, decode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::types::Uuid;
use tokio::{io::AsyncReadExt, sync::mpsc};

use crate::{App, actions::{Stored, list}, admin, auth::{Ticket, sessions::{self, AnySession}}, error::{Error, Result}, live, peers::{self, Route}, takedown};

/// Downloads of one person: one every ten minutes, and three at once.
const DOWNLOADS: (f64, f64) = (1.0 / 600.0, 3.0);
/// How much of a file is read at once.
const PIECE: usize = 256 * 1024;

const README: &str = "Your data from Purrlor

account.json      your account, your profile and page, your devices, whom you follow and block, and your Spaces
posts.json        your posts, stories and videos
comments.json     what you wrote on posts and in guestbooks
messages/         what you wrote in the channels of Spaces, one file for each channel
from-before.json  what was kept from the server before this one, if there is any
media/            the files you sent, if you asked for them. The other files say which is which
missing.txt       files that couldn't be put in, if there are any

All times are milliseconds since 1970, in UTC. What others wrote is theirs, and isn't in here. Neither are your
direct messages: they are encrypted, and only your own devices can read them. Purrlor saves those apart.
";

#[derive(Deserialize)]
pub struct Asked {
    #[serde(default)]
    files: bool,
}

/// An address that gives it once, soon.
pub async fn ask(State(app): State<App>, AnySession(who): AnySession, Json(asked): Json<Asked>) -> Result<Json<Value>> {
    who.must_be_confirmed()?;
    app.buckets.take(format!("data {}", who.account), DOWNLOADS)?;
    let ticket = app.tickets.issue(Ticket::Data(who.account, asked.files));
    Ok(Json(json!({ "path": format!("/api/v1/auth/data/{ticket}") })))
}

/// The ZIP file, made while it is downloaded.
pub async fn give(State(app): State<App>, Path(ticket): Path<String>) -> Result<Response> {
    let Ticket::Data(account, files) = app.tickets.see(&ticket)? else { return Err(Code::NotFound.into()) };
    app.tickets.take(&ticket)?;
    let (out, pieces) = mpsc::channel(4);
    tokio::spawn(async move {
        let failed = out.clone();
        if let Err(error) = write(&app, account, files, Zip::new(out)).await {
            tracing::warn!("someone's data: {:?}", error.0);
            // So that it isn't taken for whole.
            let _ = failed.send(Err(io::Error::other("it broke off"))).await;
        }
    });
    let body = Body::from_stream(futures_util::stream::unfold(pieces, async |mut pieces: mpsc::Receiver<io::Result<Bytes>>| pieces.recv().await.map(|piece| (piece, pieces))));
    let headers = [
        (header::CONTENT_TYPE, "application/zip"),
        (header::CONTENT_DISPOSITION, "attachment; filename=\"purrlor-data.zip\""),
        (header::CACHE_CONTROL, "no-store"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    ];
    Ok((headers, body).into_response())
}

/// The files that something of theirs names, by hash, and what they are called in the ZIP file.
#[derive(Default)]
struct Named(BTreeMap<String, String>);

impl Named {
    fn see(&mut self, files: Vec<File>) -> Value {
        files.into_iter().map(|file| {
            let path = self.name(file.hash(), &file.kind);
            json!({ "name": file.name, "type": file.kind, "size": file.size, "file": path })
        }).collect()
    }

    fn name(&mut self, hash: &str, kind: &str) -> String {
        let end = match kind {
            "image/jpeg" => "jpg",
            "audio/mpeg" => "mp3",
            "video/quicktime" => "mov",
            "text/plain" => "txt",
            other => other.rsplit('/').next().filter(|end| end.len() <= 5 && end.bytes().all(|c| c.is_ascii_alphanumeric())).unwrap_or("bin"),
        };
        self.0.entry(hash.to_owned()).or_insert_with(|| format!("media/{}.{end}", &hash[..hash.len().min(24)])).clone()
    }
}

fn read<T: serde::de::DeserializeOwned + Serialize>(bytes: Option<Vec<u8>>) -> Value {
    bytes.and_then(|bytes| decode::<T>(&bytes).ok()).and_then(|value| serde_json::to_value(value).ok()).unwrap_or(Value::Null)
}

async fn write(app: &App, account: Id, with_files: bool, mut zip: Zip) -> Result<()> {
    let (me, name, mut named) = (account.0, app.who_is(&app.db, account).await?, Named::default());
    zip.add("README.txt", README.as_bytes()).await?;
    zip.json("account.json", &about(app, me, &name, &mut named).await?).await?;
    zip.json("posts.json", &posts(app, me, &mut named).await?).await?;
    zip.json("comments.json", &comments(app, me, &mut named).await?).await?;

    type Place = (Uuid, String, String);
    let places: Vec<Place> = sqlx::query_as(
        "select c.id, c.name, s.name from channels c join spaces s on s.id = c.space where s.dm is null and exists (select from messages m where m.channel = c.id and m.by = $1) order by s.name, s.id, c.position, c.id",
    ).bind(&name).fetch_all(&app.db).await?;
    for (channel, called, space) in places {
        let rows: Vec<Stored> = sqlx::query_as("select * from messages where channel = $1 and by = $2 and not deleted order by n").bind(channel).bind(&name).fetch_all(&app.db).await?;
        let said: Vec<Value> = rows.into_iter().map(|row| {
            let message = purrlor_protocol::Message::from(row);
            let poll = message.marks.poll.as_ref().map(|Poll { options, .. }| options);
            json!({ "id": message.id, "at": message.at, "text": message.text, "edited": message.edited, "reply_to": message.reply, "thread": message.thread, "poll": poll, "files": named.see(message.files) })
        }).collect();
        if !said.is_empty() {
            let tail = channel.simple().to_string();
            let path = format!("messages/{} - {} ({}).json", plain(&space), plain(&called), &tail[tail.len() - 6..]);
            zip.json(&path, &json!({ "space": space, "channel": called, "messages": said })).await?;
        }
    }

    let before: Vec<(String, Value)> = sqlx::query_as("select what, data from old_data where account = $1 order by id").bind(me).fetch_all(&app.db).await?;
    if !before.is_empty() {
        let before: Vec<Value> = before.into_iter().map(|(what, data)| json!({ "what": what, "data": data })).collect();
        zip.json("from-before.json", &before).await?;
    }
    if with_files {
        let mut missing = String::new();
        for (hash, path) in named.0 {
            if takedown::is_down(&app.db, &hash).await? || !zip.file(&path, &app.files.path(&hash)).await? {
                missing += &format!("{path}\n");
            }
        }
        if !missing.is_empty() {
            zip.add("missing.txt", missing.as_bytes()).await?;
        }
    }
    zip.finish().await
}

async fn about(app: &App, me: Uuid, name: &str, named: &mut Named) -> Result<Value> {
    let (made, admin, public, email): (i64, bool, bool, Option<String>) = sqlx::query_as("select (extract(epoch from created_at) * 1000)::bigint, admin, public_page, email from accounts where id = $1").bind(me).fetch_one(&app.db).await?;
    type Row = (String, String, String, Option<String>, Option<Vec<u8>>, Option<Vec<u8>>, Option<Vec<u8>>);
    let profile: Option<Row> = sqlx::query_as("select display, bio, color, avatar, banner, page, style from profiles where account = $1").bind(me).fetch_optional(&app.db).await?;
    let hashes: Vec<(String, String)> = sqlx::query_as("select m.hash, m.type from profile_media p join media m on m.hash = p.hash where p.account = $1 union select m.hash, m.type from profiles p join media m on m.hash = p.avatar where p.account = $1 union select m.hash, m.type from draft_media p join media m on m.hash = p.hash where p.account = $1 union select m.hash, m.type from feed_pictures p join media m on m.hash = p.hash where p.account = $1").bind(me).fetch_all(&app.db).await?;
    let pictures: BTreeMap<String, String> = hashes.into_iter().map(|(hash, kind)| { let path = named.name(&hash, &kind); (hash, path) }).collect();
    let profile = profile.map(|(display, bio, color, avatar, banner, page, style)| json!({
        "display": display, "bio": bio, "color": color, "picture": avatar.and_then(|hash| pictures.get(&hash)), "banner": read::<File>(banner),
        "page": read::<Page>(page), "style": read::<PageStyle>(style), "files": pictures,
    }));
    let draft: Option<Vec<u8>> = sqlx::query_scalar("select draft from page_drafts where account = $1").bind(me).fetch_optional(&app.db).await?;
    let devices: Vec<(String, i64, i64)> = sqlx::query_as("select case when name = '' then app else name || ' (' || app || ')' end, (extract(epoch from created_at) * 1000)::bigint, (extract(epoch from used_at) * 1000)::bigint from sessions where account = $1 order by created_at").bind(me).fetch_all(&app.db).await?;
    let names = async |sql: &'static str| -> Result<Vec<String>> {
        let found: Vec<String> = sqlx::query_scalar(sql).bind(me).fetch_all(&app.db).await?;
        Ok(found.into_iter().map(|name| app.full_name(&name)).collect())
    };
    let status: Option<(String, String, String, bool)> = sqlx::query_as("select state, text, typing, receipts from statuses where account = $1").bind(me).fetch_optional(&app.db).await?;
    let status = status.map(|(state, text, typing, receipts)| json!({ "state": state, "text": text, "typing": typing, "receipts": receipts }));
    let saved: Vec<(Uuid, Uuid, Uuid, i64)> = sqlx::query_as("select message, space, channel, at from saved where account = $1 order by at").bind(me).fetch_all(&app.db).await?;
    let shared: Vec<(String, String, String)> = sqlx::query_as("select e.name, e.media, m.type from server_emotes e join media m on m.hash = e.media where e.account = $1 order by e.name").bind(me).fetch_all(&app.db).await?;
    let bugs: Vec<(i64, String, String)> = sqlx::query_as("select at, project, text from bug_reports where account = $1 order by at").bind(me).fetch_all(&app.db).await?;
    let reminders = crate::calendar::reminders(&mut *app.db.acquire().await?, Id(me)).await?;
    let coming: Vec<(String, String, i64, bool)> = sqlx::query_as("select c.title, s.name, c.start_at, a.going from calendar_answers a join calendar c on c.id = a.event join spaces s on s.id = c.space where a.account = $1 order by c.start_at").bind(me).fetch_all(&app.db).await?;
    let spaces: Vec<(Uuid, String, bool, String)> = sqlx::query_as("select s.id, s.name, s.owner = $1, m.nick from members m join spaces s on s.id = m.space where m.account = $1 and s.dm is null order by s.name").bind(me).fetch_all(&app.db).await?;
    Ok(json!({
        "name": name, "id": Id(me), "made": made, "email": email, "admin": admin, "public_page": public, "profile": profile, "page_draft": read::<PageDraft>(draft), "status": status,
        "devices": devices.into_iter().map(|(app, made, used)| json!({ "app": app, "made": made, "used": used })).collect::<Vec<_>>(),
        "passkeys": sqlx::query_scalar::<_, String>("select name from passkeys where account = $1 order by created_at").bind(me).fetch_all(&app.db).await?,
        "follows": names("select a.name from follows f join accounts a on a.id = f.person where f.account = $1 order by a.name").await?,
        "blocks": names("select a.name from blocks b join accounts a on a.id = b.blocked where b.account = $1 order by a.name").await?,
        "saved_messages": saved.into_iter().map(|(message, space, channel, at)| json!({ "message": Id(message), "space": Id(space), "channel": Id(channel), "saved": at })).collect::<Vec<_>>(),
        "reminders": reminders,
        "notifications": crate::notify::hearing(&mut *app.db.acquire().await?, Id(me)).await?,
        "shared_emotes": shared.into_iter().map(|(name, hash, kind)| json!({ "name": name, "file": named.name(&hash, &kind) })).collect::<Vec<_>>(),
        "badges": sqlx::query_scalar::<_, String>("select b.text from badge_given g join badges b on b.id = g.badge where g.account = $1 order by g.place").bind(me).fetch_all(&app.db).await?,
        "bug_reports": bugs.into_iter().map(|(at, project, text)| json!({ "at": at, "project": project, "text": text })).collect::<Vec<_>>(),
        "events": coming.into_iter().map(|(title, space, start, going)| json!({ "title": title, "space": space, "starts": start, "answer": if going { "going" } else { "interested" } })).collect::<Vec<_>>(),
        "spaces": spaces.into_iter().map(|(id, name, owner, nick)| json!({ "id": Id(id), "name": name, "owner": owner, "nickname": nick })).collect::<Vec<_>>(),
    }))
}

async fn posts(app: &App, me: Uuid, named: &mut Named) -> Result<Value> {
    type Row = (Uuid, i64, String, Option<String>, String, bool, Option<Vec<u8>>, Option<Uuid>, Option<Uuid>, Option<String>, bool, String, i64);
    let rows: Vec<Row> = sqlx::query_as("select p.id, p.at, p.audience, s.name, p.text, p.edited, p.files, p.original, p.of_comment, p.title, p.nsfw, p.warning, p.likes from posts p left join spaces s on s.id = p.space where p.account = $1 order by p.n").bind(me).fetch_all(&app.db).await?;
    let posts: Vec<Value> = rows.into_iter().map(|(id, at, audience, space, text, edited, files, repost, comment, title, nsfw, warning, likes)| json!({
        "id": Id(id), "at": at, "for": audience, "space": space, "title": title, "text": text, "edited": edited, "repost_of": repost.map(Id), "repost_of_comment": comment.map(Id), "nsfw": nsfw, "warning": warning, "likes": likes, "files": named.see(list(files)),
    })).collect();
    let stories: Vec<(Uuid, i64, String, Option<Vec<u8>>)> = sqlx::query_as("select id, at, text, file from stories where account = $1 order by at").bind(me).fetch_all(&app.db).await?;
    let stories: Vec<Value> = stories.into_iter().map(|(id, at, text, file)| {
        let file: Vec<File> = file.and_then(|bytes| decode(&bytes).ok()).into_iter().collect();
        json!({ "id": Id(id), "at": at, "text": text, "files": named.see(file) })
    }).collect();
    Ok(json!({ "posts": posts, "stories": stories }))
}

async fn comments(app: &App, me: Uuid, named: &mut Named) -> Result<Value> {
    type Row = (Uuid, Uuid, i64, String, bool, Option<Uuid>, Option<Vec<u8>>);
    let rows: Vec<Row> = sqlx::query_as("select id, post, at, text, edited, reply, files from comments where account = $1 order by at, id").bind(me).fetch_all(&app.db).await?;
    let comments: Vec<Value> = rows.into_iter().map(|(id, post, at, text, edited, reply, files)| json!({ "id": Id(id), "post": Id(post), "at": at, "text": text, "edited": edited, "answers": reply.map(Id), "files": named.see(list(files)) })).collect();
    let signed: Vec<(String, i64, String)> = sqlx::query_as("select a.name, g.at, g.text from guestbook g join accounts a on a.id = g.account where g.by = $1 order by g.at").bind(me).fetch_all(&app.db).await?;
    let signed: Vec<Value> = signed.into_iter().map(|(name, at, text)| json!({ "page_of": app.full_name(&name), "at": at, "text": text })).collect();
    Ok(json!({ "comments": comments, "guestbooks": signed }))
}

/// A name that is fine as a file's anywhere.
fn plain(name: &str) -> String {
    let name: String = name.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '_' } else { c }).take(60).collect();
    name.trim_matches(|c: char| c == '.' || c.is_whitespace()).to_owned()
}

#[derive(Deserialize)]
pub struct Close {
    /// Deletes everything they posted too.
    #[serde(default)]
    posts: bool,
}

/// Closes one's own account for good. Nothing is closed if the posts can't be deleted first.
pub async fn close(State(app): State<App>, AnySession(who): AnySession, Json(asked): Json<Close>) -> Result<Response> {
    who.must_be_confirmed()?;
    // Nobody could look after the server then.
    if who.admin && !sqlx::query_scalar::<_, bool>("select exists (select from accounts where admin and gone is null and id <> $1)").bind(who.account.0).fetch_one(&app.db).await? {
        return Err(Code::Conflict.into());
    }
    if asked.posts {
        let posts: Vec<Uuid> = sqlx::query_scalar("select id from posts where account = $1 order by n desc").bind(who.account.0).fetch_all(&app.db).await?;
        for post in posts {
            let delete = Action::PostDelete { post: Id(post) };
            // In a Space of another server it is that one's to delete. If it is away, it is told once it is back.
            match peers::route(&app, &who, &delete).await? {
                Route::Here | Route::Unknown => crate::actions::unhurried(&app, &who, delete).await?,
                Route::There(_) | Route::Lost => live::elsewhere(&app, &who, delete).await?,
            };
        }
        let stories: Vec<Uuid> = sqlx::query_scalar("select id from stories where account = $1").bind(who.account.0).fetch_all(&app.db).await?;
        for story in stories {
            crate::actions::unhurried(&app, &who, Action::StoryDelete { story: Id(story) }).await?;
        }
    }
    admin::one(&app, Some(who.account), "deactivate", who.account, "", "by themselves").await?;
    Ok(([(header::SET_COOKIE, sessions::cookie(&app, "", 0))], StatusCode::NO_CONTENT).into_response())
}

/// A ZIP file that is written from front to back. What is in it is stored as it is: pictures don't get smaller.
struct Zip {
    out: mpsc::Sender<io::Result<Bytes>>,
    at: u64,
    /// The list at its end, and how many are in it.
    list: Vec<u8>,
    count: u64,
}

/// What a number of 32 bits is when the real one is elsewhere, in 64.
const BIG: u64 = u32::MAX as u64;

fn low(n: u64) -> [u8; 4] {
    (n.min(BIG) as u32).to_le_bytes()
}

impl Zip {
    fn new(out: mpsc::Sender<io::Result<Bytes>>) -> Self {
        Self { out, at: 0, list: Vec::new(), count: 0 }
    }

    async fn put(&mut self, bytes: Vec<u8>) -> Result<()> {
        self.at += bytes.len() as u64;
        self.out.send(Ok(bytes.into())).await.map_err(|_| Error::ours("they hung up"))
    }

    async fn begin(&mut self, name: &str, size: u64, sum: u32) -> Result<()> {
        // Names are UTF-8, nothing is compressed, and everything is of 1 January 1980.
        let big = size >= BIG;
        let version: u16 = if big || self.at >= BIG { 45 } else { 20 };
        let mut same = Vec::new();
        for part in [version, 1 << 11, 0, 0, 0x21] {
            same.extend(part.to_le_bytes());
        }
        same.extend(sum.to_le_bytes());
        same.extend([low(size), low(size)].concat());
        same.extend((name.len() as u16).to_le_bytes());

        let sizes = if big { [size, size].map(u64::to_le_bytes).concat() } else { Vec::new() };
        let mut more = sizes.clone();
        if self.at >= BIG {
            more.extend(self.at.to_le_bytes());
        }
        let extra = |parts: &[u8]| if parts.is_empty() { Vec::new() } else { [&1_u16.to_le_bytes()[..], &(parts.len() as u16).to_le_bytes(), parts].concat() };
        let (here, there) = (extra(&sizes), extra(&more));
        self.list.extend([&b"PK\x01\x02"[..], &version.to_le_bytes(), &same, &(there.len() as u16).to_le_bytes(), &[0; 10], &low(self.at), name.as_bytes(), &there].concat());
        self.count += 1;
        self.put([&b"PK\x03\x04"[..], &same, &(here.len() as u16).to_le_bytes(), name.as_bytes(), &here].concat()).await
    }

    async fn add(&mut self, name: &str, bytes: &[u8]) -> Result<()> {
        self.begin(name, bytes.len() as u64, crc32fast::hash(bytes)).await?;
        self.put(bytes.to_vec()).await
    }

    async fn json(&mut self, name: &str, what: &impl Serialize) -> Result<()> {
        self.add(name, &serde_json::to_vec_pretty(what).map_err(Error::ours)?).await
    }

    /// False if it isn't there. It is read twice, since what comes first says what it adds up to.
    async fn file(&mut self, name: &str, path: &std::path::Path) -> Result<bool> {
        let Ok(mut file) = tokio::fs::File::open(path).await else { return Ok(false) };
        let (mut sum, mut size, mut piece) = (Hasher::new(), 0, vec![0; PIECE]);
        loop {
            match file.read(&mut piece).await.map_err(Error::ours)? {
                0 => break,
                read => {
                    sum.update(&piece[..read]);
                    size += read as u64;
                }
            }
        }
        self.begin(name, size, sum.finalize()).await?;
        // It stays open, and so stays whole, even if it is deleted meanwhile.
        tokio::io::AsyncSeekExt::rewind(&mut file).await.map_err(Error::ours)?;
        loop {
            match file.read(&mut piece).await.map_err(Error::ours)? {
                0 => return Ok(true),
                read => self.put(piece[..read].to_vec()).await?,
            }
        }
    }

    async fn finish(mut self) -> Result<()> {
        let (start, size, count) = (self.at, self.list.len() as u64, self.count);
        let mut end = std::mem::take(&mut self.list);
        if start >= BIG || count >= 0xffff {
            let at = start + size;
            end.extend(b"PK\x06\x06");
            end.extend(44_u64.to_le_bytes());
            end.extend([45_u16.to_le_bytes(), 45_u16.to_le_bytes()].concat());
            end.extend([0; 8]);
            end.extend([count, count, size, start].map(u64::to_le_bytes).concat());
            end.extend(b"PK\x06\x07\0\0\0\0");
            end.extend(at.to_le_bytes());
            end.extend(1_u32.to_le_bytes());
        }
        let few = (count.min(0xffff) as u16).to_le_bytes();
        end.extend([&b"PK\x05\x06\0\0\0\0"[..], &few, &few, &low(size), &low(start), &[0, 0]].concat());
        self.put(end).await
    }
}
