//! One post on a page of its own, with its comments.
use dioxus::prelude::*;
use purrlor_core::{Pending, Status, now, protocol::{Action, Answer, Audience, Code, Comment, Id, MAX_COMMENT, Nsfw, Permission, Query, Reported}};
use serde_json::json;

use crate::{
    card::{Card, Menu, Refused, marks}, chat::Text, nsfw::{self, Plate, Tag}, files::{self, Files}, page, social::{answered_in, like, Thread, Face, To, Who, about, allowed, profile_of, timed_out, use_social, with_waiting}, system,
    state::{Ask, Open, use_app}, ui::Icon, video::MoreFrom, words, write::{Edit, Writer},
};

#[component]
pub fn PostPage(id: Id) -> Element {
    let app = use_app();
    let social = use_social();
    let addresses = use_context::<files::Addresses>();
    // Whether the server has said how it is.
    let told = use_memo(move || social.thread.read().as_ref().is_some_and(|thread| thread.post.id == id));
    // Without a connection it is as a feed has it, and stays so until the server has answered.
    let begun = use_hook(|| *app.status.peek() != Status::Online);
    let thread = use_memo(move || {
        let there = social.thread.read().clone().filter(|thread| thread.post.id == id);
        let kept = || if begun || (app.status)() != Status::Online { social.find(id) } else { None };
        there.or_else(|| kept().map(|post| Thread { post, comments: vec![], more: false }))
    });
    let mut failed = use_signal(|| None::<Code>);
    let mut loading = use_signal(|| false);
    let mut replying = use_signal(|| None::<(Id, String)>);
    let load = use_callback(move |()| {
        spawn(async move {
            failed.set(social.ask(app, addresses, id, true).await.err());
        });
    });
    // As it is now, each time it is opened and each time the connection comes back.
    use_effect(move || {
        if (app.status)() == Status::Online {
            load.call(());
        }
    });
    let loaded = use_memo(move || thread.read().is_some());
    // It was here and isn't any more: they deleted it, or found it gone.
    let mut had = use_signal(|| false);
    use_effect(move || {
        if told() {
            had.set(true);
        }
    });
    // The cursor goes to the comment box if that is what was asked for.
    use_effect(move || {
        let mut answer = social.answer;
        if loaded() && *answer.peek() {
            answer.set(false);
            page::call("focus", &[json!(format!("comment-{id}-text"))]);
        }
    });
    // Seen, so what the system said about it can go.
    use_effect(move || {
        if (app.looking)() && loaded() {
            system::close(&[format!("post-{id}"), format!("likes-{id}")]);
        }
    });

    let earlier = move |_| async move {
        let Some(before) = thread.peek().as_ref().and_then(|thread| thread.comments.first().map(|comment| comment.n)) else { return };
        loading.set(true);
        let answer = match app.now() {
            Some(client) => client.get(Query::Comments { post: id, before }).await,
            None => Err(Code::HomeOffline),
        };
        match answer {
            Ok(Answer::Comments { comments, more, files }) => {
                addresses.take(files);
                let mut thread_now = social.thread;
                if let Some(thread) = thread_now.write().as_mut().filter(|thread| thread.post.id == id) {
                    let had = std::mem::take(&mut thread.comments);
                    thread.comments = comments.into_iter().filter(|new| !had.iter().any(|there| there.id == new.id)).collect();
                    thread.comments.extend(had);
                    thread.more = more;
                }
            }
            Ok(_) => app.say_bad(words::why(Code::Unknown)),
            Err(code) => app.say_bad(words::why(code)),
        }
        loading.set(false);
    };

    let online = (app.status)() == Status::Online;
    let queue = (social.queue)();
    // One they are deleting is gone already.
    let Some(thread) = thread().filter(|thread| with_waiting(&thread.post, &queue.waiting).is_some()) else {
        return rsx! {
            div { class: "feed", tabindex: "0", div { class: "column",
                div { class: "end",
                    if had() || failed() == Some(Code::NotFound) {
                        p { class: "nothing quiet", "This post isn't there any more, or isn't for you." }
                    } else if let Some(code) = failed() {
                        p { class: "wrong", "{words::why(code)}" }
                        button { class: "wide", r#type: "button", onclick: move |_| load.call(()), "Try again" }
                    } else if online {
                        p { class: "quiet", role: "status", "Loading…" }
                    } else {
                        p { class: "quiet", role: "status", "You're offline, and this post isn't kept on this device. It shows once you're back." }
                    }
                }
            } }
        };
    };

    let post = thread.post.clone();
    let audience = answered_in(&post);
    let waiting: Vec<&Pending> = queue.waiting.iter().filter(|pending| about(&pending.action) == Some(id)).collect();
    // The server's own comments, as they are about to be, then the ones it doesn't have yet.
    let mut comments = thread.comments.clone();
    for pending in waiting.iter().filter(|pending| pending.failed.is_none()) {
        match &pending.action {
            Action::CommentDelete { comment, .. } => comments.retain(|there| there.id != *comment),
            Action::CommentEdit { comment, text, .. } => comments.iter_mut().filter(|there| there.id == *comment).for_each(|there| (there.text, there.edited) = (text.clone(), true)),
            Action::CommentLike { comment, liked, .. } => comments.iter_mut().filter(|there| there.id == *comment).for_each(|there| like(there, *liked)),
            Action::NsfwMark { about: Reported::Comment { comment, .. }, nsfw } => comments.iter_mut().filter(|there| there.id == *comment).for_each(|there| (there.nsfw, there.nsfw_forced) = (*nsfw || there.nsfw_own, *nsfw && there.nsfw_forced)),
            _ => {}
        }
    }
    let new: Vec<Pending> = waiting.iter().copied().chain(queue.going.iter().filter(|pending| about(&pending.action) == Some(id)))
        .filter(|pending| matches!(&pending.action, Action::CommentCreate { comment, .. } if !comments.iter().any(|there| there.id == *comment))).cloned().collect();
    let refused = |comment: Id| waiting.iter().find(|pending| pending.failed.is_some() && matches!(pending.action, Action::CommentEdit { comment: of, .. } | Action::CommentDelete { comment: of, .. } | Action::NsfwMark { about: Reported::Comment { comment: of, .. }, .. } if of == comment)).map(|pending| (*pending).clone());
    let covers = nsfw::use_covers();
    let may = allowed(app, audience, Permission::MessageSend);
    let outside = post.space().is_some_and(|space| app.place(space).is_none());
    let me = app.account().map(|account| account.id);
    // The post's writer may delete any comment, and so may whoever keeps order in its Space.
    let moderates = me == Some(post.by.account) || (nsfw::keeps_order(app, covers, &post) && (matches!(audience, Audience::Space(_)) || nsfw::is_ours(app, &post)));
    let target = replying().map(|(comment, _)| comment);
    let video = post.video.is_some().then(|| post.by.clone());
    let watching = video.is_some();
    rsx! {
        div { class: "feed", tabindex: "0", role: "region", "aria-label": if watching { "The video and its comments" } else { "The post and its comments" },
            div { class: if watching { "column watching" } else { "column" },
                Card { key: "{id}", post, full: true }
                section { class: "comments", "aria-label": "Comments",
                    if thread.more {
                        button { class: "link", r#type: "button", disabled: loading() || !online, onclick: earlier, "Earlier comments" }
                    }
                    if thread.comments.is_empty() && new.is_empty() {
                        if let Some(code) = failed().filter(|_| online && !told()) {
                            p { class: "wrong", "{words::why(code)}" }
                            button { class: "wide", r#type: "button", onclick: move |_| load.call(()), "Try again" }
                        } else {
                            p { class: "quiet", if told() || thread.post.comments == 0 { "No comments yet." } else if online { "Loading…" } else { "The comments show once you're back online." } }
                        }
                    }
                    ul {
                        for comment in comments {
                            CommentRow {
                                key: "{comment.id}", post: id, react: comment.liked || allowed(app, audience, Permission::MessageReact), refused: refused(comment.id), mine: me == Some(comment.by.account), may, moderates, delete: moderates || me == Some(comment.by.account),
                                comment,
                                onreply: move |to| {
                                    replying.set(Some(to));
                                    page::call("focus", &[json!(format!("comment-{id}-text"))]);
                                },
                            }
                        }
                        for pending in new {
                            UnsentComment { key: "{pending.seq}", pending }
                        }
                    }
                    if let Some(until) = timed_out(app, audience) {
                        p { class: "quiet closed", "{until}" }
                    } else if !may {
                        p { class: "quiet closed", if outside { "Only people who are in the Space can comment." } else { "You can read here, but not comment." } }
                    } else {
                        Writer {
                            key: "{id}", id: "comment-{id}", draft: "draft comment {id}", label: "Write a comment", most: MAX_COMMENT, attach: allowed(app, audience, Permission::MessageFiles),
                            space: match audience { Audience::Space(space) => Some(space), _ => None }, enter: true, button: "Send",
                            onsend: move |(text, files)| {
                                let reply = replying.peek().as_ref().map(|(comment, _)| *comment);
                                social.act(app, Action::CommentCreate { post: id, comment: Id::new(), text, reply, files });
                                replying.set(None);
                                true
                            },
                            if let (Some(_), Some((_, name))) = (target, replying()) {
                                span { class: "replying",
                                    "Answering {name}"
                                    button { class: "plain", r#type: "button", "aria-label": "Don't answer", onclick: move |_| replying.set(None), Icon { name: "close" } }
                                }
                            }
                        }
                    }
                }
                if let Some(person) = video {
                    MoreFrom { key: "{id}", person, but: id }
                }
            }
        }
    }
}

#[component]
fn CommentRow(post: Id, comment: Comment, react: bool, refused: Option<Pending>, mine: bool, may: bool, moderates: bool, delete: bool, onreply: EventHandler<(Id, String)>) -> Element {
    let app = use_app();
    let social = use_social();
    let mut editing = use_signal(|| false);
    let mut mark = use_signal(|| false);
    let covers = nsfw::use_covers();
    let id = comment.id;
    let (liked, likes) = (comment.liked, comment.likes);
    let covered = covers.over(id, comment.nsfw, mine);
    let (marked, for_me) = (comment.nsfw, covers.is_mine(id));
    let may_mark = moderates || (mine && !comment.nsfw_forced);
    let says = Nsfw::of(comment.nsfw, comment.nsfw_forced, comment.nsfw_own);
    let about = Reported::Comment { post, comment: id };
    let by = comment.by.clone();
    let name = crate::social::called(&by);
    let ask = Ask { title: "Delete this comment?".into(), text: "It is gone for everyone and can't be brought back.".into(), yes: "Delete it".into(), action: Action::CommentDelete { post, comment: id } };
    let heart = if likes > 0 { format!("Like the comment of {name}, {likes}") } else { format!("Like the comment of {name}") };
    let answered = comment.reply.as_ref().map(|reply| crate::social::called(&reply.by));
    rsx! {
        li { class: "comment", "data-comment": "{id}",
            To { at: profile_of(app, &by), hidden: true, Face { person: by.clone(), small: true } }
            div {
                if let Some(to) = answered {
                    p { class: "about", "Answering {to}" }
                }
                p { class: "by",
                    Who { person: by.clone() }
                    time { "{words::moment(comment.at, now())}" }
                    if comment.edited {
                        span { "edited" }
                    }
                    Tag { id, marked, own: mine }
                }
                if editing() {
                    Edit {
                        id: "edit-{id}", text: comment.text.clone(), most: MAX_COMMENT, empty: !comment.files.is_empty(), mark: may_mark.then_some(mark),
                        onsave: {
                            let old = comment.text.clone();
                            move |text: String| {
                                if text != old {
                                    social.act(app, Action::CommentEdit { post, comment: id, text });
                                }
                                if may_mark && *mark.peek() != marked {
                                    social.act(app, Action::NsfwMark { about, nsfw: !marked });
                                }
                                editing.set(false);
                            }
                        },
                        oncancel: move |()| editing.set(false),
                    }
                } else if covered {
                    Plate { id }
                } else if !comment.text.is_empty() {
                    Text { text: comment.text.clone(), edited: false, marks: marks(app, &comment.mentions), tags: true }
                }
                if !covered && !comment.files.is_empty() {
                    Files { files: comment.files.clone() }
                }
                if let Some(pending) = refused {
                    Refused { what: if matches!(pending.action, Action::CommentDelete { .. }) { "Not deleted." } else { "Your change wasn't saved." }, pending }
                }
            }
            div { class: "on-it",
                button { class: "act like", r#type: "button", disabled: !react, "data-on": if liked { "true" }, "aria-pressed": if liked { "true" } else { "false" },
                    title: if liked { "Take back your like" } else { "Like" }, "aria-label": "{heart}",
                    onclick: move |_| social.act(app, Action::CommentLike { post, comment: id, liked: !liked }),
                    Icon { name: "heart" }
                    if likes > 0 {
                        span { "{likes}" }
                    }
                }
                if may {
                    button { class: "link", r#type: "button", "aria-label": "Answer {name}", onclick: move |_| onreply.call((id, name.clone())), "Answer" }
                }
                Menu { label: "Comment", icon: "more",
                    if likes > 0 {
                        button { r#type: "button", onclick: move |_| app.show(Open::Likes(post, Some(id))), "See who likes it" }
                    }
                    if mine && may {
                        button { r#type: "button", onclick: move |_| { mark.set(marked); editing.set(true); }, "Edit" }
                    }
                    if may_mark {
                        button { r#type: "button", onclick: move |_| { covers.close(id); social.act(app, Action::NsfwMark { about, nsfw: !marked }); }, {nsfw::mark_name(says, mine)} }
                    }
                    if moderates && nsfw::may_insist(says, mine) {
                        button { r#type: "button", onclick: move |_| social.act(app, Action::NsfwMark { about, nsfw: true }), {nsfw::INSIST} }
                    }
                    if for_me || !(may_mark || mine || marked) {
                        button { r#type: "button", onclick: move |_| { covers.close(id); app.act(Action::NsfwMine { id, nsfw: !for_me }); }, if for_me { "Not NSFW for me" } else { "Mark as NSFW for me" } }
                    }
                    if delete {
                        button { class: "danger", r#type: "button", onclick: move |_| app.show(Open::Ask(ask.clone())), "Delete" }
                    }
                    if !mine {
                        button { r#type: "button", onclick: { let who = format!("a comment by {}", crate::social::called(&by)); move |_| app.show(Open::Report(Reported::Comment { post, comment: id }, who.clone(), None)) }, "Report" }
                    }
                }
            }
        }
    }
}

/// A comment of one's own that the server doesn't have yet.
#[component]
fn UnsentComment(pending: Pending) -> Element {
    let app = use_app();
    let Action::CommentCreate { text, files, .. } = pending.action.clone() else { return rsx! {} };
    let refused = pending.failed.is_some();
    rsx! {
        li { class: "comment unsent", "data-failed": if refused { "true" },
            span {}
            div {
                if !text.is_empty() {
                    Text { text, edited: false, marks: None, tags: true }
                }
                if !files.is_empty() {
                    Files { files }
                }
                if refused {
                    Refused { what: "Not sent.", pending }
                } else {
                    p { class: "quiet", role: "status", if (app.status)() == Status::Online { "Sending…" } else { "Waiting. It is sent when you're back." } }
                }
            }
        }
    }
}
