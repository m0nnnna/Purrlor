//! Sound in and out through the system's sound server. The kit has its own way, but that can't make one person
//! quieter than another, so everyone is mixed here.
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex, MutexGuard, PoisonError, atomic::{AtomicBool, Ordering::Relaxed}},
    thread,
    time::Duration,
};

use futures_util::StreamExt;
use gstreamer::{self as gst, prelude::*};
use gstreamer_app::{AppSink, AppSrc};
use livekit::{
    id::TrackSid,
    webrtc::{
        audio_frame::AudioFrame, audio_source::{AudioSourceOptions, RtcAudioSource, native::NativeAudioSource}, audio_stream::native::NativeAudioStream,
        native::apm::AudioProcessingModule, prelude::RtcAudioTrack,
    },
};
use tokio::task::AbortHandle;

const RATE: u32 = 48_000;
/// Everything goes in steps of 10 ms.
const STEP: usize = RATE as usize / 100;
/// Someone is heard once this much of them is there, so that the next bit coming late leaves no hole.
const START: usize = STEP * 2 * 3;
/// More than this waiting is only delay: the oldest goes.
const MOST: usize = STEP * 2 * 12;
/// How long sound takes from here to the ear and back into the microphone, about. The echo canceller finds the rest.
const ROUND: i32 = 100;

/// Takes what the speakers play out of what the microphone hears, and noise with it.
pub type Echo = Arc<Mutex<AudioProcessingModule>>;

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Voice {
    who: String,
    waiting: VecDeque<i16>,
    going: bool,
    listening: AbortHandle,
}

impl Drop for Voice {
    fn drop(&mut self) {
        self.listening.abort();
    }
}

#[derive(Default)]
struct Mix {
    voices: HashMap<TrackSid, Voice>,
    volumes: HashMap<String, f32>,
    deaf: bool,
    /// Which device, and that it is another one now.
    device: String,
    moved: bool,
}

impl Mix {
    /// The next 10 ms of everyone, in stereo.
    fn next(&mut self) -> Vec<i16> {
        let mut all = [0.0_f32; STEP * 2];
        for voice in self.voices.values_mut() {
            voice.going = voice.waiting.len() >= if voice.going { STEP * 2 } else { START };
            if voice.going {
                let loud = self.volumes.get(&voice.who).copied().unwrap_or(1.0);
                for (sum, one) in all.iter_mut().zip(voice.waiting.drain(..STEP * 2)) {
                    *sum += f32::from(one) * loud;
                }
            }
        }
        if self.deaf { vec![0; STEP * 2] } else { all.iter().map(|sum| *sum as i16).collect() }
    }
}

/// Everyone else in the call, as they are heard here.
pub struct Speakers {
    mix: Arc<Mutex<Mix>>,
    echo: Echo,
    over: Arc<AtomicBool>,
}

impl Speakers {
    pub fn new(device: &str, deaf: bool, volumes: HashMap<String, f32>) -> Self {
        let mix = Arc::new(Mutex::new(Mix { volumes, deaf, device: device.to_owned(), ..Mix::default() }));
        let echo = Arc::new(Mutex::new(AudioProcessingModule::new(true, true, true, true)));
        let over = Arc::new(AtomicBool::new(false));
        let (theirs, heard, done) = (mix.clone(), echo.clone(), over.clone());
        thread::spawn(move || play(&theirs, &heard, &done));
        Self { mix, echo, over }
    }

    pub fn echo(&self) -> Echo {
        self.echo.clone()
    }

    pub fn deafen(&self, deaf: bool) {
        lock(&self.mix).deaf = deaf;
    }

    pub fn volume(&self, who: &str, loud: f32) {
        lock(&self.mix).volumes.insert(who.to_owned(), loud);
    }

    pub fn choose(&self, device: &str) {
        let mut mix = lock(&self.mix);
        (mix.device, mix.moved) = (device.to_owned(), true);
    }

    pub fn add(&self, sid: TrackSid, track: RtcAudioTrack, who: String) {
        let (mix, mine) = (self.mix.clone(), sid.clone());
        let mut sound = NativeAudioStream::new(track, RATE as i32, 2);
        // Held until it is in the list, so that its first sound finds it there.
        let mut held = lock(&self.mix);
        let listening = tokio::spawn(async move {
            while let Some(bit) = sound.next().await {
                if let Some(voice) = lock(&mix).voices.get_mut(&mine) {
                    voice.waiting.extend(bit.data.iter());
                    if voice.waiting.len() > MOST {
                        voice.waiting.drain(..voice.waiting.len() - START);
                    }
                }
            }
        }).abort_handle();
        held.voices.insert(sid, Voice { who, waiting: VecDeque::new(), going: false, listening });
    }

    pub fn remove(&self, sid: &TrackSid) {
        lock(&self.mix).voices.remove(sid);
    }
}

