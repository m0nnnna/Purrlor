//! How people look, by name: one place for the whole app, so that a new picture shows wherever its owner does. The
//! server says when one of those asked for here changes.
use std::collections::{BTreeSet, HashMap};

use dioxus::prelude::*;
use purrlor_core::{Status, protocol::{Answer, Query}};

use crate::{files, state::{App, use_app}};

#[derive(Clone, Copy)]
pub struct Faces {
    /// By full name: the picture, if there is one. Nobody who hasn't been asked for is in here.
    got: Signal<HashMap<String, Option<String>>>,
    wanted: CopyValue<BTreeSet<String>>,
    asking: CopyValue<bool>,
}

/// A full name, as accounts have. Old messages also show people who aren't one.
fn is_account(name: &str) -> bool {
    name.starts_with('@') && name.contains(':')
}

pub fn provide_faces() {
    let app = use_app();
    let got = use_signal(HashMap::new);
    let wanted = use_hook(|| CopyValue::new(BTreeSet::new()));
    let asking = use_hook(|| CopyValue::new(false));
    let faces = use_context_provider(|| Faces { got, wanted, asking });
    // A new connection hears of nobody until it has asked.
    use_effect(move || {
        if (app.status)() == Status::Online {
            faces.want(app, got.peek().keys().cloned().collect());
        }
    });
    use_effect(move || {
        app.changed();
        let changed = app.now().map_or_else(Vec::new, |client| client.faces());
        if !changed.is_empty() {
            faces.want(app, changed);
        }
    });
}

impl Faces {
    fn want(mut self, app: App, names: Vec<String>) {
        self.wanted.write().extend(names);
        // Those that can't be asked for now are when the connection is back.
        if *self.asking.peek() || app.now().is_none() || *app.status.peek() != Status::Online {
            return;
        }
        self.asking.set(true);
        let addresses = consume_context::<files::Addresses>();
        dioxus::core::spawn_forever(async move {
            loop {
                // A moment, so that everyone on a screen is asked for at once.
                purrlor_core::sleep(std::time::Duration::from_millis(10)).await;
                let some: Vec<String> = self.wanted.peek().iter().take(100).cloned().collect();
                if some.is_empty() {
                    break;
                }
                let Some(client) = app.now() else { break };
                // Before the answer: one that changes meanwhile is asked for again.
                self.wanted.write().retain(|name| !some.contains(name));
                let Ok(Answer::People { people, files }) = client.get(Query::Faces { names: some.clone() }).await else {
                    self.wanted.write().extend(some);
                    break;
                };
                addresses.take(files);
                let mut found: HashMap<String, Option<String>> = some.into_iter().map(|name| (name, None)).collect();
                for person in people {
                    found.insert(person.name, person.avatar);
                }
                let new = found.iter().any(|(name, face)| self.got.peek().get(name) != Some(face));
                if new {
                    self.got.write().extend(found);
                }
            }
            self.asking.set(false);
        });
    }
}

/// Someone's picture as it is now. `None` while that isn't known, `Some(None)` if they have none. There is one of these
/// for every message on the screen, so it sets up nothing of its own.
pub fn use_face(name: &str) -> Option<Option<String>> {
    let app = use_app();
    let faces = use_hook(try_consume_context::<Faces>)?;
    let known = faces.got.read().get(name).cloned();
    if known.is_none() && is_account(name) {
        faces.want(app, vec![name.to_owned()]);
    }
    known
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_accounts_are_asked_for() {
        assert!(is_account("@luna:purr.example"));
        assert!(!is_account("Luna") && !is_account("@luna") && !is_account("luna:purr.example"));
    }
}
