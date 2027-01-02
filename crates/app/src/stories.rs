//! Stories: the row of them on Home and on WATCH, watching them one after another, and adding one. They aren't
//! kept on the device: a row is asked for, and holds only while the stories in it do.
use std::rc::Rc;

use dioxus::prelude::*;
use purrlor_core::{Pending, Status, now, protocol::{Action, Answer, Code, Id, MAX_STORY, Person, Query, Reported, Shows, StoriesOf, Story}};
use serde_json::json;

use crate::{
    files, later::{Later, What}, page::{self, use_page}, social::{Face, called, handle, use_social},
    state::{Open, use_app}, ui::{Dialog, Icon}, upload::{Chosen, use_uploads_checked}, words,
};

/// How long a picture or words are shown, in seconds.
const SHOWN: u32 = 5;
const STORY_FILES: &str = "image/png,image/jpeg,image/gif,image/webp,video/mp4,video/webm";

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub people: Vec<StoriesOf>,
    /// There are more people than the server gave.
    pub more: bool,
    /// When it was asked for: how long each story still has counts from here.
    pub at: i64,
}

impl Row {
    /// Without the stories that have run out since.
    fn current(&self, now: i64) -> Vec<StoriesOf> {
        let lives = |story: &Story| self.at + story.seconds as i64 * 1000 > now;
        self.people.iter().cloned().filter_map(|mut person| {
            person.stories.retain(lives);
            (!person.stories.is_empty()).then_some(person)
        }).collect()
    }
}

/// The stories someone is watching.
#[derive(Debug, Clone, PartialEq)]
pub struct Viewing {
    people: Vec<StoriesOf>,
    person: usize,
    story: usize,
    /// When the row these came from was asked for.
    at: i64,
    /// Goes up to start the same story over.
    again: u32,
}

/// Where to begin with someone's: the first one not seen.
fn first_new(person: &StoriesOf) -> usize {
    person.stories.iter().position(|story| !story.seen).unwrap_or(0)
}

impl Viewing {
    fn open(people: Vec<StoriesOf>, person: usize, at: i64) -> Option<Self> {
        let story = first_new(people.get(person)?);
        Some(Self { people, person, story, at, again: 0 })
    }

    fn now(&self) -> Option<(&Person, &Story)> {
        let person = self.people.get(self.person)?;
        Some((&person.by, person.stories.get(self.story)?))
    }

    /// The next one, or `None` after the last.
    fn next(mut self) -> Option<Self> {
        if self.story + 1 < self.people.get(self.person)?.stories.len() {
            self.story += 1;
        } else {
            self.person += 1;
            self.story = first_new(self.people.get(self.person)?);
        }
        Some(self)
    }

    /// The one before. The first of all starts over.
    fn prev(mut self) -> Self {
        if self.story > 0 {
            self.story -= 1;
        } else if self.person > 0 {
            self.person -= 1;
            self.story = self.people[self.person].stories.len().saturating_sub(1);
        } else {
            self.again += 1;
        }
        self
    }

    /// Without the one on the screen, at what follows it. `None` if nothing does.
    fn without(mut self) -> Option<Self> {
        let person = self.people.get_mut(self.person)?;
        if self.story < person.stories.len() {
            person.stories.remove(self.story);
        }
        if person.stories.is_empty() {
            self.people.remove(self.person);
            self.story = first_new(self.people.get(self.person)?);
        } else if self.story >= person.stories.len() {
            self.story = 0;
            self.person += 1;
            self.story = first_new(self.people.get(self.person)?);
        }
        Some(self)
    }

    /// Without one story, whichever is on the screen by now.
    fn without_one(mut self, id: Id) -> Option<Self> {
        if self.now().is_some_and(|(_, story)| story.id == id) {
            return self.without();
        }
        let there = self.people.iter().enumerate().find_map(|(at, person)| Some((at, person.stories.iter().position(|story| story.id == id)?)));
        if let Some((person, story)) = there {
            self.people[person].stories.remove(story);
            if person == self.person && story < self.story {
                self.story -= 1;
            }
            if self.people[person].stories.is_empty() {
                self.people.remove(person);
                self.person -= usize::from(person < self.person);
            }
        }
        Some(self)
    }
}

/// Whether something in the outbox is about a story.
fn about_story(action: &Action) -> bool {
    matches!(action, Action::StoryCreate { .. } | Action::StoryDelete { .. })
}

