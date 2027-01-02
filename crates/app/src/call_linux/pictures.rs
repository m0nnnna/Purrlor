//! Moving pictures for the page. It asks for whatever is new, gets every picture that is, as JPEG, and draws them
//! (`web/call_linux.js`). A new one is only made once the last was fetched, so a slow page gets fewer, not old ones.
use std::{collections::BTreeMap, pin::pin, sync::{Arc, Mutex, MutexGuard, PoisonError}};

use dioxus::desktop::wry::{RequestAsyncResponder, http::Response};
use futures_util::{Stream, StreamExt, stream};
use gstreamer::{self as gst, prelude::*};
use gstreamer_app::{AppSink, AppSrc};
use livekit::{prelude::*, webrtc::{video_frame::{I420Buffer, VideoBuffer, native::VideoFrameBufferExt}, video_stream::native::NativeVideoStream}};
use tokio::{sync::{Notify, watch}, task::AbortHandle};

use super::{Shot, apart};

pub type Frame = Arc<I420Buffer>;
pub type Frames = watch::Receiver<Option<Frame>>;

#[derive(Default)]
struct Board {
    fresh: BTreeMap<String, Vec<u8>>,
    /// The page asked while there was nothing new.
    waiting: Option<RequestAsyncResponder>,
}

static BOARD: Mutex<Board> = Mutex::new(Board { fresh: BTreeMap::new(), waiting: None });
static TAKEN: Notify = Notify::const_new();

fn board() -> MutexGuard<'static, Board> {
    BOARD.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The page asks for what is new, and waits until there is something.
pub fn ask(answer: RequestAsyncResponder) {
    let mut board = board();
    if let Some(before) = board.waiting.replace(answer) {
        before.respond(Response::new(Vec::new()));
    }
    board.give();
}

impl Board {
    /// For each picture the length of its place's ID, the ID, the picture's length and the picture.
    fn give(&mut self) {
        if self.fresh.is_empty() {
            return;
        }
        let Some(answer) = self.waiting.take() else { return };
        let mut body = Vec::with_capacity(self.fresh.iter().map(|(id, picture)| id.len() + picture.len() + 5).sum());
        for (id, picture) in std::mem::take(&mut self.fresh) {
            body.push(id.len() as u8);
            body.extend(id.as_bytes());
            body.extend((picture.len() as u32).to_le_bytes());
            body.extend(picture);
        }
        answer.respond(Response::new(body));
        TAKEN.notify_waiters();
    }
}

/// Until the page has the last picture for this place.
async fn taken(id: &str) {
    loop {
        let mut next = pin!(TAKEN.notified());
        // It has to listen before it looks.
        next.as_mut().enable();
        if !board().fresh.contains_key(id) {
            return;
        }
        next.await;
    }
}

/// A place in the page for someone's picture.
pub struct Tile {
    id: String,
    pub shot: Shot,
    size: watch::Sender<(u32, u32)>,
    /// Which track is in it, and what draws that.
    shows: Option<(TrackSid, AbortHandle)>,
}

impl Tile {
    pub fn new(id: String, shot: Shot, size: (u32, u32)) -> Self {
        Self { id, shot, size: watch::Sender::new(size), shows: None }
    }

    pub fn resize(&mut self, size: (u32, u32)) {
        self.size.send_replace(size);
    }

    pub fn size(&self) -> (u32, u32) {
        *self.size.borrow()
    }

    pub fn empty(&mut self) {
        if let Some((_, drawing)) = self.shows.take() {
            drawing.abort();
        }
        board().fresh.remove(&self.id);
    }

    pub fn is_on(&self) -> bool {
        self.shows.is_some()
    }

    pub fn show(&mut self, track: &RemoteVideoTrack) {
        if self.is_new(&track.sid()) {
            let frames = NativeVideoStream::new(track.rtc_track()).map(|frame| Arc::new(frame.buffer.to_i420()));
            self.draw(track.sid(), frames);
        }
    }

    pub fn show_mine(&mut self, sid: &TrackSid, frames: &Frames) {
        if self.is_new(sid) {
            let frames = stream::unfold(frames.clone(), async |mut frames| {
                frames.changed().await.ok()?;
                let frame = frames.borrow_and_update().clone();
                Some((frame, frames))
            });
            self.draw(sid.clone(), frames.filter_map(async |frame| frame));
        }
    }

    fn is_new(&self, sid: &TrackSid) -> bool {
        self.shows.as_ref().is_none_or(|(shown, _)| shown != sid)
    }

    fn draw(&mut self, sid: TrackSid, frames: impl Stream<Item = Frame> + Send + 'static) {
        self.empty();
        let (id, size, screen) = (self.id.clone(), self.size.subscribe(), self.shot.1);
        let drawing = tokio::spawn(async move {
            let mut frames = pin!(frames);
            let mut jpeg = None;
            loop {
                taken(&id).await;
                let Some(frame) = frames.next().await else { break };
                let size = *size.borrow();
                let Ok((back, picture)) = tokio::task::spawn_blocking(move || {
                    let picture = encode(&mut jpeg, &frame, size, screen);
                    (jpeg, picture)
                }).await else { break };
                jpeg = back;
                if id == apart::ID {
                    if let Some(picture) = picture {
                        apart::show(picture).await;
                    }
                } else if let Some(picture) = picture {
                    let mut board = board();
                    board.fresh.insert(id.clone(), picture);
                    board.give();
                }
            }
        });
        self.shows = Some((sid, drawing.abort_handle()));
    }
}

