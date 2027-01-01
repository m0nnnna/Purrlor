//! How people look, by name: one place for the whole app, so that a new picture shows wherever its owner does. The
//! server says when one of those asked for here changes.
use std::collections::{BTreeSet, HashMap};

use dioxus::prelude::*;
use purrlor_core::{Status, protocol::{Answer, Person, Query, is_color}};

use crate::{files, state::{App, use_app}};

/// How someone looks beside what they write.
#[derive(Debug, Clone, Default, PartialEq)]
struct Face {
    /// Their picture, if there is one.
    avatar: Option<String>,
    /// The colour they chose for their name, or empty.
    color: String,
}

#[derive(Clone, Copy)]
pub struct Faces {
    /// By full name. Nobody who hasn't been asked for is in here.
    got: Signal<HashMap<String, Face>>,
    wanted: CopyValue<BTreeSet<String>>,
    asking: CopyValue<bool>,
}

/// A full name, as accounts have. Old messages also show people who aren't one.
fn is_account(name: &str) -> bool {
    name.starts_with('@') && name.contains(':')
}

/// A colour someone chose for their name, as light or dark as it takes to be read on what is behind it.
pub fn name_color(color: &str) -> String {
    if is_color(color) { format!("--name:oklch(from {color} var(--read) c h)") } else { String::new() }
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
    fn of(self, app: App, name: &str) -> Option<Face> {
        let known = self.got.read().get(name).cloned();
        if known.is_none() && is_account(name) {
            self.want(app, vec![name.to_owned()]);
        }
        known
    }

    /// See [`use_own_color`].
    pub fn color(self, app: App, name: &str) -> String {
        self.of(app, name).map(|face| name_color(&face.color)).unwrap_or_default()
    }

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
                let mut found: HashMap<String, Face> = some.into_iter().map(|name| (name, Face::default())).collect();
                for person in people {
                    found.insert(person.name, Face { avatar: person.avatar, color: person.color.filter(|color| is_color(color)).unwrap_or_default() });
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
    faces.of(app, name).map(|face| face.avatar)
}

/// The colour of someone's name as they chose it, ready for a `style`. Empty if they chose none. For someone who isn't
/// signed in there is nobody to ask, and it came with the person.
pub fn use_own_color(person: &Person) -> String {
    let app = use_app();
    let faces = use_hook(try_consume_context::<Faces>);
    if crate::social::visiting() {
        return name_color(person.color.as_deref().unwrap_or_default());
    }
    faces.map(|faces| faces.color(app, &person.name)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_colour_is_nothing_but_a_colour() {
        assert_eq!(name_color("#ff8fab"), "--name:oklch(from #ff8fab var(--read) c h)");
        for bad in ["", "red", "#ff8fab;position:fixed", "#fff"] {
            assert_eq!(name_color(bad), "");
        }
    }

    #[test]
    fn only_accounts_are_asked_for() {
        assert!(is_account("@luna:purr.example"));
        assert!(!is_account("Luna") && !is_account("@luna") && !is_account("luna:purr.example"));
    }
}
