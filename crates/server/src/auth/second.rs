//! Authenticator apps and recovery codes.
use axum::{Json, extract::State, http::StatusCode, response::{IntoResponse, Response}};
use data_encoding::BASE32_NOPAD;
use purrlor_protocol::{Code, Id};
use serde::Deserialize;
use serde_json::json;
use sqlx::PgConnection;

use super::{codes, sessions::{AnySession, Who}, tell, tickets::Ticket};
use crate::{App, error::{Error, Result}, log::{Write, now}};

/// What someone can use as their second step. Empty if they have none.
pub async fn steps(app: &App, account: Id) -> Result<Vec<&'static str>> {
    let (totp, passkey, recovery): (bool, bool, bool) = sqlx::query_as(
        "select exists (select from authenticators where account = $1), exists (select from passkeys where account = $1),
            exists (select from recovery_codes where account = $1 and used_at is null)",
    ).bind(account.0).fetch_one(&app.db).await?;
    if !totp && !passkey {
        return Ok(Vec::new());
    }
    Ok([(totp, "totp"), (passkey, "passkey"), (recovery, "recovery")].into_iter().filter_map(|(has, name)| has.then_some(name)).collect())
}

/// Checks an authenticator or recovery code and uses it up. Wrong ones slow the account down wherever they
/// come from: six digits could be guessed from enough addresses, and only someone with the password gets
/// this far. A passkey still works meanwhile. True if it was a recovery code, which the person is to be told of
/// with [`recovery_used`].
pub async fn check(app: &App, account: Id, code: &str) -> Result<bool> {
    let guesser = format!("second {account}");
    app.guesses.guess(&guesser)?;
    let sealed: Option<Vec<u8>> = sqlx::query_scalar("select secret from authenticators where account = $1").bind(account.0).fetch_optional(&app.db).await?;
    let (mut right, mut recovery) = (false, false);
    if let Some(sealed) = sealed {
        let secret = codes::unseal(&app.config.secret, &sealed).ok_or_else(|| Error::ours("an authenticator secret doesn't open: is this the server's key?"))?;
        if let Some(step) = codes::step_of(&secret, code, now() / 1000) {
            let used = sqlx::query("update authenticators set last_step = $2 where account = $1 and last_step < $2").bind(account.0).bind(step).execute(&app.db).await?;
            right = used.rows_affected() == 1;
        }
    }
    if !right {
        let hash = codes::hash_recovery(&app.config.secret, account.0.as_bytes(), code);
        let used = sqlx::query("update recovery_codes set used_at = now() where account = $1 and code = $2 and used_at is null").bind(account.0).bind(hash).execute(&app.db).await?;
        right = used.rows_affected() == 1;
        recovery = right;
    }
    if !right {
        return Err(Code::SignedOut.into());
    }
    app.guesses.right(&guesser);
    Ok(recovery)
}

/// Tells the person's other devices. `session` is the one that used the code, which needn't be told.
pub async fn recovery_used(app: &App, account: Id, session: Id) -> Result<()> {
    let who = app.who_is(&app.db, account).await?;
    let mut write = Write::begin(&app.db).await?;
    super::tell(&mut write, account, &who, Some(session), "recovery.used").await?;
    write.commit(app).await
}

/// Ten new recovery codes in place of any old ones.
async fn make_codes(app: &App, db: &mut PgConnection, account: Id) -> Result<Vec<String>> {
    let made: Vec<String> = std::iter::repeat_with(codes::recovery_code).take(10).collect();
    let hashes: Vec<Vec<u8>> = made.iter().map(|code| codes::hash_recovery(&app.config.secret, account.0.as_bytes(), code)).collect();
    sqlx::query("delete from recovery_codes where account = $1").bind(account.0).execute(&mut *db).await?;
    sqlx::query("insert into recovery_codes (account, code) select $1, unnest($2::bytea[])").bind(account.0).bind(hashes).execute(db).await?;
    Ok(made)
}

