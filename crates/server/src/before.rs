//! What still points at the Purrlor before this one once its address is this server's: links people shared, and the
//! installed apps, which only open a server that looks like the old one. `docs/switching.md`.
use axum::{Json, extract::{Request, State}, http::Method, middleware::Next, response::{IntoResponse, Redirect, Response}};
use percent_encoding::percent_decode_str;
use reqwest::Url;
use serde_json::{Value, json};

use crate::{App, error::Result, import::{invite_of, is_old_key, name_of, post_of}};

/// The first desktop and Android apps read this before they open a server. All they look for is `homeserver`.
pub async fn config() -> Json<Value> {
    Json(json!({ "homeserver": "" }))
}

/// Where an address of the old app is now.
struct Lead {
    to: String,
    /// What it pointed at on the page of someone of this server, by name. The importer noted where that is.
    thing: Option<(String, String)>,
}

impl From<String> for Lead {
    fn from(to: String) -> Self {
        Self { to, thing: None }
    }
}

/// `was` is what people's names ended in there, if it isn't what they do here.
fn now(path: &str, query: &str, was: Option<&str>) -> Option<Lead> {
    if path == "/" {
        let asked = Url::parse(&format!("https://old/?{query}")).ok()?;
        let room = asked.query_pairs().find(|(key, _)| key == "invite")?.1;
        return room.starts_with('!').then(|| format!("/invite/{}", invite_of(&room)).into());
    }
    if path.trim_end_matches('/') == "/feed" {
        return Some("/everyone".to_owned().into());
    }
    // `/@name`, `/@name/post/$id`, and things on someone's page such as `/@name/music/$album/3`.
    let mut parts = path.strip_prefix("/@")?.split('/').map(|part| percent_decode_str(part).decode_utf8_lossy());
    let who = parts.next().filter(|who| !who.is_empty())?;
    let (kind, key) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
    if kind == "post" && key.starts_with('$') {
        return Some(format!("/p/{}", post_of(&key)).into());
    }
    let number = parts.next().filter(|number| !number.is_empty());
    let thing = (matches!(&*kind, "music" | "art" | "commissions" | "video") && is_old_key(&key)).then(|| match number {
        Some(number) if number.len() <= 4 => format!("{kind}/{key}/{number}"),
        _ => format!("{kind}/{key}"),
    });
    let who = match who.split_once(':') {
        Some((name, server)) if was.is_some_and(|was| server.eq_ignore_ascii_case(was)) => name_of(name),
        // Checked as an address, since it ends up in one.
        Some((name, server)) => format!("{}:{}", name_of(name), Url::parse(&format!("https://{server}")).ok()?.host_str()?),
        None => name_of(&who),
    };
    Some(Lead { to: format!("/u/{who}"), thing: thing.filter(|_| !who.contains(':')).map(|thing| (who, thing)) })
}

/// Where that thing is. The record of a song that didn't come along is better than nothing.
async fn found(app: &App, name: &str, thing: &str) -> Result<Option<String>> {
    let whole = thing.split('/').take(2).collect::<Vec<_>>().join("/");
    Ok(sqlx::query_scalar("select l.leads from old_links l join accounts a on a.id = l.account where a.name = $1 and l.what in ($2, $3) order by length(l.what) desc limit 1")
        .bind(name).bind(thing).bind(whole).fetch_optional(&app.db).await?)
}

/// Sends those who follow an old link on. For a while only: the browser is not to remember it.
pub async fn links(State(app): State<App>, request: Request, next: Next) -> Response {
    let to = (request.method() == Method::GET).then(|| now(request.uri().path(), request.uri().query().unwrap_or_default(), app.config.old_name.as_deref())).flatten();
    let Some(Lead { mut to, thing }) = to else { return next.run(request).await };
    if let Some((name, thing)) = thing {
        match found(&app, &name, &thing).await {
            Ok(Some(there)) => to = there,
            Ok(None) => {}
            // Their page is near enough.
            Err(error) => tracing::warn!("an old link: {error:?}"),
        }
    }
    Redirect::to(&to).into_response()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn old_links_lead_somewhere() {
        let there = |address: &str| {
            let (path, query) = address.split_once('?').unwrap_or((address, ""));
            now(path, query, Some("matrix.purr.example")).map(|lead| lead.to)
        };
        let thing = |address: &str| now(address, "", Some("matrix.purr.example")).and_then(|lead| lead.thing).map(|(name, thing)| format!("{name} {thing}"));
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
        for (address, what) in [("/@mochi/music/abc/2", "mochi music/abc/2"), ("/@Mochi:matrix.purr.example/art/a0", "mochi art/a0"), ("/@mochi/video/0123456789abcdef", "mochi video/0123456789abcdef"), ("/@mochi/commissions/t/", "mochi commissions/t")] {
            assert_eq!(thing(address).as_deref(), Some(what));
        }
        // Someone elsewhere, what has no place here, and what was never a link.
        for none in ["/@friend:other.example/music/abc", "/@mochi/live/0123456789abcdef", "/@mochi/music/", "/@mochi/music/a%2Fb", "/@mochi/post/$abc"] {
            assert_eq!(thing(none), None, "{none}");
        }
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
