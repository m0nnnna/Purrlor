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

/// What is done to the microphone's sound.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hearing {
    pub echo: bool,
    pub noise: bool,
    pub gain: bool,
}

impl Hearing {
    fn module(self) -> AudioProcessingModule {
        AudioProcessingModule::new(self.echo, self.gain, true, self.noise)
    }
}

/// Is given what the microphone hears, 10 ms at a time, as it is sent.
type Tap = Box<dyn Fn(&[i16]) + Send>;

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
    /// How much quieter everyone is than they could be, from 0 to 1.
    less: f32,
    deaf: bool,
    /// A short sound of our own, which is heard either way.
    cue: VecDeque<i16>,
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
                let loud = self.volumes.get(&voice.who).copied().unwrap_or(1.0) * (1.0 - self.less);
                for (sum, one) in all.iter_mut().zip(voice.waiting.drain(..STEP * 2)) {
                    *sum += f32::from(one) * loud;
                }
            }
        }
        if self.deaf {
            all = [0.0; STEP * 2];
        }
        let cue = self.cue.len().min(all.len());
        all.iter_mut().zip(self.cue.drain(..cue)).for_each(|(sum, one)| *sum += f32::from(one));
        all.iter().map(|sum| *sum as i16).collect()
    }
}

/// What is heard when someone comes or goes, as in `web/call.js`. Each note: from one pitch to another, when it starts,
/// how long, and how loud.
fn cue_of(what: &str) -> Vec<i16> {
    let notes: &[[f64; 5]] = match what {
        "join" => &[[440.0, 660.0, 0.0, 0.15, 0.25]],
        "leave" => &[[520.0, 340.0, 0.0, 0.18, 0.22]],
        "on" => &[[523.0, 523.0, 0.0, 0.12, 0.3], [659.0, 659.0, 0.1, 0.15, 0.3]],
        "off" => &[[523.0, 330.0, 0.0, 0.2, 0.26]],
        "test" => &[[523.0, 523.0, 0.0, 0.3, 0.25], [784.0, 784.0, 0.18, 0.3, 0.25]],
        _ => &[],
    };
    let rate = f64::from(RATE);
    let long = notes.iter().map(|[_, _, at, long, _]| at + long).fold(0.0, f64::max);
    let mut all = vec![0.0; (long * rate) as usize];
    for [from, to, at, long, loud] in notes {
        let mut turned = 0.0;
        for (step, one) in all.iter_mut().skip((at * rate) as usize).take((long * rate) as usize).enumerate() {
            let now = step as f64 / rate;
            turned += from * (to / from).powf(now / long) / rate;
            // It fades in for a moment, or it would begin with a click.
            *one += (turned * std::f64::consts::TAU).sin() * loud * (0.001 / loud).powf(now / long) * (now / 0.008).min(1.0);
        }
    }
    all.iter().flat_map(|one| [(one * f64::from(i16::MAX)) as i16; 2]).collect()
}

/// Plays one: along with the call, so that the microphone doesn't send it, or else by itself.
pub fn cue(what: &str, device: &str, call: Option<&Speakers>) {
    let sound = cue_of(what);
    if let Some(call) = call {
        return lock(&call.mix).cue.extend(sound);
    }
    let device = device.to_owned();
    thread::spawn(move || {
        let Some((line, to)) = speakers(&device).or_else(|| speakers("")) else { return };
        let bytes: Vec<u8> = sound.iter().flat_map(|sample| sample.to_le_bytes()).collect();
        if to.push_buffer(gst::Buffer::from_mut_slice(bytes)).is_ok() {
            thread::sleep(Duration::from_secs(1));
        }
        drop(line);
    });
}

/// Everyone else in the call, as they are heard here.
pub struct Speakers {
    mix: Arc<Mutex<Mix>>,
    echo: Echo,
    over: Arc<AtomicBool>,
}

impl Speakers {
    pub fn new(device: &str, deaf: bool, volumes: HashMap<String, f32>, loud: f32, hearing: Hearing) -> Self {
        let mix = Arc::new(Mutex::new(Mix { volumes, deaf, less: 1.0 - loud, device: device.to_owned(), ..Mix::default() }));
        let echo = Arc::new(Mutex::new(hearing.module()));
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

    /// How loud everyone is together.
    pub fn all(&self, loud: f32) {
        lock(&self.mix).less = 1.0 - loud;
    }

    pub fn hearing(&self, hearing: Hearing) {
        *lock(&self.echo) = hearing.module();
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
        let over = listen(device, source.clone(), echo.clone(), None).await?;
        Ok(Self { source, echo, over })
    }

    pub fn source(&self) -> RtcAudioSource {
        RtcAudioSource::Native(self.source.clone())
    }

    pub async fn choose(&mut self, device: String) -> Result<(), &'static str> {
        self.over.store(true, Relaxed);
        self.over = listen(device, self.source.clone(), self.echo.clone(), None).await?;
        Ok(())
    }
}

