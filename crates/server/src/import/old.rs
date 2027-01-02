//! Reading the old server, a Matrix homeserver, as an application service that may look through everyone's eyes.
//! Nothing here writes to it: every request is a GET.
use std::{collections::{BTreeMap, HashMap, HashSet}, time::Duration};

use futures_util::{StreamExt, TryStreamExt, stream};
use serde_json::Value;
use webauthn_rs::prelude::Url;

/// Requests at the same time.
const AT_ONCE: usize = 8;
const PAGE: &str = "500";
/// Of what someone keeps for themselves, what is read.
const KEPT: [&str; 16] = ["im.ponies.user_emotes", "xyz.nekous.left_channels", "xyz.nekous.profile_page_draft", "xyz.nekous.embed_settings", "xyz.nekous.onboarding", "xyz.nekous.feed_background", "xyz.nekous.commission_alerts", "xyz.nekous.notification_settings", "xyz.nekous.post_notifications", "xyz.nekous.reminders", "xyz.nekous.news_seen", "xyz.nekous.follows", "xyz.nekous.saved_messages", "xyz.nekous.private_posts", "xyz.nekous.space_nicknames", "m.ignored_user_list"];

/// What a voice channel can be, by another way of making one.
pub const CALL: &str = "org.matrix.msc3417.call";

/// What they are told of, beside those.
pub const RULES: &str = "m.push_rules";

/// What the old server may say no to, and what that means. Any other no stops the import: taken for "there is nothing", it
/// would lose something without a word.
#[derive(Clone, Copy, PartialEq)]
pub enum May {
    /// There has to be an answer.
    Not,
    /// It can be something that was never set.
    BeUnset,
    /// That too, or a server where nobody sees who is online.
    BeOff,
}

impl May {
    fn say(self, status: u16, code: &str) -> bool {
        matches!((self, status, code), (Self::BeUnset | Self::BeOff, 404, "M_NOT_FOUND") | (Self::BeOff, 403, "M_FORBIDDEN"))
    }
}

pub struct Old {
    http: reqwest::Client,
    base: Url,
    token: String,
}

/// Something that was said or set in a room.
#[derive(Debug, Clone, Default)]
pub struct Event {
    pub id: String,
    pub kind: String,
    pub by: String,
    pub at: i64,
    /// Of a setting: what it is about, often nothing.
    pub key: Option<String>,
    pub content: Value,
    pub gone: bool,
}

pub fn text<'a>(value: &'a Value, path: &[&str]) -> &'a str {
    path.iter().fold(value, |value, key| &value[*key]).as_str().unwrap_or_default()
}

/// The room of something a Space lists. What was taken out of it is still named there, but with no server to find it through.
pub fn listed(link: &Event) -> Option<&str> {
    link.key.as_deref().filter(|_| link.content["via"].as_array().is_some_and(|via| !via.is_empty()))
}

impl Event {
    fn read(value: &Value) -> Option<Self> {
        let said = |key: &str| value[key].as_str().map(str::to_owned);
        let content = value["content"].clone();
        let gone = !value["unsigned"]["redacted_because"].is_null();
        Some(Self { id: said("event_id")?, kind: said("type")?, by: said("sender")?, at: value["origin_server_ts"].as_i64()?, key: said("state_key"), content, gone })
    }

    /// What it relates to in this way.
    pub fn about(&self, how: &str) -> Option<&str> {
        let to = &self.content["m.relates_to"];
        (to["rel_type"] == how).then(|| to["event_id"].as_str()).flatten()
    }
}

#[derive(Debug, Default)]
pub struct Person {
    pub profile: Value,
    pub kept: HashMap<&'static str, Value>,
    /// What they wrote others should see beside their name.
    pub status: String,
}

