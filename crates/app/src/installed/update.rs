//! Updates, by the scheme of the app before this one, so that either can install what the release workflow
//! publishes: releases of the repository tagged `desktop-vX.Y.Z`, each file with a `.sig` beside it. That is an
//! ECDSA P-256 signature over `purrlor-desktop-update\n<version>\n<SHA-256 of the file>\n`, as raw r and s, in
//! base64. The version is inside, so an old file can't be passed off as a new one. A download that doesn't
//! verify is deleted and never run, and it is verified again right before it is installed.
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

use data_encoding::{BASE64, HEXLOWER};
use dioxus::prelude::*;
use p256::ecdsa::{Signature, VerifyingKey, signature::Verifier};
use serde::Deserialize;
use sha2::{Digest, Sha256};

/// Whose releases, and the key their files are signed with. The private half is only in the Actions secret.
const REPOSITORY: &str = "m0nnnna/Purrlor";
const PUBLIC_KEY: &str = "MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAE/jEyOY0h+ikyiv7H4+c+uO+djfL9ecSMgnibq3BGqp1gsR5zvW3+D2W/t7jdGTOCac2zdKVn+KrpQyuMYN6X8A==";
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
const TAG: &str = "desktop-v";

/// Only a build for tests can be pointed elsewhere, and a released one can't be such a build.
#[cfg(all(feature = "test-updates", not(debug_assertions)))]
compile_error!("test-updates is for tests: it must not be in a release build");

fn test_setting(name: &str) -> Option<String> {
    if cfg!(feature = "test-updates") { std::env::var(name).ok().filter(|value| !value.is_empty()) } else { None }
}

fn releases_address() -> String {
    test_setting("PURRLOR_TEST_UPDATES").unwrap_or_else(|| format!("https://api.github.com/repos/{REPOSITORY}/releases?per_page=30"))
}

fn public_key() -> String {
    test_setting("PURRLOR_TEST_UPDATE_KEY").unwrap_or_else(|| PUBLIC_KEY.to_owned())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Windows,
    Deb,
}

impl Kind {
    fn asset(self) -> &'static str {
        match self {
            Self::Windows => "Purrlor-Setup.exe",
            Self::Deb => "purrlor_amd64.deb",
        }
    }

    /// How this copy was installed. One run some other way only says that a new version is out.
    pub fn of_this_copy() -> Option<Self> {
        match test_setting("PURRLOR_TEST_INSTALL").as_deref() {
            Some("windows") => return Some(Self::Windows),
            Some("deb") => return Some(Self::Deb),
            _ => {}
        }
        let program = std::env::current_exe().ok()?;
        if cfg!(windows) {
            let installed = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Programs").join("Purrlor");
            (program.parent() == Some(installed.as_path())).then_some(Self::Windows)
        } else {
            (program.starts_with("/opt/Purrlor/") && Path::new("/var/lib/dpkg/info/purrlor.list").exists()).then_some(Self::Deb)
        }
    }

    /// Whether quitting may install it: not where that asks for a password.
    pub fn quiet(self) -> bool {
        self == Self::Windows
    }
}

/// `1.2.3`, `v1.2.3` or `1.2`. Anything else is none.
pub fn version(text: &str) -> Option<[u64; 3]> {
    let text = text.trim();
    let mut parts = text.strip_prefix('v').unwrap_or(text).split('.');
    let mut number = || parts.next().filter(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit())).and_then(|part| part.parse().ok());
    let (first, second) = (number()?, number()?);
    let rest: Vec<&str> = parts.collect();
    let third = match rest[..] {
        [] => 0,
        [third] if third.bytes().all(|byte| byte.is_ascii_digit()) => third.parse().ok()?,
        _ => return None,
    };
    Some([first, second, third])
}

fn signed_text(version: &str, hash: &str) -> String {
    format!("purrlor-desktop-update\n{version}\n{}\n", hash.to_lowercase())
}

/// Whether `signature` (base64) is the key's (base64 of its SPKI) over this version and this file's hash.
pub fn signed(key: &str, version: &str, hash: &str, signature: &str) -> bool {
    // What comes before the point in every P-256 public key.
    const HEAD: [u8; 26] = [0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00];
    let read = |text: &str| BASE64.decode(text.trim().as_bytes()).ok();
    let Some(key) = read(key).and_then(|key| VerifyingKey::from_sec1_bytes(key.strip_prefix(&HEAD)?).ok()) else { return false };
    let Some(signature) = read(signature).and_then(|signature| Signature::from_slice(&signature).ok()) else { return false };
    key.verify(signed_text(version, hash).as_bytes(), &signature).is_ok()
}

