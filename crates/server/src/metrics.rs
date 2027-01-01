//! How much this server does and how fast, counted since it started. `purrlor metrics` says it in words, and
//! Prometheus can collect it from `GET /api/v1/metrics` with a token. `docs/server.md`.
use std::{collections::BTreeMap, fmt::Write, sync::{Mutex, PoisonError, atomic::{AtomicU64, Ordering}}, time::{Duration, Instant}};

use axum::{extract::{MatchedPath, Request, State}, http::{HeaderMap, header}, middleware::Next, response::{IntoResponse, Response}};
use purrlor_protocol::{Code, Id};
use sqlx::types::Uuid;
use subtle::ConstantTimeEq;

use crate::{App, error::Result, media::sign};

/// What something took at most, in seconds.
const STEPS: [f64; 11] = [0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0];

#[derive(Default, Clone)]
struct Times {
    steps: [u64; STEPS.len()],
    count: u64,
    seconds: f64,
}

impl Times {
    /// What so much of it took at most.
    fn within(&self, part: f64) -> Option<f64> {
        STEPS.iter().zip(self.steps).find(|(_, so_far)| *so_far as f64 >= part * self.count as f64).map(|(step, _)| *step)
    }
}

pub struct Metrics {
    begun: Instant,
    /// By what it is of (`http`, `do`, `get`) and which one.
    times: Mutex<BTreeMap<(&'static str, String), Times>>,
    /// The same with how it ended, and things that take no time.
    counts: Mutex<BTreeMap<(&'static str, String, String), u64>>,
    /// How late this server woke up when it meant to, at most, in the minute before this one and in this one: in
    /// microseconds.
    late: [AtomicU64; 2],
}

impl Default for Metrics {
    fn default() -> Self {
        Self { begun: Instant::now(), times: Default::default(), counts: Default::default(), late: Default::default() }
    }
}

impl Metrics {
    pub fn count(&self, what: &'static str, which: &str, how: &str) {
        *self.counts.lock().unwrap_or_else(PoisonError::into_inner).entry((what, which.into(), how.into())).or_default() += 1;
    }

    pub fn took(&self, what: &'static str, which: &str, how: &str, time: Duration) {
        self.count(what, which, how);
        let seconds = time.as_secs_f64();
        let mut all = self.times.lock().unwrap_or_else(PoisonError::into_inner);
        let times = all.entry((what, which.into())).or_default();
        times.count += 1;
        times.seconds += seconds;
        for (step, so_far) in STEPS.iter().zip(&mut times.steps) {
            *so_far += u64::from(seconds <= *step);
        }
    }

    fn late(&self) -> Duration {
        Duration::from_micros(self.late.iter().map(|late| late.load(Ordering::Relaxed)).max().unwrap_or_default())
    }
}

/// What a thing is called in the code, without writing out what is in it.
pub fn name(of: &impl std::fmt::Debug) -> String {
    struct Head(String);
    impl Write for Head {
        fn write_str(&mut self, text: &str) -> std::fmt::Result {
            let end = text.find(|c: char| !c.is_ascii_alphanumeric());
            self.0 += &text[..end.unwrap_or(text.len())];
            // Nothing after the name is of use, and it may be long.
            if end.is_some() { Err(std::fmt::Error) } else { Ok(()) }
        }
    }
    let mut head = Head(String::new());
    let _ = write!(head, "{of:?}");
    head.0
}

/// How something ended, for the counts.
pub fn how<T>(done: &Result<T>) -> String {
    done.as_ref().map_or_else(|error| name(&error.0.code), |_| "Ok".into())
}

/// Times every request, by its route and not by its address, so that there is one line for each kind.
pub async fn measure(State(app): State<App>, request: Request, next: Next) -> Response {
    let route = request.extensions().get::<MatchedPath>().map_or("files of the app", MatchedPath::as_str);
    let route = format!("{} {route}", if request.method().as_str().len() > 7 { "other" } else { request.method().as_str() });
    let from = Instant::now();
    let answer = next.run(request).await;
    app.metrics.took("http", &route, &format!("{}xx", answer.status().as_u16() / 100), from.elapsed());
    answer
}

pub fn start(app: App) {
    tokio::spawn(async move {
        let every = Duration::from_millis(500);
        loop {
            app.metrics.late[1].store(0, Ordering::Relaxed);
            for _ in 0..120 {
                let from = Instant::now();
                tokio::time::sleep(every).await;
                let late = from.elapsed().saturating_sub(every);
                app.metrics.late[1].fetch_max(u64::try_from(late.as_micros()).unwrap_or(u64::MAX), Ordering::Relaxed);
            }
            app.metrics.late[0].store(app.metrics.late[1].load(Ordering::Relaxed), Ordering::Relaxed);
        }
    });
}

/// What this program holds of the memory, in bytes.
fn memory() -> u64 {
    let said = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    said.lines().find_map(|line| line.strip_prefix("VmRSS:")).and_then(|rest| rest.split_whitespace().next()?.parse::<u64>().ok()).unwrap_or_default() * 1024
}

/// What is measured when someone asks: its name, what it is, and how much.
fn gauges(app: &App) -> [(&'static str, &'static str, f64); 7] {
    [
        ("uptime_seconds", "Seconds since this server started", app.metrics.begun.elapsed().as_secs_f64()),
        ("memory_bytes", "Memory the server holds", memory() as f64),
        ("late_seconds", "How late the server woke up at most, in the last minute or two", app.metrics.late().as_secs_f64()),
        ("connected", "Devices connected now", app.connected() as f64),
        ("database_connections", "Connections to the database", f64::from(app.db.size())),
        ("database_connections_idle", "Of these, the ones not in use", app.db.num_idle() as f64),
        ("peers_connected", "Other servers this one hears from now", app.peers.up() as f64),
    ]
}

/// Which counts there are: how they are called, what of, and the names of what they are told apart by.
const COUNTS: [(&str, &str, &str, [&str; 2]); 5] = [
    ("http", "http_requests_total", "Requests answered", ["route", "status"]),
    ("do", "actions_total", "Things people did", ["action", "result"]),
    ("get", "queries_total", "Things apps asked for", ["query", "result"]),
    ("push", "pushes_total", "Notifications sent through push services", ["result", ""]),
    ("errors", "errors_total", "Errors in the server and in browsers", ["source", ""]),
];

/// In Prometheus's own words.
pub fn prometheus(app: &App) -> String {
    let mut out = String::new();
    let quoted = |text: &str| text.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n");
    let counts = app.metrics.counts.lock().unwrap_or_else(PoisonError::into_inner).clone();
    for (what, called, help, [one, other]) in COUNTS {
        let _ = writeln!(out, "# HELP purrlor_{called} {help}\n# TYPE purrlor_{called} counter");
        for ((_, which, how), count) in counts.iter().filter(|((of, ..), _)| *of == what) {
            let other = if other.is_empty() { String::new() } else { format!(",{other}=\"{}\"", quoted(how)) };
            let _ = writeln!(out, "purrlor_{called}{{{one}=\"{}\"{other}}} {count}", quoted(which));
        }
    }
    let times = app.metrics.times.lock().unwrap_or_else(PoisonError::into_inner).clone();
    for (what, called, help, label) in [("http", "http_request_seconds", "How long requests took", "route"), ("do", "action_seconds", "How long doing things took", "action"), ("get", "query_seconds", "How long finding things took", "query")] {
        let _ = writeln!(out, "# HELP purrlor_{called} {help}\n# TYPE purrlor_{called} histogram");
        for ((_, which), times) in times.iter().filter(|((of, _), _)| *of == what) {
            let which = quoted(which);
            for (step, so_far) in STEPS.iter().zip(times.steps) {
                let _ = writeln!(out, "purrlor_{called}_bucket{{{label}=\"{which}\",le=\"{step}\"}} {so_far}");
            }
            let _ = writeln!(out, "purrlor_{called}_bucket{{{label}=\"{which}\",le=\"+Inf\"}} {0}\npurrlor_{called}_sum{{{label}=\"{which}\"}} {1:.6}\npurrlor_{called}_count{{{label}=\"{which}\"}} {0}", times.count, times.seconds);
        }
    }
    for (called, help, value) in gauges(app) {
        let _ = writeln!(out, "# HELP purrlor_{called} {help}\n# TYPE purrlor_{called} gauge\npurrlor_{called} {value}");
    }
    out
}

fn long(seconds: f64) -> String {
    let minutes = seconds as u64 / 60;
    match (minutes / 1440, minutes / 60 % 24, minutes % 60) {
        (0, 0, minutes) => format!("{minutes} min"),
        (0, hours, minutes) => format!("{hours} h {minutes} min"),
        (days, hours, _) => format!("{days} d {hours} h"),
    }
}

fn short(seconds: Option<f64>) -> String {
    match seconds {
        None => "over 10 s".into(),
        Some(seconds) if seconds >= 1.0 => format!("{seconds} s"),
        Some(seconds) => format!("{} ms", (seconds * 1000.0).round()),
    }
}

/// In words, for a person.
pub fn words(app: &App) -> String {
    let mut out = String::new();
    let [(.., up), (.., memory), (.., late), (.., connected), (.., pool), (.., idle), (.., peers)] = gauges(app);
    let _ = writeln!(out, "up {}, using {:.0} MB of memory, at most {:.0} ms late in the last minute", long(up), memory / 1e6, late * 1000.0);
    let _ = writeln!(out, "connected: {connected} devices, {peers} other servers, {pool} connections to the database ({idle} idle)");
    let counts = app.metrics.counts.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let times = app.metrics.times.lock().unwrap_or_else(PoisonError::into_inner).clone();
    for (what, title) in [("http", "requests"), ("do", "things done"), ("get", "things asked for")] {
        let (mut all, mut ends) = (Vec::new(), BTreeMap::<&str, u64>::new());
        for ((_, _, how), count) in counts.iter().filter(|((of, ..), _)| *of == what) {
            *ends.entry(how).or_default() += count;
        }
        all.extend(times.iter().filter(|((of, _), _)| *of == what));
        all.sort_by_key(|(_, times)| std::cmp::Reverse(times.count));
        let ended: Vec<String> = ends.iter().map(|(how, count)| format!("{count} {how}")).collect();
        let _ = writeln!(out, "\n{title}: {}{}", ends.values().sum::<u64>(), if ended.is_empty() { String::new() } else { format!(" ({})", ended.join(", ")) });
        for ((_, which), times) in all.into_iter().take(10) {
            let broken: u64 = counts.iter().filter(|((of, one, how), _)| *of == what && one == which && (how == "5xx" || how == "ServerError")).map(|(_, count)| count).sum();
            let _ = writeln!(out, "  {:>7}  {which}: half within {}, 95% within {}{}", times.count, short(times.within(0.5)), short(times.within(0.95)), if broken == 0 { String::new() } else { format!(", {broken} failed") });
        }
    }
    for (what, title) in [("push", "notifications through push services"), ("errors", "errors")] {
        let all: Vec<String> = counts.iter().filter(|((of, ..), _)| *of == what).map(|((_, which, _), count)| format!("{count} {which}")).collect();
        let _ = writeln!(out, "\n{title}: {}", if all.is_empty() { "none".into() } else { all.join(", ") });
    }
    out
}

/// What opens the numbers.
pub async fn token(app: &App) -> sqlx::Result<String> {
    let key: Uuid = sqlx::query_scalar("select metrics_key from settings").fetch_one(&app.db).await?;
    Ok(sign(app, "metrics", &[&Id(key).to_string()]))
}

pub async fn new_token(app: &App) -> sqlx::Result<String> {
    sqlx::query("update settings set metrics_key = gen_random_uuid()").execute(&app.db).await?;
    crate::admin::note(&app.db, None, "new token for the numbers", None, "").await?;
    token(app).await
}

/// `GET /api/v1/metrics`
pub async fn serve(State(app): State<App>, headers: HeaderMap) -> Result<Response> {
    let said = headers.get(header::AUTHORIZATION).and_then(|said| said.to_str().ok()).and_then(|said| said.strip_prefix("Bearer ")).ok_or(Code::NotFound)?;
    if !bool::from(said.as_bytes().ct_eq(token(&app).await?.as_bytes())) {
        return Err(Code::NotFound.into());
    }
    Ok(([(header::CONTENT_TYPE, "text/plain; version=0.0.4; charset=utf-8"), (header::CACHE_CONTROL, "no-store")], prometheus(&app)).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_end_before_what_is_inside() {
        #[derive(Debug)]
        #[allow(dead_code)]
        enum Thing {
            Plain,
            Full { text: String },
            Pair(u8),
        }
        assert_eq!([name(&Thing::Plain), name(&Thing::Full { text: "x".into() }), name(&Thing::Pair(1))], ["Plain", "Full", "Pair"]);
    }

    #[test]
    fn how_fast_it_was() {
        let metrics = Metrics::default();
        for ms in [3, 3, 3, 40, 20_000] {
            metrics.took("do", "X", "Ok", Duration::from_millis(ms));
        }
        let times = metrics.times.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let times = &times[&("do", "X".to_owned())];
        assert_eq!((times.count, times.within(0.5), times.within(0.8), times.within(0.95)), (5, Some(0.005), Some(0.05), None));
    }
}
