//! Changing one's own profile: who one is, how the page looks and what is on it, with the page as it will be beside
//! it. Nothing is changed before it is saved.
use std::{cell::{Cell, RefCell}, collections::BTreeSet, rc::Rc, time::Duration};

use dioxus::prelude::*;
use purrlor_core::{Status, sleep, protocol::{
    Account, Action, Album, Background, Border, Code, Effect, Emote, File, Fit, Font, MAX_ALBUMS, MAX_BIO, MAX_BLOCKS, MAX_CAPTION, MAX_DISPLAY, MAX_FRIENDS, MAX_LINE_LENGTH, MAX_PAGE_LINKS, MAX_PAGE_PICTURES,
    MAX_PAGE_SPACES, MAX_PAGE_TEXT, MAX_PIECES, MAX_RECORDS, MAX_TAGS, MAX_TRACKS, MAX_WORD, MAX_WORDS, Page, PageBlock, PageDraft, PageLink, PageSpace, PageStyle, Person, Piece, Profile as Theirs, Record, Shows, Side, Stroke, Taking, Track, VideoList, is_page_link, MAX_LISTED, MAX_LISTS,
}};
use serde_json::json;

use crate::{
    commissions::{self, EditCommissions}, dms::People, emotes::Image, lists::EditLists, order::{self, InOrder, Moved, Order, use_order}, files::{self, Picture}, host, page, profile::{Banner, Head, ask, colour}, social::{Portrait, Social, called, handle, home, use_social},
    state::{App, At, use_app}, themed::{On, Parts as Shown, Small, Themed, contrast, font_name, name_of}, ui::{Dialog, Field, Icon, Pick, Switch, Tabs}, upload::{Chosen, Crop, use_uploads_cropped}, words, write::emotes_of,
};

const PICTURES: &str = "image/png,image/jpeg,image/gif,image/webp";
const SONGS: &str = "audio/*,.mp3,.ogg,.oga,.opus,.flac,.wav,.m4a,.aac,.webm";
const ABOUT: &str = "You";
const LOOK: &str = "Look";
const PAGE: &str = "Your page";

/// The page being made: each part with a number of its own, so that moving one moves its fields with it. Those on the
/// left come first.
pub type Parts = Signal<Vec<(u32, PageBlock)>>;

pub fn change(mut parts: Parts, key: u32, work: impl FnOnce(&mut PageBlock)) {
    if let Some((_, block)) = parts.write().iter_mut().find(|(there, _)| *there == key) {
        work(block);
    }
}

/// Puts a part after the others of its side.
fn put(parts: &mut Vec<(u32, PageBlock)>, key: u32, block: PageBlock) {
    let at = if block.side() == Side::Left { parts.iter().take_while(|(_, block)| block.side() == Side::Left).count() } else { parts.len() };
    parts.insert(at, (key, block));
}

/// What the server won't take, said before it is sent.
fn wrong_with(page: &[PageBlock]) -> Option<String> {
    let (mut pictures, mut albums, mut pieces, mut records, mut tracks) = (0, 0, 0, 0, 0);
    let mut links: Vec<&str> = vec![];
    let mut buttons = 0;
    for block in page {
        match block {
            PageBlock::Links { links: some, .. } => {
                buttons += some.len();
                links.extend(some.iter().map(|link| &*link.url));
            }
            PageBlock::Picture { link, .. } => {
                pictures += 1;
                links.extend((!link.is_empty()).then_some(&**link));
            }
            PageBlock::Song { url, .. } => links.push(url),
            PageBlock::Gallery { albums: some, .. } => {
                albums += some.len();
                pieces += some.iter().map(|album| album.pieces.len()).sum::<usize>();
            }
            PageBlock::Music { records: some, .. } => {
                records += some.len();
                tracks += some.iter().map(|record| record.tracks.len()).sum::<usize>();
                pictures += some.iter().filter(|record| record.cover.is_some()).count();
            }
            PageBlock::Friends { people, .. } if people.len() > MAX_FRIENDS => return Some(format!("{MAX_FRIENDS} friends fit at most.")),
            PageBlock::Spaces { spaces, .. } if spaces.len() > MAX_PAGE_SPACES => return Some(format!("{MAX_PAGE_SPACES} Spaces fit at most.")),
            PageBlock::Videos { lists, .. } if lists.len() > MAX_LISTS || lists.iter().map(|list| list.posts.len()).sum::<usize>() > MAX_LISTED => return Some(format!("{MAX_LISTS} lists with {MAX_LISTED} videos fit at most.")),
            PageBlock::Commissions { offers, jobs, .. } => if let Some(why) = commissions::wrong_with(offers, jobs) { return Some(why) },
            PageBlock::Unknown => return Some("One part was made with a newer version. Remove it to save the page here.".into()),
            _ => {}
        }
    }
    let most = [
        (page.len(), MAX_BLOCKS, "parts"), (pictures, MAX_PAGE_PICTURES, "single pictures"), (buttons, MAX_PAGE_LINKS, "links"), (albums, MAX_ALBUMS, "albums"),
        (pieces, MAX_PIECES, "pictures in galleries"), (records, MAX_RECORDS, "music albums"), (tracks, MAX_TRACKS, "songs"),
    ];
    if let Some((_, most, what)) = most.into_iter().find(|(count, most, _)| count > most) {
        return Some(format!("A page can have {most} {what} at most."));
    }
    links.into_iter().find(|link| !is_page_link(link)).map(|link| format!("A link has to begin with https:// and have no spaces: {}", if link.is_empty() { "one is empty." } else { link }))
}

/// The page as it is saved: without parts that have nothing in them.
fn saved(parts: &[(u32, PageBlock)]) -> Vec<PageBlock> {
    parts.iter().map(|(_, block)| block.clone()).filter_map(|mut block| {
        if let Some(title) = block.title_mut() {
            *title = title.trim().to_owned();
        }
        let empty = match &mut block {
            PageBlock::Text { title, text, .. } => title.is_empty() && text.trim().is_empty(),
            PageBlock::Links { links, .. } => {
                for link in links.iter_mut() {
                    (link.title, link.url) = (link.title.trim().into(), link.url.trim().into());
                }
                links.retain(|link| !link.url.is_empty() || !link.title.is_empty());
                links.is_empty()
            }
            PageBlock::Picture { caption, link, .. } => {
                (*caption, *link) = (caption.trim().into(), link.trim().into());
                false
            }
            PageBlock::Gallery { albums, .. } => {
                albums.retain(|album| !album.pieces.is_empty());
                albums.is_empty()
            }
            PageBlock::Music { records, .. } => {
                records.retain(|record| !record.tracks.is_empty());
                records.is_empty()
            }
            PageBlock::Song { url, .. } => {
                *url = url.trim().into();
                url.is_empty()
            }
            PageBlock::Friends { people, .. } => people.is_empty(),
            PageBlock::Spaces { spaces, .. } => spaces.is_empty(),
            PageBlock::Videos { lists, .. } => {
                lists.retain(|list| !list.posts.is_empty());
                lists.iter_mut().for_each(|list| list.title = list.title.trim().into());
                lists.is_empty()
            }
            PageBlock::Commissions { note, offers, stages, jobs, .. } => {
                commissions::tidy(note, offers, stages, jobs);
                false
            }
            // None was chosen yet.
            PageBlock::Divider { stroke, emote, .. } => {
                if *stroke == Stroke::Emotes && emote.is_none() {
                    *stroke = Stroke::Line;
                }
                false
            }
            PageBlock::Guestbook { .. } | PageBlock::Unknown => false,
        };
        (!empty).then_some(block)
    }).collect()
}

/// Looks to begin with. The first three are what the old Purrlor began with.
fn looks() -> Vec<(&'static str, PageStyle)> {
    let color = str::to_owned;
    let of = |[back, text, accent, link, block, line]: [&str; 6]| PageStyle { back: color(back), text: color(text), accent: color(accent), link: color(link), block: color(block), line: color(line), ..PageStyle::default() };
    let blend = |from: &str, to: &str, turn| Background::Blend { from: color(from), to: color(to), turn };
    vec![
        ("Nightfur", PageStyle { heading: Font::Display, body: Font::Figtree, corners: 12, ..of(["#0d0a13", "#f4effa", "#ffb547", "#ffcb7a", "#1a1524", "#2b2439"]) }),
        ("Y2K Chatroom", PageStyle { background: blend("#3a0f5c", "#062a46", 160), heading: Font::Rounded, body: Font::Rounded, corners: 16, border: Border::Glow, solid: 85, effect: Effect::Sparkles, ..of(["#170a22", "#fdf5ff", "#ff2f92", "#4be0ff", "#2a1640", "#00e0ff"]) }),
        ("Lola", PageStyle { background: blend("#2a0618", "#0a0508", 180), heading: Font::Handwriting, body: Font::Figtree, corners: 20, effect: Effect::Hearts, ..of(["#0a0508", "#fff3f8", "#ff1f8f", "#ff7ab8", "#180e15", "#3a1f2c"]) }),
        ("Orbital", PageStyle { background: blend("#1b1236", "#07060f", 200), effect: Effect::Stars, ..PageStyle::default() }),
        ("Arcade", PageStyle { heading: Font::Pixel, body: Font::Mono, border: Border::Double, solid: 100, ..of(["#050a08", "#d8ffe9", "#39ff88", "#7dffd0", "#0b1712", "#39ff88"]) }),
        ("Paper", PageStyle { heading: Font::Typewriter, body: Font::Serif, corners: 2, border: Border::Dashed, solid: 100, ..of(["#efe6d3", "#2b2118", "#8a2f1b", "#8a2f1b", "#fbf6ea", "#b9a47f"]) }),
        ("Daylight", PageStyle { background: blend("#dff1ff", "#fde8f4", 150), heading: Font::Rounded, body: Font::Figtree, corners: 18, solid: 95, ..of(["#eef6fd", "#1b2430", "#1f5fbf", "#1f5fbf", "#ffffff", "#c9d9ea"]) }),
    ]
}

