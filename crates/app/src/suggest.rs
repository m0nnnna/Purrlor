//! What is offered while someone writes: whom to mention after an `@`, emotes and emoji after a `:`, and commands after
//! a `/`. It goes by where the cursor is, and is the same in the boxes for messages, posts and comments.
use dioxus::prelude::*;
use purrlor_core::{protocol::Emote, text};
use serde_json::json;

use crate::{chat::done, commands, emotes::{self, Emotes, Image}, mentions::Offer, page::{self, use_page}};

/// As many as are offered at once.
pub const OFFERED: usize = 8;
/// With fewer letters nearly every emoji would fit.
const EMOJI_FROM: usize = 2;

/// One thing that is offered.
#[derive(Debug, Clone, PartialEq)]
pub enum One {
    Mention(Offer),
    Emote(Emote),
    /// An emoji and its name.
    Emoji(String, String),
    /// Where it is in the list of commands.
    Command(usize),
}

impl One {
    fn writes(&self) -> String {
        match self {
            Self::Mention(offer) => format!("@{} ", offer.write),
            Self::Emote(emote) => format!(":{}: ", emote.name),
            Self::Emoji(emoji, _) => format!("{emoji} "),
            Self::Command(at) => format!("/{} ", commands::name(*at)),
        }
    }

