//! What nobody needs in the first moment: windows, and the pages that few begin with. For the browser
//! `dev/web.mjs` cuts all that only `show` leads to out of the program and into a file of its own, which is fetched
//! once the first screen is there. What something else names as well stays in the program, so go through `Later`.
use dioxus::prelude::*;
use purrlor_core::protocol::Id;

use crate::{
    activity::ActivityList, around, builder::EditProfile, calendar::{EventWindow, Events, RemindWindow}, card::{AudienceWindow, QuoteWindow, RepostWindow}, circle::Circle, dms::{DmPeople, KeysWindow, NewDm}, embeds::Ahead, files::Viewer, forward::Forward,
    golive::{GoLive, ShareStream}, likes::LikedBy, manage::{Manage, Part}, marks::{Pins, Versions}, me::{Me, SetUp}, members::MemberCard, music::NowPlaying, news::News, notify::ChannelNotify, old::{OldList, OldTalkView}, profile::{Following, Profile}, reports::{ReportWindow, Reports},
    saved::SavedMessages, search::Search, shell::{Asked, Invited, NewChannel, NewSpace}, sign_in::Connect, space::{ChannelSettings, SpaceSettings}, state::Open, stories::{NewStory, Showing}, stream::StreamScreen, terms::Terms, video::{Edit as EditVideo, Upload}, welcome::Welcome,
};

#[derive(Debug, Clone, PartialEq)]
pub enum What {
    Window(Open),
    Manage(Part),
    Events(Id),
    News(Id),
    Reports(Option<Id>),
    Old(Option<u32>),
    OldTalk(u32),
    Invited(Id, Option<String>),
    Connect,
    /// Someone's profile, a live stream, and what happened.
    Person(String),
    Live(Id),
    Activity,
    /// The stories over everything else.
    Story,
    /// What the links in the box will show: `embeds::Ahead`.
    Ahead(Option<Id>, Signal<String>, Signal<Vec<String>>),
    /// The same in a post.
    InPost(Signal<String>, Signal<Vec<String>>),
    /// Setting up the second step that the server asks for.
    SetUp(EventHandler<()>),
    /// What a browser shows to someone who isn't signed in.
    #[cfg(target_family = "wasm")]
    Visitor(EventHandler<()>),
    #[cfg(target_family = "wasm")]
    SignIn(EventHandler<()>),
}

