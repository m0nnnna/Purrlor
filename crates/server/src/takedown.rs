//! Files that an admin takes away from everyone: whatever shows one shows nothing, here and for servers that ask
//! for it, and it can't be uploaded again. Its bytes stay until an admin has them deleted, so a mistake can be
//! undone. `docs/server.md`.
use axum::{Json, extract::{Path, State}, http::StatusCode};
use purrlor_protocol::{Code, Id, Page, PageBlock, is_hash};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgExecutor, PgPool};
use tokio::fs;

use crate::{App, admin, auth::sessions::{Admin, Overseer}, error::{Error, Result}, log::now};

/// Whether nobody is to be given this file.
pub async fn is_down(db: impl PgExecutor<'_>, hash: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar("select exists (select from taken_down where hash = $1)").bind(hash).fetch_one(db).await
}

/// The file that an address or a file's name is about: both have its hash in them.
pub fn named(text: &str) -> Option<String> {
    text.split(|c: char| !c.is_ascii_alphanumeric()).find(|word| is_hash(word)).map(str::to_owned)
}

#[derive(FromRow, Serialize, Debug)]
pub struct Down {
    pub hash: String,
    pub at: i64,
    /// None for the command line.
    pub by: Option<String>,
    pub reason: String,
    pub deleted: bool,
    pub size: Option<i64>,
}

pub async fn all(db: &PgPool) -> sqlx::Result<Vec<Down>> {
    sqlx::query_as("select t.hash, t.at, a.name as by, t.reason, t.deleted, m.size from taken_down t left join accounts a on a.id = t.by left join media m on m.hash = t.hash order by t.at desc, t.hash").fetch_all(db).await
}

/// Takes them down, and says how many weren't yet. They are gone from the next request on.
pub async fn take(db: &PgPool, by: Option<Id>, hashes: &[String], about: Option<Id>, reason: &str) -> sqlx::Result<usize> {
    let new: Vec<String> = sqlx::query_scalar("insert into taken_down (hash, at, by, reason) select distinct hash, $2::bigint, $3::uuid, $4 from unnest($1::text[]) as hash on conflict do nothing returning hash")
        .bind(hashes).bind(now()).bind(by.map(|by| by.0)).bind(reason).fetch_all(db).await?;
    match &new[..] {
        [] => {}
        [one] => admin::note(db, by, &format!("file taken down: {one}"), about, reason).await?,
        many => admin::note(db, by, &format!("{} files taken down", many.len()), about, reason).await?,
    }
    Ok(new.len())
}

/// What came of giving one back.
#[derive(Debug, PartialEq)]
pub enum Back {
    Shown,
    /// It may be uploaded again, but what it was is gone.
    Deleted,
    WasntDown,
}

pub async fn give_back(db: &PgPool, by: Option<Id>, hash: &str, reason: &str) -> sqlx::Result<Back> {
    let deleted: Option<bool> = sqlx::query_scalar("delete from taken_down where hash = $1 returning deleted").bind(hash).fetch_optional(db).await?;
    let Some(deleted) = deleted else { return Ok(Back::WasntDown) };
    admin::note(db, by, &format!("file given back: {hash}"), None, reason).await?;
    Ok(if deleted { Back::Deleted } else { Back::Shown })
}

/// What someone shows to everyone: on their page, in posts for everyone, and on their streams.
pub async fn of(db: &PgPool, account: Id) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar(
        "select hash from profile_media where account = $1 and not members
         union select m.hash from post_media m join posts p on p.id = m.post where p.account = $1 and m.comment is null and p.audience in ('public', 'signed_in')
         union select cover_hash from streams where account = $1 and cover_hash is not null",
    ).bind(account.0).fetch_all(db).await
}

