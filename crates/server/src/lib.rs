//! The Purrlor server. `docs/protocol.md` says what it speaks.
mod actions;
pub mod admin;
mod android;
mod auth;
mod before;
mod calendar;
mod directory;
mod config;
mod drafts;
mod embed;
mod error;
pub mod errors;
mod guard;
mod here;
mod hooks;
mod hub;
mod import;
mod listen;
mod live;
mod log;
mod manage;
mod mail;
mod media;
pub mod metrics;
mod mine;
mod notify;
mod outgoing;
mod pages;
mod peers;
mod posts;
mod public;
mod push;
mod queries;
mod read;
mod settings;
mod stories;
mod streams;
pub mod takedown;
mod terms;
mod tries;
mod voice;
mod web;
mod words;

use std::{net::SocketAddr, ops::Deref, sync::Arc, time::Duration};

use axum::{Router, middleware, routing::{get, patch, post}, serve::ListenerExt};
use purrlor_protocol::{Code, Id};
use sqlx::{PgPool, postgres::PgConnectOptions};
use tokio::{net::TcpListener, sync::mpsc};
use webauthn_rs::prelude::{Webauthn, WebauthnBuilder};

pub use auth::make_admin;
pub use config::{Config, Limits, Livekit, Mediamtx};
pub use error::Error;
pub use import::{Ask, Kept, Tally, import};
pub use log::{drop_old, restored};
/// Other servers, for the command line.
pub use peers::{relay, Known, add as add_peer, ask_about, fingerprint_of, known as peers, own as own_peer, remove as remove_peer, share as share_with_peer};

/// How the server connects to its database. PostgreSQL compiles a query that it takes for a long one before it runs
/// it, which costs far more than it saves with pages of twenty posts.
pub fn connection(options: PgConnectOptions) -> PgConnectOptions {
    options.options([("jit", "off")])
}

/// Links to a post or a person, which get the app's page with what other sites show of them.
fn link_pages(folder: std::sync::Arc<std::path::Path>) -> Router<App> {
    use axum::{extract::{Path as Parts, State}, response::IntoResponse};
    async fn give(app: App, folder: &std::path::Path, address: String, link: public::Link) -> axum::response::Response {
        match public::page(&app, folder, &address, link).await {
            Ok(html) => web::page(html, app.peers.policy()),
            Err(error) => error.into_response(),
        }
    }
    let (other, third, fourth) = (folder.clone(), folder.clone(), folder.clone());
    Router::new()
        .route("/u/{name}/{what}/{key}", get(move |State(app): State<App>, auth::sessions::Address(address): auth::sessions::Address, Parts((name, what, key)): Parts<(String, String, String)>| async move { give(app, &fourth, address, public::Link::Thing(name, what, key)).await }))
        .route("/live/{id}", get(move |State(app): State<App>, auth::sessions::Address(address): auth::sessions::Address, Parts(id): Parts<String>| async move { give(app, &third, address, public::Link::Stream(id)).await }))
        .route("/p/{id}", get(move |State(app): State<App>, auth::sessions::Address(address): auth::sessions::Address, Parts(id): Parts<String>| async move { give(app, &folder, address, public::Link::Post(id)).await }))
        .route("/u/{name}", get(move |State(app): State<App>, auth::sessions::Address(address): auth::sessions::Address, Parts(name): Parts<String>| async move { give(app, &other, address, public::Link::Person(name)).await }))
}

/// What a running server calls itself to the database, so that nobody works on it at the same time.
pub const RUNNING: &str = "purrlor-server";

/// What the background is told to do.
type Waiting = (mpsc::Receiver<notify::Job>, mpsc::UnboundedReceiver<voice::Job>, mpsc::UnboundedReceiver<streams::Job>);

/// Everything a request may need. Cheap to clone.
#[derive(Clone)]
pub struct App(Arc<Inner>);

