//! Someone's profile: who they say they are, their posts, their pictures and the page they made. One's own can
//! be changed, and there is the list of whom and which Spaces one follows.
use std::rc::Rc;

use dioxus::prelude::*;
use purrlor_core::{Status, protocol::{Action, Answer, Code, Feed, File, MAX_BIO, MAX_BLOCKS, MAX_DISPLAY, MAX_PAGE_LINKS, MAX_PAGE_PICTURES, Page, PageBlock, PageLink, Profile as Theirs, Query, Reported, Shows, is_page_link}};
use serde_json::json;

use crate::{
    dms, feed::FeedList, people::BlockButton, files::{self, Files}, host, live::{self, LiveNow, Past}, page, social::{Face, Portrait, Known, Show, Social, To, Who, called, handle, home, use_social},
    state::{App, At, Open, use_app}, ui::{Dialog, Field, Icon, Switch}, upload::{Chosen, Crop, use_uploads_cropped}, words,
};

const TABS: [&str; 4] = ["Posts", "Pictures", "Videos", "Page"];
const PICTURES: &str = "image/png,image/jpeg,image/gif,image/webp";

/// A colour as it is safe to put in a style: `#rrggbb` and nothing else.
pub fn colour(color: &str) -> Option<&str> {
    let digits = color.strip_prefix('#')?;
    (digits.len() == 6 && digits.bytes().all(|byte| byte.is_ascii_hexdigit())).then_some(color)
}

/// Asks for a profile and keeps it.
pub async fn ask(app: App, social: Social, addresses: files::Addresses, name: String) -> Result<Rc<Theirs>, Code> {
    let client = app.now().ok_or(Code::HomeOffline)?;
    match client.get(Query::Profile { name: name.clone() }).await? {
        Answer::Profile { profile, files } => {
            addresses.take(files);
            let profile: Rc<Theirs> = Rc::from(profile);
            let mut profiles = social.profiles;
            let had = profiles.peek().iter().position(|known| known.name == name);
            match had {
                Some(at) if profiles.peek()[at].profile != profile => profiles.write()[at].profile = profile.clone(),
                Some(_) => {}
                None => profiles.write().push(Known { name, profile: profile.clone(), tab: TABS[0] }),
            }
            Ok(profile)
        }
        _ => Err(Code::Unknown),
    }
}

