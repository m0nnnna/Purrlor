//! Mentions on the screen: offered while someone writes one, and drawn as chips in what was sent.
use std::rc::Rc;

use purrlor_core::{Called, Place, protocol::{Channel, Id, Mentions, Permission, Role}, text::{self, EVERYONE, Mention}};

use crate::{state::{App, Crowd, may}, suggest::OFFERED};

/// Someone or something that can be mentioned.
#[derive(Debug, Clone, PartialEq)]
pub struct Offer {
    /// As it is written, without the `@`.
    pub write: String,
    /// What someone is called, if that is anything else.
    pub called: String,
    pub about: String,
}

/// Those of these people, each by full name with their nickname or nothing, who fit what was begun of any of their names,
/// best first.
pub fn people<'a>(begun: &str, names: impl Iterator<Item = (&'a str, &'a str)>, called: &Called, most: usize) -> Vec<Offer> {
    let wanted = begun.to_lowercase();
    let mut found: Vec<(u8, String, &str)> = names.filter_map(|(name, nick)| {
        // A server's name fits nobody here.
        let write = called.handle(name);
        let best = [nick, called.likes(name), write].iter().filter(|name| !name.is_empty()).filter_map(|name| text::fits(name, &wanted)).min()?;
        Some((best, called.name(name).into_owned(), write))
    }).collect();
    found.sort_unstable_by(|a, b| (a.0, a.1.to_lowercase(), a.2).cmp(&(b.0, b.1.to_lowercase(), b.2)));
    found.truncate(most);
    found.into_iter().map(|(_, shown, write)| {
        let plain = shown == write;
        Offer { write: write.into(), called: if plain { String::new() } else { shown }, about: if plain { String::new() } else { format!("@{write}") } }
    }).collect()
}

/// What fits what has been begun: people who can see the channel, roles, and everyone if this person may mention them.
/// People come first, unless a role or the word for everyone begins with it.
pub fn offers(begun: &str, place: &Place, channel: &Channel, crowd: &Crowd, me: &str) -> Vec<Offer> {
    let sees = |member| place.space.standing(&place.roles, member).can(Permission::ChannelSee, Some(&channel.rules), 0);
    let people = people(begun, crowd.0.values().filter(|member| member.name != me && sees(member)).map(|member| (member.name.as_str(), member.nick.as_str())), &crowd.1, OFFERED);
    let wanted = begun.to_lowercase();
    let mut groups: Vec<(u8, Offer)> = Vec::new();
    if may(place, Permission::MentionEveryone, Some(channel)) {
        groups.extend(EVERYONE.iter().filter_map(|all| Some((text::fits(all, &wanted)?, Offer { write: (*all).into(), called: String::new(), about: "All who can see the channel".into() }))));
    }
    let mut roles: Vec<&Role> = place.roles.iter().filter(|role| role.id != place.space.id).collect();
    roles.sort_by_key(|role| -role.position);
    groups.extend(roles.into_iter().filter_map(|role| Some((text::fits(&role.name, &wanted)?, Offer { write: role.name.clone(), called: String::new(), about: "Role".into() }))));
    groups.sort_by_key(|(fits, _)| *fits);
    let (first, last): (Vec<_>, Vec<_>) = groups.into_iter().partition(|(fits, _)| !wanted.is_empty() && *fits < 2);
    first.into_iter().map(|(_, offer)| offer).chain(people).chain(last.into_iter().map(|(_, offer)| offer)).take(OFFERED).collect()
}

/// What is written in a Space, with the account of whoever is mentioned by what they are called.
pub fn typed(app: App, space: Id, crowd: &Crowd, text: &str) -> String {
    let roles = app.place(space).map(|place| place.roles).unwrap_or_default();
    let roles: Vec<&str> = roles.iter().map(|role| role.name.as_str()).collect();
    text::with_people(text, crowd.0.values().map(|member| (member.name.as_str(), member.nick.as_str())), &crowd.1, &roles)
}

/// What a message mentions, to draw its words by.
#[derive(Debug, PartialEq)]
pub struct Marks {
    pub mentions: Mentions,
    /// Every role's name, and which of them the message mentions.
    pub roles: Vec<(String, Id)>,
    /// The people by their full names, and what they are called where it is read.
    pub called: Vec<(String, String)>,
    /// This person's own name, and the roles they hold.
    pub me: String,
    pub mine: Vec<Id>,
}

/// A mention as it is drawn.
#[derive(Debug, PartialEq)]
pub struct Chip {
    /// It is of this person.
    pub mine: bool,
    /// Whose it is, by full name: what is drawn is what they are called.
    pub of: Option<String>,
}

/// A piece of text with its mentions picked out. Only what the server took as one is: the rest stays text.
pub fn marked(piece: &str, marks: &Rc<Marks>) -> Vec<(String, Option<Chip>)> {
    let names: Vec<&str> = marks.roles.iter().map(|(name, _)| name.as_str()).collect();
    let server = marks.me.split_once(':').map_or("", |(_, server)| server);
    let person = |name: &str| {
        let full = if name.contains(':') { format!("@{name}") } else { format!("@{name}:{server}") };
        marks.mentions.people.contains(&full).then(|| {
            let called = marks.called.iter().find(|(name, _)| *name == full).map_or_else(|| name.to_owned(), |(_, called)| called.clone());
            (Some(format!("@{called}")), Chip { mine: full == marks.me, of: Some(full) })
        })
    };
    let role = |at: usize| marks.roles.get(at).filter(|(_, id)| marks.mentions.roles.contains(id)).map(|(_, id)| (None, Chip { mine: marks.mine.contains(id), of: None }));
    let mut out = Vec::new();
    let mut after = 0;
    for (range, mention) in text::mentions_in(piece, &names) {
        let chip = match mention {
            Mention::Everyone => marks.mentions.everyone.then_some((None, Chip { mine: true, of: None })),
            Mention::Role(at) => role(at),
            Mention::Name(name) => person(&name),
            Mention::Either(name, at) => person(&name).or_else(|| role(at)),
        };
        if let Some((shown, chip)) = chip {
            out.push((piece[after..range.start].to_owned(), None));
            out.push((shown.unwrap_or_else(|| piece[range.clone()].to_owned()), Some(chip)));
            after = range.end;
        }
    }
    out.push((piece[after..].to_owned(), None));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn people_are_found_by_any_of_their_names() {
        let displays = [("@luna:x", "Moon Cat"), ("@saluna:x", ""), ("@mochi:x", "The Lunatic")].map(|(name, display)| (name.to_owned(), display.to_owned()));
        let names = [("@luna:x", ""), ("@saluna:x", ""), ("@mochi:x", ""), ("@tofu:x", "Blue moon"), ("@miso:y", "")];
        let called = Called::new(names.into_iter(), std::sync::Arc::new(displays.into_iter().collect()), "x");
        let found = |begun: &str| people(begun, names.into_iter(), &called, 8).into_iter().map(|offer| offer.write).collect::<Vec<_>>();
        assert_eq!(found("lun"), ["luna", "mochi", "saluna"], "what begins with it, then a word of it, then anywhere");
        assert_eq!(found("Moon"), ["luna", "tofu"]);
        assert_eq!((found("so"), found("nobody")), (vec!["miso:y".to_owned()], vec![]));
        let all = people("", names.into_iter(), &called, 2);
        assert_eq!(all[0], Offer { write: "tofu".into(), called: "Blue moon".into(), about: "@tofu".into() });
        assert_eq!(all.len(), 2);
    }
}
