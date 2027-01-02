//! Bringing everything over from the server before this one, which spoke Matrix. `docs/importing.md`.
//!
//! It can be done again: the same thing gets the same ID every time, and what an earlier run brought is replaced.
//! Everything is written in one go, or nothing is.
mod again;
mod old;
mod say;
mod write;

use std::{collections::{BTreeMap, BTreeSet, HashMap, HashSet}, fmt, sync::{Mutex, PoisonError}};

use aes::{Aes256, cipher::{KeyIvInit, StreamCipher}};
use data_encoding::{BASE64_NOPAD, BASE64URL_NOPAD};
use futures_util::{StreamExt, stream};
use purrlor_protocol::{File, Id};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{PgPool, types::Uuid};
use tokio::{fs, io::AsyncWriteExt};
use webauthn_rs::prelude::Url;

use crate::{App, Config, error::{Error, Result}, media};
use old::{May, Old, Room, World, text};

/// Files fetched at the same time.
const AT_ONCE: usize = 6;
/// The largest file that is taken along.
const MOST: u64 = 2 << 30;

pub struct Ask {
    /// Where the old server is, and what lets us read it.
    pub old: Url,
    pub token: String,
    /// Everyone who has an account there, by full name.
    pub people: Vec<String>,
    pub kept: Kept,
    /// Also if people have used this server since the last time. What they did in what came along is lost.
    pub again: bool,
}

/// What the old token server kept in files of its own.
#[derive(Default)]
pub struct Kept {
    /// How often each video was watched, by `owner|id`.
    views: HashMap<String, i64>,
    /// Who an admin hid from people who aren't signed in, by full name, and whose page alone.
    hidden: Vec<String>,
    off: HashSet<String>,
    /// Files an admin took down, by address.
    blocked: HashSet<String>,
    /// The bug reports people sent, and what became of them, in the order that happened.
    bugs: Vec<Value>,
    /// Lines of those that can't be read.
    unread: usize,
    /// What one could report bugs of, if the admin had said so.
    projects: Vec<String>,
}

impl Kept {
    /// From the folder it kept them in. One that isn't there says that there are none.
    pub fn read(folder: &std::path::Path) -> std::result::Result<Self, String> {
        let read = |name: &str| match std::fs::read_to_string(folder.join(name)) {
            Ok(text) => Ok(text),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            Err(error) => Err(format!("{}: {error}", folder.join(name).display())),
        };
        let lines = |text: String| text.lines().map(|line| line.split('#').next().unwrap_or_default().trim().to_owned()).filter(|line| !line.is_empty()).collect::<Vec<_>>();
        let views = match read("watch-views.json")? {
            none if none.is_empty() => Value::Null,
            text => serde_json::from_str(&text).map_err(|error| format!("watch-views.json: {error}"))?,
        };
        let bugs = read("bug-reports.jsonl")?;
        let bugs: Vec<Option<Value>> = bugs.lines().filter(|line| !line.trim().is_empty()).map(|line| serde_json::from_str(line).ok()).collect();
        Ok(Self {
            views: views["views"].as_object().into_iter().flatten().filter_map(|(video, count)| Some((video.clone(), count.as_i64()?))).collect(),
            hidden: lines(read("hidden-pages.txt")?),
            off: lines(read("public-off.txt")?).into_iter().collect(),
            blocked: lines(read("blocked-media.txt")?).into_iter().collect(),
            unread: bugs.iter().filter(|line| line.is_none()).count(),
            bugs: bugs.into_iter().flatten().collect(),
            projects: read("bug-projects.txt")?.split([',', ' ', '\n']).map(str::trim).filter(|project| !project.is_empty()).map(str::to_owned).collect(),
        })
    }
}

/// The same ID for the same thing every time, so that it can be brought over again.
pub fn id(what: &str) -> Id {
    let hash = blake3::derive_key("Purrlor 2026-12-30 what came from Matrix", what.as_bytes());
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&hash[..16]);
    Id(uuid::Builder::from_custom_bytes(bytes).into_uuid())
}

/// The webhook that one of the Purrlor before this one has become, from what its address says.
pub fn webhook_of(room: &str, key: &str) -> Id {
    id(&format!("{room} webhook {key}"))
}

pub use write::is_old_key;

