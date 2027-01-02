//! What the screens for feeds, posts and profiles share. Posts aren't in the store: a screen asks for a page,
//! and what was asked for is kept here while the app runs, so that going back finds it as it was. What someone
//! has done and the server hasn't answered yet lies on top, from the outbox.
use std::{rc::Rc, time::Duration};

use data_encoding::BASE64;
use dioxus::prelude::*;
use serde::{Deserialize, Serialize};
use purrlor_core::{Pending, Status, now, sleep, protocol::{decode, encode, Action, Activity, Answer, Audience, Code, Comment, Failure, Feed, Id, InSpace, Online, Permission, Person, Post, Profile, Query, Reported, Space, Trend, names}};

use crate::{faces, files, host, state::{App, At, may, use_app}, stories, ui::Avatar, words};

/// Said over the screens of someone who isn't signed in: nothing there offers to do anything.
#[cfg_attr(not(target_family = "wasm"), allow(dead_code))]
#[derive(Clone, Copy)]
pub struct Visitor;

/// Whether this is one of those screens. A hook, so ask for it at the top of a component.
pub fn visiting() -> bool {
    try_use_context::<Visitor>().is_some()
}

/// The same, anywhere.
pub fn is_visiting() -> bool {
    try_consume_context::<Visitor>().is_some()
}

/// Something anyone on the web may have, over plain HTTP.
pub async fn get<T: serde::de::DeserializeOwned>(path: String) -> Result<T, Failure> {
    let answer = host::request("GET", &path, None).await?;
    host::from_json(&answer).map_err(|_| Code::Unknown.into())
}

/// How many people of this server have the app open. Nothing until it is known, and nothing for nobody.
#[component]
pub fn OnlineNow() -> Element {
    let app = use_app();
    let mut many = use_signal(|| 0_usize);
    use_future(move || async move {
        loop {
            if *app.looking.peek() && let Ok(now) = get::<Online>("public/online".into()).await {
                many.set(now.online);
            }
            sleep(Duration::from_secs(60)).await;
        }
    });
    rsx! {
        if many() > 0 {
            p { class: "online-now", title: "How many people have Purrlor open right now", i {} b { "{many}" } " online" }
        }
    }
}

/// The one answer for every reason something isn't shown.
#[component]
pub fn Closed(sign_in: Option<EventHandler<()>>) -> Element {
    rsx! {
        div { class: "end",
            h1 { "Sign in to see this page" }
            p { class: "quiet", "This page isn’t shown to people who aren’t signed in." }
            if let Some(sign_in) = sign_in {
                button { class: "main", r#type: "button", onclick: move |_| sign_in.call(()), "Sign in" }
            }
        }
    }
}

/// Feeds and profiles that are kept for going back to.
const KEPT: usize = 8;

/// What of a feed is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Show {
    #[default]
    All,
    /// Only posts with pictures and videos.
    Files,
    Videos,
    /// One's own in a Space.
    Mine,
    /// Videos with some words in them: the number of the words (`Social::term`).
    Words(usize),
}

/// A feed as it was asked for.
pub type Which = (Feed, Show);

/// Where in a feed someone was: how far down, and the post at the top with how far into view it was.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Spot {
    pub top: f64,
    pub post: Option<(Id, f64)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Kept {
    pub posts: Vec<Rc<Post>>,
    pub more: bool,
    /// The newest number there was, to hear of newer ones.
    pub at: i64,
}

/// What of the feeds is kept on this device, for when there is no connection and for the first moment after a start:
/// this many posts of each and of all together, for a week.
const SAVED: (usize, usize) = (100, 300);
const SAVED_FOR: i64 = 7 * 24 * 60 * 60 * 1000;
/// Posts that may be on the screen and a little below it.
const BELOW: usize = 15;
/// Feeds change often while someone reads.
const CALM: Duration = Duration::from_millis(500);

/// A feed as it is kept on the device.
#[derive(Serialize, Deserialize)]
struct Saved {
    feed: Feed,
    /// When the server last said what is in it.
    when: i64,
    at: i64,
    more: bool,
    posts: Vec<Post>,
}

fn saved(feeds: &[(Which, Kept)], asked: &[(Which, i64)]) -> String {
    let mut room = SAVED.1;
    let feeds: Vec<Saved> = feeds.iter().filter(|((feed, show), _)| *show == Show::All && !matches!(feed, Feed::Hidden | Feed::Unknown)).filter_map(|(which, kept)| {
        let when = asked.iter().find(|(there, _)| there == which)?.1;
        let posts: Vec<Post> = kept.posts.iter().take(SAVED.0.min(room)).map(|post| (**post).clone()).collect();
        // One there is no room for would look as if it had nothing in it.
        if posts.is_empty() && !kept.posts.is_empty() {
            return None;
        }
        room -= posts.len();
        Some(Saved { feed: which.0, when, at: kept.at, more: kept.more || posts.len() < kept.posts.len(), posts })
    }).collect();
    if feeds.is_empty() { String::new() } else { BASE64.encode(&encode(&feeds)) }
}

/// Reads them back. A version that kept them otherwise is no harm: then there are none.
fn read_saved(text: &str, now: i64) -> Vec<(Which, Kept, i64)> {
    let feeds: Vec<Saved> = BASE64.decode(text.as_bytes()).ok().and_then(|bytes| decode(&bytes).ok()).unwrap_or_default();
    feeds.into_iter().filter(|one| one.when > now - SAVED_FOR).map(|Saved { feed, when, at, more, posts }| ((feed, Show::All), Kept { posts: posts.into_iter().map(Rc::new).collect(), more, at }, when)).collect()
}

/// One post with the comments that were asked for.
#[derive(Debug, Clone, PartialEq)]
pub struct Thread {
    pub post: Rc<Post>,
    /// Oldest first.
    pub comments: Vec<Comment>,
    pub more: bool,
}

/// A profile as last seen, and which of its tabs was open.
#[derive(Debug, Clone, PartialEq)]
pub struct Known {
    pub name: String,
    pub profile: Rc<Profile>,
    pub tab: &'static str,
}

