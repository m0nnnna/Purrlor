//! What there is to speak into, hear with and look into, the camera, and screens.
use std::{
    sync::{Arc, Once, atomic::{AtomicBool, Ordering::Relaxed}},
    thread,
    time::{Duration, Instant},
};

use gstreamer::{self as gst, prelude::*};
use gstreamer_app::AppSink;
use livekit::webrtc::{
    desktop_capturer::{CaptureError, DesktopCaptureSourceType, DesktopCapturer, DesktopCapturerOptions, DesktopFrame},
    native::yuv_helper::argb_to_i420,
    prelude::RtcVideoSource,
    video_frame::{I420Buffer, VideoBuffer, VideoFrame, VideoRotation},
    video_source::{VideoResolution, native::NativeVideoSource},
};
use serde_json::{Value, json};
use tokio::{runtime::Handle, sync::{mpsc::{UnboundedReceiver, unbounded_channel}, watch}};

use super::pictures::Frames;

/// Pictures a second of a shared screen. They are made without the graphics card's help, so not 60.
pub const SCREEN_RATE: u32 = 30;
const SCREEN: (u32, u32) = (1920, 1080);

pub fn ready() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        if let Err(error) = gst::init() {
            eprintln!("no sound and pictures: {error}");
        }
    });
}

/// The devices, now and whenever others are there, for as long as someone listens.
pub fn watch() -> UnboundedReceiver<Value> {
    let (to, from) = unbounded_channel();
    thread::spawn(move || {
        ready();
        let monitor = gst::DeviceMonitor::new();
        monitor.add_filter(Some("Audio/Source"), None);
        monitor.add_filter(Some("Audio/Sink"), None);
        if !cfg!(feature = "made-up-camera") {
            monitor.add_filter(Some("Video/Source"), None);
        }
        let _ = monitor.start();
        let mut before = Value::Null;
        while !to.is_closed() {
            let devices = monitor.devices();
            let of = |class: &str| -> Vec<Value> {
                devices.iter().filter(|device| device.has_classes(class)).filter_map(|device| Some(json!({ "id": id(device)?, "name": device.display_name().as_str() }))).collect()
            };
            let found = json!({ "inputs": of("Audio/Source"), "outputs": of("Audio/Sink"), "cameras": of("Video/Source"), "hidden": false, "can": true });
            if found != before {
                let _ = to.send(found.clone());
                before = found;
            }
            thread::sleep(Duration::from_secs(1));
        }
        monitor.stop();
    });
    from
}

/// The microphones there are.
pub fn microphones() -> Vec<String> {
    let monitor = gst::DeviceMonitor::new();
    monitor.add_filter(Some("Audio/Source"), None);
    let found = monitor.start().map(|()| monitor.devices().iter().filter_map(id).collect());
    monitor.stop();
    found.unwrap_or_default()
}

/// What the system calls it. None for one that only plays back what another plays.
fn id(device: &gst::Device) -> Option<String> {
    if device.properties().is_some_and(|about| about.get::<String>("device.class").is_ok_and(|class| class == "monitor")) {
        return None;
    }
    let element = device.create_element(None).ok()?;
    element.has_property("device", Some(String::static_type())).then(|| element.property::<Option<String>>("device")).flatten()
}

/// A camera, on until it is dropped.
pub struct Camera {
    source: NativeVideoSource,
    /// What it sees, for oneself.
    pub frames: Frames,
    over: Arc<AtomicBool>,
}

impl Camera {
    pub async fn open(device: String) -> Result<Self, &'static str> {
        let over = Arc::new(AtomicBool::new(false));
        let (done, (tell, told)) = (over.clone(), tokio::sync::oneshot::channel());
        let tasks = Handle::current();
        thread::spawn(move || {
            // The kit starts a task with every source of pictures.
            let _tasks = tasks.enter();
            ready();
            let Some((line, to, first)) = look(&device) else {
                let _ = tell.send(Err(if any_camera() { "busy" } else { "none" }));
                return;
            };
            let Some(picture) = picture(&first) else {
                let _ = tell.send(Err("failed"));
                return;
            };
            let source = NativeVideoSource::new(VideoResolution { width: picture.width(), height: picture.height() }, false);
            let shown = watch::Sender::new(None);
            let _ = tell.send(Ok((source.clone(), shown.subscribe())));
            let mut next = Some(picture);
            while !done.load(Relaxed) {
                if let Some(picture) = next.take() {
                    give(&source, &shown, picture);
                }
                next = to.try_pull_sample(gst::ClockTime::from_mseconds(200)).as_ref().and_then(self::picture);
            }
            let _ = line.set_state(gst::State::Null);
        });
        let (source, frames) = told.await.unwrap_or(Err("failed"))?;
        Ok(Self { source, frames, over })
    }

    pub fn source(&self) -> RtcVideoSource {
        RtcVideoSource::Native(self.source.clone())
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        self.over.store(true, Relaxed);
    }
}