/// The invite that a public Space's join link has become: such a link names the Space's room.
pub fn invite_of(room: &str) -> Id {
    id(&format!("{room} link"))
}

/// The post that an event has become.
pub fn post_of(event: &str) -> Id {
    id(event)
}

/// What someone is called here, from the first half of their name there.
pub fn name_of(name: &str) -> String {
    say::name(name)
}

/// How much there was, how much is here, and why the rest isn't.
#[derive(Default)]
pub struct Tally(BTreeMap<&'static str, Count>);

#[derive(Default)]
struct Count {
    old: i64,
    here: i64,
    left: BTreeMap<&'static str, i64>,
}

impl Tally {
    fn found(&mut self, what: &'static str, count: usize) {
        self.0.entry(what).or_default().old += count as i64;
    }

    fn left(&mut self, what: &'static str, why: &'static str) {
        self.less(what, why, 1);
    }

    fn less(&mut self, what: &'static str, why: &'static str, count: i64) {
        if count != 0 {
            *self.0.entry(what).or_default().left.entry(why).or_default() += count;
        }
    }

    /// Whether everything is here that wasn't left out on purpose.
    pub fn whole(&self) -> bool {
        self.0.values().all(|count| count.old == count.here + count.left.values().sum::<i64>())
    }

    fn json(&self) -> Value {
        self.0.iter().map(|(what, count)| (what.to_string(), serde_json::json!({ "old": count.old, "here": count.here, "left": count.left }))).collect::<serde_json::Map<_, _>>().into()
    }
}

impl fmt::Display for Tally {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "{:<26}{:>10}{:>10}", "", "there", "here")?;
        for (what, count) in &self.0 {
            let odd = count.old - count.here - count.left.values().sum::<i64>();
            writeln!(f, "{what:<26}{:>10}{:>10}{}", count.old, count.here, if odd == 0 { String::new() } else { format!("   {odd} UNACCOUNTED FOR") })?;
            for (why, count) in &count.left {
                writeln!(f, "{:>34}  {why}", format!("{:+}", -count))?;
            }
        }
        Ok(())
    }
}

/// A file someone put on the old server.
#[derive(Debug, Clone, PartialEq)]
struct Want {
    /// Who can see it.
    me: String,
    /// The key it is encrypted with, if it is.
    file: Value,
    /// It belongs to something that has no place here yet.
    keep: bool,
}

/// Every file named in this, but not smaller copies and what others said.
fn wants(value: &Value, me: &str, keep: bool, into: &mut BTreeMap<String, Want>) {
    const NOT: [&str; 6] = ["thumbnail_url", "thumbnail_file", "xyz.nekous.repost_of", "com.beeper.linkpreviews", "m.new_content", "m.relates_to"];
    match value {
        Value::String(address) if address.starts_with("mxc://") => {
            let there = into.entry(address.clone()).or_insert_with(|| Want { me: me.into(), file: Value::Null, keep });
            there.keep |= keep;
        }
        Value::Array(all) => all.iter().for_each(|value| wants(value, me, keep, into)),
        Value::Object(all) => {
            if all.contains_key("key") && all.contains_key("iv") && let Some(address) = all.get("url").and_then(Value::as_str) {
                into.insert(address.into(), Want { me: me.into(), file: value.clone(), keep });
                return;
            }
            for (key, value) in all {
                if key == "formatted_body" || key == "formatted" {
                    say::emotes(value.as_str().unwrap_or_default()).into_iter().for_each(|(_, address)| wants(&address.into(), me, keep, into));
                } else if !NOT.contains(&key.as_str()) {
                    wants(value, me, keep, into);
                }
            }
        }
        _ => {}
    }
}

/// The files that came along, by where they were.
#[derive(Default)]
struct Files {
    there: HashMap<String, File>,
    /// Everything that was asked for, whether it came or not.
    asked: HashSet<String>,
    /// What was looked for here without ever having been asked for: a mistake of ours, which would lose it without a word.
    forgotten: Mutex<BTreeSet<String>>,
}

impl Files {
    fn get(&self, address: &str) -> Option<&File> {
        let file = self.there.get(address);
        if file.is_none() && address.starts_with("mxc://") && !self.asked.contains(address) {
            self.forgotten.lock().unwrap_or_else(PoisonError::into_inner).insert(address.to_owned());
        }
        file
    }