/// Who and which Spaces someone follows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Follows {
    pub people: Vec<Person>,
    pub spaces: Vec<Id>,
    /// Those of them one isn't in.
    pub open: Vec<InSpace>,
}

#[derive(Clone, Copy)]
pub struct Social {
    pub feeds: Signal<Vec<(Which, Kept)>>,
    /// Those that are from this device, and that the server wasn't asked for since.
    stale: Signal<Vec<Which>>,
    /// When the server last said what is in each.
    asked: CopyValue<Vec<(Which, i64)>>,
    /// Written as someone scrolls, and nothing is drawn for that.
    pub spots: CopyValue<Vec<(Which, Spot)>>,
    pub thread: Signal<Option<Thread>>,
    pub profiles: Signal<Vec<Known>>,
    pub follows: Signal<Option<Follows>>,
    /// Their own newest posts since the app started. A page that was asked for before the server had one is
    /// missing it.
    made: CopyValue<Vec<Rc<Post>>>,
    pub activity: Signal<Option<(Vec<Activity>, bool)>>,
    /// The mentions among them.
    pub mentions: Signal<Option<(Vec<Activity>, bool)>>,
    /// The words videos were looked for by.
    terms: CopyValue<Vec<String>>,
    /// The rows of stories, for Home and for WATCH.
    pub stories: Signal<[Option<Rc<stories::Row>>; 2]>,
    /// The stories that are being watched.
    pub viewing: Signal<Option<stories::Viewing>>,
    /// The post page is to put the cursor in the box for comments.
    pub answer: CopyValue<bool>,
    /// The hashtags that were trending when last asked.
    pub trends: Signal<Option<Vec<Trend>>>,
    /// What waits in the outbox about posts.
    pub queue: Memo<Rc<Queue>>,
    /// What was last seen waiting, and what has been done since. The difference is what the server has answered.
    had: CopyValue<Vec<Pending>>,
    /// What is looked for is only among what is in the home feed.
    pub near: Signal<bool>,
    /// Counts how often someone wanted the newest of the feed on the screen.
    pub again: Signal<u32>,
    /// Which feed the server was last told is on the screen, counted so that only that one takes it back.
    pub watching: CopyValue<u64>,
}

/// What is about posts in the outbox, and what has just left it: a new post or comment stays on the screen until
/// the server's own copy of it is there.
#[derive(Debug, Default, PartialEq)]
pub struct Queue {
    pub waiting: Vec<Pending>,
    pub going: Vec<Pending>,
}

/// Whether a post is one of a feed's.
fn belongs((feed, show): Which, post: &Post) -> bool {
    if matches!(show, Show::Words(_)) || (show == Show::Videos && post.video.is_none()) || (show == Show::Files && post.files.is_empty()) {
        return false;
    }
    match feed {
        Feed::Home => true,
        Feed::Everyone => post.audience.is_wide() || post.open.is_some(),
        Feed::Space(space) => post.audience == Audience::Space(space),
        Feed::Person(person) => person == post.by.account,
        Feed::Watch => post.video.is_some() && (post.audience.is_wide() || post.open.is_some()),
        // Only one's own are added here, and those are followed.
        Feed::WatchFollowing => post.video.is_some(),
        Feed::Hidden => post.hidden,
        Feed::Liked => post.liked,
        Feed::Unknown => false,
    }
}

pub fn use_social() -> Social {
    use_context()
}

/// The post something in the outbox is about.
pub fn about(action: &Action) -> Option<Id> {
    match *action {
        Action::PostCreate { post, .. } | Action::CommentRepost { post, .. } | Action::PostEdit { post, .. } | Action::PostWarning { post, .. } | Action::PostAudience { post, .. } | Action::PostDelete { post } | Action::PostUnembed { post, .. } | Action::PostLike { post, .. } | Action::PostView { post }
        | Action::CommentCreate { post, .. } | Action::CommentEdit { post, .. } | Action::CommentDelete { post, .. } | Action::CommentLike { post, .. }
        | Action::PostHide { post, .. } | Action::PostMute { post, .. } | Action::NsfwMark { about: Reported::Post { post } | Reported::Comment { post, .. }, .. } => Some(post),
        _ => None,
    }
}

/// What liking a comment does to it.
pub fn like(comment: &mut Comment, liked: bool) {
    if comment.liked != liked {
        comment.liked = liked;
        comment.likes = (comment.likes + if liked { 1 } else { -1 }).max(0);
    }
}

/// What an action does to a comment, wherever it is shown.
pub fn recount(comment: &mut Comment, action: &Action) {
    match action {
        Action::CommentLike { comment: of, liked, .. } if *of == comment.id => like(comment, *liked),
        Action::CommentEdit { comment: of, text, .. } if *of == comment.id => (comment.text, comment.edited) = (text.clone(), true),
        Action::NsfwMark { about: Reported::Comment { comment: of, .. }, nsfw } if *of == comment.id => (comment.nsfw, comment.nsfw_forced) = (*nsfw || comment.nsfw_own, *nsfw && comment.nsfw_forced),
        Action::CommentRepost { comment: of, post: new, text, files, .. } if *of == comment.id && comment.reposted != Some(*new) => {
            comment.reposts += 1;
            if text.trim().is_empty() && files.is_empty() {
                comment.reposted = Some(*new);
            }
        }
        // Their own repost of it is taken back.
        Action::PostDelete { post: of } if comment.reposted == Some(*of) => (comment.reposted, comment.reposts) = (None, (comment.reposts - 1).max(0)),
        _ => {}
    }
}

/// For whom someone may repost what is for these people: what is for everyone anyway, or within the same Space.
pub fn repost_to(app: App, audience: Audience, open: bool) -> Option<Audience> {
    let space = matches!(audience, Audience::Space(_));
    if audience.is_wide() || (space && allowed(app, audience, Permission::PostCreate)) { Some(audience) } else { open.then_some(Audience::SignedIn) }
}