fn give(source: &NativeVideoSource, shown: &watch::Sender<Option<Arc<I420Buffer>>>, picture: I420Buffer) {
    let frame = VideoFrame::new(VideoRotation::VideoRotation0, picture);
    source.capture_frame(&frame);
    shown.send_replace(Some(Arc::new(frame.buffer)));
}

fn any_camera() -> bool {
    std::fs::read_dir("/dev").is_ok_and(|all| all.flatten().any(|one| one.file_name().to_string_lossy().starts_with("video")))
}

/// Opens a camera at 720p, or at whatever it has, and waits for its first picture.
fn look(device: &str) -> Option<(gst::Pipeline, AppSink, gst::Sample)> {
    let fine = "width=[160,1280],height=[120,720],framerate=[24/1,60/1]";
    let to = "! decodebin ! videoconvert ! videorate drop-only=true max-rate=30 ! video/x-raw,format=I420 ! appsink name=to sync=false max-buffers=1 drop=true";
    let ways = if cfg!(feature = "made-up-camera") {
        vec![format!("videotestsrc name=device is-live=true pattern=ball ! video/x-raw,width=1280,height=720,framerate=30/1 {to}")]
    } else {
        vec![format!("v4l2src name=device ! image/jpeg,{fine};video/x-raw,{fine} {to}"), format!("v4l2src name=device {to}")]
    };
    ways.iter().find_map(|way| {
        let line = gst::parse_launch(way).inspect_err(|error| eprintln!("no camera: {error}")).ok()?.downcast::<gst::Pipeline>().ok()?;
        if let Some(camera) = line.by_name("device").filter(|camera| !device.is_empty() && camera.has_property("device", None)) {
            camera.set_property("device", device);
        }
        let to: AppSink = line.by_name("to")?.downcast().ok()?;
        let first = line.set_state(gst::State::Playing).ok().and_then(|_| {
            // It says so at once when it can't, so that nobody waits for nothing.
            for _ in 0..50 {
                if let Some(first) = to.try_pull_sample(gst::ClockTime::from_mseconds(100)) {
                    return Some(first);
                }
                if line.bus().is_some_and(|bus| bus.pop_filtered(&[gst::MessageType::Error]).is_some()) {
                    return None;
                }
            }
            None
        });
        if first.is_none() {
            let _ = line.set_state(gst::State::Null);
        }
        Some((line, to, first?))
    })
}

fn picture(sample: &gst::Sample) -> Option<I420Buffer> {
    let about = sample.caps()?.structure(0)?;
    let (width, height) = (about.get::<i32>("width").ok()?, about.get::<i32>("height").ok()?);
    let (wide, high) = (usize::try_from(width).ok()?, usize::try_from(height).ok()?);
    let bytes = sample.buffer()?.map_readable().ok()?;
    let mut picture = I420Buffer::new(width as u32, height as u32);
    let (across_y, across_u, across_v) = picture.strides();
    let (y, u, v) = picture.data_mut();
    // The way GStreamer lays them out: lines in steps of 4 bytes, and an even number of them.
    let (line, half) = (wide.next_multiple_of(4), wide.div_ceil(2).next_multiple_of(4));
    let (all_y, all_u) = (line * high.next_multiple_of(2), half * high.div_ceil(2));
    for (plane, across, from, step, wide, high) in [
        (y, across_y, 0, line, wide, high),
        (u, across_u, all_y, half, wide.div_ceil(2), high.div_ceil(2)),
        (v, across_v, all_y + all_u, half, wide.div_ceil(2), high.div_ceil(2)),
    ] {
        for (at, into) in plane.chunks_mut(across as usize).take(high).enumerate() {
            into[..wide].copy_from_slice(bytes.get(from + at * step..)?.get(..wide)?);
        }
    }
    Some(picture)
}

/// Wayland's own window asks what to share. The kit looks at the same two.
pub fn wayland() -> bool {
    std::env::var("XDG_SESSION_TYPE").is_ok_and(|kind| kind == "wayland") && std::env::var_os("WAYLAND_DISPLAY").is_some()
}

fn capturer(kind: DesktopCaptureSourceType) -> Option<DesktopCapturer> {
    let mut options = DesktopCapturerOptions::new(kind);
    options.set_include_cursor(true);
    DesktopCapturer::new(options)
}

