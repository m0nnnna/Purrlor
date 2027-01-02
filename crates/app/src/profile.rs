//! Someone's profile: who they say they are, their posts, their pictures and the page they made. One's own can
//! be changed, and there is the list of whom and which Spaces one follows.
use std::rc::Rc;

use dioxus::prelude::*;
use purrlor_core::{Status, protocol::{Answer, Code, Feed, InSpace, Person, Post, Profile as Theirs, Query, Reported, is_color}};

use crate::{
    card::Card, dms, feed::FeedList, people::BlockButton, files, live::{self, LiveNow, Past}, social::{Face, Portrait, Known, Show, Social, To, Who, called, handle, home, use_social},
    state::{App, At, Open, use_app}, host, themed::{On, Parts, Themed, is_empty, use_pointed}, ui::{Dialog, Icon}, words, write::Compose,
};

const TABS: [&str; 5] = ["Posts", "Pictures", "Videos", "Likes", "Page"];

/// A colour as it is safe to put in a style: `#rrggbb` and nothing else.
pub fn colour(color: &str) -> Option<&str> {
    is_color(color).then_some(color)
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
    // A link to something on their page opens that.
    let whose = name.clone();
    let mut linked = use_signal(|| false);
    use_pointed(&name, move || linked.set(true));
    use_effect(move || {
        // Once it is there, and only once: then they may go to another tab.
        if linked() && known.read().is_some() {
            linked.set(false);
            let mut profiles = social.profiles;
            if let Some(known) = profiles.write().iter_mut().find(|known| known.name == whose) {
                known.tab = "Page";
            }
        }
    });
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
    let on_air = theirs.read().as_ref().is_some_and(|lists| lists.live.iter().any(|stream| stream.now.live));
    let head = rsx! {
        Head { profile: profile.clone(), own, on_air }
        if own && profile.hidden {
            div { class: "brought", role: "note",
                p { b { "An admin has hidden your page." } " Everyone else sees only your plain profile, until an admin shows it again." }
            }
        }
        if own && profile.brought {
            div { class: "brought", role: "note",
                p { b { "Your page came with you." } " Its look, pictures, music and guestbook are from the old Purrlor. Have a look at it in the new editor, which can do more." }
                button { class: "main", r#type: "button", onclick: move |_| app.show(Open::EditProfile), "Look it over" }
            }
        }
        LiveNow { list: theirs }
        div { class: "places", role: "group", "aria-label": "What to show",
            for name in TABS.into_iter().filter(|name| own || *name != "Likes" && (*name != "Page" || !is_empty(&profile.page))) {
                button { key: "{name}", class: if name == "Page" { "page-tab" }, r#type: "button", "aria-pressed": if tab == name { "true" } else { "false" },
                    onclick: {
                        let who = known.name.clone();
                        move |_| {
                            // It is as new as when it is opened.
                            if name == "Likes" {
                                social.forget(Feed::Liked);
                            }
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
    let pinned = profile.pinned.clone().filter(|_| tab == TABS[0]).map(Rc::<Post>::from);
    let about = On::of(app, &profile.person, false);
    if tab == "Page" {
        return rsx! {
            Themed { style: profile.style.clone(), page: profile.page.clone(), about, parts_shown: true,
                div { class: "feed", tabindex: "0", role: "region", "aria-label": "Their page",
                    div { class: "column",
                        {head}
                        if is_empty(&profile.page) {
                            p { class: "nothing quiet", if own { "Your page is empty. Edit your profile to add to it." } else { "Their page is empty." } }
                        }
                        Parts { page: profile.page.clone() }
                    }
                }
            }
        };
    }
    let (show, label, empty) = match tab {
        "Pictures" => (Show::Files, "Their pictures", "No pictures or videos here."),
        "Videos" => (Show::Videos, "Their videos", "No videos here."),
        "Likes" => (Show::All, "Posts you like", "Posts you like show here. Only you can see this."),
        _ => (Show::All, "Their posts", "No posts here."),
    };
    rsx! {
        Themed { style: profile.style.clone(), page: profile.page.clone(), about,
            // A list of one, so that each tab has its own.
            for key in [format!("{person}-{tab}")] {
                FeedList { key: "{key}", feed: if tab == "Likes" { Feed::Liked } else { Feed::Person(person) }, show, grid: matches!(show, Show::Videos | Show::Files), label, empty, but: pinned.as_ref().map(|post| post.id),
                    below: (show == Show::Videos).then(|| rsx! { Past { list: theirs, account: person } }),
                    {head.clone()}
                    if own && tab == TABS[0] {
                        Compose {}
                    }
                    if let Some(post) = pinned.clone() {
                        p { class: "pinned-post", Icon { name: "pin" } "Pinned" }
                        Card { post }
                    }
                    if own && show == Show::Videos {
                        button { class: "wide upload", r#type: "button", onclick: move |_| app.show(Open::Upload), Icon { name: "upload" } "Put a video on WATCH" }
                    }
                }
            }
        }
    }
}

/// Copies the link to someone's profile, or shares it. Their own may not be for everyone yet, which they are told.
#[component]
pub fn ShareButton(person: Person, #[props(default)] own: bool) -> Element {
    let app = use_app();
    let share = move |_| {
        let (place, title) = (At::Person(handle(&person.name, &home(app))), called(&person));
        async move {
            if app.hand_on(&place, &title).await && own && host::request("GET", "auth/public-page", None).await.is_ok_and(|answer| answer["on"] == false && answer["shut"] != true) {
                app.say("Only people who are signed in can open it, until you show your page to everyone. That is under “Edit profile”.");
            }
        }
    };
    rsx! { button { class: "wide", r#type: "button", title: "Copy or share the link", onclick: share, Icon { name: "copy" } "Share" } }
}

/// That someone is live, beside their name.
#[component]
pub fn OnAir() -> Element {
    rsx! { span { class: "on-air", "LIVE" } }
}

/// Who it is. `trying` is for how it will look.
#[component]
pub(crate) fn Head(profile: Rc<Theirs>, own: bool, #[props(default)] trying: bool, #[props(default)] on_air: bool) -> Element {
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
            // The one that will be, not the one that is.
            if let (true, Some(media)) = (trying, person.avatar.clone()) {
                Portrait { key: "{media}", media, name: person.name.clone(), small: false }
            } else if trying {
                span { class: "avatar", style: "--hue:{words::hue(&person.name)}", "aria-hidden": "true", {words::initials(&person.name)} }
            } else {
                Face { person: person.clone() }
            }
            div { class: "names",
                h3 {
                    {called(&person)} " " {crate::everyone::badges(app, &person.name)}
                    if on_air { " " OnAir {} }
                }
                p { class: "quiet", "@{handle(&person.name, &home(app))}" }
            }
            if !trying {
                div { class: "buttons",
                    if own {
                        button { class: "wide", r#type: "button", onclick: move |_| app.show(Open::EditProfile), "Edit profile" }
                        button { class: "wide", r#type: "button", onclick: move |_| app.show(Open::Following), "Who you follow" }
                        if streams() {
                            button { class: "wide", r#type: "button", onclick: move |_| app.show(Open::GoLive), Icon { name: "live" } "Go live" }
                        }
                        ShareButton { person: person.clone(), own: true }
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
                        ShareButton { person: person.clone() }
                        if let Some(look) = profile.style.as_deref() {
                            button { class: "link", r#type: "button", title: "Opens the editor of your own page with the look of this one", onclick: { let look = Rc::new(look.clone()); move |_| app.show(Open::TryLook(look.clone())) }, "Use this look" }
                        }
                        button { class: "link", r#type: "button", onclick: { let who = called(&person); move |_| app.show(Open::Report(Reported::Person { account }, who.clone(), None)) }, "Report" }
                        BlockButton { account, name: person.name.clone() }
                    }
                }
            }
            if !trying {
                Numbers { profile: profile.clone(), own }
            }
            crate::around::Standing { name: profile.person.name.clone() }
            if !profile.bio.is_empty() {
                p { class: "bio", "{profile.bio}" }
            }
        }
    }
}

/// How many follow them, how many they follow, and whether they take commissions.
#[component]
fn Numbers(profile: Rc<Theirs>, own: bool) -> Element {
    let app = use_app();
    let person = profile.person.clone();
    let taking = crate::commissions::taking(&profile.page);
    let number = |count: Option<i64>, following: bool| {
        let Some(count) = count else { return rsx! {} };
        let (person, what) = (person.clone(), if following { "Following" } else if count == 1 { "Follower" } else { "Followers" });
        // What one follows oneself is a list one can change, with the Spaces.
        rsx! { button { class: "link", r#type: "button", onclick: move |_| app.show(if own && following { Open::Following } else { Open::Circle(person.clone(), following) }), b { "{count}" } " {what}" } }
    };
    rsx! {
        div { class: "numbers",
            {number(profile.follows, true)}
            {number(profile.followers, false)}
            if let Some(taking) = taking {
                crate::commissions::Sign { taking }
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
                p { class: "quiet", "What they post shows in your feed. They are told once that you follow them." }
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
                    if spaces.is_empty() && follows.open.is_empty() {
                        p { class: "quiet", "You're in no Spaces yet." }
                    }
                    ul { class: "things",
                        for space in spaces {
                            li { key: "{space.id}",
                                To { at: At::Feed(Feed::Space(space.id)), class: "who-wrote", b { "{space.name}" } }
                                button { class: "link", r#type: "button", "aria-pressed": if follows.spaces.contains(&space.id) { "true" } else { "false" }, "aria-label": "Follow {space.name}",
                                    onclick: {
                                        let follows = follows.spaces.contains(&space.id);
                                        move |_| async move { social.follow_space(app, InSpace { id: space.id, name: String::new() }, None, !follows).await }
                                    },
                                    if follows.spaces.contains(&space.id) { "Unfollow" } else { "Follow" }
                                }
                            }
                        }
                        // From outside: what such a Space posts shows in the feed only.
                        for space in follows.open.iter().cloned() {
                            li { key: "{space.id}",
                                b { class: "who-wrote", if space.name.is_empty() { "A Space that doesn't show its posts now" } else { "{space.name}" } }
                                button { class: "link", r#type: "button", "aria-label": "Stop following {space.name}",
                                    onclick: move |_| {
                                        let space = space.clone();
                                        async move { social.follow_space(app, space, None, false).await }
                                    },
                                    "Unfollow"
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
}