/// A repost without a word of its own.
pub fn is_bare(post: &Post) -> bool {
    post.repost && post.text.is_empty() && post.files.is_empty()
}

/// What an action does to a post, and to the one it shows.
pub fn apply(post: &mut Post, action: &Action) {
    if let Some(original) = &mut post.original {
        apply(original, action);
    }
    if let Some(remark) = &mut post.remark {
        recount(&mut remark.comment, action);
    }
    let id = post.id;
    match action {
        Action::PostLike { post: of, liked } if *of == id && post.liked != *liked => {
            post.liked = *liked;
            post.likes = (post.likes + if *liked { 1 } else { -1 }).max(0);
        }
        Action::PostEdit { post: of, text, video: change } if *of == id => {
            (post.text, post.edited) = (text.clone(), true);
            if let (Some(video), Some(change)) = (&mut post.video, change) {
                if let Some(title) = &change.title {
                    video.title = title.trim().into();
                }
                if let Some(thumbnail) = &change.thumbnail {
                    video.thumbnail = thumbnail.clone();
                }
            }
        }
        // What a moderator marked is unmarked only by one, and then the author's own word stays.
        Action::NsfwMark { about: Reported::Post { post: of }, nsfw } if *of == id => {
            (post.nsfw, post.nsfw_forced) = (*nsfw || post.nsfw_own, *nsfw && post.nsfw_forced);
            if !post.nsfw {
                post.warning.clear();
            }
        }
        Action::PostWarning { post: of, text } if *of == id => {
            post.nsfw |= !text.is_empty();
            post.warning = text.clone();
        }
        Action::PostHide { post: of, hidden } if *of == id => post.hidden = *hidden,
        Action::PostMute { post: of, muted } if *of == id => post.muted = *muted,
        Action::PostAudience { post: of, audience } if *of == id => post.audience = *audience,
        Action::PostUnembed { post: of, url } if *of == id => post.embeds.retain(|embed| embed.url != *url),
        Action::PostCreate { repost: Some(of), post: new, text, files, .. } if *of == id && post.reposted != Some(*new) => {
            post.reposts += 1;
            if text.trim().is_empty() && files.is_empty() {
                post.reposted = Some(*new);
            }
        }
        // Their own repost of it is taken back.
        Action::PostDelete { post: of } if post.reposted == Some(*of) => (post.reposted, post.reposts) = (None, (post.reposts - 1).max(0)),
        Action::CommentCreate { post: of, .. } if *of == id => post.comments += 1,
        Action::CommentDelete { post: of, .. } if *of == id => post.comments = (post.comments - 1).max(0),
        _ => {}
    }
}

/// A post with what waits to be sent about it, unless that takes it away. What was refused doesn't count.
pub fn with_waiting(post: &Rc<Post>, waiting: &[Pending]) -> Option<Rc<Post>> {
    let touches = |action: &Action| {
        let ids = |post: &Post| about(action) == Some(post.id) || matches!(action, Action::PostCreate { repost: Some(of), .. } if *of == post.id) || matches!(action, Action::PostDelete { post: of } if post.reposted == Some(*of));
        let on = |post: &Post| post.remark.as_ref().is_some_and(|remark| about(action) == Some(remark.post) || matches!(action, Action::CommentRepost { comment: of, .. } if *of == remark.comment.id) || matches!(action, Action::PostDelete { post: of } if remark.comment.reposted == Some(*of)));
        ids(post) || on(post) || post.original.as_deref().is_some_and(|original| ids(original) || on(original))
    };
    let mut done = post.clone();
    for pending in waiting.iter().filter(|pending| pending.failed.is_none() && touches(&pending.action)) {
        if matches!(pending.action, Action::PostDelete { post: of } if of == done.id) {
            return None;
        }
        apply(Rc::make_mut(&mut done), &pending.action);
    }
    Some(done)
}

/// The newest comments with the earlier ones that were already there, and whether there are still earlier ones. If
/// none of the newest was there, too many have come since, and the old ones go: there would be a hole between them.
pub fn joined(had: Option<(&[Comment], bool)>, newest: Vec<Comment>, more: bool) -> (Vec<Comment>, bool) {
    let Some((had, had_more)) = had.filter(|(had, _)| newest.iter().any(|new| had.iter().any(|there| there.id == new.id))) else { return (newest, more) };
    let first = newest[0].n;
    let earlier: Vec<Comment> = had.iter().filter(|comment| comment.n < first).cloned().collect();
    let more = if earlier.is_empty() { more } else { had_more };
    (earlier.into_iter().chain(newest).collect(), more)
}

/// Puts posts that were asked for again in place of the old ones, wherever they are shown.
fn refresh(post: &mut Rc<Post>, new: &Rc<Post>) {
    if post.id == new.id {
        if *post != *new {
            *post = new.clone();
        }
    } else if post.original.as_ref().is_some_and(|original| original.id == new.id && **original != **new) {
        Rc::make_mut(post).original = Some(Box::new((**new).clone()));
    }
}

impl Social {
    /// Does something to a post. It is noted here and now, so that it is missed by nothing even if the server
    /// answers before anything is drawn again.
    pub fn act(mut self, app: App, action: Action) {
        let Some(client) = app.now() else { return };
        match client.act(action.clone()) {
            Ok(seq) => self.had.write().push(Pending { seq, action, at: now(), failed: None }),
            Err(_) => app.say_bad("This device has no room left to keep it."),
        }
    }

    /// The number some words are known by.
    pub fn term(mut self, words: &str) -> usize {
        let there = self.terms.peek().iter().position(|there| there == words);
        there.unwrap_or_else(|| {
            self.terms.write().push(words.into());
            self.terms.peek().len() - 1
        })
    }

    pub fn words(&self, term: usize) -> String {
        self.terms.peek().get(term).cloned().unwrap_or_default()
    }

    pub fn kept(&self, which: Which) -> Option<Kept> {
        self.feeds.read().iter().find(|(there, _)| *there == which).map(|(_, kept)| kept.clone())
    }

