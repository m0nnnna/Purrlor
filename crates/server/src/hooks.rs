//! What comes in through a webhook. `docs/protocol.md`, "Webhooks".
use axum::{
    body::Bytes,
    extract::{Path, State},
    http::StatusCode,
};
use purrlor_protocol::{Change, Code, Hook, Id, LogId, MAX_HOOK_NAME, MAX_TEXT, Message, encode, text};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use sqlx::types::Uuid;
use subtle::ConstantTimeEq;

use crate::{App, embed, error::Result, import, log::Write};

/// Ten at once, and then 30 a minute.
const LIMIT: (f64, f64) = (0.5, 10.0);

/// Discord's way of saying it, or Slack's.
#[derive(Deserialize)]
struct Said {
    content: Option<String>,
    text: Option<String>,
    username: Option<String>,
}

pub async fn post(State(app): State<App>, Path((hook, token)): Path<(Uuid, String)>, body: Bytes) -> Result<StatusCode> {
    say(&app, Id(hook), &token, &body).await
}

/// At the address it had in the Purrlor before this one, so that nothing that posts has to be told of the move.
pub async fn post_old(State(app): State<App>, Path((room, hook, token)): Path<(String, String, String)>, body: Bytes) -> Result<StatusCode> {
    say(&app, import::webhook_of(&room, &hook), &token, &body).await
}

async fn say(app: &App, id: Id, token: &str, body: &[u8]) -> Result<StatusCode> {
    let said: Said = serde_json::from_slice(body).map_err(|_| Code::BadRequest)?;
    let words = said.content.or(said.text).filter(|words| !words.trim().is_empty()).ok_or(Code::BadRequest)?;
    if words.chars().count() > MAX_TEXT {
        return Err(Code::TooLarge.into());
    }
    app.buckets.take(format!("webhook {id}"), LIMIT)?;
    type Row = (Uuid, Uuid, String, Option<String>, Vec<u8>);
    let mut write = Write::begin(&app.db).await?;
    let row: Option<Row> = sqlx::query_as("select c.space, c.id, w.name, w.icon, w.token from webhooks w join channels c on c.id = w.channel where w.id = $1").bind(id.0).fetch_optional(write.db()).await?;
    // The same answer whether there is none or the secret is wrong, so that nobody finds out which.
    let (space, channel, name, icon, hash) = row.filter(|row| bool::from(row.4.as_slice().ct_eq(&Sha256::digest(token.as_bytes())))).ok_or(Code::NotFound)?;
    drop(hash);
    let (space, channel) = (Id(space), Id(channel));
    let log = LogId::Space(space);
    let last = write.lock(log).await?;
    let still: bool = sqlx::query_scalar("select exists (select from webhooks where id = $1)").bind(id.0).fetch_one(write.db()).await?;
    if !still {
        return Err(Code::NotFound.into());
    }
    let name = said.username.map(|name| name.trim().chars().take(MAX_HOOK_NAME).collect::<String>()).filter(|name| !name.is_empty()).unwrap_or(name);
    let hook = Hook { id, name, icon: icon.as_deref().map(|hash| app.media_name(hash)) };
    let (by, at, n) = (Hook::author(&app.config.domain), write.at, last + 1);
    let message = Message { id: Id::new(), n, changed: n, at, by: by.clone(), text: words, hook: Some(Box::new(hook.clone())), ..Message::default() };
    sqlx::query("insert into messages (id, channel, n, changed, at, by, text, linked, hook) values ($1, $2, $3, $3, $4, $5, $6, $7, $8)")
        .bind(message.id.0).bind(channel.0).bind(n).bind(at).bind(&by).bind(&message.text).bind(text::has_link(&message.text)).bind(encode(&hook)).execute(write.db()).await?;
    if let Some(icon) = icon {
        sqlx::query("insert into message_media (message, hash, embed) values ($1, $2, false)").bind(message.id.0).bind(icon).execute(write.db()).await?;
    }
    let links = (!embed::wanted(&message.text, &[]).is_empty()).then_some(embed::On::Message { space, message: message.id });
    write.add(log, &by, Some(channel), |_| Change::MessageNew(message.clone())).await?;
    // Nobody is rung for it, whatever they want to hear of: a build every minute would be too much.
    write.commit(app).await?;
    if let Some(on) = links {
        embed::later(app, id, on);
    }
    Ok(StatusCode::NO_CONTENT)
}
