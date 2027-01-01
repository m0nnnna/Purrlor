//! The server's Terms of Service, in a window, and where getting in says that they count. `docs/server.md`.
use dioxus::prelude::*;
use serde_json::json;

use crate::{host, page, ui::Dialog};

/// What the server has written. The page makes it anew from what it knows (`terms` in `web/page.js`): nothing of it
/// can run here, whatever server it is.
#[component]
pub fn Terms(onclose: EventHandler<()>) -> Element {
    let id = use_hook(|| format!("terms-{}", purrlor_core::protocol::Id::new()));
    let found = use_resource(|| async { host::request("GET", "terms", None).await.ok().and_then(|answer| answer["html"].as_str().map(str::to_owned)) });
    let own = format!("{}/terms.html", host::origin());
    use_effect({
        let id = id.clone();
        move || {
            if let Some(Some(html)) = &*found.read() {
                page::call("terms", &[json!(id), json!(html), json!(host::origin())]);
            }
        }
    });
    rsx! {
        Dialog { title: "Terms of Service", wide: true, onclose,
            div { class: "body", tabindex: "0",
                match &*found.read() {
                    None => rsx! { p { class: "quiet", role: "status", "Loading…" } },
                    Some(None) => rsx! { p { class: "wrong", role: "alert", "This server's terms can't be shown now. Try again later." } },
                    Some(Some(_)) => rsx! { div { id: "{id}", class: "terms" } },
                }
                a { class: "link", href: "{own}", target: "_blank", rel: "noopener noreferrer", "Open them as a page" }
            }
        }
    }
}

/// Under the way in: what one agrees to, and where to read it.
#[component]
pub fn Agreed(lead: String, onread: EventHandler<()>) -> Element {
    rsx! { p { class: "quiet agreed", "{lead} " button { class: "link", r#type: "button", onclick: move |_| onread.call(()), "Terms of Service" } "." } }
}
