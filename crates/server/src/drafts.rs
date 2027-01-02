//! The page someone is building and hasn't shown yet, kept here so that it is there on every device and after the app
//! was closed. `docs/protocol.md`, "Pages".
use axum::{Json, extract::State, http::StatusCode};
use purrlor_protocol::{Code, Id, PageBlock, PageDraft, PageStyle, decode, encode};
use sqlx::PgConnection;

use crate::{App, auth::sessions::SignedIn, error::Result, log::now, media, pages, posts::Opens};

/// The hashes of the files a draft shows.
fn files_of(draft: &PageDraft) -> Vec<String> {
    let mut all: Vec<String> = draft.page.files().chain(draft.style.as_deref().and_then(PageStyle::picture)).map(|file| file.hash().to_owned()).collect();
    all.sort_unstable();
    all.dedup();
    all
}

/// Puts a draft in place of any other. Of its files, those that its owner can see are kept for it: what else it names
/// is refused once the page is to be shown.
pub async fn keep(app: &App, db: &mut PgConnection, account: Id, draft: &PageDraft) -> Result<Vec<String>> {
    let hashes = files_of(draft);
    let gone: Vec<String> = sqlx::query_scalar("delete from draft_media where account = $1 and hash <> all($2) returning hash").bind(account.0).bind(&hashes).fetch_all(&mut *db).await?;
    let there: Vec<String> = sqlx::query_scalar("select hash from draft_media where account = $1").bind(account.0).fetch_all(&mut *db).await?;
    let mut sight = media::Sight::new(account);
    for hash in hashes.iter().filter(|hash| !there.contains(hash)) {
        if sight.find(app, db, hash).await?.is_some() {
            sqlx::query("insert into draft_media (account, hash) values ($1, $2) on conflict do nothing").bind(account.0).bind(hash).execute(&mut *db).await?;
        }
    }
    let kept = PageDraft { files: Default::default(), ..draft.clone() };
    sqlx::query("insert into page_drafts (account, draft, at) values ($1, $2, $3) on conflict (account) do update set draft = $2, at = $3").bind(account.0).bind(encode(&kept)).bind(draft.at).execute(db).await?;
    Ok(gone)
}

/// Nothing if there is none.
pub async fn read(State(app): State<App>, SignedIn(who): SignedIn) -> Result<Json<Option<PageDraft>>> {
    let bytes: Option<Vec<u8>> = sqlx::query_scalar("select draft from page_drafts where account = $1").bind(who.account.0).fetch_optional(&app.db).await?;
    let Some(mut draft) = bytes.and_then(|bytes| decode::<PageDraft>(&bytes).ok()) else { return Ok(Json(None)) };
    pages::fill(&app, &mut *app.db.acquire().await?, who.account, Some(who.account), &mut draft.page).await?;
    let mut opens = Opens::new(&app, who.account);
    opens.files(draft.page.files().chain(draft.style.as_deref().and_then(PageStyle::picture)));
    for block in &draft.page.0 {
        match block {
            PageBlock::Friends { people, .. } => people.iter().for_each(|person| opens.person(person)),
            PageBlock::Commissions { jobs, .. } => jobs.iter().filter_map(|job| job.client.as_ref()).for_each(|person| opens.person(person)),
            _ => {}
        }
    }
    draft.files = opens.done();
    Ok(Json(Some(draft)))
}

/// It needn't be right yet: that is asked of it once it is to be shown. Answers when that was.
pub async fn write(State(app): State<App>, SignedIn(who): SignedIn, Json(mut draft): Json<PageDraft>) -> Result<Json<i64>> {
    draft.at = now();
    draft.files = Default::default();
    if encode(&draft).len() > pages::PAGE {
        return Err(Code::TooLarge.into());
    }
    let gone = {
        // Files that nothing refers to yet aren't cleared out meanwhile.
        let _keeping = app.files.keeping.read().await;
        let mut tx = app.db.begin().await?;
        // One after another, or two devices at once would leave the files of both.
        sqlx::query("select from accounts where id = $1 for no key update").bind(who.account.0).execute(&mut *tx).await?;
        let gone = keep(&app, &mut tx, who.account, &draft).await?;
        tx.commit().await?;
        gone
    };
    media::sweep(&app, &gone).await?;
    Ok(Json(draft.at))
}

pub async fn drop(State(app): State<App>, SignedIn(who): SignedIn) -> Result<StatusCode> {
    let mut tx = app.db.begin().await?;
    sqlx::query("delete from page_drafts where account = $1").bind(who.account.0).execute(&mut *tx).await?;
    let gone: Vec<String> = sqlx::query_scalar("delete from draft_media where account = $1 returning hash").bind(who.account.0).fetch_all(&mut *tx).await?;
    tx.commit().await?;
    media::sweep(&app, &gone).await?;
    Ok(StatusCode::NO_CONTENT)
}
