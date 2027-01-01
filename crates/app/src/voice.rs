//! Voice messages: recording one in the page (`page.js`, `record`) and playing one.
use dioxus::prelude::*;
use purrlor_core::protocol::{Action, File, Id, MAX_VOICE, Voice};
use serde_json::json;

use crate::{call::use_calls, page::{self, use_page}, state::use_app, ui::Icon, upload::use_uploads};

/// `2:05`
pub fn time(ms: i64) -> String {
    let seconds = ms.max(0) / 1000;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// In place of the box to write in, from the moment the microphone is asked for until it is sent or thrown away.
#[component]
pub fn Recorder(space: Id, channel: Id, thread: Option<Id>, reply: Signal<Option<Id>>, dm: bool, onend: EventHandler<()>) -> Element {
    let app = use_app();
    let id = format!("voice-{}", thread.unwrap_or(channel));
    let input = use_calls().input();
    let mut files = use_uploads(id.clone(), 1, dm);
    // Milliseconds, once it records.
    let mut at = use_signal(|| None::<i64>);
    let mut over = use_signal(|| false);
    let mut reply = reply;
    use_page("record", json!({ "id": id, "input": input }).to_string(), move |news| {
        if let Some(why) = news["failed"].as_str() {
            app.say_bad(match why {
                "denied" => "The microphone isn't allowed. Allow it for this page in your browser's settings.",
                "missing" => "No microphone was found.",
                _ => "Nothing could be recorded here.",
            });
            onend.call(());
        } else if let Some(now) = news["at"].as_i64() {
            at.set(Some(now));
        }
    });
    use_effect(move || {
        let file = files.read().first().and_then(|one| one.file.clone());
        let Some(file) = file else { return };
        app.act(Action::MessageSend { space, channel, message: Id::new(), text: String::new(), reply: reply.take(), thread, poll: None, files: vec![file], secret: None, nsfw: false });
        files.write().clear();
        onend.call(());
    });
    let failed = files.read().first().and_then(|one| one.failed.clone());
    let end = at().is_some_and(|at| at >= i64::from(MAX_VOICE));
    rsx! {
        div { id: "{id}", class: "box recorder", "data-only": "true", "data-secret": if dm { "true" }, role: "group", "aria-label": "Recording a voice message",
            button { class: "tool", r#type: "button", title: "Throw it away", "aria-label": "Throw the recording away", onclick: move |_| onend.call(()), Icon { name: "trash" } }
            p { role: "status",
                if let Some(failed) = failed {
                    span { class: "wrong", "{failed}" }
                } else if over() {
                    "Sending…"
                } else if let Some(at) = at() {
                    i { "aria-hidden": "true", "data-on": if !end { "true" } }
                    b { {time(at)} }
                    if end { small { "That is as long as one can be." } }
                } else {
                    "Waiting for the microphone…"
                }
            }
            button { class: "send", r#type: "button", title: "Send", "aria-label": "Send the recording", disabled: over() || at().is_none(),
                onclick: move |_| {
                    over.set(true);
                    page::call("recorded", &[json!(id)]);
                },
                Icon { name: "send" }
            }
        }
    }
}

/// One in a message. `src` is where it can be played from, and `onwant` has it fetched if that takes asking.
#[component]
pub fn Player(file: File, voice: Voice, src: Option<String>, failed: bool, onwant: EventHandler<()>) -> Element {
    let id = use_hook(|| format!("spoken-{}", Id::new()));
    let (mut at, mut on, mut wanted) = (use_signal(|| 0i64), use_signal(|| false), use_signal(|| false));
    use_page("spoken", id.clone(), move |news| {
        at.set(news["at"].as_i64().unwrap_or(0));
        on.set(news["on"].as_bool().unwrap_or(false));
    });
    // It was asked for before it was there.
    use_effect({
        let id = id.clone();
        use_reactive!(|src| if src.is_some() && *wanted.peek() {
            wanted.set(false);
            page::call("speak", &[json!(id)]);
        })
    });
    let length = i64::from(voice.length);
    let part = at() as f64 / length.max(1) as f64;
    let bars = voice.bars();
    let reached = (part * bars.len() as f64) as usize;
    let to = { let id = id.clone(); move |part: f64| page::call("speakFrom", &[json!(id), json!(part.clamp(0.0, 1.0)), json!(length)]) };
    let there = src.is_some();
    let (word, icon) = if on() { ("Pause", "pause") } else { ("Play", "play") };
    rsx! {
        div { class: "spoken", role: "group", "aria-label": "Voice message, {time(length)}",
            audio { id: "{id}", src, preload: "none" }
            button { class: "tool", r#type: "button", title: "{word}", "aria-label": "{word} the voice message", disabled: failed || wanted(),
                onclick: {
                    let id = id.clone();
                    move |_| if there { page::call("speak", &[json!(id)]) } else { wanted.set(true); onwant.call(()) }
                },
                Icon { name: icon }
            }
            div { class: "wave", role: "slider", tabindex: "0", "data-seek": "{id}", "aria-label": "Where it is", "aria-valuemin": "0", "aria-valuemax": "100", "aria-valuenow": "{(part * 100.0).round()}",
                onkeydown: { let to = to.clone(); move |event: KeyboardEvent| {
                    let step = match event.key() { Key::ArrowLeft => -0.05, Key::ArrowRight => 0.05, _ => return };
                    event.prevent_default();
                    to(at() as f64 / length.max(1) as f64 + step);
                } },
                for (place, high) in bars.into_iter().enumerate() {
                    i { key: "{place}", "data-on": if place < reached { "true" }, style: "height:{high}%", onclick: { let to = to.clone(); move |_| to(place as f64 / 48.0) } }
                }
            }
            small { if failed { "This can't be opened." } else { {time(if at() > 0 { at() } else { length })} } }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_length_reads_like_a_clock() {
        assert_eq!([0, 999, 65_000, 900_000].map(super::time), ["0:00", "0:00", "1:05", "15:00"]);
    }
}