pub struct Inner {
    config: Config,
    /// What an admin set in the app, over `config`.
    settings: settings::Settings,
    db: PgPool,
    hub: hub::Hub,
    here: here::People,
    webauthn: Webauthn,
    tickets: auth::Tickets,
    joining: auth::Joining,
    buckets: tries::Buckets,
    guesses: tries::Guesses,
    nobody: String,
    /// Held while reading a Space's shape again, so that everyone connected doesn't do it at once.
    shaping: tokio::sync::Mutex<()>,
    files: media::Files,
    embeds: embed::Embeds,
    push: push::Push,
    notifier: notify::Notifier,
    voice: voice::Voice,
    streams: streams::Streams,
    peers: peers::Peers,
    metrics: metrics::Metrics,
}

impl Deref for App {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}

impl App {
    /// Brings the database up to this version and gets ready to serve.
    pub async fn new(config: Config, db: PgPool) -> Result<Self, String> {
        let (app, waiting) = Self::build(config, db).await?;
        notify::start(app.clone(), waiting.0);
        calendar::start(app.clone());
        voice::start(app.clone(), waiting.1);
        streams::start(app.clone(), waiting.2);
        peers::start(app.clone());
        here::start(app.clone());
        admin::start(app.clone());
        errors::start(app.clone());
        metrics::start(app.clone());
        Ok(app)
    }

    /// The same without anything going on in the background, to work on what is stored.
    async fn idle(config: Config, db: PgPool) -> Result<Self, String> {
        Ok(Self::build(config, db).await?.0)
    }

    async fn build(config: Config, db: PgPool) -> Result<(Self, Waiting), String> {
        sqlx::migrate!().run(&db).await.map_err(|error| format!("the database can't be brought up to date: {error}"))?;
        let host = config.origin.host_str().ok_or("PURRLOR_ORIGIN has no host")?;
        let webauthn = WebauthnBuilder::new(host, &config.origin).and_then(|builder| builder.rp_name("Purrlor").build()).map_err(|error| format!("passkeys can't be set up: {error}"))?;
        let nobody = auth::nobody().await.map_err(|error| format!("{:?}", error.0))?;
        let files = media::Files::new(&config.media)?;
        let sites = guard::TestSites::default();
        let way = outgoing::Way::new(&config, sites.clone())?;
        let embeds = embed::Embeds::new(&way, sites.clone())?;
        let push = push::Push::new(&config.secret, &config.origin, &way, sites)?;
        let (notifier, jobs) = notify::Notifier::new();
        let (voice, rooms) = voice::Voice::new(config.voice.clone())?;
        let (streams, about) = streams::Streams::new(config.streams.as_ref())?;
        let peers = peers::Peers::new(&config, way)?;
        let settings = settings::Settings::new(&config, &db).await.map_err(|error| format!("the settings: {error}"))?;
        let app = Self(Arc::new(Inner { config, settings, db, hub: Default::default(), here: Default::default(), webauthn, tickets: Default::default(), joining: Default::default(), buckets: Default::default(), guesses: Default::default(), nobody, shaping: Default::default(), files, embeds, push, notifier, voice, streams, peers, metrics: Default::default() }));
        Ok((app, (jobs, rooms, about)))
    }

    /// An account's name as everyone sees it. Someone of another server is stored with it: `luna:other.example`.
    fn full_name(&self, name: &str) -> String {
        if name.contains(':') { format!("@{name}") } else { format!("@{name}:{}", self.config.domain) }
    }

    /// A file of ours as others name it.
    fn media_name(&self, hash: &str) -> String {
        format!("{}/{hash}", self.config.domain)
    }

    /// How an account is stored that is written `mochi`, `@mochi`, `@mochi:purr.example` or `@luna:other.example`.
    fn stored_name(&self, name: &str) -> String {
        let name = name.trim_start_matches('@').to_lowercase();
        match name.split_once(':') {
            Some((name, server)) if server == self.config.domain => name.to_owned(),
            _ => name,
        }
    }

