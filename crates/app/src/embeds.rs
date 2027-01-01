//! What a message's links show, as the server read them. Nothing here comes from the linked site: pictures are
//! files on the server, and a player's frame is loaded only when someone presses play.
use dioxus::prelude::*;
use purrlor_core::protocol::{Embed, EmbedKind, Id, player_address};

use crate::{files::{Picture, fitted, use_src}, host, state::{Open, use_app}, ui::Icon, words};

/// Whether links have no players here, which a channel can be set to.
#[derive(Clone, Copy)]
pub struct Still(pub Memo<bool>);

/// The one player that is loaded, by message or post, and link.
#[derive(Clone, Copy)]
pub struct Playing(pub Signal<Option<(Id, String)>>);

pub fn provide_playing() {
    let playing = use_signal(|| None);
    use_context_provider(|| Playing(playing));
}

/// Under a message or a post, which is `of`. `onremove` is for whoever wrote it.
#[component]
pub fn Embeds(of: Id, embeds: Vec<Embed>, onremove: Option<EventHandler<String>>) -> Element {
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
    let still = try_use_context::<Still>().is_some_and(|still| still.0());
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
        (_, _, Some(image)) => {
            let (wide, high) = fitted(&image, 400, 300);
            let open = image.clone();
            rsx! { button { class: "view", r#type: "button", "aria-label": "Look at the picture", onclick: move |_| app.show(Open::View(open.clone())), Picture { file: image, wide, high } } }
        }
        _ => rsx! {},
    }
}
