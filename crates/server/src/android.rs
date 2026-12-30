//! `/.well-known/assetlinks.json`: the server's word that the Android app may open links to it. Made from
//! `PURRLOR_ANDROID_PACKAGE` and `PURRLOR_ANDROID_CERT_SHA256` (the SHA-256 fingerprints of the keys the app is
//! signed with, separated by commas or spaces). Without both there is no such page.
use axum::{Router, http::header, routing::get};
use serde_json::json;

use crate::App;

fn package_ok(name: &str) -> bool {
    let parts: Vec<&str> = name.split('.').collect();
    parts.len() > 1 && parts.iter().all(|part| part.starts_with(|first: char| first.is_ascii_alphabetic()) && part.chars().all(|letter| letter.is_ascii_alphanumeric() || letter == '_'))
}

fn fingerprint_ok(print: &str) -> bool {
    let parts: Vec<&str> = print.split(':').collect();
    parts.len() == 32 && parts.iter().all(|part| part.len() == 2 && part.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

fn links(package: &str, prints: &str) -> Option<String> {
    if package.is_empty() && prints.is_empty() {
        return None;
    }
    let found: Vec<String> = prints.split([',', ' ']).filter(|print| !print.is_empty()).map(str::to_ascii_uppercase).collect();
    if !package_ok(package) || found.is_empty() || !found.iter().all(|print| fingerprint_ok(print)) {
        tracing::warn!("PURRLOR_ANDROID_PACKAGE and PURRLOR_ANDROID_CERT_SHA256 must be a package name and SHA-256 fingerprints: links won't open in the app");
        return None;
    }
    Some(json!([{ "relation": ["delegate_permission/common.handle_all_urls"], "target": { "namespace": "android_app", "package_name": package, "sha256_cert_fingerprints": found } }]).to_string())
}

pub fn routes() -> Router<App> {
    let of = |name: &str| std::env::var(name).unwrap_or_default().trim().to_owned();
    match links(&of("PURRLOR_ANDROID_PACKAGE"), &of("PURRLOR_ANDROID_CERT_SHA256")) {
        Some(body) => Router::new().route("/.well-known/assetlinks.json", get(move || async move { ([(header::CONTENT_TYPE, "application/json")], body) })),
        None => Router::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_package_and_fingerprints_make_the_page() {
        let print = ["a1"; 32].join(":");
        let page = links("net.meowops.purrlor", &format!("{print}, {print}")).unwrap_or_default();
        assert!(page.contains(r#""package_name":"net.meowops.purrlor""#) && page.contains(&print.to_uppercase()), "{page}");
        assert_eq!(links("", ""), None);
        assert_eq!(links("net.meowops.purrlor", ""), None);
        assert_eq!(links("purrlor", &print), None);
        assert_eq!(links("net.1purrlor", &print), None);
        assert_eq!(links("net.meowops.purrlor", "AB:CD"), None);
    }
}
