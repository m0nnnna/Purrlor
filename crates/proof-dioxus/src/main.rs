//! Milestone 0, task R2: the chat screen in Dioxus, in a browser and as a desktop app.
//! `PROOF_BENCH=1` (or `?bench` in a browser) scrolls and switches channels by itself, and
//! reports the frame times.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(feature = "call")]
mod call;
mod heights;

use dioxus::prelude::*;
use heights::Heights;
use proof_data::{AUTHORS, CHANNELS_PER_SPACE, COLORS, SPACES, Span, channel_len, channel_name, clock, grouped, message};

const CSS: &str = include_str!("../style.css");
const BENCH: &str = include_str!("../bench.js");
/// On a phone or a Windows PC there is no easy way to ask for the test, so it always runs, and shows its
/// result on the screen.
const SHOWN: bool = cfg!(any(feature = "mobile", windows));
/// Drawn past each edge of the view, so a fast scroll meets rows and not blank space.
const OVERSCAN: f64 = 1500.0;
/// Messages are added, removed and measured this many at a time: each measurement is a message from the
/// page to Rust, and one per row makes a slow phone drop frames.
const BLOCK: usize = 4;
/// How tall the message list was last time, so a channel opens with the right rows.
static VIEW: GlobalSignal<f64> = Signal::global(|| 900.0);
/// And how wide, for guessing how many lines a message takes.
static WIDTH: GlobalSignal<f64> = Signal::global(|| 900.0);

fn main() {
    #[cfg(feature = "desktop")]
    {
        #[cfg(feature = "call")]
        let app = if std::env::var("PROOF_CALL").is_ok() { call::Call } else { App };
        #[cfg(not(feature = "call"))]
        let app = App;
        use dioxus::desktop::{Config, LogicalSize, WindowBuilder};
        let window = WindowBuilder::new().with_title("Purrlor proof (Dioxus)").with_inner_size(LogicalSize::new(1400.0, 900.0));
        LaunchBuilder::desktop().with_cfg(Config::new().with_window(window).with_menu(None)).launch(app);
    }
    #[cfg(not(feature = "desktop"))]
    dioxus::launch(App);
}

/// To the phone's log, which `adb logcat -s purrlor-proof` shows.
#[cfg(target_os = "android")]
fn log(text: &str) {
    use std::ffi::{CString, c_char, c_int};
    #[link(name = "log")]
    unsafe extern "C" {
        fn __android_log_write(level: c_int, tag: *const c_char, text: *const c_char) -> c_int;
    }
    let text = CString::new(text.replace('\0', "")).expect("no zeros left");
    // SAFETY: both strings end in a zero and outlive the call.
    unsafe { __android_log_write(4, c"purrlor-proof".as_ptr(), text.as_ptr()) };
}

#[component]
fn App() -> Element {
    let mut space = use_signal(|| 0usize);
    let mut channel = use_signal(|| 0usize);

    let mut report = use_signal(String::new);

    use_future(move || async move {
        #[cfg(any(feature = "desktop", feature = "mobile"))]
        let wanted = SHOWN || std::env::var("PROOF_BENCH").is_ok();
        #[cfg(not(any(feature = "desktop", feature = "mobile")))]
        let wanted = document::eval("return location.search.includes('bench')").await.is_ok_and(|v| v == true);
        if !wanted {
            return;
        }
        let result = match document::eval(BENCH).await {
            Ok(value) => value.to_string(),
            Err(error) => format!("{{\"failed\":\"{error:?}\"}}"),
        };
        #[cfg(target_os = "android")]
        log(&result);
        #[cfg(feature = "desktop")]
        if !SHOWN {
            println!("{result}");
            std::process::exit(0);
        }
        report.set(result);
    });

    rsx! {
        style { {CSS} }
        if SHOWN && !report().is_empty() {
            pre { class: "report", "Test finished\n{report}" }
        }
        div { class: "app",
            nav { class: "rail",
                for s in 0..SPACES {
                    button {
                        key: "{s}",
                        class: if space() == s { "space on" } else { "space" },
                        style: "background:{COLORS[s % 8]}",
                        onclick: move |_| {
                            space.set(s);
                            channel.set(s * CHANNELS_PER_SPACE);
                        },
                        "S{s}"
                    }
                }
            }
            nav { class: "channels",
                h2 { "Space {space}" }
                for c in space() * CHANNELS_PER_SPACE..(space() + 1) * CHANNELS_PER_SPACE {
                    button {
                        key: "{c}",
                        class: if channel() == c { "channel on" } else { "channel" },
                        onclick: move |_| channel.set(c),
                        "# {channel_name(c)}"
                    }
                }
            }
            main { class: "main",
                header { "# {channel_name(channel())}" }
                // A list of one: Dioxus only looks at keys inside a list, and each channel needs its own state.
                for open in [channel()] {
                    Timeline { key: "{open}", channel: open }
                }
                input { class: "composer", placeholder: "Message #{channel_name(channel())}" }
            }
            aside { class: "members",
                for (i, name) in AUTHORS.iter().enumerate() {
                    div { class: "member", key: "{i}",
                        span { class: "avatar small", style: "background:{COLORS[i]}" }
                        "{name}"
                    }
                }
            }
        }
    }
}

