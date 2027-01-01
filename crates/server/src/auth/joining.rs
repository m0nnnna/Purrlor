//! Making an account: the name and the password, the code an admin gave out, and an address that is confirmed first.
use std::{collections::HashMap, sync::{Mutex, PoisonError}, time::{Duration, Instant}};

use axum::{Json, extract::State, http::HeaderMap, response::{IntoResponse, Response}};
use purrlor_protocol::{Code, Id, LogId};
use serde::Deserialize;
use serde_json::json;
use subtle::ConstantTimeEq;

use super::{new_token, sessions::{self, Address, Confirmed}, sign_in::{hash, plain_name}};
use crate::{App, error::{Error, Result}, log::Write, mail};

/// Mails to one address, and from one visitor, and from everyone together.
const TO_ONE: (f64, f64) = (3.0 / 3600.0, 3.0);
const FROM_ONE: (f64, f64) = (6.0 / 3600.0, 6.0);
const IN_ALL: (f64, f64) = (300.0 / 3600.0, 300.0);

/// How long the code in a mail is good for, and how often it may be got wrong.
const GOOD_FOR: Duration = Duration::from_secs(30 * 60);
const TRIES: u8 = 5;

#[derive(Clone)]
struct Waiting {
    made: Instant,
    name: String,
    password: String,
    /// Without a code it is an address that somebody else has: nothing fits it.
    code: Option<String>,
    email: String,
    wrong: u8,
}

/// Accounts that are made once their address is confirmed. In memory: after a restart one starts again.
#[derive(Default)]
pub struct Joining(Mutex<HashMap<String, Waiting>>);

impl Joining {
    fn wait(&self, waiting: Waiting) -> String {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        all.retain(|_, waiting| waiting.made.elapsed() < GOOD_FOR);
        let ticket = new_token();
        all.insert(ticket.clone(), waiting);
        ticket
    }

    /// Who waits with this ticket, if the code is right. It is good once.
    fn check(&self, ticket: &str, code: &str) -> Result<Waiting> {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let waiting = all.get_mut(ticket).filter(|waiting| waiting.made.elapsed() < GOOD_FOR).ok_or(Code::NotFound)?;
        if waiting.code.as_ref().is_some_and(|right| bool::from(right.as_bytes().ct_eq(code.as_bytes()))) {
            return all.remove(ticket).ok_or_else(|| Code::NotFound.into());
        }
        waiting.wrong += 1;
        if waiting.wrong >= TRIES {
            all.remove(ticket);
            return Err(Code::NotFound.into());
        }
        Err(Code::SignedOut.into())
    }
}

#[derive(Deserialize)]
pub struct SignUp {
    name: String,
    password: String,
    app: String,
    #[serde(default)]
    code: String,
    #[serde(default)]
    email: String,
}