#[component]
pub fn Later(what: What) -> Element {
    #[cfg(target_family = "wasm")]
    {
        let there = use_resource(|| LATER.load());
        if let Ok(shown) = LATER.call(what.clone()) {
            return shown;
        }
        let missing = there() == Some(false);
        let words = rsx! {
            p { "This part of Purrlor couldn't be fetched. Purrlor may have been updated: reload the page." }
            button { class: "main", r#type: "button", onclick: move |_| crate::host::reload(), "Reload" }
        };
        match what {
            What::Window(_) if missing => {
                let mut open = crate::state::use_app().open;
                rsx! { crate::ui::Dialog { title: "Not here", onclose: move |()| open.set(None), {words} } }
            }
            // It takes a moment, and only once.
            What::Window(_) | What::Ahead(..) | What::InPost(..) | What::Story => rsx! {},
            _ if missing => rsx! { crate::sign_in::Gate { title: "Not here", {words} } },
            _ => rsx! { crate::ui::Spinner {} },
        }
    }
    #[cfg(not(target_family = "wasm"))]
    show(what)
}

/// Fetches it, once the first screen is there.
pub fn use_later() {
    #[cfg(target_family = "wasm")]
    use_future(|| async {
        purrlor_core::sleep(std::time::Duration::from_secs(1)).await;
        LATER.load().await;
    });
}

#[cfg(target_family = "wasm")]
static LATER: wasm_split::LazyLoader<What, Element> = wasm_split::lazy_loader!(extern "later" fn show(what: What) -> Element);

fn show(what: What) -> Element {
    match what {
        What::Window(open) => window(open),
        What::Manage(part) => rsx! { Manage { part } },
        What::Events(space) => rsx! { Events { space } },
        What::News(space) => rsx! { News { space } },
        What::Reports(space) => rsx! { Reports { space } },
        What::Old(open) => rsx! { OldList { open } },
        What::OldTalk(at) => rsx! { OldTalkView { at } },
        What::Invited(invite, server) => rsx! { Invited { invite, server } },
        What::Connect => rsx! { Connect {} },
        What::Person(name) => rsx! { Profile { name } },
        What::Live(id) => rsx! { StreamScreen { id } },
        What::Activity => rsx! { ActivityList {} },
        What::Story => rsx! { Showing {} },
        What::Ahead(space, text, bare) => rsx! { Ahead { space, text, bare } },
        What::InPost(text, bare) => rsx! { Ahead { post: true, text, bare } },
        What::SetUp(ondone) => rsx! { SetUp { ondone } },
        #[cfg(target_family = "wasm")]
        What::Visitor(onin) => rsx! { crate::visitor::Public { onin } },
        #[cfg(target_family = "wasm")]
        What::SignIn(onin) => rsx! { crate::sign_in::SignIn { onin } },
    }
}

fn window(open: Open) -> Element {
    match open {
        Open::NewSpace => rsx! { NewSpace {} },
        Open::NewChannel(space, parent) => rsx! { NewChannel { space, parent } },
        Open::Space(space) => rsx! { SpaceSettings { space } },
        Open::Channel(space, channel) => rsx! { ChannelSettings { space, channel } },
        Open::Member(space, account) => rsx! { MemberCard { space, account } },
        Open::Notify(space, channel) => rsx! { ChannelNotify { space, channel } },
        Open::Me => rsx! { Me {} },
        Open::Welcome => rsx! { Welcome {} },
        Open::Music => rsx! { NowPlaying {} },
        Open::Status => rsx! { around::StatusWindow {} },
        Open::NewDm => rsx! { NewDm {} },
        Open::Saved => rsx! { SavedMessages {} },
        Open::Reminders => rsx! { SavedMessages { reminders: true } },
        Open::Remind(space, channel, message) => rsx! { RemindWindow { space, channel, message } },
        Open::Event(space, event) => rsx! { EventWindow { space, event } },
        Open::Dm(space) => rsx! { DmPeople { key: "{space}", space } },
        Open::Keys => rsx! { KeysWindow {} },
        Open::Ask(ask) => rsx! { Asked { ask } },
        Open::Forward(message, from) => rsx! { Forward { message: *message, from } },
        Open::View(file) => rsx! { Viewer { key: "{file.media}", file } },
        Open::Search(space, channel) => rsx! { Search { space, channel } },
        Open::Repost(post) => rsx! { RepostWindow { key: "{post.id}", post } },
        Open::Quote(remark) => rsx! { QuoteWindow { key: "{remark.comment.id}", remark } },
        Open::Audience(post) => rsx! { AudienceWindow { key: "{post.id}", post } },
        Open::EditProfile => rsx! { EditProfile {} },
        Open::EditPage => rsx! { EditProfile { page: true } },
        Open::TryLook(look) => rsx! { EditProfile { look } },
        Open::Circle(person, following) => rsx! { Circle { key: "{person.account}-{following}", person, following } },
        Open::Following => rsx! { Following {} },
        Open::Likes(post, comment) => rsx! { LikedBy { post, comment } },
        Open::Upload => rsx! { Upload {} },
        Open::EditVideo(post) => rsx! { EditVideo { key: "{post.id}", post } },
        Open::NewStory => rsx! { NewStory {} },
        Open::GoLive => rsx! { GoLive {} },
        Open::ShareStream(stream, title) => rsx! { ShareStream { stream, title } },
        Open::Pins(space, channel) => rsx! { Pins { key: "{channel}", space, channel } },
        Open::Versions(space, channel, message) => rsx! { Versions { space, channel, message } },
        Open::Terms => rsx! { Terms { onclose: move |()| crate::state::use_app().close() } },
        Open::Report(about, what, text) => rsx! { ReportWindow { about, what, text } },
    }
}
