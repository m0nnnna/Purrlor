//! What went wrong: in this server, which `Ear` hears of, and in people's browsers, which tell `report`. It is
//! grouped, so that the same thing a thousand times is one entry with a count. `purrlor errors`, `docs/server.md`.
use std::sync::OnceLock;

use axum::{Json, extract::State, http::StatusCode};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgPool};
use tokio::sync::mpsc;
use tracing::{Event, Level, Subscriber, field::{Field, Visit}};
use tracing_subscriber::{Layer, layer::Context};

use crate::{App, auth::sessions::Address, log::now};

/// Different ones that are kept. The ones that haven't happened for the longest go first.
const MOST: i64 = 200;
/// The times that are kept of each.
const RECENT: i32 = 50;
const MAX_MESSAGE: usize = 500;
const MAX_STACK: usize = 4000;
const MAX_FIELD: usize = 200;
/// Burst, and as many again each minute: of one address, and of all together.
const EACH: f64 = 10.0;
const ALL: f64 = 120.0;

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Trouble {
    pub web: bool,
    pub message: String,
    pub stack: String,
    pub place: String,
    pub version: String,
    pub reference: String,
}

#[derive(FromRow, Serialize, Debug)]
pub struct Kept {
    pub source: String,
    pub message: String,
    pub stack: String,
    pub place: String,
    pub version: String,
    pub reference: String,
    pub first: i64,
    pub last: i64,
    pub count: i64,
}

/// Whether a word gives something away: what follows it is left out.
fn secret(name: &str) -> bool {
    ["token", "access_token", "password", "secret", "key", "sig", "signature", "auth", "code"].iter().any(|one| name.eq_ignore_ascii_case(one))
}

/// Takes out what mustn't be kept: what is behind `token=` and the like, and letters that could steer a terminal.
fn clean(text: &str, most: usize) -> String {
    let mut out = String::new();
    let mut word = String::new();
    let mut letters = text.chars().filter(|c| matches!(c, '\n' | '\t') || !c.is_control()).filter(|c| !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')).peekable();
    while let Some(letter) = letters.next() {
        if letter.is_ascii_alphanumeric() || letter == '_' {
            word.push(letter);
            out.push(letter);
            continue;
        }
        let bearer = letter == ' ' && (word.eq_ignore_ascii_case("bearer") || word.eq_ignore_ascii_case("basic"));
        out.push(letter);
        if bearer || (letter == '=' && secret(&word)) {
            while letters.next_if(|c| !c.is_whitespace() && !matches!(c, '&' | '"' | '\'' | ')' | ',')).is_some() {}
            out.push('…');
        }
        word.clear();
    }
    if out.chars().count() > most { out.chars().take(most).chain(['…']).collect() } else { out }
}

/// A text without what is different each time: IDs, hashes, names and numbers.
fn plain(text: &str) -> String {
    let mut out = String::new();
    for word in text.split_inclusive(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '@' | ':' | '.'))) {
        let end = word.len() - word.chars().next_back().filter(|c| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '@' | ':' | '.'))).map_or(0, char::len_utf8);
        let (word, rest) = word.split_at(end);
        if word.len() >= 8 && word.bytes().any(|b| b.is_ascii_digit()) && word.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
            out += "<id>";
        } else if word.len() > 1 && word.starts_with('@') {
            out += "<name>";
        } else {
            let mut number = false;
            for letter in word.chars() {
                if !letter.is_ascii_digit() {
                    out.push(letter);
                } else if !number {
                    out.push('N');
                }
                number = letter.is_ascii_digit();
            }
        }
        out += rest;
    }
    out
}

/// What makes two of them the same: where it was, what it says, and the first line of its stack, without the place
/// in the file, which moves with every version.
fn key(of: &Trouble) -> String {
    let line = of.stack.lines().map(str::trim).find(|line| line.starts_with("at ") || line.contains('@')).unwrap_or_default();
    format!("{}|{}|{}", if of.web { "web" } else { "server" }, plain(&of.message), plain(line))
}

/// Stores one, or counts it where it is known.
pub async fn keep(db: &PgPool, of: Trouble) -> sqlx::Result<()> {
    let of = Trouble { web: of.web, message: clean(&of.message, MAX_MESSAGE), stack: clean(&of.stack, MAX_STACK), place: clean(&of.place, MAX_FIELD), version: clean(&of.version, MAX_FIELD), reference: clean(&of.reference, MAX_FIELD) };
    let new: bool = sqlx::query_scalar(
        "insert into errors as e (key, source, message, stack, place, version, reference, first, last, recent) values ($1, $2, $3, $4, $5, $6, $7, $8, $8, array[$8])
         on conflict (key) do update set message = $3, stack = case when $4 = '' then e.stack else $4 end, place = $5, version = $6, reference = $7, last = $8, count = e.count + 1,
            recent = (array_prepend($8, e.recent))[1:$9] returning count = 1",
    ).bind(key(&of)).bind(if of.web { "web" } else { "server" }).bind(of.message).bind(of.stack).bind(of.place).bind(of.version).bind(of.reference).bind(now()).bind(RECENT).fetch_one(db).await?;
    if new {
        sqlx::query("delete from errors where key in (select key from errors order by last desc offset $1)").bind(MOST).execute(db).await?;
    }
    Ok(())
}

