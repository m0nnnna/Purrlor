//! What a message's links show, as the server read them. Nothing here comes from the linked site: pictures are
//! files on the server, and a player's frame is loaded only when someone presses play.
use std::{collections::BTreeMap, time::Duration};

use dioxus::prelude::*;
use purrlor_core::{protocol::{Action, Answer, Embed, EmbedKind, Id, LinksAs, MAX_EMBEDS, Previews, Query, is_carried, player_address}, sleep, text};

use crate::{files::{Picture, fitted, use_src}, host, state::{App, Open, use_app}, ui::{Icon, Switch}, words};

/// Whether links have no players here, which a channel can be set to.
#[derive(Clone, Copy)]
pub struct Still(pub Memo<bool>);

/// The one player that is loaded, by message or post, and link.
#[derive(Clone, Copy)]
pub struct Playing(pub Signal<Option<(Id, String)>>);

/// What this person chose about links.
#[derive(Clone, Copy)]
struct Chosen(Memo<Previews>);

pub fn provide_playing() {
    let app = use_app();
    let playing = use_signal(|| None);
    use_context_provider(|| Playing(playing));
    let chosen = use_memo(move || app.look(|store| store.previews()));
    use_context_provider(|| Chosen(chosen));
}

fn use_previews() -> Previews {
    try_use_context::<Chosen>().map(|chosen| (chosen.0)()).unwrap_or_default()
}

