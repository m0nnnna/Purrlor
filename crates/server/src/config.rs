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
    /// The folder with the web app, if this server is to serve it.
    pub web: Option<PathBuf>,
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
    /// Bytes uploaded a second per person, and how many at once.
    pub uploads: (f64, f64),
    /// Searches a second per person, and how many at once.
    pub searches: (f64, f64),
    /// DMs started a second per person, and how many at once.
    pub dms: (f64, f64),
    /// Times a second one person may take a key package of everyone in a DM, and how often at once.
    pub claims: (f64, f64),
    /// Links read for embeds a second per person, and how many at once.
    pub embeds: (f64, f64),
    /// How long after a message a push about it is sent, so that one read by then is never pushed.
    pub push_delay: Duration,
    /// The shortest time between two pushes to one person about one channel. What comes between is gathered.
    pub push_gather: Duration,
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
            // A gigabyte at once, and then about that much an hour.
            uploads: (300_000.0, 1024.0 * 1024.0 * 1024.0),
            searches: (1.0, 10.0),
            dms: (0.02, 20.0),
            claims: (0.1, 30.0),
            embeds: (0.5, 30.0),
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
        limits.uploads.1 = limits.uploads.1.max(2.0 * limits.most() as f64);
        limits
    }

    /// The largest file of any kind.
    pub fn most(&self) -> u64 {
        self.upload.max(self.video)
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
        let address = |name: &str, kinds: [&str; 2]| match Url::parse(&need(name)?) {
            Ok(url) if kinds.contains(&url.scheme()) && url.has_host() => Ok(url),
            _ => Err(format!("{name} is not an address that starts with {}:// or {}://", kinds[0], kinds[1])),
        };
        let voice = match get("PURRLOR_LIVEKIT") {
            None => None,
            Some(_) => Some(Livekit { address: address("PURRLOR_LIVEKIT", ["wss", "ws"])?, inside: address("PURRLOR_LIVEKIT_INSIDE", ["http", "https"])?, key: need("PURRLOR_LIVEKIT_KEY")?, secret: need("PURRLOR_LIVEKIT_SECRET")? }),
        };
        Ok(Self {
            voice,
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
                Limits::sized(megabytes("PURRLOR_UPLOAD_LIMIT")?, megabytes("PURRLOR_VIDEO_LIMIT")?)
            },
            media: need("PURRLOR_MEDIA")?.into(),
            web: get("PURRLOR_WEB").map(Into::into),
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