    pub fn is_stale(&self, which: Which) -> bool {
        self.stale.read().contains(&which)
    }

    /// What newly asked posts go on top of. Nothing, if what is here is from before the app was started: much may have
    /// been deleted since.
    pub fn old(&self, which: Which) -> Option<Kept> {
        if self.stale.peek().contains(&which) { None } else { self.kept(which) }
    }

    /// The number of a post some way below the one at the top of the screen, while a feed is shown as this device kept it.
    pub fn reading(&self, which: Which) -> Option<i64> {
        let kept = self.stale.peek().contains(&which).then(|| self.kept(which))??;
        let (post, _) = self.spot(which).post?;
        let at = kept.posts.iter().position(|there| there.id == post)?;
        kept.posts.get(at + BELOW).or(kept.posts.last()).map(|post| post.n)
    }

    /// One of its posts, without a connection.
    pub fn find(&self, id: Id) -> Option<Rc<Post>> {
        self.feeds.read().iter().flat_map(|(_, kept)| &kept.posts).find(|post| post.id == id).cloned()
    }

    /// What the server said is in a feed.
    pub fn keep(mut self, which: Which, mut kept: Kept) {
        if self.stale.peek().contains(&which) {
            self.stale.write().retain(|there| *there != which);
        }
        let mut asked = self.asked.write();
        asked.retain(|(there, _)| *there != which);
        asked.push((which, now()));
        drop(asked);
        for post in self.made.peek().iter().filter(|post| post.n > kept.at && belongs(which, post)) {
            if !kept.posts.iter().any(|there| there.id == post.id) {
                let at = kept.posts.partition_point(|there| there.n > post.n);
                kept.posts.insert(at, post.clone());
            }
        }
        let mut feeds = self.feeds.write();
        match feeds.iter_mut().find(|(there, _)| *there == which) {
            Some((_, old)) => *old = kept,
            None => {
                feeds.insert(0, (which, kept));
                feeds.truncate(KEPT);
            }
        }
    }

    pub fn spot(&self, which: Which) -> Spot {
        self.spots.read().iter().find(|(there, _)| *there == which).map(|(_, spot)| *spot).unwrap_or_default()
    }

    pub fn set_spot(mut self, which: Which, spot: Spot) {
        let mut spots = self.spots.write();
        spots.retain(|(there, _)| *there != which);
        spots.push((which, spot));
    }

    /// All of them, after blocking or unblocking someone: the server leaves different things out now.
    pub fn forget_feeds(&mut self) {
        self.feeds.write().clear();
        self.spots.write().clear();
    }

    /// A feed that is no longer what it was, such as home after following someone.
    pub fn forget(mut self, feed: Feed) {
        self.feeds.write().retain(|((there, _), _)| *there != feed);
        self.spots.write().retain(|((there, _), _)| *there != feed);
    }

    /// Changes every post there is here.
    fn change(mut self, mut work: impl FnMut(&mut Rc<Post>)) {
        // Only what really changed is drawn again.
        let mut feeds = self.feeds.peek().clone();
        feeds.iter_mut().flat_map(|(_, kept)| &mut kept.posts).for_each(&mut work);
        if feeds != *self.feeds.peek() {
            self.feeds.set(feeds);
        }
        let mut thread = self.thread.peek().clone();
        thread.iter_mut().for_each(|thread| work(&mut thread.post));
        if thread != *self.thread.peek() {
            self.thread.set(thread);
        }
    }

    pub fn put(self, post: &Rc<Post>) {
        self.change(|there| refresh(there, post));
    }

    /// A post that is gone, with the reposts of nothing else.
    pub fn gone(mut self, id: Id) {
        self.made.write().retain(|post| post.id != id);
        let lost = |post: &Rc<Post>| post.id == id || (is_bare(post) && (post.original.as_ref().is_some_and(|original| original.id == id) || post.remark.as_ref().is_some_and(|remark| remark.post == id || remark.comment.id == id)));
        let there = self.feeds.peek().iter().any(|(_, kept)| kept.posts.iter().any(lost));
        if there {
            self.feeds.write().iter_mut().for_each(|(_, kept)| kept.posts.retain(|post| !lost(post)));
        }
        if self.thread.peek().as_ref().is_some_and(|thread| thread.post.id == id) {
            self.thread.set(None);
        }
        self.change(|post| {
            if post.original.as_ref().is_some_and(|original| original.id == id) {
                Rc::make_mut(post).original = None;
            }
            if post.remark.as_ref().is_some_and(|remark| remark.post == id || remark.comment.id == id) {
                Rc::make_mut(post).remark = None;
            }
        });
    }

    /// One's own new post goes on top of the feeds it is in.
    fn add(mut self, post: &Rc<Post>) {
        let mut made = self.made.write();
        made.push(post.clone());
        let many = made.len().saturating_sub(20);
        made.drain(..many);
        drop(made);
        let mut feeds = self.feeds.write();
        for (which, kept) in feeds.iter_mut() {
            if belongs(*which, post) && !kept.posts.iter().any(|there| there.id == post.id) {
                let at = kept.posts.partition_point(|there| there.n > post.n);
                kept.posts.insert(at, post.clone());
            }
        }
    }

    /// What has left the outbox, as far as it shows before the server is asked how things are.
    fn done(mut self, action: &Action) {
        if let Some(thread) = &mut *self.thread.write() {
            thread.comments.iter_mut().for_each(|there| recount(there, action));
        }
        if let Action::PostDelete { post } = action {
            self.change(|there| apply(Rc::make_mut(there), action));
            return self.gone(*post);
        }
        self.change(|there| {
            let mut new = (**there).clone();
            apply(&mut new, action);
            if new != **there {
                *there = Rc::new(new);
            }
        });
        if let Action::PostAudience { post, .. } = action {
            // It may not be one of a feed's any more.
            let out = |which: Which, there: &Rc<Post>| there.id == *post && !belongs(which, there);
            if self.feeds.peek().iter().any(|(which, kept)| kept.posts.iter().any(|there| out(*which, there))) {
                self.feeds.write().iter_mut().for_each(|(which, kept)| kept.posts.retain(|there| !out(*which, there)));
            }
        }
        if let Action::CommentDelete { comment, .. } = action {
            if let Some(thread) = &mut *self.thread.write() {
                thread.comments.retain(|there| there.id != *comment);
            }
            self.gone(*comment);
        }
    }

