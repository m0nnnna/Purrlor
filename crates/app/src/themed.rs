//! The page someone made of their profile: its look around everything, and its parts on both sides of the posts. All
//! of the look goes through `style_of`, which only writes what `PageStyle::is_sane` lets through.
use std::time::Duration;

use dioxus::prelude::*;
use serde_json::json;
use purrlor_core::{Status, now, sleep, protocol::{Action, Album, Answer, Background, Border, Code, Effect, Embed, EmbedKind, File, Fit, Font, Id, MAX_SIGNATURE, Page, PageBlock, PageSpace, PageStyle, Person, Piece, Query, Record, Side, Signature, Stroke, is_color, is_page_link}};

use crate::{
    chat::Text, embeds::{Media, Playing}, files::{self, Picture, fitted}, host, page, social::{Face, Who, called, home, profile_of, To},
    state::{App, At, Open, decoded, encoded, use_app}, music::Tunes, ui::Icon, words,
};

/// What the parts of a page know of the page they are on.
#[derive(Debug, Clone, PartialEq)]
pub struct On {
    pub owner: Id,
    /// `@mochi:purr.example`
    pub name: String,
    /// The person looking made it.
    pub own: bool,
    /// Nobody is signed in.
    pub visiting: bool,
    /// It is only being tried out in the editor.
    pub trying: bool,
}

/// How bright a colour is, from 0 to 1, as eyes see it.
fn brightness(color: &str) -> f64 {
    let part = |at: usize| {
        let value = f64::from(color.get(at..at + 2).and_then(|two| u8::from_str_radix(two, 16).ok()).unwrap_or(0)) / 255.0;
        if value <= 0.039_28 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * part(1) + 0.7152 * part(3) + 0.0722 * part(5)
}

/// How well one colour reads on another: 1 is not at all, 21 is black on white.
pub fn contrast(one: &str, other: &str) -> f64 {
    let (one, other) = (brightness(one), brightness(other));
    (one.max(other) + 0.05) / (one.min(other) + 0.05)
}

/// Black or white, whichever reads better.
fn on(color: &str) -> &'static str {
    if contrast("#0a0f14", color) >= contrast("#ffffff", color) { "#0a0f14" } else { "#ffffff" }
}

pub const fn font_name(font: Font) -> &'static str {
    match font {
        Font::Plain => "The app's own",
        Font::Figtree => "Figtree",
        Font::Display => "Dela Gothic",
        Font::Pixel => "Pixel",
        Font::Handwriting => "Handwriting",
        Font::Serif => "Serif",
        Font::Mono => "Mono",
        Font::Rounded => "Rounded",
        Font::Typewriter => "Typewriter",
        Font::Comic => "Comic",
        Font::Condensed => "Condensed",
    }
}

const fn family(font: Font, heading: bool) -> &'static str {
    match font {
        Font::Plain if heading => "inherit",
        Font::Plain => "'Chakra Petch',system-ui,sans-serif",
        Font::Figtree => "'Figtree',system-ui,sans-serif",
        Font::Display => "'Dela Gothic One',system-ui,sans-serif",
        Font::Pixel => "'Pixelify Sans',monospace",
        Font::Handwriting => "'Caveat',cursive",
        Font::Serif => "'Lora',Georgia,serif",
        Font::Mono => "'JetBrains Mono',ui-monospace,monospace",
        Font::Rounded => "'Nunito',system-ui,sans-serif",
        Font::Typewriter => "'Special Elite','Courier New',monospace",
        Font::Comic => "'Comic Neue','Comic Sans MS',cursive",
        Font::Condensed => "'Bebas Neue',system-ui,sans-serif",
    }
}

/// The look as the variables that everything on the page is drawn with (`app.css`). Nothing for one that isn't sane.
pub fn style_of(style: &PageStyle) -> String {
    if !style.is_sane() {
        return String::new();
    }
    let PageStyle { back, text, accent, link, block, line, corners, solid, .. } = style;
    let scheme = if brightness(back) > 0.4 { "light" } else { "dark" };
    let border = match style.border {
        Border::None => "0 solid transparent".into(),
        Border::Solid => format!("1px solid {line}"),
        Border::Dashed => format!("2px dashed {line}"),
        Border::Double => format!("3px double {line}"),
        Border::Glow => format!("1px solid {line};--page-glow:0 0 14px {line}bf"),
    };
    let blend = match &style.background {
        Background::Blend { from, to, turn } => format!("background-image:linear-gradient({turn}deg,{from},{to});"),
        _ => String::new(),
    };
    format!(
        "color-scheme:{scheme};--bg:{back};--text:{text};--accent:{accent};--on-accent:{};--page-link:{link};--page-block:{block};--line:{line};--page-solid:{solid}%;--page-corners:{corners}px;--page-border:{border};--page-heading:{};--page-body:{};background-color:{back};{blend}",
        on(accent), family(style.heading, true), family(style.body, false),
    )
}

