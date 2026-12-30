//! The screens for feeds, posts, profiles and activity: their frame, and a feed. A feed only draws the posts
//! near the screen (`page.js`, `feed`), and never moves by itself.
use std::{collections::HashSet, rc::Rc};

use dioxus::prelude::*;
use purrlor_core::{Pending, Status, protocol::{Action, Answer, Code, Feed, Id, Post, Query}};
use serde_json::json;

use crate::{
    activity::ActivityList, call::CallBar, card::{Card, Unsent}, files, page::{self, use_page}, profile::Profile, social::{self, Kept, Spot, To, Which, use_social},
    state::{App, At, Open, use_app}, thread::PostPage, ui::Icon, words, write::{Compose, emotes_of},
};

/// Posts drawn before the page says which are near.
const FIRST: usize = 4;
/// The next page is asked for when one of this many at the end is near.
const AHEAD: usize = 6;

/// Back to the list of Spaces and channels, on a phone.
fn to_list(app: App) {
    let last = app.note("last").and_then(|id| id.parse::<Id>().ok()).filter(|last| app.now().is_some_and(|client| client.place(*last).ok().flatten().is_some()));
    match last {
        Some(space) => app.go_to(space),
        None => app.go(At::Nowhere),
    }
}

/// Everything here but the list of channels beside a Space's posts.
#[component]
pub fn SocialScreen(at: At) -> Element {
    let app = use_app();
    let emotes = use_memo(move || emotes_of(app, None));
    use_context_provider(|| crate::emotes::Emotes(emotes));
    let mine = app.account().map(|account| social::handle(&account.name, &social::home(app))).unwrap_or_default();
    let unseen = use_memo(move || {
        app.changed();
        app.now().map_or(0, |client| client.unseen())
    });
    let narrow = (app.narrow)();
    let title = match &at {
        At::Feed(Feed::Everyone) => "Everyone".to_owned(),
        At::Feed(Feed::Space(space)) => format!("Posts in {}", app.place(*space).map(|place| place.space.name).unwrap_or_default()),
        At::Feed(_) => "Home".into(),
        At::Post(_) => "Post".into(),
        At::Person(name) if *name == mine => "You".into(),
        At::Person(name) => format!("@{name}"),
        _ => "Activity".into(),
    };
    // The places one can go from here, apart from a Space's posts, which its own list leads to.
    let own = matches!(&at, At::Person(name) if *name == mine);
    let places = own || matches!(at, At::Feed(Feed::Home | Feed::Everyone) | At::Activity);
    let channels = matches!(at, At::Feed(Feed::Space(_)));
    let back: Option<Rc<dyn Fn()>> = match &at {
        At::Post(_) => Some(Rc::new(move || app.back(At::Feed(Feed::Home)))),
        At::Person(_) if !own => Some(Rc::new(move || app.back(At::Feed(Feed::Home)))),
        At::Feed(Feed::Space(space)) if narrow => Some(Rc::new({
            let space = *space;
            move || app.go(At::Space(space, None))
        })),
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
                    FollowSpace { key: "{space}", space }
                }
            }
            if places {
                nav { class: "places", "aria-label": "Feed",
                    {tab(At::Feed(Feed::Home), "Home")}
                    {tab(At::Feed(Feed::Everyone), "Everyone")}
                    To { at: At::Activity, current: at == At::Activity, "Activity"
                        if unseen() > 0 {
                            b { class: "badge", "aria-label": "{unseen} new", if unseen() > 99 { "99+" } else { "{unseen}" } }
                        }
                    }
                    {tab(At::Person(mine.clone()), "You")}
                }
            }
            // A list of one: keys only count inside a list, and each place needs its own state.
            for key in [key] {
                match at.clone() {
                    At::Feed(Feed::Space(space)) => rsx! {
                        FeedList { key: "{key}", feed: Feed::Space(space), label: "Posts in this Space", empty: "Nobody has posted here yet.",
                            Compose { space }
                        }
                    },
                    At::Feed(Feed::Everyone) => rsx! {
                        FeedList { key: "{key}", feed: Feed::Everyone, label: "Everyone's posts", empty: "Nobody has posted for everyone yet.",
                            Compose {}
                        }
                    },
                    At::Feed(_) => rsx! {
                        FeedList { key: "{key}", feed: Feed::Home, label: "Your feed", empty: "Nothing here yet. Follow people from their profiles, or Spaces from their posts, and what they post shows here.",
                            Compose {}
                            button { class: "link", r#type: "button", onclick: move |_| app.show(Open::Following), "Who you follow" }
                        }
                    },
                    At::Post(post) => rsx! { PostPage { key: "{key}", id: post } },
                    At::Person(name) => rsx! { Profile { key: "{key}", name } },
                    _ => rsx! { ActivityList {} },
                }
            }
        }
    }
}