impl Drop for Speakers {
    fn drop(&mut self) {
        self.over.store(true, Relaxed);
        lock(&self.mix).voices.clear();
    }
}

/// A way for sound through the system, which ends when it is dropped.
struct Line(gst::Pipeline);

impl Drop for Line {
    fn drop(&mut self) {
        let _ = self.0.set_state(gst::State::Null);
    }
}

impl Line {
    /// The first of these that the system has. `device` goes to the element called that.
    fn open(ways: &[String], device: &str) -> Option<Self> {
        super::devices::ready();
        ways.iter().find_map(|way| {
            let line = Self(gst::parse_launch(way).ok()?.downcast().ok()?);
            if let Some(end) = line.0.by_name("device").filter(|end| !device.is_empty() && end.has_property("device", None)) {
                end.set_property("device", device);
            }
            // This is where it meets the sound server.
            line.0.set_state(gst::State::Ready).ok()?;
            Some(line)
        })
    }

    fn broke(&self) -> bool {
        self.0.bus().is_some_and(|bus| bus.pop_filtered(&[gst::MessageType::Error]).inspect(|message| eprintln!("sound: {:?}", message.view())).is_some())
    }
}

fn speakers(device: &str) -> Option<(Line, AppSrc)> {
    let from = format!("appsrc name=from is-live=true format=time caps=\"audio/x-raw,format=S16LE,rate={RATE},channels=2,layout=interleaved\" ! audioconvert ! audioresample !");
    let line = Line::open(&[
        format!("{from} pulsesink name=device client-name=Purrlor sync=false buffer-time=60000 latency-time=10000"),
        format!("{from} autoaudiosink sync=false"),
    ], device)?;
    let from = line.0.by_name("from")?.downcast().ok()?;
    line.0.set_state(gst::State::Playing).ok()?;
    Some((line, from))
}

/// Plays the call until it is over, as fast as the speakers take it.
fn play(mix: &Mutex<Mix>, echo: &Mutex<AudioProcessingModule>, over: &AtomicBool) {
    while !over.load(Relaxed) {
        let device = {
            let mut mix = lock(mix);
            mix.moved = false;
            mix.device.clone()
        };
        // A device that is gone is no reason to hear nothing.
        let Some((line, to)) = speakers(&device).or_else(|| speakers("")) else {
            thread::sleep(Duration::from_secs(2));
            continue;
        };
        while !over.load(Relaxed) && !lock(mix).moved && !line.broke() {
            // Two steps wait in line, besides what the sound server keeps.
            if to.current_level_bytes() >= (STEP * 2 * 2 * 2) as u64 {
                thread::sleep(Duration::from_millis(2));
                continue;
            }
            let mut step = lock(mix).next();
            let bytes: Vec<u8> = step.iter().flat_map(|sample| sample.to_le_bytes()).collect();
            let _ = lock(echo).process_reverse_stream(&mut step, RATE as i32, 2);
            if to.push_buffer(gst::Buffer::from_mut_slice(bytes)).is_err() {
                break;
            }
        }
    }
}

/// The microphone, open until it is dropped.
pub struct Mic {
    source: NativeAudioSource,
    echo: Echo,
    over: Arc<AtomicBool>,
}

impl Mic {
    pub async fn open(device: String, echo: Echo) -> Result<Self, &'static str> {
        let source = NativeAudioSource::new(AudioSourceOptions::default(), RATE, 1, 0);
        let over = listen(device, source.clone(), echo.clone()).await?;
        Ok(Self { source, echo, over })
    }

    pub fn source(&self) -> RtcAudioSource {
        RtcAudioSource::Native(self.source.clone())
    }

    pub async fn choose(&mut self, device: String) -> Result<(), &'static str> {
        self.over.store(true, Relaxed);
        self.over = listen(device, self.source.clone(), self.echo.clone()).await?;
        Ok(())
    }
}

impl Drop for Mic {
    fn drop(&mut self) {
        self.over.store(true, Relaxed);
    }
}

/// Without a microphone, the system may give what the speakers play for one, and that is nobody else's business.
fn only_plays_back(line: &Line) -> bool {
    line.0.by_name("device").filter(|from| from.has_property("current-device", None)).and_then(|from| from.property::<Option<String>>("current-device")).is_some_and(|name| name.ends_with(".monitor"))
}

/// A microphone that is heard already.
fn microphone(device: &str) -> Option<(Line, AppSink, gst::Sample)> {
    let to = format!("! audioconvert ! audioresample ! audio/x-raw,format=S16LE,rate={RATE},channels=1,layout=interleaved ! appsink name=to sync=false max-buffers=20 drop=true");
    let open = |device: &str| {
        let line = Line::open(&[
            format!("pulsesrc name=device client-name=Purrlor buffer-time=100000 latency-time=10000 {to}"),
            format!("autoaudiosrc {to}"),
        ], device)?;
        let to: AppSink = line.0.by_name("to")?.downcast().ok()?;
        line.0.set_state(gst::State::Playing).ok()?;
        let first = to.try_pull_sample(gst::ClockTime::from_seconds(3))?;
        (!only_plays_back(&line)).then_some((line, to, first))
    };
    open(device).or_else(|| super::devices::microphones().iter().find_map(|device| open(device)))
}