/// What the editor begins with: the profile as others see it, and the page that was being made, if there is one.
#[derive(Clone, PartialEq)]
struct Begun {
    profile: Rc<Theirs>,
    draft: Option<Rc<PageDraft>>,
    /// The server keeps a draft. One before 2027 doesn't.
    keeps: bool,
}

async fn begin(app: App, social: Social, addresses: files::Addresses, mine: String) -> Result<Begun, Code> {
    let profile = ask(app, social, addresses, mine).await?;
    let found = host::request("GET", "auth/page-draft", None).await.ok().and_then(|found| serde_json::from_value::<Option<PageDraft>>(found).ok());
    // A newer app wrote it, and this one would take out what it doesn't know.
    let strange = |page: &Page| page.0.contains(&PageBlock::Unknown);
    let keeps = found.as_ref().is_some_and(|draft| !strange(&profile.page) && !draft.as_ref().is_some_and(|draft| strange(&draft.page)));
    let draft = found.flatten().filter(|_| keeps).map(|mut draft| {
        addresses.take(std::mem::take(&mut draft.files));
        Rc::new(draft)
    });
    Ok(Begun { profile, draft, keeps })
}

/// How the draft is doing.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Kept {
    Saving,
    Saved,
    Failed,
}

/// A page that isn't what others see yet: its parts, finished or not, and how it looks.
type Made = (Page, Option<PageStyle>);

/// Saves the page while it is being made, so that it is there again wherever they go on with it.
#[derive(Clone)]
struct Keeper {
    /// Counts what is to be saved: only the last of it is.
    round: Rc<Cell<u32>>,
    /// One is on its way to the server.
    busy: Rc<Cell<bool>>,
    /// The server has one.
    there: Rc<Cell<bool>>,
    how: Signal<Kept>,
}

impl Keeper {
    fn say(&self, now: Kept) {
        // The window may be gone.
        let mut how = self.how;
        if let Ok(mut how) = how.try_write() {
            *how = now;
        }
    }

    /// Once nothing more was changed for a moment. Outlives the window.
    fn soon(&self, made: Option<Made>) {
        let round = self.round.get() + 1;
        self.round.set(round);
        self.say(Kept::Saving);
        let keeper = self.clone();
        dioxus::core::spawn_forever(async move {
            sleep(Duration::from_millis(1500)).await;
            if keeper.round.get() == round {
                keeper.now(made).await;
            }
        });
    }

    /// This is what they are making, or nothing but what others see already. False if the server didn't take it.
    async fn now(&self, made: Option<Made>) -> bool {
        self.round.set(self.round.get() + 1);
        while self.busy.replace(true) {
            sleep(Duration::from_millis(50)).await;
        }
        self.say(Kept::Saving);
        let some = made.is_some();
        let done = match made {
            Some((page, style)) => host::request("PUT", "auth/page-draft", Some(json!(PageDraft { page, style: style.map(Box::new), ..PageDraft::default() }))).await.is_ok(),
            None => !self.there.get() || host::request("DELETE", "auth/page-draft", None).await.is_ok(),
        };
        if done {
            self.there.set(some);
        }
        self.busy.set(false);
        self.say(if done { Kept::Saved } else { Kept::Failed });
        done
    }
}

