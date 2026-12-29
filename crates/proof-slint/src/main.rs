//! Milestone 0, task R2: the chat screen in Slint. `PROOF_BENCH=1` scrolls and switches channels
//! by itself and prints the frame times; `PROOF_CALL=1` shows a video call instead.
use std::{cell::RefCell, rc::Rc, time::Instant};

use proof_data::{AUTHORS, CHANNELS_PER_SPACE, COLORS, SPACES, Span, channel_len, channel_name, clock, grouped, message, summary};
use slint::{Color, ComponentHandle, Model, ModelNotify, ModelTracker, RenderingState, StyledText, VecModel};

slint::include_modules!();

fn color(hex: &str) -> Color {
    let n = u32::from_str_radix(&hex[1..], 16).unwrap_or(0);
    Color::from_argb_encoded(0xff00_0000 | n)
}

fn escape(text: &str) -> String {
    text.chars().flat_map(|c| ("\\`*_{}[]<>()#+-.!|".contains(c)).then_some('\\').into_iter().chain([c])).collect()
}

fn styled(spans: &[Span]) -> StyledText {
    let markdown: String = spans
        .iter()
        .map(|span| match span {
            Span::Text(t) => {
                // Markdown drops spaces at a run's ends only at the line's ends, which is where ours are harmless.
                escape(t)
            }
            Span::Bold(t) => format!("**{}**", escape(t)),
            Span::Code(t) => format!("`{t}`"),
            Span::Link(t) => format!("[{}]({t})", escape(t)),
            Span::Emote(t) => (*t).to_owned(),
        })
        .collect();
    StyledText::from_markdown(&markdown).unwrap_or_else(|_| StyledText::from_plain_text(&markdown))
}

/// Rows are made when the list asks for them, never all 100,000.
struct Messages {
    channel: usize,
    notify: ModelNotify,
}

impl Model for Messages {
    type Data = Row;
    fn row_count(&self) -> usize {
        channel_len(self.channel)
    }
    fn row_data(&self, id: usize) -> Option<Row> {
        if id >= self.row_count() {
            return None;
        }
        let m = message(self.channel, id);
        Some(Row {
            author: AUTHORS[m.author].into(),
            tint: color(COLORS[m.author]),
            time: clock(m.minute).into(),
            follows: grouped(self.channel, id),
            text: styled(&m.spans),
            picture: m.picture as f32,
            reactions: m.reactions.iter().map(|(e, n)| format!("{e} {n}  ")).collect::<String>().into(),
        })
    }
    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
}

fn open(app: &App, channel: usize) {
    app.set_channel((channel % CHANNELS_PER_SPACE) as i32);
    app.set_rows(Rc::new(Messages { channel, notify: ModelNotify::default() }).into());
    app.set_list_y(-1.0e9);
}

/// What the benchmark is doing now, moved on once per drawn frame.
#[derive(Default)]
struct Bench {
    seconds: f64,
    phase: usize,
    since: Option<Instant>,
    last: Option<Instant>,
    frames: [Vec<f64>; 2],
    switches: Vec<f64>,
}

fn main() -> Result<(), slint::PlatformError> {
    let app = App::new()?;
    app.set_spaces(Rc::new(VecModel::from_iter((0..SPACES).map(|s| color(COLORS[s % 8])))).into());
    app.set_channels(Rc::new(VecModel::from_iter((0..CHANNELS_PER_SPACE).map(|c| channel_name(c).into()))).into());
    app.set_people(Rc::new(VecModel::from_iter(AUTHORS.map(Into::into))).into());
    let weak = app.as_weak();
    app.on_pick_space(move |s| {
        let app = weak.unwrap();
        app.set_space(s);
        open(&app, s as usize * CHANNELS_PER_SPACE);
    });
    let weak = app.as_weak();
    app.on_pick_channel(move |c| {
        let app = weak.unwrap();
        open(&app, app.get_space() as usize * CHANNELS_PER_SPACE + c as usize);
    });
    open(&app, 0);

    if std::env::var("PROOF_CALL").is_ok() {
        call(&app);
    } else if std::env::var("PROOF_BENCH").is_ok() {
        bench(&app);
    }
    app.run()
}

