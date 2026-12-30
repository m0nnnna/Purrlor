//! What a server's admin decides about signing in.
use axum::{Json, extract::{Path, State}, http::StatusCode};
use purrlor_protocol::{Code, Id};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, types::Uuid};

use super::{sessions::Admin, sign_in::plain_name};
use crate::{App, error::Result, hub::Stop, log::Write};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum For {
    Nobody,
    Admins,
    Everyone,
}

#[derive(Serialize, Deserialize)]
pub struct Settings {
    second_step_for: For,
}

pub async fn requires_second(app: &App, admin: bool) -> Result<bool> {
    let who: String = sqlx::query_scalar("select second_step_for from settings").fetch_one(&app.db).await?;
    Ok(who == "everyone" || who == "admins" && admin)
}

pub async fn settings(State(app): State<App>, Admin(_): Admin) -> Result<Json<Settings>> {
    let who: String = sqlx::query_scalar("select second_step_for from settings").fetch_one(&app.db).await?;
    Ok(Json(Settings { second_step_for: match who.as_str() { "everyone" => For::Everyone, "admins" => For::Admins, _ => For::Nobody } }))
}

pub async fn change_settings(State(app): State<App>, Admin(who): Admin, Json(new): Json<Settings>) -> Result<StatusCode> {
    // An admin who has none would lock themselves out of undoing this.
    if new.second_step_for != For::Nobody && !who.has_second {
        return Err(Code::NeedsSecond.into());
    }
    let (text, action) = match new.second_step_for {
        For::Nobody => ("nobody", "second step required for nobody"),
        For::Admins => ("admins", "second step required for admins"),
        For::Everyone => ("everyone", "second step required for everyone"),
    };
    let mut tx = app.db.begin().await?;
    sqlx::query("update settings set second_step_for = $1").bind(text).execute(&mut *tx).await?;
    sqlx::query("insert into server_audit (by, action) values ($1, $2)").bind(who.account.0).bind(action).execute(&mut *tx).await?;
    let without: Vec<Uuid> = sqlx::query_scalar(
        "select id from accounts a where server is null and ($1 = 'everyone' or $1 = 'admins' and admin)
            and not exists (select from passkeys where account = a.id) and not exists (select from authenticators where account = a.id)",
    ).bind(text).fetch_all(&mut *tx).await?;
    tx.commit().await?;
    // They come straight back and are told what to do.
    app.hub.stop(Stop::SignedOut, |account, _| without.contains(&account.0));
    Ok(StatusCode::NO_CONTENT)
}

/// For someone who lost them all. Signs them out everywhere; their password still works.
pub async fn remove_second_steps(State(app): State<App>, Admin(who): Admin, Path(name): Path<String>) -> Result<StatusCode> {
    let account: Option<Uuid> = sqlx::query_scalar("select id from accounts where name = $1 and server is null").bind(plain_name(&app, &name)).fetch_optional(&app.db).await?;
    drop_second(&app, Id(account.ok_or(Code::NotFound)?), Some(who.account), &who.name, "").await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Also from the command line, where there is no admin's account to name: then `called` is their own name.
pub(crate) async fn drop_second(app: &App, account: Id, by: Option<Id>, called: &str, reason: &str) -> Result<()> {
    let mut write = Write::begin(&app.db).await?;
    sqlx::query("delete from passkeys where account = $1").bind(account.0).execute(write.db()).await?;
    sqlx::query("delete from authenticators where account = $1").bind(account.0).execute(write.db()).await?;
    sqlx::query("delete from recovery_codes where account = $1").bind(account.0).execute(write.db()).await?;
    sqlx::query("insert into server_audit (by, action, about, reason) values ($1, 'second steps removed', $2, $3)").bind(by.map(|by| by.0)).bind(account.0).bind(reason).execute(write.db()).await?;
    super::tell(&mut write, account, called, None, "second.removed").await?;
    sqlx::query("delete from sessions where account = $1").bind(account.0).execute(write.db()).await?;
    write.commit(app).await?;
    app.hub.stop(Stop::SignedOut, |whose, _| whose == account);
    Ok(())
}

/// Run from the server's command line: makes someone an admin, or no longer one. False if there is no such account.
pub async fn make_admin(pool: &PgPool, name: &str, admin: bool) -> sqlx::Result<bool> {
    let name = name.trim().trim_start_matches('@').to_lowercase();
    Ok(sqlx::query("update accounts set admin = $2 where name = $1 and server is null").bind(name).bind(admin).execute(pool).await?.rows_affected() == 1)
}
