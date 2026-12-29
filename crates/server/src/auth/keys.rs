//! The two changes to an account's keys for DMs that someone at a forgotten screen must not make: a new
//! recovery key, and starting over.
use axum::{Json, extract::State, http::StatusCode};
use purrlor_protocol::{AccountKeys, ByteBuf, Change, Code, LogId};
use serde::Deserialize;

use super::{sessions::SignedIn, tell};
use crate::{App, actions, error::Result, log::Write};

#[derive(Deserialize)]
pub struct Backup {
    /// The account's secret, locked with the recovery key.
    sealed: ByteBuf,
    /// Whose it is, so that a tab that is behind doesn't lock up an old one.
    identity: ByteBuf,
}

pub async fn backup(State(app): State<App>, SignedIn(who): SignedIn, Json(body): Json<Backup>) -> Result<StatusCode> {
    who.must_be_confirmed()?;
    if body.sealed.is_empty() || body.sealed.len() > 1000 {
        return Err(Code::BadRequest.into());
    }
    let mut write = Write::begin(&app.db).await?;
    let mine = LogId::Account(who.account);
    write.lock(mine).await?;
    let set = sqlx::query("update account_keys set backup = $2 where account = $1 and identity = $3").bind(who.account.0).bind(&body.sealed[..]).bind(&body.identity[..]).execute(write.db()).await?;
    if set.rows_affected() == 0 {
        return Err(Code::Conflict.into());
    }
    tell(&mut write, who.account, &who.name, Some(who.session), "keys.backup").await?;
    write.add(mine, &who.name, None, |_| Change::KeysChanged {}).await?;
    write.commit(&app).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// For someone who has lost every device and the recovery key. What was written before stays unreadable.
pub async fn start_over(State(app): State<App>, SignedIn(who): SignedIn, Json(keys): Json<AccountKeys>) -> Result<StatusCode> {
    who.must_be_confirmed()?;
    if keys.account != who.account {
        return Err(Code::BadRequest.into());
    }
    let mut write = Write::begin(&app.db).await?;
    let mine = LogId::Account(who.account);
    write.lock(mine).await?;
    // The devices go too: what says they are this person's was signed with the old key.
    for table in ["account_keys", "device_asks"] {
        sqlx::query(sqlx::AssertSqlSafe(format!("delete from {table} where account = $1"))).bind(who.account.0).execute(write.db()).await?;
    }
    actions::store_keys(&mut write, &keys).await?;
    tell(&mut write, who.account, &who.name, Some(who.session), "keys.new").await?;
    write.add(mine, &who.name, None, |_| Change::KeysChanged {}).await?;
    write.commit(&app).await?;
    Ok(StatusCode::NO_CONTENT)
}