fn hash_of(path: &Path) -> io::Result<String> {
    let (mut file, mut hash, mut piece) = (File::open(path)?, Sha256::new(), vec![0; 1 << 16]);
    loop {
        let length = file.read(&mut piece)?;
        if length == 0 {
            return Ok(HEXLOWER.encode(&hash.finalize()));
        }
        hash.update(&piece[..length]);
    }
}

fn file_signed(key: &str, version: &str, path: &Path, signature: &str) -> bool {
    hash_of(path).is_ok_and(|hash| signed(key, version, &hash, signature))
}

#[derive(Debug, Deserialize)]
struct Listed {
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    tag_name: String,
    html_url: String,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Debug, Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    pub version: String,
    pub page: String,
    pub file: Option<String>,
    pub signature: Option<String>,
}

/// The newest release after `current`, with the addresses of the file for this kind of copy. Never an older one.
fn newest(listed: &str, current: &str, asset: Option<&str>) -> Result<Option<Release>, serde_json::Error> {
    let current = version(current).unwrap_or_default();
    let all: Vec<Listed> = serde_json::from_str(listed)?;
    let newest = all
        .into_iter()
        .filter(|release| !release.draft && !release.prerelease)
        .filter_map(|release| Some((version(release.tag_name.strip_prefix(TAG)?)?, release)))
        .filter(|(there, _)| *there > current)
        .max_by_key(|(there, _)| *there);
    Ok(newest.map(|([a, b, c], release)| {
        let address = |name: String| release.assets.iter().find(|asset| asset.name == name).map(|asset| asset.browser_download_url.clone());
        Release { version: format!("{a}.{b}.{c}"), page: release.html_url.clone(), file: asset.and_then(|asset| address(asset.into())), signature: asset.and_then(|asset| address(format!("{asset}.sig"))) }
    }))
}

#[derive(Debug, Clone, PartialEq, Default)]
pub enum Status {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Downloading { version: String },
    Ready { version: String },
    /// With a version, one is out that isn't installed.
    Failed { version: Option<String>, why: &'static str, page: Option<String> },
}

impl Status {
    pub fn words(&self) -> String {
        match self {
            Self::Idle => format!("Purrlor desktop {CURRENT}"),
            Self::Checking => "Checking for updates…".into(),
            Self::UpToDate => format!("Purrlor desktop {CURRENT}, up to date."),
            Self::Downloading { version } => format!("Downloading {version}…"),
            Self::Ready { version } => match Kind::of_this_copy().map(Kind::quiet) {
                Some(true) => format!("{version} is ready. Restart Purrlor to update, or it updates next time you quit it."),
                _ => format!("{version} is ready. Restart Purrlor to update; it asks for your password to install it."),
            },
            Self::Failed { version: Some(version), why, .. } => format!("{version} is out. {why}"),
            Self::Failed { why, .. } => (*why).into(),
        }
    }

    pub fn busy(&self) -> bool {
        matches!(self, Self::Checking | Self::Downloading { .. })
    }
}

pub static STATUS: GlobalSignal<Status> = Signal::global(Status::default);

/// Two minutes after the start, out of the way of everything else.
pub fn first_check() -> Duration {
    Duration::from_secs(test_setting("PURRLOR_TEST_FIRST_CHECK").and_then(|seconds| seconds.parse().ok()).unwrap_or(120))
}

fn folder() -> PathBuf {
    crate::host::folder().join("Updates")
}

fn downloaded(version: &str) -> PathBuf {
    folder().join(format!("update-{version}.bin"))
}

fn beside(path: &Path, end: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(end);
    name.into()
}

fn client() -> Option<reqwest::Client> {
    reqwest::Client::builder().user_agent(format!("PurrlorDesktop/{CURRENT}")).connect_timeout(Duration::from_secs(20)).read_timeout(Duration::from_secs(60)).build().ok()
}

async fn fetch(client: &reqwest::Client, address: &str) -> Option<reqwest::Response> {
    client.get(address).header("Accept", "application/vnd.github+json, */*").send().await.ok()?.error_for_status().ok()
}

/// Looks for a newer release, and downloads it if this copy can install one.
pub async fn check() {
    if STATUS.peek().busy() || matches!(*STATUS.peek(), Status::Ready { .. }) {
        return;
    }
    *STATUS.write() = Status::Checking;
    *STATUS.write() = look().await;
}

async fn look() -> Status {
    let failed = |why| Status::Failed { version: None, why, page: None };
    let kind = Kind::of_this_copy();
    let Some(client) = client() else { return failed("Couldn’t check for updates.") };
    let listed = async { fetch(&client, &releases_address()).await?.text().await.ok() };
    let Some(Ok(found)) = listed.await.map(|listed| newest(&listed, CURRENT, kind.map(Kind::asset))) else { return failed("Couldn’t check for updates.") };
    let Some(release) = found else { return Status::UpToDate };
    let Release { version, page, file: Some(file), signature: Some(signature) } = release.clone() else {
        return Status::Failed { version: Some(release.version), why: "Download the new version from its release page.", page: Some(release.page) };
    };
    *STATUS.write() = Status::Downloading { version: version.clone() };
    match download(&client, &version, &file, &signature).await {
        Ok(()) => Status::Ready { version },
        Err(why) => Status::Failed { version: Some(version), why, page: Some(page) },
    }
}

async fn download(client: &reqwest::Client, version: &str, file: &str, signature: &str) -> Result<(), &'static str> {
    const BROKE: &str = "The download didn’t finish.";
    fs::create_dir_all(folder()).map_err(|_| BROKE)?;
    let target = downloaded(version);
    let part = beside(&target, ".download");
    let signature = fetch(client, signature).await.ok_or(BROKE)?.text().await.map_err(|_| BROKE)?;
    let mut answer = fetch(client, file).await.ok_or(BROKE)?;
    let mut into = File::create(&part).map_err(|_| BROKE)?;
    while let Some(piece) = answer.chunk().await.map_err(|_| BROKE)? {
        into.write_all(&piece).map_err(|_| BROKE)?;
    }
    drop(into);
    let (key, number, checked) = (public_key(), version.to_owned(), part.clone());
    let text = signature.clone();
    let good = tokio::task::spawn_blocking(move || file_signed(&key, &number, &checked, &text)).await.unwrap_or(false);
    if !good {
        let _ = fs::remove_file(&part);
        return Err("The download didn’t match its signature, so it wasn’t installed.");
    }
    fs::rename(&part, &target).map_err(|_| BROKE)?;
    fs::write(beside(&target, ".sig"), signature.trim()).map_err(|_| BROKE)?;
    let _ = fs::remove_file(beside(&target, ".tried"));
    // Only the newest is kept.
    let name = format!("update-{version}.bin");
    for other in fs::read_dir(folder()).into_iter().flatten().flatten() {
        if !other.file_name().to_string_lossy().starts_with(&name) {
            let _ = fs::remove_file(other.path());
        }
    }
    Ok(())
}