    /// Asks who and what this person follows, if that isn't known.
    pub fn load_follows(mut self, app: App, addresses: files::Addresses) {
        if self.follows.peek().is_some() {
            return;
        }
        dioxus::core::spawn_forever(async move {
            let Some(client) = app.now() else { return };
            if let Ok(Answer::Follows { people, spaces, open, files }) = client.get(Query::Follows {}).await {
                addresses.take(files);
                self.follows.set(Some(Follows { people, spaces, open }));
            }
        });
    }

    /// Follows a Space or stops, and says why if that can't be done. One that they aren't in may be on another `server`.
    pub async fn follow_space(mut self, app: App, space: InSpace, server: Option<String>, following: bool) {
        if app.settle(Action::FollowSpace { space: space.id, following, server }).await {
            if let Some(follows) = &mut *self.follows.write() {
                follows.spaces.retain(|there| *there != space.id);
                follows.open.retain(|there| there.id != space.id);
                if following {
                    follows.spaces.push(space.id);
                    follows.open.extend(app.place(space.id).is_none().then_some(space));
                }
            }
            self.forget(Feed::Home);
            self.forget(Feed::WatchFollowing);
        }
    }

    /// Puts one's own post on top of one's profile, or takes it off.
    pub async fn pin(self, app: App, addresses: files::Addresses, post: &Post, pinned: bool) {
        let (id, by) = (post.id, post.by.clone());
        if !app.settle(Action::PostPin { post: id, pinned }).await {
            return;
        }
        self.change(|there| {
            let now = pinned && there.id == id;
            if there.by.account == by.account && there.pinned != now {
                Rc::make_mut(there).pinned = now;
            }
        });
        app.say(if pinned { "It's on top of your profile now." } else { "It isn't on top of your profile any more." });
        let name = handle(&by.name, &home(app));
        if self.profiles.peek().iter().any(|known| known.name == name) {
            let _ = crate::profile::ask(app, self, addresses, name).await;
        }
    }

    pub async fn follow_person(mut self, app: App, person: Person, following: bool) {
        if app.settle(Action::FollowPerson { account: person.account, following }).await {
            if let Some(follows) = &mut *self.follows.write() {
                follows.people.retain(|there| there.account != person.account);
                follows.people.extend(following.then(|| person.clone()));
            }
            let mut profiles = self.profiles.write();
            for known in profiles.iter_mut().filter(|known| known.profile.person.account == person.account) {
                let there = Rc::make_mut(&mut known.profile);
                if there.following != following {
                    there.followers = there.followers.map(|count| (count + if following { 1 } else { -1 }).max(0));
                }
                there.following = following;
            }
            let me = app.account().map(|account| account.id);
            let count = self.follows.peek().as_ref().map(|follows| follows.people.len() as i64);
            for known in profiles.iter_mut().filter(|known| count.is_some() && Some(known.profile.person.account) == me) {
                Rc::make_mut(&mut known.profile).follows = count;
            }
            drop(profiles);
            // What of theirs one may see changes with it.
            self.forget(Feed::Home);
            self.forget(Feed::WatchFollowing);
            self.forget(Feed::Person(person.account));
        }
    }

    /// Asks for one post and its newest comments, and puts them wherever they are shown. `open` is for the post
    /// page, which shows this one from now on.
    pub async fn ask(mut self, app: App, addresses: files::Addresses, id: Id, open: bool) -> Result<Rc<Post>, Code> {
        let client = app.now().ok_or(Code::HomeOffline)?;
        match client.get(Query::Post { post: id }).await {
            Ok(Answer::Post { post, comments, more, files }) => {
                addresses.take(files);
                let post: Rc<Post> = Rc::from(post);
                self.put(&post);
                // And its comments, where posts show one.
                self.change(|there| {
                    if let Some(new) = there.remark.as_ref().and_then(|remark| comments.iter().find(|new| new.id == remark.comment.id && **new != remark.comment))
                        && let Some(remark) = &mut Rc::make_mut(there).remark
                    {
                        remark.comment = new.clone();
                    }
                });
                let had = self.thread.peek().clone().filter(|thread| thread.post.id == id);
                if open || had.is_some() {
                    let (comments, more) = joined(had.as_ref().map(|had| (&had.comments[..], had.more)), comments, more);
                    let new = Thread { post: post.clone(), comments, more };
                    if self.thread.peek().as_ref() != Some(&new) {
                        self.thread.set(Some(new));
                    }
                }
                Ok(post)
            }
            Ok(_) => Err(Code::Unknown),
            Err(code) => {
                if code == Code::NotFound {
                    self.gone(id);
                }
                Err(code)
            }
        }
    }
}