    /// Tells whoever looks at someone that they have another name or picture, by their stored name.
    async fn faced(&self, name: &str) {
        let spaces = sqlx::query_scalar::<_, sqlx::types::Uuid>("select m.space from members m join accounts a on a.id = m.account where a.name = $1").bind(name).fetch_all(&self.db).await;
        let spaces: Vec<Id> = spaces.unwrap_or_default().into_iter().map(Id).collect();
        self.notifier.renamed(&spaces);
        self.hub.faced(name, &spaces);
    }

    /// Takes the connection to look with: in the middle of a change that has to be the change's own. Waiting for a
    /// second one while holding the first stops everything once enough do it at once.
    async fn who_is(&self, db: impl sqlx::PgExecutor<'_>, account: Id) -> error::Result<String> {
        let name: Option<String> = sqlx::query_scalar("select name from accounts where id = $1").bind(account.0).fetch_optional(db).await?;
        Ok(self.full_name(&name.ok_or(Code::NotFound)?))
    }

    /// Lets embeds reach one test page on this machine, under a made-up name. Only builds for tests have this:
    /// the feature is off in the server that ships.
    #[cfg(feature = "test-sites")]
    pub fn add_test_site(&self, name: &str, address: SocketAddr) {
        self.embeds.sites.add(name, address);
    }

    pub fn connected(&self) -> usize {
        self.hub.connected()
    }