/// The row of stories: on Home one's own first and those of people one follows, on WATCH everyone's.
#[component]
pub fn Stories(#[props(default)] home: bool) -> Element {
    let app = use_app();
    let social = use_social();
    let addresses = use_context::<files::Addresses>();
    let which = usize::from(home);
    let waiting = use_memo(move || app.look(|store| store.outbox()).into_iter().filter(|pending| about_story(&pending.action)).collect::<Vec<Pending>>());
    // How many are still on their way: when one has arrived, the row is asked for again.
    let going = use_memo(move || waiting.read().iter().filter(|pending| pending.failed.is_none()).count());
    let mut failed = use_signal(|| false);
    use_effect(move || {
        let _ = going();
        if (app.status)() != Status::Online {
            return;
        }
        spawn(async move {
            let Some(client) = app.now() else { return };
            let at = now();
            match client.get(Query::Stories { home }).await {
                Ok(Answer::Stories { people, more, files }) => {
                    addresses.take(files);
                    let mut rows = social.stories;
                    rows.write()[which] = Some(Rc::new(Row { people, more, at }));
                    failed.set(false);
                }
                _ => failed.set(true),
            }
        });
    });
    let me = app.account().map(|account| account.id);
    let row = social.stories.read()[which].clone();
    let people = row.as_ref().map(|row| row.current(now())).unwrap_or_default();
    // By account: someone's stories may have run out since the row was drawn.
    let watch = use_callback(move |account: Id| {
        let row = social.stories.peek()[which].clone();
        let Some(row) = row else { return };
        let people = row.current(now());
        let Some(person) = people.iter().position(|person| person.by.account == account) else { return app.say("That story has ended.") };
        let mut viewing = social.viewing;
        viewing.set(Viewing::open(people, person, row.at));
    });
    let mine = people.iter().position(|person| Some(person.by.account) == me);
    let name = app.account().map(|account| account.name).unwrap_or_default();
    let handle_of_mine = handle(&name, &crate::social::home(app));
    // One's own face, which only comes along with a story of one's own.
    let known = social.profiles.read().iter().find(|known| known.name == handle_of_mine).map(|known| known.profile.person.clone());
    use_effect(move || {
        let loaded = social.stories.read()[which].is_some();
        if loaded && !social.profiles.peek().iter().any(|known| known.name == handle_of_mine) {
            let name = handle_of_mine.clone();
            spawn(async move { drop(crate::profile::ask(app, social, addresses, name).await) });
        }
    });
    let own = Person { account: me.unwrap_or(Id(Default::default())), name, display: String::new(), avatar: None, color: None };
    let own = mine.map(|at| people[at].by.clone()).or(known).unwrap_or(own);
    let unsent: Vec<Pending> = waiting().into_iter().filter(|pending| matches!(pending.action, Action::StoryCreate { .. })).collect();
    let sending = unsent.iter().any(|pending| pending.failed.is_none());
    let home_server = crate::social::home(app);
    rsx! {
        section { class: "stories", "aria-label": "Stories",
            ul {
                li { class: "story own",
                    button { r#type: "button", "data-new": if mine.is_some_and(|at| people[at].stories.iter().any(|story| !story.seen)) { "true" }, "data-seen": if mine.is_some() { "true" },
                        "aria-label": if mine.is_some() { "Watch your story" } else { "Add a story" },
                        onclick: move |_| match mine {
                            Some(at) => watch.call(people[at].by.account),
                            None => app.show(Open::NewStory),
                        },
                        span { class: "ring", Face { person: own } }
                        span { class: "name", if sending { "Sending…" } else { "Your story" } }
                    }
                    button { class: "add", r#type: "button", title: "Add a story", "aria-label": "Add to your story", onclick: move |_| app.show(Open::NewStory), Icon { name: "plus" } }
                }
                for person in people.iter().filter(|person| Some(person.by.account) != me).cloned() {
                    li { key: "{person.by.account}", class: "story",
                        button {
                            r#type: "button", "data-seen": "true", "data-new": if person.stories.iter().any(|story| !story.seen) { "true" },
                            "aria-label": "{called(&person.by)}'s story, {new_or_seen(&person)}",
                            onclick: move |_| watch.call(person.by.account),
                            span { class: "ring", Face { person: person.by.clone() } }
                            span { class: "name", {handle(&person.by.name, &home_server)} }
                        }
                    }
                }
            }
            if row.is_none() && failed() {
                p { class: "quiet", "Stories can't be loaded now." }
            }
            for pending in unsent.into_iter().filter(|pending| pending.failed.is_some()) {
                NotAdded { key: "{pending.seq}", pending }
            }
        }
    }
}

fn new_or_seen(person: &StoriesOf) -> &'static str {
    if person.stories.iter().any(|story| !story.seen) { "new" } else { "seen" }
}