/// Call once, above every screen that shows posts.
pub fn provide() {
    let app = use_app();
    let addresses = use_context::<files::Addresses>();
    let mut going = use_signal(Vec::<Pending>::new);
    let mut had = use_hook(|| CopyValue::new(Vec::<Pending>::new()));
    let queue = use_memo(move || {
        let mut waiting = app.look(|store| store.outbox());
        waiting.retain(|pending| about(&pending.action).is_some());
        Rc::new(Queue { waiting, going: going.read().clone() })
    });
    let old = use_hook(|| Rc::new(app.note("feeds").map(|text| read_saved(&text, now())).unwrap_or_default()));
    let social = Social {
        feeds: use_signal(|| old.iter().map(|(which, kept, _)| (*which, kept.clone())).collect()),
        stale: use_signal(|| old.iter().map(|(which, ..)| *which).collect()),
        asked: use_hook(|| CopyValue::new(old.iter().map(|(which, _, when)| (*which, *when)).collect())),
        spots: use_hook(|| CopyValue::new(Vec::new())),
        thread: use_signal(|| None),
        profiles: use_signal(Vec::new),
        follows: use_signal(|| None),
        made: use_hook(|| CopyValue::new(Vec::new())),
        activity: use_signal(|| None),
        mentions: use_signal(|| None),
        near: use_signal(|| false),
        again: use_signal(|| 0),
        terms: use_hook(|| CopyValue::new(Vec::new())),
        stories: use_signal(Default::default),
        viewing: use_signal(|| None),
        answer: use_hook(|| CopyValue::new(false)),
        trends: use_signal(|| None),
        queue,
        had,
        watching: use_hook(|| CopyValue::new(0)),
    };
    use_context_provider(|| social);

    // Kept on the device, once they have been still for a moment.
    let whose = use_hook(|| app.account().map(|account| account.id));
    let mut writing = use_hook(|| CopyValue::new(0_u32));
    use_effect(move || {
        let _ = social.feeds.read();
        let turn = writing.peek().wrapping_add(1);
        writing.set(turn);
        // What was just read from there needn't be written.
        if turn == 1 {
            return;
        }
        spawn(async move {
            sleep(CALM).await;
            // The store may be another person's by now.
            if *writing.peek() == turn && let Some(client) = app.now() && client.store(|store| store.account()).ok().flatten().map(|account| account.id) == whose {
                client.set_note("feeds", &saved(&social.feeds.peek(), &social.asked.peek()));
            }
        });
    });

    // What leaves the queue is done, or was refused. Either way the server is asked how the post is now.
    use_effect(move || {
        app.changed();
        let Some(mut now) = app.now().and_then(|client| client.store(|store| store.outbox()).ok()) else { return };
        now.retain(|pending| about(&pending.action).is_some());
        let left: Vec<Pending> = had.peek().iter().filter(|old| !now.iter().any(|there| there.seq == old.seq)).cloned().collect();
        had.set(now);
        for pending in left {
            let Pending { seq, action, failed, .. } = pending.clone();
            // One that was refused and is let go of did nothing.
            if failed.is_none() {
                if matches!(action, Action::PostCreate { .. } | Action::CommentRepost { .. } | Action::CommentCreate { .. }) {
                    going.write().push(pending);
                }
                social.done(&action);
            }
            let Some(id) = about(&action) else { continue };
            spawn(async move {
                let new = social.ask(app, addresses, id, false).await;
                if let (Ok(post), Action::PostCreate { .. } | Action::CommentRepost { .. }) = (new, &action) {
                    social.add(&post);
                }
                if going.peek().iter().any(|there| there.seq == seq) {
                    going.write().retain(|there| there.seq != seq);
                }
                if let Action::PostCreate { repost: Some(original), .. } | Action::CommentRepost { of: original, .. } = action {
                    let _ = social.ask(app, addresses, original, false).await;
                }
            });
        }
    });
}

/// The server part of this person's own name.
pub fn home(app: App) -> String {
    app.account().and_then(|account| account.name.split_once(':').map(|(_, server)| server.to_owned())).unwrap_or_default()
}

/// How a name is written: without the server, if it is this one.
pub fn handle(name: &str, home: &str) -> String {
    let bare = name.trim_start_matches('@');
    match bare.split_once(':') {
        Some((short, server)) if server == home => short.into(),
        _ => bare.into(),
    }
}

/// What someone likes to be called, or else their name.
pub fn called(person: &Person) -> String {
    let shown = names::visible(&person.display);
    if shown.is_empty() {
        words::short(&person.name).into()
    } else if names::poses(&shown) {
        format!("{shown} (@{})", words::short(&person.name))
    } else {
        shown.into_owned()
    }
}

/// A link to a place in the app. The browser can open it in a tab of its own.
#[component]
pub fn To(at: At, #[props(default)] class: &'static str, #[props(default)] label: String, #[props(default)] current: bool, #[props(default)] hidden: bool, onclick: Option<EventHandler<()>>, children: Element) -> Element {
    let app = use_app();
    let href = at.path();
    rsx! {
        a {
            href: "{href}", class,
            "aria-label": if !label.is_empty() { "{label}" },
            "aria-current": if current { "page" },
            // A face beside a name that leads to the same place is one link, not two.
            "aria-hidden": if hidden { "true" },
            tabindex: if hidden { "-1" },
            onclick: move |event| {
                let held = event.modifiers();
                if host::WEB && (held.ctrl() || held.meta() || held.shift()) {
                    return;
                }
                event.prevent_default();
                if let Some(onclick) = onclick {
                    onclick.call(());
                }
                app.go(at.clone());
                // Also from a window on top.
                if app.open.peek().is_some() {
                    app.close();
                }
            },
            {children}
        }
    }
}

/// Someone's picture, or their initials.
#[component]
pub fn Face(person: Person, #[props(default)] small: bool) -> Element {
    // What came with a post is as old as the post on the screen.
    let now = faces::use_face(&person.name);
    match now.unwrap_or_else(|| person.avatar.clone()) {
        Some(media) => rsx! { Portrait { key: "{media}", media, name: person.name, small } },
        None => rsx! { Avatar { name: person.name, small } },
    }
}

#[component]
pub fn Portrait(media: String, name: String, small: bool) -> Element {
    let src = files::use_src(media);
    rsx! {
        span { class: if small { "avatar small" } else { "avatar" }, style: "--hue:{words::hue(&name)}", "aria-hidden": "true",
            if let Some(src) = src() {
                img { src: "{src}&size=thumb", alt: "" }
            } else {
                "{words::initials(&name)}"
            }
        }
    }
}

/// A Space's picture, or what stands for its name.
#[component]
pub fn Emblem(space: Space, #[props(default = true)] own: bool) -> Element {
    let src = files::use_src(space.icon.clone().unwrap_or_default());
    let inside = rsx! {
        if let (Some(src), true) = (src(), space.icon.is_some()) {
            img { src: "{src}&size=thumb", alt: "" }
        } else {
            {words::initials(&space.name)}
        }
    };
    if !own {
        return inside;
    }
    rsx! {
        b { class: "avatar", style: "--hue:{words::hue(&space.id.to_string())}", "aria-hidden": "true", {inside} }
    }
}