#[derive(Debug, Clone, Default)]
pub struct Room {
    pub id: String,
    /// Who it is read as: whoever made it, or else someone who is in it.
    pub reader: String,
    state: HashMap<(String, String), Event>,
    pub public: bool,
    /// Oldest first.
    pub history: Vec<Event>,
    /// For a Space, where people want it among theirs: words to sort by.
    pub orders: BTreeMap<String, String>,
}

impl Room {
    /// For tests and for what is put together by hand.
    #[cfg(test)]
    pub fn of(id: &str, state: Vec<Event>) -> Self {
        Self { id: id.into(), state: state.into_iter().map(|event| ((event.kind.clone(), event.key.clone().unwrap_or_default()), event)).collect(), ..Self::default() }
    }

    pub fn set(&self, kind: &str) -> &Value {
        self.about(kind, "")
    }

    pub fn about(&self, kind: &str, key: &str) -> &Value {
        self.state.get(&(kind.to_owned(), key.to_owned())).map_or(&Value::Null, |event| &event.content)
    }

    /// Every setting of this kind, in the order they were made.
    pub fn all(&self, kind: &str) -> Vec<&Event> {
        let mut all: Vec<&Event> = self.state.values().filter(|event| event.kind == kind).collect();
        all.sort_by_key(|event| (event.at, &event.key));
        all
    }

    pub fn settings(&self) -> impl Iterator<Item = &Event> {
        self.state.values()
    }

    pub fn maker(&self) -> &str {
        self.state.get(&("m.room.create".into(), String::new())).map_or("", |event| &event.by)
    }

    pub fn is_space(&self) -> bool {
        self.set("m.room.create")["type"] == "m.space"
    }

    /// Where the moderators of a Space keep what was reported to them.
    pub fn is_reports(&self) -> bool {
        self.set("m.room.create")["type"] == "xyz.nekous.review_room"
    }

    /// Where the old server itself tells its admins of things.
    pub fn is_admins(&self, was: &str) -> bool {
        self.maker() == format!("@conduit:{was}") && self.set("m.room.canonical_alias")["alias"] == format!("#admins:{was}")
    }

    pub fn encrypted(&self) -> bool {
        !self.set("m.room.encryption").is_null()
    }

    /// Whose feed of posts this is.
    pub fn feed(&self) -> Option<&str> {
        let owner = self.set("xyz.nekous.feed")["owner"].as_str().filter(|owner| *owner == self.maker());
        owner.or_else(|| (self.set("m.room.create")["type"] == "xyz.nekous.profile").then(|| self.maker()))
    }

    pub fn joined(&self) -> impl Iterator<Item = &str> {
        self.members("join")
    }

    pub fn members<'a>(&'a self, how: &'a str) -> impl Iterator<Item = &'a str> {
        self.all("m.room.member").into_iter().filter(move |event| event.content["membership"] == how).filter_map(|event| event.key.as_deref())
    }

    /// How much someone may do, and how much a thing takes. Whoever made a newer room is above every level.
    pub fn level(&self, person: &str) -> i64 {
        let create = self.set("m.room.create");
        let newer = text(create, &["room_version"]).parse::<u32>().is_ok_and(|version| version >= 12);
        let makers = create["additional_creators"].as_array().into_iter().flatten().filter_map(Value::as_str);
        let levels = self.set("m.room.power_levels");
        if (newer || levels.is_null()) && makers.chain([self.maker()]).any(|maker| maker == person) {
            return i64::MAX;
        }
        levels["users"][person].as_i64().or(levels["users_default"].as_i64()).unwrap_or(0)
    }

    pub fn takes(&self, what: &str, unsaid: i64) -> i64 {
        self.set("m.room.power_levels")[what].as_i64().unwrap_or(unsaid)
    }

    /// To set this.
    pub fn takes_to_set(&self, kind: &str) -> i64 {
        self.set("m.room.power_levels")["events"][kind].as_i64().unwrap_or(self.takes("state_default", 50))
    }
}