impl Drop for Mic {
    fn drop(&mut self) {
        self.over.store(true, Relaxed);
    }
}

/// The microphone outside of a call, to see that it works. Over when it is dropped.
pub struct Test {
    _mic: Mic,
    _speakers: Option<Speakers>,
}

impl Test {
    /// Tells how loud it is ten times a second, from 0 to 1. With `hear` the speakers play it.
    pub async fn open(input: &str, output: &str, hearing: Hearing, hear: bool, tell: tokio::sync::mpsc::UnboundedSender<f64>) -> Result<Self, &'static str> {
        let speakers = hear.then(|| Speakers::new(output, false, HashMap::new(), 1.0, hearing));
        let echo = speakers.as_ref().map_or_else(|| Arc::new(Mutex::new(hearing.module())), Speakers::echo);
        let mix = speakers.as_ref().map(|speakers| speakers.mix.clone());
        if let (Some(mix), Ok(me)) = (&mix, TrackSid::try_from("TR_me".to_owned())) {
            lock(mix).voices.insert(me, Voice { who: String::new(), waiting: VecDeque::new(), going: false, listening: tokio::spawn(async {}).abort_handle() });
        }
        let waiting = Mutex::new(Vec::new());
        let tap: Tap = Box::new(move |step| {
            if let Some(mix) = &mix {
                for voice in lock(mix).voices.values_mut() {
                    voice.waiting.extend(step.iter().flat_map(|one| [*one; 2]));
                    if voice.waiting.len() > MOST {
                        voice.waiting.drain(..voice.waiting.len() - START);
                    }
                }
            }
            let mut waiting = lock(&waiting);
            waiting.extend_from_slice(step);
            if waiting.len() >= STEP * 10 {
                let _ = tell.send(level(&waiting));
                waiting.clear();
            }
        });
        let source = NativeAudioSource::new(AudioSourceOptions::default(), RATE, 1, 0);
        let over = listen(input.to_owned(), source.clone(), echo.clone(), Some(tap)).await?;
        Ok(Self { _mic: Mic { source, echo, over }, _speakers: speakers })
    }
}

/// As an ear hears it: half as many decibels are half as loud. Silence is at -60. The same as in `web/call.js`.
fn level(sound: &[i16]) -> f64 {
    let power = sound.iter().map(|one| (f64::from(*one) / 32768.0).powi(2)).sum::<f64>() / sound.len().max(1) as f64;
    (1.0 + power.sqrt().max(1e-6).log10() / 3.0).clamp(0.0, 1.0)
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
async fn listen(device: String, source: NativeAudioSource, echo: Echo, tap: Option<Tap>) -> Result<Arc<AtomicBool>, &'static str> {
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
            hear(now, &source, &echo, tap.as_ref(), &done);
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
fn hear((line, to, first): (Line, AppSink, gst::Sample), source: &NativeAudioSource, echo: &Mutex<AudioProcessingModule>, tap: Option<&Tap>, over: &AtomicBool) {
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
            if let Some(tap) = tap {
                tap(&step);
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
        mix.voices.insert(sid("bo"), voice("bo", 1000, 5));
        mix.voices.insert(sid("cy"), voice("cy", 100, 5));
        assert_eq!(mix.next(), vec![600; STEP * 2]);
        mix.less = 0.5;
        assert_eq!(mix.next(), vec![300; STEP * 2]);
        mix.less = 0.0;
        mix.volumes.insert("bo".into(), 0.0);
        assert_eq!(mix.next(), vec![100; STEP * 2]);
        mix.deaf = true;
        assert_eq!(mix.next(), vec![0; STEP * 2]);
        // What was said meanwhile is gone, and doesn't come late.
        assert!(mix.voices.values().all(|voice| voice.waiting.len() == STEP * 2));
    }

    #[test]
    fn who_comes_and_goes_is_heard_even_deafened() {
        for what in ["join", "leave", "on", "off", "test"] {
            let sound = cue_of(what);
            let loudest = sound.iter().map(|one| one.unsigned_abs()).max().unwrap_or(0);
            assert!((2000..11_000).contains(&loudest), "{what}: {loudest}");
            assert!(sound[0] == 0 && sound[sound.len() - 1].abs() < 100, "{what} begins and ends without a click");
        }
        assert!(cue_of("else").is_empty());
        let mut mix = Mix { deaf: true, cue: vec![5; STEP * 3].into(), ..Mix::default() };
        assert_eq!(mix.next(), vec![5; STEP * 2]);
        assert_eq!(mix.next(), [vec![5; STEP], vec![0; STEP]].concat());
    }

    #[test]
    fn the_meter_shows_what_an_ear_hears() {
        assert_eq!(level(&[0; 480]), 0.0);
        assert!((level(&[i16::MAX; 480]) - 1.0).abs() < 0.001);
        assert!((0.3..0.4).contains(&level(&[327; 480])), "a hundredth of the most is a third");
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