/// Where a person's profile is.
pub fn profile_of(app: App, person: &Person) -> At {
    At::Person(handle(&person.name, &home(app)))
}

/// Who wrote something: what they call themselves, and their name, which only they have.
#[component]
pub fn Who(person: Person) -> Element {
    let app = use_app();
    let color = faces::use_own_color(&person);
    rsx! {
        To { at: profile_of(app, &person), class: "who-wrote",
            b { style: "{color}", {called(&person)} }
            {crate::everyone::badges(app, &person.name)}
            span { "@{handle(&person.name, &home(app))}" }
        }
    }
}

/// Whether to offer something for a post: in a Space its roles decide, and elsewhere anyone may.
pub fn allowed(app: App, audience: Audience, permission: Permission) -> bool {
    match audience {
        Audience::Space(space) => app.place(space).is_some_and(|place| may(&place, permission, None)),
        _ => true,
    }
}

/// Where one answers a post: in its Space, which for who isn't in it is nowhere, or wherever it is seen.
pub fn answered_in(post: &Post) -> Audience {
    post.space().map_or(post.audience, Audience::Space)
}

/// Whether a Space's posts show in one's feed. Also of one that isn't one's own, but shows them: in the menu of a post it says which.
#[component]
pub fn FollowSpace(space: InSpace, #[props(default)] server: Option<String>, #[props(default)] named: bool) -> Element {
    let app = use_app();
    let social = use_social();
    let addresses = use_context::<files::Addresses>();
    let mut busy = use_signal(|| false);
    use_effect(move || {
        if (app.status)() == Status::Online && social.follows.read().is_none() {
            social.load_follows(app, addresses);
        }
    });
    let Some(following) = social.follows.read().as_ref().map(|follows| follows.spaces.contains(&space.id)) else { return rsx! {} };
    let called = if space.name.is_empty() { "its Space".to_owned() } else { space.name.clone() };
    rsx! {
        button { class: if !named { "link follow" }, r#type: "button", disabled: busy(), title: if following { "Its posts show in your feed. Press to stop." } else { "Show its posts in your feed" }, "aria-pressed": if following { "true" } else { "false" },
            onclick: move |_| {
                let (space, server) = (space.clone(), server.clone());
                busy.set(true);
                // A menu goes as soon as something in it is pressed, and this with it.
                dioxus::core::spawn_forever(async move {
                    social.follow_space(app, space, server, !following).await;
                    if let Ok(mut busy) = busy.try_write() {
                        *busy = false;
                    }
                });
            },
            if named { if following { "Stop following {called}" } else { "Follow {called}" } } else if following { "In your feed" } else { "Add to your feed" }
        }
    }
}

/// Why someone can't write in a Space, if they are timed out there.
pub fn timed_out(app: App, audience: Audience) -> Option<String> {
    let Audience::Space(space) = audience else { return None };
    // It ends by itself, so what is drawn looks again whenever something happens.
    app.changed();
    let until = app.place(space)?.me.timeout;
    (until > now()).then(|| format!("You are timed out until {}.", words::moment(until, now())))
}

/// Who sees something, in words.
pub fn audience_name(app: App, audience: Audience) -> String {
    match audience {
        Audience::Public => "Everyone".into(),
        Audience::SignedIn => "People who are signed in".into(),
        Audience::Followers => "Followers".into(),
        Audience::OnlyMe => "Only me".into(),
        Audience::Space(space) => app.place(space).map_or_else(|| "A Space".into(), |place| place.space.name),
        Audience::Unknown => "Unknown".into(),
    }
}

/// Who sees a post, in words.
pub fn who_sees(app: App, post: &Post) -> String {
    match post.open.as_deref() {
        Some(open) if open.name.is_empty() => "A Space, and people who are signed in".into(),
        Some(open) => format!("{}, and people who are signed in", open.name),
        None => audience_name(app, post.audience),
    }
}

