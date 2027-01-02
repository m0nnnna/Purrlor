//! Calls in the Linux app, with LiveKit's Rust kit: the web view there has none of its own. It understands the same
//! words as `web/call.js` and answers with the same news, so `call.rs` doesn't know which of them it talks to.
//! Pictures go to the page as they come (`pictures.rs`), and sound never touches it (`sound.rs`).
mod apart;
mod devices;
mod pictures;
mod sound;

use std::{collections::HashMap, future::pending, sync::{LazyLock, Mutex, PoisonError}, time::Duration};

use dioxus::{desktop::use_asset_handler, prelude::*};
use livekit::{options::{TrackPublishOptions, VideoEncoding}, DisconnectReason, prelude::*, webrtc::rtp_parameters::DegradationPreference};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel}, task::JoinHandle, time::{Instant, sleep_until, timeout}};

use self::{devices::{Camera, Screen}, pictures::Tile, sound::{Hearing, Mic, Speakers}};

/// How long LiveKit gets to take or give back something this device sends.
const PATIENCE: Duration = Duration::from_secs(10);
/// How long quitting waits for the call to end, so that nobody seems to be there still.
const GOODBYE: Duration = Duration::from_millis(700);

enum Word {
    /// What `call.rs` asks for.
    Do(String, Value),
    /// An element of the page shows someone, at this many pixels, or it is gone.
    Tile(String, Option<(Shot, (u32, u32))>),
    Joined(u32, RoomResult<(Room, UnboundedReceiver<RoomEvent>)>),
    /// A shared screen gave its first picture, or none any more.
    Shares(u32, Box<Screen>),
    Shared(u32),
    Close(std::sync::mpsc::Sender<()>),
}

/// Whose picture, and whether it is their screen.
type Shot = (String, bool);

static WORDS: LazyLock<UnboundedSender<Word>> = LazyLock::new(|| {
    let (to, from) = unbounded_channel();
    tokio::spawn(Carrier { words: to.clone(), now: None, tiles: HashMap::new(), said: Value::Null, soon: None }.run(from));
    to
});
static NEWS: Mutex<Option<UnboundedSender<Value>>> = Mutex::new(None);

fn tell(news: Value) {
    if let Some(to) = NEWS.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
        let _ = to.send(news);
    }
}

pub fn send(what: &str, about: Value) {
    if what == "apart" {
        let who = about.as_str().unwrap_or_default().to_owned();
        let shot = (who.clone(), true);
        return apart::toggle(&who, move |size| drop(WORDS.send(Word::Tile(apart::ID.into(), size.map(|size| (shot.clone(), size))))));
    }
    let _ = WORDS.send(Word::Do(what.to_owned(), about));
}

pub fn use_news(mut on: impl FnMut(Value) + 'static) {
    use_asset_handler("call", |_, answer| pictures::ask(answer));
    use_hook(|| {
        let (to, mut news) = unbounded_channel();
        *NEWS.lock().unwrap_or_else(PoisonError::into_inner) = Some(to);
        spawn(async move {
            while let Some(news) = news.recv().await {
                on(news);
            }
        });
    });
}

/// Ends the call before the app ends, and waits a moment so that nobody seems to be there still.
pub fn goodbye() {
    let (done, wait) = std::sync::mpsc::channel();
    let _ = WORDS.send(Word::Close(done));
    let _ = wait.recv_timeout(GOODBYE);
}

pub fn use_devices(mut on: impl FnMut(Value) + 'static) {
    use_hook(|| {
        let mut found = devices::watch();
        spawn(async move {
            while let Some(found) = found.recv().await {
                on(found);
            }
        });
    });
}

/// Where the page shows someone, and how large.
pub fn tile(id: &str, who: String, screen: bool, news: &Value) {
    let size = |side: &str| news[side].as_u64().and_then(|side| u32::try_from(side).ok()).unwrap_or(0);
    let _ = WORDS.send(Word::Tile(id.to_owned(), Some(((who, screen), (size("width"), size("height"))))));
}

