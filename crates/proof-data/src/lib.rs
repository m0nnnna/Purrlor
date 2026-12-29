//! The made-up account both screen proofs draw: 50 Spaces, 500 channels, one channel of
//! 100,000 messages. The same words in the same order every time, so the two are comparable.

pub const SPACES: usize = 50;
pub const CHANNELS_PER_SPACE: usize = 10;
pub const BIG: usize = 100_000;
pub const SMALL: usize = 400;

/// A run of message text. The core hands screens these, never Markdown to parse.
#[derive(Clone, Debug, PartialEq)]
pub enum Span {
    Text(String),
    Bold(String),
    Code(String),
    Link(String),
    Emote(&'static str),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub id: usize,
    pub author: usize,
    pub minute: usize,
    pub spans: Vec<Span>,
    /// Height of a picture under the text, or 0.
    pub picture: u32,
    pub reactions: Vec<(&'static str, u32)>,
}

pub const AUTHORS: [&str; 8] = ["Mochi", "Luna", "Sol", "Biscuit", "Pixel", "Nibbles", "Juniper", "Ash"];
pub const COLORS: [&str; 8] = ["#e06c9f", "#61afef", "#e5c07b", "#98c379", "#c678dd", "#56b6c2", "#d19a66", "#be5046"];

const LONG: &str = "ok so the plan is: move the camera first, then the lights, and only then worry about the sound, \
because every time we did it the other way round we had to start again from nothing and nobody enjoyed that at all";

/// A cheap repeatable scramble, so neighbouring messages differ.
fn mix(n: usize) -> usize {
    let mut x = n as u64 ^ 0x9e37_79b9;
    x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
    x ^= x >> 33;
    x as usize
}

pub fn message(channel: usize, id: usize) -> Message {
    let r = mix(channel * 1_000_003 + id);
    let t = |s: &str| Span::Text(s.to_owned());
    let mut spans = match r % 8 {
        0 => vec![t("morning all "), Span::Emote("🐈")],
        1 => vec![t("did the build finish? I left it running overnight and forgot to look before work")],
        2 => vec![t("yes, "), Span::Bold("twelve".into()), t(" warnings and no errors, which I will take")],
        3 => vec![t("here is the page I meant: "), Span::Link("https://example.com/notes/42".into()), t(" (second half)")],
        4 => vec![Span::Emote("🙀"), Span::Emote("🙀"), t(" no way")],
        5 => vec![t(LONG)],
        6 => vec![Span::Code("cargo build".into()), t(" then try it again")],
        _ => vec![t("brb")],
    };
    spans.push(t(&format!(" #{id}")));
    Message {
        id,
        // Bursts from one person, as people really write.
        author: mix(channel * 31 + id / 3) % AUTHORS.len(),
        minute: id * 2,
        spans,
        picture: if r.is_multiple_of(29) { 180 } else { 0 },
        reactions: if r.is_multiple_of(11) { vec![("❤️", 3), ("😹", 1)] } else { vec![] },
    }
}

pub fn channel_len(channel: usize) -> usize {
    if channel == 0 { BIG } else { SMALL }
}

pub fn channel_name(channel: usize) -> String {
    const NAMES: [&str; 10] = ["general", "random", "art", "music", "help", "games", "photos", "news", "food", "late-night"];
    NAMES[channel % CHANNELS_PER_SPACE].to_owned()
}

/// Continues the message above it: same person, no name and picture again.
pub fn grouped(channel: usize, id: usize) -> bool {
    id > 0 && !id.is_multiple_of(3) && message(channel, id - 1).author == message(channel, id).author
}

pub fn clock(minute: usize) -> String {
    format!("{:02}:{:02}", (minute / 60) % 24, minute % 60)
}

/// Frame times, summed up the same way for every proof.
pub fn summary(mut frames_ms: Vec<f64>, refresh_hz: f64) -> String {
    frames_ms.sort_by(f64::total_cmp);
    let n = frames_ms.len().max(1);
    let total: f64 = frames_ms.iter().sum();
    let at = |p: f64| frames_ms.get(((n as f64 * p) as usize).min(n - 1)).copied().unwrap_or(0.0);
    let due = total / (1000.0 / refresh_hz);
    format!(
        "{{\"fps\":{:.1},\"droppedPercent\":{:.2},\"p50\":{:.1},\"p95\":{:.1},\"p99\":{:.1},\"worst\":{:.1},\"frames\":{}}}",
        n as f64 / total * 1000.0, (1.0 - n as f64 / due).max(0.0) * 100.0, at(0.5), at(0.95), at(0.99), at(1.0), n
    )
}
