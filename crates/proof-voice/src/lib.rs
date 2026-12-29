//! Milestone 0, task R2: a call through LiveKit's Rust SDK. One side sends 720p at 30 frames a
//! second and a tone, both made up (no camera or microphone is opened); the other receives them.
use std::{
    sync::{Arc, atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed}},
    time::{Duration, Instant},
};

use futures_util::StreamExt;
use livekit::{
    options::TrackPublishOptions,
    prelude::*,
    webrtc::{
        audio_frame::AudioFrame,
        audio_source::{AudioSourceOptions, RtcAudioSource, native::NativeAudioSource},
        audio_stream::native::NativeAudioStream,
        video_frame::{I420Buffer, VideoFormatType, VideoFrame, VideoRotation},
        video_source::{RtcVideoSource, VideoResolution, native::NativeVideoSource},
        video_stream::native::NativeVideoStream,
    },
};
use livekit_api::access_token::{AccessToken, VideoGrants};

pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;

type Error = Box<dyn std::error::Error + Send + Sync>;

fn token(room: &str, who: &str) -> Result<String, Error> {
    // The end-to-end tests' LiveKit (apps/web/e2e/docker-compose.yml).
    Ok(AccessToken::with_api_key("e2e-key", "e2e-secret-that-is-long-enough-for-livekit")
        .with_identity(who)
        .with_grants(VideoGrants { room_join: true, room: room.into(), can_publish: Some(true), can_subscribe: Some(true), ..Default::default() })
        .to_jwt()?)
}

/// Runs the call for `seconds`, giving each received picture to `show`. Answers a line of JSON.
pub async fn call(seconds: u64, show: impl Fn(Frame) + Send + Sync + 'static) -> String {
    match run(seconds, Arc::new(show)).await {
        Ok(stats) => stats,
        Err(error) => format!("{{\"failed\":{:?}}}", error.to_string()),
    }
}

async fn run(seconds: u64, show: Arc<dyn Fn(Frame) + Send + Sync>) -> Result<String, Error> {
    let url = std::env::var("PROOF_LIVEKIT").unwrap_or_else(|_| "ws://127.0.0.1:7880".into());
    let name = format!("proof-{}", std::process::id());
    let began = Instant::now();
    let (listener, mut events) = Room::connect(&url, &token(&name, "listener")?, RoomOptions::default()).await?;
    let (speaker, _keep) = Room::connect(&url, &token(&name, "speaker")?, RoomOptions::default()).await?;
    let joined = began.elapsed();

    let (pictures, sounds) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let first = Arc::new(std::sync::Mutex::new(None::<Duration>));
    let stop = Arc::new(AtomicBool::new(false));
    {
        let (pictures, sounds, first) = (pictures.clone(), sounds.clone(), first.clone());
        tokio::spawn(async move {
            while let Some(event) = events.recv().await {
                let RoomEvent::TrackSubscribed { track, .. } = event else { continue };
                match track {
                    RemoteTrack::Video(track) => {
                        let (pictures, first, show) = (pictures.clone(), first.clone(), show.clone());
                        tokio::spawn(async move {
                            let mut stream = NativeVideoStream::new(track.rtc_track());
                            while let Some(frame) = stream.next().await {
                                let (width, height) = (frame.buffer.width(), frame.buffer.height());
                                let mut rgba = vec![0; (width * height * 4) as usize];
                                // libyuv names formats by byte order in a word: its ABGR is R, G, B, A in memory.
                                frame.buffer.to_argb(VideoFormatType::ABGR, &mut rgba, width * 4, width as i32, height as i32);
                                first.lock().unwrap().get_or_insert(began.elapsed());
                                pictures.fetch_add(1, Relaxed);
                                show(Frame { width, height, rgba });
                            }
                        });
                    }
                    RemoteTrack::Audio(track) => {
                        let sounds = sounds.clone();
                        tokio::spawn(async move {
                            let mut stream = NativeAudioStream::new(track.rtc_track(), 48_000, 1);
                            while let Some(frame) = stream.next().await {
                                if frame.data.iter().any(|s| s.unsigned_abs() > 1000) {
                                    sounds.fetch_add(1, Relaxed);
                                }
                            }
                        });
                    }
                }
            }
        });
    }

    let video = NativeVideoSource::new(VideoResolution { width: WIDTH, height: HEIGHT }, false);
    let audio = NativeAudioSource::new(AudioSourceOptions::default(), 48_000, 1, 200);
    let camera = LocalVideoTrack::create_video_track("camera", RtcVideoSource::Native(video.clone()));
    let mic = LocalAudioTrack::create_audio_track("mic", RtcAudioSource::Native(audio.clone()));
    let me = speaker.local_participant();
    me.publish_track(LocalTrack::Video(camera), TrackPublishOptions { source: TrackSource::Camera, simulcast: false, ..Default::default() }).await?;
    me.publish_track(LocalTrack::Audio(mic), TrackPublishOptions { source: TrackSource::Microphone, ..Default::default() }).await?;

    let halt = stop.clone();
    let tone = tokio::spawn(async move {
        let mut at = 0u32;
        while !halt.load(Relaxed) {
            let data: Vec<i16> = (0..480).map(|i| (((at + i) as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 9000.0) as i16).collect();
            at = at.wrapping_add(480);
            // Waits while the queue is full, which keeps time.
            let _ = audio.capture_frame(&AudioFrame { data: data.into(), sample_rate: 48_000, num_channels: 1, samples_per_channel: 480 }).await;
        }
    });
    let mut every = tokio::time::interval(Duration::from_micros(33_333));
    let sending = Instant::now();
    let mut sent = 0usize;
    while sending.elapsed() < Duration::from_secs(seconds) {
        every.tick().await;
        let mut buffer = I420Buffer::new(WIDTH, HEIGHT);
        let (y, u, v) = buffer.data_mut();
        // A bar moving over a ramp, so every frame differs.
        for (row, line) in y.chunks_mut(WIDTH as usize).enumerate() {
            line.fill((row / 4) as u8 + 40);
            let bar = (sent * 12) % (WIDTH as usize - 60);
            line[bar..bar + 60].fill(235);
        }
        u.fill(110);
        v.fill(150);
        video.capture_frame(&VideoFrame::new(VideoRotation::VideoRotation0, buffer));
        sent += 1;
    }
    let ran = sending.elapsed().as_secs_f64();
    stop.store(true, Relaxed);
    let _ = tone.await;
    let first = first.lock().unwrap().map_or(-1, |d| d.as_millis() as i64);
    let stats = format!(
        "{{\"joinedMs\":{},\"firstPictureMs\":{first},\"sent\":{sent},\"received\":{},\"receivedPerSecond\":{:.1},\"audioFramesWithSound\":{}}}",
        joined.as_millis(),
        pictures.load(Relaxed),
        pictures.load(Relaxed) as f64 / ran,
        sounds.load(Relaxed)
    );
    speaker.close().await?;
    listener.close().await?;
    Ok(stats)
}