#[derive(Debug, Default)]
pub struct World {
    pub people: BTreeMap<String, Person>,
    pub rooms: BTreeMap<String, Room>,
    /// Things said or set that don't even say by whom or when.
    pub broken: usize,
    /// Rooms whose first moment the old server didn't show, so more may be missing.
    pub cut: usize,
    /// People who are blocked by everyone in a room, as often as there are rooms, and so can't be read there.
    pub unheard: usize,
}

impl World {
    /// The rooms of a Space that are known, in the order they are shown, and how many nobody here is in.
    pub fn channels(&self, space: &Room) -> (Vec<&Room>, usize) {
        let mut links: Vec<(&str, i64, &str)> = Vec::new();
        for link in space.all("m.space.child") {
            if let Some(room) = listed(link) {
                // Those without an order come last.
                links.push((link.content["order"].as_str().unwrap_or("\u{ff}"), link.at, room));
            }
        }
        links.sort_unstable();
        let rooms: Vec<&Room> = links.iter().filter_map(|(_, _, room)| self.rooms.get(*room)).collect();
        let hidden = links.len() - rooms.len();
        (rooms.into_iter().filter(|room| !room.is_space() && room.feed().is_none()).collect(), hidden)
    }

    /// The rooms that are neither a Space's nor someone's posts, and whether a Space once had them: DMs, groups, and
    /// channels that were taken out.
    pub fn apart(&self) -> Vec<(&Room, bool)> {
        let links: Vec<&Event> = self.rooms.values().filter(|room| room.is_space()).flat_map(|space| space.all("m.space.child")).collect();
        let inside: HashSet<&str> = links.iter().filter_map(|link| listed(link)).collect();
        let once: HashSet<&str> = links.iter().filter_map(|link| link.key.as_deref()).collect();
        self.rooms.values().filter(|room| {
            // Reports are kept in one of these too, and the server has one for its admins.
            let kind = &room.set("m.room.create")["type"];
            (kind.is_null() || kind == CALL) && room.feed().is_none() && !inside.contains(room.id.as_str()) && !room.maker().starts_with("@conduit:")
        }).map(|room| (room, once.contains(room.id.as_str()))).collect()
    }
}

impl Old {
    pub fn new(base: Url, token: String) -> Result<Self, String> {
        let http = reqwest::Client::builder().connect_timeout(Duration::from_secs(10)).read_timeout(Duration::from_secs(120)).build().map_err(|error| error.to_string())?;
        Ok(Self { http, base, token })
    }

    fn url(&self, path: &[&str], ask: &[(&str, &str)], me: &str) -> Result<Url, String> {
        let mut url = self.base.clone();
        url.path_segments_mut().map_err(|()| "that isn't the address of a server")?.pop_if_empty().push("_matrix").push("client").extend(path);
        url.query_pairs_mut().extend_pairs(ask);
        if !me.is_empty() {
            url.query_pairs_mut().append_pair("user_id", me);
        }
        Ok(url)
    }

    async fn ask(&self, url: Url) -> Result<reqwest::Response, String> {
        let mut tries = 0;
        loop {
            let asked = self.http.get(url.clone()).bearer_auth(&self.token).send().await;
            let (why, wait) = match asked {
                Ok(answer) if answer.status().as_u16() == 429 || answer.status().is_server_error() => {
                    let wait = answer.headers().get("retry-after").and_then(|wait| wait.to_str().ok()?.parse().ok()).unwrap_or(1 << tries);
                    (format!("answers {}", answer.status()), wait)
                }
                Ok(answer) => return Ok(answer),
                Err(error) => (error.without_url().to_string(), 1 << tries),
            };
            tries += 1;
            if tries == 5 {
                return Err(format!("the old server, asked for {}: {why}", url.path()));
            }
            tokio::time::sleep(Duration::from_secs(wait.min(60))).await;
        }
    }

