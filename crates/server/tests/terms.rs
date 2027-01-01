//! The server's Terms of Service, as a page and for the app. What the app leaves out of them is in `dev/screens.mjs`.
#![allow(clippy::unwrap_used)]
mod common;

use std::fs;

use common::{Server, server, server_with};
use reqwest::{StatusCode, header};
use serde_json::Value;
use sqlx::PgPool;

const OWN: &str = "<!doctype html><title>Terms</title><main><h1>Our terms</h1><p>Be kind to cats — always.</p><script>alert(1)</script></main>";

async fn page(server: &Server) -> (StatusCode, String) {
    let answer = server.http.get(format!("http://{}/terms.html", server.address)).send().await.unwrap();
    (answer.status(), answer.text().await.unwrap())
}

async fn told(server: &Server) -> (StatusCode, Value) {
    let answer = server.http.get(format!("http://{}/api/v1/terms", server.address)).send().await.unwrap();
    (answer.status(), answer.json().await.unwrap())
}

#[sqlx::test]
async fn without_a_file_it_is_the_sample_which_says_so(db: PgPool) {
    let server = server(db).await;
    let (status, html) = page(&server).await;
    assert_eq!(status, StatusCode::OK);
    assert!(html.contains("<main>") && html.contains("still using the sample terms"), "{html}");
    let (_, about) = told(&server).await;
    assert_eq!((&about["sample"], about["html"].as_str()), (&Value::Bool(true), Some(html.as_str())));
}

#[sqlx::test]
async fn the_servers_own_take_its_place_at_once(db: PgPool) {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("terms.html");
    let there = file.clone();
    // Also in place of a file of the web app with that name.
    let web = tempfile::tempdir().unwrap();
    fs::write(web.path().join("index.html"), "the app").unwrap();
    fs::write(web.path().join("terms.html"), "not these").unwrap();
    let app = web.path().to_owned();
    let server = server_with(db, move |config| (config.terms, config.web) = (Some(there), Some(app))).await;
    assert!(page(&server).await.1.contains("still using the sample terms"), "not written yet");

    fs::write(&file, OWN).unwrap();
    assert_eq!(page(&server).await, (StatusCode::OK, OWN.into()));
    let (_, about) = told(&server).await;
    assert_eq!((&about["sample"], about["html"].as_str()), (&Value::Bool(false), Some(OWN)));

    // A page to read: whatever is in it, nothing runs, and nobody has an old one.
    let answer = server.http.get(format!("http://{}/terms.html", server.address)).send().await.unwrap();
    let header = |name| answer.headers()[name].to_str().unwrap().to_owned();
    assert_eq!(header(header::CONTENT_TYPE), "text/html; charset=utf-8");
    assert_eq!(header(header::CACHE_CONTROL), "no-cache");
    let policy = header(header::CONTENT_SECURITY_POLICY);
    assert!(policy.starts_with("default-src 'none'") && !policy.contains("script-src"), "{policy}");

    fs::write(&file, OWN.replace("kind", "very kind")).unwrap();
    assert!(page(&server).await.1.contains("very kind to cats"));

    // Terms that are there and can't be read aren't the sample: people would agree to something else.
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    assert_eq!(page(&server).await.0, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(told(&server).await.0, StatusCode::INTERNAL_SERVER_ERROR);
}