/// At the start: a download from last time that is newer than this copy and still verifies is ready. Anything
/// else in the folder goes.
pub fn load_downloaded() -> Option<String> {
    let here = version(CURRENT)?;
    let entries: Vec<PathBuf> = fs::read_dir(folder()).ok()?.flatten().map(|entry| entry.path()).collect();
    for path in &entries {
        let Some(name) = path.file_name().and_then(|name| name.to_str()).and_then(|name| name.strip_prefix("update-")?.strip_suffix(".bin")) else { continue };
        if version(name).is_some_and(|there| there > here) && fs::read_to_string(beside(path, ".sig")).is_ok_and(|signature| file_signed(&public_key(), name, path, &signature)) {
            return Some(name.to_owned());
        }
    }
    for path in entries {
        let _ = fs::remove_file(path);
    }
    None
}

/// Whether installing this download was begun before. A copy that finds it so didn't become the new version: an
/// installer that fails starts the old one again, which mustn't then try for ever.
pub fn tried(version: &str) -> bool {
    beside(&downloaded(version), ".tried").exists()
}

/// Puts the downloaded update in place. The caller quits straight after. With `relaunch` the new version starts,
/// with `tray` hidden. False if it didn't verify or couldn't be started.
pub fn install(relaunch: bool, tray: bool) -> bool {
    let (Some(kind), Status::Ready { version }) = (Kind::of_this_copy(), STATUS.peek().clone()) else { return false };
    let _ = fs::write(beside(&downloaded(&version), ".tried"), "");
    let done = run_installer(kind, &version, relaunch, tray);
    if !done {
        *STATUS.write() = Status::Failed { version: Some(version), why: "The downloaded update didn’t check out.", page: None };
    }
    done
}