    /// Null for what isn't there, if it may be like that.
    pub async fn get(&self, path: &[&str], ask: &[(&str, &str)], me: &str, may: May) -> Result<Value, String> {
        let answer = self.ask(self.url(path, ask, me)?).await?;
        let status = answer.status().as_u16();
        match status {
            200 => answer.json().await.map_err(|error| format!("the old server, asked for {}: {}", path.join("/"), error.without_url())),
            401 => Err("the old server doesn't know this token".into()),
            _ => {
                let said: Value = answer.json().await.unwrap_or_default();
                let code = text(&said, &["errcode"]);
                if may.say(status, code) { Ok(Value::Null) } else { Err(format!("the old server, asked for {}, says no: {status} {}", path.join("/"), code.chars().take(40).collect::<String>())) }
            }
        }
    }

    /// A file, or nothing if it is lost.
    pub async fn file(&self, address: &str, me: &str) -> Result<Option<reqwest::Response>, String> {
        let Some((server, id)) = address.strip_prefix("mxc://").and_then(|rest| rest.split_once('/')) else { return Ok(None) };
        let mut again = false;
        loop {
            let answer = self.ask(self.url(&["v1", "media", "download", server, id], &[], me)?).await?;
            match answer.status().as_u16() {
                200 => return Ok(Some(answer)),
                404 => return Ok(None),
                // Continuwuity's way of saying that there is no such file, and of saying that something went wrong.
                400 if again => return Ok(None),
                400 => tokio::time::sleep(Duration::from_millis(200)).await,
                status => return Err(format!("the old server, asked for a file, says no: {status}")),
            }
            again = true;
        }
    }

    async fn person(&self, name: &str) -> Result<(Person, Vec<String>), String> {
        let mut person = Person { profile: self.get(&["v3", "profile", name], &[], name, May::BeUnset).await?, ..Person::default() };
        for what in KEPT {
            person.kept.insert(what, self.get(&["v3", "user", name, "account_data", what], &[], name, May::BeUnset).await?);
        }
        person.kept.insert(RULES, self.get(&["v3", "pushrules", ""], &[], name, May::BeUnset).await?);
        person.status = text(&self.get(&["v3", "presence", name, "status"], &[], name, May::BeOff).await?, &["status_msg"]).to_owned();
        let joined = self.get(&["v3", "joined_rooms"], &[], name, May::Not).await?;
        let joined = joined["joined_rooms"].as_array().ok_or_else(|| format!("the old server doesn't say what {name} is in"))?;
        Ok((person, joined.iter().filter_map(|room| room.as_str().map(str::to_owned)).collect()))
    }

    /// A room without its history, and how many of its settings can't be read.
    async fn room(&self, id: &str, inside: &[String]) -> Result<(Room, usize), String> {
        let mut room = Room { id: id.into(), reader: inside[0].clone(), ..Room::default() };
        let state = self.get(&["v3", "rooms", id, "state"], &[], &room.reader, May::Not).await?;
        let state = state.as_array().ok_or_else(|| format!("the old server doesn't say what {id} is like"))?;
        let events: Vec<Event> = state.iter().filter_map(Event::read).collect();
        let broken = state.len() - events.len();
        room.state = events.into_iter().map(|event| ((event.kind.clone(), event.key.clone().unwrap_or_default()), event)).collect();
        if let Some(maker) = inside.iter().find(|name| *name == room.maker()) {
            room.reader = maker.clone();
        }
        if room.is_space() {
            room.public = self.get(&["v3", "directory", "list", "room", id], &[], &room.reader, May::Not).await?["visibility"] == "public";
            for name in inside {
                let order = self.get(&["v3", "user", name, "rooms", id, "account_data", "org.matrix.msc3230.space_order"], &[], name, May::BeUnset).await?;
                room.orders.extend(order["order"].as_str().map(|order| (name.clone(), order.to_owned())));
            }
        }
        Ok((room, broken))
    }