/// Whether a Space's posts show in one's home feed.
#[component]
fn FollowSpace(space: Id) -> Element {
    let app = use_app();
    let social = use_social();
    let addresses = use_context::<files::Addresses>();
    let mut busy = use_signal(|| false);
    use_effect(move || {
        if (app.status)() == Status::Online && social.follows.read().is_none() {
            social.load_follows(app, addresses);
        }
    });
    let Some(following) = social.follows.read().as_ref().map(|follows| follows.spaces.contains(&space)) else { return rsx! {} };
    rsx! {
        button { class: "link follow", r#type: "button", disabled: busy(), title: if following { "Its posts show in your home feed. Press to stop." } else { "Show its posts in your home feed" }, "aria-pressed": if following { "true" } else { "false" },
            onclick: move |_| async move {
                busy.set(true);
                social.follow_space(app, space, !following).await;
                busy.set(false);
            },
            if following { "In your home feed" } else { "Add to home feed" }
        }
    }
}

/// Whether a post of one's own that isn't there yet will be one of this feed's.
fn will_be_in(feed: Feed, action: &Action, me: Id) -> bool {
    let Action::PostCreate { audience, .. } = action else { return false };
    match feed {
        Feed::Home => true,
        Feed::Everyone => *audience == purrlor_core::protocol::Audience::Public,
        Feed::Space(space) => *audience == purrlor_core::protocol::Audience::Space(space),
        Feed::Person(person) => person == me,
        Feed::Unknown => false,
    }
}

