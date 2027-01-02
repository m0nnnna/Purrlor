//! The screens for feeds, posts, profiles and activity: their frame, and a feed. A feed only draws the posts
//! near the screen (`page.js`, `feed`), and never moves by itself.
use std::{collections::HashSet, rc::Rc, time::Duration};

use dioxus::prelude::*;
use purrlor_core::{Pending, Status, protocol::{Action, Answer, Audience, Code, Feed, Id, InSpace, Post, Query, Trend, text}};
use serde_json::json;

use crate::{
    call::CallBar, card::{Card, Pictured, Unsent}, files, later::{Later, What}, live::{self, LiveTab, Refresh, TabName}, page::{self, use_page}, social::{self, FollowSpace, Kept, Show, Spot, To, Which, use_social},
    state::{App, At, MAX_WORDS, Open, Watching, use_app}, stories::Stories, stream::NotHere, thread::PostPage, ui::Icon, video::Tile, words, write::{Compose, emotes_of},
};

/// Posts drawn before the page says which are near.
const FIRST: usize = 4;
/// The next page is asked for when one of this many at the end is near.
const AHEAD: usize = 6;
/// The same in a grid, where more are on the screen at once.
const GRID_FIRST: usize = 9;
const GRID_AHEAD: usize = 9;
/// How many more pages are asked for at most when someone is far down in a feed from this device, which keeps two of it.
const DEEPER: usize = 3;
/// How long after a letter what was typed is looked for.
const THOUGHT: Duration = Duration::from_millis(350);

/// Back to the list of Spaces and channels, on a phone.
fn to_list(app: App) {
    let last = app.note("last").and_then(|id| id.parse::<Id>().ok()).filter(|last| app.now().is_some_and(|client| client.place(*last).ok().flatten().is_some()));
    match last {
        Some(space) => app.go_to(space),
        None => app.go(At::Home),
    }
}

