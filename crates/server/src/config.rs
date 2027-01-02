use std::{env, fs, io::Write, os::unix::fs::OpenOptionsExt, path::{Path, PathBuf}, time::Duration};

use webauthn_rs::prelude::Url;

/// What an admin sets for a server.
#[derive(Clone)]
pub struct Config {
    /// The part after the colon in everyone's name.
    pub domain: String,
    /// Where the web app is opened. Passkeys belong to it, and requests from other sites are refused.
    pub origin: Url,
    /// Whether anyone can make an account.
    pub sign_up: bool,
    /// Take a visitor's address from `X-Forwarded-For`. Only behind a proxy that sets it.
    pub behind_proxy: bool,
    /// Encrypts authenticator secrets and keys the hashes of recovery codes.
    pub secret: [u8; 32],
    pub limits: Limits,
    /// The folder for uploaded files.
    pub media: PathBuf,
    /// Without it there are no calls.
    pub voice: Option<Livekit>,
    /// Whether calls and streams are on until an admin says otherwise in the app, where there is what they need.
    pub calls_on: bool,
    pub streams_on: bool,
    /// Whether the server looks at what links lead to, until an admin says otherwise in the app.
    pub previews_on: bool,
    /// Without it there are no live streams.
    pub streams: Option<Mediamtx>,
    /// The folder with the web app, if this server is to serve it.
    pub web: Option<PathBuf>,
    /// The server's own Terms of Service, as a page. Without the file they are the sample.
    pub terms: Option<PathBuf>,
    /// The Matrix server that was here before. People who come from it use the password they have there once.
    pub old: Option<Url>,
    /// What everyone's name ended in there, if that was something else than `domain`. Links they shared have it.
    pub old_name: Option<String>,
    /// The proxy through which this server reaches others, if it can't by itself, and whether that is told names instead
    /// of addresses. `outgoing.rs`.
    pub proxy: Option<Url>,
    pub proxy_names: bool,
    /// Whether that Purrlor's own app can still be read in, at `/old/` of this address. What stands in front serves it.
    pub old_app: bool,
}

/// The LiveKit that carries calls.
#[derive(Clone)]
pub struct Livekit {
    /// Where apps reach it: `wss://calls.purr.example`.
    pub address: Url,
    /// Where this server does: `http://livekit:7880`.
    pub inside: Url,
    pub key: String,
    pub secret: String,
}

/// The MediaMTX that carries live streams, and what streams may cost.
#[derive(Clone)]
pub struct Mediamtx {
    /// What streamers put into OBS: `rtmp://purr.example/live`.
    pub address: String,
    /// Where this server finds its API, its HLS and its WebRTC.
    pub api: Url,
    pub hls: Url,
    pub webrtc: Url,
    /// By which the two know each other.
    pub secret: String,
    /// Where it records, in `new`, and where replays are kept, in `kept`.
    pub folder: PathBuf,
    /// The most one stream may send, in kilobits a second.
    pub bitrate: u32,
    /// What this server can send to the world, in megabits a second. Viewers get 70% of it.
    pub uplink: u32,
    /// Streams at the same time.
    pub most: usize,
    /// How long one can go on.
    pub longest: Duration,
    /// How long replays and chats are kept. Without any time there are no replays.
    pub keep: Duration,
    /// Bytes all replays may take together. The oldest go first.
    pub room: u64,
    /// How long a stream waits for its streamer to come back.
    pub patience: Duration,
    /// How often MediaMTX is asked while anyone is live.
    pub look: Duration,
}

impl Mediamtx {
    /// With MediaMTX's own ports, and everything else as it is without settings.
    pub fn new(address: String, api: Url, secret: String, folder: PathBuf) -> Self {
        let at = |port: u16| {
            let mut there = api.clone();
            let _ = there.set_port(Some(port));
            there
        };
        let hour = Duration::from_secs(60 * 60);
        Self {
            address, hls: at(8888), webrtc: at(8889), api, secret, folder,
            bitrate: 6000, uplink: 100, most: 2, longest: 12 * hour, keep: 72 * hour, room: 50 << 30,
            patience: Duration::from_secs(120), look: Duration::from_secs(2),
        }
    }
}

