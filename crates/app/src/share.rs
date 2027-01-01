//! What another app shares into this one: text, links, pictures and videos, through Android or the browser. They choose
//! the place, and it waits in the box there.
use dioxus::prelude::*;
use purrlor_core::protocol::{Id, Kind, Permission};
use serde::Deserialize;
use serde_json::json;

use crate::{page, state::{App, At, may, use_app}, ui::Dialog};

/// What was shared and has no place yet.
#[derive(Clone, Copy)]
pub struct Sharing(pub Signal<Option<Share>>);

pub fn provide_sharing() {
    let sharing = use_signal(|| None);
    use_context_provider(|| Sharing(sharing));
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

/// Where something that was shared can go.
#[derive(Clone, PartialEq)]
struct Target {
    at: At,
    name: String,
    /// The box's own id, and its text field's.
    form: String,
    field: String,
}

/// `files`: whether there are any, which some channels take from nobody but a few.
fn targets(app: App, files: bool) -> Vec<Target> {
    let me = app.account().map(|account| account.id).unwrap_or(Id(Default::default()));
    let talk = |space: Id, channel: Id, name: String| Target { at: At::Space(space, Some(channel)), name, form: format!("compose-{channel}"), field: format!("write-{channel}") };
    let mut found = vec![Target { at: At::Feed(purrlor_core::protocol::Feed::Home), name: "A new post".into(), form: "post-new".into(), field: "post-new-text".into() }];
    let dms = app.look(|store| store.dms());
    found.extend(dms.into_iter().map(|(space, badge)| talk(space.id, badge.channel.id, crate::dms::title(app, &space, me))));
    for space in app.look(|store| store.spaces()) {
        let Some(place) = app.place(space.id) else { continue };
        for badge in app.channels(space.id) {
            if badge.channel.kind == Kind::Text && may(&place, Permission::MessageSend, Some(&badge.channel)) && (!files || may(&place, Permission::MessageFiles, Some(&badge.channel))) {
                found.push(talk(space.id, badge.channel.id, format!("#{} · {}", badge.channel.name, space.name)));
            }
        }
    }
    found
}

/// Asks where it is to go. Nothing is sent before the person sends it from there.
#[component]
pub fn ShareTo() -> Element {
    let app = use_app();
    let mut share = use_context::<Sharing>().0;
    let Some(what) = share() else { return rsx! {} };
    let count = what.files.len();
    let pick = use_callback(move |target: Target| {
        let Some(what) = share.write().take() else { return };
        app.close();
        app.go(target.at);
        page::call("sharePut", &[json!({ "form": target.form, "field": target.field, "text": what.words(), "files": what.files })]);
    });
    rsx! {
        Dialog { title: "Share to", onclose: move |()| { share.set(None); page::call("unshare", &[]); },
            div { class: "body",
                if !what.words().is_empty() {
                    p { class: "quiet shared-words", {what.words()} }
                }
                if count > 0 {
                    p { class: "quiet", if count == 1 { "1 file" } else { "{count} files" } }
                }
                ul { class: "things",
                    for target in targets(app, count > 0) {
                        li { key: "{target.form}",
                            button { class: "wide", r#type: "button", onclick: { let target = target.clone(); move |_| pick.call(target.clone()) }, "{target.name}" }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