/// Starts to listen, and answers once something is heard. If the microphone goes away, it waits for another.
async fn listen(device: String, source: NativeAudioSource, echo: Echo) -> Result<Arc<AtomicBool>, &'static str> {
    let over = Arc::new(AtomicBool::new(false));
    let done = over.clone();
    let (tell, told) = tokio::sync::oneshot::channel();
    thread::spawn(move || {
        let Some(mut now) = microphone(&device) else {
            let _ = tell.send(Err("none"));
            return;
        };
        let _ = tell.send(Ok(()));
        loop {
            hear(now, &source, &echo, &done);
            now = loop {
                if done.load(Relaxed) {
                    return;
                }
                if let Some(next) = microphone(&device) {
                    break next;
                }
                thread::sleep(Duration::from_secs(1));
            };
        }
    });
    told.await.unwrap_or(Err("failed")).map(|()| over)
}

/// Sends what a microphone hears until it is over, or the microphone is gone.
fn hear((line, to, first): (Line, AppSink, gst::Sample), source: &NativeAudioSource, echo: &Mutex<AudioProcessingModule>, over: &AtomicBool) {
    let mut heard: VecDeque<i16> = VecDeque::new();
    let mut next = Some(first);
    while !over.load(Relaxed) && !line.broke() {
        let Some(bytes) = next.as_ref().and_then(|sample| sample.buffer()).and_then(|buffer| buffer.map_readable().ok()) else {
            // Nothing for a while: it is silent, or has been swapped for what the speakers play.
            next = to.try_pull_sample(gst::ClockTime::from_mseconds(200));
            continue;
        };
        if only_plays_back(&line) {
            return;
        }
        heard.extend(bytes.as_chunks::<2>().0.iter().map(|sample| i16::from_le_bytes(*sample)));
        drop(bytes);
        while heard.len() >= STEP {
            let mut step: Vec<i16> = heard.drain(..STEP).collect();
            {
                let mut echo = lock(echo);
                let _ = echo.set_stream_delay_ms(ROUND);
                let _ = echo.process_stream(&mut step, RATE as i32, 1);
            }
            let frame = AudioFrame { data: step.into(), sample_rate: RATE, num_channels: 1, samples_per_channel: STEP as u32 };
            // Without a queue in the source this never waits.
            let _ = futures_util::FutureExt::now_or_never(source.capture_frame(&frame));
        }
        next = to.try_pull_sample(gst::ClockTime::from_mseconds(200));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn voice(who: &str, level: i16, steps: usize) -> Voice {
        Voice { who: who.into(), waiting: vec![level; STEP * 2 * steps].into(), going: false, listening: tokio::spawn(async {}).abort_handle() }
    }

    fn sid(name: &str) -> TrackSid {
        format!("TR_{name}").try_into().unwrap_or_else(|_| unreachable!())
    }

    #[tokio::test]
    async fn everyone_is_as_loud_as_chosen() {
        let mut mix = Mix { volumes: [("bo".to_owned(), 0.5)].into(), ..Mix::default() };
        mix.voices.insert(sid("bo"), voice("bo", 1000, 4));
        mix.voices.insert(sid("cy"), voice("cy", 100, 4));
        assert_eq!(mix.next(), vec![600; STEP * 2]);
        mix.volumes.insert("bo".into(), 0.0);
        assert_eq!(mix.next(), vec![100; STEP * 2]);
        mix.deaf = true;
        assert_eq!(mix.next(), vec![0; STEP * 2]);
        // What was said meanwhile is gone, and doesn't come late.
        assert!(mix.voices.values().all(|voice| voice.waiting.len() == STEP * 2));
    }

    #[tokio::test]
    async fn too_loud_together_is_no_noise() {
        let mut mix = Mix::default();
        for name in ["a", "b", "c"] {
            mix.voices.insert(sid(name), voice(name, 30_000, 4));
        }
        assert_eq!(mix.next(), vec![i16::MAX; STEP * 2]);
    }

    #[tokio::test]
    async fn a_voice_starts_with_something_in_hand() {
        let mut mix = Mix::default();
        mix.voices.insert(sid("bo"), voice("bo", 7, 2));
        assert_eq!(mix.next(), vec![0; STEP * 2], "too little yet");
        mix.voices.insert(sid("bo"), voice("bo", 7, 3));
        for _ in 0..3 {
            assert_eq!(mix.next(), vec![7; STEP * 2]);
        }
        assert_eq!(mix.next(), vec![0; STEP * 2]);
    }
}