/// The newest page of a feed put on top of what was there. If none of it was there, too much has come since, and
/// the old ones go: there would be a hole between them.
fn topped(old: Option<Kept>, posts: Vec<Rc<Post>>, more: bool, at: i64) -> Kept {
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

/// A feed: what is above it, then its posts, a page at a time.
#[component]
pub fn FeedList(feed: Feed, #[props(default)] files: bool, label: String, empty: String, children: Element) -> Element {
    let app = use_app();
    let social = use_social();
    let addresses = use_context::<files::Addresses>();
    let which: Which = (feed, files);
    let which = use_hook(|| which);
    let id = use_hook(|| format!("feed-{}", Id::new()));
    let kept = use_memo(move || social.kept(which));
    let mut loading = use_signal(|| false);
    let mut failed = use_signal(|| None::<Code>);
    // How many new ones the server says there are.
    let mut fresh = use_signal(|| 0_i64);
    let mut at_top = use_signal(|| social.spot(which).top < 40.0);
    // The posts that are drawn. The rest are only the room they took.
    let mut drawn = use_signal(|| {
        let posts = kept.peek().as_ref().map(|kept| kept.posts.iter().map(|post| post.id).collect::<Vec<_>>()).unwrap_or_default();
        let from = social.spot(which).post.and_then(|(post, _)| posts.iter().position(|there| *there == post)).unwrap_or(0);
        posts.into_iter().skip(from.saturating_sub(1)).take(FIRST + 1).collect::<HashSet<Id>>()
    });

    // The newest page, or the one after what is there.
    let load = use_callback(move |newest: bool| {
        if *loading.peek() {
            return;
        }
        loading.set(true);
        spawn(async move {
            let before = if newest { None } else { kept.peek().as_ref().and_then(|kept| kept.posts.last().map(|post| post.n)) };
            let answer = match app.now() {
                Some(client) => client.get(Query::Feed { feed, before, files }).await,
                None => Err(Code::HomeOffline),
            };
            match answer {
                Ok(Answer::Feed { posts, more, at, files }) => {
                    addresses.take(files);
                    let posts: Vec<Rc<Post>> = posts.into_iter().map(Rc::new).collect();
                    let old = social.kept(which);
                    if before.is_none() {
                        if old.is_none() {
                            drawn.set(posts.iter().take(FIRST).map(|post| post.id).collect());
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
                Err(code) => failed.set(Some(code)),
            }
            loading.set(false);
        });
    });
    // Also once there is a connection again.
    use_effect(move || {
        if (app.status)() == Status::Online && failed.peek().is_some() {
            failed.set(None);
        }
    });
    let missing = use_memo(move || kept.read().is_none());
    use_effect(move || {
        if (app.status)() == Status::Online && missing() && failed().is_none() {
            load.call(true);
        }
    });
    use_effect(move || {
        let drawn = drawn.read();
        let near = kept.read().as_ref().is_some_and(|kept| kept.more && kept.posts.iter().rev().take(AHEAD).any(|post| drawn.contains(&post.id)));
        if near && !loading() && failed().is_none() && (app.status)() == Status::Online {
            load.call(false);
        }
    });

    // The server is told which feed is on the screen, and tells of newer posts. Not of pictures alone.
    let mut watching = social.watching;
    let mut told = use_hook(|| CopyValue::new(0_u64));
    let since = use_memo(move || kept.read().as_ref().map(|kept| kept.at));
    use_effect(move || {
        if let (Some(at), Some(handle), false) = (since(), app.client.read().as_ref(), files) {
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
        let Feed::Space(space) = feed else { return };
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
    let there = |action: &Action| matches!(action, Action::PostCreate { post, .. } if kept.read().as_ref().is_some_and(|kept| kept.posts.iter().any(|there| there.id == *post)));
    let unsent: Vec<Pending> = queue.waiting.iter().chain(&queue.going).filter(|pending| will_be_in(feed, &pending.action, me) && !there(&pending.action)).rev().cloned().collect();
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
            div { id: "{id}", class: "feed", tabindex: "0", role: "region", "aria-label": "{label}",
                div { class: "column",
                    {children}
                    for pending in unsent {
                        Unsent { key: "{pending.seq}", pending }
                    }
                    match kept() {
                        Some(kept) => rsx! {
                            if kept.posts.is_empty() {
                                p { class: "nothing quiet", "{empty}" }
                            }
                            for post in kept.posts.iter().cloned() {
                                Slot { key: "{post.id}", post, drawn }
                            }
                            div { class: "end",
                                if let Some(code) = failed() {
                                    p { class: "wrong", "{words::why(code)}" }
                                    button { class: "wide", r#type: "button", onclick: move |_| load.call(kept.posts.is_empty()), "Try again" }
                                } else if kept.more {
                                    p { class: "quiet", role: "status", if online { "Loading more…" } else { "More shows once you're back online." } }
                                }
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
                                    p { class: "quiet", role: "status", "You're offline. Feeds aren't kept on this device, so this one shows once you're back." }
                                }
                            }
                        },
                    }
                }
            }
            if fresh() > 0 {
                button { class: "fresh", r#type: "button", onclick: newer,
                    Icon { name: "up" }
                    if fresh() == 1 { "1 new post" } else if fresh() >= 100 { "100+ new posts" } else { "{fresh} new posts" }
                }
            }
        }
    }
}

/// A post's place in a feed. It is only drawn while it is near the screen.
#[component]
fn Slot(post: Rc<Post>, drawn: Signal<HashSet<Id>>) -> Element {
    let id = post.id;
    let on = use_memo(move || drawn.read().contains(&id));
    rsx! {
        div { class: "slot", "data-post": "{id}",
            if on() {
                Card { post }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use purrlor_core::protocol::{Audience, Person};

    use super::*;

    fn kept(numbers: &[i64], ids: &[Id]) -> Kept {
        let by = Person { account: Id::new(), name: "@a:x".into(), display: String::new(), avatar: None };
        let posts = numbers.iter().map(|&n| Rc::new(Post { id: ids[n as usize], n, at: 0, by: by.clone(), audience: Audience::Public, text: String::new(), edited: false, files: vec![], embeds: vec![], mentions: vec![], likes: 0, comments: 0, reposts: 0, liked: false, reposted: None, repost: false, original: None })).collect();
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
