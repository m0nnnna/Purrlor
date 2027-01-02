//! A post, as feeds and its own page show it.
use std::rc::Rc;

use dioxus::prelude::*;
use purrlor_core::{Pending, Status, now, protocol::{Action, Answer, Audience, Id, MAX_TEXT, Mentions, Nsfw, Permission, Post, Query, Remark, Reported, Shows}};
use serde_json::json;

use crate::{
    chat::Text, people::FollowButton, embeds::Embeds, files::{Files, Picture}, host, mentions::Marks, page, social::{Face, FollowSpace, To, Who, allowed, answered_in, audience_name, audiences, home, is_bare, profile_of, repost_to, use_social, visiting, who_sees, with_waiting},
    state::{App, Ask, At, Open, use_app}, ui::{Dialog, Icon, Spinner}, video::{InPost, Player, views}, words, write::{Compose, Edit}, nsfw::{self, Plate, Tag, use_covers},
};

/// What a text mentions, to draw its words by. There are no roles outside a channel.
pub fn marks(app: App, mentions: &[String]) -> Option<Rc<Marks>> {
    let me = app.account()?.name;
    (!mentions.is_empty()).then(|| Rc::new(Marks { mentions: Mentions { people: mentions.to_vec(), ..Mentions::default() }, roles: vec![], called: mentions.iter().map(|name| (name.clone(), app.called(name))).collect(), me, mine: vec![] }))
}

/// A button that opens a short list of others. It closes when one is chosen, on Escape, and on a press beside it.
#[component]
pub fn Menu(label: String, icon: &'static str, #[props(default)] count: i64, #[props(default)] pressed: bool, children: Element) -> Element {
    let mut open = use_signal(|| false);
    let id = use_hook(|| format!("menu-{}", Id::new()));
    use_effect({
        let id = id.clone();
        move || {
            if open() {
                page::call("enter", &[json!(format!("{id}-list"))]);
            }
        }
    });
    rsx! {
        span { id: "{id}", class: "menu-at",
            onkeydown: {
                let id = id.clone();
                move |event: KeyboardEvent| {
                    if open() && event.key() == Key::Escape {
                        event.stop_propagation();
                        open.set(false);
                        page::call("enter", &[json!(id)]);
                    }
                }
            },
            button { class: "act", r#type: "button", title: "{label}", "aria-label": if count > 0 { "{label}, {count}" } else { "{label}" }, "aria-expanded": if open() { "true" } else { "false" }, "data-on": if pressed { "true" }, onclick: move |_| open.toggle(),
                Icon { name: icon }
                if count > 0 {
                    span { "{count}" }
                }
            }
            if open() {
                span { class: "away", onclick: move |_| open.set(false) }
                div { id: "{id}-list", class: "menu", role: "group", "aria-label": "{label}", onclick: move |_| open.set(false), {children} }
            }
        }
    }
}

