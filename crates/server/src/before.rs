//! What still points at the Purrlor before this one once its address is this server's: links people shared, and the
//! installed apps, which only open a server that looks like the old one. `docs/switching.md`.
use axum::{Json, extract::{Request, State}, http::Method, middleware::Next, response::{IntoResponse, Redirect, Response}};
use percent_encoding::percent_decode_str;
use reqwest::Url;
use serde_json::{Value, json};

use crate::{App, import::{invite_of, name_of, post_of}};

/// The first desktop and Android apps read this before they open a server. All they look for is `homeserver`.
pub async fn config() -> Json<Value> {
    Json(json!({ "homeserver": "" }))
}

/// Where an address of the old app is now. `was` is what people's names ended in there, if it isn't what they do here.
fn now(path: &str, query: &str, was: Option<&str>) -> Option<String> {
    if path == "/" {
        let asked = Url::parse(&format!("https://old/?{query}")).ok()?;
        let room = asked.query_pairs().find(|(key, _)| key == "invite")?.1;
        return room.starts_with('!').then(|| format!("/invite/{}", invite_of(&room)));
    }
    if path.trim_end_matches('/') == "/feed" {
        return Some("/everyone".into());
    }
    // `/@name`, `/@name/post/$id` and things on someone's page, which have no address of their own here.
    let mut parts = path.strip_prefix("/@")?.split('/').map(|part| percent_decode_str(part).decode_utf8_lossy());
    let who = parts.next().filter(|who| !who.is_empty())?;
    if parts.next().is_some_and(|kind| kind == "post") && let Some(event) = parts.next().filter(|event| event.starts_with('$')) {
        return Some(format!("/p/{}", post_of(&event)));
    }
    let who = match who.split_once(':') {
        Some((name, server)) if was.is_some_and(|was| server.eq_ignore_ascii_case(was)) => name_of(name),
        // Checked as an address, since it ends up in one.
        Some((name, server)) => format!("{}:{}", name_of(name), Url::parse(&format!("https://{server}")).ok()?.host_str()?),
        None => name_of(&who),
    };
    Some(format!("/u/{who}"))
}

/// Sends those who follow an old link on. For a while only: the browser is not to remember it.
pub async fn links(State(app): State<App>, request: Request, next: Next) -> Response {
    let to = (request.method() == Method::GET).then(|| now(request.uri().path(), request.uri().query().unwrap_or_default(), app.config.old_name.as_deref())).flatten();
    match to {
        Some(to) => Redirect::to(&to).into_response(),
        None => next.run(request).await,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn old_links_lead_somewhere() {
        let there = |address: &str| {
            let (path, query) = address.split_once('?').unwrap_or((address, ""));
            now(path, query, Some("matrix.purr.example"))
        };
        let is = |address: &str, to: &str| assert_eq!(there(address).as_deref(), Some(to), "{address}");
        is("/@mochi", "/u/mochi");
        is("/@mochi/", "/u/mochi");
        is("/@Felix%3DCat", "/u/felix_cat");
        is("/@felix=cat", "/u/felix_cat");
        is("/@Felix%3DCat:matrix.purr.example", "/u/felix_cat");
        is("/@friend:other.example", "/u/friend:other.example");
        is("/@friend%3Aother.example", "/u/friend:other.example");
        is("/@mochi/music/abc/2", "/u/mochi");
        is("/@mochi/video/0123456789abcdef", "/u/mochi");
        is("/feed", "/everyone");
        // The same one, however it was written.
        let post = there("/@mochi/post/$abc-1").unwrap();
        assert!(post.starts_with("/p/") && post.len() == 39, "{post}");
        is("/@mochi/post/%24abc-1?room=!r", &post);
        let invite = there("/?invite=!room&via=purr.example").unwrap();
        assert!(invite.starts_with("/invite/") && invite.len() == 44, "{invite}");
        is("/?via=purr.example&invite=%21room", &invite);
        // The app's own addresses, and what nobody should be sent to.
        for own in ["/", "/?look=1", "/?invite=https://evil.example", "/home", "/u/mochi", "/invite/x", "/@", "/@/post/$a", "/@a:"] {
            assert_eq!(there(own), None, "{own}");
        }
        for odd in ["/@a:%2F%2Fevil.example", "/@%0d%0aSet-Cookie:x", "/@..%2F..%2Fapi", "/@a%22%3E:other.example/x"] {
            assert!(there(odd).is_none_or(|to| to.starts_with("/u/") && to.bytes().skip(3).all(|byte| byte.is_ascii_alphanumeric() || b"._-:".contains(&byte))), "{odd}: {:?}", there(odd));
        }
    }
}
