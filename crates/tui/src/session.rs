//! Who is signed in and to which server, what is asked of it over HTTP, and the folder it is all kept in.
use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use aes_gcm::{Aes256Gcm, KeyInit, aead::Aead};
use purrlor_core::{Client, Options, Store, protocol::{Code, Failure, File, decode, encode}};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::words;

/// What proves who we are, and to whom.
#[derive(Clone, Serialize, Deserialize)]
pub struct Session {
    pub origin: String,
    token: String,
}

/// The folder with the session and the app's copy of what it has seen. Only one terminal at a time has it.
pub struct Folder {
    path: PathBuf,
    _lock: fs::File,
}

fn set(name: &str) -> Option<PathBuf> {
    env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from)
}

impl Folder {
    pub fn usual() -> PathBuf {
        let data = set("PURRLOR_TUI_DATA").or_else(|| set("XDG_DATA_HOME").map(|data| data.join("purrlor-tui")));
        data.or_else(|| set("HOME").map(|home| home.join(".local/share/purrlor-tui"))).unwrap_or_else(|| "purrlor-tui".into())
    }

    pub fn open(path: &Path) -> Result<Self, String> {
        let why = |error: &dyn std::fmt::Display| format!("{}: {error}", path.display());
        fs::create_dir_all(path).map_err(|error| why(&error))?;
        // Their messages are in there.
        #[cfg(unix)]
        fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o700)).map_err(|error| why(&error))?;
        let lock = fs::File::create(path.join("lock")).map_err(|error| why(&error))?;
        match lock.try_lock() {
            Ok(()) => Ok(Self { path: path.into(), _lock: lock }),
            Err(fs::TryLockError::WouldBlock) => Err("Purrlor is open in another terminal already. To have it twice, give the second one a folder of its own: PURRLOR_TUI_DATA=~/other purrlor-tui".into()),
            Err(fs::TryLockError::Error(error)) => Err(why(&error)),
        }
    }

    pub fn session(&self) -> Option<Session> {
        fs::read(self.path.join("session.json")).ok().and_then(|text| serde_json::from_slice(&text).ok())
    }

    /// Only this person's own programs can read it.
    pub fn keep(&self, session: &Session) -> io::Result<()> {
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options.open(self.path.join("session.json"))?.write_all(&serde_json::to_vec(session)?)
    }

    /// The connection, with what this device has of it already.
    pub fn start(&self, session: &Session) -> Result<Client, String> {
        let store = Store::open(&self.path.join("store.sqlite")).map_err(|error| format!("the app's database can't be opened: {error}"))?;
        Ok(Client::start(store, Options::new(format!("{}/api/v1/live", session.origin.replacen("http", "ws", 1)), &session.token, app_name())))
    }

    /// Leaves nothing of the person here. The connection has to be gone.
    pub fn forget(&self) {
        for name in ["session.json", "store.sqlite", "store.sqlite-wal", "store.sqlite-shm"] {
            let _ = fs::remove_file(self.path.join(name));
        }
    }
}

/// What the list of devices calls this one.
pub fn app_name() -> String {
    format!("Terminal on {}", if cfg!(windows) { "Windows" } else if cfg!(target_os = "macos") { "Mac" } else { "Linux" })
}

fn http() -> reqwest::Client {
    reqwest::Client::new()
}

async fn send(origin: &str, method: reqwest::Method, path: &str, token: &str, body: Option<Value>) -> Result<Value, Failure> {
    let mut request = http().request(method, format!("{origin}/api/v1/{path}")).timeout(Duration::from_secs(20));
    if !token.is_empty() {
        request = request.bearer_auth(token);
    }
    if let Some(body) = body {
        request = request.json(&body);
    }
    let Ok(answer) = request.send().await else { return Err(Code::HomeOffline.into()) };
    let fine = answer.status().is_success();
    let body: Value = answer.json().await.unwrap_or_default();
    if fine { Ok(body) } else { Err(decode(&encode(&body)).unwrap_or(Code::ServerError.into())) }
}

