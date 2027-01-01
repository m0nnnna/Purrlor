//! The web app's files. `dev/web.mjs` makes the folder: names with a hash in them, each with a smaller copy
//! next to it (`.br`).
use std::path::Path;

use axum::{Router, extract::Request, middleware::map_request, http::{HeaderName, HeaderValue, header}, response::{IntoResponse, Redirect, Response}, routing::get};
use crate::config::Livekit;
use tower_http::{services::{ServeDir, ServeFile}, set_header::SetResponseHeaderLayer};

/// Only our own code runs, and nobody can put the app inside their page. `wasm-unsafe-eval` allows WebAssembly
/// and nothing else. Sound and video may come from any site, for a file that a call plays together: the app asks first.
const POLICY: &str = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; font-src 'self'; img-src 'self' data: blob:; \
    media-src 'self' blob: https:; connect-src 'self'{calls}; {frames} manifest-src 'self'; worker-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

/// The players of link embeds are the only pages that may be put inside ours, and only these.
pub fn policy(calls: Option<&Livekit>, others: &[String]) -> HeaderValue {
    // LiveKit's kit asks for the reason over HTTP when it can't connect.
    let own = calls.map(|calls| calls.address.origin().ascii_serialization());
    let calls: String = own.iter().chain(others).map(|at| format!(" {at} {}", at.replacen("ws", "http", 1))).collect();
    let frames = format!("frame-src {}; ", purrlor_protocol::FRAMES.join(" "));
    HeaderValue::from_str(&POLICY.replace("{frames}", &frames).replace("{calls}", &calls)).expect("the policy is plain text")
}

/// The app's page as made for one address, with the same headers as the file.
pub fn page(html: String, policy: HeaderValue) -> Response {
    let headers = [
        (header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8")),
        (header::CACHE_CONTROL, HeaderValue::from_static("no-cache")),
        (header::CONTENT_SECURITY_POLICY, policy),
        (header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
        (header::REFERRER_POLICY, HeaderValue::from_static("no-referrer")),
    ];
    (headers, html).into_response()
}

/// "Not modified since" would be about when a file was made, and a browser can have one from after ours: of the app that
/// had this address before, or of a newer version that was taken back. It would never see ours.
async fn whole(mut asked: Request) -> Request {
    asked.headers_mut().remove(header::IF_MODIFIED_SINCE);
    asked
}

/// Everything that isn't the server's own address. One that isn't a file gets the app, which knows what to show.
pub fn files<S: Clone + Send + Sync + 'static>(folder: &Path, policy: impl Fn() -> HeaderValue + Clone + Send + Sync + 'static) -> Router<S> {
    let app = ServeFile::new(folder.join("index.html")).precompressed_br();
    let header = |name: HeaderName, value: &'static str| SetResponseHeaderLayer::overriding(name, HeaderValue::from_static(value));
    // What has a hash in its name never changes. The rest is asked for again each time.
    let keep = |answer: &Response| {
        let page = answer.headers().get(header::CONTENT_TYPE).is_none_or(|kind| kind.as_bytes().starts_with(b"text/html"));
        Some(HeaderValue::from_static(if page { "no-cache" } else { "public, max-age=3600" }))
    };
    let hashed = Router::new().fallback_service(ServeDir::new(folder.join("app")).precompressed_br()).layer(header(header::CACHE_CONTROL, "public, max-age=31536000, immutable"));
    let home = || get(async || Redirect::to("/")).post(async || Redirect::to("/"));
    Router::new()
        .nest_service("/app", hashed)
        // What is shared into an installed app goes to its service worker (sw.js). It comes here if that is gone.
        .route("/share", home())
        // Where the Purrlor before this one had it: an app that was installed from that goes on sharing to there for a while.
        .route("/share-target", home())
        .fallback_service(ServeDir::new(folder).precompressed_br().fallback(app))
        .layer(map_request(whole))
        .layer(SetResponseHeaderLayer::if_not_present(header::CACHE_CONTROL, keep))
        .layer(SetResponseHeaderLayer::overriding(header::CONTENT_SECURITY_POLICY, move |_: &Response| Some(policy())))
        .layer(header(header::X_CONTENT_TYPE_OPTIONS, "nosniff"))
        .layer(header(header::REFERRER_POLICY, "no-referrer"))
}