/// Everything here but the list of channels beside a Space's posts.
#[component]
pub fn SocialScreen(at: At) -> Element {
    let app = use_app();
    let social = use_social();
    let emotes = use_memo(move || emotes_of(app, None));
    use_context_provider(|| crate::emotes::Emotes(emotes));
    let mine = app.account().map(|account| social::handle(&account.name, &social::home(app))).unwrap_or_default();
    let narrow = (app.narrow)();
    let streams = use_memo(move || live::on(app));
    // Searching begins with everyone's posts wherever it isn't begun from one's own feed.
    use_effect(move || {
        let mut near = social.near;
        if !matches!((app.at)(), At::Found(_) | At::Post(_)) && *near.peek() {
            near.set(false);
        }
    });
    let title = match &at {
        At::Feed(Feed::Everyone) => "Everyone".to_owned(),
        At::Feed(Feed::Space(space)) => format!("Posts in {}", app.place(*space).map(|place| place.space.name).unwrap_or_default()),
        At::Feed(Feed::Hidden) => "Hidden posts".into(),
        At::Feed(_) => "Following".into(),
        At::Found(_) => "Search".into(),
        At::Post(id) if social.thread.read().as_ref().is_some_and(|thread| thread.post.id == *id && thread.post.video.is_some()) => "Video".into(),
        At::Post(_) => "Post".into(),
        At::Person(name) if *name == mine => "You".into(),
        At::Person(name) => format!("@{name}"),
        At::Watch(_) => "WATCH".into(),
        At::Live(_) => "Live".into(),
        _ => "Notifications".into(),
    };
    // The places one can go from here, apart from a Space's posts, which its own list leads to.
    let own = matches!(&at, At::Person(name) if *name == mine);
    let places = own || matches!(at, At::Feed(Feed::Home | Feed::Everyone));
    let channels = matches!(at, At::Feed(Feed::Space(_)));
    let back: Option<Rc<dyn Fn()>> = match &at {
        At::Post(_) => Some(Rc::new(move || app.back(At::Feed(Feed::Home)))),
        At::Person(_) if !own => Some(Rc::new(move || app.back(At::Feed(Feed::Home)))),
        At::Feed(Feed::Space(space)) if narrow => Some(Rc::new({
            let space = *space;
            move || app.go(At::Space(space, None))
        })),
        At::Watch(Watching::Search(_)) => Some(Rc::new(move || app.back(At::Watch(Watching::Latest)))),
        At::Found(_) => Some(Rc::new(move || app.back(At::Feed(Feed::Home)))),
        At::Live(_) => Some(Rc::new(move || app.back(At::Watch(Watching::Live)))),
        _ if narrow => Some(Rc::new(move || to_list(app))),
        _ => None,
    };
    let tab = |to: At, name: &'static str| {
        let current = to == at;
        rsx! { To { at: to, current, "{name}" } }
    };
    let key = at.path();
    rsx! {
        main { class: "social", "aria-label": "{title}",
            // Beside a Space's posts the list of channels has it, and on a phone that isn't on the screen.
            if !channels || narrow {
                CallBar {}
            }
            header {
                if let Some(back) = back {
                    button { class: "plain", r#type: "button", "aria-label": "Back", onclick: move |_| back(), Icon { name: "back" } }
                }
                h2 { "{title}" }
                if let At::Feed(Feed::Space(space)) = at {
                    FollowSpace { key: "{space}", space: InSpace { id: space, name: String::new() } }
                }
                if let Some(words) = match &at { At::Found(words) => Some(words.clone()), At::Feed(Feed::Home | Feed::Everyone) => Some(String::new()), _ => None } {
                    Find { words, videos: false }
                }
                if places && !own {
                    button { class: "plain", r#type: "button", title: "Show what's new", "aria-label": "Show what's new", onclick: move |_| { let mut again = social.again; again += 1; }, Icon { name: "again" } }
                }
                if let At::Watch(watching) = &at {
                    Find { words: match watching { Watching::Search(words) => words.clone(), _ => String::new() }, videos: true }
                    if streams() {
                        button { class: "plain", r#type: "button", title: "Go live", "aria-label": "Go live", onclick: move |_| app.show(Open::GoLive), Icon { name: "live" } }
                    }
                    button { class: "plain", r#type: "button", title: "Put a video on WATCH", "aria-label": "Put a video on WATCH", onclick: move |_| app.show(Open::Upload), Icon { name: "upload" } }
                }
            }
            if matches!(at, At::Watch(_)) {
                nav { class: "places", "aria-label": "Videos",
                    {tab(At::Watch(Watching::Latest), "Latest")}
                    {tab(At::Watch(Watching::Following), "Following")}
                    if streams() {
                        To { at: At::Watch(Watching::Live), current: at == At::Watch(Watching::Live), TabName {} }
                    }
                }
                if streams() {
                    Refresh {}
                }
            }
            if places {
                nav { class: "places", "aria-label": "Feed",
                    {tab(At::Feed(Feed::Home), "Following")}
                    {tab(At::Feed(Feed::Everyone), "Everyone")}
                    {tab(At::Person(mine.clone()), "You")}
                    if at == At::Feed(Feed::Everyone) {
                        social::OnlineNow {}
                    }
                }
            }
            // A list of one: keys only count inside a list, and each place needs its own state.
            for key in [key] {
                match at.clone() {
                    At::Feed(Feed::Space(space)) => rsx! {
                        PostsIn { key: "{key}", space }
                    },
                    At::Feed(Feed::Everyone) => rsx! {
                        FeedList { key: "{key}", feed: Feed::Everyone, label: "Everyone's posts", empty: "Nobody has posted for everyone yet.",
                            Compose {}
                            Trending {}
                        }
                    },
                    At::Feed(Feed::Hidden) => rsx! {
                        FeedList { key: "{key}", feed: Feed::Hidden, label: "Hidden posts", empty: "Nothing is hidden.",
                            p { class: "quiet", "Posts that were hidden, and that you may show again." }
                        }
                    },
                    At::Feed(_) => rsx! {
                        FeedList { key: "{key}", feed: Feed::Home, label: "Your feed", empty: "Nothing here yet. Follow people from their profiles, or Spaces from their posts, and what they post shows here.",
                            Stories { home: true }
                            Compose {}
                            Trending {}
                            button { class: "link", r#type: "button", onclick: move |_| app.show(Open::Following), "Who you follow" }
                        }
                    },
                    At::Found(words) if words.is_empty() => rsx! {
                        div { key: "{key}", class: "feed", tabindex: "0", div { class: "column",
                            Trending {}
                            p { class: "nothing quiet", "Look for words in posts, for who wrote them, or for a #tag." }
                        } }
                    },
                    At::Found(words) => {
                        let which = (if (social.near)() { Feed::Home } else { Feed::Everyone }, Show::Words(social.term(&words)));
                        rsx! {
                            FeedList { key: "{key} {which.0}", feed: which.0, show: which.1, label: "Posts found", empty: if which.0 == Feed::Home { "Nobody you follow has posted that." } else { "No posts you can see have that." },
                                Finding { words, which }
                            }
                        }
                    }
                    At::Post(post) => rsx! { PostPage { key: "{key}", id: post } },
                    At::Watch(Watching::Latest) => rsx! {
                        FeedList { key: "{key}", feed: Feed::Watch, grid: true, label: "The newest videos", empty: "No videos for everyone yet.",
                            Stories {}
                        }
                    },
                    At::Watch(Watching::Following) => rsx! {
                        FeedList { key: "{key}", feed: Feed::WatchFollowing, grid: true, label: "Videos of those you follow", empty: "Nothing here yet. Videos of the people and Spaces you follow show here, and your own.",
                            Stories {}
                        }
                    },
                    At::Watch(Watching::Search(words)) => rsx! {
                        FeedList { key: "{key}", feed: Feed::Watch, show: Show::Words(social.term(&words)), grid: true, label: "Videos found", empty: "No videos have those words.",
                            p { class: "quiet found-for", "Videos for everyone with “{words}”" }
                        }
                    },
                    At::Watch(Watching::Live) if streams() => rsx! { LiveTab { key: "{key}" } },
                    At::Live(stream) if streams() => rsx! { Later { key: "{key}", what: What::Live(stream) } },
                    At::Watch(Watching::Live) | At::Live(_) => rsx! { NotHere { key: "{key}" } },
                    At::Person(name) => rsx! { Later { key: "{key}", what: What::Person(name) } },
                    _ => rsx! { Later { key: "{key}", what: What::Activity } },
                }
            }
        }
    }
}

/// The hashtags most posts of the last day have. It always takes the same room, so that nothing below it moves.
#[component]
fn Trending() -> Element {
    let app = use_app();
    let mut trends = use_social().trends;
    // Again with every connection: there may be none yet.
    use_effect(move || {
        let Some(client) = app.now().filter(|_| (app.status)() == Status::Online) else { return };
        spawn(async move {
            for wait in [1, 3, 10, 30] {
                if let Ok(Answer::Tags { tags }) = client.get(Query::Tags {}).await {
                    return trends.set(Some(tags));
                }
                purrlor_core::sleep(std::time::Duration::from_secs(wait)).await;
            }
        });
    });
    let tags = trends();
    rsx! {
        div { class: "trending", role: "group", "aria-label": "Trending in the last day",
            span { class: "quiet", if tags.as_ref().is_some_and(Vec::is_empty) { "No #tags in the last day’s posts yet." } else { "Trending" } }
            for Trend { tag, posts } in tags.into_iter().flatten() {
                To { key: "{tag}", at: At::Found(format!("#{tag}")), class: "hashtag", label: format!("#{tag}, {posts} posts"), "#{tag}" small { "{posts}" } }
            }
        }
    }
}

/// The box that looks among posts, or among videos, while someone types. Its words are part of the address.
#[component]
fn Find(words: String, videos: bool) -> Element {
    let app = use_app();
    let social = use_social();
    let first = use_hook(|| words.clone());
    let mut typed = use_hook(|| CopyValue::new(words.clone()));
    let mut turn = use_hook(|| CopyValue::new(0_u32));
    // What the address was last made to say from here. More may have been typed by the time it does.
    let mut asked = use_hook(|| CopyValue::new(words.clone()));
    let id = if videos { "find-videos" } else { "find-posts" };
    // A hashtag was pressed, or they went back.
    use_effect(use_reactive!(|words| {
        if *asked.peek() != words {
            page::call("put", &[json!(id), json!(words)]);
            typed.set(words.clone());
            asked.set(words);
        }
    }));
    let look = use_callback(move |()| {
        let words = typed.peek().trim().to_owned();
        asked.set(words.clone());
        let here = app.at.peek().clone();
        let to = match (videos, words.is_empty()) {
            (true, true) => At::Watch(Watching::Latest),
            (true, false) => At::Watch(Watching::Search(words)),
            (false, true) => At::Feed(if *social.near.peek() { Feed::Home } else { Feed::Everyone }),
            (false, false) => At::Found(words),
        };
        let mut near = social.near;
        match here {
            At::Found(_) | At::Watch(Watching::Search(_)) => app.turn(to),
            // Nothing was looked for, and nothing is.
            _ if typed.peek().trim().is_empty() => {}
            At::Feed(feed) => {
                near.set(feed == Feed::Home);
                app.go(to);
            }
            _ => app.go(to),
        }
    });
    let what = if videos { "Search videos" } else { "Search posts" };
    rsx! {
        form { class: "find-videos", role: "search",
            onsubmit: move |event| {
                event.prevent_default();
                turn += 1;
                look.call(());
            },
            input { id, r#type: "search", initial_value: "{first}", maxlength: MAX_WORDS as i64, placeholder: "{what}", "aria-label": "{what}",
                oninput: move |event| {
                    typed.set(event.value());
                    turn += 1;
                    let this = *turn.peek();
                    spawn(async move {
                        purrlor_core::sleep(THOUGHT).await;
                        // One letter is in nearly everything.
                        if *turn.peek() == this && typed.peek().trim().chars().count() != 1 {
                            look.call(());
                        }
                    });
                },
                onkeydown: move |event: KeyboardEvent| if event.key() == Key::Escape && !typed.peek().is_empty() {
                    event.prevent_default();
                    page::call("put", &[json!(id), json!("")]);
                    typed.set(String::new());
                    turn += 1;
                    look.call(());
                },
            }
            button { class: "plain", title: "Search", "aria-label": "Search", Icon { name: "search" } }
        }
    }
}

/// What was looked for, how much of it there is, and where.
#[component]
fn Finding(words: String, which: Which) -> Element {
    let social = use_social();
    let mut near = social.near;
    let found = use_memo(use_reactive!(|which| social.kept(which).map(|kept| (kept.posts.len(), kept.more))));
    let count = match found() {
        Some((many, true)) => format!(" · more than {many} found"),
        Some((many, false)) => format!(" · {many} found"),
        None => String::new(),
    };
    rsx! {
        div { class: "places", role: "group", "aria-label": "Where to look",
            for (only, name) in [(true, "Following"), (false, "Everyone")] {
                button { key: "{name}", r#type: "button", "aria-pressed": if near() == only { "true" } else { "false" }, onclick: move |_| near.set(only), "{name}" }
            }
        }
        p { class: "quiet found-for", role: "status", if text::only_tag(&words).is_some() { "Posts with {words}{count}" } else { "Posts with “{words}”{count}" } }
    }
}

/// A Space's posts: everyone's, or one's own.
#[component]
fn PostsIn(space: Id) -> Element {
    let mut mine = use_signal(|| false);
    let only = mine();
    rsx! {
        for show in [if only { Show::Mine } else { Show::All }] {
            FeedList { key: "{only}", feed: Feed::Space(space), show, label: if only { "Your posts in this Space" } else { "Posts in this Space" }, empty: if only { "You haven't posted here yet." } else { "Nobody has posted here yet." },
                Compose { space }
                div { class: "places", role: "group", "aria-label": "Whose posts",
                    for (own, name) in [(false, "Everyone"), (true, "Yours")] {
                        button { key: "{name}", r#type: "button", "aria-pressed": if only == own { "true" } else { "false" }, onclick: move |_| mine.set(own), "{name}" }
                    }
                }
            }
        }
    }
}

/// Beside the feed: the posts of each Space, with a mark where there are new ones. On a phone there is no room for it.
#[component]
pub fn SpacesPosts() -> Element {
    let app = use_app();
    let spaces = use_memo(move || app.look(|store| store.spaces()?.into_iter().map(|space| Ok((store.posts_at(space.id)?, space))).collect::<Result<Vec<_>, _>>()));
    if spaces.read().is_empty() {
        return rsx! {};
    }
    rsx! {
        nav { class: "channels spaces-posts", "aria-label": "Posts in your Spaces",
            header { h2 { "Your Spaces" } }
            div { class: "list",
                for (at, space) in spaces() {
                    div { key: "{space.id}", class: "channel", "data-unread": if at.last > at.seen { "true" },
                        button { r#type: "button", "aria-label": if at.last > at.seen { "{space.name}, new posts" } else { "{space.name}" }, onclick: move |_| app.go(At::Feed(Feed::Space(space.id))),
                            social::Emblem { space: space.clone() }
                            span { "{space.name}" }
                            if at.last > at.seen {
                                b { class: "dot" }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Whether a post of one's own that isn't there yet will be one of this feed's.
fn will_be_in((feed, show): Which, action: &Action, me: Id) -> bool {
    let (audience, video, files) = match action {
        Action::PostCreate { audience, video, files, .. } => (audience, video.is_some(), files),
        Action::CommentRepost { audience, files, .. } => (audience, false, files),
        _ => return false,
    };
    if matches!(show, Show::Words(_)) || (show == Show::Videos && !video) || (show == Show::Files && files.is_empty()) {
        return false;
    }
    match feed {
        Feed::Home => true,
        Feed::Everyone => audience.is_wide(),
        Feed::Space(space) => *audience == Audience::Space(space),
        Feed::Person(person) => person == me,
        Feed::Watch => video && audience.is_wide(),
        Feed::WatchFollowing => video,
        Feed::Hidden | Feed::Liked | Feed::Unknown => false,
    }
}

/// The newest page of a feed put on top of what was there. If none of it was there, too much has come since, and
/// the old ones go: there would be a hole between them.
pub fn topped(old: Option<Kept>, posts: Vec<Rc<Post>>, more: bool, at: i64) -> Kept {
    let Some(old) = old else { return Kept { posts, more, at } };
    let known = |post: &Rc<Post>| old.posts.iter().any(|there| there.id == post.id);
    if !posts.iter().any(known) {
        return Kept { posts, more, at };
    }
    let oldest = posts.last().map_or(i64::MAX, |post| post.n);
    // What the page covers is as it says, so that one that was deleted goes.
    let rest = old.posts.into_iter().filter(|post| post.n < oldest);
    Kept { posts: posts.into_iter().chain(rest).collect(), more: old.more, at }
}

/// A feed: what is above it, then its posts, a page at a time. `grid` shows videos side by side. `below` comes
/// after the last post, once that is there.
#[component]
pub fn FeedList(feed: Feed, #[props(default)] show: Show, #[props(default)] grid: bool, label: String, empty: String, #[props(default)] below: Option<Element>, #[props(default)] but: Option<Id>, children: Element) -> Element {
    let app = use_app();
    let social = use_social();
    let addresses = use_context::<files::Addresses>();
    let which: Which = (feed, show);
    let which = use_hook(|| which);
    let id = use_hook(|| format!("feed-{}", Id::new()));
    let kept = use_memo(move || social.kept(which));
    let mut loading = use_signal(|| false);
    let mut failed = use_signal(|| None::<Code>);
    // How many new ones the server says there are.
    let mut fresh = use_signal(|| 0_i64);
    let mut at_top = use_signal(|| social.spot(which).top < 40.0);
    // The posts that are drawn. The rest are only the room they took.
    let (first, ahead) = if grid { (GRID_FIRST, GRID_AHEAD) } else { (FIRST, AHEAD) };
    let mut drawn = use_signal(|| {
        let posts = kept.peek().as_ref().map(|kept| kept.posts.iter().map(|post| post.id).collect::<Vec<_>>()).unwrap_or_default();
        let from = social.spot(which).post.and_then(|(post, _)| posts.iter().position(|there| *there == post)).unwrap_or(0);
        posts.into_iter().skip(from.saturating_sub(1)).take(first + 1).collect::<HashSet<Id>>()
    });

    // The newest page, or the one after what is there.
    let load = use_callback(move |newest: bool| {
        if *loading.peek() {
            return;
        }
        loading.set(true);
        spawn(async move {
            let before = if newest { None } else { kept.peek().as_ref().and_then(|kept| kept.posts.last().map(|post| post.n)) };
            let ask = async |before| {
                let query = match show {
                    Show::Words(term) if feed == Feed::Watch => Query::Videos { text: social.words(term), before },
                    Show::Words(term) => Query::Posts { text: social.words(term), before, following: feed == Feed::Home },
                    _ => Query::Feed { feed, before, files: show == Show::Files, videos: show == Show::Videos, mine: show == Show::Mine },
                };
                match app.now() {
                    Some(client) => client.get(query).await,
                    None => Err(Code::HomeOffline),
                }
            };
            let mut answer = ask(before).await;
            // In what this device kept someone may be further down than a page goes. It is asked for as far as that, or
            // the end of the feed would come up under them.
            for _ in 0..DEEPER {
                let Ok(Answer::Feed { posts, more, .. }) = &mut answer else { break };
                let Some(last) = posts.last().map(|post| post.n).filter(|last| *more && social.reading(which).is_some_and(|n| n < *last)) else { break };
                match ask(Some(last)).await {
                    Ok(Answer::Feed { posts: next, more: after, files: theirs, .. }) => {
                        addresses.take(theirs);
                        posts.extend(next);
                        *more = after;
                    }
                    other => answer = other,
                }
            }
            match answer {
                Ok(Answer::Feed { mut posts, more, at, files }) => {
                    addresses.take(files);
                    if show == Show::Mine {
                        // An older server sends everyone's.
                        let me = app.account().map(|account| account.id);
                        posts.retain(|post| Some(post.by.account) == me);
                    }
                    let posts: Vec<Rc<Post>> = posts.into_iter().map(Rc::new).collect();
                    let old = social.old(which);
                    if before.is_none() {
                        // What is drawn of a feed from this device stays so: it may be what someone is looking at.
                        if old.is_none() && !posts.iter().any(|post| drawn.peek().contains(&post.id)) {
                            drawn.set(posts.iter().take(first).map(|post| post.id).collect());
                        }
                        social.keep(which, topped(old, posts, more, at));
                    } else if let Some(mut old) = old {
                        let new: Vec<_> = posts.into_iter().filter(|post| !old.posts.iter().any(|there| there.id == post.id)).collect();
                        (old.more, old.posts) = (more && !new.is_empty(), old.posts.into_iter().chain(new).collect());
                        social.keep(which, old);
                    }
                    failed.set(None);
                }
                Ok(_) => failed.set(Some(Code::Unknown)),
                Err(code) => {
                    // What is kept of it here isn't for them any more.
                    if matches!(code, Code::NotFound | Code::Forbidden) && social.is_stale(which) {
                        social.forget(feed);
                    }
                    failed.set(Some(code));
                }
            }
            loading.set(false);
        });
    });
    // Someone wants the newest.
    let mut wanted = use_hook(|| CopyValue::new(*social.again.peek()));
    use_effect({
        let id = id.clone();
        move || {
            let now = (social.again)();
            if wanted.replace(now) != now {
                failed.set(None);
                load.call(true);
                page::call("top", &[json!(id)]);
            }
        }
    });
    // Also once there is a connection again.
    use_effect(move || {
        if (app.status)() == Status::Online && failed.peek().is_some() {
            failed.set(None);
        }
    });
    let missing = use_memo(move || kept.read().is_none() || social.is_stale(which));
    use_effect(move || {
        // Also when it was forgotten while a page was on its way.
        if (app.status)() == Status::Online && missing() && !loading() && failed().is_none() {
            load.call(true);
        }
    });
    use_effect(move || {
        let drawn = drawn.read();
        let near = kept.read().as_ref().is_some_and(|kept| kept.more && kept.posts.iter().rev().take(ahead).any(|post| drawn.contains(&post.id)));
        if near && !missing() && !loading() && failed().is_none() && (app.status)() == Status::Online {
            load.call(false);
        }
    });

    // The server is told which feed is on the screen, and tells of newer posts. Not of a part of one.
    let mut watching = social.watching;
    let mut told = use_hook(|| CopyValue::new(0_u64));
    let since = use_memo(move || kept.read().as_ref().filter(|_| !missing()).map(|kept| kept.at));
    use_effect(move || {
        if let (Some(at), Some(handle), Show::All) = (since(), app.client.read().as_ref(), show) {
            let now = *watching.peek() + 1;
            watching.set(now);
            told.set(now);
            handle.0.watch(Some(feed), at);
            fresh.set(0);
        }
    });
    use_effect(move || {
        app.changed();
        let now = app.now().filter(|_| *told.peek() > 0 && *told.peek() == *watching.peek()).map_or(0, |client| client.new_posts());
        if *fresh.peek() != now {
            fresh.set(now);
        }
    });
    use_drop(move || {
        if *told.peek() > 0 && *told.peek() == *watching.peek() && let Some(client) = app.now() {
            client.watch(None, 0);
        }
    });

    // A Space's posts count as seen once the top of them is in front of someone.
    use_effect(move || {
        let (Feed::Space(space), Show::All) = which else { return };
        let Some(at) = since() else { return };
        let there = app.look(|store| store.posts_at(space));
        if (app.looking)() && at_top() && there.last > there.seen && at > there.seen {
            app.act(Action::PostsSeen { space, n: at });
        }
    });

    let about = use_hook(|| {
        let spot = social.spot(which);
        json!({ "id": id, "top": spot.top, "post": spot.post.map(|(post, offset)| (post.to_string(), offset)) }).to_string()
    });
    use_page("feed", about, move |news| {
        let ids = |name: &str| news[name].as_array().into_iter().flatten().filter_map(|id| id.as_str()?.parse::<Id>().ok()).collect::<Vec<_>>();
        let (show, hide) = (ids("show"), ids("hide"));
        if !show.is_empty() || !hide.is_empty() {
            let mut drawn = drawn.write();
            drawn.extend(show);
            drawn.retain(|id| !hide.contains(id));
        }
        if let Some(top) = news["top"].as_f64() {
            let post = news["post"].as_str().and_then(|id| id.parse().ok()).zip(news["offset"].as_f64());
            social.set_spot(which, Spot { top, post });
            if *at_top.peek() != (top < 40.0) {
                at_top.set(top < 40.0);
            }
        }
    });

    let me = app.account().map(|account| account.id).unwrap_or(Id(Default::default()));
    let queue = (social.queue)();
    // A page can have one before the server's answer to sending it is here.
    let there = |action: &Action| matches!(action, Action::PostCreate { post, .. } | Action::CommentRepost { post, .. } if kept.read().as_ref().is_some_and(|kept| kept.posts.iter().any(|there| there.id == *post)));
    let unsent: Vec<Pending> = queue.waiting.iter().chain(&queue.going).filter(|pending| will_be_in(which, &pending.action, me) && !there(&pending.action)).rev().cloned().collect();
    let online = (app.status)() == Status::Online;
    let top = id.clone();
    let newer = move |_| {
        // A page on its way comes first, and the button stays for another press.
        if loading() {
            return;
        }
        fresh.set(0);
        failed.set(None);
        load.call(true);
        page::call("top", &[json!(top)]);
    };
    rsx! {
        div { class: "feed-wrap",
            if matches!(feed, Feed::Home | Feed::Everyone) {
                crate::look::FeedPictureBehind {}
            }
            div { id: "{id}", class: if grid { "feed grid-feed" } else { "feed" }, tabindex: "0", role: "region", "aria-label": "{label}",
                div { class: if grid && matches!(feed, Feed::Watch | Feed::WatchFollowing) { "column watch" } else { "column" },
                    {children}
                    for pending in unsent {
                        Unsent { key: "{pending.seq}", pending }
                    }
                    match kept() {
                        Some(kept) => rsx! {
                            if kept.posts.is_empty() && but.is_none() {
                                p { class: "nothing quiet", "{empty}" }
                            }
                            if grid {
                                div { class: if show == Show::Files { "grid pictures" } else { "grid" },
                                    for post in kept.posts.iter().cloned() {
                                        Slot { key: "{post.id}", manage: matches!(feed, Feed::Person(person) if person == me), pictures: show == Show::Files, post, drawn, grid }
                                    }
                                }
                            } else {
                                // One that is shown above already isn't here again.
                                for post in kept.posts.iter().filter(|post| Some(post.id) != but).cloned() {
                                    Slot { key: "{post.id}", post, drawn }
                                }
                            }
                            div { class: "end",
                                if let Some(code) = failed() {
                                    p { class: "wrong", "{words::why(code)}" }
                                    button { class: "wide", r#type: "button", onclick: move |_| load.call(kept.posts.is_empty()), "Try again" }
                                } else if kept.more {
                                    p { class: "quiet", role: "status", if online { "Loading more…" } else { "More shows once you're back online." } }
                                }
                            }
                            if !kept.more {
                                {below.clone()}
                            }
                        },
                        None => rsx! {
                            div { class: "end",
                                if let Some(code) = failed() {
                                    p { class: "wrong", "{words::why(code)}" }
                                    button { class: "wide", r#type: "button", onclick: move |_| { failed.set(None); load.call(true); }, "Try again" }
                                } else if online {
                                    p { class: "quiet", role: "status", "Loading…" }
                                } else {
                                    p { class: "quiet", role: "status", "You're offline, and this feed wasn't opened here lately. It shows once you're back." }
                                }
                            }
                        },
                    }
                }
            }
            if fresh() > 0 {
                button { class: "fresh", r#type: "button", onclick: newer,
                    Icon { name: "up" }
                    {
                        let what = if matches!(feed, Feed::Watch | Feed::WatchFollowing) { "video" } else { "post" };
                        match fresh() { 1 => format!("1 new {what}"), 100.. => format!("100+ new {what}s"), many => format!("{many} new {what}s") }
                    }
                }
            }
        }
    }
}

/// A post's place in a feed. It is only drawn while it is near the screen.
#[component]
fn Slot(post: Rc<Post>, drawn: Signal<HashSet<Id>>, #[props(default)] grid: bool, #[props(default)] manage: bool, #[props(default)] pictures: bool) -> Element {
    let id = post.id;
    let on = use_memo(move || drawn.read().contains(&id));
    rsx! {
        div { class: "slot", "data-post": "{id}",
            if on() {
                if pictures {
                    Pictured { post }
                } else if grid {
                    Tile { post, manage }
                } else {
                    Card { post }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use purrlor_core::protocol::Person;

    use super::*;

    fn kept(numbers: &[i64], ids: &[Id]) -> Kept {
        let by = Person { account: Id::new(), name: "@a:x".into(), display: String::new(), avatar: None, color: None };
        let posts = numbers.iter().map(|&n| Rc::new(Post { pinned: false, muted: false, id: ids[n as usize], n, at: 0, by: by.clone(), audience: Audience::Public, open: None, video: None, text: String::new(), edited: false, files: vec![], embeds: vec![], mentions: vec![], likes: 0, comments: 0, reposts: 0, liked: false, reposted: None, repost: false, original: None, remark: None, nsfw: false, nsfw_forced: false, nsfw_own: false, warning: String::new(), hidden: false })).collect();
        Kept { posts, more: true, at: numbers.first().copied().unwrap_or(0) }
    }

    #[test]
    fn newer_posts_go_on_top_unless_there_would_be_a_hole() {
        let ids: Vec<Id> = (0..10).map(|_| Id::new()).collect();
        let numbers = |kept: &Kept| kept.posts.iter().map(|post| post.n).collect::<Vec<_>>();
        let old = kept(&[5, 4, 3, 2], &ids);
        // 4 was deleted, 6 and 7 are new.
        let new = topped(Some(old.clone()), kept(&[7, 6, 5, 3], &ids).posts, true, 7);
        assert_eq!((numbers(&new), new.at), (vec![7, 6, 5, 3, 2], 7));
        let far = topped(Some(old), kept(&[9, 8], &ids).posts, true, 9);
        assert_eq!(numbers(&far), [9, 8]);
    }
}