/// Newest first, of both or of one of `server` and `web`.
pub async fn all(db: &PgPool, source: Option<&str>) -> sqlx::Result<Vec<Kept>> {
    sqlx::query_as("select source, message, stack, place, version, reference, first, last, count from errors where $1::text is null or source = $1 order by last desc").bind(source).fetch_all(db).await
}

/// How many there were in the last so many minutes, in the server and in browsers.
pub async fn lately(db: &PgPool, minutes: i64) -> sqlx::Result<(i64, i64)> {
    sqlx::query_as("select count(*) filter (where source = 'server'), count(*) filter (where source = 'web') from errors, unnest(recent) as at where at > $1").bind(now() - minutes * 60_000).fetch_one(db).await
}

pub async fn clear(db: &PgPool) -> sqlx::Result<()> {
    sqlx::query("delete from errors").execute(db).await.map(drop)
}

// What this server says itself.

static HEARD: OnceLock<mpsc::Sender<Trouble>> = OnceLock::new();

/// Goes with the server's log, and hears what is an error there.
pub struct Ear;

#[derive(Default)]
struct Said(Trouble);

impl Visit for Said {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        match field.name() {
            "message" => self.0.message = format!("{value:?}"),
            "reference" => self.0.reference = format!("{value:?}").trim_matches('"').into(),
            _ => {}
        }
    }
}

impl<S: Subscriber> Layer<S> for Ear {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        if *event.metadata().level() == Level::ERROR && let Some(to) = HEARD.get() {
            let mut said = Said::default();
            event.record(&mut said);
            // With too many at once, some aren't counted.
            let _ = to.try_send(said.0);
        }
    }
}

pub fn start(app: App) {
    let (to, mut heard) = mpsc::channel(100);
    if HEARD.set(to).is_err() {
        // Another server in this program has them.
        return;
    }
    tokio::spawn(async move {
        while let Some(trouble) = heard.recv().await {
            app.metrics.count("errors", "server", "");
            // Not an error, or this would be about itself.
            if let Err(error) = keep(&app.db, trouble).await {
                tracing::warn!("an error wasn't kept: {error}");
            }
        }
    });
}

// What browsers say.

#[derive(Deserialize)]
pub struct Report {
    message: String,
    #[serde(default)]
    stack: String,
    #[serde(default, rename = "where")]
    place: String,
    #[serde(default)]
    version: String,
}

/// `POST /api/v1/errors`, for anyone: someone who isn't signed in can have a page that fails too. Nothing about who
/// says it is kept, and it always says the same.
pub async fn report(State(app): State<App>, Address(address): Address, Json(said): Json<Report>) -> StatusCode {
    let rate = |burst: f64| (burst / 60.0, burst);
    let fine = !said.message.trim().is_empty() && app.buckets.take(format!("errors {address}"), rate(EACH)).is_ok() && app.buckets.take("errors".into(), rate(ALL)).is_ok();
    if fine {
        app.metrics.count("errors", "web", "");
        let trouble = Trouble { web: true, message: said.message, stack: said.stack, place: said.place, version: said.version, reference: String::new() };
        if let Err(error) = keep(&app.db, trouble).await {
            tracing::warn!("an error wasn't kept: {error}");
        }
    }
    StatusCode::NO_CONTENT
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_mustnt_be_kept_isnt() {
        assert_eq!(clean("GET /media/x?until=5&sig=abc-D_e&size=thumb", 500), "GET /media/x?until=5&sig=…&size=thumb");
        assert_eq!(clean("Authorization: Bearer abc.def-g, password=hunter2 x", 500), "Authorization: Bearer …, password=… x");
        assert_eq!(clean("red \u{1b}[31m and \u{202e}back", 500), "red [31m and back");
        assert_eq!(clean("ééé", 2), "éé…");
    }

    #[test]
    fn the_same_thing_is_one() {
        let of = |message: &str, stack: &str| key(&Trouble { message: message.into(), stack: stack.into(), ..Trouble::default() });
        assert_eq!(of("no row 12 for 01a1006c-2409-7000-8000-000000000006", ""), of("no row 7 for 01a1006c-4469-7000-8000-000000000009", ""));
        assert_eq!(of("@luna:purr.example is gone", ""), of("@mochi:purr.example is gone", ""));
        assert_eq!(of("x", "TypeError\n at draw (page.js:12:5)"), of("x", "TypeError\n at draw (page.js:99:1)"));
        assert_ne!(of("x", " at draw (page.js:12:5)"), of("x", " at go (page.js:12:5)"));
        assert_ne!(of("no row", ""), of("no table", ""));
        assert_eq!(plain("feedback, deadbeef1 é5"), "feedback, <id> éN");
    }

    #[test]
    fn the_ear_hears_errors_only() {
        use tracing_subscriber::layer::SubscriberExt;
        let (to, mut heard) = mpsc::channel(10);
        HEARD.set(to).expect("nothing else here starts a server");
        tracing::subscriber::with_default(tracing_subscriber::registry().with(Ear), || {
            tracing::warn!("a little wrong");
            tracing::error!(reference = "abc", "very {}", "wrong");
        });
        let said = heard.try_recv().expect("the error");
        assert_eq!((said.message.as_str(), said.reference.as_str(), said.web), ("very wrong", "abc", false));
        assert!(heard.try_recv().is_err());
    }
}
