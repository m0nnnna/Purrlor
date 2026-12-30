//! Mentions on the screen: offered while someone writes one, and drawn as chips in what was sent.
use std::rc::Rc;

use dioxus::prelude::*;
use purrlor_core::{Place, protocol::{Channel, Id, Mentions, Permission, text::{self, Mention}}};
use serde_json::json;

use crate::{page, state::{Crowd, may}, words};

/// As many as are offered at once.
const OFFERED: usize = 8;

/// Someone or something that can be mentioned.
#[derive(Debug, Clone, PartialEq)]
pub struct Offer {
    /// As it is written, without the `@`.
    pub write: String,
    pub about: String,
}

/// What fits what has been begun: people who can see the channel first, then roles and everyone, if this person
/// may mention those.
pub fn offers(begun: &str, place: &Place, channel: &Channel, crowd: &Crowd, me: &str) -> Vec<Offer> {
    let wanted = begun.to_lowercase();
    let fits = |name: &str| name.to_lowercase().starts_with(&wanted);
    let server = me.split_once(':').map_or("", |(_, server)| server);
    let sees = |member| place.space.standing(&place.roles, member).can(Permission::ChannelSee, Some(&channel.rules), 0);
    let mut found: Vec<Offer> = crowd.0.values()
        .filter(|member| member.name != me && (fits(&member.name) || fits(words::short(&member.name)) || (!member.nick.is_empty() && fits(&member.nick))) && sees(member))
        .take(OFFERED)
        .map(|member| {
            let local = member.name.split_once(':').is_some_and(|(_, theirs)| theirs == server);
            let write = if local { words::short(&member.name) } else { member.name.trim_start_matches('@') };
            Offer { write: write.into(), about: member.nick.clone() }
        })
        .collect();
    if may(place, Permission::MentionEveryone, Some(channel)) {
        let roles = place.roles.iter().rev().filter(|role| role.id != place.space.id && fits(&role.name));
        found.extend(roles.map(|role| Offer { write: role.name.clone(), about: "Role".into() }));
        found.extend(fits("everyone").then(|| Offer { write: "everyone".into(), about: "All who can see the channel".into() }));
    }
    found.truncate(OFFERED);
    found
}

/// Writes it out in place of what was begun.
pub fn complete(field: &str, begun: &str, offer: &Offer) {
    // The page counts in UTF-16.
    page::call("insert", &[json!(field), json!(format!("@{} ", offer.write)), json!(begun.encode_utf16().count() + 1)]);
}

#[component]
pub fn Offers(field: String, begun: String, found: Vec<Offer>) -> Element {
    rsx! {
        div { class: "suggestions", role: "listbox", "aria-label": "Mentions",
            for offer in found {
                button { key: "{offer.write} {offer.about}", r#type: "button", role: "option",
                    onclick: {
                        let (field, begun, offer) = (field.clone(), begun.clone(), offer.clone());
                        move |_| complete(&field, &begun, &offer)
                    },
                    "@{offer.write}"
                    if !offer.about.is_empty() {
                        small { "{offer.about}" }
                    }
                }
            }
        }
    }
}

/// What a message mentions, to draw its words by.
#[derive(Debug, PartialEq)]
pub struct Marks {
    pub mentions: Mentions,
    /// Every role's name, and which of them the message mentions.
    pub roles: Vec<(String, Id)>,
    /// This person's own name, and the roles they hold.
    pub me: String,
    pub mine: Vec<Id>,
}

/// A piece of text with its mentions picked out. Only what the server took as one is: the rest stays text.
pub fn marked(piece: &str, marks: &Rc<Marks>) -> Vec<(String, Option<bool>)> {
    let names: Vec<&str> = marks.roles.iter().map(|(name, _)| name.as_str()).collect();
    let server = marks.me.split_once(':').map_or("", |(_, server)| server);
    // Some(true) if it is of this person.
    let person = |name: &str| {
        let full = if name.contains(':') { format!("@{name}") } else { format!("@{name}:{server}") };
        marks.mentions.people.contains(&full).then(|| full == marks.me)
    };
    let role = |at: usize| marks.roles.get(at).filter(|(_, id)| marks.mentions.roles.contains(id)).map(|(_, id)| marks.mine.contains(id));
    let mut out = Vec::new();
    let mut after = 0;
    for (range, mention) in text::mentions_in(piece, &names) {
        let chip = match mention {
            Mention::Everyone => marks.mentions.everyone.then_some(true),
            Mention::Role(at) => role(at),
            Mention::Name(name) => person(&name),
            Mention::Either(name, at) => person(&name).or_else(|| role(at)),
        };
        if let Some(mine) = chip {
            out.push((piece[after..range.start].to_owned(), None));
            out.push((piece[range.clone()].to_owned(), Some(mine)));
            after = range.end;
        }
    }
    out.push((piece[after..].to_owned(), None));
    out
}