fn bench(app: &App) {
    let state = Rc::new(RefCell::new(Bench {
        seconds: std::env::var("PROOF_SECONDS").ok().and_then(|s| s.parse().ok()).unwrap_or(8.0),
        ..Default::default()
    }));
    let driven = state.clone();
    let weak = app.as_weak();
    app.window()
        .set_rendering_notifier(move |when, _| {
            if !matches!(when, RenderingState::AfterRendering) {
                return;
            }
            let now = Instant::now();
            let mut b = state.borrow_mut();
            let app = weak.unwrap();
            let since = *b.since.get_or_insert(now);
            let ran = now.duration_since(since).as_secs_f64();
            let step = b.last.replace(now).map_or(0.0, |last| now.duration_since(last).as_secs_f64());
            let next = |b: &mut Bench| {
                b.phase += 1;
                b.since = Some(now);
            };
            match b.phase {
                0 if ran > 2.0 => next(&mut b),
                1 | 2 => {
                    let i = b.phase - 1;
                    b.frames[i].push(step * 1000.0);
                    if ran > b.seconds {
                        next(&mut b);
                    }
                }
                3 if ran > 0.12 => {
                    if b.switches.len() == 20 {
                        let mut s = b.switches.clone();
                        s.sort_by(f64::total_cmp);
                        println!(
                            "{{\"reading\":{},\"flick\":{},\"switchMs\":{{\"median\":{:.1},\"worst\":{:.1}}}}}",
                            summary(b.frames[0].clone(), 60.0),
                            summary(b.frames[1].clone(), 60.0),
                            s[10],
                            s[19]
                        );
                        std::process::exit(0);
                    }
                    let to = 1 + b.switches.len() % 2;
                    let (weak, state) = (app.as_weak(), state.clone());
                    b.phase = 4;
                    slint::Timer::single_shot(Default::default(), move || {
                        state.borrow_mut().since = Some(Instant::now());
                        open(&weak.unwrap(), to);
                    });
                }
                4 if app.get_channel() != 0 => {
                    b.switches.push(ran * 1000.0);
                    b.phase = 3;
                    b.since = Some(now);
                }
                _ => {}
            }
        })
        .expect("a renderer with frame notices");

    // Moves the list by the time that has passed, and asks for frames faster than any screen shows
    // them: a redraw asked for from inside a frame is dropped.
    let weak = app.as_weak();
    let mut before = Instant::now();
    let ticker = slint::Timer::default();
    ticker.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(1), move || {
        let app = weak.unwrap();
        let passed = before.elapsed().as_secs_f64();
        before = Instant::now();
        let speed = match driven.borrow().phase {
            1 => 1500.0,
            2 => 12_000.0,
            _ => 0.0,
        };
        if speed > 0.0 {
            app.set_list_y((app.get_list_y() + (speed * passed) as f32).min(0.0));
        }
        app.window().request_redraw();
    });
    std::mem::forget(ticker);
}

fn call(app: &App) {
    app.set_calling(true);
    let runtime = tokio::runtime::Runtime::new().expect("a runtime");
    let weak = app.as_weak();
    std::thread::spawn(move || {
        runtime.block_on(async move {
            let shown = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let count = shown.clone();
            let stats = proof_voice::call(10, move |frame| {
                let count = count.clone();
                let _ = weak.upgrade_in_event_loop(move |app| {
                    let pixels = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(&frame.rgba, frame.width, frame.height);
                    app.set_video(slint::Image::from_rgba8(pixels));
                    count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                });
            })
            .await;
            println!("{{\"call\":{stats},\"shown\":{}}}", shown.load(std::sync::atomic::Ordering::Relaxed));
            std::process::exit(0);
        });
    });
}
