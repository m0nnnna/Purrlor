//! The server's Terms of Service: `/terms.html`, and the same for the app to show in a window. Whoever runs the server
//! writes them (`PURRLOR_TERMS`, docs/server.md). Until they do it is the sample, which says that it is one.
use std::io::ErrorKind;

use axum::{Json, extract::State, http::{HeaderValue, header}, response::{IntoResponse, Response}};
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;

use crate::{App, error::{Error, Result}};

const SAMPLE: &str = include_str!("../../deploy/terms.html");
/// What the sample says of itself, today's Purrlor's too. `deploy/terms.sh` looks for the same.
const STILL: &str = "still using the sample terms";
/// The most that is read of the file.
const MOST: u64 = 1024 * 1024;

/// It is a page to read: nothing in it runs, and it sends nothing anywhere.
const POLICY: &str = "default-src 'none'; style-src 'unsafe-inline'; img-src 'self' data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

/// Read each time, so that a change shows at once.
async fn read(app: &App) -> Result<String> {
    let Some(path) = &app.config.terms else { return Ok(SAMPLE.into()) };
    let mut bytes = Vec::new();
    let found = match tokio::fs::File::open(path).await {
        Ok(file) => file.take(MOST).read_to_end(&mut bytes).await,
        Err(error) => Err(error),
    };
    match found {
        Ok(_) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(SAMPLE.into()),
        // Not the sample then: there are terms, and people would agree to others.
        Err(error) => Err(Error::ours(format!("the Terms of Service in {} can't be read: {error}", path.display()))),
    }
}

pub async fn page(State(app): State<App>) -> Result<Response> {
    let headers = [
        (header::CONTENT_TYPE, "text/html; charset=utf-8"),
        (header::CACHE_CONTROL, "no-cache"),
        (header::CONTENT_SECURITY_POLICY, POLICY),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
    ];
    Ok((headers.map(|(name, value)| (name, HeaderValue::from_static(value))), read(&app).await?).into_response())
}

/// As they are in the file. The app takes out what it doesn't show, since it can't trust every server it is used with.
pub async fn told(State(app): State<App>) -> Result<Json<Value>> {
    let html = read(&app).await?;
    Ok(Json(json!({ "sample": html.contains(STILL), "html": html })))
}
