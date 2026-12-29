//! Passkeys. The library insists on a PIN, fingerprint or face check, so one counts as both steps.
use axum::{Json, extract::{Path, State}, http::{HeaderMap, StatusCode}, response::{IntoResponse, Response}};
use purrlor_protocol::{Code, Id};
use serde::Deserialize;
use serde_json::json;
use sqlx::types::{Json as Stored, Uuid};
use webauthn_rs::prelude::{AuthenticationResult, Passkey, PasskeyAuthentication, PublicKeyCredential, RegisterPublicKeyCredential, WebauthnError};
use webauthn_rs_proto::ResidentKeyRequirement;

use super::{second, sessions::{self, Address, AnySession, Confirmed}, tickets::Ticket};
use crate::{App, error::{Error, Result}, log::Write};

async fn of(app: &App, account: Id) -> Result<Vec<Passkey>> {
    let keys: Vec<Stored<Passkey>> = sqlx::query_scalar("select key from passkeys where account = $1").bind(account.0).fetch_all(&app.db).await?;
    Ok(keys.into_iter().map(|key| key.0).collect())
}

fn refused(why: WebauthnError) -> Error {
    tracing::info!("a passkey was refused: {why}");
    Code::SignedOut.into()
}

/// Checks an answer from one of an account's passkeys.
pub async fn check(app: &App, account: Id, answer: &PublicKeyCredential, state: &PasskeyAuthentication) -> Result<()> {
    let result = app.webauthn.finish_passkey_authentication(answer, state).map_err(refused)?;
    used(app, account, &result).await
}

/// Notes that a passkey was used, and its new counter, which shows up a copied one.
async fn used(app: &App, account: Id, result: &AuthenticationResult) -> Result<()> {
    let mut tx = app.db.begin().await?;
    let id: &[u8] = result.cred_id().as_ref();
    let found: Option<Stored<Passkey>> = sqlx::query_scalar("select key from passkeys where account = $1 and credential = $2 for update").bind(account.0).bind(id).fetch_optional(&mut *tx).await?;
    let mut key = found.ok_or(Code::SignedOut)?;
    key.update_credential(result);
    sqlx::query("update passkeys set key = $2, used_at = now() where credential = $1").bind(id).bind(key).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}

#[derive(Deserialize)]
pub struct SignInStart {
    /// From `login`, when a passkey is the second step. Without it, the person picks any passkey they have.
    ticket: Option<String>,
}

pub async fn sign_in_start(State(app): State<App>, Address(address): Address, Json(asked): Json<SignInStart>) -> Result<Response> {
    app.buckets.take(format!("passkey {address}"), (0.5, 30.0))?;
    let (options, ticket) = match asked.ticket {
        None => {
            let (options, state) = app.webauthn.start_discoverable_authentication().map_err(Error::ours)?;
            (options, Ticket::AnyPasskey(Box::new(state)))
        }
        Some(ticket) => {
            let Ticket::Second(account) = app.tickets.see(&ticket)? else { return Err(Code::BadRequest.into()) };
            let (options, state) = app.webauthn.start_passkey_authentication(&of(&app, account).await?).map_err(refused)?;
            (options, Ticket::Passkey(account, Box::new(state)))
        }
    };
    Ok(Json(json!({ "ticket": app.tickets.issue(ticket), "options": options.public_key })).into_response())
}

#[derive(Deserialize)]
pub struct SignInFinish {
    ticket: String,
    credential: PublicKeyCredential,
    app: String,
}