    /// Everything that was said in a room that this person is shown, oldest first, and how much of it can't be read.
    async fn history(&self, room: &str, me: &str) -> Result<(Vec<Event>, usize), String> {
        let (mut all, mut broken, mut from) = (Vec::new(), 0, String::new());
        loop {
            let mut ask = vec![("dir", "b"), ("limit", PAGE)];
            if !from.is_empty() {
                ask.push(("from", &from));
            }
            let page = self.get(&["v3", "rooms", room, "messages"], &ask, me, May::Not).await?;
            let chunk = page["chunk"].as_array().ok_or_else(|| format!("the old server doesn't show {me} what was said in {room}"))?;
            let before = all.len();
            all.extend(chunk.iter().filter_map(Event::read));
            broken += chunk.len() - (all.len() - before);
            match page["end"].as_str() {
                Some(end) if end != from => from = end.into(),
                _ => break,
            }
        }
        all.reverse();
        Ok((all, broken))
    }

    /// Everything there is but the files.
    pub async fn world(&self, people: &[String]) -> Result<World, String> {
        let mut world = World::default();
        let mut inside: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut looked = stream::iter(people).map(async |name| Ok::<_, String>((name, self.person(name).await?))).buffer_unordered(AT_ONCE);
        while let Some((name, (person, rooms))) = looked.try_next().await? {
            world.people.insert(name.clone(), person);
            rooms.into_iter().for_each(|room| inside.entry(room).or_default().push(name.clone()));
        }
        // In the same order every time.
        inside.values_mut().for_each(|names| names.sort_unstable());
        let mut looked = stream::iter(&inside).map(async |(id, inside)| self.room(id, inside).await).buffer_unordered(AT_ONCE);
        while let Some((room, broken)) = looked.try_next().await? {
            world.broken += broken;
            world.rooms.insert(room.id.clone(), room);
        }
        drop(looked);
        tracing::info!("{} people, {} rooms", world.people.len(), world.rooms.len());
        let ours = |room: &&Room| world.people.contains_key(room.maker());
        let mut read: Vec<&Room> = world.rooms.values().filter(|room| room.feed().is_some()).filter(ours).collect();
        for space in world.rooms.values().filter(|room| room.is_space()).filter(ours) {
            read.extend(world.channels(space).0);
        }
        let was = people.first().and_then(|name| name.split_once(':')).map_or("", |(_, was)| was);
        read.extend(world.rooms.values().filter(|room| room.is_reports() || room.is_admins(was)));
        read.sort_unstable_by(|one, other| one.id.cmp(&other.id));
        read.dedup_by(|one, other| one.id == other.id);
        let plan: Vec<(&Room, Vec<&str>, usize)> = read.into_iter().map(|room| {
            let (readers, unheard) = world.readers(room, inside.get(&room.id).map_or(&[], Vec::as_slice));
            (room, readers, unheard)
        }).collect();
        let mut looked = stream::iter(&plan).map(async |(room, readers, _)| {
            let (mut all, mut broken) = (Vec::new(), 0);
            for me in readers {
                let (theirs, unread) = self.history(&room.id, me).await?;
                (all, broken) = (woven(all, theirs), broken.max(unread));
            }
            Ok::<_, String>((room.id.clone(), all, broken))
        }).buffer_unordered(AT_ONCE);
        let mut histories = Vec::new();
        while let Some(one) = looked.try_next().await? {
            if (histories.len() + 1).is_multiple_of(20) {
                tracing::info!("read {} of {} rooms", histories.len() + 1, plan.len());
            }
            histories.push(one);
        }
        drop(looked);
        let unheard: usize = plan.iter().map(|(.., unheard)| unheard).sum();
        world.unheard = unheard;
        for (id, history, broken) in histories {
            world.broken += broken;
            if let Some(room) = world.rooms.get_mut(&id) {
                // Nobody here could be shown the beginning of what was made elsewhere.
                world.cut += usize::from(world.people.contains_key(room.maker()) && history.iter().all(|event| event.kind != "m.room.create"));
                room.history = history;
            }
        }
        Ok(world)
    }
}

