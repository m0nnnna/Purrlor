//! Videos of someone's own in lists on their page.
use std::{collections::HashMap, rc::Rc};

use dioxus::prelude::*;
use purrlor_core::{Status, protocol::{Answer, Feed, Id, MAX_LISTED, MAX_LISTS, PageBlock, Post, Query, VideoList}};

use crate::{builder::{Line, Parts, change}, files, order::{InOrder, Moved, Order}, state::use_app, themed::On, ui::Icon, video::Tile};

/// As many of a list show at first.
const FIRST: usize = 12;
/// As many can be asked for at once.
const AT_ONCE: usize = 20;

/// What a visitor got of someone's lists along with their page.
#[derive(Clone)]
pub struct Given(pub Rc<[Rc<Post>]>);

#[component]
pub fn Lists(lists: Vec<VideoList>) -> Element {
    let app = use_app();
    let on = use_context::<Signal<On>>();
    let addresses = use_context::<files::Addresses>();
    let mut open = use_signal(Vec::<usize>::new);
    // `None` for one that was asked for and isn't there.
    let mut known = use_signal(|| try_consume_context::<Given>().map(|given| given.0.iter().map(|post| (post.id, Some(post.clone()))).collect::<HashMap<Id, _>>()).unwrap_or_default());
    let shown = use_memo(use_reactive!(|lists| {
        let mut all: Vec<Id> = lists.iter().enumerate().flat_map(|(at, list)| list.posts.iter().take(if open.read().contains(&at) { usize::MAX } else { FIRST })).copied().collect();
        all.sort_unstable();
        all.dedup();
        all
    }));
    use_effect(move || {
        if (app.status)() != Status::Online || on.read().visiting {
            return;
        }
        let owner = on.read().owner;
        let wanted: Vec<Id> = shown.read().iter().filter(|id| !known.peek().contains_key(id)).copied().collect();
        spawn(async move {
            for some in wanted.chunks(AT_ONCE) {
                let Some(client) = app.now() else { return };
                let Ok(Answer::Feed { posts, files, .. }) = client.get(Query::Picked { account: owner, posts: some.to_vec() }).await else { return };
                addresses.take(files);
                let mut known = known.write();
                known.extend(some.iter().map(|id| (*id, None)));
                known.extend(posts.into_iter().map(|post| (post.id, Some(Rc::new(post)))));
            }
        });
    });
    let known = known.read();
    if !on.read().visiting && shown.read().iter().any(|id| !known.contains_key(id)) {
        return rsx! { p { class: "quiet", role: "status", if (app.status)() == Status::Online { "Loading…" } else { "These show once you're back online." } } };
    }
    let all: Vec<(usize, &VideoList, Vec<Rc<Post>>)> = lists.iter().enumerate().map(|(at, list)| {
        let most = if open.read().contains(&at) { usize::MAX } else { FIRST };
        (at, list, list.posts.iter().take(most).filter_map(|id| known.get(id)?.clone()).collect::<Vec<_>>())
    }).filter(|(.., posts)| !posts.is_empty()).collect();
    let several = all.len() > 1;
    rsx! {
        if all.is_empty() {
            p { class: "quiet", "No videos to show yet." }
        }
        for (at, list, posts) in all {
            section { key: "{at}", class: "video-list",
                if several || !list.title.is_empty() {
                    h4 { if list.title.is_empty() { "Videos" } else { "{list.title}" } }
                }
                div { class: "grid",
                    for post in posts {
                        Tile { key: "{post.id}", post }
                    }
                }
                if list.posts.len() > FIRST && !open.read().contains(&at) {
                    button { class: "link", r#type: "button", onclick: move |_| open.write().push(at), "Show all {list.posts.len()}" }
                }
            }
        }
    }
}

fn lists_of(parts: Parts, id: u32, work: impl FnOnce(&mut Vec<VideoList>)) {
    change(parts, id, |block| if let PageBlock::Videos { lists, .. } = block { work(lists) });
}

/// Which videos are in which list, in the order they were put there.
#[component]
pub fn EditLists(id: u32, parts: Parts, lists: Vec<VideoList>) -> Element {
    let app = use_app();
    let mine = use_resource(move || async move {
        let (client, me) = (app.now()?, app.account()?.id);
        let (mut all, mut before) = (Vec::<(Id, String)>::new(), None);
        loop {
            let Ok(Answer::Feed { posts, more, .. }) = client.get(Query::Feed { feed: Feed::Person(me), before, files: false, videos: true, mine: false }).await else { return None };
            before = posts.last().map(|post| post.n);
            all.extend(posts.into_iter().filter_map(|post| Some((post.id, post.video?.title))));
            if !more || before.is_none() || all.len() >= MAX_LISTED {
                return Some(all);
            }
        }
    });
    let count = lists.len();
    let moved = use_context::<Moved>().times(id);
    rsx! {
        p { class: "quiet", "Your videos show under “Videos” either way. A list without any is left out." }
        for (at, list) in lists.into_iter().enumerate() {
            section { key: "{moved}-{count}-{at}", class: "album", "data-drag": "list-{id}", "data-id": "0/{at}",
                div { class: "link-row",
                    Line { id: "part-{id}-list-{at}", label: "Name of the list", value: list.title, oninput: move |new| lists_of(parts, id, |lists| lists[at].title = new) }
                    if count > 1 {
                        button { class: "plain", r#type: "button", "aria-label": "Remove this list", title: "Remove this list", onclick: move |_| lists_of(parts, id, |lists| drop(lists.remove(at))), Icon { name: "close" } }
                    }
                    Order { parts, part: id, kind: "list", at: (0, at), all: vec![count], name: "list {at + 1}" }
                }
                match mine() {
                    None => rsx! { p { class: "quiet", role: "status", "Loading your videos…" } },
                    Some(None) => rsx! { p { class: "wrong", "Your videos can't be loaded now." } },
                    Some(Some(mine)) => rsx! {
                        if mine.is_empty() {
                            p { class: "quiet", "Put a video on WATCH first." }
                        }
                        InOrder { parts, part: id, kind: "video", list: at, names: list.posts.iter().map(|post| mine.iter().find(|(video, _)| video == post).map_or_else(|| "A video".to_owned(), |(_, title)| title.clone())).collect::<Vec<_>>() }
                        for (video, title) in mine {
                            label { key: "{video}", class: "check",
                                input { r#type: "checkbox", checked: list.posts.contains(&video), onchange: move |event| lists_of(parts, id, |lists| {
                                    lists[at].posts.retain(|there| *there != video);
                                    if event.checked() {
                                        lists[at].posts.push(video);
                                    }
                                }) }
                                "{title}"
                            }
                        }
                    },
                }
            }
        }
        if count < MAX_LISTS {
            button { class: "link", r#type: "button", onclick: move |_| lists_of(parts, id, |lists| lists.push(VideoList::default())), "Add a list" }
        }
    }
}