    /// Nothing accounts for these, so the numbers don't add up.
    fn check(&self, tally: &mut Tally) {
        let count = self.forgotten.lock().unwrap_or_else(PoisonError::into_inner).len();
        if count > 0 {
            tally.found("files never asked for", count);
        }
    }
}

const BROKEN: &str = "empty, too large, or not what was uploaded";

/// Takes a file along, or says why it can't be.
async fn fetch(app: &App, old: &Old, address: &str, want: &Want) -> Result<std::result::Result<(String, media::Ready), &'static str>> {
    let Some(mut answer) = old.file(address, &want.me).await.map_err(Error::ours)? else {
        // Its copy here can't fetch what it only knew from other servers.
        let own = want.me.split_once(':').is_some_and(|(_, was)| address.strip_prefix("mxc://").and_then(|rest| rest.strip_prefix(was)).is_some_and(|rest| rest.starts_with('/')));
        return Ok(Err(if own { "not on the old server any more" } else { "sent from other servers, and not in the backup" }));
    };
    let path = app.files.scratch();
    let mut out = fs::File::create(&path).await.map_err(Error::ours)?;
    let secret = |name: &str| BASE64URL_NOPAD.decode(text(&want.file, &[name]).trim_end_matches('=').as_bytes()).ok();
    let mut cipher = if want.file.is_null() { None } else {
        let key = BASE64URL_NOPAD.decode(text(&want.file, &["key", "k"]).trim_end_matches('=').as_bytes()).ok();
        // This one is in the other alphabet.
        let iv = BASE64_NOPAD.decode(text(&want.file, &["iv"]).trim_end_matches('=').as_bytes()).ok().or_else(|| secret("iv"));
        match key.zip(iv).and_then(|(key, iv)| ctr::Ctr64BE::<Aes256>::new_from_slices(&key, &iv).ok()) {
            Some(cipher) => Some(cipher),
            None => return Ok(Err(BROKEN)),
        }
    };
    let (mut hash, mut size) = (Sha256::new(), 0);
    let whole = loop {
        let mut chunk = match answer.chunk().await {
            Ok(Some(chunk)) => chunk.to_vec(),
            Ok(None) => break true,
            Err(error) => {
                let _ = fs::remove_file(&path).await;
                return Err(Error::ours(format!("a file from the old server: {}", error.without_url())));
            }
        };
        size += chunk.len() as u64;
        if size > MOST {
            break false;
        }
        if let Some(cipher) = &mut cipher {
            hash.update(&chunk);
            cipher.apply_keystream(&mut chunk);
        }
        out.write_all(&chunk).await.map_err(Error::ours)?;
    };
    out.flush().await.map_err(Error::ours)?;
    drop(out);
    let same = cipher.is_none() || BASE64_NOPAD.encode(&hash.finalize()) == text(&want.file, &["hashes", "sha256"]).trim_end_matches('=');
    if !whole || !same || size == 0 {
        let _ = fs::remove_file(&path).await;
        return Ok(Err(BROKEN));
    }
    // A picture that can't be read is no use to anyone.
    match media::prepare(app, path).await {
        Ok(ready) => Ok(Ok((address.into(), ready))),
        Err(error) if error.0.code == purrlor_protocol::Code::ServerError => Err(error),
        Err(_) => Ok(Err("of a kind that can't be shown here, or damaged")),
    }
}

