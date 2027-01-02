//! Accounts and signing in: `/api/v1/auth/…`.
mod admin;
mod codes;
mod joining;
mod keys;
mod passkeys;
pub mod sessions;
mod second;
mod sign_in;
mod tickets;

use axum::{Router, routing::{delete, get, post}};
use data_encoding::BASE64URL_NOPAD;
use purrlor_protocol::{Change, Id};

pub use admin::make_admin;
pub(crate) use codes::{seal, unseal};
pub use joining::Joining;
pub(crate) use joining::set_email;
pub(crate) use admin::drop_second;
pub(crate) use sign_in::hash;
pub use sign_in::nobody;
pub use tickets::{Ticket, Tickets};

use crate::{App, error::Result, log::Write, notify::Job, push::Subscription};

pub fn routes() -> Router<App> {
    Router::new()
        .route("/sign-up", post(joining::sign_up))
        .route("/sign-up/confirm", post(joining::confirm))
        .route("/login", post(sign_in::login))
        .route("/moved", post(sign_in::moved))
        .route("/brought", post(sign_in::brought))
        .route("/second", post(sign_in::second))
        .route("/passkey/start", post(passkeys::sign_in_start))
        .route("/passkey/finish", post(passkeys::sign_in_finish))
        .route("/step-up", post(sign_in::step_up))
        .route("/step-up/passkey", post(passkeys::step_up_start))
        .route("/app/code", post(sign_in::app_code))
        .route("/app/token", post(sign_in::app_token))
        .route("/logout", post(sign_in::logout))
        .route("/me", get(sign_in::me))
        .route("/welcomed", post(sign_in::welcomed))
        .route("/password", post(sign_in::password))
        .route("/data", post(crate::mine::ask))
        .route("/data/{ticket}", get(crate::mine::give))
        .route("/close", post(crate::mine::close))
        .route("/sessions", get(sign_in::sessions))
        .route("/sessions/{id}", delete(sign_in::end_session).put(sign_in::name_session))
        .route("/passkeys/start", post(passkeys::add_start))
        .route("/passkeys/finish", post(passkeys::add_finish))
        .route("/passkeys/{id}", delete(passkeys::remove))
        .route("/authenticator", delete(second::remove))
        .route("/authenticator/start", post(second::add_start))
        .route("/authenticator/finish", post(second::add_finish))
        .route("/recovery-codes", post(second::new_codes))
        .route("/keys/backup", post(keys::backup))
        .route("/keys/start-over", post(keys::start_over))
        .route("/admin/settings", get(admin::settings).put(admin::change_settings))
        .route("/admin/accounts/{name}/remove-second-steps", post(admin::remove_second_steps))
}

/// 256 random bits, as text.
fn new_token() -> String {
    BASE64URL_NOPAD.encode(&rand::random::<[u8; 32]>())
}

/// Puts a change to how someone signs in where all their devices show it, and tells the others. Call it
/// before ending any session, so that those are told too. `session` is the one it was done from.
pub(crate) async fn tell(write: &mut Write, account: Id, name: &str, session: Option<Id>, what: &str) -> Result<()> {
    let change = Change::Security { what: what.into(), session };
    let n = write.add(purrlor_protocol::LogId::Account(account), name, None, |_| change).await?;
    let at = write.at;
    sqlx::query("insert into security_notes (account, n, at, what, session) values ($1, $2, $3, $4, $5)")
        .bind(account.0).bind(n).bind(at).bind(what).bind(session.map(|id| id.0)).execute(write.db()).await?;
    sqlx::query("delete from security_notes where account = $1 and n in (select n from security_notes where account = $1 order by n desc offset 20)")
        .bind(account.0).execute(write.db()).await?;
    let to: Vec<Subscription> = sqlx::query_as("select id, session, endpoint, p256dh, auth from push_subscriptions where account = $1 and session is distinct from $2")
        .bind(account.0).bind(session.map(|id| id.0)).fetch_all(write.db()).await?;
    write.jobs.push(Job::Security { account, what: what.into(), session, to });
    Ok(())
}