/// The parts for one side.
fn on_side(page: &Page, side: Side) -> Vec<PageBlock> {
    page.0.iter().filter(|block| **block != PageBlock::Unknown && block.side() == side).cloned().collect()
}

/// A page around what is in its middle. Where there is no room at the sides (`app.css` knows), `Parts` shows them.
#[component]
pub fn Themed(#[props(default)] style: Option<Box<PageStyle>>, page: Page, about: On, #[props(default)] parts_shown: bool, children: Element) -> Element {
    let mut place = use_context_provider(|| Signal::new(about.clone()));
    if *place.peek() != about {
        place.set(about.clone());
    }
    let (left, right) = if parts_shown { (vec![], vec![]) } else { (on_side(&page, Side::Left), on_side(&page, Side::Right)) };
    let look = style.as_deref().map(style_of).unwrap_or_default();
    rsx! {
        div { class: "themed", "data-look": if !look.is_empty() { "true" }, style: "{look}",
            if let Some(style) = style {
                if let Some(file) = style.picture() {
                    Backdrop { key: "{file.media}", media: file.media.clone(), tiled: matches!(style.background, Background::Picture { fit: Fit::Tile, .. }) }
                }
                if style.effect != Effect::None {
                    Falling { effect: style.effect }
                }
            }
            div { class: "spread", "data-left": if !left.is_empty() { "true" }, "data-right": if !right.is_empty() { "true" },
                if !left.is_empty() {
                    aside { class: "page-side", tabindex: "0", "aria-label": "Their page, left side",
                        for (at, block) in left.iter().cloned().enumerate() {
                            Block { key: "{at}", block }
                        }
                    }
                }
                div { class: "middle", {children} }
                if !right.is_empty() {
                    aside { class: "page-side", tabindex: "0", "aria-label": "Their page, right side",
                        for (at, block) in right.iter().cloned().enumerate() {
                            Block { key: "{at}", block }
                        }
                    }
                }
            }
        }
    }
}

/// All parts of a page one after another.
#[component]
pub fn Parts(page: Page) -> Element {
    rsx! {
        div { class: "page-parts",
            for (at, block) in on_side(&page, Side::Left).into_iter().chain(on_side(&page, Side::Right)).enumerate() {
                Block { key: "{at}", block }
            }
        }
    }
}

#[component]
fn Backdrop(media: String, tiled: bool) -> Element {
    let src = files::use_src(media);
    let Some(src) = src() else { return rsx! {} };
    if tiled {
        // An address of the app's own making, which has no quotes in it.
        return rsx! { div { class: "backdrop", style: "background-image:url(\"{src}\")", "aria-hidden": "true" } };
    }
    rsx! { img { class: "backdrop", src: "{src}", alt: "" } }
}

const FALLING: u32 = 18;

/// What falls behind a page. Whoever looks can switch it off, for all pages.
#[component]
fn Falling(effect: Effect) -> Element {
    let app = use_app();
    let mut off = use_signal(|| app.note("no effects").is_some_and(|note| note == "1"));
    let what = match effect {
        Effect::Sparkles => "✦",
        Effect::Snow => "❄",
        Effect::Hearts => "♥",
        Effect::Stars => "★",
        Effect::None => return rsx! {},
    };
    rsx! {
        if !off() {
            div { class: "falling", "aria-hidden": "true",
                for at in 0..FALLING {
                    span { key: "{at}", style: "left:{at * 37 % 100}%;animation-delay:-{at * 17 % 90}00ms;animation-duration:{8 + at * 3 % 7}s;font-size:{10 + at * 5 % 12}px;--rest:{4 + at * 53 % 90}%", "{what}" }
                }
            }
        }
        button { class: "effects-off", r#type: "button",
            onclick: move |_| {
                let next = !off();
                off.set(next);
                app.set_note("no effects", if next { "1" } else { "" });
            },
            if off() { "Show effects" } else { "Hide effects" }
        }
    }
}

// --- A link to one thing on it ------------------------------------------------------------------------------

pub const ART: &str = "art";
pub const MUSIC: &str = "music";
/// A whole album, by the file of anything in it: albums have no name of their own that stays.
pub const PICTURES: &str = "art-album";
pub const SONGS: &str = "music-album";
pub const OFFERS: &str = "commissions";

/// One thing on someone's page that a link is to: `/u/<name>/<what>/<key>`. It is found by what it is, not by its
/// place, so that a page can be put in another order.
#[derive(Debug, Clone, PartialEq)]
struct Point {
    name: String,
    what: String,
    key: String,
}

impl Point {
    fn read(path: &str) -> Option<Self> {
        let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
        match parts[..] {
            ["u", name, what @ (ART | MUSIC | PICTURES | SONGS | OFFERS), key] => Some(Self { name: name.into(), what: what.into(), key: decoded(key) }),
            _ => None,
        }
    }
}