/// Everything someone may see here that came from there, and where it is now.
async fn files(app: &App, old: &Old, wanted: &BTreeMap<String, Want>, tally: &mut Tally) -> Result<HashMap<String, File>> {
    let names: Vec<&str> = wanted.keys().map(String::as_str).collect();
    type Row = (String, String, String, i64, i32, i32, String);
    let there: Vec<Row> = sqlx::query_as("select o.address, m.hash, m.type, m.size, m.width, m.height, m.blur from old_files o join media m on m.hash = o.hash where o.address = any($1)").bind(&names).fetch_all(&app.db).await?;
    let mut all: HashMap<String, File> = there.into_iter().map(|(address, hash, kind, size, width, height, blur)| {
        (address, File { media: app.media_name(&hash), name: String::new(), kind, size: size as u64, width: width as u32, height: height as u32, blur, key: None, voice: None, spoiler: false, people: Vec::new() })
    }).collect();
    let missing: Vec<(&String, &Want)> = wanted.iter().filter(|(address, _)| !all.contains_key(*address)).collect();
    tracing::info!("{} files, {} of them new", wanted.len(), missing.len());
    let mut fetched = stream::iter(missing.iter().map(|(address, want)| async move { fetch(app, old, address, want).await })).buffer_unordered(AT_ONCE);
    let mut done = 0;
    while let Some(one) = fetched.next().await {
        done += 1;
        if done % 100 == 0 {
            tracing::info!("{done} of {} files", missing.len());
        }
        let (address, ready) = match one? {
            Ok(there) => there,
            Err(why) => {
                tally.left("files", why);
                continue;
            }
        };
        let mut tx = app.db.begin().await?;
        let file = media::keep(app, &mut tx, &ready).await?;
        sqlx::query("insert into old_files (address, hash) values ($1, $2) on conflict (address) do update set hash = $2").bind(&address).bind(file.hash()).execute(&mut *tx).await?;
        tx.commit().await?;
        all.insert(address, file);
    }
    drop(fetched);
    let kept: Vec<&str> = wanted.iter().filter(|(_, want)| want.keep).map(|(address, _)| address.as_str()).collect();
    sqlx::query("update old_files set keep = address = any($1)").bind(kept).execute(&app.db).await?;
    tally.found("files", wanted.len());
    Ok(all)
}

/// Reads the old server and makes this one hold what it held. The server mustn't be running meanwhile.
pub async fn import(config: Config, db: PgPool, ask: Ask) -> std::result::Result<Tally, String> {
    let ours = |error: Error| format!("it didn't work: {:?}", error.0);
    let broken = |error: sqlx::Error| format!("the database: {error}");
    let app = App::idle(config, db).await?;
    let running: bool = sqlx::query_scalar("select exists (select from pg_stat_activity where datname = current_database() and application_name = $1)").bind(crate::RUNNING).fetch_one(&app.db).await.map_err(broken)?;
    if running {
        return Err("the server is running. Stop it first.".into());
    }
    let lost = again::used(&app.db).await.map_err(broken)?;
    if !lost.is_empty() {
        let lost = lost.join(", ");
        // It is set when the address comes to lead here. From then on people write here and nowhere else.
        if app.config.old_app {
            return Err(format!("this server has taken the old one's place (PURRLOR_OLD_APP is on), and people have used it. Importing again would take what they did since: {lost}. Nobody can bring that back. If the address leads to the old server again, set PURRLOR_OLD_APP to off first."));
        }
        if !ask.again {
            return Err(format!("people have used this server since the last import. Doing it again loses what they did: {lost}. Only whom they blocked here stays blocked, and a page someone switched off here stays off. If that is fine, say `again`."));
        }
        tracing::warn!("people have used this server since the last import, and this is lost: {lost}");
    }
    let old = Old::new(ask.old, ask.token)?;
    let Some(first) = ask.people.first() else { return Err("nobody is on the list".into()) };
    let whole = |name: &str| name.strip_prefix('@').and_then(|name| name.split_once(':')).map(|(_, server)| server.to_owned());
    let was = whole(first).ok_or(format!("{first} isn't someone's full name"))?;
    if let Some(other) = ask.people.iter().find(|name| whole(name).as_ref() != Some(&was)) {
        return Err(format!("{other} isn't a name of {was}, as {first} is"));
    }
    if was != app.config.domain {
        tracing::info!("everyone's name ends in {} from now on, and no longer in {was}", app.config.domain);
    }
    // Whoever signed up as this here must not get what belongs to someone else.
    let named = write::names(&ask.people, &was);
    let taken = again::taken(&app.db, &named).await.map_err(broken)?;
    if !taken.is_empty() {
        return Err(format!("these names belong to people of the old server, and somebody made an account here with them: {}. Nothing was brought over. \"If a name is taken\" in docs/importing.md says what to do.", taken.join(", ")));
    }
    if old.get(&["v3", "account", "whoami"], &[], first, May::Not).await?["user_id"] != first.as_str() {
        return Err(format!("the old server doesn't let us look as {first}"));
    }
    let world = old.world(&ask.people).await?;
    let mut tally = Tally::default();
    let mut wanted = wanted(&world);
    let asked = wanted.keys().cloned().collect();
    let all = wanted.len();
    wanted.retain(|address, _| !ask.kept.blocked.contains(address));
    tally.found("files", all - wanted.len());
    tally.less("files", "taken down by an admin", (all - wanted.len()) as i64);
    let files = Files { there: files(&app, &old, &wanted, &mut tally).await.map_err(ours)?, asked, forgotten: Mutex::default() };
    write::everything(&app, &was, &world, &files, &ask.kept, &mut tally).await.map_err(ours)?;
    Ok(tally)
}