/// The pictures of the albums with this name on someone's page.
pub async fn album(db: &PgPool, account: Id, title: &str) -> Result<Vec<String>> {
    let page: Option<Vec<u8>> = sqlx::query_scalar("select page from profiles where account = $1").bind(account.0).fetch_optional(db).await?.flatten();
    let page: Page = page.map(|page| purrlor_protocol::decode(&page).map_err(Error::ours)).transpose()?.unwrap_or_default();
    let albums = page.0.iter().filter_map(|block| if let PageBlock::Gallery { albums, .. } = block { Some(albums) } else { None }).flatten();
    Ok(albums.filter(|album| album.title.trim().to_lowercase() == title.trim().to_lowercase()).flat_map(|album| &album.pieces).map(|piece| piece.file.hash().to_owned()).collect())
}

/// Deletes the bytes of everything that is down, for good, and says how many files that were.
pub async fn delete(app: &App, by: Option<Id>, reason: &str) -> Result<usize> {
    let _alone = app.files.keeping.write().await;
    let gone: Vec<String> = sqlx::query_scalar("update taken_down set deleted = true where not deleted returning hash").fetch_all(&app.db).await?;
    sqlx::query("update media set here = false, thumb = false where hash = any($1)").bind(&gone).execute(&app.db).await?;
    for hash in &gone {
        for path in [app.files.path(hash), app.files.thumb(hash)] {
            if let Err(error) = fs::remove_file(&path).await && error.kind() != std::io::ErrorKind::NotFound {
                return Err(Error::ours(format!("{}: {error}", path.display())));
            }
        }
    }
    if !gone.is_empty() {
        admin::note(&app.db, by, &format!("{} files that were down deleted for good", gone.len()), None, reason).await?;
    }
    Ok(gone.len())
}

// What an admin does in the app.

#[derive(Deserialize)]
pub struct Ask {
    /// The address of a file, or its hash.
    #[serde(default)]
    file: String,
    /// Or whose files, all or those of one album.
    #[serde(default)]
    person: String,
    #[serde(default)]
    album: String,
    #[serde(default)]
    reason: String,
}

fn words(reason: &str) -> String {
    reason.chars().filter(|letter| !letter.is_control()).take(500).collect()
}

pub async fn list(State(app): State<App>, _: Overseer) -> Result<Json<Value>> {
    Ok(Json(json!({ "files": all(&app.db).await? })))
}

pub async fn add(State(app): State<App>, Admin(who): Admin, Json(ask): Json<Ask>) -> Result<Json<Value>> {
    let (hashes, about) = if ask.person.trim().is_empty() {
        (vec![named(&ask.file).ok_or(Code::BadRequest)?], None)
    } else {
        let account: Option<sqlx::types::Uuid> = sqlx::query_scalar("select id from accounts where name = $1").bind(app.stored_name(ask.person.trim())).fetch_optional(&app.db).await?;
        let account = Id(account.ok_or(Code::NotFound)?);
        let hashes = if ask.album.trim().is_empty() { of(&app.db, account).await? } else { album(&app.db, account, &ask.album).await? };
        (hashes, Some(account))
    };
    if hashes.is_empty() {
        return Err(Code::NotFound.into());
    }
    let taken = take(&app.db, Some(who.account), &hashes, about, &words(&ask.reason)).await?;
    Ok(Json(json!({ "taken": taken })))
}

pub async fn back(State(app): State<App>, Admin(who): Admin, Path(hash): Path<String>) -> Result<StatusCode> {
    match give_back(&app.db, Some(who.account), &hash, "").await? {
        Back::WasntDown => Err(Code::NotFound.into()),
        Back::Shown | Back::Deleted => Ok(StatusCode::NO_CONTENT),
    }
}

pub async fn drop_all(State(app): State<App>, Admin(who): Admin) -> Result<Json<Value>> {
    Ok(Json(json!({ "deleted": delete(&app, Some(who.account), "").await? })))
}

#[cfg(test)]
mod tests {
    use super::named;

    #[test]
    fn files_are_found_in_addresses() {
        let hash = "0a".repeat(32);
        for text in [hash.clone(), format!("purr.example/{hash}"), format!("https://purr.example/media/purr.example/{hash}?a=1&sig=x"), format!(" {hash} ")] {
            assert_eq!(named(&text), Some(hash.clone()), "{text}");
        }
        assert_eq!(named("https://purr.example/p/abc"), None);
    }
}
