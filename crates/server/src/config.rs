use std::{env, fs, io::Write, os::unix::fs::OpenOptionsExt, path::{Path, PathBuf}};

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
    /// The folder with the web app, if this server is to serve it.
    pub web: Option<PathBuf>,
}

#[derive(Clone, Copy)]
pub struct Limits {
    /// Actions a second per person, and how many at once.
    pub actions: (f64, f64),
    /// Messages a second per person in one channel, and how many at once.
    pub messages: (f64, f64),
    /// Channels opened and pages of history a second per person, and how many at once.
    pub reads: (f64, f64),
}

impl Default for Limits {
    fn default() -> Self {
        Self { actions: (10.0, 30.0), messages: (1.0, 5.0), reads: (10.0, 50.0) }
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
        Ok(Self {
            domain: need("PURRLOR_DOMAIN")?.to_lowercase(),
            origin,
            sign_up: on("PURRLOR_SIGN_UP")?,
            behind_proxy: on("PURRLOR_BEHIND_PROXY")?,
            secret: secret(Path::new(&need("PURRLOR_SECRET_FILE")?))?,
            limits: Limits::default(),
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