pub async fn sign_in_finish(State(app): State<App>, headers: HeaderMap, Json(asked): Json<SignInFinish>) -> Result<Response> {
    let account = match app.tickets.take(&asked.ticket)? {
        Ticket::Passkey(account, state) => {
            check(&app, account, &asked.credential, &state).await?;
            account
        }
        Ticket::AnyPasskey(state) => {
            let (account, id) = app.webauthn.identify_discoverable_authentication(&asked.credential).map_err(refused)?;
            let key: Option<Stored<Passkey>> = sqlx::query_scalar("select key from passkeys where account = $1 and credential = $2").bind(account).bind(id).fetch_optional(&app.db).await?;
            let key = key.ok_or(Code::SignedOut)?;
            let result = app.webauthn.finish_discoverable_authentication_v2(&asked.credential, *state, &key.0).map_err(refused)?;
            used(&app, Id(account), &result).await?;
            Id(account)
        }
        _ => return Err(Code::BadRequest.into()),
    };
    sessions::start(&app, &headers, account, &asked.app, Confirmed::Now).await
}

pub async fn step_up_start(State(app): State<App>, AnySession(who): AnySession) -> Result<Response> {
    let keys = of(&app, who.account).await?;
    if keys.is_empty() {
        return Err(Code::NotFound.into());
    }
    let (options, state) = app.webauthn.start_passkey_authentication(&keys).map_err(refused)?;
    Ok(Json(json!({ "ticket": app.tickets.issue(Ticket::StepUp(who.account, Box::new(state))), "options": options.public_key })).into_response())
}

pub async fn add_start(State(app): State<App>, AnySession(who): AnySession) -> Result<Response> {
    who.must_be_confirmed()?;
    let have = of(&app, who.account).await?.iter().map(|key| key.cred_id().clone()).collect();
    let (mut options, state) = app.webauthn.start_passkey_registration(who.account.0, &who.name, &who.name, Some(have)).map_err(Error::ours)?;
    // So that it can be picked without typing a name first. An old security key that can't is still taken.
    if let Some(wanted) = &mut options.public_key.authenticator_selection {
        wanted.resident_key = Some(ResidentKeyRequirement::Preferred);
    }
    Ok(Json(json!({ "ticket": app.tickets.issue(Ticket::NewPasskey(who.account, Box::new(state))), "options": options.public_key })).into_response())
}

#[derive(Deserialize)]
pub struct AddFinish {
    ticket: String,
    credential: RegisterPublicKeyCredential,
    /// What the person calls it.
    name: String,
}

pub async fn add_finish(State(app): State<App>, AnySession(who): AnySession, Json(asked): Json<AddFinish>) -> Result<Response> {
    who.must_be_confirmed()?;
    let Ticket::NewPasskey(account, state) = app.tickets.take(&asked.ticket)? else { return Err(Code::BadRequest.into()) };
    if account != who.account {
        return Err(Code::Forbidden.into());
    }
    let key = app.webauthn.finish_passkey_registration(&asked.credential, &state).map_err(refused)?;
    let name: String = asked.name.chars().take(100).collect();
    let mut write = Write::begin(&app.db).await?;
    let made = sqlx::query("insert into passkeys (id, account, credential, name, key) values ($1, $2, $3, $4, $5) on conflict (credential) do nothing")
        .bind(Id::new().0).bind(account.0).bind::<&[u8]>(key.cred_id().as_ref()).bind(name).bind(Stored(&key)).execute(write.db()).await?;
    if made.rows_affected() == 0 {
        return Err(Code::Conflict.into());
    }
    let answer = second::added(&app, &mut write, &who, "passkey.added").await?;
    write.commit(&app).await?;
    Ok(answer)
}

pub async fn remove(State(app): State<App>, AnySession(who): AnySession, Path(id): Path<Uuid>) -> Result<StatusCode> {
    who.must_be_confirmed()?;
    let mut write = Write::begin(&app.db).await?;
    let gone = sqlx::query("delete from passkeys where id = $1 and account = $2").bind(id).bind(who.account.0).execute(write.db()).await?;
    if gone.rows_affected() == 0 {
        return Err(Code::NotFound.into());
    }
    second::removed(&app, &mut write, &who, "passkey.removed").await?;
    write.commit(&app).await?;
    Ok(StatusCode::NO_CONTENT)
}
