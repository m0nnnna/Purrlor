//! What an admin changes in the app while the server runs. It is kept in the database, over what the server was
//! started with: `config.rs` says what counts where nothing was set.
use std::{sync::{Arc, PoisonError, RwLock}, time::Duration};

use purrlor_protocol::{Code, is_project};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgPool};

use crate::{App, Config, Limits, Mediamtx, auth::{seal, unseal}, error::{Error, Result}, mail::{Mail, address, is_server}};

/// As it is stored. What is missing was never set.
#[derive(FromRow, Clone, Default)]
struct Kept {
    sign_up: Option<bool>,
    sign_up_code: Option<String>,
    sign_up_email: Option<bool>,
    mail_server: Option<String>,
    mail_user: Option<String>,
    mail_password: Option<Vec<u8>>,
    mail_from: Option<String>,
    upload_mb: Option<i32>,
    video_mb: Option<i32>,
    calls: Option<bool>,
    streams: Option<bool>,
    stream_address: Option<String>,
    stream_kbps: Option<i32>,
    streams_most: Option<i32>,
    uplink_mbps: Option<i32>,
    replay_hours: Option<i32>,
    replays_gb: Option<i32>,
    bug_projects: Option<String>,
    previews: Option<bool>,
    videos_most: Option<i32>,
    stream_hours: Option<i32>,
}

/// What counts now.
#[derive(Clone)]
pub struct Now {
    pub sign_up: bool,
    /// What one has to know to make an account. Nothing if that is empty.
    pub sign_up_code: String,
    /// Whether one needs an address, which is confirmed.
    pub sign_up_email: bool,
    pub mail: Option<Mail>,
    /// The largest file, and the largest of a video post, in bytes.
    pub upload: u64,
    pub video: u64,
    pub calls: bool,
    pub streams: bool,
    /// The MediaMTX there is, whether streams are on or not.
    pub mediamtx: Option<Arc<Mediamtx>>,
    /// What bugs can be reported of. With none, nobody can report any.
    pub bug_projects: Vec<String>,
    /// Whether this server looks at what links lead to, for anyone.
    pub previews: bool,
    /// The most videos one person may have.
    pub videos_most: u32,
}

impl Now {
    /// The largest file of any kind.
    pub fn most(&self) -> u64 {
        self.upload.max(self.video)
    }

    /// How much one person may upload a second, and how much at once: two of the largest, if an admin allows larger ones.
    pub fn uploads(&self, limits: &Limits) -> (f64, f64) {
        let (second, once) = limits.uploads;
        (second, if self.most() > limits.upload.max(limits.video) { once.max(2.0 * self.most() as f64) } else { once })
    }

    fn of(config: &Config, kept: Kept) -> Self {
        let bug_projects = projects(kept.bug_projects.as_deref().unwrap_or(BUGS));
        let bytes = |set: Option<i32>, usual: u64| set.and_then(|set| u64::try_from(set).ok()).map_or(usual, |set| set << 20);
        let mediamtx = config.streams.clone().map(|mut set| {
            let number = |new: Option<i32>, usual: u32| new.and_then(|new| u32::try_from(new).ok()).unwrap_or(usual);
            set.address = kept.stream_address.unwrap_or(set.address);
            set.bitrate = number(kept.stream_kbps, set.bitrate);
            set.uplink = number(kept.uplink_mbps, set.uplink);
            set.longest = number(kept.stream_hours, 0).checked_mul(60 * 60).filter(|seconds| *seconds > 0).map_or(set.longest, |seconds| Duration::from_secs(seconds.into()));
            set.most = kept.streams_most.and_then(|most| usize::try_from(most).ok()).unwrap_or(set.most);
            set.keep = kept.replay_hours.and_then(|hours| u64::try_from(hours).ok()).map_or(set.keep, |hours| Duration::from_secs(hours * 60 * 60));
            set.room = kept.replays_gb.and_then(|room| u64::try_from(room).ok()).map_or(set.room, |room| room << 30);
            Arc::new(set)
        });
        let mail = kept.mail_server.filter(|server| !server.is_empty()).and_then(|server| server.parse().ok()).map(|server| Mail {
            server,
            user: kept.mail_user.unwrap_or_default(),
            password: kept.mail_password.and_then(|sealed| unseal(&config.secret, &sealed)).and_then(|plain| String::from_utf8(plain).ok()).unwrap_or_default(),
            from: kept.mail_from.unwrap_or_default(),
        });
        Self {
            sign_up_code: kept.sign_up_code.unwrap_or_default(),
            sign_up_email: kept.sign_up_email.unwrap_or_default(),
            mail,
            sign_up: kept.sign_up.unwrap_or(config.sign_up),
            upload: bytes(kept.upload_mb, config.limits.upload),
            video: bytes(kept.video_mb, config.limits.video),
            calls: config.voice.is_some() && kept.calls.unwrap_or(config.calls_on),
            streams: mediamtx.is_some() && kept.streams.unwrap_or(config.streams_on),
            mediamtx,
            bug_projects,
            previews: kept.previews.unwrap_or(config.previews_on),
            videos_most: kept.videos_most.and_then(|most| u32::try_from(most).ok()).unwrap_or(config.limits.videos),
        }
    }
}