/// A story of one's own that didn't arrive.
#[component]
fn NotAdded(pending: Pending) -> Element {
    let app = use_app();
    let Some(code) = pending.failed else { return rsx! {} };
    let seq = pending.seq;
    // One that waited too long isn't offered to be sent: it would be days old, as if it were new.
    let old = code == Code::Conflict && now() - pending.at >= purrlor_core::protocol::STORY_LIFE;
    rsx! {
        p { class: "failed", role: "alert", Icon { name: "warn" }
            if old { "A story waited more than a day, so it wasn't added." } else { "Your story wasn't added. {words::why(code)}" }
            if !old {
                button { class: "link", r#type: "button", onclick: move |_| drop(app.now().map(|client| client.retry(seq))), "Try again" }
            }
            button { class: "link", r#type: "button", onclick: move |_| drop(app.now().map(|client| client.drop_unsent(seq))), "Remove" }
        }
    }
}

/// The stories over everything else, one after another.
#[component]
pub fn StoryViewer() -> Element {
    let social = use_social();
    let open = use_memo(move || social.viewing.read().is_some());
    rsx! {
        if open() {
            Later { what: What::Story }
        }
    }
}

#[component]
pub fn Showing() -> Element {
    let app = use_app();
    let social = use_social();
    let mut viewing = social.viewing;
    let id = use_hook(|| format!("stories-{}", Id::new()));
    let mut paused = use_signal(|| false);
    let mut muted = use_signal(|| false);
    let mut deleting = use_signal(|| false);
    let close = use_callback(move |()| {
        let mut viewing = social.viewing;
        viewing.set(None);
    });
    use_page("dialog", id.clone(), move |_| close.call(()));
    use_page("backstep", "", move |_| close.call(()));
    let step = use_callback(move |forward: bool| {
        let Some(now) = viewing.peek().clone() else { return };
        deleting.set(false);
        paused.set(false);
        viewing.set(if forward { now.next() } else { Some(now.prev()) });
    });
    let lose = use_callback(move |(gone, why): (Id, &'static str)| {
        let Some(now) = viewing.peek().clone() else { return };
        if now.now().is_some_and(|(_, story)| story.id == gone) {
            deleting.set(false);
            paused.set(false);
        }
        viewing.set(now.without_one(gone));
        forget(social, gone);
        if !why.is_empty() {
            app.say(why);
        }
    });
    let seen = use_callback(move |story: Id| {
        let Some(mut now) = viewing.peek().clone() else { return };
        let Some(found) = now.people.iter_mut().flat_map(|person| &mut person.stories).find(|there| there.id == story && !there.seen) else { return };
        found.seen = true;
        viewing.set(Some(now));
        let mut rows = social.stories;
        for row in rows.write().iter_mut().flatten() {
            Rc::make_mut(row).people.iter_mut().flat_map(|person| &mut person.stories).filter(|there| there.id == story).for_each(|there| there.seen = true);
        }
        app.act(Action::StorySeen { story });
    });
    // Gone elsewhere, as from a notification: it doesn't stay over that.
    let from = use_hook(|| app.at.peek().clone());
    use_effect(move || {
        if *app.at.read() != from {
            close.call(());
        }
    });
    let Some(state) = viewing() else { return rsx! {} };
    let Some((by, story)) = state.now().map(|(by, story)| (by.clone(), story.clone())) else { return rsx! {} };
    let mine = app.account().is_some_and(|account| account.id == by.account);
    let person = &state.people[state.person];
    let video = story.file.as_ref().is_some_and(|file| file.shown_as() == Shows::Video);
    let left = (state.at + story.seconds as i64 * 1000 - now()).max(0) / 1000;
    let age = words::ago(story.at, now());
    let count = person.stories.len();
    let key = format!("{}-{}", story.id, state.again);
    let (stage, sid) = (format!("{id}-stage"), story.id);
    let (pausing, asking, keeping, reporting) = (stage.clone(), stage.clone(), stage.clone(), stage.clone());
    let question = format!("{id}-delete");
    let asked = question.clone();
    let pause_icon: &'static str = if paused() { "play" } else { "pause" };
    let unmuting = format!("{id}-video");
    rsx! {
        dialog { id: "{id}", class: "story-viewer", "aria-label": "Story of {called(&by)}",
            div { class: "story-frame",
                div { class: "bars", "aria-hidden": "true",
                    for at in 0..count {
                        span { key: "{key}-{at}", class: "bar", i { "data-bar": if at == state.story { "true" }, "data-done": if at < state.story { "true" } } }
                    }
                }
                header {
                    Face { person: by.clone(), small: true }
                    div { class: "who",
                        b { "{called(&by)}" }
                        span { "{age} · {state.story + 1} of {count}" }
                    }
                    button { class: "plain", r#type: "button", "aria-label": if paused() { "Go on" } else { "Pause" }, title: if paused() { "Go on" } else { "Pause" }, onclick: move |_| page::call("pauseStory", &[json!(pausing)]), Icon { name: pause_icon } }
                    if mine {
                        button { class: "plain", r#type: "button", "aria-label": "Delete this story", title: "Delete", onclick: move |_| {
                            // It doesn't move on while they are asked.
                            if !paused() {
                                page::call("pauseStory", &[json!(asking)]);
                            }
                            deleting.set(true);
                            page::call("enter", &[json!(asked)]);
                        }, Icon { name: "trash" } }
                    }
                    if !mine {
                        button { class: "plain", r#type: "button", "aria-label": "Report this story", title: "Report", onclick: { let what = format!("a story of {}", called(&by)); move |_| {
                            if !paused() {
                                page::call("pauseStory", &[json!(reporting)]);
                            }
                            app.show(Open::Report(Reported::Story { story: sid }, what.clone(), None));
                        } }, Icon { name: "flag" } }
                    }
                    button { class: "plain", r#type: "button", "aria-label": "Close", "data-focus": "true", onclick: move |_| close.call(()), Icon { name: "close" } }
                }
                for key in [key.clone()] {
                    Stage {
                        key: "{key}", id: stage.clone(), video_id: "{id}-video", story: story.clone(), left: left as u64,
                        onnews: move |news: serde_json::Value| {
                            if news["next"] == true {
                                step.call(true);
                            } else if news["prev"] == true {
                                step.call(false);
                            } else if news["gone"] == true {
                                lose.call((sid, "That story has ended."));
                            } else if news["failed"] == true {
                                if *app.status.peek() == Status::Online {
                                    lose.call((sid, "That story can't be shown."));
                                } else {
                                    app.say("Stories can't be loaded while you're offline.");
                                    close.call(());
                                }
                            } else if news["shown"] == true {
                                seen.call(sid);
                            } else if let Some(now) = news["paused"].as_bool() {
                                paused.set(now);
                            } else if let Some(now) = news["muted"].as_bool() {
                                muted.set(now);
                            }
                        },
                    }
                }
                if video && muted() {
                    button { class: "sound-on", r#type: "button", onclick: move |_| { muted.set(false); page::call("sound", &[json!(unmuting)]); }, Icon { name: "muted" } "Turn the sound on" }
                }
                if deleting() {
                    div { id: "{question}", class: "row leaving", role: "alertdialog", "aria-label": "Delete this story?",
                        span { "Delete this story?" }
                        button { class: "wide", r#type: "button", onclick: move |_| {
                            deleting.set(false);
                            if paused() {
                                page::call("pauseStory", &[json!(keeping)]);
                            }
                        }, "Keep it" }
                        button { class: "link danger", r#type: "button", onclick: move |_| async move {
                            if app.settle(Action::StoryDelete { story: sid }).await {
                                lose.call((sid, ""));
                            }
                        }, "Delete it" }
                    }
                }
                nav { class: "story-steps", "aria-label": "Stories",
                    button { class: "plain", r#type: "button", "aria-label": "The one before", onclick: move |_| step.call(false), Icon { name: "back" } }
                    button { class: "plain next", r#type: "button", "aria-label": "The next one", onclick: move |_| step.call(true), Icon { name: "back" } }
                }
            }
        }
    }
}

/// Takes a story out of the rows.
fn forget(social: crate::social::Social, story: Id) {
    let mut rows = social.stories;
    for row in rows.write().iter_mut().flatten() {
        let row = Rc::make_mut(row);
        row.people.iter_mut().for_each(|person| person.stories.retain(|there| there.id != story));
        row.people.retain(|person| !person.stories.is_empty());
    }
}

/// What one story shows. The page keeps its time and hears the presses (`page.js`, `story`).
#[component]
fn Stage(id: String, video_id: String, story: Story, left: u64, onnews: EventHandler<serde_json::Value>) -> Element {
    let about = use_hook(|| json!({ "id": id, "seconds": SHOWN, "left": left }).to_string());
    use_page("story", about, move |news| onnews.call(news));
    let file = story.file.clone();
    let shown = file.as_ref().map(|file| file.shown_as());
    rsx! {
        div { id: "{id}", class: "story-stage", tabindex: "0", "data-picture": if shown == Some(Shows::Picture) { "true" }, "aria-label": "Press on the left for the one before, elsewhere for the next. Hold to pause.",
            if let Some(file) = file {
                StoryFile { key: "{file.media}", media: file.media.clone(), video: shown == Some(Shows::Video), video_id, text: story.text.clone() }
                if !story.text.is_empty() {
                    p { class: "caption", "{story.text}" }
                }
            } else {
                p { class: "story-words", "{story.text}" }
            }
        }
    }
}

#[component]
fn StoryFile(media: String, video: bool, video_id: String, text: String) -> Element {
    let src = files::use_src(media);
    rsx! {
        if video {
            video { id: "{video_id}", src: src(), "playsinline": "true", preload: "auto", "aria-label": "{text}" }
        } else if let Some(src) = src() {
            img { src: "{src}", alt: if text.is_empty() { "Picture" } else { "{text}" }, draggable: "false" }
        }
    }
}

/// A video that someone chose, before it is a story.
#[component]
fn ChosenVideo(file: u64) -> Element {
    use_page("chosen", file.to_string(), |_| {});
    rsx! { video { id: "chosen-{file}", class: "chosen-video", controls: true, "playsinline": "true", preload: "auto", "aria-label": "Your video" } }
}

/// Adding a story: a picture or a video, or only words.
#[component]
pub fn NewStory() -> Element {
    let app = use_app();
    let mut text = use_signal(String::new);
    let files = use_uploads_checked("new-story".into(), 1, false, false, |_, _, one| {
        let kind = one["type"].as_str().unwrap_or("");
        if kind.starts_with("video/") && one["width"].as_u64().unwrap_or(0) == 0 {
            Some(crate::video::unplayable(kind))
        } else {
            (!STORY_FILES.split(',').any(|taken| taken == kind)).then_some("Only a picture or a video can go in a story.")
        }
    });
    let mut leaving = use_signal(|| false);
    let mut leave = move |()| {
        if text.peek().is_empty() && files.peek().is_empty() {
            return app.close();
        }
        leaving.set(true);
        page::call("enter", &[json!("story-leaving")]);
    };
    let file = files.read().first().and_then(|one| one.file.clone());
    let waiting = files.read().iter().any(|one| one.file.is_none());
    let empty = files.read().is_empty();
    let long = text.read().chars().count() > MAX_STORY;
    let nothing = empty && text.read().trim().is_empty();
    rsx! {
        Dialog { title: "Add to your story", onclose: leave,
            div { class: "body social-window",
                if leaving() {
                    div { id: "story-leaving", class: "row leaving", role: "alertdialog", "aria-label": "Your story isn't added",
                        span { "Your story isn't added." }
                        button { class: "wide", r#type: "button", onclick: move |_| leaving.set(false), "Keep editing" }
                        button { class: "link danger", r#type: "button", onclick: move |_| app.close(), "Throw it away" }
                    }
                }
                form { class: "video-form",
                    onsubmit: move |event| {
                        event.prevent_default();
                        if files.peek().iter().any(|one| one.file.is_none()) {
                            return;
                        }
                        let file = files.peek().first().and_then(|one| one.file.clone());
                        let words = text.peek().trim().to_owned();
                        if (file.is_none() && words.is_empty()) || words.chars().count() > MAX_STORY {
                            return;
                        }
                        app.act(Action::StoryCreate { story: Id::new(), text: words, file: file.map(Box::new) });
                        app.close();
                        app.say(if *app.status.peek() == Status::Online { "Added. It stays for a day." } else { "It is added when you're back within a day." });
                    },
                    div { id: "new-story", class: "choose drop",
                        if empty {
                            button { class: "wide", r#type: "button", "data-pick": "new-story", "data-accept": "{STORY_FILES}", "data-one": "true", Icon { name: "attach" } "Choose a picture or a video" }
                        }
                        Chosen { files }
                        for one in files().into_iter().filter(|one| one.failed.is_none() && one.kind.starts_with("video/")) {
                            ChosenVideo { key: "{one.key}", file: one.key }
                        }
                        if let Some(file) = file.filter(|file| file.shown_as() == Shows::Picture) {
                            files::Picture { key: "{file.media}", wide: files::fitted(&file, 240, 240).0, high: files::fitted(&file, 240, 240).1, file }
                        }
                    }
                    div { class: "field",
                        label { r#for: "story-text", if empty { "Text" } else { "Caption" } }
                        textarea { id: "story-text", rows: 3, maxlength: MAX_STORY as i64, oninput: move |event| text.set(event.value()) }
                    }
                    p { class: "quiet", "Everyone on this server can see it, for 24 hours." }
                    div { class: "row",
                        button { class: "link", r#type: "button", onclick: move |_| leave(()), "Cancel" }
                        button { class: "main", disabled: nothing || waiting || long, "Add" }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn people(counts: &[usize], seen: usize) -> Vec<StoriesOf> {
        counts.iter().map(|&count| StoriesOf {
            by: Person { account: Id::new(), name: "@a:x".into(), display: String::new(), avatar: None, color: None },
            stories: (0..count).map(|at| Story { id: Id::new(), at: 0, text: "a".into(), file: None, seen: at < seen, seconds: 100 }).collect(),
        }).collect()
    }

    #[test]
    fn one_persons_after_anothers() {
        let at = |viewing: &Viewing| (viewing.person, viewing.story);
        let viewing = Viewing::open(people(&[2, 3], 1), 0, 0).expect("there is one");
        assert_eq!(at(&viewing), (0, 1));
        let viewing = viewing.next().expect("another person");
        assert_eq!(at(&viewing), (1, 1));
        let viewing = viewing.prev().prev();
        assert_eq!(at(&viewing), (0, 1));
        assert_eq!(at(&viewing.clone().prev()), (0, 0));
        let start = viewing.prev().prev();
        assert_eq!((at(&start), start.again), ((0, 0), 1));
        assert!(Viewing::open(people(&[1], 0), 0, 0).expect("one").next().is_none());
    }

    #[test]
    fn one_that_is_gone_makes_way() {
        let at = |viewing: &Viewing| (viewing.person, viewing.story, viewing.people.len());
        let viewing = Viewing::open(people(&[2, 1], 0), 0, 0).expect("there is one");
        let viewing = viewing.without().expect("one is left");
        assert_eq!(at(&viewing), (0, 0, 2));
        let viewing = viewing.without().expect("the next person");
        assert_eq!(at(&viewing), (0, 0, 1));
        assert!(viewing.without().is_none());
        // The last of a person, with more before it.
        let viewing = Viewing::open(people(&[2, 1], 1), 0, 0).expect("there is one").without().expect("the next person");
        assert_eq!(at(&viewing), (1, 0, 2));
    }

    #[test]
    fn deleting_one_takes_no_other() {
        let viewing = Viewing::open(people(&[2, 1], 0), 0, 0).expect("there is one");
        let (first, second) = (viewing.people[0].stories[0].id, viewing.people[0].stories[1].id);
        // They went on to the next one before the server answered.
        let on = viewing.clone().next().expect("another");
        let on = on.without_one(first).expect("it stays");
        assert_eq!((on.now().map(|(_, story)| story.id), on.story), (Some(second), 0));
        // To the next person, and the one before had only that.
        let far = on.next().expect("another person");
        let there = far.now().map(|(_, story)| story.id);
        let far = far.without_one(second).expect("it stays");
        assert_eq!((far.now().map(|(_, story)| story.id), far.person), (there, 0));
        assert!(far.clone().without_one(Id::new()).is_some_and(|same| same == far));
        assert!(far.without_one(there.expect("one")).is_none());
    }

    #[test]
    fn a_row_drops_what_ran_out() {
        let row = Row { people: people(&[1], 0), more: false, at: 0 };
        assert_eq!((row.current(99_000).len(), row.current(100_000).len()), (1, 0));
    }
}