/// How one's own screens show links, in the settings.
#[component]
pub fn LinksShown() -> Element {
    let app = use_app();
    let now = use_previews();
    rsx! {
        fieldset { class: "looks", legend { "Links in messages and posts" }
            for (show, name) in [(LinksAs::All, "Everything"), (LinksAs::Cards, "Cards, no players"), (LinksAs::Links, "Only the link")] {
                button { key: "{name}", r#type: "button", "aria-pressed": if now.show == show { "true" } else { "false" }, onclick: move |_| app.act(Action::PreviewsSet(Previews { show, ..now })), "{name}" }
            }
        }
        p { class: "quiet", "The same on all your devices. A player loads nothing from its site until you press play." }
    }
}

/// Whether links one sends in DMs have a preview, in the settings.
#[component]
pub fn LinksInDms() -> Element {
    let app = use_app();
    let now = use_previews();
    rsx! {
        Switch { label: "Previews of links you send in DMs", hint: "Off, such links stay plain. On, this server looks them up to make the preview, so it learns of those links, but never of the rest of the message. The preview is encrypted with your message, and whoever reads it asks for nothing.", on: now.dms,
            onchange: move |dms| app.act(Action::PreviewsSet(Previews { dms, ..now }))
        }
    }
}

/// Nobody types an address this slowly. Until then one that is still being written isn't looked up.
const THOUGHT: Duration = Duration::from_millis(2500);

/// Above the box, what the links in it will show. One that is taken out goes to `bare`, until the message is sent.
/// `space` is where it is written, unless that is a `post` or a DM: there the server only looks for whoever allowed it.
#[component]
pub fn Ahead(space: Option<Id>, #[props(default)] post: bool, text: Signal<String>, bare: Signal<Vec<String>>) -> Element {
    let app = use_app();
    let previews = use_previews();
    let wanted = previews.show != LinksAs::Links && (space.is_some() || post || previews.dms);
    let mut links = use_signal(Vec::<String>::new);
    // None while the server looks, and then what it found, if anything.
    let looked = use_signal(BTreeMap::<String, Option<Option<Embed>>>::new);
    let mut before = use_hook(|| CopyValue::new(None::<usize>));
    let mut turn = use_hook(|| CopyValue::new(0));
    use_effect(move || {
        let said = text();
        let length = said.chars().count();
        // What is pasted or was there already is whole.
        let typed = before.replace(Some(length)).is_some_and(|before| length.abs_diff(before) < 3);
        let now = turn() + 1;
        turn.set(now);
        spawn(async move {
            sleep(Duration::from_millis(500)).await;
            if turn() != now {
                return;
            }
            let all: Vec<String> = text::links(&said).into_iter().take(MAX_EMBEDS).collect();
            let unsure = |link: &String| typed && said.ends_with(link.as_str()) && !looked.peek().contains_key(link);
            if all.iter().any(unsure) {
                let sure: Vec<String> = all.iter().filter(|link| !unsure(link)).cloned().collect();
                links.set(sure.clone());
                look(app, (space, post), sure, looked).await;
                sleep(THOUGHT).await;
                if turn() != now {
                    return;
                }
            }
            links.set(all.clone());
            look(app, (space, post), all, looked).await;
        });
    });
    let shown: Vec<(String, Option<Embed>)> = if wanted {
        let (looked, bare) = (looked.read(), bare.read());
        links.read().iter().filter(|link| !bare.contains(link)).filter_map(|link| match looked.get(link)? {
            Some(None) => None,
            Some(found) => Some((link.clone(), found.clone())),
            None => Some((link.clone(), None)),
        }).collect()
    } else {
        Vec::new()
    };
    if shown.is_empty() {
        return rsx! {};
    }
    rsx! {
        ul { class: "ahead", "aria-label": "What the links will show",
            for (link, embed) in shown {
                li { key: "{link}",
                    if let Some(image) = embed.as_ref().and_then(|embed| embed.image.clone()) {
                        Picture { file: image, wide: 56, high: 42 }
                    }
                    span {
                        b { {embed.as_ref().map_or("Getting a preview…".into(), |embed| [&embed.title, &embed.author, &embed.description].into_iter().find(|text| !text.is_empty()).cloned().unwrap_or_else(|| site(&link).into()))} }
                        small { {embed.as_ref().map(|embed| &*embed.site).filter(|site| !site.is_empty()).unwrap_or_else(|| site(&link)).to_owned()} }
                    }
                    button { class: "plain", r#type: "button", title: "Send without this preview", "aria-label": "Send without the preview of {link}", onclick: { let link = link.clone(); move |_| bare.write().push(link.clone()) }, Icon { name: "close" } }
                }
            }
        }
    }
}

/// Asks the server what these links say, each once.
async fn look(app: App, (space, post): (Option<Id>, bool), mut links: Vec<String>, mut looked: Signal<BTreeMap<String, Option<Option<Embed>>>>) {
    let previews = app.look(|store| store.previews());
    links.retain(|link| !looked.peek().contains_key(link));
    let Some(client) = app.now().filter(|_| !links.is_empty() && previews.show != LinksAs::Links && (space.is_some() || post || previews.dms)) else { return };
    looked.write().extend(links.iter().map(|link| (link.clone(), None)));
    let embeds = match client.get(Query::LinksLook { links: links.clone(), space, post }).await {
        Ok(Answer::LinksLook { embeds }) => embeds,
        _ => Vec::new(),
    };
    looked.write().extend(links.into_iter().map(|link| {
        let found = embeds.iter().find(|embed| embed.url == link).cloned();
        (link, Some(found))
    }));
}

/// `cats.example` of a link to somewhere there.
fn site(link: &str) -> &str {
    let rest = link.split_once("://").map_or(link, |(_, rest)| rest);
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    host.strip_prefix("www.").unwrap_or(host)
}

/// Under a message or a post, which is `of`. `onremove` is for whoever wrote it.
#[component]
pub fn Embeds(of: Id, embeds: Vec<Embed>, onremove: Option<EventHandler<String>>) -> Element {
    if use_previews().show == LinksAs::Links {
        return rsx! {};
    }
    rsx! {
        for embed in embeds {
            Card { key: "{embed.url}", of, embed, onremove }
        }
    }
}

#[component]
fn Card(of: Id, embed: Embed, onremove: Option<EventHandler<String>>) -> Element {
    let mut shown = use_signal(|| false);
    let covered = embed.sensitive && !shown();
    let style = if embed.color.len() == 7 { format!("border-inline-start-color:{}", embed.color) } else { String::new() };
    let url = embed.url.clone();
    let plain = matches!(embed.kind, EmbedKind::Image | EmbedKind::Video | EmbedKind::Audio);
    rsx! {
        div { class: if plain { "embed bare" } else { "embed" }, style, "data-kind": "{embed.kind:?}",
            if !plain {
                div { class: "about",
                    if !embed.site.is_empty() {
                        small { "{embed.site}" }
                    }
                    if !embed.author.is_empty() {
                        span { class: "by",
                            if let Some(avatar) = embed.avatar.clone() {
                                Picture { file: avatar, wide: 20, high: 20 }
                            }
                            b { "{embed.author}" }
                            small { "{embed.handle}" }
                        }
                    }
                    if !embed.title.is_empty() {
                        a { class: "title", href: "{embed.url}", target: "_blank", rel: "noopener noreferrer nofollow", "{embed.title}" }
                    }
                    if !embed.description.is_empty() {
                        p { "{embed.description}" }
                    }
                    if let Some(at) = embed.published {
                        small { {words::moment(at, purrlor_core::now())} }
                    }
                }
            }
            if covered {
                button { class: "covered", r#type: "button", onclick: move |_| shown.set(true), "Sensitive. Press to show." }
            } else {
                Media { of, embed: embed.clone() }
            }
            if let Some(onremove) = onremove {
                button { class: "plain remove", r#type: "button", title: "Remove this preview", "aria-label": "Remove this preview", onclick: move |_| onremove.call(url.clone()), Icon { name: "close" } }
            }
        }
    }
}

#[component]
pub fn Media(of: Id, embed: Embed) -> Element {
    let app = use_app();
    let mut playing = use_context::<Playing>().0;
    let file = use_src(embed.media.as_ref().map(|file| file.media.clone()).unwrap_or_default());
    let still = try_use_context::<Still>().is_some_and(|still| still.0()) | (use_previews().show == LinksAs::Cards);
    let playable = embed.player.is_some() || matches!(embed.kind, EmbedKind::Video | EmbedKind::Audio);
    if still && playable {
        return match embed.image.clone() {
            Some(image) => rsx! { a { class: "still", href: "{embed.url}", target: "_blank", rel: "noopener noreferrer nofollow", "aria-label": "{embed.title}", Picture { file: image, wide: 400, high: 225 } } },
            None => rsx! { a { href: "{embed.url}", target: "_blank", rel: "noopener noreferrer nofollow", "{embed.url}" } },
        };
    }
    if let Some(player) = embed.player.clone() {
        // The table is the only place a frame's address comes from.
        let Some(address) = player_address(&player, &host::host_name()) else { return rsx! {} };
        let here = (of, embed.url.clone());
        let low = matches!(player.provider.as_str(), "spotify" | "soundcloud");
        let class = if low { "player low" } else { "player" };
        let title = if embed.title.is_empty() { embed.site.clone() } else { embed.title.clone() };
        return rsx! {
            div { class,
                if *playing.read() == Some(here.clone()) {
                    iframe {
                        src: "{address}", title: "{title}",
                        "sandbox": "allow-scripts allow-same-origin allow-popups allow-popups-to-escape-sandbox allow-presentation",
                        "allow": "autoplay; encrypted-media; fullscreen; picture-in-picture",
                        // The players of some sites won't start without knowing which site they are on.
                        "referrerpolicy": "strict-origin-when-cross-origin",
                    }
                } else {
                    button { r#type: "button", "aria-label": "Play {title}", onclick: move |_| playing.set(Some(here.clone())),
                        if let Some(image) = embed.image.clone() {
                            Picture { file: image, wide: 400, high: if low { 100 } else { 225 } }
                        }
                        span { class: "go", Icon { name: "play" } }
                    }
                }
            }
        };
    }
    match (embed.kind, embed.media.clone(), embed.image.clone()) {
        (EmbedKind::Video, Some(media), poster) => {
            let (wide, high) = fitted(poster.as_ref().unwrap_or(&media), 400, 300);
            rsx! { video { class: "video", style: "width:{wide}px;aspect-ratio:{wide}/{high}", src: file(), controls: true, preload: "metadata", "playsinline": "true" } }
        }
        (EmbedKind::Audio, Some(_), _) => rsx! { audio { src: file(), controls: true, preload: "none" } },
        // What came inside a message is small, and there is no larger one to look at here.
        (_, _, Some(image)) if is_carried(&image.media) => {
            let (wide, high) = fitted(&image, 400, 300);
            rsx! { a { class: "still", href: "{embed.url}", target: "_blank", rel: "noopener noreferrer nofollow", "aria-label": if embed.title.is_empty() { "{embed.url}" } else { "{embed.title}" }, Picture { file: image, wide, high } } }
        }
        (_, _, Some(image)) => {
            let (wide, high) = fitted(&image, 400, 300);
            let open = image.clone();
            rsx! { button { class: "view", r#type: "button", "aria-label": "Look at the picture", onclick: move |_| app.show(Open::View(open.clone())), Picture { file: image, wide, high } } }
        }
        _ => rsx! {},
    }
}