impl World {
    /// As whom a room has to be read to see everything that was said in it, and how many people in it nobody can hear. The old
    /// server shows nobody what someone said whom they block, and some rooms only what was said since one came.
    fn readers<'a>(&'a self, room: &'a Room, inside: &'a [String]) -> (Vec<&'a str>, usize) {
        let blocked = |name: &str| self.people.get(name).and_then(|person| person.kept.get("m.ignored_user_list")?["ignored_users"].as_object()).into_iter().flatten().map(|(who, _)| who.as_str()).collect::<HashSet<&str>>();
        let whole = matches!(text(room.set("m.room.history_visibility"), &["history_visibility"]), "" | "shared" | "world_readable");
        let first = [room.reader.as_str()].into_iter().chain(inside.iter().map(String::as_str).filter(|name| *name != room.reader));
        let was: HashSet<&str> = room.all("m.room.member").into_iter().filter_map(|event| event.key.as_deref()).collect();
        let (mut readers, mut unheard): (Vec<&str>, Option<HashSet<&str>>) = (Vec::new(), None);
        for name in first {
            let theirs: HashSet<&str> = blocked(name).into_iter().filter(|who| was.contains(who)).collect();
            let left = unheard.as_ref().map_or_else(|| theirs.clone(), |so_far| so_far.intersection(&theirs).copied().collect());
            if !whole || unheard.as_ref().is_none_or(|so_far| left.len() < so_far.len()) {
                readers.push(name);
                unheard = Some(left);
            }
        }
        // They can still see what they said themselves, even if they have left.
        let mut silent: Vec<&str> = unheard.unwrap_or_default().into_iter().collect();
        silent.sort_unstable();
        silent.retain(|who| {
            let here = self.people.contains_key(*who);
            if here && !readers.contains(who) {
                readers.push(who);
            }
            !here
        });
        (readers, silent.len())
    }
}