pub async fn sign_up(State(app): State<App>, Address(address): Address, headers: HeaderMap, Json(asked): Json<SignUp>) -> Result<Response> {
    let settings = app.settings.now();
    if !settings.sign_up {
        return Err(Code::Forbidden.into());
    }
    let name = plain_name(&app, &asked.name);
    let fine = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(c);
    if !(2..=32).contains(&name.len()) || !name.chars().all(fine) || !name.starts_with(|c: char| c.is_ascii_alphanumeric()) {
        return Err(Code::BadRequest.into());
    }
    if !settings.sign_up_code.is_empty() {
        let wrong = format!("wrong sign-up code {address}");
        app.buckets.take(wrong.clone(), (20.0 / 900.0, 20.0))?;
        if !bool::from(asked.code.trim().as_bytes().ct_eq(settings.sign_up_code.as_bytes())) {
            return Err(Code::SignedOut.into());
        }
        app.buckets.give_back(&wrong);
    }
    app.buckets.take(format!("sign-up {address}"), (10.0 / 3600.0, 10.0))?;
    if !settings.sign_up_email {
        let password = hash(asked.password).await?;
        return make(&app, &headers, &name, password, None, &asked.app).await;
    }

    let email = mail::address(&asked.email).ok_or(Code::BadRequest)?;
    if sqlx::query_scalar::<_, bool>("select exists (select from accounts where name = $1)").bind(&name).fetch_one(&app.db).await? {
        return Err(Code::Conflict.into());
    }
    let password = hash(asked.password).await?;
    app.buckets.take(format!("mail from {address}"), FROM_ONE)?;
    app.buckets.take(format!("mail to {}", email.to_lowercase()), TO_ONE)?;
    app.buckets.take("mail".into(), IN_ALL)?;
    let domain = &app.config.domain;
    // Whoever asks isn't told that an address is taken. Its owner is.
    let taken: Option<String> = sqlx::query_scalar("select name from accounts where lower(email) = lower($1)").bind(&email).fetch_optional(&app.db).await?;
    let (code, subject, text) = match taken {
        Some(name) => (None, format!("You have an account on {domain}"), format!("Somebody, maybe you, wanted to make an account on {domain} with this address. There is one with it already: {name}\n\nSign in with that name at {}\n\nIf this wasn't you, there is nothing to do.\n", app.config.origin)),
        None => {
            let code = format!("{:06}", rand::random_range(0..1_000_000_u32));
            let text = format!("{code}\n\nis the code to make the account \"{name}\" on {domain}. It is good for 30 minutes.\n\nIf you didn't ask for it, there is nothing to do: without the code there is no account.\n");
            (Some(code.clone()), format!("{code} is your code for {domain}"), text)
        }
    };
    let way = settings.mail.as_ref().ok_or(Code::ServerError)?;
    if let Err(why) = way.send(&email, &subject, &text).await {
        tracing::error!("a code to sign up couldn't be sent: {why}");
        return Err(Code::HomeOffline.into());
    }
    let confirm = app.joining.wait(Waiting { made: Instant::now(), name, password, code, email, wrong: 0 });
    Ok(Json(json!({ "confirm": confirm })).into_response())
}

#[derive(Deserialize)]
pub struct Confirming {
    confirm: String,
    code: String,
    app: String,
}

/// The code from the mail, after which there is an account.
pub async fn confirm(State(app): State<App>, headers: HeaderMap, Json(asked): Json<Confirming>) -> Result<Response> {
    let code: String = asked.code.chars().filter(|c| !c.is_whitespace()).collect();
    let waiting = app.joining.check(&asked.confirm, &code)?;
    if !app.settings.now().sign_up {
        return Err(Code::Forbidden.into());
    }
    make(&app, &headers, &waiting.name, waiting.password, Some(&waiting.email), &asked.app).await
}

async fn make(app: &App, headers: &HeaderMap, name: &str, password: String, email: Option<&str>, from: &str) -> Result<Response> {
    let account = Id::new();
    let mut write = Write::begin(&app.db).await?;
    let made = sqlx::query("insert into accounts (id, name, password, email) values ($1, $2, $3, $4) on conflict do nothing").bind(account.0).bind(name).bind(password).bind(email).execute(write.db()).await?;
    if made.rows_affected() == 0 {
        return Err(Code::Conflict.into());
    }
    write.create(LogId::Account(account)).await?;
    write.commit(app).await?;
    sessions::start(app, headers, account, from, Confirmed::Now).await
}

/// Gives someone an address, or takes it away. An admin's word is enough for it.
pub(crate) async fn set_email(app: &App, account: Id, email: &str) -> Result<()> {
    let email = if email.trim().is_empty() { None } else { Some(mail::address(email).ok_or(Code::BadRequest)?) };
    match sqlx::query("update accounts set email = $2 where id = $1").bind(account.0).bind(email).execute(&app.db).await {
        Err(sqlx::Error::Database(error)) if error.is_unique_violation() => Err(Code::Conflict.into()),
        other => other.map(drop).map_err(Error::from),
    }
}