fn run_installer(kind: Kind, version: &str, relaunch: bool, tray: bool) -> bool {
    let file = downloaded(version);
    let Ok(signature) = fs::read_to_string(beside(&file, ".sig")) else { return false };
    // The installer and apt want their file by a name of its own. What is verified is that copy, the one that runs.
    let copy = folder().join(match kind {
        Kind::Windows => format!("Purrlor-Setup-{version}.exe"),
        Kind::Deb => format!("purrlor_{version}_amd64.deb"),
    });
    if fs::copy(&file, &copy).is_err() || !file_signed(&public_key(), version, &copy, &signature) {
        for gone in [&copy, &file, &beside(&file, ".sig")] {
            let _ = fs::remove_file(gone);
        }
        return false;
    }
    let mut command = match kind {
        Kind::Windows => {
            let mut command = Command::new(&copy);
            command.arg("/S");
            if relaunch {
                command.arg("/RELAUNCH");
                if tray {
                    command.arg("/TRAY");
                }
            }
            command
        }
        Kind::Deb => {
            // Purrlor comes back afterwards either way: updated, or as it was if the password wasn't given.
            let Ok(program) = std::env::current_exe() else { return false };
            let mut command = Command::new("/bin/sh");
            // This copy has to be gone first, or the new one takes it for still running.
            let again = match (relaunch, tray) {
                (false, _) => "",
                (true, false) => "; while kill -0 \"$4\" 2>/dev/null; do sleep 0.2; done; exec \"$3\"",
                (true, true) => "; while kill -0 \"$4\" 2>/dev/null; do sleep 0.2; done; exec \"$3\" --tray",
            };
            let pkexec = test_setting("PURRLOR_TEST_PKEXEC").unwrap_or_else(|| "pkexec".into());
            // A test never asks the real one.
            if cfg!(feature = "test-updates") && pkexec == "pkexec" {
                return false;
            }
            command.args(["-c", &format!("\"$1\" apt-get install -y --allow-downgrades \"$2\"{again}"), "purrlor-update", &pkexec]).arg(&copy).arg(program).arg(std::process::id().to_string());
            command
        }
    };
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    command.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A throwaway pair, made for this test with the release workflow's own script
    /// (`apps/desktop/scripts/sign-update.mjs`), over the file `made by the release workflow\n` as 3.1.0.
    const KEY: &str = "MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEzXBNOxvau5UW4vSP+xLt/sGrPYEmqBSQrJ7L2RPHHIv6t1+vrxakYGqzZL5bPVGub6C4xSs1om56CT3jolRBpg==";
    const SIGNATURE: &str = "iBWugE9QuCaoaVya2k7soj3d21zwy8N4kUuZKIPiW6EblA98heKH7V0sluNzP/aZ5V2KCyEMA//8SsbqrCTeqQ==";
    const FILE: &[u8] = b"made by the release workflow\n";

    fn hash(bytes: &[u8]) -> String {
        HEXLOWER.encode(&Sha256::digest(bytes))
    }

    #[test]
    fn takes_what_the_release_workflow_signs_and_nothing_else() {
        assert!(signed(KEY, "3.1.0", &hash(FILE), SIGNATURE));
        assert!(signed(KEY, "3.1.0", &hash(FILE).to_uppercase(), &format!("{SIGNATURE}\n")));
        assert!(!signed(KEY, "3.2.0", &hash(FILE), SIGNATURE), "another version");
        assert!(!signed(KEY, "3.1.0", &hash(b"made by someone else\n"), SIGNATURE), "another file");
        assert!(!signed(PUBLIC_KEY, "3.1.0", &hash(FILE), SIGNATURE), "another key");
        assert!(!signed(KEY, "3.1.0", &hash(FILE), "bm8="), "no signature");
        assert!(!signed("", "3.1.0", &hash(FILE), SIGNATURE), "no key");
    }

    #[test]
    fn the_released_key_is_read() {
        let der = BASE64.decode(PUBLIC_KEY.as_bytes()).expect("base64");
        assert!(VerifyingKey::from_sec1_bytes(&der[26..]).is_ok());
    }

    #[test]
    fn versions_are_in_order() {
        assert!(version("3.10.0") > version("3.9.9"));
        assert!(version("v4.0") > version("3.999.999"));
        assert_eq!(version("1.2"), Some([1, 2, 0]));
        for bad in ["", "1", "1.2.3.4", "1.2.x", "1..2", "-1.2.3", "1.2.3-rc1"] {
            assert_eq!(version(bad), None, "{bad}");
        }
    }

    #[test]
    fn only_a_newer_desktop_release_is_taken() {
        let release = |tag: &str, more: &str| format!(r#"{{"tag_name":"{tag}","html_url":"page/{tag}","assets":[{{"name":"purrlor_amd64.deb","browser_download_url":"deb/{tag}"}},{{"name":"purrlor_amd64.deb.sig","browser_download_url":"sig/{tag}"}}]{more}}}"#);
        let listed = format!("[{},{},{},{},{}]", release("v9.0.0", ""), release("android-v9.0.0", ""), release("desktop-v3.2.0", ""), release("desktop-v4.0.0", r#","draft":true"#), release("desktop-v3.1.0", ""));
        let found = newest(&listed, "3.0.0", Some("purrlor_amd64.deb")).expect("read").expect("one");
        assert_eq!((found.version.as_str(), found.file.as_deref(), found.signature.as_deref()), ("3.2.0", Some("deb/desktop-v3.2.0"), Some("sig/desktop-v3.2.0")));
        assert_eq!(newest(&listed, "3.2.0", None).expect("read"), None, "not the same again, and nothing older");
        assert_eq!(newest(&listed, "3.1.0", Some("Purrlor-Setup.exe")).expect("read").and_then(|found| found.file), None);
        assert!(newest("{}", "3.0.0", None).is_err());
    }
}