#[derive(Clone, Copy)]
pub struct Limits {
    /// Actions a second per person, and how many at once.
    pub actions: (f64, f64),
    /// Messages a second per person in one channel, and how many at once.
    pub messages: (f64, f64),
    /// Posts a second per person, and how many at once. Then the same for comments.
    pub posts: (f64, f64),
    pub comments: (f64, f64),
    /// Stories a second per person, and how many at once.
    pub stories: (f64, f64),
    /// Channels opened and pages of history a second per person, and how many at once.
    pub reads: (f64, f64),
    /// The largest file, in bytes.
    pub upload: u64,
    /// The largest file of a video post, which may be more.
    pub video: u64,
    /// The most videos one person may have.
    pub videos: u32,
    /// Bytes uploaded a second per person, and how many at once.
    pub uploads: (f64, f64),
    /// Searches a second per person, and how many at once.
    pub searches: (f64, f64),
    /// Times a second one person may look for people, which is done with each letter they type, and how many at once.
    pub finds: (f64, f64),
    /// DMs started a second per person, and how many at once.
    pub dms: (f64, f64),
    /// Times a second one person may take a key package of everyone in a DM, and how often at once.
    pub claims: (f64, f64),
    /// Links read for embeds a second per person, and how many at once.
    pub embeds: (f64, f64),
    /// Reports a second per person, and how many at once.
    pub reports: (f64, f64),
    /// How long after a message a push about it is sent, so that one read by then is never pushed.
    pub push_delay: Duration,
    /// The shortest time between two pushes to one person about one channel. What comes between is gathered.
    pub push_gather: Duration,
    /// Public pages and answers a second for one address without signing in, and how many at once. Then the same
    /// for their files.
    pub public_pages: (f64, f64),
    pub public_files: (f64, f64),
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            actions: (10.0, 30.0),
            messages: (1.0, 5.0),
            posts: (0.05, 10.0),
            comments: (0.5, 10.0),
            stories: (0.05, 10.0),
            reads: (10.0, 50.0),
            upload: 100 * 1024 * 1024,
            video: 500 * 1024 * 1024,
            videos: purrlor_protocol::MAX_VIDEOS as u32,
            // A gigabyte at once, and then about that much an hour.
            uploads: (300_000.0, 1024.0 * 1024.0 * 1024.0),
            searches: (1.0, 10.0),
            finds: (4.0, 40.0),
            dms: (0.02, 20.0),
            claims: (0.1, 30.0),
            embeds: (0.5, 30.0),
            public_pages: (2.0, 60.0),
            public_files: (10.0, 200.0),
            reports: (0.02, 10.0),
            push_delay: Duration::from_secs(5),
            push_gather: Duration::from_secs(30),
        }
    }
}

impl Limits {
    /// With the sizes an admin set, in bytes.
    fn sized(upload: Option<u64>, video: Option<u64>) -> Self {
        let mut limits = Limits::default();
        limits.upload = upload.unwrap_or(limits.upload);
        limits.video = video.unwrap_or(limits.video);
        // Two of the largest at once, or a gigabyte if that is more.
        limits.uploads.1 = limits.uploads.1.max(2.0 * limits.upload.max(limits.video) as f64);
        limits
    }
}