/// The screens and windows on X11: an ID for `source`, a name, and which of the two it is.
pub fn sources() -> Vec<Value> {
    let of = |kind, window: bool| {
        let all = capturer(kind).map(|capturer| capturer.get_source_list()).unwrap_or_default();
        let several = all.len() > 1;
        all.into_iter().enumerate().filter_map(move |(at, source)| {
            let name = match (source.title().trim(), window) {
                ("", true) => return None,
                (title, true) => title.to_owned(),
                (_, false) if several => format!("Screen {}", at + 1),
                (_, false) => "The whole screen".into(),
            };
            Some(json!({ "id": format!("{}{}", if window { 'w' } else { 's' }, source.id()), "name": name, "window": window }))
        }).collect::<Vec<_>>()
    };
    [of(DesktopCaptureSourceType::Screen, false), of(DesktopCaptureSourceType::Window, true)].concat()
}

pub fn source(id: &str) -> Option<(bool, u64)> {
    let window = id.starts_with('w');
    Some((window, id.get(1..)?.parse().ok()?))
}

/// A screen or window that is shared, until it is dropped.
pub struct Screen {
    source: NativeVideoSource,
    pub frames: Frames,
    over: Arc<AtomicBool>,
}

impl Screen {
    /// Says `started` with the first picture, and `ended` when there are no more, or never were any: they closed
    /// Wayland's window without choosing, or the window that was shared.
    pub fn open(which: Option<(bool, u64)>, started: impl FnOnce(Self) + Send + 'static, ended: impl FnOnce() + Send + 'static) {
        let tasks = Handle::current();
        thread::spawn(move || {
            let _tasks = tasks.enter();
            let over = Arc::new(AtomicBool::new(false));
            let kind = match which {
                None => DesktopCaptureSourceType::Generic,
                Some((true, _)) => DesktopCaptureSourceType::Window,
                Some((false, _)) => DesktopCaptureSourceType::Screen,
            };
            let Some(mut capturer) = capturer(kind) else { return ended() };
            let source = which.and_then(|(_, id)| capturer.get_source_list().into_iter().find(|source| source.id() == id));
            if which.is_some() && source.is_none() {
                return ended();
            }
            let (mut started, mut to) = (Some(started), None::<(NativeVideoSource, watch::Sender<Option<Arc<I420Buffer>>>)>);
            let lost = Arc::new(AtomicBool::new(false));
            let (broke, stop) = (lost.clone(), over.clone());
            capturer.start_capture(source, move |result| match result {
                Ok(frame) => {
                    let Some(picture) = shrink(&frame) else { return };
                    let (source, shown) = to.get_or_insert_with(|| (NativeVideoSource::new(VideoResolution { width: picture.width(), height: picture.height() }, true), watch::Sender::new(None)));
                    if let Some(started) = started.take() {
                        started(Self { source: source.clone(), frames: shown.subscribe(), over: stop.clone() });
                    }
                    give(source, shown, picture);
                }
                Err(CaptureError::Temporary) => {}
                Err(CaptureError::Permanent) => broke.store(true, Relaxed),
            });
            let every = Duration::from_secs(1) / SCREEN_RATE;
            let mut next = Instant::now();
            while !over.load(Relaxed) && !lost.load(Relaxed) {
                capturer.capture_frame();
                next = (next + every).max(Instant::now());
                thread::sleep(next.saturating_duration_since(Instant::now()));
            }
            drop(capturer);
            if !over.load(Relaxed) {
                ended();
            }
        });
    }

    pub fn source(&self) -> RtcVideoSource {
        RtcVideoSource::Native(self.source.clone())
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.over.store(true, Relaxed);
    }
}

/// No larger than 1080p, and with even sides.
fn shrink(frame: &DesktopFrame) -> Option<I420Buffer> {
    let (width, height) = (frame.width() & !1, frame.height() & !1);
    if width < 2 || height < 2 {
        return None;
    }
    let mut picture = I420Buffer::new(width as u32, height as u32);
    let (across_y, across_u, across_v) = picture.strides();
    let (y, u, v) = picture.data_mut();
    argb_to_i420(frame.data(), frame.stride(), y, across_y, u, across_u, v, across_v, width, height);
    let scale = (f64::from(SCREEN.0) / f64::from(width)).min(f64::from(SCREEN.1) / f64::from(height));
    if scale >= 1.0 {
        return Some(picture);
    }
    let side = |side: i32| ((f64::from(side) * scale / 2.0) as i32 * 2).max(2);
    Some(picture.scale(side(width), side(height)))
}