#[component]
pub fn Profile(name: String) -> Element {
    let app = use_app();
    let social = use_social();
    let addresses = use_context::<files::Addresses>();
    let mut failed = use_signal(|| None::<Code>);
    let own = app.account().is_some_and(|account| handle(&account.name, &home(app)) == name);
    let known = use_memo(use_reactive!(|name| social.profiles.read().iter().find(|known| known.name == name).cloned()));
    let load = use_callback({
        let name = name.clone();
        move |()| {
            let name = name.clone();
            spawn(async move { failed.set(ask(app, social, addresses, name).await.err()) });
        }
    });
    use_effect(move || {
        if (app.status)() == Status::Online {
            load.call(());
        }
    });
    let account = use_memo(move || known().map(|known| known.profile.person.account));
    let theirs = live::use_theirs(account);
    let Some(known) = known() else {
        return rsx! {
            div { class: "feed", tabindex: "0", div { class: "column", div { class: "end",
                if failed() == Some(Code::NotFound) {
                    p { class: "nothing quiet", "There is nobody here called @{name}." }
                } else if let Some(code) = failed() {
                    p { class: "wrong", "{words::why(code)}" }
                    button { class: "wide", r#type: "button", onclick: move |_| load.call(()), "Try again" }
                } else if (app.status)() == Status::Online {
                    p { class: "quiet", role: "status", "Loading…" }
                } else {
                    p { class: "quiet", role: "status", "You're offline. Profiles aren't kept on this device, so this one shows once you're back." }
                }
            } } }
        };
    };
    let (profile, tab) = (known.profile.clone(), known.tab);
    let person = profile.person.account;
    let head = rsx! {
        Head { profile: profile.clone(), own }
        div { class: "places", role: "group", "aria-label": "What to show",
            for name in TABS {
                button { key: "{name}", r#type: "button", "aria-pressed": if tab == name { "true" } else { "false" },
                    onclick: {
                        let who = known.name.clone();
                        move |_| {
                            let mut profiles = social.profiles;
                            if let Some(known) = profiles.write().iter_mut().find(|known| known.name == who) {
                                known.tab = name;
                            }
                        }
                    },
                    "{name}"
                }
            }
        }
    };
    if tab == "Page" {
        return rsx! {
            div { class: "feed", tabindex: "0", role: "region", "aria-label": "Their page",
                div { class: "column",
                    {head}
                    if profile.page.0.iter().all(|block| *block == PageBlock::Unknown) {
                        p { class: "nothing quiet", if own { "Your page is empty. Edit your profile to add to it." } else { "Their page is empty." } }
                    }
                    for (at, block) in profile.page.0.iter().enumerate() {
                        Block { key: "{at}", block: block.clone() }
                    }
                }
            }
        };
    }
    let (show, label, empty) = match tab {
        "Pictures" => (Show::Files, "Their pictures", "No pictures or videos here."),
        "Videos" => (Show::Videos, "Their videos", "No videos here."),
        _ => (Show::All, "Their posts", "No posts here."),
    };
    rsx! {
        // A list of one, so that each tab has its own.
        for key in [format!("{person}-{tab}")] {
            FeedList { key: "{key}", feed: Feed::Person(person), show, grid: show == Show::Videos, label, empty,
                below: (show == Show::Videos).then(|| rsx! { Past { list: theirs, account: person } }),
                {head.clone()}
                if show == Show::Videos {
                    LiveNow { list: theirs }
                }
                if own && show == Show::Videos {
                    button { class: "wide upload", r#type: "button", onclick: move |_| app.show(Open::Upload), Icon { name: "upload" } "Put a video on WATCH" }
                }
            }
        }
    }
}

#[component]
fn Head(profile: Rc<Theirs>, own: bool) -> Element {
    let app = use_app();
    let social = use_social();
    let mut busy = use_signal(|| false);
    let streams = use_memo(move || live::on(app));
    let person = profile.person.clone();
    let following = profile.following;
    let tint = colour(&profile.color).map(|color| format!("--tint:{color}")).unwrap_or_default();
    let (account, whom) = (person.account, person.clone());
    rsx! {
        section { class: "profile", style: "{tint}", "aria-label": "Profile",
            div { class: "banner",
                if let Some(banner) = profile.banner.clone() {
                    Banner { key: "{banner.media}", media: banner.media }
                }
            }
            Face { person: person.clone() }
            div { class: "names",
                h3 { {called(&person)} }
                p { class: "quiet", "@{handle(&person.name, &home(app))}" }
            }
            div { class: "buttons",
                if own {
                    button { class: "wide", r#type: "button", onclick: move |_| app.show(Open::EditProfile), "Edit profile" }
                    button { class: "wide", r#type: "button", onclick: move |_| app.show(Open::Following), "Who you follow" }
                    if streams() {
                        button { class: "wide", r#type: "button", onclick: move |_| app.show(Open::GoLive), Icon { name: "live" } "Go live" }
                    }
                } else {
                    button { class: if following { "wide" } else { "main" }, r#type: "button", disabled: busy(), "aria-pressed": if following { "true" } else { "false" },
                        onclick: move |_| {
                            let person = whom.clone();
                            async move {
                                busy.set(true);
                                social.follow_person(app, person, !following).await;
                                busy.set(false);
                            }
                        },
                        if following { "Following" } else { "Follow" }
                    }
                    button { class: "wide", r#type: "button", onclick: move |_| async move { dms::write_to(app, vec![account]).await; }, Icon { name: "chat" } "Message" }
                    button { class: "link", r#type: "button", onclick: { let who = called(&person); move |_| app.show(Open::Report(Reported::Person { account }, who.clone(), None)) }, "Report" }
                    BlockButton { account, name: person.name.clone() }
                }
            }
            if !profile.bio.is_empty() {
                p { class: "bio", "{profile.bio}" }
            }
        }
    }
}

#[component]
pub(crate) fn Banner(media: String) -> Element {
    let src = files::use_src(media);
    rsx! {
        if let Some(src) = src() {
            img { src: "{src}", alt: "" }
        }
    }
}

/// One part of a page. A kind from a later version shows nothing.
#[component]
pub(crate) fn Block(block: PageBlock) -> Element {
    match block {
        PageBlock::Text { title, text } => rsx! {
            section { class: "block",
                if !title.is_empty() {
                    h3 { "{title}" }
                }
                p { class: "words", "{text}" }
            }
        },
        PageBlock::Links { links } => rsx! {
            section { class: "block",
                ul { class: "links",
                    for link in links.into_iter().filter(|link| is_page_link(&link.url)) {
                        li { a { href: "{link.url}", target: "_blank", rel: "noreferrer noopener", if link.title.is_empty() { "{link.url}" } else { "{link.title}" } } }
                    }
                }
            }
        },
        PageBlock::Picture { file, caption } => rsx! {
            figure { class: "block",
                Files { files: vec![file] }
                if !caption.is_empty() {
                    figcaption { "{caption}" }
                }
            }
        },
        PageBlock::Gallery { files } => rsx! {
            section { class: "block gallery", Files { files } }
        },
        PageBlock::Unknown => rsx! {},
    }
}

// --- Whom one follows --------------------------------------------------------------------------------------

#[component]
pub fn Following() -> Element {
    let app = use_app();
    let social = use_social();
    let addresses = use_context::<files::Addresses>();
    use_effect(move || {
        if (app.status)() == Status::Online && social.follows.read().is_none() {
            social.load_follows(app, addresses);
        }
    });
    let spaces = app.look(|store| store.spaces());
    let follows = social.follows.read().clone();
    rsx! {
        Dialog { title: "Who you follow", onclose: move |()| app.close(),
            div { class: "body social-window",
                p { class: "quiet", "What they post shows in your feed. Nobody is told that you follow them." }
                if let Some(follows) = follows {
                    h3 { "People" }
                    if follows.people.is_empty() {
                        p { class: "quiet", "Nobody yet. Follow people from their profiles." }
                    }
                    ul { class: "things",
                        for person in follows.people.iter().cloned() {
                            li { key: "{person.account}",
                                Face { person: person.clone(), small: true }
                                Who { person: person.clone() }
                                button { class: "link", r#type: "button", "aria-label": "Stop following {called(&person)}",
                                    onclick: move |_| {
                                        let person = person.clone();
                                        async move { social.follow_person(app, person, false).await }
                                    },
                                    "Unfollow"
                                }
                            }
                        }
                    }
                    h3 { "Spaces" }
                    if spaces.is_empty() {
                        p { class: "quiet", "You're in no Spaces yet." }
                    }
                    ul { class: "things",
                        for space in spaces {
                            li { key: "{space.id}",
                                To { at: At::Feed(Feed::Space(space.id)), class: "who-wrote", b { "{space.name}" } }
                                button { class: "link", r#type: "button", "aria-pressed": if follows.spaces.contains(&space.id) { "true" } else { "false" }, "aria-label": "Follow {space.name}",
                                    onclick: {
                                        let follows = follows.spaces.contains(&space.id);
                                        move |_| async move { social.follow_space(app, space.id, !follows).await }
                                    },
                                    if follows.spaces.contains(&space.id) { "Unfollow" } else { "Follow" }
                                }
                            }
                        }
                    }
                } else if (app.status)() == Status::Online {
                    p { class: "quiet", "Loading…" }
                } else {
                    p { class: "wrong", "The server can't be reached, so this can't be shown now." }
                }
            }
        }
    }
}

// --- Changing one's own -------------------------------------------------------------------------------------

/// The page being made: each part with a number of its own, so that moving one moves its fields with it.
type Parts = Signal<Vec<(u32, PageBlock)>>;

fn change(mut parts: Parts, key: u32, work: impl FnOnce(&mut PageBlock)) {
    if let Some((_, block)) = parts.write().iter_mut().find(|(there, _)| *there == key) {
        work(block);
    }
}

/// What the server won't take, said before it is sent.
fn wrong_with(page: &[PageBlock]) -> Option<String> {
    let pictures: usize = page.iter().map(|block| block.files().len()).sum();
    let links: Vec<&PageLink> = page.iter().filter_map(|block| match block { PageBlock::Links { links } => Some(links), _ => None }).flatten().collect();
    if page.len() > MAX_BLOCKS {
        return Some(format!("A page can have {MAX_BLOCKS} parts at most."));
    }
    if pictures > MAX_PAGE_PICTURES {
        return Some(format!("A page can have {MAX_PAGE_PICTURES} pictures at most."));
    }
    if links.len() > MAX_PAGE_LINKS {
        return Some(format!("A page can have {MAX_PAGE_LINKS} links at most."));
    }
    links.iter().find(|link| !is_page_link(&link.url)).map(|link| format!("A link has to begin with https:// and have no spaces: {}", if link.url.is_empty() { "one is empty." } else { &link.url }))
}

/// The page as it is saved: without parts that have nothing in them.
fn saved(parts: &[(u32, PageBlock)]) -> Vec<PageBlock> {
    parts.iter().map(|(_, block)| block.clone()).filter_map(|block| match block {
        PageBlock::Text { title, text } if title.trim().is_empty() && text.trim().is_empty() => None,
        PageBlock::Links { links } => {
            let links: Vec<_> = links.into_iter().map(|link| PageLink { title: link.title.trim().into(), url: link.url.trim().into() }).filter(|link| !link.url.is_empty() || !link.title.is_empty()).collect();
            (!links.is_empty()).then_some(PageBlock::Links { links })
        }
        PageBlock::Gallery { files } if files.is_empty() => None,
        block => Some(block),
    }).collect()
}

#[component]
pub fn EditProfile() -> Element {
    let app = use_app();
    let social = use_social();
    let addresses = use_context::<files::Addresses>();
    let mine = app.account().map(|account| handle(&account.name, &home(app))).unwrap_or_default();
    // Asked for afresh: what is saved goes on top of what the server has.
    let had = use_resource(move || ask(app, social, addresses, mine.clone()));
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
            div { class: "body social-window",
                if leaving() {
                    div { id: "profile-leaving", class: "row leaving", role: "alertdialog", "aria-label": "Your changes aren't saved",
                        span { "Your changes aren't saved." }
                        button { class: "wide", r#type: "button", onclick: move |_| leaving.set(false), "Keep editing" }
                        button { class: "link danger", r#type: "button", onclick: move |_| app.close(), "Throw them away" }
                    }
                }
                PublicSwitch {}
                match had() {
                    None => rsx! { p { class: "quiet", "Loading…" } },
                    Some(Err(code)) => rsx! { p { class: "wrong", "{words::why(code)}" } },
                    Some(Ok(profile)) => rsx! { Editor { profile, changed } },
                }
            }
        }
    }
}

/// Whether their page is shown to people who aren't signed in. It takes hold as soon as it is turned.
#[component]
fn PublicSwitch() -> Element {
    let app = use_app();
    let mut on = use_signal(|| None::<bool>);
    let mut busy = use_signal(|| false);
    use_future(move || async move {
        if let Ok(answer) = host::request("GET", "auth/public-page", None).await {
            on.set(answer["on"].as_bool());
        }
    });
    let Some(now) = on() else { return rsx! {} };
    let url = app.account().map(|account| format!("{}{}", host::origin(), At::Person(handle(&account.name, &home(app))).path())).unwrap_or_default();
    // The posts are said first when there's an address, so that it ends the text and is copied without anything after it.
    let posts = "Your public posts, with your picture and name, are public either way.";
    let said = if now { format!("{posts} Anyone with the link can see your page, bio and banner: {url}") } else { format!("Off: signed-out visitors see “Sign in to see this page”. People signed in to Purrlor can always open it. {posts}") };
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

#[component]
fn Editor(profile: Rc<Theirs>, changed: Signal<bool>) -> Element {
    let app = use_app();
    let social = use_social();
    let addresses = use_context::<files::Addresses>();
    let display = use_signal(|| profile.person.display.clone());
    let mut bio = use_signal(|| profile.bio.clone());
    let mut color = use_signal(|| profile.color.clone());
    // The new one, `None` for as it was, and empty for none.
    let mut avatar = use_signal(|| None::<String>);
    let mut banner = use_signal(|| None::<String>);
    let mut parts: Parts = use_signal(|| profile.page.0.iter().cloned().zip(0..).map(|(block, key)| (key, block)).collect());
    let mut next = use_signal(|| profile.page.0.len() as u32);
    let mut busy = use_signal(|| false);
    let (first_bio, first_color) = use_hook(|| (profile.bio.clone(), colour(&profile.color).unwrap_or("#5ab0ff").to_owned()));
    use_effect({
        let old = profile.clone();
        let mut changed = changed;
        move || {
            let now = display() != old.person.display || bio() != old.bio || color() != old.color || avatar().is_some() || banner().is_some() || saved(&parts.read()) != old.page.0;
            if *changed.peek() != now {
                changed.set(now);
            }
        }
    });
    let mut add = move |block| {
        let key = *next.peek();
        next.set(key + 1);
        parts.write().push((key, block));
        page::call("enter", &[json!(format!("part-{key}"))]);
    };
    let old = profile.clone();
    let save = move |event: FormEvent| {
        event.prevent_default();
        let now = saved(&parts.peek());
        if let Some(why) = wrong_with(&now) {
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
        let (avatar, banner) = (avatar.peek().clone(), banner.peek().clone());
        let page = (now != old.page.0).then_some(Page(now));
        let mine = handle(&old.person.name, &home(app));
        busy.set(true);
        // Outlives the window.
        dioxus::core::spawn_forever(async move {
            if display.is_none() && bio.is_none() && color.is_none() && avatar.is_none() && banner.is_none() && page.is_none() {
                return app.close();
            }
            if app.settle(Action::ProfileChange { display, bio, color, avatar, banner, page }).await {
                let _ = ask(app, social, addresses, mine).await;
                app.close();
            } else {
                busy.set(false);
            }
        });
    };
    let shown_banner = banner().unwrap_or_else(|| profile.banner.as_ref().map(|file| file.media.clone()).unwrap_or_default());
    let shown_avatar = avatar().unwrap_or_else(|| profile.person.avatar.clone().unwrap_or_default());
    // The one that will be, not the one that is.
    let face = profile.person.name.clone();
    let count = parts.read().len();
    rsx! {
        form { class: "profile-form", onsubmit: save,
            Field { label: "Name", value: display, most: MAX_DISPLAY as i64, hint: "What you like to be called. Your account name shows beside it.", focus: true }
            div { class: "field",
                label { r#for: "profile-bio", "About you" }
                textarea { id: "profile-bio", rows: 3, maxlength: MAX_BIO as i64, initial_value: "{first_bio}", oninput: move |event| bio.set(event.value()) }
            }
            div { class: "row",
                label { r#for: "profile-color", "Colour" }
                input { id: "profile-color", r#type: "color", initial_value: "{first_color}", oninput: move |event| color.set(event.value()) }
                if color.read().is_empty() {
                    small { class: "quiet", "None" }
                } else {
                    button { class: "link", r#type: "button", onclick: move |_| color.set(String::new()), "No colour" }
                }
            }
            div { class: "row",
                if shown_avatar.is_empty() {
                    span { class: "avatar", style: "--hue:{words::hue(&face)}", "aria-hidden": "true", {words::initials(&face)} }
                } else {
                    Portrait { key: "{shown_avatar}", media: shown_avatar.clone(), name: face, small: false }
                }
                Choose { id: "profile-avatar", label: "Change picture", crop: (1.0, 512), onpicked: move |file: File| avatar.set(Some(file.media)) }
                if !shown_avatar.is_empty() {
                    button { class: "link", r#type: "button", onclick: move |_| avatar.set(Some(String::new())), "Remove picture" }
                }
            }
            div { class: "row",
                div { class: "banner small",
                    if !shown_banner.is_empty() {
                        Banner { key: "{shown_banner}", media: shown_banner.clone() }
                    }
                }
                Choose { id: "profile-banner", label: "Change banner", crop: (3.0, 1500), onpicked: move |file: File| banner.set(Some(file.media)) }
                if !shown_banner.is_empty() {
                    button { class: "link", r#type: "button", onclick: move |_| banner.set(Some(String::new())), "Remove banner" }
                }
            }
            h3 { "Your page" }
            p { class: "quiet", "Anyone with an account here can see it, and anyone at all if your page is shown to people who aren’t signed in." }
            ol { class: "parts",
                for (at, (key, block)) in parts().into_iter().enumerate() {
                    li { key: "{key}", id: "part-{key}", tabindex: "-1",
                        header {
                            b { {match block { PageBlock::Text { .. } => "Text", PageBlock::Links { .. } => "Links", PageBlock::Picture { .. } => "Picture", PageBlock::Gallery { .. } => "Gallery", PageBlock::Unknown => "From a newer version" }} }
                            button { class: "plain", r#type: "button", title: "Move up", "aria-label": "Move part {at + 1} up", disabled: at == 0, onclick: move |_| parts.write().swap(at, at - 1), Icon { name: "up" } }
                            button { class: "plain", r#type: "button", title: "Move down", "aria-label": "Move part {at + 1} down", disabled: at + 1 == count, onclick: move |_| parts.write().swap(at, at + 1), Icon { name: "down" } }
                            button { class: "plain danger", r#type: "button", title: "Remove", "aria-label": "Remove part {at + 1}", onclick: move |_| drop(parts.write().remove(at)), Icon { name: "trash" } }
                        }
                        Part { id: key, parts, block }
                    }
                }
            }
            if count < MAX_BLOCKS {
                div { class: "row add",
                    button { class: "wide", r#type: "button", onclick: move |_| add(PageBlock::Text { title: String::new(), text: String::new() }), "Add text" }
                    button { class: "wide", r#type: "button", onclick: move |_| add(PageBlock::Links { links: vec![PageLink { title: String::new(), url: String::new() }] }), "Add links" }
                    Choose { id: "add-picture", label: "Add a picture", onpicked: move |file: File| add(PageBlock::Picture { file, caption: String::new() }) }
                    button { class: "wide", r#type: "button", onclick: move |_| add(PageBlock::Gallery { files: vec![] }), "Add a gallery" }
                }
            }
            div { class: "row",
                button { class: "link", r#type: "button", onclick: move |_| app.close(), "Cancel" }
                button { class: "main", disabled: busy(), "Save" }
            }
        }
    }
}

/// A button that picks pictures and hands each on once the server has it. With `crop`, a width by height and the most
/// it is wide, someone chooses a part of it first.
#[component]
fn Choose(id: &'static str, label: &'static str, #[props(default)] many: bool, onpicked: EventHandler<File>, #[props(default)] element: String, #[props(default)] crop: Option<(f64, u32)>) -> Element {
    let app = use_app();
    let id = if element.is_empty() { id.to_owned() } else { element };
    let (mut files, cropping) = use_uploads_cropped(id.clone(), if many { 10 } else { 1 });
    use_effect(move || {
        let done: Vec<(u64, File)> = files.read().iter().filter_map(|one| Some((one.key, one.file.clone()?))).collect();
        if done.is_empty() {
            return;
        }
        files.write().retain(|one| !done.iter().any(|(key, _)| *key == one.key));
        for (_, file) in done {
            if file.shown_as() == Shows::Picture {
                onpicked.call(file);
            } else {
                app.say_bad("That isn't a picture.");
            }
        }
    });
    rsx! {
        div { id: "{id}", class: "choose", "data-crop": if crop.is_some() { "true" },
            button { class: "wide", r#type: "button", "data-pick": "{id}", "data-accept": PICTURES, "data-one": if !many { "true" }, "{label}" }
            Chosen { files }
        }
        if let (Some((ratio, width)), Some(one)) = (crop, cropping()) {
            Crop { key: "{one.key}", cropping, ratio, width }
        }
    }
}

/// The fields of one part. They are filled once, and then only listened to.
#[component]
fn Part(id: u32, parts: Parts, block: PageBlock) -> Element {
    let field = |name: &str| format!("part-{id}-{name}");
    match block {
        PageBlock::Text { title, text } => {
            let (title_id, text_id) = (field("title"), field("text"));
            rsx! {
                Line { id: title_id, label: "Heading", value: title, oninput: move |new| change(parts, id, |block| if let PageBlock::Text { title, .. } = block { *title = new }) }
                Line { id: text_id, label: "Text", value: text, long: true, oninput: move |new| change(parts, id, |block| if let PageBlock::Text { text, .. } = block { *text = new }) }
            }
        }
        PageBlock::Links { links } => {
            let count = links.len();
            rsx! {
                // Keyed by how many there are, so that the fields are filled again after one is removed.
                for (at, link) in links.into_iter().enumerate() {
                    div { key: "{count}-{at}", class: "link-row",
                        Line { id: field(&format!("name-{at}")), label: "Name of the link", value: link.title, oninput: move |new| change(parts, id, |block| if let PageBlock::Links { links } = block { links[at].title = new }) }
                        Line { id: field(&format!("url-{at}")), label: "Address", value: link.url, oninput: move |new| change(parts, id, |block| if let PageBlock::Links { links } = block { links[at].url = new }) }
                        button { class: "plain", r#type: "button", "aria-label": "Remove this link", title: "Remove this link", onclick: move |_| change(parts, id, |block| if let PageBlock::Links { links } = block { links.remove(at); }), Icon { name: "close" } }
                    }
                }
                button { class: "link", r#type: "button", onclick: move |_| change(parts, id, |block| if let PageBlock::Links { links } = block { links.push(PageLink { title: String::new(), url: String::new() }) }), "Add a link" }
            }
        }
        PageBlock::Picture { file, caption } => rsx! {
            Files { files: vec![file] }
            Line { id: field("caption"), label: "Caption", value: caption, oninput: move |new| change(parts, id, |block| if let PageBlock::Picture { caption, .. } = block { *caption = new }) }
        },
        PageBlock::Gallery { files } => rsx! {
            ul { class: "picked",
                for (at, file) in files.into_iter().enumerate() {
                    li { key: "{at}-{file.media}",
                        Files { files: vec![file] }
                        button { class: "link", r#type: "button", "aria-label": "Remove picture {at + 1}", onclick: move |_| change(parts, id, |block| if let PageBlock::Gallery { files } = block { files.remove(at); }), "Remove" }
                    }
                }
            }
            Choose { id: "gallery", element: field("pictures"), label: "Add pictures", many: true, onpicked: move |file| change(parts, id, |block| if let PageBlock::Gallery { files } = block { files.push(file) }) }
        },
        PageBlock::Unknown => rsx! { p { class: "quiet", "This app can't change it. Saving with it there may not work, so remove it first." } },
    }
}

/// A field that is filled once. What is typed in it is the truth from then on.
#[component]
fn Line(id: String, label: &'static str, value: String, #[props(default)] long: bool, oninput: EventHandler<String>) -> Element {
    let first = use_hook(|| value.clone());
    rsx! {
        label { class: "field", r#for: "{id}",
            span { "{label}" }
            if long {
                textarea { id: "{id}", rows: 3, initial_value: "{first}", oninput: move |event| oninput.call(event.value()) }
            } else {
                input { id: "{id}", initial_value: "{first}", oninput: move |event| oninput.call(event.value()) }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_colour_gets_into_a_style() {
        assert_eq!(colour("#0aF9c1"), Some("#0aF9c1"));
        for bad in ["", "red", "#fff", "#12345g", "#123456;x:url(a)", "url(#123456)"] {
            assert_eq!(colour(bad), None, "{bad}");
        }
    }

    #[test]
    fn empty_parts_are_not_saved_and_bad_links_are_said() {
        let link = |title: &str, url: &str| PageLink { title: title.into(), url: url.into() };
        let parts = [(0, PageBlock::Text { title: " ".into(), text: String::new() }), (1, PageBlock::Links { links: vec![link("", ""), link("A", " https://a.example ")] }), (2, PageBlock::Gallery { files: vec![] })];
        let page = saved(&parts);
        assert_eq!(page, [PageBlock::Links { links: vec![link("A", "https://a.example")] }]);
        assert_eq!(wrong_with(&page), None);
        assert!(wrong_with(&[PageBlock::Links { links: vec![link("x", "javascript:alert(1)")] }]).is_some());
    }
}
