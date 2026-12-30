//! What the Android app tells the screens, read. Nothing here needs a phone, so it is tested on any computer.
use serde::Deserialize;

use crate::state::{At, invite_in};

/// One piece of news from the app (crates/deploy/android). Each holds one of these.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct News {
    /// A notification was tapped: a place in the app.
    pub open: Option<String>,
    /// A link to a Purrlor site was opened.
    pub link: Option<String>,
    /// The browser came back from signing in.
    pub code: Option<String>,
    /// A button of the call's notification.
    pub call: Option<String>,
    /// How notifications stand on this phone.
    pub push: Option<Push>,
    /// Something was shared into Purrlor.
    pub share: Option<Share>,
    /// The icon's "Change server".
    pub change: bool,
    /// Something to say, and whether it went wrong.
    pub said: Option<String>,
    pub bad: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Push {
    /// "on", "off" or "denied".
    pub state: String,
    /// Whether there is an app that can wake Purrlor when it is closed.
    pub distributor: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Share {
    pub subject: String,
    pub text: String,
    pub files: Vec<Shared>,
}

/// A file that was shared, which the app has copied into its cache.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, serde::Serialize)]
#[serde(default)]
pub struct Shared {
    /// What it is called in the cache.
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub size: u64,
}

impl Share {
    /// What goes into the box: the subject and the text, each on its own line. Many apps put the one in the other,
    /// so it isn't said twice.
    pub fn words(&self) -> String {
        let (subject, text) = (self.subject.trim(), self.text.trim());
        let subject = if text.contains(subject) { "" } else { subject };
        [subject, text].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n")
    }

    pub fn is_empty(&self) -> bool {
        self.words().is_empty() && self.files.is_empty()
    }
}

/// Where a link leads in the app of someone signed in to the server at `origin`. `None` if it isn't for the app:
/// a browser shows it then.
pub fn place_of_link(link: &str, origin: &str) -> Option<String> {
    let (scheme, rest) = link.split_once("://")?;
    let (host, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    let path = path.split(['?', '#']).next().unwrap_or_default();
    let ours = origin.split_once("://").is_some_and(|(_, there)| there.eq_ignore_ascii_case(host));
    if ours {
        let place = At::read(path);
        // Signing another app in is for the browser, where the person can see what they do.
        return (place != At::Connect).then(|| place.path());
    }
    // Another server's invite can be taken from here: our own server asks that one.
    if scheme == "https" && path.starts_with("/invite/") {
        let (invite, server) = invite_in(&format!("{scheme}://{host}{path}"), origin)?;
        return Some(At::Invite(invite, server).path());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0199e5e0-0000-7000-8000-000000000001";

    #[test]
    fn a_share_says_nothing_twice() {
        let share = |subject: &str, text: &str| Share { subject: subject.into(), text: text.into(), files: vec![] }.words();
        assert_eq!(share("Cats", "https://example.org/cats"), "Cats\nhttps://example.org/cats");
        assert_eq!(share("Cats", "Cats are great"), "Cats are great");
        assert_eq!(share("", "  look  "), "look");
        assert_eq!(share("Cats", ""), "Cats");
        assert!(Share::default().is_empty());
        assert!(!Share { files: vec![Shared::default()], ..Share::default() }.is_empty());
    }

    #[test]
    fn links_to_ones_own_server_open_in_the_app() {
        let at = |link: &str| place_of_link(link, "https://purr.example");
        assert_eq!(at(&format!("https://purr.example/s/{ID}/{ID}")), Some(format!("/s/{ID}/{ID}")));
        assert_eq!(at(&format!("https://PURR.example/p/{ID}?from=a#b")), Some(format!("/p/{ID}")));
        assert_eq!(at("https://purr.example"), Some("/".into()));
        assert_eq!(at("https://purr.example/u/mochi"), Some("/u/mochi".into()));
        assert_eq!(at("https://purr.example/connect?challenge=x&app=android"), None);
        assert_eq!(at("https://elsewhere.example/u/mochi"), None);
        // A name that begins like ours, or has ours before an @, is another server.
        assert_eq!(at("https://purr.example.evil/u/mochi"), None);
        assert_eq!(at("https://purr.example@evil.example/u/mochi"), None);
        assert_eq!(at(&format!("https://other.example/invite/{ID}")), Some(format!("/invite/{ID}@other.example")));
        assert_eq!(at("not a link"), None);
    }

    #[test]
    fn news_reads() {
        let news: News = serde_json::from_str(r#"{"share":{"text":"hi","files":[{"id":"0","name":"a.png","type":"image/png","size":3}]}}"#).unwrap_or_default();
        assert_eq!(news.share.map(|share| share.files[0].kind.clone()), Some("image/png".into()));
        let news: News = serde_json::from_str(r#"{"push":{"state":"on","distributor":true}}"#).unwrap_or_default();
        assert_eq!(news.push, Some(Push { state: "on".into(), distributor: true }));
    }
}