pub fn no_tile(id: String) {
    let _ = WORDS.send(Word::Tile(id, None));
}

/// How loud the microphone is, for as long as the component is there, and its sound as others get it with `hear`.
pub fn use_test(chosen: &crate::call::Chosen, hear: bool, mut on: impl FnMut(Value) + 'static) {
    let chosen = use_hook(|| serde_json::to_value(chosen).ok().and_then(|chosen| Chosen::deserialize(chosen).ok()).unwrap_or_default());
    use_hook(|| {
        spawn(async move {
            let (tell, mut levels) = unbounded_channel();
            // Kept until the component goes, and the microphone is closed with it.
            let _open = match sound::Test::open(&chosen.input, &chosen.output, chosen.hearing(), hear, tell).await {
                Ok(test) => test,
                Err(why) => return on(json!({ "no": why })),
            };
            while let Some(level) = levels.recv().await {
                on(json!({ "level": level }));
            }
        });
    });
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
struct Chosen {
    input: String,
    output: String,
    camera: String,
    echo: bool,
    noise: bool,
    gain: bool,
    /// Everyone together, in percent.
    loud: u8,
}

impl Default for Chosen {
    fn default() -> Self {
        Self { input: String::new(), output: String::new(), camera: String::new(), echo: true, noise: true, gain: true, loud: 100 }
    }
}

impl Chosen {
    fn hearing(&self) -> Hearing {
        Hearing { echo: self.echo, noise: self.noise, gain: self.gain }
    }
}

/// What apps in a call say to each other, as in `web/call.js`.
const TOPIC: &str = "purrlor.together";

#[derive(Deserialize)]
struct Join {
    call: u32,
    address: String,
    token: String,
    deaf: bool,
    volumes: HashMap<String, f32>,
    screens: HashMap<String, f32>,
    chosen: Chosen,
}

struct Now {
    run: u32,
    chosen: Chosen,
    speakers: Speakers,
    /// None until it is joined.
    room: Option<(Room, UnboundedReceiver<RoomEvent>)>,
    mic: Option<(Mic, LocalAudioTrack, TrackSid)>,
    camera: Option<(Camera, TrackSid)>,
    screen: Option<(Screen, TrackSid)>,
}

struct Carrier {
    words: UnboundedSender<Word>,
    now: Option<Now>,
    tiles: HashMap<String, Tile>,
    /// The last news of the call, so that the same isn't told twice.
    said: Value,
    soon: Option<Instant>,
}

impl Carrier {
    async fn run(mut self, mut words: UnboundedReceiver<Word>) {
        loop {
            let soon = self.soon;
            let events = async {
                match self.now.as_mut().and_then(|now| now.room.as_mut()) {
                    Some((_, events)) => events.recv().await,
                    None => pending().await,
                }
            };
            tokio::select! {
                Some(word) = words.recv() => self.hear(word).await,
                event = events => match event {
                    Some(event) => self.happened(event),
                    None => self.over("lost"),
                },
                () = async { match soon { Some(soon) => sleep_until(soon).await, None => pending().await } } => self.report(),
            }
        }
    }

    async fn hear(&mut self, word: Word) {
        match word {
            Word::Do(what, about) => match what.as_str() {
                "join" => self.join(&about),
                "leave" => drop(self.leave()),
                "microphone" => self.microphone(about == true).await,
                "camera" => self.camera(about["on"] == true).await,
                "screen" => self.screen(about["on"] == true).await,
                "source" => self.share(about.as_str().and_then(devices::source)),
                "choose" => self.choose(Chosen::deserialize(&about).unwrap_or_default()).await,
                "say" => self.say(&about),
                "cue" => {
                    let what = about["what"].as_str().unwrap_or_default();
                    // The last one comes after the call.
                    let call = self.now.as_ref().filter(|_| what != "off").map(|now| &now.speakers);
                    sound::cue(what, about["output"].as_str().unwrap_or_default(), call);
                }
                "deafen" => {
                    if let Some(now) = &self.now {
                        now.speakers.deafen(about == true);
                    }
                }
                "volume" => {
                    if let (Some(now), Some(who), Some(loud)) = (&self.now, about["who"].as_str(), about["loud"].as_f64()) {
                        now.speakers.volume(&voice(who, about["screen"] == true), loud as f32);
                    }
                }
                _ => {}
            },
            Word::Tile(id, Some((shot, size))) => {
                match self.tiles.get_mut(&id) {
                    Some(tile) => tile.resize(size),
                    None => drop(self.tiles.insert(id.clone(), Tile::new(id, shot, size))),
                }
                self.hang();
            }
            Word::Tile(id, None) => {
                self.tiles.remove(&id);
                self.hang();
            }
            Word::Joined(run, joined) => match (self.now.as_mut().filter(|now| now.run == run), joined) {
                (Some(now), Ok(joined)) => {
                    now.room = Some(joined);
                    self.hang();
                    self.report();
                }
                (Some(_), Err(error)) => {
                    eprintln!("no call: {error}");
                    self.over("lost");
                }
                (None, Ok((room, _))) => drop(tokio::spawn(async move { room.close().await })),
                (None, Err(_)) => {}
            },
            Word::Shares(run, screen) => self.shares(run, *screen).await,
            Word::Shared(run) => {
                if self.now.as_ref().is_some_and(|now| now.run == run) {
                    self.unshare().await;
                }
            }
            Word::Close(done) => {
                if let Some(leaving) = self.leave() {
                    let _ = leaving.await;
                }
                let _ = done.send(());
            }
        }
    }

    fn join(&mut self, about: &Value) {
        let Ok(mut join) = Join::deserialize(about) else { return };
        join.volumes.extend(join.screens.drain().map(|(who, loud)| (voice(&who, true), loud)));
        let before = self.leave();
        self.said = Value::Null;
        self.now = Some(Now {
            run: join.call,
            speakers: Speakers::new(&join.chosen.output, join.deaf, join.volumes, f32::from(join.chosen.loud) / 100.0, join.chosen.hearing()),
            chosen: join.chosen,
            room: None,
            mic: None,
            camera: None,
            screen: None,
        });
        let words = self.words.clone();
        tokio::spawn(async move {
            if let Some(before) = before {
                let _ = before.await;
            }
            let mut options = RoomOptions::default();
            options.adaptive_stream = true;
            options.dynacast = true;
            let joined = Room::connect(&join.address, &join.token, options).await;
            let _ = words.send(Word::Joined(join.call, joined));
        });
    }

    fn say(&self, about: &Value) {
        let (Some((_, me)), Some(text)) = (self.me(), about["text"].as_str()) else { return };
        let to = about["to"].as_str().map(|to| ParticipantIdentity(to.to_owned()));
        let data = DataPacket { payload: text.as_bytes().to_vec(), topic: Some(TOPIC.into()), reliable: true, destination_identities: to.into_iter().collect() };
        tokio::spawn(async move {
            if let Err(error) = me.publish_data(data).await {
                eprintln!("not said: {error}");
            }
        });
    }

    /// Ends the call here. What it answers is done once LiveKit knows.
    fn leave(&mut self) -> Option<JoinHandle<()>> {
        let room = self.now.take().and_then(|now| now.room);
        self.soon = None;
        self.hang();
        room.map(|(room, _)| tokio::spawn(async move { let _ = room.close().await; }))
    }

    fn over(&mut self, why: &str) {
        if let Some(run) = self.now.as_ref().map(|now| now.run) {
            self.leave();
            tell(json!({ "call": run, "over": why }));
        }
    }

    fn no(&self, what: &str, why: &str) {
        tell(json!({ "call": self.now.as_ref().map(|now| now.run), "no": what, "why": why }));
    }

    fn happened(&mut self, event: RoomEvent) {
        let Some(now) = &mut self.now else { return };
        match event {
            RoomEvent::Disconnected { reason } => return self.over(match reason {
                DisconnectReason::DuplicateIdentity => "elsewhere",
                DisconnectReason::ParticipantRemoved => "removed",
                DisconnectReason::RoomDeleted => "gone",
                _ => "lost",
            }),
            RoomEvent::DataReceived { payload, topic: Some(topic), participant: Some(person), .. } if topic == TOPIC && payload.len() <= 8000 => {
                return tell(json!({ "call": now.run, "who": person.identity().as_str(), "said": String::from_utf8_lossy(&payload) }));
            }
            RoomEvent::TrackSubscribed { track: RemoteTrack::Audio(track), publication, participant } => now.speakers.add(track.sid(), track.rtc_track(), voice(participant.identity().as_str(), publication.source() == TrackSource::ScreenshareAudio)),
            RoomEvent::TrackUnsubscribed { track: RemoteTrack::Audio(track), .. } => now.speakers.remove(&track.sid()),
            // The server took it back: they may not send it any more.
            RoomEvent::LocalTrackUnpublished { publication, .. } => {
                let sid = publication.sid();
                now.mic.take_if(|(.., theirs)| *theirs == sid);
                now.camera.take_if(|(_, theirs)| *theirs == sid);
                now.screen.take_if(|(_, theirs)| *theirs == sid);
            }
            _ => {}
        }
        self.hang();
        self.changed();
    }

    fn changed(&mut self) {
        self.soon.get_or_insert_with(|| Instant::now() + Duration::from_millis(30));
    }

    fn report(&mut self) {
        self.soon = None;
        let Some((now, room)) = self.now.as_ref().and_then(|now| Some((now, &now.room.as_ref()?.0))) else { return };
        let me = room.local_participant();
        let mine: Vec<TrackPublication> = me.track_publications().into_values().map(TrackPublication::Local).collect();
        let first = person(&me.identity(), me.is_speaking(), me.connection_quality(), &mine);
        let mut others: Vec<RemoteParticipant> = room.remote_participants().into_values().collect();
        others.sort_by_key(|one| (one.joined_at(), one.identity().to_string()));
        let others = others.iter().map(|one| {
            let theirs: Vec<TrackPublication> = one.track_publications().into_values().map(TrackPublication::Remote).collect();
            person(&one.identity(), one.is_speaking(), one.connection_quality(), &theirs)
        });
        let state = match room.connection_state() {
            ConnectionState::Connected => "on",
            ConnectionState::Reconnecting => "again",
            ConnectionState::Disconnected => "joining",
        };
        let news = json!({
            "call": now.run,
            "live": { "state": state, "mic": first["muted"] == false, "camera": now.camera.is_some(), "screen": now.screen.is_some(), "silent": false, "shares": true, "people": std::iter::once(first).chain(others).collect::<Vec<_>>() },
        });
        if news != self.said {
            tell(news.clone());
            self.said = news;
        }
    }

    /// Gives each place in the page the picture it is there for, and has LiveKit send only those, only that large.
    fn hang(&mut self) {
        let room = self.now.as_ref().and_then(|now| Some((now, &now.room.as_ref()?.0)));
        let Some((now, room)) = room else {
            self.tiles.values_mut().for_each(Tile::empty);
            return self.closed();
        };
        let me = room.local_participant().identity().to_string();
        let others = room.remote_participants();
        let theirs = |source| match source { TrackSource::Camera => Some(false), TrackSource::Screenshare => Some(true), _ => None };
        for tile in self.tiles.values_mut() {
            let (who, screen) = &tile.shot;
            if *who == me {
                match if *screen { now.screen.as_ref().map(|(screen, sid)| (sid, &screen.frames)) } else { now.camera.as_ref().map(|(camera, sid)| (sid, &camera.frames)) } {
                    Some((sid, frames)) => tile.show_mine(sid, frames),
                    None => tile.empty(),
                }
                continue;
            }
            let shown = others.values().find(|one| one.identity().as_str() == who).and_then(|one| one.track_publications().into_values().find(|shown| theirs(shown.source()) == Some(*screen) && !shown.is_muted()));
            match shown.as_ref().and_then(RemoteTrackPublication::track) {
                Some(RemoteTrack::Video(track)) => tile.show(&track),
                _ => tile.empty(),
            }
        }
        for one in others.values() {
            for shown in one.track_publications().into_values() {
                let Some(screen) = theirs(shown.source()) else { continue };
                let who = one.identity().to_string();
                let sizes = self.tiles.values().filter(|tile| tile.shot.0 == who && tile.shot.1 == screen).map(Tile::size);
                match sizes.max() {
                    Some((width, height)) if width > 0 => {
                        shown.set_enabled(true);
                        shown.update_video_dimensions(TrackDimension(width, height));
                    }
                    _ => shown.set_enabled(false),
                }
            }
        }
        self.closed();
    }

    /// The window of a shared screen goes with the screen.
    fn closed(&self) {
        if self.tiles.get(apart::ID).is_some_and(|tile| !tile.is_on()) {
            apart::close();
        }
    }

    fn me(&self) -> Option<(u32, LocalParticipant)> {
        self.now.as_ref().and_then(|now| Some((now.run, now.room.as_ref()?.0.local_participant())))
    }

    async fn microphone(&mut self, on: bool) {
        let Some((_, me)) = self.me() else { return };
        if self.now.as_ref().is_some_and(|now| now.mic.is_none()) && let Err(why) = self.open_mic(&me).await {
            self.no("mic", why);
        }
        if let Some((_, track, _)) = self.now.as_ref().and_then(|now| now.mic.as_ref()) {
            if on { track.unmute() } else { track.mute() }
        }
        self.changed();
    }

    async fn open_mic(&mut self, me: &LocalParticipant) -> Result<(), &'static str> {
        let Some(now) = &mut self.now else { return Ok(()) };
        let mic = Mic::open(now.chosen.input.clone(), now.speakers.echo()).await?;
        // Silent from the start, so that nothing is heard before it should be.
        let track = LocalAudioTrack::create_audio_track("microphone", mic.source());
        track.mute();
        let options = TrackPublishOptions { source: TrackSource::Microphone, ..Default::default() };
        let sid = publish(me, LocalTrack::Audio(track.clone()), options).await?;
        now.mic = Some((mic, track, sid));
        Ok(())
    }

    async fn camera(&mut self, on: bool) {
        let Some((_, me)) = self.me() else { return };
        let Some(now) = &mut self.now else { return };
        if let Some((_, sid)) = now.camera.take() {
            let _ = timeout(PATIENCE, me.unpublish_track(&sid)).await;
        }
        if on {
            let opened = async {
                let camera = Camera::open(now.chosen.camera.clone()).await?;
                let track = LocalVideoTrack::create_video_track("camera", camera.source());
                let options = TrackPublishOptions { source: TrackSource::Camera, ..Default::default() };
                Ok((camera, publish(&me, LocalTrack::Video(track), options).await?))
            };
            match opened.await {
                Ok(camera) => now.camera = Some(camera),
                Err(why) => self.no("camera", why),
            }
        }
        self.hang();
        self.changed();
    }

    /// On X11 they choose in our own window. Wayland's own asks them.
    async fn screen(&mut self, on: bool) {
        self.unshare().await;
        let Some(run) = self.now.as_ref().filter(|_| on).map(|now| now.run) else { return };
        if devices::wayland() {
            return self.share(None);
        }
        match tokio::task::spawn_blocking(devices::sources).await {
            Ok(sources) if !sources.is_empty() => tell(json!({ "call": run, "sources": sources })),
            _ => self.no("screen", "failed"),
        }
    }

    fn share(&mut self, source: Option<(bool, u64)>) {
        let Some(run) = self.now.as_ref().map(|now| now.run) else { return };
        let (words, ended) = (self.words.clone(), self.words.clone());
        Screen::open(source, move |screen| drop(words.send(Word::Shares(run, Box::new(screen)))), move || drop(ended.send(Word::Shared(run))));
    }

    async fn shares(&mut self, run: u32, screen: Screen) {
        // Dropping it stops it: they left meanwhile, or chose twice.
        let Some((_, me)) = self.me().filter(|(now, _)| *now == run) else { return };
        self.unshare().await;
        let track = LocalVideoTrack::create_video_track("screen", screen.source());
        let options = TrackPublishOptions {
            source: TrackSource::Screenshare,
            simulcast: false,
            video_encoding: Some(VideoEncoding { max_bitrate: 8_000_000, max_framerate: f64::from(devices::SCREEN_RATE) }),
            // Movement before sharpness: a game or a video is a slideshow otherwise.
            degradation_preference: Some(DegradationPreference::MaintainFramerate),
            ..Default::default()
        };
        match (publish(&me, LocalTrack::Video(track), options).await, &mut self.now) {
            (Ok(sid), Some(now)) => now.screen = Some((screen, sid)),
            (Err(why), _) => self.no("screen", why),
            _ => {}
        }
        self.hang();
        self.changed();
    }

    async fn unshare(&mut self) {
        let Some((_, me)) = self.me() else { return };
        if let Some((_, sid)) = self.now.as_mut().and_then(|now| now.screen.take()) {
            let _ = timeout(PATIENCE, me.unpublish_track(&sid)).await;
            self.hang();
            self.changed();
        }
    }

    async fn choose(&mut self, chosen: Chosen) {
        let Some(now) = &mut self.now else { return };
        let before = std::mem::replace(&mut now.chosen, chosen.clone());
        now.speakers.all(f32::from(chosen.loud) / 100.0);
        if before.hearing() != chosen.hearing() {
            now.speakers.hearing(chosen.hearing());
        }
        if before.output != chosen.output {
            now.speakers.choose(&chosen.output);
        }
        let mut refused = None;
        if before.input != chosen.input && let Some((mic, ..)) = &mut now.mic {
            refused = mic.choose(chosen.input).await.err();
        }
        if let Some(why) = refused {
            self.no("mic", why);
        }
        if before.camera != chosen.camera && self.now.as_ref().is_some_and(|now| now.camera.is_some()) {
            self.camera(true).await;
        }
    }
}