impl Drop for Tile {
    fn drop(&mut self) {
        self.empty();
    }
}

/// What turns pictures of one size into JPEGs.
struct Jpeg {
    size: (u32, u32),
    line: gst::Pipeline,
    from: AppSrc,
    to: AppSink,
}

impl Drop for Jpeg {
    fn drop(&mut self) {
        let _ = self.line.set_state(gst::State::Null);
    }
}

/// How large a picture is made for a place: as large as it fills it, and never larger than it came. The sides fit
/// how both libraries lay out their lines.
fn fit((width, height): (u32, u32), (across, down): (u32, u32)) -> (u32, u32) {
    let scale = (f64::from(across) / f64::from(width)).max(f64::from(down) / f64::from(height)).min(1.0);
    let wide = ((f64::from(width) * scale) as u32 / 8 * 8).max(16);
    (wide, ((f64::from(wide) * f64::from(height) / f64::from(width) / 2.0).round() as u32 * 2).max(2))
}

fn encode(jpeg: &mut Option<Jpeg>, frame: &I420Buffer, place: (u32, u32), screen: bool) -> Option<Vec<u8>> {
    let came = (frame.width(), frame.height());
    if came.0 == 0 || came.1 == 0 || place.0 == 0 || place.1 == 0 {
        return None;
    }
    let size = fit(came, place);
    if jpeg.as_ref().is_none_or(|jpeg| jpeg.size != size) {
        // Text needs the finer one.
        *jpeg = Jpeg::new(size, if screen { 90 } else { 80 });
    }
    let jpeg = jpeg.as_ref()?;
    let scaled = if came == size { frame.to_i420() } else { frame.to_i420().scale(size.0 as i32, size.1 as i32) };
    let ((y, u, v), (across_y, across_u, across_v)) = (scaled.data(), scaled.strides());
    let (wide, high) = (size.0 as usize, size.1 as usize);
    let mut all = Vec::with_capacity(wide * high * 3 / 2);
    // Video leaves room below black and above white, which JPEG doesn't know.
    for line in y.chunks(across_y as usize).take(high) {
        all.extend(line[..wide].iter().map(|light| ((u32::from(light.saturating_sub(16)) * 298) >> 8).min(255) as u8));
    }
    for (plane, across) in [(u, across_u), (v, across_v)] {
        for line in plane.chunks(across as usize).take(high / 2) {
            all.extend(line[..wide / 2].iter().map(|colour| ((((i32::from(*colour) - 128) * 291) >> 8) + 128).clamp(0, 255) as u8));
        }
    }
    jpeg.from.push_buffer(gst::Buffer::from_mut_slice(all)).ok()?;
    let sample = jpeg.to.try_pull_sample(gst::ClockTime::SECOND)?;
    Some(sample.buffer()?.map_readable().ok()?.to_vec())
}

impl Jpeg {
    fn new(size: (u32, u32), quality: u32) -> Option<Self> {
        super::devices::ready();
        let line = gst::parse_launch(&format!(
            "appsrc name=from format=time caps=\"video/x-raw,format=I420,width={},height={},framerate=0/1\" ! jpegenc quality={quality} ! appsink name=to sync=false",
            size.0, size.1,
        )).inspect_err(|error| eprintln!("no pictures: {error}")).ok()?.downcast::<gst::Pipeline>().ok()?;
        let (from, to) = (line.by_name("from")?.downcast().ok()?, line.by_name("to")?.downcast().ok()?);
        line.set_state(gst::State::Playing).ok()?;
        Some(Self { size, line, from, to })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn pictures_fit_their_place() {
        assert_eq!(fit((1280, 720), (320, 180)), (320, 180));
        assert_eq!(fit((1280, 720), (4000, 4000)), (1280, 720), "never larger");
        // A tall place needs the height, whatever is cut off at the sides.
        assert_eq!(fit((1280, 720), (100, 360)), (640, 360));
        let (wide, high) = fit((1919, 1079), (3000, 3000));
        assert_eq!((wide % 8, high % 2), (0, 0));
        assert!(wide <= 1919 && high <= 1079);
    }

    #[test]
    fn a_picture_becomes_a_jpeg() {
        let mut jpeg = None;
        let picture = encode(&mut jpeg, &I420Buffer::new_black(1280, 720), (160, 90), false).unwrap();
        assert_eq!((&picture[..2], &picture[picture.len() - 2..]), (&[0xff, 0xd8][..], &[0xff, 0xd9][..]));
        // The same one serves the next, and another size gets another.
        assert!(encode(&mut jpeg, &I420Buffer::new_black(1280, 720), (160, 90), false).is_some());
        assert!(encode(&mut jpeg, &I420Buffer::new_black(640, 480), (640, 480), true).is_some());
        assert_eq!(jpeg.as_ref().unwrap().size, (640, 480));
        assert!(encode(&mut jpeg, &I420Buffer::new_black(640, 480), (0, 0), true).is_none());
    }
}