/// One history out of what two people saw of it, each in the order it happened.
fn woven(one: Vec<Event>, other: Vec<Event>) -> Vec<Event> {
    if one.is_empty() || other.is_empty() {
        return if one.is_empty() { other } else { one };
    }
    let there: HashSet<String> = one.iter().map(|event| event.id.clone()).collect();
    let (mut all, mut done) = (Vec::with_capacity(one.len().max(other.len())), HashSet::new());
    let mut rest = one.into_iter();
    for event in other {
        if !there.contains(&event.id) {
            all.push(event);
        } else if !done.contains(&event.id) {
            for theirs in rest.by_ref() {
                let same = theirs.id == event.id;
                done.insert(theirs.id.clone());
                all.push(theirs);
                if same {
                    break;
                }
            }
        }
    }
    all.extend(rest);
    all
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn set(kind: &str, key: &str, content: Value) -> Event {
        Event { id: format!("${kind}{key}"), kind: kind.into(), by: "@a:b".into(), at: 1, key: Some(key.into()), content, gone: false }
    }

    #[test]
    fn a_channel_taken_out_of_its_space_is_counted_with_the_dms() {
        let room = |id: &str, create: Value| Room::of(id, vec![set("m.room.create", "", create)]);
        let space = Room::of("!space", vec![
            set("m.room.create", "", json!({ "type": "m.space" })), set("m.space.child", "!in", json!({ "via": ["b"] })), set("m.space.child", "!out", json!({})), set("m.space.child", "!none", json!({ "via": [] })),
        ]);
        let rooms = [space, room("!in", json!({})), room("!out", json!({})), room("!none", json!({ "type": CALL })), room("!dm", json!({})), room("!reports", json!({ "type": "xyz.nekous.review_room" })), room("!feed", json!({ "type": "xyz.nekous.profile" }))];
        let world = World { rooms: rooms.into_iter().map(|room| (room.id.clone(), room)).collect(), ..World::default() };
        let apart: Vec<(&str, bool)> = world.apart().into_iter().map(|(room, once)| (room.id.as_str(), once)).collect();
        assert_eq!(apart, [("!dm", false), ("!none", true), ("!out", true)]);
        let channels: Vec<&str> = world.rooms.get("!space").map(|space| world.channels(space).0.into_iter().map(|room| room.id.as_str()).collect()).unwrap_or_default();
        assert_eq!(channels, ["!in"]);
    }

    #[test]
    fn only_what_was_never_set_may_be_missing() {
        assert!(May::BeUnset.say(404, "M_NOT_FOUND") && May::BeOff.say(403, "M_FORBIDDEN"));
        for (may, status, code) in [(May::Not, 404, "M_NOT_FOUND"), (May::BeUnset, 403, "M_FORBIDDEN"), (May::BeUnset, 404, "M_UNRECOGNIZED"), (May::BeUnset, 404, ""), (May::BeUnset, 400, "M_UNKNOWN"), (May::BeOff, 405, "M_UNRECOGNIZED")] {
            assert!(!may.say(status, code), "{status} {code}");
        }
    }

    #[test]
    fn what_someone_blocks_is_read_as_someone_else() {
        let was = |who: &str| set("m.room.member", who, json!({ "membership": "join" }));
        let person = |blocks: &[&str]| Person { kept: HashMap::from([("m.ignored_user_list", json!({ "ignored_users": blocks.iter().map(|who| (who.to_string(), json!({}))).collect::<serde_json::Map<_, _>>() }))]), ..Person::default() };
        let world = |people: &[(&str, &[&str])]| World { people: people.iter().map(|(name, blocks)| (name.to_string(), person(blocks))).collect(), ..World::default() };
        let room = |more: Vec<Event>| Room { reader: "@a:b".into(), ..Room::of("!r", [was("@a:b"), was("@b:b"), was("@c:b"), was("@x:y")].into_iter().chain(more).collect()) };
        let inside = ["@a:b", "@b:b"].map(str::to_owned);
        let (open, all) = (room(vec![]), vec!["@a:b", "@b:b"]);
        assert_eq!(world(&[("@a:b", &["@elsewhere:b"]), ("@b:b", &[])]).readers(&open, &inside), (vec!["@a:b"], 0), "somebody who was never here hides nothing");
        assert_eq!(world(&[("@a:b", &["@b:b"]), ("@b:b", &[])]).readers(&open, &inside), (all.clone(), 0));
        // Everybody blocks someone who has left, and someone of another server.
        assert_eq!(world(&[("@a:b", &["@c:b", "@x:y"]), ("@b:b", &["@c:b", "@x:y"]), ("@c:b", &[])]).readers(&open, &inside), (vec!["@a:b", "@c:b"], 1));
        let young = room(vec![set("m.room.history_visibility", "", json!({ "history_visibility": "joined" }))]);
        assert_eq!(world(&[("@a:b", &[]), ("@b:b", &[])]).readers(&young, &inside), (all, 0), "each saw only what came after them");
    }

    #[test]
    fn two_views_of_a_room_become_one() {
        let list = |ids: &str| ids.chars().map(|id| Event { id: id.into(), ..Event::default() }).collect::<Vec<_>>();
        for (one, other, both) in [("", "ab", "ab"), ("ab", "", "ab"), ("acd", "abd", "abcd"), ("ab", "cd", "cdab"), ("abc", "cb", "abc"), ("abc", "abc", "abc"), ("bd", "abcde", "abcde")] {
            let mut all: Vec<char> = woven(list(one), list(other)).iter().filter_map(|event| event.id.chars().next()).collect();
            if (one, other) == ("acd", "abd") {
                // Nobody can say which of the two between came first.
                all.sort_unstable();
            }
            assert_eq!(all.into_iter().collect::<String>(), both, "{one} and {other}");
        }
    }
}