/// Every file that anything that comes along shows. `Files` notes whatever is missing in here.
fn wanted(world: &World) -> BTreeMap<String, Want> {
    let mut all = BTreeMap::new();
    for (name, person) in &world.people {
        for what in ["avatar_url", "xyz.nekous.banner_url"] {
            wants(&person.profile[what], name, false, &mut all);
        }
        for what in ["xyz.nekous.private_posts", "xyz.nekous.feed_background", write::DRAFT] {
            person.kept.get(what).into_iter().for_each(|kept| wants(kept, name, false, &mut all));
        }
    }
    let ours = |room: &&Room| world.people.contains_key(room.maker());
    let spaces: Vec<&Room> = world.rooms.values().filter(|room| room.is_space()).filter(ours).collect();
    // The channels too, whoever made them.
    let shown: BTreeMap<&str, &Room> = spaces.iter().flat_map(|space| world.channels(space).0).chain(spaces.iter().copied()).map(|room| (room.id.as_str(), room)).collect();
    for room in shown.values() {
        wants(room.set("m.room.avatar"), &room.reader, false, &mut all);
        room.all(write::EMOTES).into_iter().chain(room.all(write::WEBHOOK)).for_each(|event| wants(&event.content, &room.reader, false, &mut all));
    }
    for room in world.rooms.values() {
        if room.set("m.room.create")["type"] == write::LIBRARY {
            room.all(write::EMOTES).into_iter().for_each(|event| wants(&event.content, &room.reader, false, &mut all));
        }
        if room.feed().is_some() && ours(&room) {
            for event in room.settings().filter(|event| event.kind.starts_with("xyz.nekous.")) {
                wants(&event.content, &room.reader, !matches!(event.kind.as_str(), "xyz.nekous.video"), &mut all);
            }
        }
        for said in write::latest(&room.history) {
            if write::shows_files(&said.event.kind) {
                wants(said.content, &room.reader, false, &mut all);
                // What it said before shows its emotes too.
                for (_, content) in &said.before {
                    say::emotes(text(content, &["formatted_body"])).into_iter().for_each(|(_, address)| wants(&address.into(), &room.reader, false, &mut all));
                }
            }
        }
    }
    all
}

/// Checks a password with the old server, for someone who hasn't signed in here yet. None if there is no asking it.
pub async fn knows(old: &Url, name: &str, password: &str) -> Option<std::result::Result<bool, u64>> {
    let http = reqwest::Client::builder().timeout(std::time::Duration::from_secs(20)).build().ok()?;
    let at = |path: &str| {
        let mut url = old.clone();
        url.path_segments_mut().ok()?.pop_if_empty().extend(["_matrix", "client", "v3", path]);
        Some(url)
    };
    let ask = serde_json::json!({ "type": "m.login.password", "identifier": { "type": "m.id.user", "user": name }, "password": password, "initial_device_display_name": "Moving to the new Purrlor" });
    let answer = http.post(at("login")?).json(&ask).send().await.inspect_err(|error| tracing::error!("the old server doesn't answer: {error}")).ok()?;
    match answer.status().as_u16() {
        200 => {
            let said: Value = answer.json().await.ok()?;
            // It is for this person, whatever the server made of the name.
            let right = said["user_id"].as_str()?.eq_ignore_ascii_case(name);
            if let Some(token) = said["access_token"].as_str() {
                let _ = http.post(at("logout")?).bearer_auth(token).json(&serde_json::json!({})).send().await;
            }
            Some(Ok(right))
        }
        401 | 403 => Some(Ok(false)),
        429 => {
            let said: Value = answer.json().await.unwrap_or_default();
            Some(Err(said["retry_after_ms"].as_u64().unwrap_or(5000).clamp(1000, 60_000)))
        }
        status => {
            tracing::error!("the old server answers a sign-in with {status}");
            None
        }
    }
}