/// Where nobody has said anything else.
const BUGS: &str = "purrlor";

/// Names with commas or spaces between them. What can't be one is left out.
fn projects(said: &str) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    for name in said.split([',', ' ', '\n']).map(|name| name.trim().to_lowercase()).filter(|name| is_project(name)) {
        if !all.contains(&name) && all.len() < 50 {
            all.push(name);
        }
    }
    all
}

pub struct Settings {
    now: RwLock<Arc<Now>>,
    /// One reads them at a time, so that nothing older is put over something newer.
    turn: tokio::sync::Mutex<()>,
}

impl Settings {
    pub async fn new(config: &Config, db: &PgPool) -> sqlx::Result<Self> {
        Ok(Self { now: RwLock::new(Arc::new(read(config, db).await?)), turn: tokio::sync::Mutex::default() })
    }

    pub fn now(&self) -> Arc<Now> {
        self.now.read().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

async fn read(config: &Config, db: &PgPool) -> sqlx::Result<Now> {
    let kept: Kept = sqlx::query_as("select sign_up, sign_up_code, sign_up_email, mail_server, mail_user, mail_password, mail_from, upload_mb, video_mb, calls, streams, stream_address, stream_kbps, streams_most, uplink_mbps, replay_hours, replays_gb, bug_projects, previews, videos_most, stream_hours from settings").fetch_one(db).await?;
    Ok(Now::of(config, kept))
}

/// What the app shows and sends back. Numbers are in the units people think in.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(deny_unknown_fields)]
pub struct Shown {
    pub sign_up: bool,
    pub sign_up_code: String,
    pub sign_up_email: bool,
    pub mail_server: String,
    pub mail_user: String,
    /// Never what it is, only `KEPT` if there is one.
    pub mail_password: String,
    pub mail_from: String,
    pub upload_mb: u32,
    pub video_mb: u32,
    pub calls: bool,
    pub streams: bool,
    pub stream_address: String,
    pub stream_kbps: u32,
    pub streams_most: u32,
    pub uplink_mbps: u32,
    pub replay_hours: u32,
    pub replays_gb: u32,
    pub bug_projects: String,
    pub previews: bool,
    pub videos_most: u32,
    pub stream_hours: u32,
}

/// Stands for the password that is kept.
const KEPT: &str = "********";

pub fn shown(app: &App) -> Shown {
    let now = app.settings.now();
    let streams = now.mediamtx.as_ref();
    let small = |number: u64| u32::try_from(number).unwrap_or(u32::MAX);
    let mail = now.mail.as_ref();
    Shown {
        sign_up: now.sign_up,
        sign_up_code: now.sign_up_code.clone(),
        sign_up_email: now.sign_up_email,
        mail_server: mail.map(|mail| mail.server.as_str().trim_end_matches('/').to_owned()).unwrap_or_default(),
        mail_user: mail.map(|mail| mail.user.clone()).unwrap_or_default(),
        mail_password: mail.filter(|mail| !mail.password.is_empty()).map(|_| KEPT.into()).unwrap_or_default(),
        mail_from: mail.map(|mail| mail.from.clone()).unwrap_or_default(),
        upload_mb: small(now.upload >> 20),
        video_mb: small(now.video >> 20),
        calls: now.calls,
        streams: now.streams,
        stream_address: streams.map(|set| set.address.clone()).unwrap_or_default(),
        stream_kbps: streams.map_or(0, |set| set.bitrate),
        streams_most: streams.map_or(0, |set| small(set.most as u64)),
        uplink_mbps: streams.map_or(0, |set| set.uplink),
        replay_hours: streams.map_or(0, |set| small(set.keep.as_secs() / 3600)),
        replays_gb: streams.map_or(0, |set| small(set.room >> 30)),
        bug_projects: now.bug_projects.join(", "),
        previews: now.previews,
        videos_most: now.videos_most,
        stream_hours: streams.map_or(0, |set| small(set.longest.as_secs() / 3600)),
    }
}

/// `rtmp://purr.example/live`, or with a port. It is shown to people as it is.
pub fn is_stream_address(text: &str) -> bool {
    let Some(rest) = text.strip_prefix("rtmp://").or_else(|| text.strip_prefix("rtmps://")) else { return false };
    let Some(host) = rest.strip_suffix("/live") else { return false };
    (1..=260).contains(&host.len()) && host.bytes().all(|byte| byte.is_ascii_alphanumeric() || b".-:[]".contains(&byte))
}

/// Stores what is different from now, and writes it to the audit log. It counts at once. What isn't in `new` stays.
pub async fn change(app: &App, new: serde_json::Map<String, serde_json::Value>, by: purrlor_protocol::Id) -> Result<()> {
    let old = shown(app);
    let mut all = serde_json::to_value(&old).map_err(Error::ours)?;
    all.as_object_mut().into_iter().for_each(|all| all.extend(new.clone()));
    let mut new: Shown = serde_json::from_value(all).map_err(|_| Code::BadRequest)?;
    new.bug_projects = projects(&new.bug_projects).join(", ");
    let within = |value: u32, least: u32, most: u32| (least..=most).contains(&value);
    if !within(new.upload_mb, 1, 4096) || !within(new.video_mb, 1, 4096) || !within(new.videos_most, 1, 100_000) {
        return Err(Code::BadRequest.into());
    }
    for field in [&mut new.sign_up_code, &mut new.mail_server, &mut new.mail_user, &mut new.mail_from] {
        *field = field.trim().to_owned();
    }
    if new.sign_up_code.len() > 100 || new.sign_up_code.chars().any(|c| c.is_whitespace() || c.is_control()) || new.mail_user.len() > 300 || new.mail_password.len() > 1000 {
        return Err(Code::BadRequest.into());
    }
    if new.mail_server.is_empty() {
        // Without a mail server nobody could confirm anything.
        if new.sign_up_email {
            return Err(Code::BadRequest.into());
        }
        (new.mail_user, new.mail_password, new.mail_from) = Default::default();
    } else if !is_server(&new.mail_server) || address(&new.mail_from).is_none() {
        return Err(Code::BadRequest.into());
    } else if new.mail_server != old.mail_server && new.mail_password == KEPT && !old.mail_password.is_empty() {
        // The password of one server isn't given to another.
        return Err(Code::BadRequest.into());
    }
    let (calls, streams) = (app.config.voice.is_some(), app.config.streams.is_some());
    if (new.calls && !calls) || (new.streams && !streams) {
        return Err(Code::NotFound.into());
    }
    if streams && !(is_stream_address(&new.stream_address) && within(new.stream_kbps, 500, 100_000) && within(new.streams_most, 1, 100) && within(new.uplink_mbps, 1, 100_000) && within(new.stream_hours, 1, 720) && new.replay_hours <= 8760 && new.replays_gb <= 100_000) {
        return Err(Code::BadRequest.into());
    }

    let mut tx = app.db.begin().await?;
    let mut said = Vec::new();
    // Only what someone changed is stored: the rest goes on following the server's own settings.
    macro_rules! put {
        ($field:ident, $kind:ty, $words:expr) => {
            if new.$field != old.$field {
                sqlx::query(concat!("update settings set ", stringify!($field), " = $1")).bind(new.$field.clone() as $kind).execute(&mut *tx).await?;
                said.push($words);
            }
        };
    }
    let switched = |on: bool| if on { "on" } else { "off" };
    put!(sign_up, bool, format!("signing up turned {}", switched(new.sign_up)));
    put!(sign_up_code, String, if new.sign_up_code.is_empty() { "signing up needs no code any more".into() } else { "new code to sign up with".to_owned() });
    put!(sign_up_email, bool, format!("confirming an address to sign up turned {}", switched(new.sign_up_email)));
    put!(mail_server, String, if new.mail_server.is_empty() { "mail server taken out".into() } else { format!("mail server set to {}", new.mail_server) });
    put!(mail_user, String, "user of the mail server changed".to_owned());
    put!(mail_from, String, format!("mail is sent from {}", new.mail_from));
    if new.mail_password != old.mail_password {
        let sealed = (!new.mail_password.is_empty()).then(|| seal(&app.config.secret, new.mail_password.as_bytes()));
        sqlx::query("update settings set mail_password = $1").bind(sealed).execute(&mut *tx).await?;
        said.push("password of the mail server changed".into());
    }
    put!(bug_projects, String, format!("projects for bug reports set to {}", if new.bug_projects.is_empty() { "none" } else { &new.bug_projects }));
    put!(upload_mb, i32, format!("largest file set to {} MB", new.upload_mb));
    put!(video_mb, i32, format!("largest video set to {} MB", new.video_mb));
    put!(videos_most, i32, format!("videos for each person limited to {}", new.videos_most));
    put!(previews, bool, format!("previews of links turned {}", switched(new.previews)));
    if calls {
        put!(calls, bool, format!("calls turned {}", switched(new.calls)));
    }
    if streams {
        put!(streams, bool, format!("live streams turned {}", switched(new.streams)));
        put!(stream_address, String, format!("streaming address set to {}", new.stream_address));
        put!(stream_kbps, i32, format!("streams limited to {} kbps", new.stream_kbps));
        put!(streams_most, i32, format!("streams at once set to {}", new.streams_most));
        put!(stream_hours, i32, format!("the longest stream set to {} hours", new.stream_hours));
        put!(uplink_mbps, i32, format!("upload speed set to {} Mbps", new.uplink_mbps));
        put!(replay_hours, i32, format!("replays kept for {} hours", new.replay_hours));
        put!(replays_gb, i32, format!("replays limited to {} GB", new.replays_gb));
    }
    for line in &said {
        sqlx::query("insert into server_audit (by, action) values ($1, $2)").bind(by.0).bind(line).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    look(app).await
}

/// Takes what is stored now. Whoever is connected comes back when what they were told on connecting has changed.
pub async fn look(app: &App) -> Result<()> {
    let turn = app.settings.turn.lock().await;
    let new = read(&app.config, &app.db).await?;
    let old = std::mem::replace(&mut *app.settings.now.write().unwrap_or_else(PoisonError::into_inner), Arc::new(new.clone()));
    drop(turn);
    if old.streams && !new.streams {
        crate::streams::stop_all(app).await?;
    }
    if old.calls && !new.calls {
        crate::voice::stop_all(app);
    }
    if (old.upload, old.video, old.calls, old.streams) != (new.upload, new.video, new.calls, new.streams) {
        app.hub.stop(crate::hub::Stop::Going, |_, _| true);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::is_stream_address;

    #[test]
    fn addresses_for_obs() {
        for good in ["rtmp://purr.example/live", "rtmps://purr.example:1936/live", "rtmp://192.168.1.8/live", "rtmp://[::1]:1935/live"] {
            assert!(is_stream_address(good), "{good}");
        }
        for bad in ["", "http://purr.example/live", "rtmp:///live", "rtmp://purr.example", "rtmp://purr.example/live/x", "rtmp://purr example/live", "rtmp://a@b/live"] {
            assert!(!is_stream_address(bad), "{bad}");
        }
    }
}