impl Config {
    pub fn from_env() -> Result<Self, String> {
        let get = |name: &str| env::var(name).ok().filter(|value| !value.is_empty());
        let need = |name: &str| get(name).ok_or(format!("{name} is not set"));
        let origin = need("PURRLOR_ORIGIN")?;
        let origin = Url::parse(&origin).map_err(|error| format!("PURRLOR_ORIGIN is not an address: {error}"))?;
        let on = |name: &str| match get(name).as_deref() {
            None | Some("off") => Ok(false),
            Some("on") => Ok(true),
            Some(other) => Err(format!("{name} is \"{other}\", and can be on or off")),
        };
        // On without a word.
        let off = |name: &str| if get(name).is_none() { Ok(false) } else { on(name).map(|on| !on) };
        let address = |name: &str, kinds: [&str; 2]| match Url::parse(&need(name)?) {
            Ok(url) if kinds.contains(&url.scheme()) && url.has_host() => Ok(url),
            _ => Err(format!("{name} is not an address that starts with {}:// or {}://", kinds[0], kinds[1])),
        };
        let voice = match get("PURRLOR_LIVEKIT") {
            None => None,
            Some(_) => Some(Livekit { address: address("PURRLOR_LIVEKIT", ["wss", "ws"])?, inside: address("PURRLOR_LIVEKIT_INSIDE", ["http", "https"])?, key: need("PURRLOR_LIVEKIT_KEY")?, secret: need("PURRLOR_LIVEKIT_SECRET")? }),
        };
        let streams = match get("PURRLOR_STREAMS") {
            None => None,
            Some(said) => {
                let said = said.trim_end_matches('/').to_owned();
                if !(said.starts_with("rtmp://") || said.starts_with("rtmps://")) || !said.ends_with("/live") {
                    return Err("PURRLOR_STREAMS is not an address like rtmp://purr.example/live".into());
                }
                let mut set = Mediamtx::new(said, address("PURRLOR_MEDIAMTX", ["http", "https"])?, need("PURRLOR_MEDIAMTX_SECRET")?, need("PURRLOR_STREAMS_FOLDER")?.into());
                // It goes into addresses as it is.
                if set.secret.len() < 32 || !set.secret.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
                    return Err("PURRLOR_MEDIAMTX_SECRET needs at least 32 letters and digits, and nothing else".into());
                }
                for (name, place) in [("PURRLOR_MEDIAMTX_HLS", &mut set.hls), ("PURRLOR_MEDIAMTX_WEBRTC", &mut set.webrtc)] {
                    if get(name).is_some() {
                        *place = address(name, ["http", "https"])?;
                    }
                }
                let number = |name: &str, usual: u64, most: u64| match get(name) {
                    None => Ok(usual),
                    Some(said) => said.parse().ok().filter(|said| *said <= most).ok_or(format!("{name} is a number, at most {most}")),
                };
                set.bitrate = number("PURRLOR_STREAM_KBPS", set.bitrate.into(), 100_000)?.max(500) as u32;
                set.uplink = number("PURRLOR_UPLINK_MBPS", set.uplink.into(), 100_000)?.max(1) as u32;
                set.most = number("PURRLOR_STREAMS_MOST", set.most as u64, 100)?.max(1) as usize;
                set.longest = Duration::from_secs(number("PURRLOR_STREAM_HOURS", 12, 720)?.max(1) * 60 * 60);
                set.keep = Duration::from_secs(number("PURRLOR_REPLAY_HOURS", 72, 24 * 365)? * 60 * 60);
                set.room = number("PURRLOR_REPLAYS_GB", 50, 100_000)? << 30;
                Some(set)
            }
        };
        Ok(Self {
            old: get("PURRLOR_OLD_SERVER").map(|_| address("PURRLOR_OLD_SERVER", ["http", "https"])).transpose()?,
            old_name: get("PURRLOR_OLD_NAME").map(|name| name.to_lowercase()),
            old_app: on("PURRLOR_OLD_APP")?,
            // Not the `http_proxy` that other programs go by: this is said to Purrlor or not at all. It can have a password in it.
            proxy: get("PURRLOR_PROXY").map(|said| Url::parse(&said).ok().filter(|url| url.scheme() == "http" && url.has_host()).ok_or("PURRLOR_PROXY is not an address like http://proxy.example:3128")).transpose()?,
            proxy_names: on("PURRLOR_PROXY_NAMES")?,
            voice,
            streams,
            calls_on: !off("PURRLOR_CALLS_START")?,
            streams_on: !off("PURRLOR_STREAMS_START")?,
            previews_on: !off("PURRLOR_LINK_PREVIEWS")?,
            domain: need("PURRLOR_DOMAIN")?.to_lowercase(),
            origin,
            sign_up: on("PURRLOR_SIGN_UP")?,
            behind_proxy: on("PURRLOR_BEHIND_PROXY")?,
            secret: secret(Path::new(&need("PURRLOR_SECRET_FILE")?))?,
            limits: {
                let megabytes = |name: &str| match get(name) {
                    None => Ok(None),
                    Some(said) => said.parse::<u64>().ok().filter(|most| (1..=4096).contains(most)).map(|most| Some(most * 1024 * 1024)).ok_or(format!("{name} is a number of megabytes, at most 4096")),
                };
                let number = |name: &str, usual: u32, most: u32| match get(name) {
                    None => Ok(usual),
                    Some(said) => said.parse().ok().filter(|said| (1..=most).contains(said)).ok_or(format!("{name} is a number from 1 to {most}")),
                };
                let mut limits = Limits::sized(megabytes("PURRLOR_UPLOAD_LIMIT")?, megabytes("PURRLOR_VIDEO_LIMIT")?);
                limits.videos = number("PURRLOR_VIDEOS_MOST", limits.videos, 100_000)?;
                // Where many visitors share one address, or the proxy in front doesn't say whose it is.
                let more = f64::from(number("PURRLOR_PUBLIC_SCALE", 1, 1000)?);
                for (second, once) in [&mut limits.public_pages, &mut limits.public_files] {
                    (*second, *once) = (*second * more, *once * more);
                }
                limits
            },
            media: need("PURRLOR_MEDIA")?.into(),
            web: get("PURRLOR_WEB").map(Into::into),
            terms: get("PURRLOR_TERMS").map(Into::into),
        })
    }

    pub fn secure(&self) -> bool {
        self.origin.scheme() == "https"
    }
}

/// Reads the server's key, making it the first time.
fn secret(path: &Path) -> Result<[u8; 32], String> {
    let about = |error: std::io::Error| format!("{}: {error}", path.display());
    if !path.exists() {
        let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path).map_err(about)?;
        file.write_all(&rand::random::<[u8; 32]>()).and_then(|()| file.sync_all()).map_err(about)?;
    }
    fs::read(path).map_err(about)?.try_into().map_err(|_| format!("{} is not a key: it should hold 32 bytes", path.display()))
}