/// What came of a password.
pub enum In {
    Done(Session),
    /// The server wants a code as well: from an authenticator app, or a recovery code.
    Second { origin: String, ticket: String },
}

fn session(origin: String, answer: &Value) -> Result<Session, String> {
    let token = answer["session"].as_str().ok_or_else(|| words::why(Code::ServerError))?.to_owned();
    Ok(Session { origin, token })
}

pub async fn sign_in(server: &str, name: &str, password: &str) -> Result<In, String> {
    let server = server.trim().trim_end_matches('/');
    let origin = if server.contains("://") { server.to_owned() } else { format!("https://{server}") };
    if !is_private(&origin) {
        return Err("The address has to begin with https://, or the password could be read on its way.".into());
    }
    let about = send(&origin, reqwest::Method::GET, "server", "", None).await.map_err(|_| format!("There is no Purrlor server at {origin}."))?;
    if about["domain"].as_str().is_none() {
        return Err(format!("There is no Purrlor server at {origin}."));
    }
    let asked = send(&origin, reqwest::Method::POST, "auth/login", "", Some(json!({ "name": name, "password": password, "app": app_name() }))).await;
    let answer = asked.map_err(|failure| if failure.code == Code::SignedOut { "That name and password don't go together.".into() } else { words::failure(&failure) })?;
    let Some(ticket) = answer["ticket"].as_str() else { return session(origin, &answer).map(In::Done) };
    let steps: Vec<&str> = answer["second"].as_array().map(|steps| steps.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    if steps.iter().all(|step| *step == "passkey") {
        return Err("Your second step is a passkey, which a terminal can't use. Add an authenticator app to your account first.".into());
    }
    Ok(In::Second { ticket: ticket.into(), origin })
}

/// Over anything but HTTPS only to this very machine.
fn is_private(origin: &str) -> bool {
    let Some((scheme, rest)) = origin.split_once("://") else { return false };
    let host = rest.split('/').next().unwrap_or_default();
    let host = host.strip_prefix('[').and_then(|host| host.split_once(']')).map_or_else(|| host.split(':').next().unwrap_or_default(), |(host, _)| host);
    scheme == "https" || (scheme == "http" && matches!(host, "localhost" | "127.0.0.1" | "::1"))
}

pub async fn second(origin: String, ticket: &str, code: &str) -> Result<Session, String> {
    let asked = send(&origin, reqwest::Method::POST, "auth/second", "", Some(json!({ "ticket": ticket, "code": code.trim(), "app": app_name() }))).await;
    let answer = asked.map_err(|failure| if failure.code == Code::SignedOut { "That code isn't right, or it took too long. Esc starts again.".into() } else { words::failure(&failure) })?;
    session(origin, &answer)
}

pub async fn sign_out(session: &Session) -> bool {
    send(&session.origin, reqwest::Method::POST, "auth/logout", &session.token, None).await.is_ok_and(|_| true)
}

/// The person's downloads, or wherever they are if there is no such folder.
pub fn downloads() -> PathBuf {
    let usual = set("XDG_DOWNLOAD_DIR").or_else(|| set("HOME").or_else(|| set("USERPROFILE")).map(|home| home.join("Downloads")));
    usual.filter(|folder| folder.is_dir()).or_else(|| env::current_dir().ok()).unwrap_or_default()
}

/// What can be opened right away, and the ending it gets for that. The name that someone gave a file says nothing
/// here: the system would believe it.
fn ending(kind: &str) -> Option<&'static str> {
    Some(match kind.split(';').next().unwrap_or_default().trim() {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/avif" => "avif",
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        "audio/mpeg" => "mp3",
        "audio/ogg" => "ogg",
        "audio/wav" | "audio/x-wav" => "wav",
        "audio/mp4" => "m4a",
        "audio/webm" => "weba",
        "audio/flac" => "flac",
        "application/pdf" => "pdf",
        "text/plain" => "txt",
        _ => return None,
    })
}