/// What the link was to that someone opened, for as long as they are on that page.
#[derive(Clone, Copy)]
pub struct Pointed {
    at: Signal<Option<Point>>,
    /// It was brought onto the screen, which is done once.
    shown: CopyValue<bool>,
}

/// Goes on to what a link is to, once its page is there.
pub fn point_at(mut pointed: Pointed, path: &str) {
    pointed.shown.set(false);
    pointed.at.set(Point::read(path));
}

/// Calls `show` if a link to something on this person's page was opened, and forgets the link when they leave.
pub fn use_pointed(name: &str, mut show: impl FnMut() + 'static) {
    let mut pointed = use_context::<Pointed>();
    let name = use_hook(|| words::short(name).to_owned());
    let here = move |point: &Option<Point>| point.as_ref().is_some_and(|point| point.name == name);
    use_effect({
        let here = here.clone();
        move || if here(&pointed.at.read()) {
            show();
        }
    });
    use_drop(move || if here(&pointed.at.peek()) {
        pointed.at.set(None);
    });
}

/// The key of what a link to something of this kind is to, on this page. `show` gets it, and whether it is the first
/// time, and says whether that is here.
pub fn use_point(what: &'static str, show: impl FnMut(&str, bool) -> bool + 'static) -> Memo<Option<String>> {
    let on = use_context::<Signal<On>>();
    let mut pointed = use_context::<Pointed>();
    let key = use_memo(move || {
        let on = on.read();
        pointed.at.read().as_ref().filter(|point| point.what == what && !on.trying && point.name == words::short(&on.name)).map(|point| point.key.clone())
    });
    let mut show = use_hook(|| CopyValue::new(show));
    use_effect(move || {
        let Some(key) = key() else { return };
        let first = !*pointed.shown.peek();
        if show.write()(&key, first) && first {
            pointed.shown.set(true);
            page::call("reach", &[json!(spot(what, &key))]);
        }
    });
    key
}

/// What marks something a link can be to. A page's parts may be there twice, beside the posts and behind a tab.
pub fn spot(what: &str, key: &str) -> String {
    format!("{what}-{}", encoded(key))
}

/// What a link calls a picture or a song: the beginning of its file's hash.
fn key_of(file: &File) -> String {
    file.hash().chars().take(16).collect()
}

/// The link to something on someone's page. None while it is only being tried out.
fn link_to(on: &On, what: &str, of: &str) -> Option<String> {
    let person = At::Person(words::short(&on.name).to_owned()).path();
    (!on.trying).then(|| format!("{}{person}/{what}/{}", host::origin(), encoded(of)))
}