/// Whose session there this is the token of. None if there is no asking it, and Some(None) if it is nobody's.
pub async fn whose(old: &Url, token: &str) -> Option<Option<String>> {
    let http = reqwest::Client::builder().timeout(std::time::Duration::from_secs(20)).build().ok()?;
    let mut url = old.clone();
    url.path_segments_mut().ok()?.pop_if_empty().extend(["_matrix", "client", "v3", "account", "whoami"]);
    let answer = http.get(url).bearer_auth(token).send().await.inspect_err(|error| tracing::error!("the old server doesn't answer: {error}")).ok()?;
    match answer.status().as_u16() {
        200 => Some(answer.json::<Value>().await.ok()?["user_id"].as_str().map(str::to_owned)),
        401 | 403 => Some(None),
        status => {
            tracing::error!("the old server answers whose a session is with {status}");
            None
        }
    }
}

fn uuid(what: &str) -> Uuid {
    id(what).0
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use old::{Event, Person};

    #[test]
    fn a_file_nobody_asked_for_is_noticed() {
        let files = Files { asked: HashSet::from(["mxc://b/lost".to_owned()]), ..Files::default() };
        assert!(files.get("mxc://b/lost").is_none() && files.get("https://b/a.png").is_none() && files.get("").is_none());
        let mut tally = Tally::default();
        files.check(&mut tally);
        assert!(tally.whole() && tally.0.is_empty(), "that one was asked for, and the others are no files");
        for _ in 0..2 {
            assert!(files.get("mxc://b/forgotten").is_none());
        }
        files.check(&mut tally);
        assert!(!tally.whole() && tally.to_string().contains("1 UNACCOUNTED FOR"));
    }

    #[test]
    fn every_picture_is_asked_for() {
        let set = |kind: &str, key: &str, content: Value| Event { id: format!("${kind}{key}"), kind: kind.into(), by: "@a:b".into(), at: 1, key: Some(key.into()), content, gone: false };
        let said = |content: Value| Event { id: "$1".into(), kind: "m.room.message".into(), by: "@a:b".into(), at: 1, key: None, content, gone: false };
        let space = Room::of("!s", vec![set("m.room.create", "", json!({ "type": "m.space" })), set("m.space.child", "!c", json!({ "via": ["b"] })), set("m.room.avatar", "", json!({ "url": "mxc://b/space" }))]);
        // Somebody of another server made this one, and nobody has said anything in it.
        let mut channel = Room::of("!c", vec![Event { by: "@x:y".into(), ..set("m.room.create", "", json!({})) }, set("m.room.avatar", "", json!({ "url": "mxc://b/channel" })), set(write::EMOTES, "", json!({ "images": { "a": { "url": "mxc://b/emote" } } }))]);
        let feed = Room::of("!f", vec![set("m.room.create", "", json!({ "type": "xyz.nekous.profile" })), set("xyz.nekous.profile_page", "", json!({ "blocks": [{ "type": "text", "formatted": "<img data-mx-emoticon src=\"mxc://b/in-text\" alt=\":a:\">" }] }))]);
        let world = |channel: &Room| World {
            people: BTreeMap::from([("@a:b".to_owned(), Person { kept: HashMap::from([("xyz.nekous.feed_background", json!({ "url": "mxc://b/behind" }))]), ..Person::default() })]),
            rooms: [&space, channel, &feed].into_iter().map(|room| (room.id.clone(), room.clone())).collect(),
            ..World::default()
        };
        assert_eq!(wanted(&world(&channel)).into_keys().collect::<Vec<_>>(), ["mxc://b/behind", "mxc://b/channel", "mxc://b/emote", "mxc://b/in-text", "mxc://b/space"]);
        let emote = |name: &str| format!("<img data-mx-emoticon src=\"mxc://b/{name}\" alt=\":a:\">");
        channel.history = vec![said(json!({ "formatted_body": emote("old") })), Event { id: "$2".into(), ..said(json!({ "m.new_content": { "formatted_body": emote("new") }, "m.relates_to": { "rel_type": "m.replace", "event_id": "$1" } })) }];
        let all = wanted(&world(&channel));
        assert!(all.contains_key("mxc://b/old") && all.contains_key("mxc://b/new"));
    }
}