/// The message list: only the blocks of rows near the view exist. Heights are guessed from the text, then
/// corrected as blocks are measured.
#[component]
fn Timeline(channel: usize) -> Element {
    let mut heights = use_signal(|| Heights::new(
        (0..channel_len(channel).div_ceil(BLOCK)).map(|block| rows(channel, block).map(|id| guess(channel, id, *WIDTH.peek())).sum()),
    ));
    let total = heights.peek().total();
    let mut top = use_signal(move || (total - *VIEW.peek()).max(0.0));
    let mut view = use_signal(|| *VIEW.peek());
    // A channel opens with only the rows in view, and gets the ones past the edges once it is on screen.
    let mut opened = use_signal(|| false);

    // Only a change of range redraws the list, not each scroll event. Blocks are added as soon as they come
    // within reach, but only taken away once well past it: a new block's real height arrives a moment after
    // it does, and until then the numbers here are a little off.
    let mut had = use_hook(|| CopyValue::new((0usize, 0usize)));
    let range = use_memo(move || {
        let heights = heights.read();
        let (top, bottom) = (top(), top() + view());
        let extra = if opened() { OVERSCAN } else { 0.0 };
        let want = (heights.at(top - extra), (heights.at(bottom + extra) + 1).min(heights.len()));
        let keep = (heights.at(top - 2.0 * OVERSCAN), (heights.at(bottom + 2.0 * OVERSCAN) + 1).min(heights.len()));
        let (from, to) = *had.peek();
        let apart = to <= want.0 || want.1 <= from;
        let next = if apart { want } else { (want.0.min(from.max(keep.0)), want.1.max(to.min(keep.1))) };
        had.set(next);
        next
    });
    let (first, last) = range();
    // Opened at the newest message, and kept there while the rows' real heights come in.
    let mut list = use_signal(|| None::<std::rc::Rc<MountedData>>);
    let mut pinned = use_signal(|| true);
    use_effect(move || {
        let end = heights.read().total();
        if let (true, Some(list)) = (*pinned.peek(), list()) {
            spawn(async move {
                let _ = list.scroll(dioxus::html::geometry::PixelsVector2D::new(0.0, end), ScrollBehavior::Instant).await;
            });
        }
    });
    let above = heights.read().before(first);
    let below = heights.read().total() - heights.read().before(last);

    rsx! {
        div {
            class: "scroller",
            "data-channel": "{channel}",
            onmounted: move |event| async move {
                if let Ok(rect) = event.get_client_rect().await {
                    view.set(rect.size.height);
                    *VIEW.write() = rect.size.height;
                    *WIDTH.write() = rect.size.width;
                }
                list.set(Some(event.data()));
                // Two frames, so the first rows are drawn before more are made.
                let _ = document::eval("await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))); return 0").await;
                opened.set(true);
            },
            onscroll: move |event| {
                let (now, before) = (event.scroll_top(), *top.peek());
                // The page's own height: the total here lags behind while new blocks are being measured.
                let end = f64::from(event.scroll_height() - event.client_height());
                pinned.set(now > end - 2.0 || (*pinned.peek() && now >= before));
                top.set(now);
            },
            // Empty space stands in for the rows that don't exist. The rows are laid out the ordinary way between
            // the two, so when one turns out taller than guessed the browser keeps what is on screen in place
            // (scroll anchoring) and nothing jumps.
            div { class: "gap", style: "height:{above}px" }
            for block in first..last {
                Block { key: "{block}", channel, block, onheight: move |h: f64| {
                    if (heights.peek().get(block) - h).abs() > 0.5 {
                        heights.write().set(block, h);
                    }
                } }
            }
            div { class: "gap", style: "height:{below}px" }
        }
    }
}

fn guess(channel: usize, id: usize, width: f64) -> f64 {
    let m = message(channel, id);
    let chars: usize = m.spans.iter().map(|s| match s {
        Span::Text(t) | Span::Bold(t) | Span::Code(t) | Span::Link(t) => t.len(),
        Span::Emote(_) => 3,
    }).sum();
    let head = if grouped(channel, id) { 4.0 } else { 34.0 };
    head + (chars as f64 * 7.3 / (width - 88.0)).ceil() * 22.0
        + if m.picture > 0 { m.picture as f64 + 6.0 } else { 0.0 }
        + if m.reactions.is_empty() { 0.0 } else { 30.0 }
}

/// The messages in a block, by number.
fn rows(channel: usize, block: usize) -> std::ops::Range<usize> {
    block * BLOCK..((block + 1) * BLOCK).min(channel_len(channel))
}

#[component]
fn Block(channel: usize, block: usize, onheight: EventHandler<f64>) -> Element {
    rsx! {
        div {
            onresize: move |event| {
                if let Ok(size) = event.get_border_box_size() {
                    onheight.call(size.height);
                }
            },
            for id in rows(channel, block) {
                Row { key: "{id}", channel, id }
            }
        }
    }
}

#[component]
fn Row(channel: usize, id: usize) -> Element {
    let m = message(channel, id);
    let follows = grouped(channel, id);
    rsx! {
        div {
            class: if follows { "row follows" } else { "row" },
            if !follows {
                span { class: "avatar", style: "background:{COLORS[m.author]}" }
                div { class: "head",
                    b { style: "color:{COLORS[m.author]}", "{AUTHORS[m.author]}" }
                    time { "{clock(m.minute)}" }
                }
            }
            div { class: "text",
                for span in m.spans.iter() {
                    match span {
                        Span::Text(t) => rsx! { "{t}" },
                        Span::Bold(t) => rsx! { b { "{t}" } },
                        Span::Code(t) => rsx! { code { "{t}" } },
                        Span::Link(t) => rsx! { a { href: "{t}", "{t}" } },
                        Span::Emote(t) => rsx! { span { class: "emote", "{t}" } },
                    }
                }
            }
            if m.picture > 0 {
                div { class: "picture", style: "height:{m.picture}px" }
            }
            if !m.reactions.is_empty() {
                div { class: "reactions",
                    for (emoji, count) in m.reactions.iter() {
                        button { "{emoji} {count}" }
                    }
                }
            }
        }
    }
}
