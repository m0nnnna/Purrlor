//! What someone who isn't signed in sees: public posts, one post, or the page of whoever switched theirs on, with
//! a way in above it. There is no live connection here, so it is asked for over plain HTTP and drawn once.
//! `docs/protocol.md`, "Signed out".
use std::rc::Rc;

use dioxus::prelude::*;
use serde_json::json;
use purrlor_core::{now, protocol::{Code, Feed, Id, Post, Profile, PublicPosts, PublicProfile, PublicStreams}};

use crate::{
    card::Card, everyone::wear, files::{self, Viewer}, host, lists::Given, live::{self, Lists}, page, people, profile::{Banner, OnAir, ShareButton, colour}, sign_in::SignIn, social::{self, Closed, Face, OnlineNow, Visitor, called, get},
    state::{At, Open, use_app}, stream::StreamScreen, terms::Terms, themed::{On, Parts, Themed, is_empty, use_pointed}, ui::Icon, words,
};

/// Whether there is something here for someone who isn't signed in.
pub fn shows(at: &At) -> bool {
    matches!(at, At::Feed(Feed::Everyone) | At::Post(_) | At::Person(_) | At::Live(_))
}

#[component]
pub fn Public(onin: EventHandler<()>) -> Element {
    use_context_provider(|| Visitor);
    social::provide();
    crate::nsfw::provide();
    live::provide();
    people::provide_blocked();
    let app = use_app();
    // Whether they asked to get in, and then whether to make an account.
    let mut asking = use_signal(|| None::<bool>);
    let mut terms = use_signal(|| false);
    let server = use_resource(|| async {
        let about = host::request("GET", "server", None).await.unwrap_or_default();
        // Names of this server are written without it.
        if let Some(domain) = about["domain"].as_str() {
            words::at_home(&format!("@anyone:{domain}"));
        }
        about
    });
    if let Some(making) = asking() {
        return rsx! { SignIn { onin, making, onback: move |()| asking.set(None) } };
    }
    let Some(about) = server() else { return rsx! { crate::ui::Spinner {} } };
    let at = (app.at)();
    let sign_in = EventHandler::new(move |()| asking.set(Some(false)));
    rsx! {
        div { class: "visitor",
            header {
                a { class: "mark", href: "/everyone", onclick: move |event| { event.prevent_default(); app.go(At::Feed(Feed::Everyone)); }, "Purrlor" }
                button { class: "link", r#type: "button", onclick: move |_| terms.set(true), "Terms" }
                button { class: "wide", r#type: "button", onclick: move |_| asking.set(Some(false)), "Sign in" }
                if about["sign_up"] == true {
                    button { class: "main", r#type: "button", onclick: move |_| asking.set(Some(true)), "Join Purrlor" }
                }
            }
            // A list of one, so that each place starts afresh.
            for key in [at.path()] {
                Place { key: "{key}", at: at.clone(), sign_in }
            }
        }
        if terms() {
            Terms { onclose: move |()| terms.set(false) }
        }
        if let Some(Open::View(file)) = (app.open)() {
            Viewer { key: "{file.media}", file }
        }
    }
}

/// How many of the newest posts show beside the sign-in form.
const NEWEST: usize = 8;

/// The newest public posts, beside the sign-in form. Nothing where there are none, or where they can't be had.
#[component]
pub fn Newest() -> Element {
    use_context_provider(|| Visitor);
    social::provide();
    crate::nsfw::provide();
    people::provide_blocked();
    let app = use_app();
    let addresses = use_context::<files::Addresses>();
    let posts = use_resource(move || async move {
        let page = get::<PublicPosts>("public/feed".into()).await.ok()?;
        addresses.take(page.files);
        wear(app, &page.worn);
        Some(page.posts.into_iter().take(NEWEST).map(Rc::new).collect::<Vec<_>>())
    });
    let Some(Some(posts)) = posts() else { return rsx! {} };
    if posts.is_empty() {
        return rsx! {};
    }
    let all = move |event: MouseEvent| {
        event.prevent_default();
        app.go(At::Feed(Feed::Everyone));
    };
    rsx! {
        section { class: "newest", tabindex: "0", "aria-labelledby": "newest",
            header {
                h2 { id: "newest", "What people are posting" }
                a { class: "link", href: "/everyone", onclick: all, "See them all" }
            }
            for post in posts {
                Card { key: "{post.id}", post }
            }
        }
        if let Some(Open::View(file)) = (app.open)() {
            Viewer { key: "{file.media}", file }
        }
    }
}

/// Who is live: everyone, or one person.
#[component]
fn LiveNow() -> Element {
    rsx! { live::LiveNow { list: use_live(String::new()) } }
}

/// The same, as it was when this was opened.
fn use_live(author: String) -> Signal<Option<Rc<Lists>>> {
    let app = use_app();
    let addresses = use_context::<files::Addresses>();
    let mut list = use_signal(|| None::<Rc<Lists>>);
    use_future(move || {
        let path = if author.is_empty() { "public/streams".to_owned() } else { format!("public/streams?author={author}") };
        async move {
            // A server without streams has none, and the posts are there all the same.
            if let Ok(found) = get::<PublicStreams>(path).await {
                addresses.take(found.files);
                wear(app, &found.worn);
                list.set(Some(Rc::new(Lists { live: found.live, at: now(), ..Lists::default() })));
            }
        }
    });
    list
}

#[component]
fn Place(at: At, sign_in: EventHandler<()>) -> Element {
    // A profile has a look of its own, around all of it.
    if let At::Person(name) = at {
        return rsx! { Theirs { name, sign_in } };
    }
    if let At::Live(id) = at {
        return rsx! { StreamScreen { id, sign_in } };
    }
    rsx! {
        div { class: "feed", tabindex: "0",
            div { class: "column",
                match at {
                    At::Post(post) => rsx! { One { id: post.to_string() } },
                    _ => rsx! {
                        h1 { "Public posts" }
                        p { class: "quiet", "Posts anyone on Purrlor chose to share with the whole web. Everything else stays behind sign-in." }
                        OnlineNow {}
                        LiveNow {}
                        List {}
                    },
                }
            }
        }
    }
}

/// Public posts, newest first: everyone's, or one person's without the one that is above them.
#[component]
fn List(#[props(default)] author: String, #[props(default)] but: Option<Id>) -> Element {
    let app = use_app();
    let addresses = use_context::<files::Addresses>();
    let mut posts = use_signal(Vec::<Rc<Post>>::new);
    // Whether there are older ones, once some have come.
    let mut more = use_signal(|| None::<bool>);
    let mut wrong = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let load = use_callback(move |()| {
        let mut path = "public/feed?".to_owned();
        if !author.is_empty() {
            path += &format!("author={author}&");
        }
        if let Some(last) = posts.peek().last() {
            path += &format!("before={}", last.n);
        }
        busy.set(true);
        wrong.set(String::new());
        spawn(async move {
            match get::<PublicPosts>(path).await {
                Ok(page) => {
                    addresses.take(page.files);
                    wear(app, &page.worn);
                    posts.write().extend(page.posts.into_iter().map(Rc::new));
                    more.set(Some(page.more));
                }
                Err(failure) => wrong.set(words::failure(&failure)),
            }
            busy.set(false);
        });
    });
    use_hook(move || load.call(()));
    rsx! {
        for post in posts().into_iter().filter(|post| Some(post.id) != but) {
            Card { key: "{post.id}", post: post.clone() }
        }
        div { class: "end",
            if !wrong().is_empty() {
                p { class: "wrong", role: "alert", "{wrong}" }
                button { class: "wide", r#type: "button", onclick: move |_| load.call(()), "Try again" }
            } else if busy() {
                p { class: "quiet", role: "status", "Loading…" }
            } else if more() == Some(true) {
                button { class: "wide", r#type: "button", onclick: move |_| load.call(()), "Older posts" }
            } else if posts.read().is_empty() {
                p { class: "nothing quiet", "No public posts yet." }
            }
        }
    }
}

#[component]
fn One(id: String) -> Element {
    let app = use_app();
    let addresses = use_context::<files::Addresses>();
    let found = use_resource(move || {
        let path = format!("public/posts/{id}");
        async move {
            get::<PublicPosts>(path).await.map(|mut page| {
                addresses.take(page.files);
                wear(app, &page.worn);
                page.posts.pop().map(Rc::new)
            })
        }
    });
    match found() {
        None => rsx! { p { class: "quiet", role: "status", "Loading…" } },
        Some(Ok(Some(post))) => rsx! { Card { key: "{post.id}", post, full: true } },
        Some(Ok(None)) => rsx! { Closed {} },
        Some(Err(failure)) if failure.code == Code::NotFound => rsx! { Closed {} },
        Some(Err(failure)) => rsx! { p { class: "wrong", "{words::failure(&failure)}" } },
    }
}

#[component]
fn Theirs(name: String, sign_in: EventHandler<()>) -> Element {
    let app = use_app();
    let addresses = use_context::<files::Addresses>();
    let whom = use_hook(|| name.clone());
    let found = use_resource(move || {
        let path = format!("public/profiles/{name}");
        async move {
            get::<PublicProfile>(path).await.map(|shown| {
                addresses.take(shown.files);
                wear(app, &shown.worn);
                (Rc::new(shown.profile), shown.mature, Given(shown.videos.into_iter().map(Rc::new).collect()))
            })
        }
    });
    let said = match found() {
        None => rsx! { p { class: "quiet", role: "status", "Loading…" } },
        Some(Ok((profile, mature, Given(videos)))) => return rsx! { Page { profile, mature, videos, name: whom } },
        Some(Err(failure)) if failure.code == Code::NotFound => rsx! { Closed { sign_in } },
        Some(Err(failure)) => rsx! { p { class: "wrong", "{words::failure(&failure)}" } },
    };
    rsx! { div { class: "feed", tabindex: "0", div { class: "column", {said} } } }
}

#[component]
fn Page(profile: Rc<Profile>, mature: usize, videos: Rc<[Rc<Post>]>, name: String) -> Element {
    use_context_provider(|| Given(videos));
    let app = use_app();
    let person = profile.person.clone();
    let pinned = profile.pinned.clone().map(Rc::<Post>::from);
    let tint = colour(&profile.color).map(|color| format!("--tint:{color}")).unwrap_or_default();
    // Where there is no room beside the posts, the page is behind a button.
    let mut parts = use_signal(|| false);
    use_pointed(&person.name, move || parts.set(true));
    // The server says so of the page that was asked for, but one can get here from another.
    let title = format!("{} on Purrlor", called(&person));
    use_hook(move || page::call("title", &[json!(title)]));
    use_drop(|| page::call("title", &[json!("Purrlor")]));
    let list = use_live(name.clone());
    let on_air = list.read().as_ref().is_some_and(|lists| !lists.live.is_empty());
    rsx! {
        Themed { style: profile.style.clone(), page: profile.page.clone(), about: On::of(app, &person, true), parts_shown: parts(),
            div { class: "feed", tabindex: "0",
                div { class: "column",
                    section { class: "profile", style: "{tint}", "aria-label": "Profile",
                        div { class: "banner",
                            if let Some(banner) = profile.banner.clone() {
                                Banner { key: "{banner.media}", media: banner.media }
                            }
                        }
                        Face { person: person.clone() }
                        div { class: "names",
                            h3 {
                                {called(&person)} " " {crate::everyone::badges(app, &person.name)}
                                if on_air { " " OnAir {} }
                            }
                            p { class: "quiet", "@{words::short(&person.name)}" }
                        }
                        div { class: "buttons", ShareButton { person: person.clone() } }
                        if !profile.bio.is_empty() {
                            p { class: "bio", "{profile.bio}" }
                        }
                        if mature > 0 {
                            p { class: "quiet", if mature == 1 { "1 mature picture on this page is" } else { "{mature} mature pictures on this page are" } " hidden unless you’re signed in." }
                        }
                    }
                    live::LiveNow { list }
                    if !is_empty(&profile.page) {
                        div { class: "places page-tab", role: "group", "aria-label": "What to show",
                            button { r#type: "button", "aria-pressed": if parts() { "false" } else { "true" }, onclick: move |_| parts.set(false), "Posts" }
                            button { r#type: "button", "aria-pressed": if parts() { "true" } else { "false" }, onclick: move |_| parts.set(true), "Page" }
                        }
                    }
                    if parts() {
                        Parts { page: profile.page.clone() }
                    } else {
                        h2 { "Posts" }
                        if let Some(post) = pinned.clone() {
                            p { class: "pinned-post", Icon { name: "pin" } "Pinned" }
                            Card { post }
                        }
                        List { author: name, but: pinned.map(|post| post.id) }
                    }
                }
            }
        }
    }
}