/// Fetches a file by the address the server gave for it. What is harmless is put aside to be opened, which is the
/// answer's `true`; anything else goes to the person's downloads under its own name.
pub async fn fetch(origin: &str, query: &str, file: &File, downloads: &Path) -> Result<(PathBuf, bool), String> {
    let lost = || "The file couldn't be fetched.".to_owned();
    let answer = http().get(format!("{origin}/media/{}?{query}", file.media)).send().await.and_then(reqwest::Response::error_for_status).map_err(|_| lost())?;
    let mut bytes = answer.bytes().await.map_err(|_| lost())?.to_vec();
    if let Some(key) = &file.key {
        bytes = unlocked(key, &bytes).ok_or("The file is damaged, or isn't what was sent.")?;
    }
    let kept = |error: io::Error| format!("The file couldn't be kept: {error}");
    if let Some(ending) = ending(&file.kind) {
        let folder = env::temp_dir().join(format!("purrlor-{:032x}", rand::random::<u128>()));
        let mut make = fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut make, 0o700);
        make.create(&folder).map_err(kept)?;
        let path = folder.join(format!("file.{ending}"));
        fs::write(&path, bytes).map_err(kept)?;
        return Ok((path, true));
    }
    into(downloads, &file.name, &bytes).map(|path| (path, false)).map_err(kept)
}

/// Opens what was encrypted for a DM.
fn unlocked(key: &[u8], bytes: &[u8]) -> Option<Vec<u8>> {
    let (&1, rest) = bytes.split_first()? else { return None };
    let (nonce, body) = rest.split_at_checked(12)?;
    let nonce: &[u8; 12] = nonce.try_into().ok()?;
    Aes256Gcm::new_from_slice(key).ok()?.decrypt(nonce.into(), body).ok()
}

/// A name from someone else says nothing about where, and takes no other file's place.
fn into(folder: &Path, name: &str, bytes: &[u8]) -> io::Result<PathBuf> {
    let name: String = name.chars().map(|letter| if letter.is_control() || "/\\:*?\"<>|".contains(letter) { '_' } else { letter }).collect();
    let name = Some(name.trim().trim_start_matches('.')).filter(|name| !name.is_empty()).unwrap_or("file").to_owned();
    let (stem, end) = name.rsplit_once('.').map_or((name.as_str(), String::new()), |(stem, end)| (stem, format!(".{end}")));
    for count in 0..1000 {
        let path = folder.join(if count == 0 { name.clone() } else { format!("{stem} ({count}){end}") });
        match fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => return file.write_all(bytes).map(|()| path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn passwords_go_over_https_only() {
        for fine in ["https://purr.example", "http://localhost:8080", "http://127.0.0.1", "http://[::1]:80/"] {
            assert!(is_private(fine), "{fine}");
        }
        for bad in ["http://purr.example", "http://localhost.evil.example", "ftp://localhost", "http://192.168.1.2"] {
            assert!(!is_private(bad), "{bad}");
        }
    }

    #[test]
    fn a_files_name_goes_nowhere_else() {
        let folder = tempfile::tempdir().unwrap();
        for (name, kept) in [("../../.bashrc", "_.._.bashrc"), (".profile", "profile"), ("a.txt", "a.txt"), ("a.txt", "a (1).txt"), ("", "file"), ("x\u{1b}[2J.sh", "x_[2J.sh")] {
            assert_eq!(into(folder.path(), name, b"x").unwrap(), folder.path().join(kept), "{name}");
        }
        // Nor is a program opened because it says that it is a picture.
        assert_eq!((ending("image/png"), ending("application/x-desktop"), ending("text/html"), ending("image/svg+xml")), (Some("png"), None, None, None));
    }

    #[test]
    fn a_folder_is_used_once() {
        let folder = tempfile::tempdir().unwrap();
        let first = Folder::open(folder.path()).unwrap();
        assert!(Folder::open(folder.path()).is_err());
        first.keep(&Session { origin: "https://purr.example".into(), token: "t".into() }).unwrap();
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&fs::metadata(folder.path().join("session.json")).unwrap().permissions()) & 0o777, 0o600);
        assert!(first.session().is_some());
        first.forget();
        assert!(first.session().is_none());
        drop(first);
        assert!(Folder::open(folder.path()).is_ok());
    }
}