/// Something about a post that was refused, with what can be done about it.
#[component]
pub fn Refused(pending: Pending, what: String) -> Element {
    let app = use_app();
    let Some(code) = pending.failed else { return rsx! {} };
    let seq = pending.seq;
    rsx! {
        p { class: "failed", role: "alert", Icon { name: "warn" } "{what} {words::why(code)}"
            button { class: "link", r#type: "button", onclick: move |_| drop(app.now().map(|client| client.retry(seq))), "Try again" }
            button { class: "link", r#type: "button", onclick: move |_| drop(app.now().map(|client| client.drop_unsent(seq))), "Discard" }
        }
    }
}

/// A post, with what waits to be sent about it. `full` is on its own page.
#[component]
pub fn Card(post: Rc<Post>, #[props(default)] full: bool) -> Element {
    let app = use_app();
    let social = use_social();
    let waiting = (social.queue)();
    let refused: Vec<Pending> = waiting.waiting.iter().filter(|pending| {
        pending.failed.is_some() && crate::social::about(&pending.action) == Some(post.id)
            && matches!(pending.action, Action::PostEdit { .. } | Action::PostWarning { .. } | Action::PostAudience { .. } | Action::PostDelete { .. } | Action::PostUnembed { .. } | Action::PostHide { .. } | Action::NsfwMark { about: Reported::Post { .. }, .. })
    }).cloned().collect();
    let visiting = visiting();
    let Some(post) = with_waiting(&post, &waiting.waiting) else { return rsx! {} };
    let mine = !visiting && app.account().is_some_and(|account| account.id == post.by.account);
    let unseen = if visiting { "Something was shared that isn’t public. Sign in to see it." } else { "What it shared isn't there any more, or isn't for you." };
    let id = post.id;
    let notes = rsx! {
        for pending in refused {
            Refused { key: "{pending.seq}", what: if matches!(pending.action, Action::PostDelete { .. }) { "Not deleted." } else { "Your change wasn't saved." }, pending }
        }
    };
    // A repost without a word of its own: the post it shows is what one reads and answers.
    if is_bare(&post) {
        let by = post.by.clone();
        return rsx! {
            article { class: "post", "aria-label": "Repost by {crate::social::called(&by)}",
                p { class: "reposted",
                    Icon { name: "repost" }
                    To { at: profile_of(app, &by), "{crate::social::called(&by)} @{crate::social::handle(&by.name, &home(app))}" }
                    " reposted"
                }
                if let Some(original) = post.original.clone() {
                    Body { key: "{original.id}", post: Rc::<Post>::from(original), full }
                } else if let Some(remark) = post.remark.clone() {
                    Remarked { key: "{remark.comment.id}", remark: Rc::<Remark>::from(remark), alone: true }
                } else {
                    p { class: "gone", "{unseen}" }
                    if mine {
                        button { class: "link", r#type: "button", onclick: move |_| social.act(app, Action::PostDelete { post: id }), "Take back your repost" }
                    }
                }
                {notes}
            }
        };
    }
    rsx! {
        article { class: "post", "aria-label": "Post by {crate::social::called(&post.by)}",
            Body { key: "{post.id}", post: post.clone(), full }
            {notes}
        }
    }
}

/// Who wrote it, when and for whom.
#[component]
fn Head(post: Rc<Post>, #[props(default)] follow: bool) -> Element {
    let app = use_app();
    let own = app.account().is_some_and(|account| account.id == post.by.account);
    let at = At::Post(post.id);
    rsx! {
        header { class: if follow { "with-follow" },
            To { at: profile_of(app, &post.by), hidden: true, Face { person: post.by.clone() } }
            div {
                Who { person: post.by.clone() }
                p { class: "about",
                    To { at, class: "when", time { "{words::moment(post.at, now())}" } }
                    span { "{who_sees(app, &post)}" }
                    if post.edited {
                        span { "edited" }
                    }
                    Tag { id: post.id, marked: post.nsfw, own, warned: !post.warning.is_empty() && !post.nsfw_forced }
                }
            }
            if follow {
                FollowButton { key: "{post.by.account}", person: post.by.clone() }
            }
        }
    }
}

/// The first picture of a post, or its video, in a grid. It opens the post.
#[component]
pub fn Pictured(post: Rc<Post>) -> Element {
    let app = use_app();
    let waiting = (use_social().queue)();
    let Some(post) = with_waiting(&post, &waiting.waiting) else { return rsx! {} };
    let Some(file) = post.files.first().cloned() else { return rsx! {} };
    let covered = use_covers().over(post.id, post.nsfw, app.account().is_some_and(|account| account.id == post.by.account)) || file.spoiler;
    let words = if post.warning.is_empty() { purrlor_core::protocol::text::plain_post(&post.text).chars().take(120).collect::<String>() } else { format!("Content warning: {}", post.warning) };
    let more = post.files.len() - 1;
    let still = post.video.as_ref().map(|video| video.thumbnail.clone()).or((file.shown_as() == Shows::Picture).then(|| file.clone()));
    rsx! {
        To { at: At::Post(post.id), class: "pictured", label: if words.is_empty() { format!("A post by {}", crate::social::called(&post.by)) } else { words.clone() },
            if covered {
                span { class: "no-cover", Icon { name: "eye-off" } if !post.warning.is_empty() { b { class: "words", "{post.warning}" } } }
            } else if let Some(still) = still {
                Picture { key: "{still.media}", file: still, wide: 320, high: 320 }
            } else {
                Moving { key: "{file.media}", file: file.clone() }
            }
            if !covered && file.shown_as() == Shows::Video {
                i { class: "plays", Icon { name: "play" } }
            }
            if more > 0 {
                b { class: "more", "+{more}" }
            }
        }
    }
}

/// The first moment of a video that has no picture of its own.
#[component]
fn Moving(file: purrlor_core::protocol::File) -> Element {
    let src = crate::files::use_src(file.media.clone());
    rsx! {
        if let Some(src) = src() {
            video { src: "{src}#t=0.1", muted: true, preload: "metadata", "playsinline": "true", tabindex: "-1", "aria-hidden": "true" }
        }
    }
}

/// How a post has been taken, for someone who can only read it.
#[component]
fn Counts(id: Id, likes: i64, comments: i64, reposts: i64) -> Element {
    let app = use_app();
    rsx! {
        footer {
            span { class: "act", title: "Likes", Icon { name: "heart" } span { "{likes}" } }
            span { class: "act", title: "Comments", Icon { name: "comment" } span { "{comments}" } }
            span { class: "act", title: "Reposts", Icon { name: "repost" } span { "{reposts}" } }
            button { class: "link", r#type: "button", onclick: move |_| { page::call("copy", &[json!(format!("{}{}", host::origin(), At::Post(id).path()))]); app.say("Copied."); }, "Copy the link" }
        }
    }
}

#[component]
fn Body(post: Rc<Post>, full: bool) -> Element {
    let app = use_app();
    let social = use_social();
    let visiting = visiting();
    let mut editing = use_signal(|| false);
    let id = post.id;
    let mine = app.account().is_some_and(|account| account.id == post.by.account);
    let space = matches!(post.audience, Audience::Space(_));
    let addresses = use_context::<crate::files::Addresses>();
    let may_edit = mine && allowed(app, answered_in(&post), Permission::PostCreate);
    let covers = use_covers();
    let moderates = !visiting && nsfw::keeps_order(app, covers, &post);
    // What another server has is deleted there. Here its admin can only hide it.
    let ours = nsfw::is_ours(app, &post);
    let may_delete = mine || (moderates && (space || ours));
    let covered = covers.over(id, post.nsfw, mine);
    let (marked, for_me) = (post.nsfw, covers.is_mine(id));
    let may_mark = if marked { (moderates && (mine || space || ours || post.nsfw_forced)) || (mine && !post.nsfw_forced) } else { mine || moderates };
    let says = Nsfw::of(post.nsfw, post.nsfw_forced, post.nsfw_own);
    let mut mark = use_signal(|| false);
    let mut warning = use_signal(|| None::<String>);
    let (hidden, post_muted) = (post.hidden, post.muted);
    let may_like = post.liked || allowed(app, answered_in(&post), Permission::MessageReact);
    // Only what is for everyone anyway, or within the same Space.
    let repost_to = repost_to(app, post.audience, post.open.is_some());
    let ask = Ask { title: "Delete this post?".into(), text: "It is gone for everyone, with its comments, and can't be brought back.".into(), yes: "Delete it".into(), action: Action::PostDelete { post: id } };
    let (liked, likes, reposted) = (post.liked, post.likes, post.reposted);
    let original = post.original.clone();
    let (remark, shared) = (post.remark.clone(), post.clone());
    let follows = post.open.clone().filter(|open| app.place(open.id).is_none());
    let (again, edited) = (post.clone(), post.clone());
    rsx! {
        if let (Some(video), Some(file), true) = (post.video.as_deref(), post.files.first(), full) {
            if covered {
                Plate { id, warning: post.warning.clone() }
            } else {
                Player { key: "{file.media}", post: id, video: video.clone(), file: file.clone() }
            }
            h1 { class: "video-title", "{video.title}" }
            p { class: "quiet", "{views(video.views)} · {words::ago(post.at, now())}" }
        }
        Head { post: post.clone(), follow: full && post.video.is_some() && !mine && !visiting }
        if hidden {
            p { class: "hidden-post", Icon { name: "eye-off" } if mine { "Hidden by a moderator. Only you and they can see it." } else { "Hidden. Only whoever wrote it and the moderators can see it." } }
        }
        if !covered && !post.warning.is_empty() && !editing() {
            p { class: "quiet warned", "Content warning: {post.warning}" }
        }
        if editing() {
            Edit {
                id: "edit-{id}", text: post.text.clone(), most: MAX_TEXT, empty: !post.files.is_empty(), mark: may_mark.then_some(mark), warning: mine.then_some(warning),
                onsave: {
                    let old = post.clone();
                    move |text: String| {
                        if nsfw::lacks(app, warning.peek().as_deref()) {
                            return;
                        }
                        // Covered first, and uncovered last.
                        let changes = nsfw::recover(&old, *mark.peek(), warning.peek().as_deref());
                        changes.into_iter().for_each(|change| social.act(app, change));
                        if text != old.text {
                            social.act(app, Action::PostEdit { post: id, text, video: None });
                        }
                        editing.set(false);
                    }
                },
                oncancel: move |()| editing.set(false),
            }
        } else if !covered && !post.text.is_empty() {
            // Pressing the words opens the post, too: `page.js`.
            div { "data-opens": if !full { "" },
                Text { text: post.text.clone(), edited: false, marks: marks(app, &post.mentions), tags: true }
            }
        }
        match post.video.as_deref() {
            Some(video) if !full => rsx! { InPost { id, video: video.clone(), covered, warning: post.warning.clone() } },
            Some(_) => rsx! {},
            None if covered => rsx! { Plate { id, warning: post.warning.clone() } },
            None if !post.files.is_empty() => rsx! { Files { files: post.files.clone() } },
            None => rsx! {},
        }
        if !covered && !post.embeds.is_empty() {
            Embeds { of: id, embeds: post.embeds.clone(), onremove: mine.then(|| EventHandler::new(move |url| social.act(app, Action::PostUnembed { post: id, url }))) }
        }
        if post.repost && !covered {
            if let Some(original) = original {
                Quote { post: Rc::<Post>::from(original) }
            } else if let Some(remark) = remark {
                div { class: "quoted-post", Remarked { remark: Rc::<Remark>::from(remark) } }
            } else {
                p { class: "quoted-post gone", if visiting { "Something was shared that isn’t public. Sign in to see it." } else { "What it shared isn't there any more, or isn't for you." } }
            }
        }
        if full && likes > 0 && !visiting {
            button { class: "link liked-by", r#type: "button", onclick: move |_| app.show(Open::Likes(id, None)), if likes == 1 { "Liked by 1 person" } else { "Liked by {likes} people" } }
        }
        if visiting {
            Counts { id, likes, comments: post.comments, reposts: post.reposts }
        } else {
            footer {
                button {
                    class: "act like", r#type: "button", disabled: !may_like, "data-on": if liked { "true" },
                    title: if liked { "Take back your like" } else if follows.is_some() { "Only people who are in the Space can like it" } else { "Like" },
                    "aria-label": if likes > 0 { "Like, {likes}" } else { "Like" },
                    "aria-pressed": if liked { "true" } else { "false" },
                    onclick: move |_| social.act(app, Action::PostLike { post: id, liked: !liked }),
                    Icon { name: "heart" }
                    if likes > 0 {
                        span { "{likes}" }
                    }
                }
                if full {
                    span { class: "act", title: "Comments", Icon { name: "comment" } span { "{post.comments}" } }
                } else {
                    To {
                        at: At::Post(id), class: "act", label: if post.comments > 0 { format!("Comments, {}", post.comments) } else { "Comments".into() },
                        onclick: move |()| { let mut answer = social.answer; answer.set(true); },
                        Icon { name: "comment" }
                        if post.comments > 0 {
                            span { "{post.comments}" }
                        }
                    }
                }
                if let Some(audience) = repost_to {
                    Menu { label: "Repost", icon: "repost", count: post.reposts, pressed: reposted.is_some(),
                        if let Some(repost) = reposted {
                            button { r#type: "button", onclick: move |_| social.act(app, Action::PostDelete { post: repost }), "Take back your repost" }
                        } else {
                            button { r#type: "button", onclick: move |_| social.act(app, Action::PostCreate { post: Id::new(), audience, text: String::new(), files: vec![], repost: Some(id), video: None, nsfw: false, warning: String::new() }), "Repost now" }
                        }
                        button { r#type: "button", onclick: move |_| app.show(Open::Repost(shared.clone())), "Repost with your words" }
                    }
                } else if post.reposts > 0 {
                    span { class: "act", title: "Reposts", Icon { name: "repost" } span { "{post.reposts}" } }
                }
                Menu { label: "More", icon: "more",
                    if likes > 0 {
                        button { r#type: "button", onclick: move |_| app.show(Open::Likes(id, None)), "See who likes it" }
                    }
                    button { r#type: "button", onclick: move |_| { page::call("copy", &[json!(format!("{}{}", host::origin(), At::Post(id).path()))]); app.say("Copied."); }, "Copy the link" }
                    if let Some(space) = follows.as_deref() {
                        FollowSpace { space: space.clone(), server: post.by.name.split_once(':').map(|(_, server)| server.to_owned()), named: true }
                    }
                    if may_edit {
                        button {
                            r#type: "button",
                            onclick: move |_| if edited.video.is_some() { app.show(Open::EditVideo(edited.clone())) } else { let (marked, warned) = nsfw::cover_of(&edited); mark.set(marked); warning.set(warned); editing.set(true) },
                            "Edit"
                        }
                    }
                    if mine {
                        button { r#type: "button", onclick: move |_| app.show(Open::Audience(again.clone())), "Change who sees it" }
                        if !is_bare(&post) {
                            button { r#type: "button",
                                onclick: {
                                    let post = post.clone();
                                    move |_| {
                                        let post = post.clone();
                                        spawn(async move { social.pin(app, addresses, &post, !post.pinned).await });
                                    }
                                },
                                if post.pinned { "Take off the top of your profile" } else { "Pin to your profile" }
                            }
                        }
                    }
                    if may_mark {
                        button { r#type: "button", onclick: move |_| { covers.close(id); social.act(app, Action::NsfwMark { about: Reported::Post { post: id }, nsfw: !marked }); }, {nsfw::mark_name(says, mine)} }
                    }
                    if moderates && nsfw::may_insist(says, mine) {
                        button { r#type: "button", onclick: move |_| social.act(app, Action::NsfwMark { about: Reported::Post { post: id }, nsfw: true }), {nsfw::INSIST} }
                    }
                    if for_me || !(mine || moderates || marked) {
                        button { r#type: "button", onclick: move |_| { covers.close(id); app.act(Action::NsfwMine { id, nsfw: !for_me }); }, if for_me { "Not NSFW for me" } else { "Mark as NSFW for me" } }
                    }
                    if moderates && !mine {
                        button { r#type: "button", onclick: move |_| social.act(app, Action::PostHide { post: id, hidden: !hidden }), if hidden { "Show it to everyone again" } else { "Hide from everyone" } }
                    }
                    button { r#type: "button", onclick: move |_| social.act(app, Action::PostMute { post: id, muted: !post_muted }), if post_muted { "Unmute its notifications" } else { "Mute its notifications" } }
                    if !mine {
                        button { r#type: "button", onclick: { let who = format!("a post by {}", crate::social::called(&post.by)); move |_| app.show(Open::Report(Reported::Post { post: id }, who.clone(), None)) }, "Report" }
                    }
                    if may_delete {
                        button { class: "danger", r#type: "button", onclick: move |_| app.show(Open::Ask(ask.clone())), "Delete" }
                    }
                }
            }
        }
    }
}

/// The post another one reposts with words of its own.
#[component]
fn Quote(post: Rc<Post>) -> Element {
    let app = use_app();
    let own = app.account().is_some_and(|account| account.id == post.by.account);
    let covered = use_covers().over(post.id, post.nsfw, own);
    rsx! {
        div { class: "quoted-post",
            Head { post: post.clone() }
            if !covered && !post.text.is_empty() {
                Text { text: post.text.clone(), edited: false, marks: marks(app, &post.mentions), tags: true }
            }
            match post.video.as_deref() {
                Some(video) => rsx! { InPost { id: post.id, video: video.clone(), covered, warning: post.warning.clone() } },
                None if covered => rsx! { Plate { id: post.id, warning: post.warning.clone() } },
                None if !post.files.is_empty() => rsx! { Files { files: post.files.clone() } },
                None => rsx! {},
            }
            if !covered && !post.embeds.is_empty() {
                Embeds { of: post.id, embeds: post.embeds.clone() }
            }
            if post.repost {
                To { at: At::Post(post.id), class: "link", if post.remark.is_some() { "It shows a comment" } else { "It reposts another post" } }
            }
        }
    }
}

/// A comment that a post shows. `alone` the post has nothing else, and it can be liked and passed on from there.
#[component]
fn Remarked(remark: Rc<Remark>, #[props(default)] alone: bool) -> Element {
    let app = use_app();
    let social = use_social();
    let Remark { post, to, comment, .. } = &*remark;
    let (post, id, liked, likes) = (*post, comment.id, comment.liked, comment.likes);
    let own = app.account().is_some_and(|account| account.id == comment.by.account);
    let covered = use_covers().over(id, comment.nsfw, own);
    rsx! {
        header {
            To { at: profile_of(app, &comment.by), hidden: true, Face { person: comment.by.clone() } }
            div {
                Who { person: comment.by.clone() }
                p { class: "about",
                    To { at: At::Post(post), class: "when", time { "{words::moment(comment.at, now())}" } }
                    To { at: At::Post(post), "Comment on a post by {crate::social::called(to)}" }
                    if comment.edited {
                        span { "edited" }
                    }
                    Tag { id, marked: comment.nsfw, own }
                }
            }
        }
        if covered {
            Plate { id }
        } else {
            if !comment.text.is_empty() {
                Text { text: comment.text.clone(), edited: false, marks: marks(app, &comment.mentions), tags: true }
            }
            if !comment.files.is_empty() {
                Files { files: comment.files.clone() }
            }
        }
        if alone {
            footer {
                button { class: "act like", r#type: "button", "data-on": if liked { "true" }, "aria-pressed": if liked { "true" } else { "false" },
                    title: if liked { "Take back your like" } else { "Like" }, "aria-label": if likes > 0 { "Like, {likes}" } else { "Like" },
                    onclick: move |_| social.act(app, Action::CommentLike { post, comment: id, liked: !liked }),
                    Icon { name: "heart" }
                    if likes > 0 {
                        span { "{likes}" }
                    }
                }
                Share { remark: remark.clone() }
            }
        }
    }
}

/// Reposting a comment, with one's own words or without, and taking that back.
#[component]
pub fn Share(remark: Rc<Remark>) -> Element {
    let app = use_app();
    let social = use_social();
    let (of, comment, reposts) = (remark.post, remark.comment.id, remark.comment.reposts);
    let Some(audience) = repost_to(app, remark.audience, remark.open) else {
        return if reposts > 0 { rsx! { span { class: "act", title: "Reposts", Icon { name: "repost" } span { "{reposts}" } } } } else { rsx! {} };
    };
    rsx! {
        Menu { label: "Repost the comment", icon: "repost", count: reposts, pressed: remark.comment.reposted.is_some(),
            if let Some(repost) = remark.comment.reposted {
                button { r#type: "button", onclick: move |_| social.act(app, Action::PostDelete { post: repost }), "Take back your repost" }
            } else {
                button { r#type: "button", onclick: move |_| social.act(app, Action::CommentRepost { post: Id::new(), of, comment, audience, text: String::new(), files: vec![], nsfw: false, warning: String::new() }), "Repost now" }
            }
            button { r#type: "button", onclick: move |_| app.show(Open::Quote(remark.clone())), "Repost with your words" }
        }
    }
}

/// A new post of one's own that the server doesn't have yet.
#[component]
pub fn Unsent(pending: Pending) -> Element {
    let app = use_app();
    let (audience, text, files, repost, video, warning) = match pending.action.clone() {
        Action::PostCreate { audience, text, files, repost, video, warning, .. } => (audience, text, files, repost.is_some(), video, warning),
        Action::CommentRepost { audience, text, files, warning, .. } => (audience, text, files, true, None, warning),
        _ => return rsx! {},
    };
    // A repost without a word shows on the post it reposts.
    if pending.failed.is_none() && text.is_empty() && files.is_empty() {
        return rsx! {};
    }
    let refused = pending.failed.is_some();
    rsx! {
        article { class: "post unsent", "aria-label": "Your post that isn't sent yet", "data-failed": if refused { "true" },
            p { class: "about", span { "{audience_name(app, audience)}" } if repost { span { "with a repost" } } }
            if !warning.is_empty() {
                p { class: "quiet warned", "Content warning: {warning}" }
            }
            if let Some(video) = &video {
                b { "{video.title}" }
            }
            if !text.is_empty() {
                Text { text: text.clone(), edited: false, marks: None, tags: true }
            }
            if !files.is_empty() && video.is_none() {
                Files { files }
            }
            if refused {
                Refused { what: if text.is_empty() && repost { "Not reposted." } else { "Not posted." }, pending }
            } else {
                p { class: "quiet", role: "status", if (app.status)() == Status::Online { "Sending…" } else { "Waiting. It is sent when you're back." } }
            }
        }
    }
}

/// Reposting with words of one's own.
#[component]
pub fn RepostWindow(post: Rc<Post>) -> Element {
    let app = use_app();
    rsx! {
        Dialog { title: "Repost with your words", onclose: move |()| app.close(),
            div { class: "body social-window",
                Compose { repost: post.clone(), onsent: move |()| app.close() }
                Quote { post }
            }
        }
    }
}

/// The same with a comment.
#[component]
pub fn QuoteWindow(remark: Rc<Remark>) -> Element {
    let app = use_app();
    rsx! {
        Dialog { title: "Repost with your words", onclose: move |()| app.close(),
            div { class: "body social-window",
                Compose { remark: remark.clone(), onsent: move |()| app.close() }
                div { class: "quoted-post", Remarked { remark } }
            }
        }
    }
}

/// Changing who a post is for.
#[component]
pub fn AudienceWindow(post: Rc<Post>) -> Element {
    let app = use_app();
    let (id, now, comments, me) = (post.id, post.audience, post.comments, post.by.account);
    let (original, remark) = (post.original.clone(), post.remark.clone());
    // Whether anyone else has commented: then it can only go to fewer people.
    let others = use_resource(move || async move {
        if comments == 0 {
            return Some(false);
        }
        match app.now()?.get(Query::Post { post: id }).await {
            Ok(Answer::Post { comments, more, .. }) => Some(more || comments.iter().any(|comment| comment.by.account != me)),
            _ => None,
        }
    });
    let repost = post.repost;
    let social = use_social();
    // Like any other change, it shows at once, and on the post if it can't be done.
    let choose = move |new: Audience| {
        if new != now {
            social.act(app, Action::PostAudience { post: id, audience: new });
        }
        app.close();
    };
    rsx! {
        Dialog { title: "Who sees it", onclose: move |()| app.close(),
            div { class: "body",
                match others() {
                    None => rsx! { Spinner {} },
                    Some(None) => rsx! { p { class: "wrong", "The server can't be reached, so this can't be changed now." } },
                    Some(Some(others)) => rsx! {
                        if others {
                            p { class: "quiet", "Others have commented, so it can only go to fewer people." }
                        }
                        div { class: "choices audience",
                            for to in audiences(app).into_iter().filter(|to| (!others || now.may_become(*to)) && (!repost || *to == Audience::OnlyMe || original.as_ref().is_some_and(|original| original.may_go_to(*to)) || remark.as_ref().is_some_and(|remark| to.may_repost_open(remark.audience, remark.open)))) {
                                button { key: "{to}", class: "wide", r#type: "button", "aria-pressed": if to == now { "true" } else { "false" }, onclick: move |_| choose(to), "{audience_name(app, to)}" }
                            }
                        }
                        p { class: "quiet", "Anyone can follow you without asking, so “Followers” isn't private." }
                    },
                }
            }
        }
    }
}