/// Those someone can post for: everyone, everyone who is signed in, followers, themselves, and the Spaces they may post in.
pub fn audiences(app: App) -> Vec<Audience> {
    let mut all = vec![Audience::Public, Audience::SignedIn, Audience::Followers, Audience::OnlyMe];
    let spaces = app.look(|store| store.spaces());
    all.extend(spaces.into_iter().map(|space| Audience::Space(space.id)).filter(|audience| allowed(app, *audience, Permission::PostCreate)));
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use purrlor_core::protocol::Remark;

    fn post() -> Post {
        let by = Person { account: Id::new(), name: "@mochi:x".into(), display: String::new(), avatar: None, color: None };
        Post { pinned: false, muted: false, id: Id::new(), n: 5, at: 0, by, audience: Audience::Public, open: None, video: None, text: "hi".into(), edited: false, files: vec![], embeds: vec![], mentions: vec![], likes: 2, comments: 1, reposts: 0, liked: false, reposted: None, repost: false, original: None, remark: None, nsfw: false, nsfw_forced: false, nsfw_own: false, warning: String::new(), hidden: false }
    }

    #[test]
    fn recent_feeds_are_kept_for_a_while() {
        let feed = |many: usize| Kept { posts: (0..many).map(|_| Rc::new(post())).collect(), more: false, at: 9 };
        let space = (Feed::Space(Id::new()), Show::All);
        let (home, everyone) = ((Feed::Home, Show::All), (Feed::Everyone, Show::All));
        let feeds = vec![(home, feed(120)), (space, feed(2)), (everyone, feed(1)), ((Feed::Hidden, Show::All), feed(1)), ((Feed::Home, Show::Videos), feed(1))];
        let week = SAVED_FOR;
        let asked: Vec<(Which, i64)> = feeds.iter().map(|(which, _)| (*which, if *which == everyone { 1 } else { week })).collect();
        let back = read_saved(&saved(&feeds, &asked), week + 10);
        // Not the old one, nor what only a moderator sees, nor a part of a feed.
        let shape: Vec<_> = back.iter().map(|(which, kept, when)| (*which, kept.posts.len(), kept.more, kept.at, *when)).collect();
        assert_eq!(shape, [(home, 100, true, 9, week), (space, 2, false, 9, week)]);
        assert_eq!(back[0].1.posts[..], feeds[0].1.posts[..100]);
        // One more than there is room for isn't kept as if it were empty.
        let many: Vec<(Which, Kept)> = (0..4).map(|_| ((Feed::Space(Id::new()), Show::All), feed(100))).chain([((Feed::Watch, Show::All), feed(0))]).collect();
        let asked: Vec<(Which, i64)> = many.iter().map(|(which, _)| (*which, week)).collect();
        assert_eq!(read_saved(&saved(&many, &asked), week).iter().map(|(_, kept, _)| kept.posts.len()).collect::<Vec<_>>(), [100, 100, 100, 0]);
        assert!(read_saved("else", 0).is_empty() && read_saved("", 0).is_empty() && saved(&[], &[]).is_empty());
    }

    fn waits(action: Action, failed: Option<Code>) -> Pending {
        Pending { seq: 1, action, at: 0, failed }
    }

    #[test]
    fn what_waits_lies_on_top() {
        let original = Rc::new(post());
        let id = original.id;
        let like = waits(Action::PostLike { post: id, liked: true }, None);
        // Twice is once, and the server having it already too.
        let liked = with_waiting(&original, &[like.clone(), like]).expect("it stays");
        assert_eq!((liked.liked, liked.likes, original.likes), (true, 3, 2));
        let unliked = with_waiting(&liked, &[waits(Action::PostLike { post: id, liked: false }, None)]).expect("it stays");
        assert_eq!((unliked.liked, unliked.likes), (false, 2));
        // What was refused doesn't show.
        let refused = waits(Action::PostEdit { post: id, text: "no".into(), video: None }, Some(Code::Forbidden));
        assert_eq!(with_waiting(&original, &[refused]).expect("it stays").text, "hi");
        assert!(with_waiting(&original, &[waits(Action::PostDelete { post: id }, None)]).is_none());

        // A repost counts on what it shows, and taking it back too.
        let repost = Id::new();
        let bare = waits(Action::PostCreate { post: repost, audience: Audience::Public, text: String::new(), files: vec![], repost: Some(id), video: None, nsfw: false, warning: String::new() }, None);
        let reposted = with_waiting(&original, &[bare]).expect("it stays");
        assert_eq!((reposted.reposts, reposted.reposted), (1, Some(repost)));
        let back = with_waiting(&reposted, &[waits(Action::PostDelete { post: repost }, None)]).expect("it stays");
        assert_eq!((back.reposts, back.reposted), (0, None));
        let mut showing = post();
        (showing.repost, showing.original) = (true, Some(Box::new((*original).clone())));
        let comment = waits(Action::CommentCreate { post: id, comment: Id::new(), text: "a".into(), reply: None, files: vec![] }, None);
        let showing = with_waiting(&Rc::new(showing), &[comment]).expect("it stays");
        assert_eq!((showing.comments, showing.original.as_ref().expect("it stays").comments), (1, 2));
        // The same of a comment, which a post shows.
        let (mut shows, comment, new) = (post(), Id::new(), Id::new());
        let said = Comment { likes: 1, liked: false, reposts: 2, reposted: None, id: comment, n: 1, at: 0, by: post().by, text: "a".into(), edited: false, reply: None, files: vec![], mentions: vec![], nsfw: false, nsfw_forced: false, nsfw_own: false };
        (shows.repost, shows.remark) = (true, Some(Box::new(Remark { post: id, to: post().by, audience: Audience::Public, open: false, comment: said })));
        let counts = |post: &Post| post.remark.as_ref().map(|remark| (remark.comment.likes, remark.comment.reposts, remark.comment.reposted)).expect("it shows one");
        let share = Action::CommentRepost { post: new, of: id, comment, audience: Audience::Public, text: String::new(), files: vec![], nsfw: false, warning: String::new() };
        let done = with_waiting(&Rc::new(shows), &[waits(Action::CommentLike { post: id, comment, liked: true }, None), waits(share, None)]).expect("it stays");
        assert_eq!(counts(&done), (2, 3, Some(new)));
        assert_eq!(counts(&with_waiting(&done, &[waits(Action::PostDelete { post: new }, None)]).expect("it stays")), (2, 2, None));
    }

    #[test]
    fn earlier_comments_stay_under_a_newer_page() {
        let comment = |n| Comment { likes: 0, liked: false, reposts: 0, reposted: None, id: Id::new(), n, at: 0, by: post().by, text: String::new(), edited: false, reply: None, files: vec![], mentions: vec![], nsfw: false, nsfw_forced: false, nsfw_own: false };
        let numbers = |all: Vec<Comment>| all.iter().map(|comment| comment.n).collect::<Vec<_>>();
        let had: Vec<_> = (1..=4).map(comment).collect();
        // The third was deleted, and one is new.
        let newest = vec![had[1].clone(), had[3].clone(), comment(5)];
        let (all, more) = joined(Some((&had, false)), newest.clone(), true);
        assert_eq!((numbers(all), more), (vec![1, 2, 4, 5], false));
        // Nothing earlier was there, so it is as the server says.
        assert!(joined(Some((&had[1..], false)), newest, true).1);
        // So many are new that some between are missing: those can be asked for again.
        let (all, more) = joined(Some((&had, false)), vec![comment(8), comment(9)], true);
        assert_eq!((numbers(all), more), (vec![8, 9], true));
        assert!(joined(Some((&had, false)), vec![], false).0.is_empty());
    }

    #[test]
    fn names_are_short_at_home() {
        assert_eq!((handle("@mochi:x", "x"), handle("@mochi:y", "x"), handle("mochi", "x")), ("mochi".into(), "mochi:y".into(), "mochi".into()));
    }
}