    /// Serves until `stop` is done. Then connected apps are told to come back in a moment.
    pub async fn serve(self, listener: TcpListener, stop: impl Future<Output = ()> + Send + 'static) -> std::io::Result<()> {
        let app = self.clone();
        let stop = async move {
            stop.await;
            app.peers.close();
            app.hub.stop(hub::Stop::Going, |_, _| true);
        };
        // Or the second of two small frames waits 40 ms for the first to be confirmed.
        let listener = listener.tap_io(|socket| drop(socket.set_nodelay(true)));
        axum::serve(listener, self.clone().router().into_make_service_with_connect_info::<SocketAddr>()).with_graceful_shutdown(stop).await?;
        // Live connections aren't counted above. Give them a moment to say so.
        for _ in 0..50 {
            if self.connected() == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Ok(())
    }

    fn router(self) -> Router {
        let peers = self.clone();
        let web = self.config.web.as_deref().map(|folder| web::files(folder, move || peers.peers.policy())).unwrap_or_default();
        let pages = self.config.web.clone().map(|folder| link_pages(folder.into())).unwrap_or_default();
        Router::new()
            .route("/api/v1/server", get(about))
            .route("/api/v1/public/feed", get(public::feed))
            .route("/api/v1/public/posts/{id}", get(public::post))
            .route("/api/v1/public/profiles/{name}", get(public::profile))
            .route("/api/v1/public/streams", get(public::streams))
            .route("/api/v1/public/streams/{id}", get(public::stream))
            .route("/api/v1/public/online", get(public::online))
            .route("/api/v1/auth/public-page", get(public::switch).put(public::set_switch))
            // A page may have hundreds of pictures, each with what is said about it.
            .route("/api/v1/auth/page-draft", get(drafts::read).put(drafts::write).delete(drafts::drop).layer(axum::extract::DefaultBodyLimit::max(2 * pages::PAGE)))
            .merge(pages)
            .route("/api/v1/live", get(live::connect))
            .route("/healthz", get(healthy))
            .route("/api/v1/errors", post(errors::report))
            .route("/api/v1/metrics", get(metrics::serve))
            .route("/config.json", get(before::config))
            .route("/terms.html", get(terms::page))
            .route("/api/v1/terms", get(terms::told))
            .nest("/api/v1/auth", auth::routes())
            .nest("/api/v1/admin", manage::routes())
            .route("/api/v1/voice/news", post(voice::news))
            .route("/api/v1/voice/leave", post(voice::gone))
            .route("/api/v1/streams/door", post(streams::door))
            .route("/api/v1/streams/watch/{ticket}/{file}", get(streams::watch))
            .route("/api/v1/streams/replay/{ticket}/{part}", get(streams::replay))
            .route("/api/v1/streams/whip/{account}", post(streams::whip).options(streams::preflight))
            .route("/api/v1/streams/whip/{account}/{session}", patch(streams::whip_on).delete(streams::whip_on).options(streams::preflight))
            .nest("/api/v1/push", push::routes())
            .route("/api/v1/webhooks/{id}/{token}", post(hooks::post))
            .route("/api/webhooks/{room}/{id}/{token}", post(hooks::post_old))
            .route("/api/v1/media", post(media::upload).options(media::preflight))
            .route("/media/{server}/{hash}", get(media::serve))
            .merge(peers::routes())
            .merge(android::routes())
            .nest("/api", Router::new().fallback(async || error::Error::from(Code::NotFound)))
            .merge(web.layer(middleware::from_fn_with_state(self.clone(), before::links)))
            .layer(axum::extract::DefaultBodyLimit::max(64 * 1024))
            .layer(middleware::from_fn_with_state(self.clone(), auth::sessions::only_our_site))
            .layer(middleware::from_fn_with_state(self.clone(), metrics::measure))
            .with_state(self)
    }

    /// Looks right now whether an admin has approved or removed another server.
    pub async fn look_at_peers(&self) {
        if let Err(error) = peers::look(self).await {
            tracing::warn!("other servers: {:?}", error.0);
        }
    }

    /// Asks the relays whose turn it is right now.
    pub async fn look_at_relays(&self) {
        if let Err(error) = self.peers.relays.round(self).await {
            tracing::warn!("relays: {:?}", error.0);
        }
    }

    /// What pages of the web app may load and connect to.
    pub fn policy(&self) -> String {
        self.peers.policy().to_str().unwrap_or_default().to_owned()
    }

    /// Whether the connection to another server stands.
    pub fn follows(&self, server: &str) -> bool {
        self.peers.find(server).is_some_and(|peer| peer.is_up())
    }

    /// Clears out what is too old. Run it every hour or so.
    pub async fn tidy(&self) -> sqlx::Result<()> {
        let (events, sessions) = (drop_old(&self.db).await?, auth::sessions::drop_old(&self.db).await?);
        // Views are remembered for a day, and stories last one.
        sqlx::query("delete from post_views where day < $1").bind((log::now() / (24 * 60 * 60 * 1000)) as i32).execute(&self.db).await?;
        sqlx::query(concat!("with over as (delete from stories s where not ", stories::live!("s"), " returning id) insert into posts_gone (id) select id from over on conflict do nothing")).execute(&self.db).await?;
        peers::tidy(self).await.map_err(|error| sqlx::Error::Protocol(format!("{error:?}")))?;
        streams::tidy(self).await.map_err(|error| sqlx::Error::Protocol(format!("{error:?}")))?;
        let files = media::tidy(self).await.map_err(|error| sqlx::Error::Protocol(format!("{error:?}")))?;
        tracing::info!(events, sessions, files, "dropped what was too old");
        Ok(())
    }
}

/// What an app needs to know before anyone has signed in.
async fn about(axum::extract::State(app): axum::extract::State<App>) -> axum::Json<serde_json::Value> {
    let settings = app.settings.now();
    axum::Json(serde_json::json!({ "domain": app.config.domain, "protocol": purrlor_protocol::PROTOCOL, "sign_up": settings.sign_up, "sign_up_code": !settings.sign_up_code.is_empty(), "sign_up_email": settings.sign_up_email, "old_app": app.config.old_app }))
}

async fn healthy(axum::extract::State(app): axum::extract::State<App>) -> error::Result<&'static str> {
    sqlx::query("select 1").execute(&app.db).await?;
    Ok("ok")
}
