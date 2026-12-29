//! Accounts and signing in: `/api/v1/auth/…`.
mod admin;
mod codes;
mod passkeys;
pub mod sessions;
mod second;
mod sign_in;
mod tickets;

use axum::{Router, routing::{delete, get, post}};
use data_encoding::BASE64URL_NOPAD;
use purrlor_protocol::Change;

pub use admin::make_admin;
pub use sign_in::nobody;
pub use tickets::Tickets;

use crate::{App, error::Result, log::Write};
use sessions::Who;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/sign-up", post(sign_in::sign_up))
        .route("/login", post(sign_in::login))
        .route("/second", post(sign_in::second))
        .route("/passkey/start", post(passkeys::sign_in_start))
        .route("/passkey/finish", post(passkeys::sign_in_finish))
        .route("/step-up", post(sign_in::step_up))
        .route("/step-up/passkey", post(passkeys::step_up_start))
        .route("/app/code", post(sign_in::app_code))
        .route("/app/token", post(sign_in::app_token))
        .route("/logout", post(sign_in::logout))
        .route("/me", get(sign_in::me))
        .route("/password", post(sign_in::password))
        .route("/sessions", get(sign_in::sessions))
        .route("/sessions/{id}", delete(sign_in::end_session))
        .route("/passkeys/start", post(passkeys::add_start))
        .route("/passkeys/finish", post(passkeys::add_finish))
        .route("/passkeys/{id}", delete(passkeys::remove))
        .route("/authenticator", delete(second::remove))
        .route("/authenticator/start", post(second::add_start))
        .route("/authenticator/finish", post(second::add_finish))
        .route("/recovery-codes", post(second::new_codes))
        .route("/admin/settings", get(admin::settings).put(admin::change_settings))
        .route("/admin/accounts/{name}/remove-second-steps", post(admin::remove_second_steps))
}

/// 256 random bits, as text.
fn new_token() -> String {
    BASE64URL_NOPAD.encode(&rand::random::<[u8; 32]>())
}

/// Puts a change to how someone signs in where all their devices show it.
async fn tell(write: &mut Write, who: &Who, what: &str) -> Result<()> {
    write.add(purrlor_protocol::LogId::Account(who.account), &who.name, None, |_| Change::Security { what: what.into() }).await?;
    Ok(())
}