/// Call after adding a second step. The first one comes with recovery codes.
pub async fn added(app: &App, write: &mut Write, who: &Who, what: &str) -> Result<Response> {
    let have: bool = sqlx::query_scalar("select exists (select from recovery_codes where account = $1)").bind(who.account.0).fetch_one(write.db()).await?;
    let codes = if have { None } else { Some(make_codes(app, write.db(), who.account).await?) };
    tell(write, who.account, &who.name, Some(who.session), what).await?;
    Ok(Json(json!({ "recovery_codes": codes })).into_response())
}

/// Call after removing a second step. Recovery codes go with the last one, which an admin can forbid.
pub async fn removed(app: &App, write: &mut Write, who: &Who, what: &str) -> Result<()> {
    let left: bool = sqlx::query_scalar("select exists (select from authenticators where account = $1) or exists (select from passkeys where account = $1)").bind(who.account.0).fetch_one(write.db()).await?;
    if !left {
        if super::admin::requires_second(app, who.admin).await? {
            return Err(Code::NeedsSecond.into());
        }
        sqlx::query("delete from recovery_codes where account = $1").bind(who.account.0).execute(write.db()).await?;
    }
    tell(write, who.account, &who.name, Some(who.session), what).await
}

pub async fn add_start(State(app): State<App>, AnySession(who): AnySession) -> Result<Response> {
    who.must_be_confirmed()?;
    let secret: [u8; 20] = rand::random();
    let text = BASE32_NOPAD.encode(&secret);
    let label = who.name.trim_start_matches('@').replace(':', "%40");
    let address = format!("otpauth://totp/Purrlor:{label}?secret={text}&issuer=Purrlor");
    Ok(Json(json!({ "ticket": app.tickets.issue(Ticket::NewAuthenticator(who.account, secret)), "secret": text, "address": address })).into_response())
}

#[derive(Deserialize)]
pub struct AddFinish {
    ticket: String,
    code: String,
}

/// Turns the authenticator on once a code from it is right, so nobody is locked out by a failed scan.
pub async fn add_finish(State(app): State<App>, AnySession(who): AnySession, Json(asked): Json<AddFinish>) -> Result<Response> {
    who.must_be_confirmed()?;
    let Ticket::NewAuthenticator(account, secret) = app.tickets.see(&asked.ticket)? else { return Err(Code::BadRequest.into()) };
    if account != who.account {
        return Err(Code::Forbidden.into());
    }
    let step = codes::step_of(&secret, &asked.code, now() / 1000).ok_or(Code::BadRequest)?;
    app.tickets.take(&asked.ticket)?;
    let mut write = Write::begin(&app.db).await?;
    sqlx::query("insert into authenticators (account, secret, last_step) values ($1, $2, $3) on conflict (account) do update set secret = $2, last_step = $3")
        .bind(account.0).bind(codes::seal(&app.config.secret, &secret)).bind(step).execute(write.db()).await?;
    let answer = added(&app, &mut write, &who, "authenticator.on").await?;
    write.commit(&app).await?;
    Ok(answer)
}

pub async fn remove(State(app): State<App>, AnySession(who): AnySession) -> Result<StatusCode> {
    who.must_be_confirmed()?;
    let mut write = Write::begin(&app.db).await?;
    let gone = sqlx::query("delete from authenticators where account = $1").bind(who.account.0).execute(write.db()).await?;
    if gone.rows_affected() == 0 {
        return Err(Code::NotFound.into());
    }
    removed(&app, &mut write, &who, "authenticator.off").await?;
    write.commit(&app).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn new_codes(State(app): State<App>, AnySession(who): AnySession) -> Result<Response> {
    who.must_be_confirmed()?;
    if !who.has_second {
        return Err(Code::Conflict.into());
    }
    let mut write = Write::begin(&app.db).await?;
    let made = make_codes(&app, write.db(), who.account).await?;
    tell(&mut write, who.account, &who.name, Some(who.session), "recovery.new").await?;
    write.commit(&app).await?;
    Ok(Json(json!({ "recovery_codes": made })).into_response())
}