    /// Whether what was begun is all of it already, so that Enter is meant for the message.
    fn is(&self, begun: &str) -> bool {
        match self {
            Self::Mention(offer) => offer.write.eq_ignore_ascii_case(begun) || offer.called.to_lowercase() == begun.to_lowercase(),
            Self::Command(at) => commands::name(*at) == begun,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Found {
    what: &'static str,
    /// With the letter it began with.
    begun: String,
    all: Vec<One>,
}

#[derive(Clone, Copy, PartialEq)]
pub struct Suggest {
    text: Signal<String>,
    /// Where the cursor is, in UTF-16 as the page counts. `None` while something is selected.
    caret: Signal<Option<usize>>,
    /// Which one is chosen.
    at: Signal<usize>,
    /// By the arrow keys.
    moved: CopyValue<bool>,
    closed: Signal<bool>,
    /// The emoji the page found last.
    emoji: Signal<Vec<(String, String)>>,
    found: Memo<Option<Found>>,
    field: CopyValue<String>,
}

fn length(text: &str) -> usize {
    text.encode_utf16().count()
}

/// What is before the cursor.
fn before(text: &str, caret: usize) -> &str {
    let mut counted = 0;
    let end = text.char_indices().find(|(_, letter)| {
        counted += letter.len_utf16();
        counted > caret
    });
    end.map_or(text, |(end, _)| &text[..end])
}

/// `offers` has who can be mentioned, best first, by what was begun, and `orders` the commands that begin with a text.
pub fn use_suggest(field: &str, text: Signal<String>, offers: impl Fn(&str) -> Vec<Offer> + 'static, orders: impl Fn(&str) -> Vec<usize> + 'static) -> Suggest {
    let emotes = use_context::<Emotes>().0;
    let mut caret = use_signal(|| Some(length(&text.peek())));
    let mut emoji = use_signal(Vec::new);
    // A draft that was left in the middle of a name is only offered more once they go on with it.
    let closed = use_signal(|| true);
    let found = use_memo(move || {
        let text = text.read();
        let before = before(&text, caret().filter(|_| !closed())?);
        let found = |what, sign: &str, begun: &str, all: Vec<One>| (!all.is_empty()).then(|| Found { what, begun: format!("{sign}{begun}"), all });
        if let Some(begun) = before.strip_prefix('/') {
            return found("Commands", "/", begun, orders(before).into_iter().map(One::Command).collect());
        }
        if let Some(begun) = text::emote_begun(before) {
            let mut all: Vec<One> = emotes::matching(&emotes.read(), begun).into_iter().map(One::Emote).collect();
            if begun.len() >= EMOJI_FROM {
                // Those of fewer letters stay until the page has answered, as far as they still fit.
                let wanted = begun.to_lowercase().replace(['_', '-'], " ");
                all.extend(emoji.read().iter().filter(|(_, name): &&(String, String)| name.replace('-', " ").contains(&wanted)).map(|(emoji, name)| One::Emoji(emoji.clone(), name.clone())));
            }
            all.truncate(OFFERED);
            return found("Emotes", ":", begun, all);
        }
        let begun = text::mention_begun(before)?;
        found("Mentions", "@", begun, offers(begun).into_iter().map(One::Mention).collect())
    });
    use_page("caret", field, move |news| {
        if let Some(at) = news["at"].as_i64() {
            let at = usize::try_from(at).ok();
            if *caret.peek() != at {
                caret.set(at);
            }
        } else if let Some(all) = news["emoji"].as_array() {
            emoji.set(all.iter().filter_map(|one| Some((one[0].as_str()?.to_owned(), one[1].as_str()?.to_lowercase()))).collect());
        }
    });
    // Their names are fetched when someone first begins one.
    let named = use_memo(move || text::emote_begun(before(&text.read(), caret().filter(|_| !closed())?)).filter(|begun| begun.len() >= EMOJI_FROM).map(str::to_owned));
    let field = use_hook(|| CopyValue::new(field.to_owned()));
    use_effect(move || if let Some(begun) = named() {
        page::call("findEmoji", &[json!(*field.peek()), json!(begun), json!(OFFERED)]);
    });
    Suggest { text, caret, at: use_signal(|| 0), moved: use_hook(|| CopyValue::new(false)), closed, emoji, found, field }
}

impl Suggest {
    /// Takes in what the field says now. The page tells where its cursor is a moment later: until then it is taken to have
    /// moved by as much as the text has grown, which it does as someone writes.
    pub fn input(mut self, now: String) {
        let grown = length(&now) as i64 - length(&self.text.peek()) as i64;
        let was = *self.caret.peek();
        let caret = was.map(|at| (at as i64 + grown).clamp(0, length(&now) as i64) as usize);
        self.caret.set(caret);
        self.text.set(now);
        self.at.set(0);
        self.moved.set(false);
        self.closed.set(false);
    }

    /// Whether a key was for this: the arrows go through what is offered, Tab and Enter take one, and Escape closes it.
    pub fn key(mut self, event: &KeyboardEvent, narrow: bool) -> bool {
        let Some(Found { begun, all, .. }) = self.found.read().clone() else { return false };
        let (at, moved) = ((*self.at.peek()).min(all.len() - 1), *self.moved.peek());
        let plain = event.modifiers().is_empty() && !event.is_composing();
        let go = match event.key() {
            Key::ArrowDown if plain => Some((at + 1) % all.len()),
            Key::ArrowUp if plain => Some((at + all.len() - 1) % all.len()),
            _ => None,
        };
        if let Some(to) = go {
            self.at.set(to);
            self.moved.set(true);
            page::call("near", &[json!(self.id(to))]);
        } else if event.key() == Key::Escape {
            self.closed.set(true);
            event.stop_propagation();
        } else if (plain && event.key() == Key::Tab) || (done(event, narrow) && (moved || (begun != "@" && !all.iter().any(|one| one.is(&begun[1..]))))) {
            self.pick(at);
        } else {
            return false;
        }
        event.prevent_default();
        true
    }

    /// Puts one in the place of what was begun.
    fn pick(self, at: usize) {
        if let Some(found) = &*self.found.read() && let Some(one) = found.all.get(at) {
            page::call("complete", &[json!(*self.field.peek()), json!(found.begun), json!(one.writes())]);
        }
    }

    fn id(self, at: usize) -> String {
        format!("{}-offer-{at}", self.field.peek())
    }

    /// The element of the one that is chosen, for the field to say so.
    pub fn active(self) -> Option<String> {
        self.found.read().as_ref().map(|found| self.id((self.at)().min(found.all.len() - 1)))
    }
}

#[component]
pub fn Suggestions(of: Suggest) -> Element {
    let Some(Found { what, all, .. }) = (of.found)() else { return rsx! {} };
    let chosen = (of.at)().min(all.len() - 1);
    rsx! {
        div { class: if what == "Commands" { "suggestions commands" } else { "suggestions" }, role: "listbox", "aria-label": "{what}",
            for (at, one) in all.into_iter().enumerate() {
                button { key: "{one.writes()}", id: "{of.id(at)}", r#type: "button", role: "option", tabindex: "-1", "aria-selected": if at == chosen { "true" } else { "false" }, onclick: move |_| of.pick(at),
                    match one {
                        One::Mention(offer) => rsx! {
                            if offer.called.is_empty() { "@{offer.write}" } else { "{offer.called}" }
                            if !offer.about.is_empty() { small { "{offer.about}" } }
                        },
                        One::Emote(emote) => rsx! { Image { emote: emote.clone() } ":{emote.name}:" },
                        One::Emoji(emoji, name) => rsx! { span { class: "emoji", "{emoji}" } "{name}" },
                        One::Command(at) => commands::offer(at),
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
    fn what_is_before_the_cursor() {
        assert_eq!((before("hi 🐈 @lu na", 9), before("hi", 9), before("hi", 0)), ("hi 🐈 @lu", "hi", ""));
        // In the middle of an emoji, where no cursor is.
        assert_eq!(before("🐈", 1), "");
    }

    #[test]
    fn enter_sends_what_is_written_out() {
        let luna = One::Mention(Offer { write: "luna".into(), called: "Luna Cat".into(), about: "@luna".into() });
        assert!(luna.is("LUNA") && luna.is("luna cat") && !luna.is("lun"));
        assert_eq!((luna.writes(), One::Emoji("😺".into(), "grinning cat".into()).writes()), ("@luna ".into(), "😺 ".into()));
    }
}