/// The editor of one's own profile. `look` is someone else's, to try on one's own page.
#[component]
pub fn EditProfile(#[props(default)] page: bool, #[props(default)] look: Option<Rc<PageStyle>>) -> Element {
    let app = use_app();
    let social = use_social();
    let addresses = use_context::<files::Addresses>();
    let mine = app.account().map(|account| handle(&account.name, &home(app))).unwrap_or_default();
    // Asked for afresh: what is saved goes on top of what the server has.
    let mut had = use_resource(move || begin(app, social, addresses, mine.clone()));
    // Once: what they do about it after that is their own.
    let mut look = use_signal(|| look);
    let changed = use_signal(|| false);
    // They want to leave with changes that aren't saved.
    let mut leaving = use_signal(|| false);
    let leave = move |()| {
        if !changed() {
            return app.close();
        }
        leaving.set(true);
        page::call("enter", &[json!("profile-leaving")]);
    };
    rsx! {
        Dialog { title: "Your profile", wide: true, onclose: leave,
            if leaving() {
                div { id: "profile-leaving", class: "row leaving", role: "alertdialog", "aria-label": "Your changes aren't saved",
                    span { "Your changes aren't saved." }
                    button { class: "wide", r#type: "button", onclick: move |_| leaving.set(false), "Keep editing" }
                    button { class: "link danger", r#type: "button", onclick: move |_| app.close(), "Throw them away" }
                }
            }
            match had() {
                None => rsx! { p { class: "body quiet", "Loading…" } },
                Some(Err(code)) => rsx! { p { class: "body wrong", "{words::why(code)}" } },
                Some(Ok(begun)) => rsx! {
                    Editor { begun, look: look(), changed, leave, page,
                        again: move |()| {
                            look.set(None);
                            had.clear();
                            had.restart();
                        },
                    }
                },
            }
        }
    }
}

/// Whether their page is shown to people who aren't signed in. It takes hold as soon as it is turned.
#[component]
fn PublicSwitch() -> Element {
    let app = use_app();
    let mut on = use_signal(|| None::<bool>);
    let (mut busy, mut shut) = (use_signal(|| false), use_signal(|| false));
    use_future(move || async move {
        if let Ok(answer) = host::request("GET", "auth/public-page", None).await {
            shut.set(answer["shut"] == true);
            on.set(answer["on"].as_bool());
        }
    });
    let Some(now) = on() else { return rsx! {} };
    let url = app.account().map(|account| format!("{}{}", host::origin(), At::Person(handle(&account.name, &home(app))).path())).unwrap_or_default();
    // The posts are said first when there's an address, so that it ends the text and is copied without anything after it.
    let posts = "Your public posts, with your picture and name, are public either way.";
    let said = if shut() { "An admin of this server keeps your page from people who aren’t signed in, whatever this says.".into() } else if now { format!("{posts} Anyone with the link can see your page, bio and banner: {url}") } else { format!("Off: signed-out visitors see “Sign in to see this page”. People signed in to Purrlor can always open it. {posts}") };
    rsx! {
        Switch {
            label: "Show my page to people who aren’t signed in",
            hint: said,
            on: now, disabled: busy(),
            onchange: move |next: bool| async move {
                busy.set(true);
                if app.ask("PUT", "auth/public-page", Some(json!({ "on": next }))).await.is_some() {
                    on.set(Some(next));
                }
                busy.set(false);
            },
        }
    }
}

/// Ready colours for a name. All of them read well on dark and on light.
const COLORS: &[(&str, &str)] = &[
    ("Pink", "#ff8fab"), ("Peach", "#ff9e7a"), ("Yellow", "#ffd166"), ("Lime", "#b9f18c"), ("Mint", "#6ee7b7"),
    ("Sky", "#7dd3fc"), ("Blue", "#a5b4fc"), ("Lilac", "#d8b4fe"), ("Orchid", "#f0abfc"), ("Silver", "#e5e7eb"),
];

/// `again` begins anew with what the server has.
#[component]
fn Editor(begun: Begun, look: Option<Rc<PageStyle>>, changed: Signal<bool>, leave: EventHandler<()>, page: bool, again: EventHandler<()>) -> Element {
    let app = use_app();
    let social = use_social();
    let addresses = use_context::<files::Addresses>();
    let Begun { profile, draft, keeps } = begun;
    let at = use_signal(|| if look.is_some() { LOOK } else if page { PAGE } else { ABOUT });
    let mut previewing = use_signal(|| false);
    let display = use_signal(|| profile.person.display.clone());
    let mut bio = use_signal(|| profile.bio.clone());
    let mut color = use_signal(|| profile.color.clone());
    // The new one, `None` for as it was, and empty for none.
    let mut avatar = use_signal(|| None::<String>);
    let mut banner = use_signal(|| None::<File>);
    let mut bannerless = use_signal(|| false);
    let in_order = |page: &Page| {
        let mut parts = vec![];
        for (block, key) in page.0.iter().cloned().zip(0..) {
            put(&mut parts, key, block);
        }
        parts
    };
    let had_style = use_hook(|| draft.as_ref().map_or(profile.style.as_deref(), |draft| draft.style.as_deref()).cloned());
    let style = use_signal(|| look.as_deref().cloned().or(had_style.clone()));
    let parts: Parts = use_signal(|| in_order(draft.as_ref().map_or(&profile.page, |draft| &draft.page)));
    // As others see it, in the order it is shown here.
    let first = use_hook(|| Rc::new(saved(&in_order(&profile.page))));
    let how = use_signal(|| Kept::Saved);
    let keeper = use_hook(|| Keeper { round: Rc::default(), busy: Rc::default(), there: Rc::new(Cell::new(draft.is_some())), how });
    // What the server has of it, or is about to.
    let last = use_hook(|| Rc::new(RefCell::new((raw(&parts.peek()), had_style))));
    // The page isn't what others see.
    let apart = use_memo({
        let (old, first) = (profile.clone(), first.clone());
        move || style.read().as_ref() != old.style.as_deref() || saved(&parts.read()) != *first
    });
    use_effect({
        let keeper = keeper.clone();
        move || {
            let now = (raw(&parts.read()), style());
            if keeps && *last.borrow() != now {
                last.replace(now.clone());
                keeper.soon(apart().then_some(now));
            }
        }
    });
    let mut sure = use_signal(|| None::<Sure>);
    let mut busy = use_signal(|| false);
    let arriving = use_context_provider(|| Arriving(Signal::new(BTreeSet::new()))).0;
    use_order(parts, "builder-fields");
    use_effect({
        let old = profile.clone();
        let mut changed = changed;
        move || {
            let now = display() != old.person.display || bio() != old.bio || color() != old.color || avatar().is_some() || banner().is_some() || bannerless()
                || (apart() && (!keeps || how() == Kept::Failed)) || !arriving.read().is_empty();
            if *changed.peek() != now {
                changed.set(now);
            }
        }
    });
    let old = profile.clone();
    let mine = handle(&profile.person.name, &home(app));
    // With the page, or without it: then that stays a draft.
    let save = use_callback({
        let (keeper, mine) = (keeper.clone(), mine.clone());
        move |with_page: bool| {
            let now = saved(&parts.peek());
            let turned = with_page && now != *first;
            if let Some(why) = wrong_with(&now).filter(|_| turned) {
                return app.say_bad(why);
            }
            let name = display.peek().trim().to_owned();
            if name.chars().count() > MAX_DISPLAY || bio.peek().chars().count() > MAX_BIO {
                return app.say_bad("The name or the text about you is too long.");
            }
            let changed = |new: String, old: &str| (new != old).then_some(new);
            let display = changed(name, &old.person.display);
            let bio = changed(bio.peek().trim().to_owned(), &old.bio);
            let color = changed(color.peek().clone(), &old.color);
            let avatar = avatar.peek().clone();
            let banner = banner.peek().as_ref().map(|file| file.media.clone()).or(bannerless.peek().then(String::new));
            let page = turned.then_some(Page(now));
            let (look, style_now) = (style.peek().clone(), style.peek().clone());
            // Saving a page that was brought over says that it is right as it is, and saying its look again tells the server.
            let restyled = with_page && (look.as_ref() != old.style.as_deref() || old.brought);
            let plain = restyled && look.is_none();
            let style = look.filter(|_| restyled).map(Box::new);
            let (keeper, mine) = (keeper.clone(), mine.clone());
            let draft = (!with_page && *apart.peek()).then(|| (raw(&parts.peek()), style_now));
            busy.set(true);
            // Outlives the window.
            dioxus::core::spawn_forever(async move {
                if keeps && !with_page && !keeper.now(draft).await {
                    busy.set(false);
                    return app.say_bad("Your draft couldn't be saved. Try again in a moment.");
                }
                if !plain && display.is_none() && bio.is_none() && color.is_none() && avatar.is_none() && banner.is_none() && page.is_none() && style.is_none() {
                    return app.close();
                }
                if app.settle(Action::ProfileChange { display, bio, color, avatar, banner, page, style, plain }).await {
                    // Everyone sees it now, so there is nothing left to go on with.
                    if keeps && with_page {
                        keeper.now(None).await;
                    }
                    let _ = ask(app, social, addresses, mine).await;
                    app.close();
                } else {
                    busy.set(false);
                }
            });
        }
    });
    // Back to what others see, and off the page with what they see.
    let throw = {
        let keeper = keeper.clone();
        move || {
            let keeper = keeper.clone();
            busy.set(true);
            spawn(async move {
                if keeper.now(None).await {
                    again.call(());
                } else {
                    busy.set(false);
                    app.say_bad("That didn't work. Try again in a moment.");
                }
            });
        }
    };
    let take_down = {
        let keeper = keeper.clone();
        move || {
            let (keeper, mine) = (keeper.clone(), mine.clone());
            let made = (raw(&parts.peek()), style.peek().clone());
            busy.set(true);
            spawn(async move {
                // First, or it would be lost.
                if !keeper.now(Some(made)).await {
                    app.say_bad("Your page couldn't be kept as a draft, so it is still up. Try again in a moment.");
                } else if app.settle(Action::ProfileChange { display: None, bio: None, color: None, avatar: None, banner: None, page: Some(Page::default()), style: None, plain: true }).await {
                    let _ = ask(app, social, addresses, mine).await;
                    app.say("Your page is down. What you built is here as a draft.");
                    return again.call(());
                }
                busy.set(false);
            });
        }
    };
    let up = profile.style.is_some() || !profile.page.0.is_empty();
    let shown_banner = banner().or_else(|| profile.banner.clone()).filter(|_| !bannerless());
    let shown_avatar = avatar().unwrap_or_else(|| profile.person.avatar.clone().unwrap_or_default());
    let face = profile.person.name.clone();
    let mut shown = (*profile).clone();
    (shown.bio, shown.color, shown.banner) = (bio(), color(), shown_banner.clone());
    (shown.person.display, shown.person.avatar) = (display().trim().to_owned(), Some(shown_avatar.clone()).filter(|media| !media.is_empty()));
    (shown.style, shown.page) = (style().map(Box::new), Page(saved(&parts.read())));
    rsx! {
        form { class: "builder", "data-previewing": if previewing() { "true" }, onsubmit: move |event| { event.prevent_default(); save.call(true); },
            div { class: "builder-top",
                Tabs { names: vec![ABOUT, LOOK, PAGE], at }
                button { class: "wide to-preview", r#type: "button", onclick: move |_| previewing.toggle(), if previewing() { "Edit" } else { "Preview" } }
            }
            div { id: "builder-fields", class: "builder-fields", "data-sorts": "true",
                match sure() {
                    Some(Sure::Throw) => rsx! {
                        section { class: "row leaving", role: "alertdialog", "aria-label": "Throw the draft away?",
                            span { "Everything here goes back to what others see now." }
                            button { class: "wide", r#type: "button", onclick: move |_| sure.set(None), "Keep the draft" }
                            button { class: "link danger", r#type: "button", disabled: busy(), onclick: { let mut throw = throw.clone(); move |_| throw() }, "Throw it away" }
                        }
                    },
                    Some(Sure::Down) => rsx! {
                        section { class: "row leaving", role: "alertdialog", "aria-label": "Take your page down?",
                            span { "Your profile goes back to the plain look. What you built stays here as a draft, to show again later." }
                            button { class: "wide", r#type: "button", onclick: move |_| sure.set(None), "Leave it up" }
                            button { class: "link danger", r#type: "button", disabled: busy(), onclick: { let mut take_down = take_down.clone(); move |_| take_down() }, "Take it down" }
                        }
                    },
                    None if keeps && apart() => rsx! {
                        section { class: "drafted", role: "note",
                            p {
                                "Others see these changes to your page once you save. "
                                small { class: "quiet", role: "status", {match how() { Kept::Saving => "Saving the draft…", Kept::Saved => "The draft is saved.", Kept::Failed => "The draft couldn't be saved." }} }
                            }
                            button { class: "link danger", r#type: "button", onclick: move |_| sure.set(Some(Sure::Throw)), "Throw the draft away" }
                        }
                    },
                    None => rsx! {},
                }
                Panel { name: ABOUT, at,
                    Field { label: "Name", value: display, most: MAX_DISPLAY as i64, hint: "What you like to be called. Your account name shows beside it.", focus: true }
                    Line { id: "profile-bio", label: "About you", long: true, most: MAX_BIO, value: bio.peek().clone(), oninput: move |new| bio.set(new) }
                    div { class: "row",
                        Color { id: "profile-color", label: "Colour", value: colour(&color()).unwrap_or("#5ab0ff").to_owned(), oninput: move |new| color.set(new) }
                        if color.read().is_empty() {
                            small { class: "quiet", "None" }
                        } else {
                            button { class: "link", r#type: "button", onclick: move |_| color.set(String::new()), "No colour" }
                            b { class: "in-color", style: crate::faces::name_color(&color()), "aria-hidden": "true", {if display.read().trim().is_empty() { crate::words::short(&profile.person.name).to_owned() } else { display.read().trim().to_owned() }} }
                        }
                        small { class: "quiet", "For your name and your profile. In a Space the colour of a role goes first." }
                    }
                    div { class: "swatches", role: "group", "aria-label": "Colours to choose from",
                        for (called, one) in COLORS {
                            button { key: "{one}", r#type: "button", style: "background:{one}", "aria-label": "{called}", title: "{called}", "aria-pressed": if color() == *one { "true" } else { "false" }, onclick: move |_| color.set((*one).into()) }
                        }
                    }
                    div { class: "row",
                        if shown_avatar.is_empty() {
                            span { class: "avatar", style: "--hue:{words::hue(&face)}", "aria-hidden": "true", {words::initials(&face)} }
                        } else {
                            Portrait { key: "{shown_avatar}", media: shown_avatar.clone(), name: face, small: false }
                        }
                        Choose { id: "profile-avatar", label: "Change picture", crop: (1.0, 512), onpicked: move |got: Got| avatar.set(Some(got.file.media)) }
                        if !shown_avatar.is_empty() {
                            button { class: "link", r#type: "button", onclick: move |_| avatar.set(Some(String::new())), "Remove picture" }
                        }
                    }
                    div { class: "row",
                        div { class: "banner small",
                            if let Some(banner) = shown_banner.clone() {
                                Banner { key: "{banner.media}", media: banner.media }
                            }
                        }
                        Choose { id: "profile-banner", label: "Change banner", crop: (3.0, 1500), onpicked: move |got: Got| { banner.set(Some(got.file)); bannerless.set(false); } }
                        if shown_banner.is_some() {
                            button { class: "link", r#type: "button", onclick: move |_| { banner.set(None); bannerless.set(true); }, "Remove banner" }
                        }
                    }
                    crate::everyone::OwnBadges {}
                    PublicSwitch {}
                }
                Panel { name: LOOK, at, Look { style } }
                Panel { name: PAGE, at,
                    PageParts { parts }
                    if keeps && up {
                        button { class: "link danger take-down", r#type: "button", onclick: move |_| sure.set(Some(Sure::Down)), "Take my page down" }
                    }
                }
            }
            Preview { shown: Rc::new(shown) }
            div { class: "row builder-foot",
                button { class: "link", r#type: "button", onclick: move |_| leave.call(()), "Cancel" }
                if !arriving.read().is_empty() {
                    small { class: "quiet", role: "status", "Waiting for what you chose to arrive…" }
                }
                if keeps && apart() {
                    button { class: "wide", r#type: "button", disabled: busy() || !arriving.read().is_empty(), onclick: move |_| save.call(false), "Keep the page for later" }
                }
                button { class: "main", disabled: busy() || !arriving.read().is_empty(), "Save" }
            }
        }
    }
}

/// What they are asked about once more.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Sure {
    Throw,
    Down,
}

/// The parts as they are, finished or not.
fn raw(parts: &[(u32, PageBlock)]) -> Page {
    Page(parts.iter().map(|(_, block)| block.clone()).collect())
}

/// Whether a tab isn't the one on the screen.
#[derive(Clone, Copy)]
struct Away(Memo<bool>);

/// What is in one tab. Once opened it stays there, out of sight: what was chosen in it is still on its way to the server.
#[component]
fn Panel(name: &'static str, at: Signal<&'static str>, children: Element) -> Element {
    let away = use_memo(move || at() != name);
    use_context_provider(|| Away(away));
    let mut opened = use_hook(|| CopyValue::new(false));
    if away() && !opened() {
        return rsx! {};
    }
    opened.set(true);
    rsx! {
        div { role: "tabpanel", "aria-label": name, hidden: away(), {children} }
    }
}

/// The page as it will be, on a wide screen or a phone.
#[component]
fn Preview(shown: Rc<Theirs>) -> Element {
    let app = use_app();
    let mut wide = use_signal(|| false);
    let about = On { trying: true, ..On::of(app, &shown.person, false) };
    rsx! {
        section { class: "builder-preview", "aria-label": "How it will look",
            div { class: "places", role: "group", "aria-label": "Screen",
                button { r#type: "button", "aria-pressed": if wide() { "false" } else { "true" }, onclick: move |_| wide.set(false), "Phone" }
                button { r#type: "button", "aria-pressed": if wide() { "true" } else { "false" }, onclick: move |_| wide.set(true), "Wide screen" }
            }
            div { class: if wide() { "trying wide-screen" } else { "trying" },
                Themed { style: shown.style.clone(), page: shown.page.clone(), about, parts_shown: !wide(),
                    div { class: "feed",
                        div { class: "column",
                            Head { profile: shown.clone(), own: true, trying: true }
                            article { class: "post sample",
                                p { "A post of yours looks like this, with " span { class: "looks-link", "a link" } " in it." }
                            }
                            if !wide() {
                                Shown { page: shown.page.clone() }
                            }
                        }
                    }
                }
            }
        }
    }
}

// --- Look ---------------------------------------------------------------------------------------------------

#[component]
fn Look(style: Signal<Option<PageStyle>>) -> Element {
    let mut style = style;
    let mut set = move |work: &dyn Fn(&mut PageStyle)| {
        if let Some(style) = style.write().as_mut() {
            work(style);
        }
    };
    let now = style();
    let looks = use_hook(looks);
    let chosen = looks.iter().find(|(_, look)| Some(look) == now.as_ref()).map(|(name, _)| *name);
    rsx! {
        div { class: "looks", role: "group", "aria-label": "Looks to begin with",
            button { r#type: "button", "aria-pressed": if now.is_none() { "true" } else { "false" }, onclick: move |_| style.set(None), "The app's own" }
            for (name, look) in looks {
                button { key: "{name}", r#type: "button", "aria-pressed": if chosen == Some(name) { "true" } else { "false" },
                    style: "background:{look.block};color:{look.text};border-color:{look.accent}",
                    onclick: { let look = look.clone(); move |_| style.set(Some(look.clone())) },
                    span { style: "color:{look.accent}", "aria-hidden": "true", "●" }
                    "{name}"
                }
            }
        }
        if let Some(now) = now.clone() {
            if contrast(&now.text, &now.block) < 4.5 || contrast(&now.link, &now.block) < 3.0 {
                p { class: "wrong", role: "status",
                    "Your text or links are hard to read on the parts. Pick colours that are further apart. "
                    button { class: "link", r#type: "button", onclick: move |_| set(&|style| readable(style)), "Fix it" }
                }
            }
            div { class: "colors",
                Color { id: "look-back", label: "Background", value: now.back.clone(), oninput: move |new: String| set(&|style| style.back.clone_from(&new)) }
                Color { id: "look-text", label: "Text", value: now.text.clone(), oninput: move |new: String| set(&|style| style.text.clone_from(&new)) }
                Color { id: "look-accent", label: "Buttons", value: now.accent.clone(), oninput: move |new: String| set(&|style| style.accent.clone_from(&new)) }
                Color { id: "look-link", label: "Links", value: now.link.clone(), oninput: move |new: String| set(&|style| style.link.clone_from(&new)) }
                Color { id: "look-block", label: "Parts", value: now.block.clone(), oninput: move |new: String| set(&|style| style.block.clone_from(&new)) }
                Color { id: "look-line", label: "Borders", value: now.line.clone(), oninput: move |new: String| set(&|style| style.line.clone_from(&new)) }
            }
            Behind { style }
            div { class: "row",
                Pick { label: "Headings", at: font_name(now.heading).to_owned(), options: fonts(), onpick: move |new: String| set(&|style| style.heading = font_of(&new)) }
                Pick { label: "Text", at: font_name(now.body).to_owned(), options: fonts(), onpick: move |new: String| set(&|style| style.body = font_of(&new)) }
            }
            div { class: "row",
                Pick { label: "Border", at: format!("{:?}", now.border), options: vec![("Solid".into(), "Line".into()), ("None".into(), "None".into()), ("Dashed".into(), "Dashed".into()), ("Double".into(), "Double".into()), ("Glow".into(), "Glowing".into())],
                    onpick: move |new: String| set(&|style| style.border = Border::ALL.iter().copied().find(|border| format!("{border:?}") == new).unwrap_or_default()) }
                Pick { label: "Falling behind it", at: format!("{:?}", now.effect), options: vec![("None".into(), "Nothing".into()), ("Sparkles".into(), "Sparkles".into()), ("Snow".into(), "Snow".into()), ("Hearts".into(), "Hearts".into()), ("Stars".into(), "Stars".into())],
                    onpick: move |new: String| set(&|style| style.effect = Effect::ALL.iter().copied().find(|effect| format!("{effect:?}") == new).unwrap_or_default()) }
            }
            Slide { id: "look-corners", label: "Round corners", least: 0, most: 32, value: now.corners.into(), oninput: move |new: u16| set(&|style| style.corners = u8::try_from(new).unwrap_or(0).min(32)) }
            Slide { id: "look-solid", label: "How solid the parts are", least: 30, most: 100, value: now.solid.into(), oninput: move |new: u16| set(&|style| style.solid = u8::try_from(new).unwrap_or(100).clamp(30, 100)) }
        } else {
            p { class: "quiet", "Your page looks like the rest of the app. Pick a look to begin with, then change what you like about it." }
        }
    }
}

/// Black or white for what is hard to read on the parts, whichever is further from them.
fn readable(style: &mut PageStyle) {
    let best = if contrast("#000000", &style.block) >= contrast("#ffffff", &style.block) { "#000000" } else { "#ffffff" };
    if contrast(&style.text, &style.block) < 4.5 {
        style.text = best.into();
    }
    if contrast(&style.link, &style.block) < 3.0 {
        style.link = best.into();
    }
}

fn fonts() -> Vec<(String, String)> {
    Font::ALL.iter().map(|font| (font_name(*font).to_owned(), font_name(*font).to_owned())).collect()
}

fn font_of(name: &str) -> Font {
    Font::ALL.iter().copied().find(|font| font_name(*font) == name).unwrap_or_default()
}

/// What is behind the parts.
#[component]
fn Behind(style: Signal<Option<PageStyle>>) -> Element {
    let mut style = style;
    let mut set = move |new: Background| {
        if let Some(style) = style.write().as_mut() {
            style.background = new;
        }
    };
    // It stays on "A picture" until there is one.
    let mut wants = use_signal(|| false);
    let Some(now) = style() else { return rsx! {} };
    let at = match &now.background {
        _ if wants() => "picture",
        Background::Blend { .. } => "blend",
        Background::Picture { .. } => "picture",
        Background::Plain => "plain",
    };
    let (back, accent) = (now.back.clone(), now.accent.clone());
    rsx! {
        Pick { label: "Behind everything", at, options: vec![("plain".into(), "One colour".into()), ("blend".into(), "Two colours".into()), ("picture".into(), "A picture".into())],
            onpick: move |new: String| {
                wants.set(new == "picture");
                match &*new {
                    "blend" => set(Background::Blend { from: accent.clone(), to: back.clone(), turn: 160 }),
                    "plain" => set(Background::Plain),
                    _ => {}
                }
            }
        }
        if at == "picture" {
            div { class: "row",
                Choose { id: "look-picture", label: "Choose the picture",
                    onpicked: move |got: Got| {
                        wants.set(false);
                        set(Background::Picture { file: got.file, fit: Fit::Fill });
                    }
                }
                if let Background::Picture { file, fit } = now.background.clone() {
                    Picture { key: "{file.media}", file: file.clone(), wide: 90, high: 60 }
                    Pick { label: "It", inline: true, at: if fit == Fit::Tile { "tile" } else { "fill" }, options: vec![("fill".into(), "fills the page".into()), ("tile".into(), "is repeated".into())],
                        onpick: move |new: String| set(Background::Picture { file: file.clone(), fit: if new == "tile" { Fit::Tile } else { Fit::Fill } }) }
                }
            }
        } else if let Background::Blend { from, to, turn } = now.background.clone() {
            div { class: "colors",
                Color { id: "blend-from", label: "From", value: from.clone(), oninput: { let to = to.clone(); move |new: String| set(Background::Blend { from: new, to: to.clone(), turn }) } }
                Color { id: "blend-to", label: "To", value: to.clone(), oninput: { let from = from.clone(); move |new: String| set(Background::Blend { from: from.clone(), to: new, turn }) } }
            }
            Slide { id: "blend-turn", label: "Direction", least: 0, most: 359, value: turn, oninput: move |new: u16| set(Background::Blend { from: from.clone(), to: to.clone(), turn: new.min(359) }) }
        }
    }
}

#[component]
fn Color(id: &'static str, label: &'static str, value: String, oninput: EventHandler<String>) -> Element {
    rsx! {
        label { class: "color", r#for: id,
            input { id, r#type: "color", value: "{value}", oninput: move |event| oninput.call(event.value().to_lowercase()) }
            "{label}"
        }
    }
}

#[component]
fn Slide(id: &'static str, label: &'static str, least: u16, most: u16, value: u16, oninput: EventHandler<u16>) -> Element {
    rsx! {
        label { class: "slide", r#for: id,
            span { "{label}" }
            input { id, r#type: "range", min: "{least}", max: "{most}", value: "{value}", oninput: move |event| if let Ok(new) = event.value().parse() { oninput.call(new) } }
        }
    }
}

// --- Parts --------------------------------------------------------------------------------------------------

#[component]
fn PageParts(parts: Parts) -> Element {
    let mut parts = parts;
    let mut add = move |block: PageBlock| {
        let key = parts.peek().iter().map(|(key, _)| key + 1).max().unwrap_or(0);
        put(&mut parts.write(), key, block);
        page::call("enter", &[json!(format!("part-{key}"))]);
    };
    let arriving = use_context::<Arriving>();
    let all = parts();
    let count = all.len();
    let has = |wanted: fn(&PageBlock) -> bool| all.iter().any(|(_, block)| wanted(block));
    let (song, book) = (has(|block| matches!(block, PageBlock::Song { .. })), has(|block| matches!(block, PageBlock::Guestbook { .. })));
    let artist = has(|block| matches!(block, PageBlock::Commissions { .. }));
    let (title, left, right) = (String::new, Side::Left, Side::Right);
    rsx! {
        p { class: "quiet", "Your parts stand beside your posts on a wide screen, and under “Page” on a phone. Anyone with an account here can see them, and anyone at all if your page is shown to people who aren’t signed in." }
        for side in [Side::Left, Side::Right] {
            if all.iter().any(|(_, block)| block.side() == side) {
                h3 { key: "{side:?}", if side == Side::Left { "On the left" } else { "On the right" } }
            }
            ol { class: "parts",
                for (at, (key, block)) in all.iter().cloned().enumerate().filter(|(_, (_, block))| block.side() == side) {
                    li { key: "{key}", id: "part-{key}", tabindex: "-1",
                        header {
                            b { {name_of(&block)} }
                            if block != PageBlock::Unknown {
                                button { class: "link", r#type: "button", "aria-label": "Move part {at + 1} to the other side", disabled: arriving.is_for(key),
                                    onclick: move |_| {
                                        let mut parts = parts.write();
                                        let (key, mut block) = parts.remove(at);
                                        if let Some(side) = block.side_mut() {
                                            *side = if *side == Side::Left { Side::Right } else { Side::Left };
                                        }
                                        put(&mut parts, key, block);
                                    },
                                    if side == Side::Left { "To the right" } else { "To the left" }
                                }
                            }
                            button { class: "plain", r#type: "button", title: "Move up", "aria-label": "Move part {at + 1} up", disabled: at == 0 || all[at - 1].1.side() != side, onclick: move |_| parts.write().swap(at, at - 1), Icon { name: "up" } }
                            button { class: "plain", r#type: "button", title: "Move down", "aria-label": "Move part {at + 1} down", disabled: all.get(at + 1).is_none_or(|(_, next)| next.side() != side), onclick: move |_| parts.write().swap(at, at + 1), Icon { name: "down" } }
                            button { class: "plain danger", r#type: "button", title: "Remove", "aria-label": "Remove part {at + 1}", onclick: move |_| drop(parts.write().remove(at)), Icon { name: "trash" } }
                        }
                        Part { id: key, parts, block }
                    }
                }
            }
        }
        if count < MAX_BLOCKS {
            div { class: "row add",
                button { class: "wide", r#type: "button", onclick: move |_| add(PageBlock::Text { title: title(), side: left, text: String::new() }), "Add text" }
                button { class: "wide", r#type: "button", onclick: move |_| add(PageBlock::Links { title: title(), side: left, links: vec![no_link()] }), "Add links" }
                Choose { id: "add-picture", label: "Add a picture", onpicked: move |got: Got| add(PageBlock::Picture { side: right, file: got.file, caption: String::new(), link: String::new() }) }
                button { class: "wide", r#type: "button", onclick: move |_| add(PageBlock::Gallery { title: title(), side: right, albums: vec![no_album()] }), "Add a gallery" }
                if !song {
                    button { class: "wide", r#type: "button", onclick: move |_| add(PageBlock::Song { title: title(), side: left, url: String::new(), player: None }), "Add a song" }
                }
                button { class: "wide", r#type: "button", onclick: move |_| add(PageBlock::Music { title: title(), side: right, records: vec![no_record()] }), "Add your music" }
                button { class: "wide", r#type: "button", onclick: move |_| add(PageBlock::Friends { title: title(), side: left, people: vec![] }), "Add friends" }
                button { class: "wide", r#type: "button", onclick: move |_| add(PageBlock::Spaces { title: title(), side: left, spaces: vec![] }), "Add Spaces" }
                if !book {
                    button { class: "wide", r#type: "button", onclick: move |_| add(PageBlock::Guestbook { title: title(), side: right, followed: false, wait: 0, words: vec![] }), "Add a guestbook" }
                }
                button { class: "wide", r#type: "button", onclick: move |_| add(PageBlock::Videos { title: title(), side: right, lists: vec![VideoList::default()] }), "Add your videos" }
                if !artist {
                    button { class: "wide", r#type: "button", onclick: move |_| add(PageBlock::Commissions { title: title(), side: right, taking: Taking::Closed, note: String::new(), offers: vec![], stages: commissions::first_stages(), jobs: vec![] }), "Add commissions" }
                }
                button { class: "wide", r#type: "button", onclick: move |_| add(PageBlock::Divider { side: left, stroke: Stroke::Line, emote: None }), "Add a line" }
            }
        }
    }
}

const fn no_link() -> PageLink {
    PageLink { title: String::new(), url: String::new(), color: String::new(), emote: None }
}

const fn no_album() -> Album {
    Album { title: String::new(), about: String::new(), pieces: vec![] }
}

const fn no_record() -> Record {
    Record { title: String::new(), year: None, about: String::new(), cover: None, tracks: vec![] }
}

/// The fields of one part. They are filled once, and then only listened to.
#[component]
fn Part(id: u32, parts: Parts, block: PageBlock) -> Element {
    let field = |name: &str| format!("part-{id}-{name}");
    let heading = block.title().to_owned();
    let titled = !matches!(block, PageBlock::Picture { .. } | PageBlock::Divider { .. } | PageBlock::Unknown);
    let rest = match block {
        PageBlock::Text { text, .. } => rsx! {
            Line { id: field("text"), label: "Text", value: text, long: true, most: MAX_PAGE_TEXT, oninput: move |new| change(parts, id, |block| if let PageBlock::Text { text, .. } = block { *text = new }) }
        },
        PageBlock::Links { links, .. } => rsx! { Links { id, parts, links } },
        PageBlock::Picture { file, caption, link, .. } => rsx! {
            div { class: "files", Picture { file, wide: 160, high: 110 } }
            Line { id: field("caption"), label: "Caption", value: caption, most: MAX_CAPTION, oninput: move |new| change(parts, id, |block| if let PageBlock::Picture { caption, .. } = block { *caption = new }) }
            Line { id: field("link"), label: "Where a press on it leads, if anywhere", value: link, oninput: move |new| change(parts, id, |block| if let PageBlock::Picture { link, .. } = block { *link = new }) }
        },
        PageBlock::Gallery { albums, .. } => rsx! { Albums { id, parts, albums } },
        PageBlock::Song { url, .. } => rsx! {
            Line { id: field("url"), label: "Link to the song", value: url, oninput: move |new| change(parts, id, |block| if let PageBlock::Song { url, player, .. } = block { (*url, *player) = (new, None) }) }
            p { class: "quiet", "From Spotify, YouTube, SoundCloud or another site. It plays when someone presses play." }
        },
        PageBlock::Music { records, .. } => rsx! { Records { id, parts, records } },
        PageBlock::Friends { people, .. } => rsx! { Friends { id, parts, people } },
        PageBlock::Spaces { spaces, .. } => rsx! { Spaces { id, parts, spaces } },
        PageBlock::Guestbook { followed, wait, words, .. } => rsx! {
            Switch { label: "Only people you follow can sign", on: followed, onchange: move |on| change(parts, id, |block| if let PageBlock::Guestbook { followed, .. } = block { *followed = on }) }
            Pick { label: "Before signing again, someone waits", at: wait.to_string(),
                options: [(0, "Not at all"), (30, "30 seconds"), (60, "A minute"), (300, "5 minutes"), (900, "15 minutes"), (3600, "An hour")].into_iter().map(|(seconds, name)| (seconds.to_string(), name.to_owned()))
                    .chain((![0, 30, 60, 300, 900, 3600].contains(&wait)).then(|| (wait.to_string(), format!("{wait} seconds")))).collect::<Vec<_>>(),
                onpick: move |new: String| change(parts, id, |block| if let PageBlock::Guestbook { wait, .. } = block { *wait = new.parse().unwrap_or(0) })
            }
            Line { id: field("words"), label: "Words nobody can write, one on each line", value: words.join("\n"), long: true,
                oninput: move |new: String| change(parts, id, |block| if let PageBlock::Guestbook { words, .. } = block { *words = new.lines().map(|word| word.trim().chars().take(MAX_WORD).collect::<String>()).filter(|word| !word.is_empty()).take(MAX_WORDS).collect() })
            }
        },
        PageBlock::Videos { lists, .. } => rsx! { EditLists { id, parts, lists } },
        PageBlock::Commissions { taking, note, offers, stages, jobs, .. } => rsx! { EditCommissions { id, parts, taking, note, offers, stages, jobs } },
        PageBlock::Divider { stroke, emote, .. } => rsx! {
            Pick { label: "Looks like", inline: true, at: match stroke { Stroke::Line => "line", Stroke::Dots => "dots", Stroke::Emotes => "emotes" }, options: vec![("line".into(), "a line".into()), ("dots".into(), "dots".into()), ("emotes".into(), "emotes".into())],
                onpick: move |new: String| change(parts, id, |block| if let PageBlock::Divider { stroke, emote, .. } = block {
                    *stroke = match &*new { "dots" => Stroke::Dots, "emotes" => Stroke::Emotes, _ => Stroke::Line };
                    *emote = None;
                })
            }
            if stroke == Stroke::Emotes {
                ChooseEmote { at: emote.map(|file| file.media).unwrap_or_default(), open: true, onpick: move |new: Option<File>| change(parts, id, |block| if let PageBlock::Divider { emote, .. } = block { *emote = new }) }
            }
        },
        PageBlock::Unknown => rsx! { p { class: "quiet", "This app can't change it, and a page with it can't be saved here." } },
    };
    rsx! {
        if titled {
            Line { id: field("title"), label: "Heading", value: heading, oninput: move |new| change(parts, id, |block| if let Some(title) = block.title_mut() { *title = new }) }
        }
        {rest}
    }
}

fn links_of(parts: Parts, id: u32, work: impl FnOnce(&mut Vec<PageLink>)) {
    change(parts, id, |block| if let PageBlock::Links { links, .. } = block { work(links) });
}

#[component]
fn Links(id: u32, parts: Parts, links: Vec<PageLink>) -> Element {
    let count = links.len();
    let moved = use_context::<Moved>().times(id);
    rsx! {
        // Keyed by how many there are, so that the fields are filled again after one is removed.
        for (at, link) in links.into_iter().enumerate() {
            div { key: "{moved}-{count}-{at}", class: "link-row", "data-drag": "link-{id}", "data-id": "0/{at}",
                Line { id: "part-{id}-name-{at}", label: "Name of the link", value: link.title, oninput: move |new| links_of(parts, id, |links| links[at].title = new) }
                Line { id: "part-{id}-url-{at}", label: "Address", value: link.url, oninput: move |new| links_of(parts, id, |links| links[at].url = new) }
                Paint { value: link.color, onpick: move |new| links_of(parts, id, |links| links[at].color = new) }
                ChooseEmote { at: link.emote.map(|file| file.media).unwrap_or_default(), onpick: move |new: Option<File>| links_of(parts, id, |links| links[at].emote = new) }
                button { class: "plain", r#type: "button", "aria-label": "Remove this link", title: "Remove this link", onclick: move |_| links_of(parts, id, |links| drop(links.remove(at))), Icon { name: "close" } }
                Order { parts, part: id, kind: "link", at: (0, at), all: vec![count], name: "link {at + 1}" }
            }
        }
        if count < MAX_PAGE_LINKS {
            button { class: "link", r#type: "button", onclick: move |_| links_of(parts, id, |links| links.push(no_link())), "Add a link" }
        }
    }
}

/// One of the emotes this person has: those of their Spaces and those for everyone. `at` is the file of the one chosen.
#[component]
fn ChooseEmote(at: String, #[props(default)] open: bool, onpick: EventHandler<Option<File>>) -> Element {
    let app = use_app();
    let mut open = use_signal(|| open && at.is_empty());
    let all = use_memo(move || {
        app.changed();
        emotes_of(app, None).into_iter().filter(|emote| emote.used.as_emote()).collect::<Vec<Emote>>()
    });
    rsx! {
        div { class: "choose-emote",
            button { class: "link", r#type: "button", "aria-expanded": if open() { "true" } else { "false" }, onclick: move |_| open.toggle(),
                if !at.is_empty() {
                    Small { key: "{at}", media: at.clone() }
                }
                if at.is_empty() { "Choose an emote" } else { "Another emote" }
            }
            if !at.is_empty() {
                button { class: "link", r#type: "button", onclick: move |_| onpick.call(None), "No emote" }
            }
            if open() {
                if all.read().is_empty() {
                    p { class: "quiet", "You have no emotes yet. Those of your Spaces are here, and those for everyone on this server." }
                }
                div { class: "choices", role: "group", "aria-label": "Emotes",
                    for emote in all() {
                        button { key: "{emote.media}-{emote.name}", r#type: "button", title: ":{emote.name}:", "aria-label": "{emote.name}", "aria-pressed": if emote.media == at { "true" } else { "false" },
                            onclick: {
                                let media = emote.media.clone();
                                move |_| {
                                    open.set(false);
                                    onpick.call(Some(File { media: media.clone(), ..File::default() }));
                                }
                            },
                            Image { emote: emote.clone() }
                        }
                    }
                }
            }
        }
    }
}

/// A button's own colour, or none.
#[component]
fn Paint(value: String, onpick: EventHandler<String>) -> Element {
    let shown = colour(&value).unwrap_or("#5ab0ff").to_owned();
    rsx! {
        input { r#type: "color", "aria-label": "Colour of the button", title: "Colour of the button", value: "{shown}", "data-none": if value.is_empty() { "true" }, oninput: move |event| onpick.call(event.value().to_lowercase()) }
        if !value.is_empty() {
            button { class: "link", r#type: "button", onclick: move |_| onpick.call(String::new()), "No colour" }
        }
    }
}

fn albums_of(parts: Parts, id: u32, work: impl FnOnce(&mut Vec<Album>)) {
    change(parts, id, |block| if let PageBlock::Gallery { albums, .. } = block { work(albums) });
}

/// The tags as someone writes them.
fn tags(text: &str) -> Vec<String> {
    text.split(',').map(|tag| tag.trim().trim_start_matches('#').chars().take(24).collect::<String>()).filter(|tag| !tag.is_empty()).take(MAX_TAGS).collect()
}

#[component]
fn Albums(id: u32, parts: Parts, albums: Vec<Album>) -> Element {
    let arriving = use_context::<Arriving>();
    // Their fields are filled anew when one is removed, and not when one is added: pictures may be on their way.
    let mut removed = use_signal(|| 0);
    let count = albums.len();
    let moved = use_context::<Moved>().times(id);
    let pieces: Vec<usize> = albums.iter().map(|album| album.pieces.len()).collect();
    let names: Vec<String> = albums.iter().enumerate().map(|(at, album)| name_or(&album.title, at)).collect();
    rsx! {
        for (at, album) in albums.into_iter().enumerate() {
            section { key: "{moved}-{removed}-{at}", class: "album", "data-drag": "album-{id}", "data-takes": "piece-{id}", "data-id": "0/{at}",
                div { class: "link-row",
                    Line { id: "part-{id}-album-{at}", label: "Name of the album", value: album.title, oninput: move |new| albums_of(parts, id, |albums| albums[at].title = new) }
                    if count > 1 {
                        button { class: "plain", r#type: "button", "aria-label": "Remove this album", title: "Remove this album", disabled: arriving.is_for(id), onclick: move |_| { removed += 1; albums_of(parts, id, |albums| drop(albums.remove(at))); }, Icon { name: "close" } }
                    }
                    Order { parts, part: id, kind: "album", at: (0, at), all: vec![count], name: "album {at + 1}" }
                }
                Line { id: "part-{id}-album-about-{at}", label: "About it", value: album.about, most: MAX_CAPTION, oninput: move |new| albums_of(parts, id, |albums| albums[at].about = new) }
                ul { class: "picked",
                    for (place, piece) in album.pieces.iter().cloned().enumerate() {
                        li { key: "{album.pieces.len()}-{place}-{piece.file.media}", "data-drag": "piece-{id}", "data-id": "{at}/{place}", OnePiece { id, parts, at, place, piece, pieces: pieces.clone(), names: names.clone() } }
                    }
                }
                Choose { id: "gallery", element: "part-{id}-pictures-{at}", label: "Add pictures", many: true, onpicked: move |got: Got| albums_of(parts, id, |albums| if let Some(album) = albums.get_mut(at) { album.pieces.push(Piece { file: got.file, title: String::new(), about: String::new(), tags: vec![], mature: false }) }) }
            }
        }
        if count < MAX_ALBUMS {
            button { class: "link", r#type: "button", onclick: move |_| albums_of(parts, id, |albums| albums.push(no_album())), "Add an album" }
        }
    }
}

#[component]
fn OnePiece(id: u32, parts: Parts, at: usize, place: usize, piece: Piece, pieces: Vec<usize>, names: Vec<String>) -> Element {
    let with = move |work: &dyn Fn(&mut Piece)| albums_of(parts, id, |albums| if let Some(piece) = albums.get_mut(at).and_then(|album| album.pieces.get_mut(place)) { work(piece) });
    let field = |name: &str| format!("part-{id}-{at}-{place}-{name}");
    rsx! {
        Picture { file: piece.file, wide: 140, high: 140 }
        details {
            summary { "About picture {place + 1}" }
            Line { id: field("title"), label: "Name", value: piece.title, oninput: move |new: String| with(&|piece| piece.title.clone_from(&new)) }
            Line { id: field("about"), label: "About it", value: piece.about, most: MAX_CAPTION, oninput: move |new: String| with(&|piece| piece.about.clone_from(&new)) }
            Line { id: field("tags"), label: "Tags, with commas between", value: piece.tags.join(", "), oninput: move |new: String| with(&|piece| piece.tags = tags(&new)) }
            Switch { label: "Mature", hint: "Covered until someone presses it, and hidden from people who aren't signed in.", on: piece.mature, onchange: move |on| with(&|piece| piece.mature = on) }
        }
        div { class: "row",
            InAlbum { id, parts, kind: "piece", at: (at, place), names, label: "Album of picture {place + 1}" }
            Order { parts, part: id, kind: "piece", at: (at, place), all: pieces, name: "picture {place + 1}" }
        }
        button { class: "link", r#type: "button", "aria-label": "Remove picture {place + 1}", onclick: move |_| albums_of(parts, id, |albums| drop(albums[at].pieces.remove(place))), "Remove" }
    }
}

/// What an album is called where one is chosen.
fn name_or(title: &str, at: usize) -> String {
    if title.trim().is_empty() { format!("Album {}", at + 1) } else { title.trim().to_owned() }
}

/// Which album something is in, to put it into another.
#[component]
fn InAlbum(id: u32, parts: Parts, kind: &'static str, at: (usize, usize), names: Vec<String>, label: String) -> Element {
    let moved = use_context::<Moved>();
    let arriving = use_context::<Arriving>();
    if names.len() < 2 {
        return rsx! {};
    }
    rsx! {
        select { class: "in-album", "aria-label": "{label}", title: "Which album it is in", disabled: arriving.is_for(id),
            onchange: move |event| if let Ok(list) = event.value().parse() { order::into(parts, moved, id, kind, at, list) },
            for (list, name) in names.into_iter().enumerate() {
                option { key: "{list}", value: "{list}", selected: list == at.0, "{name}" }
            }
        }
    }
}

fn records_of(parts: Parts, id: u32, work: impl FnOnce(&mut Vec<Record>)) {
    change(parts, id, |block| if let PageBlock::Music { records, .. } = block { work(records) });
}

/// What a song is called by its file: without the ending and what players put for spaces.
fn song_name(file: &str) -> String {
    let name = file.rsplit_once('.').map_or(file, |(name, _)| name).replace('_', " ");
    let name: String = name.trim().chars().take(MAX_LINE_LENGTH).collect();
    if name.is_empty() { "A song".into() } else { name }
}

#[component]
fn Records(id: u32, parts: Parts, records: Vec<Record>) -> Element {
    let arriving = use_context::<Arriving>();
    let mut removed = use_signal(|| 0);
    let count = records.len();
    let moved = use_context::<Moved>().times(id);
    let songs: Vec<usize> = records.iter().map(|record| record.tracks.len()).collect();
    let names: Vec<String> = records.iter().enumerate().map(|(at, record)| name_or(&record.title, at)).collect();
    rsx! {
        p { class: "quiet", "Songs of your own, or ones you may share." }
        for (at, record) in records.into_iter().enumerate() {
            section { key: "{moved}-{removed}-{at}", class: "album", "data-drag": "record-{id}", "data-takes": "song-{id}", "data-id": "0/{at}",
                div { class: "link-row",
                    Line { id: "part-{id}-record-{at}", label: "Name of the album", value: record.title, oninput: move |new| records_of(parts, id, |records| records[at].title = new) }
                    Line { id: "part-{id}-year-{at}", label: "Year", value: record.year.map(|year| year.to_string()).unwrap_or_default(), oninput: move |new: String| records_of(parts, id, |records| records[at].year = new.trim().parse().ok().filter(|year| (1000..=2200).contains(year))) }
                    if count > 1 {
                        button { class: "plain", r#type: "button", "aria-label": "Remove this album", title: "Remove this album", disabled: arriving.is_for(id), onclick: move |_| { removed += 1; records_of(parts, id, |records| drop(records.remove(at))); }, Icon { name: "close" } }
                    }
                    Order { parts, part: id, kind: "record", at: (0, at), all: vec![count], name: "album {at + 1}" }
                }
                Line { id: "part-{id}-record-about-{at}", label: "About it", value: record.about, most: MAX_CAPTION, oninput: move |new| records_of(parts, id, |records| records[at].about = new) }
                div { class: "row",
                    if let Some(cover) = record.cover.clone() {
                        Picture { key: "{cover.media}", file: cover, wide: 56, high: 56 }
                    }
                    Choose { id: "cover", element: "part-{id}-cover-{at}", label: "Choose a cover", crop: (1.0, 600), onpicked: move |got: Got| records_of(parts, id, |records| if let Some(record) = records.get_mut(at) { record.cover = Some(got.file) }) }
                    if record.cover.is_some() {
                        button { class: "link", r#type: "button", onclick: move |_| records_of(parts, id, |records| records[at].cover = None), "No cover" }
                    }
                }
                ol { class: "songs",
                    for (place, track) in record.tracks.iter().cloned().enumerate() {
                        li { key: "{record.tracks.len()}-{place}-{track.file.media}", class: "link-row", "data-drag": "song-{id}", "data-id": "{at}/{place}",
                            Line { id: "part-{id}-{at}-song-{place}", label: "Song {place + 1}", value: track.title, oninput: move |new| records_of(parts, id, |records| records[at].tracks[place].title = new) }
                            Line { id: "part-{id}-{at}-by-{place}", label: "By", value: track.artist, oninput: move |new| records_of(parts, id, |records| records[at].tracks[place].artist = new) }
                            button { class: "plain", r#type: "button", "aria-label": "Remove song {place + 1}", title: "Remove this song", onclick: move |_| records_of(parts, id, |records| drop(records[at].tracks.remove(place))), Icon { name: "close" } }
                            InAlbum { id, parts, kind: "song", at: (at, place), names: names.clone(), label: "Album of song {place + 1}" }
                            Order { parts, part: id, kind: "song", at: (at, place), all: songs.clone(), name: "song {place + 1}" }
                        }
                    }
                }
                Choose { id: "songs", element: "part-{id}-songs-{at}", label: "Add songs", many: true, songs: true,
                    onpicked: move |got: Got| records_of(parts, id, |records| if let Some(record) = records.get_mut(at) { record.tracks.push(Track { title: song_name(&got.file.name), file: got.file, artist: String::new(), seconds: got.seconds }) }) }
            }
        }
        if count < MAX_RECORDS {
            button { class: "link", r#type: "button", onclick: move |_| records_of(parts, id, |records| records.push(no_record())), "Add an album" }
        }
    }
}

#[component]
fn Friends(id: u32, parts: Parts, people: Vec<Person>) -> Element {
    let known = use_hook(|| Rc::new(people.clone()));
    let chosen = use_signal(|| people.iter().map(|person| Account { id: person.account, name: person.name.clone() }).collect::<Vec<_>>());
    use_effect(move || {
        let now: Vec<Person> = chosen.read().iter().map(|account| {
            known.iter().find(|person| person.account == account.id).cloned().unwrap_or_else(|| Person { account: account.id, name: account.name.clone(), display: String::new(), avatar: None, color: None })
        }).collect();
        // They may have been put in an order of their own.
        change(parts, id, |block| if let PageBlock::Friends { people, .. } = block {
            people.retain(|person| now.iter().any(|one| one.account == person.account));
            let new = now.into_iter().filter(|one| people.iter().all(|person| person.account != one.account)).collect::<Vec<_>>();
            people.extend(new);
        });
    });
    let word = if people.len() > 1 { "" } else { "On your page" };
    rsx! {
        p { class: "quiet", "Up to {MAX_FRIENDS}. Others see those who follow you back." }
        InOrder { parts, part: id, kind: "friend", names: people.iter().map(called).collect::<Vec<_>>() }
        People { chosen, except: vec![], word }
    }
}

#[component]
fn Spaces(id: u32, parts: Parts, spaces: Vec<PageSpace>) -> Element {
    let app = use_app();
    let home = home(app);
    // Those that are on it stay to be taken off, also after someone left them.
    let mut all = spaces.clone();
    for space in app.look(|store| store.spaces()).into_iter().filter(|space| space.public) {
        if all.iter().all(|there| there.space != space.id) {
            all.push(PageSpace { space: space.id, name: space.name, server: space.server.filter(|server| *server != home) });
        }
    }
    rsx! {
        p { class: "quiet", "Up to {MAX_PAGE_SPACES}, of those anyone may join." }
        if all.is_empty() {
            p { class: "quiet", "You're in no public Space." }
        }
        InOrder { parts, part: id, kind: "space", names: spaces.iter().map(|space| space.name.clone()).collect::<Vec<_>>() }
        for space in all {
            Switch { key: "{space.space}", label: space.name.clone(), on: spaces.iter().any(|there| there.space == space.space),
                onchange: move |on| change(parts, id, |block| if let PageBlock::Spaces { spaces, .. } = block {
                    spaces.retain(|there| there.space != space.space);
                    if on {
                        spaces.push(space.clone());
                    }
                })
            }
        }
    }
}

// --- What the fields are made of ----------------------------------------------------------------------------

/// A file that the server has, and how long it plays.
#[derive(Debug, Clone, PartialEq)]
pub struct Got {
    pub file: File,
    seconds: u32,
}

/// Where something that was chosen is still on its way to the server. Saving waits for it, or it would be left out.
#[derive(Clone, Copy)]
pub struct Arriving(pub Signal<BTreeSet<String>>);

impl Arriving {
    /// Whether something is for this part of the page. What would take its button away waits until it is there.
    pub fn is_for(self, part: u32) -> bool {
        let start = format!("part-{part}-");
        self.0.read().iter().any(|there| there.starts_with(&start))
    }
}

/// A button that picks pictures or songs and hands each on once the server has it. With `crop`, a width by height and
/// the most it is wide, someone chooses a part of it first.
#[component]
pub fn Choose(id: &'static str, label: &'static str, #[props(default)] many: bool, #[props(default)] songs: bool, onpicked: EventHandler<Got>, #[props(default)] element: String, #[props(default)] crop: Option<(f64, u32)>) -> Element {
    let app = use_app();
    let id = if element.is_empty() { id.to_owned() } else { element };
    let (mut files, cropping) = use_uploads_cropped(id.clone(), if many { 10 } else { 1 });
    // One that fails says so beside the button. Who is in another tab by then hears of it too.
    let away = try_use_context::<Away>();
    let mut told = use_hook(|| CopyValue::new(BTreeSet::<u64>::new()));
    use_effect(move || {
        for (key, name, why) in files.read().iter().filter_map(|one| Some((one.key, &one.name, one.failed.as_ref()?))) {
            if told.write().insert(key) && away.is_some_and(|Away(away)| *away.peek()) {
                app.say_bad(format!("{name} didn't arrive: {why}"));
            }
        }
    });
    let mut arriving = use_context::<Arriving>().0;
    use_effect({
        let id = id.clone();
        move || {
            let coming = files.read().iter().any(|one| one.failed.is_none());
            if coming == arriving.peek().contains(&id) {
                return;
            }
            if coming { arriving.write().insert(id.clone()) } else { arriving.write().remove(&id) };
        }
    });
    use_drop({
        let id = id.clone();
        move || {
            // The window may be going too.
            if let Ok(mut arriving) = arriving.try_write() {
                arriving.remove(&id);
            }
        }
    });
    use_effect(move || {
        // In the order they were chosen in, whichever arrives first. One that failed holds up nothing.
        let done: Vec<(u64, Got)> = files.read().iter().take_while(|one| one.file.is_some() || one.failed.is_some()).filter_map(|one| Some((one.key, Got { file: one.file.clone()?, seconds: one.duration.clamp(0.0, 86_400.0).round() as u32 }))).collect();
        if done.is_empty() {
            return;
        }
        files.write().retain(|one| !done.iter().any(|(key, _)| *key == one.key));
        for (_, mut got) in done {
            if songs {
                got.file = got.file.as_sound();
            }
            if got.file.shown_as() == if songs { Shows::Audio } else { Shows::Picture } {
                onpicked.call(got);
            } else {
                app.say_bad(if songs { "That isn't a song that can be played here." } else { "That isn't a picture." });
            }
        }
    });
    rsx! {
        div { id: "{id}", class: "choose", "data-crop": if crop.is_some() { "true" },
            button { class: "wide", r#type: "button", "data-pick": "{id}", "data-accept": if songs { SONGS } else { PICTURES }, "data-one": if !many { "true" }, disabled: (app.status)() != Status::Online, "{label}" }
            Chosen { files }
        }
        if let (Some((ratio, width)), Some(one)) = (crop, cropping()) {
            Crop { key: "{one.key}", cropping, ratio, width }
        }
    }
}

/// A field that is filled once. What is typed in it is the truth from then on.
#[component]
pub fn Line(id: String, label: String, value: String, #[props(default)] long: bool, #[props(default = MAX_LINE_LENGTH)] most: usize, oninput: EventHandler<String>) -> Element {
    let first = use_hook(|| value.clone());
    // An address can be longer than a name.
    let most = (long && most > MAX_LINE_LENGTH || !long && label != "Address" && !label.contains("Link") && !label.contains("leads")).then_some(most as i64);
    rsx! {
        // Not inside the label: what is typed would be a part of its name.
        div { class: "field",
            label { r#for: "{id}", "{label}" }
            if long {
                textarea { id: "{id}", rows: 3, maxlength: most, initial_value: "{first}", oninput: move |event| oninput.call(event.value()) }
            } else {
                input { id: "{id}", maxlength: most, initial_value: "{first}", oninput: move |event| oninput.call(event.value()) }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(title: &str, url: &str) -> PageLink {
        PageLink { title: title.into(), url: url.into(), ..no_link() }
    }

    fn links(links: Vec<PageLink>) -> PageBlock {
        PageBlock::Links { title: String::new(), side: Side::Left, links }
    }

    #[test]
    fn empty_parts_are_not_saved_and_bad_links_are_said() {
        let parts = [
            (0, PageBlock::Text { title: " ".into(), side: Side::Left, text: String::new() }), (1, links(vec![link("", ""), link("A", " https://a.example ")])),
            (2, PageBlock::Gallery { title: "Art".into(), side: Side::Right, albums: vec![no_album()] }), (3, PageBlock::Music { title: String::new(), side: Side::Right, records: vec![no_record()] }),
            (4, PageBlock::Song { title: String::new(), side: Side::Left, url: " ".into(), player: None }),
        ];
        let page = saved(&parts);
        assert_eq!(page, [links(vec![link("A", "https://a.example")])]);
        assert_eq!(wrong_with(&page), None);
        assert!(wrong_with(&[links(vec![link("x", "javascript:alert(1)")])]).is_some());
        assert!(wrong_with(&[PageBlock::Song { title: String::new(), side: Side::Left, url: "http://a.example".into(), player: None }]).is_some());
        assert!(wrong_with(&[links(vec![link("x", "https://a.example"); MAX_PAGE_LINKS + 1])]).is_some());
        assert!(wrong_with(&[PageBlock::Unknown]).is_some());
    }

    #[test]
    fn parts_keep_to_their_side() {
        let line = |side| PageBlock::Divider { side, stroke: Stroke::Line, emote: None };
        let mut parts = vec![];
        for (key, side) in [(0, Side::Right), (1, Side::Left), (2, Side::Right), (3, Side::Left)] {
            put(&mut parts, key, line(side));
        }
        assert_eq!(parts.iter().map(|(key, _)| *key).collect::<Vec<_>>(), [1, 3, 0, 2]);
    }

    #[test]
    fn every_look_is_sane_and_reads_well() {
        for (name, look) in looks() {
            assert!(look.is_sane() && contrast(&look.text, &look.block) >= 4.5 && contrast(&look.link, &look.block) >= 3.0, "{name}");
        }
    }

    #[test]
    fn any_look_can_be_made_to_read_well() {
        for block in ["#000000", "#777777", "#808080", "#ff0000", "#ffffff", "#5ab0ff"] {
            let mut look = PageStyle { block: block.into(), text: block.into(), link: block.into(), ..PageStyle::default() };
            readable(&mut look);
            assert!(contrast(&look.text, block) >= 4.5 && contrast(&look.link, block) >= 3.0, "{block}");
        }
    }

    #[test]
    fn words_are_tidied() {
        assert_eq!(tags(" fox, #art,, "), ["fox", "art"]);
        assert_eq!(song_name("my_song.mp3"), "my song");
        assert_eq!(song_name(".mp3"), "A song");
    }
}