/// Copies a link to something on the page.
#[component]
pub fn CopyLink(what: &'static str, of: String, called: String) -> Element {
    let app = use_app();
    let on = use_context::<Signal<On>>();
    if on.read().trying {
        return rsx! {};
    }
    let copy = move |_| {
        page::call("copy", &[json!(link_to(&on.peek(), what, &of))]);
        app.say("Copied.");
    };
    rsx! { button { class: "plain copy-link", r#type: "button", title: "Copy a link to it", "aria-label": "Copy a link to {called}", onclick: copy, Icon { name: "copy" } } }
}

// --- Its parts --------------------------------------------------------------------------------------------

/// What a part is called when its owner called it nothing.
pub fn name_of(block: &PageBlock) -> &'static str {
    match block {
        PageBlock::Text { .. } => "Text",
        PageBlock::Links { .. } => "Links",
        PageBlock::Picture { .. } => "Picture",
        PageBlock::Gallery { .. } => "Gallery",
        PageBlock::Song { .. } => "Song",
        PageBlock::Music { .. } => "Music",
        PageBlock::Friends { .. } => "Top 8",
        PageBlock::Spaces { .. } => "Spaces",
        PageBlock::Guestbook { .. } => "Guestbook",
        PageBlock::Videos { .. } => "Video lists",
        PageBlock::Commissions { .. } => "Commissions",
        PageBlock::Divider { .. } => "Divider",
        PageBlock::Unknown => "From a newer version",
    }
}

/// One part of a page. A kind from a later version shows nothing.
#[component]
fn Block(block: PageBlock) -> Element {
    let app = use_app();
    let own = use_context::<Signal<On>>().read().own;
    let title = match (block.title(), &block) {
        ("", PageBlock::Text { .. } | PageBlock::Links { .. } | PageBlock::Song { .. }) => String::new(),
        ("", PageBlock::Videos { .. }) => "Videos".to_owned(),
        ("", block) => name_of(block).to_owned(),
        (title, _) => title.to_owned(),
    };
    let inside = match block {
        PageBlock::Divider { stroke: Stroke::Emotes, emote: Some(emote), .. } => return rsx! {
            div { class: "emote-line", role: "separator",
                for at in 0..7 {
                    Small { key: "{at}-{emote.media}", media: emote.media.clone() }
                }
            }
        },
        PageBlock::Divider { stroke, .. } => return rsx! { hr { class: if stroke == Stroke::Dots { "page-line dots" } else { "page-line" } } },
        PageBlock::Unknown => return rsx! {},
        // Nobody follows them back, or nobody whose page a visitor could open.
        PageBlock::Friends { people, .. } if people.is_empty() && !own => return rsx! {},
        PageBlock::Picture { file, caption, link, .. } => {
            let (wide, high) = fitted(&file, 420, 560);
            let open = file.clone();
            return rsx! {
                figure { class: "block",
                    if is_page_link(&link) {
                        a { href: "{link}", target: "_blank", rel: "noreferrer noopener nofollow", "aria-label": if caption.is_empty() { "{link}" } else { "{caption}" }, Picture { file, wide, high } }
                    } else {
                        button { class: "view", r#type: "button", "aria-label": "Look at the picture", onclick: move |_| app.show(Open::View(open.clone())), Picture { file, wide, high } }
                    }
                    if !caption.is_empty() {
                        figcaption { "{caption}" }
                    }
                }
            };
        }
        PageBlock::Text { text, .. } => rsx! { Text { text, edited: false, marks: None } },
        PageBlock::Links { links, .. } => rsx! {
            ul { class: "links",
                for link in links.into_iter().filter(|link| is_page_link(&link.url)) {
                    li {
                        a { href: "{link.url}", target: "_blank", rel: "noreferrer noopener nofollow", style: if is_color(&link.color) { "background:{link.color};color:{on(&link.color)}" },
                            if !link.title.is_empty() || link.emote.is_some() {
                                b {
                                    if let Some(emote) = &link.emote {
                                        Small { key: "{emote.media}", media: emote.media.clone() }
                                        " "
                                    }
                                    "{link.title}"
                                }
                            }
                            small { {site_of(&link.url)} }
                        }
                    }
                }
            }
        },
        PageBlock::Gallery { albums, .. } => rsx! { Gallery { albums } },
        PageBlock::Song { url, player, title, .. } => rsx! { Song { url, player, title } },
        PageBlock::Music { records, .. } => rsx! { Music { records } },
        PageBlock::Friends { people, .. } => rsx! { Friends { people } },
        PageBlock::Spaces { spaces, .. } => rsx! {
            ul { class: "things",
                for space in spaces {
                    li { key: "{space.space}", SpaceRow { space } }
                }
            }
        },
        PageBlock::Guestbook { followed, wait, .. } => rsx! { Guestbook { followed, wait } },
        PageBlock::Videos { lists, .. } => rsx! { crate::lists::Lists { lists } },
        PageBlock::Commissions { taking, note, offers, stages, jobs, .. } => rsx! { crate::commissions::Commissions { taking, note, offers, stages, jobs } },
    };
    rsx! {
        section { class: "block",
            if !title.is_empty() {
                h3 { "{title}" }
            }
            {inside}
        }
    }
}

/// An emote on a page, by its file. It says nothing that isn't said beside it.
#[component]
pub fn Small(media: String) -> Element {
    let src = files::use_src(media);
    rsx! {
        span { class: "emote", "aria-hidden": "true",
            if let Some(src) = src() {
                img { src: "{src}", alt: "", decoding: "async" }
            }
        }
    }
}

/// Where a link leads, so that nobody is surprised.
pub fn site_of(url: &str) -> String {
    let rest = url.strip_prefix("https://").unwrap_or(url);
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    // Not what is in front of it to look like another.
    let host = host.rsplit('@').next().unwrap_or_default();
    host.strip_prefix("www.").unwrap_or(host).to_owned()
}

/// Albums, each opened when someone wants it. One without a name is open from the start.
#[component]
fn Gallery(albums: Vec<Album>) -> Element {
    let app = use_app();
    let mut open = use_signal(|| None::<usize>);
    // The link that led to this album, and the tag whose pictures alone are shown.
    let mut spotted = use_signal(String::new);
    let mut only = use_signal(|| None::<String>);
    let count = albums.len();
    let point = use_point(ART, {
        let albums = albums.clone();
        move |key, first| {
            let found = albums.iter().enumerate().find_map(|(at, album)| Some((at, album.pieces.iter().find(|piece| key_of(&piece.file) == key)?)));
            if let Some((at, piece)) = found {
                open.set(Some(at));
                only.set(None);
                if first && !piece.mature {
                    app.show(Open::View(piece.file.clone()));
                }
            }
            found.is_some()
        }
    });
    use_point(PICTURES, {
        let albums = albums.clone();
        move |key, _| {
            let found = albums.iter().position(|album| album.pieces.iter().any(|piece| key_of(&piece.file) == key));
            if let Some(at) = found {
                open.set(Some(at));
                spotted.set(key.to_owned());
            }
            found.is_some()
        }
    });
    let shown = open().filter(|at| *at < count).or((count == 1 && albums[0].title.is_empty()).then_some(0));
    if let Some(album) = shown.and_then(|at| albums.get(at)) {
        let called = if album.title.is_empty() { "Pictures" } else { &*album.title };
        let tags = tags_of(album);
        let wanted = only().filter(|only| tags.iter().any(|tag| same(tag, only)));
        // By one that visitors see too, or the link would lead them nowhere.
        let key = album.pieces.iter().find(|piece| !piece.mature).or(album.pieces.first()).map(|piece| key_of(&piece.file));
        return rsx! {
            div { class: "row", "data-spot": spot(PICTURES, &spotted()),
                if count > 1 || !album.title.is_empty() {
                    button { class: "plain", r#type: "button", "aria-label": "All albums", title: "All albums", onclick: move |_| { open.set(None); only.set(None); }, Icon { name: "back" } }
                    b { "{called}" }
                }
                if let Some(of) = key {
                    CopyLink { key: "{of}", what: PICTURES, of, called: "the album {called}" }
                }
            }
            if !album.about.is_empty() {
                p { class: "quiet", "{album.about}" }
            }
            if tags.len() > 1 {
                div { class: "only-tag", role: "group", "aria-label": "Only pictures tagged",
                    for tag in tags {
                        button { key: "{tag}", r#type: "button", "aria-pressed": if wanted.as_deref().is_some_and(|only| same(&tag, only)) { "true" } else { "false" },
                            onclick: { let tag = tag.clone(); move |_| { let on = only.peek().as_deref() == Some(&*tag); only.set((!on).then(|| tag.clone())); } },
                            "#{tag}"
                        }
                    }
                }
            }
            ul { class: "pieces",
                for (at, piece) in album.pieces.iter().cloned().enumerate().filter(|(_, piece)| wanted.as_deref().is_none_or(|only| piece.tags.iter().any(|tag| same(tag, only)))) {
                    li { key: "{at}-{piece.file.media}", "data-spot": spot(ART, &key_of(&piece.file)), "data-linked": if point() == Some(key_of(&piece.file)) { "true" }, Shown { piece: piece.clone() } }
                }
            }
        };
    }
    rsx! {
        ul { class: "albums",
            for (at, album) in albums.into_iter().enumerate() {
                li { key: "{at}",
                    button { r#type: "button", onclick: move |_| open.set(Some(at)),
                        if let Some(cover) = album.pieces.iter().find(|piece| !piece.mature) {
                            Picture { file: cover.file.clone(), wide: 160, high: 160 }
                        } else {
                            span { class: "picture covered", Icon { name: "file" } }
                        }
                        b { if album.title.is_empty() { "Pictures" } else { "{album.title}" } }
                        small { "{album.pieces.len()}" }
                    }
                }
            }
        }
    }
}

fn same(one: &str, other: &str) -> bool {
    one.to_lowercase() == other.to_lowercase()
}

/// What its pictures are tagged with, each once.
fn tags_of(album: &Album) -> Vec<String> {
    let mut all: Vec<String> = vec![];
    for tag in album.pieces.iter().flat_map(|piece| &piece.tags) {
        if !all.iter().any(|there| same(there, tag)) {
            all.push(tag.clone());
        }
    }
    all
}

#[component]
fn Shown(piece: Piece) -> Element {
    let app = use_app();
    let mut seen = use_signal(|| false);
    let file = piece.file.clone();
    rsx! {
        if piece.mature && !seen() {
            button { class: "picture covered", r#type: "button", onclick: move |_| seen.set(true), "Mature. Press to show." }
        } else {
            button { class: "view", r#type: "button", "aria-label": if piece.title.is_empty() { "Look at the picture" } else { "Look at {piece.title}" }, onclick: move |_| app.show(Open::View(file.clone())), Picture { file: piece.file.clone(), wide: 160, high: 160 } }
        }
        span { class: "row",
            b { "{piece.title}" }
            CopyLink { what: ART, of: key_of(&piece.file), called: if piece.title.is_empty() { "the picture" } else { "{piece.title}" } }
        }
        if !piece.about.is_empty() {
            small { "{piece.about}" }
        }
        if !piece.tags.is_empty() {
            small { class: "tags", for tag in piece.tags { span { "#{tag}" } } }
        }
    }
}

#[component]
fn Song(url: String, player: Option<purrlor_core::protocol::Player>, title: String) -> Element {
    let owner = use_context::<Signal<On>>().read().owner;
    if player.is_none() {
        return rsx! { a { class: "listen", href: "{url}", target: "_blank", rel: "noreferrer noopener nofollow", Icon { name: "play" } span { "Listen on {site_of(&url)}" } } };
    }
    let title = if title.is_empty() { "the song".into() } else { title };
    rsx! { Media { of: owner, embed: Embed { url, player, title, kind: EmbedKind::Player, ..Embed::default() } } }
}

#[component]
fn Friends(people: Vec<Person>) -> Element {
    let app = use_app();
    if people.is_empty() {
        return rsx! { p { class: "quiet", "Nobody yet." } };
    }
    rsx! {
        ul { class: "friends",
            for person in people {
                li { key: "{person.account}", title: "@{words::short(&person.name)}",
                    To { at: profile_of(app, &person), Face { person: person.clone() } span { {called(&person)} } }
                }
            }
        }
    }
}

#[component]
fn SpaceRow(space: PageSpace) -> Element {
    let app = use_app();
    let on = use_context::<Signal<On>>();
    let mut busy = use_signal(|| false);
    let there = !on.read().visiting && app.place(space.space).is_some();
    let id = space.space;
    // A Space of this server needs no server named.
    let server = space.server.clone().filter(|server| *server != home(app));
    rsx! {
        b { "{space.name}" }
        if there {
            button { class: "link", r#type: "button", "aria-label": "Open {space.name}", onclick: move |_| app.go(At::Space(id, None)), "Open" }
        } else if !on.read().visiting && !on.read().trying {
            button { class: "link", r#type: "button", disabled: busy(), "aria-label": "Join {space.name}",
                onclick: move |_| {
                    let server = server.clone();
                    async move {
                        busy.set(true);
                        if app.settle(Action::SpaceJoin { space: id, invite: None, server }).await {
                            app.go_when_there(id, None).await;
                        }
                        busy.set(false);
                    }
                },
                "Join"
            }
        }
    }
}

// --- Guestbook ----------------------------------------------------------------------------------------------

#[component]
fn Guestbook(followed: bool, wait: u32) -> Element {
    let app = use_app();
    let on = use_context::<Signal<On>>();
    let addresses = use_context::<files::Addresses>();
    let mut signatures = use_signal(|| None::<Vec<Signature>>);
    let (mut more, mut busy, mut failed) = (use_signal(|| false), use_signal(|| false), use_signal(|| None::<Code>));
    let mut text = use_signal(String::new);
    let still = move || on.peek().visiting || on.peek().trying;
    // The newest, or those before what is there.
    let load = use_callback(move |older: bool| {
        if still() {
            return;
        }
        spawn(async move {
            let Some(client) = app.now() else { return };
            let before = if older { signatures.peek().as_ref().and_then(|all| all.last().map(|one| one.at)) } else { None };
            match client.get(Query::Guestbook { account: on.peek().owner, before }).await {
                Ok(Answer::Guestbook { signatures: new, more: rest, files }) => {
                    addresses.take(files);
                    let had = if older { signatures.take().unwrap_or_default() } else { vec![] };
                    signatures.set(Some(had.into_iter().chain(new).collect()));
                    more.set(rest);
                    failed.set(None);
                }
                Ok(_) => {}
                Err(code) => failed.set(Some(code)),
            }
        });
    });
    use_effect(move || {
        let owner = on.read().owner;
        if (app.status)() == Status::Online && owner != Id(Default::default()) {
            load.call(false);
        }
    });
    let me = app.account().map(|account| account.id);
    // How long they wait before they can sign again, by what they signed last.
    let ends = use_memo(use_reactive!(|wait| {
        let last = signatures.read().iter().flatten().filter(|one| Some(one.by.account) == me).map(|one| one.at).max();
        last.filter(|_| wait > 0 && !on.read().own).map_or(0, |at| at + i64::from(wait) * 1000)
    }));
    let mut left = use_signal(|| 0_u32);
    use_effect(move || {
        let until = ends();
        spawn(async move {
            while *ends.peek() == until {
                let now = u32::try_from((until - now() + 999) / 1000).unwrap_or(0);
                if *left.peek() != now {
                    left.set(now);
                }
                if now == 0 {
                    break;
                }
                sleep(Duration::from_secs(1)).await;
            }
        });
    });
    if on.read().visiting {
        return rsx! { p { class: "quiet", "Sign in to read and sign this guestbook." } };
    }
    if on.read().trying {
        return rsx! { p { class: "quiet", "What people write shows here." } };
    }
    let sign = move |event: FormEvent| {
        event.prevent_default();
        let said = text.peek().trim().to_owned();
        if said.is_empty() || busy() {
            return;
        }
        spawn(async move {
            busy.set(true);
            if app.settle(Action::GuestbookSign { account: on.peek().owner, signature: Id::new(), text: said }).await {
                text.set(String::new());
                load.call(false);
            }
            busy.set(false);
        });
    };
    rsx! {
        form { class: "sign", onsubmit: sign,
            textarea { rows: 2, maxlength: MAX_SIGNATURE as i64, placeholder: "Write something nice", "aria-label": "Write in the guestbook", value: "{text}", oninput: move |event| text.set(event.value()) }
            button { class: "wide", disabled: busy() || left() > 0 || text.read().trim().is_empty(), "Sign" }
            small { class: "quiet",
                if left() > 0 {
                    "You can sign again in {long(left())}."
                } else if !text.read().is_empty() {
                    "{text.read().chars().count()} / {MAX_SIGNATURE}"
                } else if wait > 0 && !on.read().own {
                    "One signature every {long(wait)} from each person."
                }
            }
        }
        if followed && !on.read().own {
            p { class: "quiet", "Only people {words::short(&on.read().name)} follows can sign." }
        }
        if let Some(code) = failed() {
            p { class: "wrong", "{words::why(code)}" }
        }
        if let Some(all) = signatures() {
            if all.is_empty() {
                p { class: "quiet", "Nobody has signed it yet." }
            }
            ul { class: "signatures",
                for one in all {
                    li { key: "{one.id}",
                        Face { person: one.by.clone(), small: true }
                        div {
                            Who { person: one.by.clone() }
                            p { class: "words", "{one.text}" }
                            small { {words::moment(one.at, now())} }
                        }
                        if on.read().own || me == Some(one.by.account) {
                            button { class: "plain", r#type: "button", title: "Remove", "aria-label": "Remove what {called(&one.by)} wrote",
                                onclick: move |_| async move {
                                    if app.settle(Action::GuestbookRemove { account: on.peek().owner, signature: one.id }).await && let Some(all) = signatures.write().as_mut() {
                                        all.retain(|there| there.id != one.id);
                                    }
                                },
                                Icon { name: "trash" }
                            }
                        }
                    }
                }
            }
            if more() {
                button { class: "link", r#type: "button", onclick: move |_| load.call(true), "Older" }
            }
        }
    }
}

// --- Music --------------------------------------------------------------------------------------------------

pub fn provide_pointed() {
    let pointed = use_signal(|| Point::read(&host::path()));
    let shown = use_hook(|| CopyValue::new(false));
    use_context_provider(|| Pointed { at: pointed, shown });
}

/// Minutes and seconds, and hours when there are any.
pub fn long(seconds: u32) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes}:{seconds:02}") }
}

/// What is said of an album below its name. How long it takes only if that is known of each song.
fn about_record(record: &Record, plays: bool) -> String {
    let mut all: Vec<String> = plays.then(|| "Playing".into()).into_iter().chain(record.year.map(|year| year.to_string())).collect();
    all.push(if record.tracks.len() == 1 { "1 song".into() } else { format!("{} songs", record.tracks.len()) });
    if !record.tracks.is_empty() && record.tracks.iter().all(|track| track.seconds > 0) {
        all.push(long(record.tracks.iter().fold(0, |sum, track| sum.saturating_add(track.seconds))));
    }
    all.join(" · ")
}

#[component]
fn Music(records: Vec<Record>) -> Element {
    let tunes = use_context::<Tunes>();
    let mut playing = use_context::<Playing>().0;
    let on = use_context::<Signal<On>>();
    let mut open = use_signal(|| 0_usize);
    let point = use_point(MUSIC, {
        let records = records.clone();
        move |key, _| {
            let found = records.iter().position(|record| record.tracks.iter().any(|track| key_of(&track.file) == key));
            if let Some(at) = found {
                open.set(at);
            }
            found.is_some()
        }
    });
    let whole = use_point(SONGS, {
        let records = records.clone();
        move |key, _| {
            let found = records.iter().position(|record| record.tracks.iter().any(|track| key_of(&track.file) == key));
            if let Some(at) = found {
                open.set(at);
            }
            found.is_some()
        }
    });
    let now = use_memo(move || tunes.queue.read().as_ref().map(|queue| queue.now().track.file.media.clone()));
    rsx! {
        ul { class: "records",
            for (at, record) in records.into_iter().enumerate() {
                li { key: "{at}", "data-spot": whole().filter(|key| record.tracks.iter().any(|track| key_of(&track.file) == *key)).map(|key| spot(SONGS, &key)),
                    button { class: "record", r#type: "button", "aria-expanded": if open() == at { "true" } else { "false" }, onclick: move |_| open.set(if open() == at { usize::MAX } else { at }),
                        if let Some(cover) = record.cover.clone() {
                            Picture { file: cover, wide: 56, high: 56 }
                        } else {
                            span { class: "picture covered", Icon { name: "note" } }
                        }
                        span {
                            b { if record.title.is_empty() { "Songs" } else { "{record.title}" } }
                            small { {about_record(&record, record.tracks.iter().any(|track| now().as_ref() == Some(&track.file.media)))} }
                        }
                    }
                    if open() == at {
                        if !record.about.is_empty() {
                            p { class: "quiet", "{record.about}" }
                        }
                        if let Some(first) = record.tracks.first() {
                            div { class: "row",
                                button { class: "wide", r#type: "button",
                                    onclick: {
                                        let record = record.clone();
                                        move |_| {
                                            playing.set(None);
                                            tunes.play(&record, 0, |track| link_to(&on.peek(), MUSIC, &key_of(&track.file)));
                                        }
                                    },
                                    Icon { name: "play" }
                                    "Play the album"
                                }
                                CopyLink { what: SONGS, of: key_of(&first.file), called: if record.title.is_empty() { "the album".to_owned() } else { format!("the album {}", record.title) } }
                            }
                        }
                        ol { class: "tracks",
                            for (place, track) in record.tracks.iter().cloned().enumerate() {
                                li { key: "{place}", "data-spot": spot(MUSIC, &key_of(&track.file)), "data-linked": if point() == Some(key_of(&track.file)) { "true" },
                                    button { r#type: "button", "aria-label": if now() == Some(track.file.media.clone()) && tunes.sounds() { "Pause {track.title}" } else { "Play {track.title}" }, "aria-current": if now() == Some(track.file.media.clone()) { "true" },
                                        onclick: {
                                            let (record, media) = (record.clone(), track.file.media.clone());
                                            move |_| {
                                                // The one that is on stops, and goes on.
                                                if now() == Some(media.clone()) && playing.peek().is_none() {
                                                    return tunes.toggle();
                                                }
                                                // Not two at once.
                                                playing.set(None);
                                                tunes.play(&record, place, |track| link_to(&on.peek(), MUSIC, &key_of(&track.file)));
                                            }
                                        },
                                        if now() == Some(track.file.media.clone()) && tunes.sounds() { Icon { name: "pause" } } else { Icon { name: "play" } }
                                        span { b { "{track.title}" } if !track.artist.is_empty() { small { "{track.artist}" } } }
                                        if track.seconds > 0 {
                                            small { {long(track.seconds)} }
                                        }
                                    }
                                    CopyLink { what: MUSIC, of: key_of(&track.file), called: track.title.clone() }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Whether someone's page has anything on it.
pub fn is_empty(page: &Page) -> bool {
    page.0.iter().all(|block| *block == PageBlock::Unknown)
}


impl On {
    pub fn of(app: App, person: &Person, visiting: bool) -> Self {
        Self { owner: person.account, name: person.name.clone(), own: app.account().is_some_and(|account| account.id == person.account), visiting, trying: false }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_look_is_only_what_the_editor_makes() {
        let look = style_of(&PageStyle { corners: 9, border: Border::Glow, heading: Font::Pixel, ..PageStyle::default() });
        assert!(look.contains("--page-corners:9px") && look.contains("--page-glow:0 0 14px #3b3054bf") && look.contains("Pixelify"), "{look}");
        assert!(style_of(&PageStyle { text: "red;}".into(), ..PageStyle::default() }).is_empty());
        assert!(style_of(&PageStyle { back: "#fafafa".into(), ..PageStyle::default() }).starts_with("color-scheme:light"));
        assert!(style_of(&PageStyle { accent: "#ffffff".into(), ..PageStyle::default() }).contains("--on-accent:#0a0f14"));
        assert!((contrast("#000000", "#ffffff") - 21.0).abs() < 0.01);
    }

    #[test]
    fn a_link_can_be_to_one_thing() {
        let read = |path: &str| Point::read(path).map(|point| (point.name, point.what, point.key));
        let is = |name: &str, what: &str, key: &str| Some((name.to_owned(), what.to_owned(), key.to_owned()));
        assert_eq!(read("/u/mochi/art/0123456789abcdef"), is("mochi", ART, "0123456789abcdef"));
        assert_eq!(read(&format!("/u/mochi:purr.example/commissions/{}", encoded("Full body / 2"))), is("mochi:purr.example", OFFERS, "Full body / 2"));
        for none in ["/u/mochi", "/u/mochi/else/x", "/p/mochi/art/x", "/u/mochi/art/x/y", "/"] {
            assert_eq!(read(none), None, "{none}");
        }
        assert_eq!(key_of(&File { media: "purr.example/0123456789abcdef0123".into(), ..File::default() }), "0123456789abcdef");
    }

    #[test]
    fn an_album_says_how_long_it_is() {
        let track = |seconds| purrlor_core::protocol::Track { title: String::new(), file: File::default(), artist: String::new(), seconds };
        let record = |tracks| Record { title: String::new(), year: Some(2024), about: String::new(), cover: None, tracks };
        assert_eq!(about_record(&record(vec![track(3000), track(605)]), false), "2024 · 2 songs · 1:00:05");
        assert_eq!(about_record(&record(vec![track(3000), track(0)]), true), "Playing · 2024 · 2 songs");
    }

    #[test]
    fn links_say_where_they_lead() {
        for (url, site) in [("https://www.cats.example/a?b", "cats.example"), ("https://good.example@evil.example/", "evil.example"), ("https://cats.example", "cats.example")] {
            assert_eq!(site_of(url), site);
        }
        assert_eq!(long(61), "1:01");
        assert_eq!(long(3661), "1:01:01");
    }
}