async fn publish(me: &LocalParticipant, track: LocalTrack, options: TrackPublishOptions) -> Result<TrackSid, &'static str> {
    match timeout(PATIENCE, me.publish_track(track, options)).await {
        Ok(Ok(shown)) => Ok(shown.sid()),
        Ok(Err(error)) => {
            eprintln!("not sent: {error}");
            Err("failed")
        }
        Err(_) => Err("failed"),
    }
}

/// Whose volume counts for a sound: a shared screen's has one of its own.
fn voice(who: &str, screen: bool) -> String {
    if screen { format!("{who}/screen") } else { who.to_owned() }
}

fn person(id: &ParticipantIdentity, speaking: bool, quality: ConnectionQuality, shown: &[TrackPublication]) -> Value {
    let on = |source| shown.iter().any(|shown| shown.source() == source && !shown.is_muted());
    let heard = on(TrackSource::Microphone);
    json!({
        "id": id.as_str(), "speaking": speaking && heard, "muted": !heard, "camera": on(TrackSource::Camera), "screen": on(TrackSource::Screenshare),
        "sound": shown.iter().any(|shown| shown.source() == TrackSource::ScreenshareAudio),
        "weak": matches!(quality, ConnectionQuality::Poor | ConnectionQuality::Lost),
    })
}
