//! Writing what the old server held to the tables here, in one go.
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use purrlor_protocol::{
    Commission, MAX_JOBS, MAX_OFFER, MAX_OFFERS, MAX_OFFER_ABOUT, MAX_PLACES, MAX_PRICE, MAX_STAGE, MAX_STAGES, MAX_TAGGED, Offer, TAG_SCALE, Tagged, Taking, VideoList,
    Badge, Level, MAX_DIM, MAX_GIVEN, MAX_KEYWORD, MAX_KEYWORDS, Used, is_project,
    CalendarEvent, Coming, MAX_EVENT_PLACE, MAX_EVENT_TEXT, MAX_EVENT_TITLE, MAX_NEWS, Party, Plan, playable,
    Account, MAX_REASON, MAX_STATUS, MAX_TYPING, Outcome, Reported,
    Addresses, Audience, File, Id, LogId, MAX_BIO, MAX_VOICE, MAX_WAVE, Voice, Hook, MAX_HOOK_NAME, hash_of, MAX_COMMENT, MAX_DISPLAY, MAX_DURATION, MAX_EMOTES, MAX_FOLLOWS, MAX_MARKS, MAX_OPTION, MAX_OPTIONS, MAX_CAPTION, MAX_FRIENDS, MAX_LINE_LENGTH, MAX_PAGE_SPACES, MAX_PAGE_TEXT, MAX_PEOPLE, MAX_PINS, MAX_REACTIONS, MAX_SIGNATURE, MAX_TAGS, MAX_TEXT, MAX_TITLE, MAX_WAIT, MAX_WARNING, MAX_WORD, MAX_WORDS,
    Album, Background, Border, Effect, Fit, Font, Marks, Mentions, Page, PageBlock, PageDraft, PageLink, PageSpace, PageStyle, Permission, Person, Piece, Poll, Reaction, Record, Replies, Shows, Side, Stroke, Track, encode, is_color, is_page_link, is_reaction, shows,
    text::{self as written, Mention},
};
use data_encoding::HEXLOWER_PERMISSIVE;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::Value;
use sqlx::{PgConnection, types::Uuid};

use super::{Kept, Tally, again, id, old::{self, Event, RULES, Room, World, text}, say::{self, Words}, uuid};
use crate::{App, calendar, drafts, error::{Error, Result}, media, pages};

pub const EMOTES: &str = "im.ponies.room_emotes";
pub const LIBRARY: &str = "xyz.nekous.emote_library";
const POST: &str = "xyz.nekous.post";
const COMMENT: &str = "xyz.nekous.comment";
const FILES: &str = "xyz.nekous.attachments";
const SPOILER: &str = "page.codeberg.everypizza.msc4193.spoiler";
pub const WEBHOOK: &str = "xyz.nekous.webhook";
const EVENT: &str = "xyz.nekous.calendar_event";
/// A page someone was changing and hadn't published.
pub const DRAFT: &str = "xyz.nekous.profile_page_draft";
const MODERATOR: i64 = 50;
const ADMIN: i64 = 100;

pub fn shows_files(kind: &str) -> bool {
    matches!(kind, "m.room.message" | "m.sticker" | POST | COMMENT)
}

/// Something said, as it was last edited.
pub struct Said<'a> {
    pub event: &'a Event,
    pub content: &'a Value,
    edited: bool,
    /// What it said before, the first first, with when that was written.
    before: Vec<(i64, &'a Value)>,
    /// When the last was.
    at: i64,
}

/// What is there to see, oldest first.
pub fn latest(history: &[Event]) -> Vec<Said<'_>> {
    let mut edits: HashMap<&str, Vec<&Event>> = HashMap::new();
    for event in history.iter().filter(|event| !event.gone) {
        if let Some(about) = event.about("m.replace") {
            edits.entry(about).or_default().push(event);
        }
    }
    let shown = history.iter().filter(|event| !event.gone && event.key.is_none() && event.about("m.replace").is_none());
    shown.map(|event| {
        let mine = edits.get(event.id.as_str()).into_iter().flatten().filter(|edit| edit.by == event.by && edit.kind == event.kind);
        let mut all: Vec<(i64, &Value)> = mine.map(|edit| (edit.at, &edit.content["m.new_content"])).filter(|(_, content)| content.is_object()).collect();
        all.sort_by_key(|(at, _)| *at);
        let edited = !all.is_empty();
        all.insert(0, (event.at, &event.content));
        let (at, content) = all.pop().unwrap_or((event.at, &event.content));
        Said { event, content, edited, before: all, at }
    }).collect()
}

/// Without a use of its own an emote has its pack's, and without that it is both.
fn used_for(picture: &Value, pack: &Event) -> Used {
    let uses = [&picture["usage"], &pack.content["pack"]["usage"]].into_iter().find_map(|uses| uses.as_array().filter(|uses| !uses.is_empty()));
    let has = |what: &str| uses.is_none_or(|uses| uses.iter().any(|one| one == what));
    match (has("emoticon"), has("sticker")) {
        (true, true) => Used::Both,
        (false, true) => Used::Sticker,
        _ => Used::Emote,
    }
}

struct Writer<'a> {
    app: &'a App,
    db: &'a mut PgConnection,
    world: &'a World,
    files: &'a HashMap<String, File>,
    /// Everyone of this server by their old name: who they are, and what they are called here.
    people: BTreeMap<String, (Id, String)>,
    /// What the old server was called. This one may have another name, and then everyone has.
    was: &'a str,
    spaces: HashMap<String, Id>,
    /// What wrote for webhooks in the old one: the accounts that Spaces had for calls.
    hooks: HashSet<&'a str>,
    /// Who blocked whom here, and not in the old one.
    blocked: HashSet<(Uuid, Uuid)>,
    tally: &'a mut Tally,
}

/// What everyone is called here. Those who can keep their name come first.
pub fn names<'a>(people: impl IntoIterator<Item = &'a String>, was: &str) -> Vec<(&'a String, String)> {
    let mut names: Vec<(&String, String)> = people.into_iter().map(|who| (who, say::name(who[1..].split(':').next().unwrap_or_default()))).collect();
    names.sort_by_key(|(who, name)| (**who != format!("@{name}:{was}"), (*who).clone()));
    let mut taken: HashSet<String> = HashSet::new();
    for (_, name) in &mut names {
        let mut number = 2;
        while !taken.insert(name.clone()) {
            let end = format!("_{number}");
            name.truncate(32 - end.len());
            name.push_str(&end);
            number += 1;
        }
    }
    names
}

pub async fn everything(app: &App, was: &str, world: &World, files: &HashMap<String, File>, kept: &Kept, tally: &mut Tally) -> Result<()> {
    let thumbnail = thumbnail(app).await?;
    // Files that nothing refers to yet aren't cleared out meanwhile.
    let _keeping = app.files.keeping.read().await;
    let hooks = world.rooms.values().filter(|room| room.is_space() && world.people.contains_key(room.maker())).filter_map(|room| room.set("xyz.nekous.voice_server")["botUserId"].as_str()).collect();
    let mut tx = app.db.begin().await?;
    let mut to = Writer { app, db: &mut tx, world, files, people: BTreeMap::new(), was, spaces: HashMap::new(), hooks, blocked: HashSet::new(), tally };
    to.accounts().await?;
    to.clear().await?;
    for room in world.rooms.values().filter(|room| room.is_space()) {
        to.tally.found("Spaces", 1);
        to.space(room).await?;
    }
    to.others();
    to.follows().await?;
    to.profiles().await?;
    to.pages(kept).await?;
    to.posts(&kept.views, thumbnail).await?;
    to.pinned_posts().await?;
    to.reports().await?;
    to.hearing().await?;
    to.library().await?;
    to.badges().await?;
    to.bugs(&kept.bugs).await?;
    to.count().await?;
    let counts = tally.json();
    let made = again::marks(&mut tx).await?;
    sqlx::query("insert into old_imports (counts, feed, made) select $1, last, $2 from feed_clock on conflict (only_row) do update set counts = $1, feed = excluded.feed, made = $2, at = now()").bind(counts).bind(made).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}

/// What a video shows that has no picture of its own any more.
async fn thumbnail(app: &App) -> Result<media::Ready> {
    let path = app.files.scratch();
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(640, 360, image::Rgb([0x1a, 0x15, 0x24])).write_to(&mut bytes, image::ImageFormat::Png).map_err(Error::ours)?;
    tokio::fs::write(&path, bytes.into_inner()).await.map_err(Error::ours)?;
    media::prepare(app, path).await
}

/// What someone who wrote a message did, before it has its number.
struct Line<'a> {
    event: &'a str,
    channel: Id,
    at: i64,
    by: String,
    text: String,
    files: Vec<File>,
    /// Pictures of emotes in its text.
    emotes: Vec<String>,
    everyone: bool,
    reply: Option<&'a str>,
    thread: Option<&'a str>,
    edited: bool,
    gone: bool,
    marks: Marks,
    hook: Option<Hook>,
    /// What it said before it was edited, and when it was last.
    before: Vec<(i64, String)>,
    edited_at: i64,
}

impl<'a> Writer<'a> {
    fn full(&self, who: &str) -> String {
        self.people.get(who).map_or_else(|| who.to_owned(), |(_, name)| self.app.full_name(name))
    }

    /// Their name as it is written in a text.
    fn at_name(&self, who: &str) -> String {
        self.people.get(who).map_or_else(|| who.to_lowercase(), |(_, name)| format!("@{name}"))
    }

    fn local(&self, who: &str) -> Option<Uuid> {
        self.people.get(who).map(|(id, _)| id.0)
    }

    /// Why something of someone isn't here. People of other servers get no account: what they are called once their
    /// server has moved isn't known, and whoever claimed to be them would get what they left.
    fn missing(&self, who: &str) -> &'static str {
        if who.split_once(':').is_some_and(|(_, server)| server == self.was) { "of accounts that are gone" } else { "of people of other servers" }
    }

    fn file(&self, address: &str) -> Option<File> {
        self.files.get(address).cloned()
    }

    /// What this content shows, and `false` if it shows something that got lost.
    fn shown(&self, content: &Value) -> (Option<File>, bool) {
        let address = content["url"].as_str().or(content["file"]["url"].as_str());
        let Some(address) = address else { return (None, true) };
        let Some(mut file) = self.file(address) else { return (None, false) };
        let name = [text(content, &["filename"]), text(content, &["name"]), text(content, &["body"])].into_iter().find(|name| !name.is_empty()).unwrap_or_default();
        file.name = say::cut(name, 200);
        let side = |name: &str| content["info"][name].as_u64().filter(|side| *side <= 16_384).unwrap_or(0) as u32;
        if file.width == 0 && shows(&file.kind) == Shows::Video {
            (file.width, file.height) = (side("w"), side("h"));
        }
        // Its waves go up to 1024 there.
        if content["org.matrix.msc3245.voice"].is_object() {
            let about = &content["org.matrix.msc1767.audio"];
            let length = content["info"]["duration"].as_u64().or(about["duration"].as_u64()).unwrap_or(0).min(u64::from(MAX_VOICE)) as u32;
            let wave = about["waveform"].as_array().into_iter().flatten().take(MAX_WAVE).map(|loud| (loud.as_u64().unwrap_or(0) / 4).min(255) as u8).collect::<Vec<u8>>();
            file = file.spoken(Some(Voice { length, wave: wave.into() }));
        }
        (Some(file), true)
    }

    fn said(&self, content: &Value) -> String {
        say::said(content, &Words { name: &|who| self.at_name(who), emote: &|address| self.file(address).map(|file| file.hash().to_owned()) })
    }

    async fn accounts(&mut self) -> Result<()> {
        for (who, name) in names(self.world.people.keys(), self.was) {
            if format!("@{name}:{}", self.was) != *who {
                tracing::warn!("{who} is called {name} here, since names have other rules");
            }
            self.people.insert(who.clone(), (id(who), name));
        }
        self.tally.found("accounts", self.people.len());
        for (who, (account, name)) in &self.people.clone() {
            sqlx::query("insert into accounts (id, name, password) values ($1, $2, '') on conflict (id) do update set name = $2").bind(account.0).bind(name).execute(&mut *self.db).await?;
            sqlx::query("insert into old_people (account, name, page_on) values ($1, $2, false) on conflict (account) do nothing").bind(account.0).bind(who).execute(&mut *self.db).await?;
            self.log(LogId::Account(*account), 0).await?;
        }
        Ok(())
    }

    /// Makes a log end here, with nothing in it. Apps that knew an earlier one start again.
    async fn log(&mut self, log: LogId, last: i64) -> Result<()> {
        sqlx::query("delete from events where log = $1").bind(log.to_string()).execute(&mut *self.db).await?;
        sqlx::query("insert into logs (id, last, first, shaped) values ($1, $2, $2 + 1, $2) on conflict (id) do update set epoch = logs.epoch + 1, last = $2, first = $2 + 1, shaped = $2")
            .bind(log.to_string()).bind(last).execute(&mut *self.db).await?;
        Ok(())
    }

    /// Takes out what an earlier run brought.
    async fn clear(&mut self) -> Result<()> {
        // Before those go: a report of no Space is one for the admins.
        sqlx::query("delete from reports using old_spaces where old_spaces.space = reports.space").execute(&mut *self.db).await?;
        sqlx::query("delete from spaces using old_spaces where old_spaces.space = spaces.id").execute(&mut *self.db).await?;
        let people: Vec<Uuid> = self.people.values().map(|(id, _)| id.0).collect();
        for table in ["posts", "follows", "commission_waits", "commission_agreed", "profile_media", "profiles", "guestbook", "old_data", "statuses", "saved", "reminders", "hearing", "feed_pictures", "post_mutes", "server_emotes", "badge_given", "page_drafts", "draft_media", "old_links"] {
            sqlx::query(sqlx::AssertSqlSafe(format!("delete from {table} where account = any($1)"))).bind(&people).execute(&mut *self.db).await?;
        }
        // Whoever blocked someone here goes on not seeing them, and being left alone by them.
        sqlx::query("delete from blocks where brought").execute(&mut *self.db).await?;
        self.blocked = sqlx::query_as("select account, blocked from blocks").fetch_all(&mut *self.db).await?.into_iter().collect();
        Ok(())
    }

    /// Notes something that has no place here yet, so that it is there once it has.
    async fn later(&mut self, account: Uuid, what: &str, data: &Value) -> Result<()> {
        // PostgreSQL doesn't take this one character.
        let data = data.to_string().replace("\\u0000", "");
        sqlx::query("insert into old_data (account, what, data) values ($1, $2, $3::jsonb)").bind(account).bind(what).bind(data).execute(&mut *self.db).await?;
        Ok(())
    }

    // ---- Spaces ----

    async fn space(&mut self, room: &'a Room) -> Result<()> {
        if !self.world.people.contains_key(room.maker()) {
            self.tally.left("Spaces", "of other servers");
            return Ok(());
        }
        let owner = Some(room.maker()).filter(|maker| room.joined().any(|name| name == *maker)).or_else(|| room.joined().filter(|name| self.people.contains_key(*name)).max_by_key(|name| (room.level(name), std::cmp::Reverse(*name))));
        let Some(owner) = owner.and_then(|owner| self.local(owner)) else {
            self.tally.left("Spaces", "nobody is in them");
            return Ok(());
        };
        let space = id(&room.id);
        self.spaces.insert(room.id.clone(), space);
        let named = |text: &str, unnamed: &str| Some(say::cut(text, 100)).filter(|name| !name.is_empty()).unwrap_or(unnamed.into());
        let words: Vec<String> = room.set("xyz.nekous.moderation")["blocked_words"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|word| say::cut(word, MAX_WORD)).filter(|word| !word.is_empty()).take(MAX_WORDS).collect();
        sqlx::query("insert into spaces (id, name, owner, description, public, words, icon, open_posts) values ($1, $2, $3, $4, $5, $6, $7, $8)")
            .bind(space.0).bind(named(text(room.set("m.room.name"), &["name"]), "Space")).bind(owner).bind(say::cut(text(room.set("m.room.topic"), &["topic"]), 1000)).bind(room.public).bind(words).bind(self.picture(&room.set("m.room.avatar")["url"]).as_ref().map(File::hash)).bind(open_since(room).is_some_and(|_| room.public)).execute(&mut *self.db).await?;
        self.log(LogId::Space(space), 0).await?;

        let roles = self.roles(space, room).await?;
        let news = room.set("xyz.nekous.space_news");
        let told = say::cut(text(news, &["body"]), MAX_NEWS);
        let written = if told.trim().is_empty() { 0 } else { news["updated_ts"].as_i64().unwrap_or(1).max(1) };
        if written > 0 {
            sqlx::query("insert into space_news (space, text, at, by) values ($1, $2, $3, $4)").bind(space.0).bind(told.trim()).bind(written).bind(self.full(news["updated_by"].as_str().unwrap_or(room.maker()))).execute(&mut *self.db).await?;
            sqlx::query("update spaces set news = $2 where id = $1").bind(space.0).bind(written).execute(&mut *self.db).await?;
        }
        for name in room.joined() {
            self.tally.found("members", 1);
            let Some(account) = self.local(name) else {
                self.tally.left("members", "of other servers");
                continue;
            };
            let nick = self.world.people[name].kept["xyz.nekous.space_nicknames"][&room.id].as_str().map(|nick| say::cut(nick, 50)).unwrap_or_default();
            sqlx::query("insert into members (space, account, since, nick) values ($1, $2, 0, $3)").bind(space.0).bind(account).bind(nick).execute(&mut *self.db).await?;
            if written > 0 && self.world.people[name].kept["xyz.nekous.news_seen"][&room.id] == news["revision"] {
                sqlx::query("insert into posts_seen (space, account, news) values ($1, $2, $3)").bind(space.0).bind(account).bind(written).execute(&mut *self.db).await?;
            }
            let level = room.level(name);
            if let Some((_, role)) = roles.iter().rev().find(|(takes, _)| *takes <= level) {
                self.hold(space, account, *role).await?;
            }
            if level < 0 {
                tracing::warn!("{name} was muted in {}, which has no counterpart here", room.id);
            }
        }
        for event in room.all("m.room.member").into_iter().filter(|event| event.content["membership"] == "ban") {
            self.tally.found("bans", 1);
            let who = event.key.as_deref().unwrap_or_default();
            let Some(account) = self.local(who) else {
                self.tally.left("bans", self.missing(who));
                continue;
            };
            sqlx::query("insert into bans (space, account, by, reason, at) values ($1, $2, $3, $4, $5)")
                .bind(space.0).bind(account).bind(self.full(&event.by)).bind(say::cut(text(&event.content, &["reason"]), 500)).bind(event.at).execute(&mut *self.db).await?;
        }
        // Whoever had the link could join, and those links are still about.
        if text(room.set("m.room.join_rules"), &["join_rule"]) == "public" {
            sqlx::query("insert into invites (id, space, account) values ($1, $2, $3)").bind(super::invite_of(&room.id).0).bind(space.0).bind(owner).execute(&mut *self.db).await?;
        }
        self.channels(space, room, &roles).await?;
        self.calendar(space, room).await
    }

    /// What was planned, and who said they come.
    async fn calendar(&mut self, space: Id, room: &Room) -> Result<()> {
        for event in room.all(EVENT) {
            // Taking everything out of one is how it was cancelled.
            if text_of(&event.content, "title").trim().is_empty() {
                continue;
            }
            let (key, said) = (event.key.as_deref().unwrap_or_default(), &event.content);
            self.tally.found("events", 1);
            let channel = said["channel_id"].as_str().filter(|channel| self.world.rooms.contains_key(*channel)).map(id);
            let party = Some(say::cut(text_of(&said["watch"], "url"), 2000)).filter(|url| channel.is_some() && playable(url).is_some()).map(|url| Party { url, listen: said["watch"]["mode"] == "listen" });
            let start = said["start"].as_f64().unwrap_or(-1.0) as i64;
            let plan = Plan {
                title: say::cut(&text_of(said, "title").replace('\n', " "), MAX_EVENT_TITLE), text: say::cut(text_of(said, "description"), MAX_EVENT_TEXT), start, end: said["end"].as_f64().map(|end| end as i64).filter(|end| *end > start),
                place: if channel.is_some() { String::new() } else { say::cut(text_of(said, "location"), MAX_EVENT_PLACE) }, channel, party,
            };
            let id = event_of(key);
            let whole = CalendarEvent { id, plan, by: self.full(&event.by), going: 0, interested: 0, mine: None };
            if !whole.plan.is_fine() || !calendar::store(&mut *self.db, space, &whole).await? {
                self.tally.left("events", "that can't be read");
                continue;
            }
            for name in room.joined() {
                let coming = match text_of(&room.about("m.room.member", name)["xyz.nekous.rsvps"], key) {
                    "going" => Coming::Going,
                    "interested" => Coming::Interested,
                    _ => continue,
                };
                if let Some(account) = self.local(name) {
                    calendar::answer(&mut *self.db, id, Id(account), Some(coming), event.at).await?;
                }
            }
            calendar::count(&mut *self.db, id).await?;
        }
        Ok(())
    }

    async fn hold(&mut self, space: Id, account: Uuid, role: Id) -> Result<()> {
        sqlx::query("insert into member_roles (space, account, role) values ($1, $2, $3) on conflict do nothing").bind(space.0).bind(account).bind(role.0).execute(&mut *self.db).await?;
        Ok(())
    }

    async fn role(&mut self, space: Id, role: Id, name: &str, color: &str, position: i64, can: &BTreeSet<Permission>) -> Result<()> {
        let can: Vec<&str> = can.iter().map(|permission| permission.name()).collect();
        sqlx::query("insert into roles (id, space, name, color, position, can) values ($1, $2, $3, $4, $5, $6)").bind(role.0).bind(space.0).bind(name).bind(color).bind(position).bind(can).execute(&mut *self.db).await?;
        Ok(())
    }

    /// Levels become roles: each one can do what its level could. Gives them with their levels, lowest first.
    async fn roles(&mut self, space: Id, room: &Room) -> Result<Vec<(i64, Id)>> {
        let everyone = everyone(room);
        self.role(space, space, "Member", "", 0, &everyone).await?;
        let mut tiers = vec![(MODERATOR, "Moderator".to_owned(), String::new()), (ADMIN, "Admin".to_owned(), String::new())];
        for role in room.set("xyz.nekous.roles")["roles"].as_array().into_iter().flatten() {
            let (level, name, color) = (role["level"].as_i64().unwrap_or(0), say::cut(text(role, &["name"]), 100), text(role, &["color"]));
            if (1..100).contains(&level) && !name.is_empty() && tiers.iter().all(|(other, ..)| *other != level) && tiers.len() < 22 {
                tiers.push((level, name, if is_color(color) { color.to_lowercase() } else { String::new() }));
            }
        }
        tiers.sort_unstable();
        let mut made = Vec::new();
        for (position, (level, name, color)) in (1..).zip(tiers) {
            let role = id(&format!("{} role {level}", room.id));
            self.role(space, role, &name, &color, position, &tier(room, level)).await?;
            made.push((level, role));
        }
        Ok(made)
    }

    async fn channels(&mut self, space: Id, room: &'a Room, roles: &[(i64, Id)]) -> Result<()> {
        let (channels, hidden) = self.world.channels(room);
        self.tally.found("channels", channels.len() + hidden);
        self.tally.less("channels", "nobody here is in them", hidden as i64);
        let categories = room.set("xyz.nekous.channel_categories")["categories"].as_array().cloned().unwrap_or_default();
        let mut position = 0;
        // Those in no category come first, as they were shown.
        let (mut placed, mut order): (HashSet<&str>, Vec<(&Room, Option<Id>)>) = (HashSet::new(), Vec::new());
        let named: HashSet<&str> = categories.iter().flat_map(|category| category["channelIds"].as_array().into_iter().flatten()).filter_map(Value::as_str).collect();
        order.extend(channels.iter().filter(|channel| !named.contains(channel.id.as_str())).map(|channel| (*channel, None)));
        let mut later = Vec::new();
        for category in &categories {
            let category_id = id(&format!("{} category {}", room.id, text(category, &["id"])));
            let title = Some(say::cut(text(category, &["name"]), 100)).filter(|name| !name.is_empty()).unwrap_or("Channels".into());
            if !placed.insert(text(category, &["id"])) {
                continue;
            }
            let inside: Vec<(&Room, Option<Id>)> = category["channelIds"].as_array().into_iter().flatten().filter_map(Value::as_str).filter_map(|channel| channels.iter().find(|room| room.id == channel)).map(|channel| (*channel, Some(category_id))).collect();
            later.push((category_id, title, inside));
        }
        let mut all = Vec::new();
        let mut seen: HashSet<&str> = HashSet::new();
        for (channel, _) in order {
            position += 1;
            self.channel(space, room, channel, None, position, roles).await?;
            all.push(channel);
        }
        for (category, title, inside) in later {
            position += 1;
            sqlx::query("insert into channels (id, space, name, position, kind) values ($1, $2, $3, $4, 'category')").bind(category.0).bind(space.0).bind(title).bind(position).execute(&mut *self.db).await?;
            for (channel, parent) in inside {
                if seen.insert(&channel.id) {
                    position += 1;
                    self.channel(space, room, channel, parent, position, roles).await?;
                    all.push(channel);
                }
            }
        }
        self.emotes(space, room, &all).await?;
        self.webhooks(&all).await?;
        self.messages(space, &all).await
    }

    async fn channel(&mut self, space: Id, parent: &Room, room: &Room, category: Option<Id>, position: i64, roles: &[(i64, Id)]) -> Result<()> {
        let channel = id(&room.id);
        let voice = room.set("xyz.nekous.channel_type")["type"] == "voice" || room.set("m.room.create")["type"] == old::CALL;
        let settings = room.set("xyz.nekous.channel_settings");
        let name = Some(say::cut(text(room.set("m.room.name"), &["name"]), 100)).filter(|name| !name.is_empty()).unwrap_or("channel".into());
        // The same channel can be in two Spaces, and goes to the first.
        let made = sqlx::query("insert into channels (id, space, name, position, kind, parent, topic, slowmode, nsfw, no_players, icon) values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) on conflict (id) do nothing")
            .bind(channel.0).bind(space.0).bind(&name).bind(position).bind(if voice { "voice" } else { "text" }).bind(category.map(|id| id.0))
            .bind(say::cut(text(room.set("m.room.topic"), &["topic"]), 1000)).bind(settings["slowmode_seconds"].as_i64().unwrap_or(0).clamp(0, 21_600) as i32).bind(settings["nsfw"] == true).bind(settings["no_players"] == true).bind(self.picture(&room.set("m.room.avatar")["url"]).as_ref().map(File::hash)).execute(&mut *self.db).await?;
        if made.rows_affected() == 0 {
            self.tally.left("channels", "in two Spaces: they went to the first");
            return Ok(());
        }
        if room.encrypted() {
            tracing::warn!("#{name} was encrypted: only what was said before that is here");
        }
        type Rule = (BTreeSet<Permission>, BTreeSet<Permission>);
        let mut rules: BTreeMap<Id, Rule> = BTreeMap::new();
        let moderators = settings["moderators_only"] == true;
        let private = !moderators && matches!(text(room.set("m.room.join_rules"), &["join_rule"]), "invite" | "knock" | "private");
        let above = |level: i64| roles.iter().filter(move |(takes, _)| *takes >= level).map(|(_, role)| *role);
        if moderators || private {
            rules.entry(space).or_default().1.insert(Permission::ChannelSee);
        }
        if moderators {
            for role in above(MODERATOR) {
                rules.entry(role).or_default().0.insert(Permission::ChannelSee);
            }
        }
        let posting = room.takes("events_default", 0);
        if posting > parent.takes("events_default", 0) {
            rules.entry(space).or_default().1.insert(Permission::MessageSend);
            for role in above(posting) {
                rules.entry(role).or_default().0.insert(Permission::MessageSend);
            }
        }
        if private {
            // Who was let in, as a role of its own.
            let role = id(&format!("{} inside", room.id));
            self.role(space, role, &say::cut(&format!("In #{name}"), 100), "", 0, &BTreeSet::new()).await?;
            let inside: Vec<Uuid> = room.joined().filter_map(|name| self.local(name)).collect();
            self.give(space, role, &inside).await?;
            rules.entry(role).or_default().0.insert(Permission::ChannelSee);
        }
        let chosen: Vec<Uuid> = settings["moderators"].as_array().into_iter().flatten().filter_map(Value::as_str).filter_map(|name| self.local(name)).collect();
        if !chosen.is_empty() {
            let role = id(&format!("{} moderators", room.id));
            self.role(space, role, &say::cut(&format!("Moderator of #{name}"), 100), "", 0, &BTreeSet::new()).await?;
            self.give(space, role, &chosen).await?;
            rules.entry(role).or_default().0.extend([Permission::ChannelSee, Permission::MessageSend, Permission::MessageDelete, Permission::MessagePin, Permission::SlowmodeExempt]);
        }
        for (role, (allow, deny)) in rules {
            let names = |all: &BTreeSet<Permission>| all.iter().map(|permission| permission.name()).collect::<Vec<_>>();
            sqlx::query("insert into channel_rules (channel, role, allow, deny) values ($1, $2, $3, $4)").bind(channel.0).bind(role.0).bind(names(&allow)).bind(names(&deny)).execute(&mut *self.db).await?;
        }
        Ok(())
    }

    async fn give(&mut self, space: Id, role: Id, to: &[Uuid]) -> Result<()> {
        sqlx::query("insert into member_roles (space, account, role) select space, account, $2 from members where space = $1 and account = any($3) on conflict do nothing").bind(space.0).bind(role.0).bind(to).execute(&mut *self.db).await?;
        Ok(())
    }

    /// With the secrets they had, of which only the hashes are known: the addresses go on working.
    async fn webhooks(&mut self, channels: &[&Room]) -> Result<()> {
        for room in channels {
            for event in room.all(WEBHOOK) {
                let (key, name) = (event.key.as_deref().unwrap_or_default(), say::cut(text_of(&event.content, "name"), MAX_HOOK_NAME));
                // Taking everything out of one is how it was deleted.
                let Ok(token) = HEXLOWER_PERMISSIVE.decode(text_of(&event.content, "token_sha256").as_bytes()) else { continue };
                if name.is_empty() || token.len() != 32 {
                    continue;
                }
                self.tally.found("webhooks", 1);
                let icon = self.picture(&event.content["avatar_url"]);
                sqlx::query("insert into webhooks (id, channel, name, icon, token, made_by, at) values ($1, $2, $3, $4, $5, $6, $7)")
                    .bind(super::webhook_of(&room.id, key).0).bind(uuid(&room.id)).bind(name).bind(icon.as_ref().map(File::hash)).bind(token).bind(self.local(&event.by)).bind(event.at).execute(&mut *self.db).await?;
            }
        }
        Ok(())
    }

    /// The room of a kind that the old server itself vouches for. Anyone could make another.
    fn own_room(&self, kind: &str, alias: &str) -> Option<&'a Room> {
        let alias = format!("#{alias}:{}", self.was);
        self.world.rooms.values().find(|room| room.set("m.room.create")["type"] == kind && room.set("m.room.canonical_alias")["alias"] == alias.as_str())
    }

    /// Emotes for everyone on the server.
    async fn library(&mut self) -> Result<()> {
        let Some(room) = self.own_room(LIBRARY, "purrlor-emotes") else { return Ok(()) };
        for (who, level) in room.set("m.room.power_levels")["users"].as_object().into_iter().flatten() {
            if level.as_i64().is_some_and(|level| level < 0) && let Some(account) = self.local(who) {
                sqlx::query("update accounts set may_share = false where id = $1").bind(account).execute(&mut *self.db).await?;
            }
            // Who looked after it goes on doing that.
            if level.as_i64().is_some_and(|level| level >= room.takes_to_set("xyz.nekous.emote_moderation")) && let Some(account) = self.local(who) {
                sqlx::query("update accounts set keeps_emotes = true where id = $1").bind(account).execute(&mut *self.db).await?;
            }
        }
        let hidden: HashSet<&str> = room.set("xyz.nekous.emote_moderation")["hidden"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        // Who took a name first keeps it.
        let mut all: Vec<(i64, &Event, &String, &Value)> = room.all(EMOTES).into_iter().filter(|event| event.key.as_deref() == Some(&event.by)).flat_map(|event| event.content["images"].as_object().into_iter().flatten().map(move |(name, picture)| (picture["xyz.nekous.added_at"].as_i64().unwrap_or(event.at), event, name, picture))).collect();
        all.sort_by_key(|(at, event, name, _)| (*at, &event.by, *name));
        let mut taken = HashSet::new();
        for (at, event, name, picture) in all {
            const WHAT: &str = "emotes for everyone";
            self.tally.found(WHAT, 1);
            let address = picture["url"].as_str().unwrap_or_default();
            let Some(account) = self.local(&event.by) else {
                self.tally.left(WHAT, self.missing(&event.by));
                continue;
            };
            let Some(file) = self.file(address).filter(|file| shows(&file.kind) == Shows::Picture) else {
                self.tally.left(WHAT, "their picture is lost");
                continue;
            };
            let fine = say::emote_name(name);
            let free = (1..).map(|number| if number == 1 { fine.clone() } else { format!("{}_{number}", &fine[..fine.len().min(28)]) }).find(|name| !taken.contains(name)).unwrap_or_default();
            sqlx::query("insert into server_emotes (id, account, by, name, media, used, hidden, at) values ($1, $2, $3, $4, $5, $6, $7, $8)")
                .bind(uuid(&format!("emote for everyone {free}"))).bind(account).bind(self.full(&event.by)).bind(&free).bind(file.hash()).bind(crate::read::used_as(used_for(picture, event))).bind(hidden.contains(address)).bind(at).execute(&mut *self.db).await?;
            taken.insert(free);
        }
        Ok(())
    }

    /// The small signs that only the admins could give.
    async fn badges(&mut self) -> Result<()> {
        const WHAT: &str = "badges given";
        let Some(room) = self.own_room("xyz.nekous.badges", "purrlor-badges") else { return Ok(()) };
        // Only what the service that made the room said there.
        let said = |kind: &str| room.all(kind).into_iter().filter(|event| event.by == room.maker()).collect::<Vec<_>>();
        let mut badges = HashMap::new();
        for event in said("xyz.nekous.badge") {
            let Some(old) = event.key.as_deref().filter(|old| !old.is_empty()) else { continue };
            let badge = Badge { id: id(&format!("badge {old}")), text: text(&event.content, &["text"]).into(), color: text(&event.content, &["color"]).to_lowercase() };
            if badge.is_fine() {
                sqlx::query("insert into badges (id, text, color, at) values ($1, $2, $3, $4) on conflict (id) do update set text = $2, color = $3").bind(badge.id.0).bind(&badge.text).bind(&badge.color).bind(event.at).execute(&mut *self.db).await?;
                badges.insert(old, badge.id);
            }
        }
        for event in said("xyz.nekous.badge_grant") {
            let who = event.key.as_deref().unwrap_or_default();
            let mut given = Vec::new();
            for badge in event.content["badges"].as_array().into_iter().flatten().filter_map(|old| badges.get(old.as_str()?)) {
                if !given.contains(badge) {
                    given.push(*badge);
                }
            }
            given.truncate(MAX_GIVEN as usize);
            self.tally.found(WHAT, given.len());
            let Some(account) = self.local(who) else {
                for _ in &given {
                    self.tally.left(WHAT, self.missing(who));
                }
                continue;
            };
            for (place, badge) in given.iter().enumerate() {
                sqlx::query("insert into badge_given (badge, account, place) values ($1, $2, $3)").bind(badge.0).bind(account).bind(place as i32 + 1).execute(&mut *self.db).await?;
            }
        }
        Ok(())
    }

    /// Bug reports, which the old token server kept in a file, a line for each and for what was done about it.
    async fn bugs(&mut self, lines: &[Value]) -> Result<()> {
        const WHAT: &str = "bug reports";
        // A time as it writes them. Another one is none.
        const TIME: &str = "case when $2 ~ '^\\d{4}-\\d\\d-\\d\\dT\\d\\d:\\d\\d:\\d\\d(\\.\\d+)?Z$' then (extract(epoch from $2::timestamptz) * 1000)::bigint else 0 end";
        let mut projects = vec!["purrlor".to_owned()];
        let mut here = 0;
        for line in lines {
            let say = |what: &str| line[what].as_str().unwrap_or_default().replace('\0', "");
            let report = uuid(&format!("bug {}", say("id")));
            match line["kind"].as_str() {
                Some(done @ ("resolved" | "reopened")) => {
                    sqlx::query(sqlx::AssertSqlSafe(format!("update bug_reports set done_at = case when $3 then {TIME} end, done_by = $4, reason = $5 where id = $1"))).bind(report).bind(say("at")).bind(done == "resolved").bind(self.full(&say("by"))).bind(say::cut(&say("note"), 500)).execute(&mut *self.db).await?;
                }
                _ if line["reporter"].is_string() => {
                    self.tally.found(WHAT, 1);
                    let (project, by) = (say("project"), say("reporter"));
                    if is_project(&project) && !projects.contains(&project) {
                        projects.push(project.clone());
                    }
                    let from = [say("platform"), say("version")].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(", ");
                    sqlx::query(sqlx::AssertSqlSafe(format!("insert into bug_reports (id, at, account, by, project, text, app, space) values ($1, {TIME}, $3, $4, $5, $6, $7, $8) on conflict (id) do nothing")))
                        .bind(report).bind(say("at")).bind(self.local(&by)).bind(self.full(&by)).bind(project).bind(say("text")).bind(from).bind(say("spaceName")).execute(&mut *self.db).await?;
                    here += 1;
                }
                _ => {}
            }
        }
        if here > 0 {
            self.tally.0.entry(WHAT).or_default().here = here;
            sqlx::query("update settings set bug_projects = coalesce(bug_projects, $1)").bind(projects.join(", ")).execute(&mut *self.db).await?;
        }
        Ok(())
    }

    async fn emotes(&mut self, space: Id, room: &Room, channels: &[&Room]) -> Result<()> {
        let mut taken = HashSet::new();
        for event in room.all(EMOTES).into_iter().chain(channels.iter().flat_map(|channel| channel.all(EMOTES))) {
            for (name, picture) in event.content["images"].as_object().into_iter().flatten() {
                self.tally.found("emotes", 1);
                let Some(file) = picture["url"].as_str().and_then(|address| self.file(address)).filter(|file| shows(&file.kind) == Shows::Picture) else {
                    self.tally.left("emotes", "their picture is lost");
                    continue;
                };
                if taken.len() == MAX_EMOTES {
                    self.tally.left("emotes", "more than a Space can have");
                    continue;
                }
                let fine = say::emote_name(name);
                let free = (1..).map(|number| if number == 1 { fine.clone() } else { format!("{}_{number}", &fine[..fine.len().min(28)]) }).find(|name| !taken.contains(name)).unwrap_or_default();
                sqlx::query("insert into emotes (id, space, name, media, used) values ($1, $2, $3, $4, $5)").bind(uuid(&format!("{} emote {free}", room.id))).bind(space.0).bind(&free).bind(file.hash()).bind(crate::read::used_as(used_for(picture, event))).execute(&mut *self.db).await?;
                taken.insert(free);
            }
        }
        Ok(())
    }

    // ---- Messages ----

    async fn messages(&mut self, space: Id, channels: &[&'a Room]) -> Result<()> {
        let mut lines: Vec<Line<'a>> = Vec::new();
        for room in channels {
            lines.extend(self.lines(room));
        }
        // One log for the whole Space, by time.
        lines.sort_by_key(|line| line.at);
        type Member = (String, Uuid);
        let members: Vec<Member> = sqlx::query_as("select a.name, a.id from members m join accounts a on a.id = m.account where m.space = $1").bind(space.0).fetch_all(&mut *self.db).await?;
        let members: HashMap<String, Uuid> = members.into_iter().collect();
        let mut n = 0;
        for line in lines {
            let parts = say::parts(&line.text, MAX_TEXT);
            self.tally.less("messages", "too long for one, so there are more here", 1 - parts.len() as i64);
            for (number, said) in parts.iter().enumerate() {
                n += 1;
                let first = number == 0;
                let message = if first { id(line.event) } else { id(&format!("{} part {number}", line.event)) };
                let (mentions, mentioned) = self.mentions(space, &members, said, line.everyone);
                let files = (first && !line.files.is_empty()).then(|| encode(&line.files));
                let marks = first.then_some(&line.marks).filter(|marks| !marks.is_empty());
                sqlx::query("insert into messages (id, channel, n, changed, at, by, text, reply, edited, deleted, files, linked, mentions, mentioned, thread, marks, pinned, replied, hook) values ($1, $2, $3, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18)")
                    .bind(message.0).bind(line.channel.0).bind(n).bind(line.at).bind(&line.by).bind(said).bind(line.reply.filter(|_| first).map(uuid)).bind(line.edited).bind(line.gone).bind(files)
                    .bind(written::has_link(said)).bind(mentions).bind(mentioned).bind(line.thread.map(uuid)).bind(marks.map(encode)).bind(marks.is_some_and(|marks| marks.pinned)).bind(marks.and_then(|marks| marks.replies).map(|replies| replies.at)).bind(line.hook.as_ref().map(encode))
                    .execute(&mut *self.db).await?;
                if first {
                    let shown: Vec<&str> = line.files.iter().map(File::hash).chain(line.emotes.iter().map(String::as_str)).chain(line.hook.iter().filter_map(|hook| hook.icon.as_deref()).map(hash_of)).collect();
                    if line.edited {
                        sqlx::query("update messages set edited_at = $2 where id = $1").bind(message.0).bind(line.edited_at).execute(&mut *self.db).await?;
                    }
                    // Only whole ones: a part of one has no history of its own.
                    for (at, said) in line.before.iter().filter(|(_, said)| parts.len() == 1 && said.chars().count() <= MAX_TEXT) {
                        sqlx::query("insert into message_versions (message, at, text) values ($1, $2, $3) on conflict do nothing").bind(message.0).bind(at).bind(said).execute(&mut *self.db).await?;
                    }
                    if !shown.is_empty() {
                        sqlx::query("insert into message_media (message, hash, embed) select $1, unnest($2::text[]), false on conflict do nothing").bind(message.0).bind(shown).execute(&mut *self.db).await?;
                    }
                }
            }
        }
        // Everything until here is known to everyone who was there.
        self.log(LogId::Space(space), n).await?;
        sqlx::query("update members set since = $2, changed = $2 where space = $1").bind(space.0).bind(n).execute(&mut *self.db).await?;
        sqlx::query("insert into old_spaces (space, last) values ($1, $2)").bind(space.0).bind(n).execute(&mut *self.db).await?;
        Ok(())
    }

    fn mentions(&self, space: Id, members: &HashMap<String, Uuid>, said: &str, everyone: bool) -> (Option<Vec<u8>>, Option<Vec<Uuid>>) {
        let (mut found, mut to) = (Mentions::default(), Vec::new());
        for mention in written::mentions(said, &[]) {
            match mention {
                Mention::Everyone if everyone => found.everyone = true,
                Mention::Name(name) => {
                    let stored = self.app.stored_name(&name);
                    if let Some(account) = members.get(&stored).filter(|account| !to.contains(*account) && found.people.len() < MAX_PEOPLE) {
                        found.people.push(self.app.full_name(&stored));
                        to.push(*account);
                    }
                }
                _ => {}
            }
        }
        if found.everyone {
            to.push(space.0);
        }
        if found.is_empty() { (None, None) } else { (Some(encode(&found)), Some(to)) }
    }

    /// The messages of a channel with everything others did to them.
    fn lines(&mut self, room: &'a Room) -> Vec<Line<'a>> {
        let channel = id(&room.id);
        let mut lines: Vec<Line<'a>> = Vec::new();
        for said in latest(&room.history) {
            let (event, content) = (said.event, said.content);
            let poll = poll(event);
            match event.kind.as_str() {
                "m.room.message" | "m.sticker" => {}
                "m.room.encrypted" => {
                    self.tally.found("messages", 1);
                    self.tally.left("messages", "encrypted: people bring theirs along themselves");
                    continue;
                }
                _ if poll.is_some() => {}
                _ => continue,
            }
            self.tally.found("messages", 1);
            let mut text = self.said(content);
            let (file, whole) = self.shown(content);
            if poll.is_none() && (file.is_some() || !whole) {
                let (name, body) = (text_of(content, "filename"), text_of(content, "body"));
                // Without a name of its own, what it says is the file's name.
                if event.kind == "m.sticker" || name.is_empty() || name == body {
                    text = String::new();
                }
                if !whole {
                    let name = if name.is_empty() { body } else { name };
                    text = format!("[{} was lost]\n{text}", say::cut(name, 200)).trim_end().to_owned();
                }
            }
            if content["msgtype"] == "m.emote" {
                text = format!("/me {}", text.trim());
            }
            let profile = &content["com.beeper.per_message_profile"];
            let sender = say::cut(text_of(profile, "displayname"), MAX_HOOK_NAME);
            // Anyone could put such a name on what they say. Only what wrote for webhooks is believed.
            let hook = Some(&event.by).filter(|by| self.hooks.contains(by.as_str()) && !sender.is_empty())
                .map(|_| Hook { id: super::webhook_of(&room.id, text_of(content, WEBHOOK)), name: sender.clone(), icon: self.picture(&profile["avatar_url"]).map(|file| file.media) });
            if hook.is_none() && !sender.is_empty() {
                text = format!("**{}**: {text}", sender.replace('*', ""));
            }
            // A picture that was covered there stays covered here.
            let file = file.map(|file| file.covered(content[SPOILER] == true));
            let mut marks = Marks::default();
            if let Some(key) = content["xyz.nekous.calendar_event_id"].as_str() {
                marks.event = Some(event_of(key));
            }
            if let Some((asked, poll, _)) = poll {
                text = asked;
                marks.poll = Some(poll);
                self.tally.found("polls", 1);
            }
            let relates = &event.content["m.relates_to"];
            let thread = event.about("m.thread");
            let reply = relates["m.in_reply_to"]["event_id"].as_str().filter(|_| relates["is_falling_back"] != true);
            let emotes = say::emotes(text_of(content, "formatted_body")).into_iter().filter_map(|(_, address)| self.file(&address)).map(|file| file.hash().to_owned()).collect();
            let before = if marks.poll.is_some() || hook.is_some() { vec![] } else { said.before.iter().map(|(at, content)| (*at, self.said(content))).collect() };
            lines.push(Line {
                event: &event.id, channel, at: event.at, by: if hook.is_some() { Hook::author(&self.app.config.domain) } else { self.full(&event.by) }, hook, text, files: file.into_iter().collect(), emotes,
                everyone: content["m.mentions"]["room"] == true, reply, thread, edited: said.edited, gone: false, marks, before, edited_at: said.at,
            });
        }
        // What is deleted but has a thread stays as a place for it.
        let there: HashSet<&str> = lines.iter().map(|line| line.event).collect();
        let roots: BTreeSet<&str> = lines.iter().filter_map(|line| line.thread).filter(|root| !there.contains(root)).collect();
        for event in room.history.iter().filter(|event| roots.contains(event.id.as_str()) && event.key.is_none()) {
            lines.push(Line { event: &event.id, channel, at: event.at, by: self.full(&event.by), text: String::new(), files: vec![], emotes: vec![], everyone: false, reply: None, thread: None, edited: false, gone: true, marks: Marks::default(), hook: None, before: vec![], edited_at: 0 });
        }
        let at: HashMap<&str, usize> = lines.iter().enumerate().map(|(at, line)| (line.event, at)).collect();
        let inside: Vec<bool> = lines.iter().map(|line| line.thread.is_some()).collect();
        for line in &mut lines {
            line.reply = line.reply.filter(|reply| at.contains_key(reply));
            line.thread = line.thread.filter(|root| at.get(root).is_some_and(|root| !inside[*root]));
        }
        for which in 0..lines.len() {
            let (when, root) = (lines[which].at, lines[which].thread.and_then(|root| at.get(root)));
            if let Some(root) = root {
                let replies = lines[*root].marks.replies.get_or_insert(Replies { count: 0, at: when });
                (replies.count, replies.at) = (replies.count + 1, replies.at.max(when));
            }
        }
        self.reactions(room, &mut lines, &at);
        self.votes(room, &mut lines, &at);
        let pins = room.set("m.room.pinned_events")["pinned"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<BTreeSet<_>>();
        self.tally.found("pins", pins.len());
        for (count, event) in pins.into_iter().enumerate() {
            match at.get(event).map(|at| &mut lines[*at]).filter(|line| !line.gone) {
                Some(line) if (count as i64) < MAX_PINS => line.marks.pinned = true,
                Some(_) => self.tally.left("pins", "more than a channel can have"),
                None => self.tally.left("pins", "of messages that are gone"),
            }
        }
        lines
    }

    fn reactions(&mut self, room: &Room, lines: &mut [Line], at: &HashMap<&str, usize>) {
        let mut seen = HashSet::new();
        for event in room.history.iter().filter(|event| event.kind == "m.reaction" && !event.gone) {
            self.tally.found("reactions", 1);
            let line = event.about("m.annotation").and_then(|about| at.get(about)).map(|at| &mut lines[*at]).filter(|line| !line.gone);
            let Some(line) = line else {
                self.tally.left("reactions", "to what is gone");
                continue;
            };
            let key = text(&event.content, &["m.relates_to", "key"]);
            let named = text_of(&event.content, "com.beeper.reaction.shortcode");
            let what = if key.starts_with("mxc://") { format!(":{}:", say::emote_name(named)) } else { key.to_owned() };
            if !is_reaction(&what) {
                self.tally.left("reactions", "neither an emoji nor an emote");
                continue;
            }
            let by = self.people.get(&event.by).map_or_else(|| event.by.clone(), |(_, name)| self.app.full_name(name));
            if !seen.insert((line.event.to_owned(), what.clone(), by.clone())) {
                self.tally.left("reactions", "made twice");
                continue;
            }
            let there = line.marks.reactions.iter().position(|reaction| reaction.what == what);
            if (there.is_none() && line.marks.reactions.len() == MAX_REACTIONS) || line.marks.count() >= MAX_MARKS {
                self.tally.left("reactions", "more than a message can have");
                continue;
            }
            match there {
                Some(there) => line.marks.reactions[there].by.push(by),
                None => line.marks.reactions.push(Reaction { what, by: vec![by] }),
            }
        }
    }

    fn votes(&self, room: &Room, lines: &mut [Line], at: &HashMap<&str, usize>) {
        let mut ended: HashMap<&str, i64> = HashMap::new();
        let end = |event: &&Event| matches!(event.kind.as_str(), "m.poll.end" | "org.matrix.msc3381.poll.end") && !event.gone;
        for event in room.history.iter().filter(end) {
            if let Some(line) = event.about("m.reference").and_then(|about| at.get(about)).map(|at| &lines[*at])
                && (line.by == self.full(&event.by) || room.level(&event.by) >= room.takes("redact", 50))
            {
                let when = ended.entry(event.about("m.reference").unwrap_or_default()).or_insert(event.at);
                *when = event.at.min(*when);
            }
        }
        // Someone's last word counts.
        let mut votes: BTreeMap<(&str, &str), &Event> = BTreeMap::new();
        for event in room.history.iter().filter(|event| matches!(event.kind.as_str(), "m.poll.response" | "org.matrix.msc3381.poll.response") && !event.gone) {
            if let Some(about) = event.about("m.reference").filter(|about| ended.get(about).is_none_or(|end| event.at <= *end)) {
                votes.insert((about, &event.by), event);
            }
        }
        for event in room.history.iter() {
            let Some((_, _, names)) = poll(event) else { continue };
            let Some(line) = at.get(event.id.as_str()).map(|at| &mut lines[*at]) else { continue };
            let Some(poll) = &mut line.marks.poll else { continue };
            poll.ended = ended.contains_key(event.id.as_str());
            let mut theirs: Vec<&&Event> = votes.iter().filter(|((about, _), _)| *about == event.id).map(|(_, vote)| vote).collect();
            theirs.sort_by_key(|vote| vote.at);
            for vote in theirs.into_iter().take(MAX_MARKS) {
                let chosen = ["m.poll.response", "m.selections", "org.matrix.msc3381.poll.response"].iter().find_map(|key| vote.content[*key].as_array().or(vote.content[*key]["answers"].as_array()));
                let mut chosen: Vec<usize> = chosen.into_iter().flatten().filter_map(Value::as_str).filter_map(|answer| names.iter().position(|name| name == answer)).collect();
                chosen.dedup();
                chosen.truncate(poll.most as usize);
                poll.votes.resize(poll.options.len(), Vec::new());
                let by = self.full(&vote.by);
                chosen.into_iter().for_each(|option| if !poll.votes[option].contains(&by) { poll.votes[option].push(by.clone()) });
            }
        }
    }

    /// The rooms that are neither a Space's nor someone's posts: DMs and groups.
    fn others(&mut self) {
        for (_, once) in self.world.apart() {
            self.tally.found("DMs and groups", 1);
            self.tally.left("DMs and groups", if once { "channels taken out of their Space: people bring them along themselves" } else { "people bring theirs along themselves" });
        }
    }

    // ---- People ----

    async fn follows(&mut self) -> Result<()> {
        let world = self.world;
        for (name, person) in &world.people {
            let Some(me) = self.local(name) else { continue };
            let follows = &person.kept["xyz.nekous.follows"];
            let listed = |what: &str| follows[what].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<BTreeSet<_>>();
            let people = listed("users");
            self.tally.found("follows", people.len());
            for (count, who) in people.into_iter().enumerate() {
                match self.local(who) {
                    Some(them) if self.blocked.contains(&(me, them)) || self.blocked.contains(&(them, me)) => self.tally.left("follows", "ended by a block made here"),
                    Some(them) if them != me && (count as i64) < MAX_FOLLOWS => self.pair("insert into follows (account, person) values ($1, $2) on conflict do nothing", me, them).await?,
                    _ => self.tally.left("follows", self.missing(who)),
                }
            }
            for space in listed("spaces") {
                if let Some(space) = self.spaces.get(space) {
                    sqlx::query("insert into space_follows (space, account) select id, $2 from spaces where id = $1 and (open_posts or exists (select from members where space = $1 and account = $2))").bind(space.0).bind(me).execute(&mut *self.db).await?;
                }
            }
            let artists: Vec<Uuid> = all(&person.kept["xyz.nekous.commission_alerts"], "users").iter().filter_map(|who| self.local(who.as_str()?)).take(MAX_FOLLOWS as usize).collect();
            for artist in artists {
                self.pair("insert into commission_waits (account, artist) select $1, $2 where $1 <> $2 on conflict do nothing", me, artist).await?;
            }
            for who in person.kept["m.ignored_user_list"]["ignored_users"].as_object().into_iter().flatten().map(|(who, _)| who) {
                self.tally.found("blocks", 1);
                match self.local(who) {
                    Some(them) if self.blocked.contains(&(me, them)) => self.tally.left("blocks", "made here too, and that one stays"),
                    Some(them) if them != me => self.pair("insert into blocks (account, blocked, brought) values ($1, $2, true) on conflict do nothing", me, them).await?,
                    _ => self.tally.left("blocks", self.missing(who)),
                }
            }
            let mut order: Vec<(&str, Uuid)> = self.spaces.iter().filter_map(|(room, space)| Some((world.rooms.get(room.as_str())?.orders.get(name)?.as_str(), space.0))).collect();
            order.sort_unstable();
            if !order.is_empty() {
                sqlx::query("insert into space_order (account, spaces) values ($1, $2) on conflict (account) do nothing").bind(me).bind(order.into_iter().map(|(_, space)| space).collect::<Vec<_>>()).execute(&mut *self.db).await?;
            }
            sqlx::query("update accounts set welcomed = $2 where id = $1").bind(me).bind(person.kept["xyz.nekous.onboarding"]["done"] == true).execute(&mut *self.db).await?;
            let links = &person.kept["xyz.nekous.embed_settings"];
            let show = match links["show"].as_str() { Some("no-players") => "cards", Some("none") => "links", _ => "all" };
            sqlx::query("update accounts set previews = $2, preview_dms = $3 where id = $1").bind(me).bind(show).bind(links["encrypted"] == true).execute(&mut *self.db).await?;
            let behind = &person.kept["xyz.nekous.feed_background"];
            if let Some(file) = self.picture(&behind["url"]) {
                sqlx::query("insert into feed_pictures (account, hash, dim) values ($1, $2, $3) on conflict (account) do nothing")
                    .bind(me).bind(file.hash()).bind(behind["dim"].as_f64().unwrap_or(60.0).clamp(0.0, f64::from(MAX_DIM)) as i16).execute(&mut *self.db).await?;
            }
            for one in person.kept["xyz.nekous.saved_messages"]["items"].as_array().into_iter().flatten() {
                let Some(event) = one["eventId"].as_str() else { continue };
                self.tally.found("saved messages", 1);
                let done = sqlx::query("insert into saved (account, message, space, channel, at) select $1, m.id, c.space, c.id, $3 from messages m join channels c on c.id = m.channel where m.id = $2 and not m.deleted on conflict do nothing")
                    .bind(me).bind(uuid(event)).bind(one["savedAt"].as_i64().unwrap_or_default()).execute(&mut *self.db).await?;
                if done.rows_affected() == 0 {
                    self.tally.left("saved messages", "of messages that aren't here");
                }
            }
            for one in person.kept["xyz.nekous.reminders"]["items"].as_array().into_iter().flatten() {
                let Some(event) = one["eventId"].as_str() else { continue };
                self.tally.found("reminders", 1);
                let done = sqlx::query("insert into reminders (account, message, space, channel, at) select $1, m.id, c.space, c.id, $3 from messages m join channels c on c.id = m.channel where m.id = $2 and not m.deleted on conflict do nothing")
                    .bind(me).bind(uuid(event)).bind(one["remindAt"].as_f64().unwrap_or_default() as i64).execute(&mut *self.db).await?;
                if done.rows_affected() == 0 {
                    self.tally.left("reminders", "of messages that aren't here");
                }
            }
        }
        Ok(())
    }

    /// What they want to be told of: each Space and channel they chose for, their keywords, the switches for posts, and the
    /// posts they have muted.
    async fn hearing(&mut self) -> Result<()> {
        let world = self.world;
        for (name, person) in &world.people {
            let Some(me) = self.local(name) else { continue };
            let chosen = &person.kept["xyz.nekous.notification_settings"];
            let levels = |what: &str| chosen[what].as_object().into_iter().flatten().filter_map(|(room, level)| Some((room, Level::from_name(level.as_str()?)?))).collect::<Vec<_>>();
            for (room, level) in levels("spaces") {
                if let Some(space) = self.spaces.get(room) {
                    sqlx::query("insert into space_levels (space, account, level) select space, account, $3 from members where space = $1 and account = $2 on conflict do nothing").bind(space.0).bind(me).bind(level.name()).execute(&mut *self.db).await?;
                }
            }
            for (room, level) in levels("rooms") {
                sqlx::query("insert into channel_levels (channel, account, space, level) select c.id, m.account, c.space, $3 from channels c join members m on m.space = c.space where c.id = $1 and m.account = $2 on conflict do nothing").bind(uuid(room)).bind(me).bind(level.name()).execute(&mut *self.db).await?;
            }
            let (rules, posts) = (&person.kept[RULES]["global"], &person.kept["xyz.nekous.post_notifications"]);
            let on = |rule: &&Value| rule["enabled"] != false && rule["default"] != true;
            let mut words: Vec<String> = Vec::new();
            for rule in rules["content"].as_array().into_iter().flatten().filter(on) {
                let word = text_of(rule, "pattern").split_whitespace().collect::<Vec<_>>().join(" ");
                let fine = word.chars().any(|c| !matches!(c, '*' | '?' | ' ')) && word.chars().count() <= MAX_KEYWORD && !word.chars().any(char::is_control);
                if fine && words.len() < MAX_KEYWORDS && !words.iter().any(|other| other.to_lowercase() == word.to_lowercase()) {
                    words.push(word);
                }
            }
            self.tally.found("keywords", words.len());
            if !words.is_empty() || posts["likes"] == false || posts["comments"] == false {
                sqlx::query("insert into hearing (account, likes, comments, words) values ($1, $2, $3, $4)").bind(me).bind(posts["likes"] != false).bind(posts["comments"] != false).bind(words).execute(&mut *self.db).await?;
            }
            for rule in rules["override"].as_array().into_iter().flatten().filter(on) {
                if let Some(post) = text_of(rule, "rule_id").strip_prefix("xyz.nekous.mute_post.") {
                    sqlx::query("insert into post_mutes (account, post) select $1, id from posts where id = $2 on conflict do nothing").bind(me).bind(uuid(post)).execute(&mut *self.db).await?;
                }
            }
        }
        Ok(())
    }

    async fn pair(&mut self, how: &'static str, one: Uuid, other: Uuid) -> Result<()> {
        sqlx::query(how).bind(one).bind(other).execute(&mut *self.db).await?;
        Ok(())
    }

    fn picture(&self, address: &Value) -> Option<File> {
        address.as_str().and_then(|address| self.file(address)).filter(|file| shows(&file.kind) == Shows::Picture)
    }

    async fn profiles(&mut self) -> Result<()> {
        let world = self.world;
        for (name, person) in &world.people {
            let Some(me) = self.local(name) else { continue };
            let profile = &person.profile;
            let (avatar, banner) = (self.picture(&profile["avatar_url"]), self.picture(&profile["xyz.nekous.banner_url"]));
            let color = Some(text_of(profile, "xyz.nekous.name_color").to_lowercase()).filter(|color| is_color(color)).unwrap_or_default();
            let (mut page, mut style) = (Page::default(), None);
            // The newest room of theirs with a page, if there is more than one.
            let own = world.rooms.values().filter(|room| room.feed() == Some(name) && text(room.set("xyz.nekous.feed"), &["spaceId"]).is_empty());
            let mut last = None;
            for room in own {
                last = Some(room);
                let old = room.set("xyz.nekous.profile_page");
                if old["version"].is_number() {
                    (page, style) = (self.page(old, room), self.style(&old["style"]));
                    self.links(me, old, room, &page).await?;
                }
                let artist = page.0.iter().any(|block| matches!(block, PageBlock::Commissions { .. }));
                for event in room.settings().filter(|event| event.kind.starts_with("xyz.nekous.") && !(artist && event.kind.starts_with("xyz.nekous.commission_")) && !matches!(event.kind.as_str(), "xyz.nekous.feed" | "xyz.nekous.public_web" | "xyz.nekous.video" | "xyz.nekous.channel_type") && event.content.as_object().is_some_and(|content| !content.is_empty())) {
                    self.later(me, &format!("{} {}", event.kind, event.key.as_deref().unwrap_or_default()), &event.content).await?;
                }
                let notes = room.history.iter().filter(|event| event.key.is_none() && !event.gone && matches!(event.kind.as_str(), "xyz.nekous.guestbook" | "xyz.nekous.commission_consent"));
                for event in notes {
                    if let (true, Some(by), Some(slot)) = (artist && event.kind == "xyz.nekous.commission_consent", self.local(&event.by), event.content["slot_id"].as_str()) {
                        // The latest word on each counts.
                        let how = if event.content["agree"] == true { "insert into commission_agreed (account, job, client, title) values ($1, $2, $3, $4) on conflict (account, job, client) do update set title = $4" } else { "delete from commission_agreed where account = $1 and job = $2 and client = $3 and title = $4" };
                        sqlx::query(how).bind(me).bind(commission_id(room, slot).0).bind(by).bind(crate::embed::html::line(text_of(&event.content, "title"), MAX_LINE_LENGTH)).execute(&mut *self.db).await?;
                        continue;
                    }
                    let said = say::cut(text_of(&event.content, "body"), MAX_SIGNATURE);
                    if let Some(by) = self.local(&event.by).filter(|_| event.kind == "xyz.nekous.guestbook" && !said.is_empty()) {
                        sqlx::query("insert into guestbook (id, account, by, text, at) values ($1, $2, $3, $4, $5)").bind(uuid(&event.id)).bind(me).bind(by).bind(said).bind(event.at).execute(&mut *self.db).await?;
                        continue;
                    }
                    let about = event.content.clone();
                    self.later(me, &event.kind, &serde_json::json!({ "id": event.id, "by": self.full(&event.by), "at": event.at, "content": about })).await?;
                }
            }
            let brought = !page.0.is_empty() || style.is_some();
            sqlx::query("insert into profiles (account, display, bio, color, avatar, banner, page, style, brought) values ($1, $2, $3, $4, $5, $6, $7, $8, $9)")
                .bind(me).bind(crate::embed::html::line(text_of(profile, "displayname"), MAX_DISPLAY)).bind(say::cut(text_of(profile, "xyz.nekous.bio"), MAX_BIO)).bind(color)
                .bind(avatar.as_ref().map(File::hash)).bind(banner.as_ref().map(encode)).bind((!page.0.is_empty()).then(|| encode(&page))).bind(style.as_ref().map(encode)).bind(brought).execute(&mut *self.db).await?;
            let typing = crate::embed::html::line(text_of(profile, "xyz.nekous.typing_verb"), MAX_TYPING);
            let status = crate::embed::html::line(&person.status, MAX_STATUS);
            self.tally.found("status texts", usize::from(!status.is_empty()));
            if !typing.is_empty() || !status.is_empty() {
                sqlx::query("insert into statuses (account, state, text, typing, receipts) values ($1, 'online', $2, $3, true)").bind(me).bind(status).bind(typing).execute(&mut *self.db).await?;
            }
            let shown = pages::files_of(avatar.as_ref().map(File::hash), banner.as_ref(), &page, style.as_ref());
            pages::keep_files(&mut *self.db, me, &shown).await?;
            // What they were still building, unless it is what everyone sees.
            let draft = &person.kept[DRAFT];
            if draft["page"].is_object() {
                self.tally.found("page drafts", 1);
            }
            if let Some(room) = last.filter(|_| draft["page"]["version"].is_number()) {
                let draft = PageDraft { page: self.page(&draft["page"], room), style: self.style(&draft["page"]["style"]).map(Box::new), at: draft["updated_ts"].as_i64().unwrap_or(0).max(0), files: Addresses::default() };
                if draft.page != page || draft.style.as_deref() != style.as_ref() {
                    drafts::keep(self.app, &mut *self.db, Id(me), &draft).await?;
                } else {
                    self.tally.left("page drafts", "the same as the page everyone sees");
                }
            } else if draft["page"].is_object() {
                self.tally.left("page drafts", "of someone without a page, or made by another app");
            }
        }
        Ok(())
    }

    /// Notes what the links to one thing on this page lead to: a song by its record and its number in it, a picture by
    /// its album, and a kind of commission by what it was called inside.
    async fn links(&mut self, me: Uuid, old: &Value, room: &Room, page: &Page) -> Result<()> {
        let there: HashSet<&str> = page.files().map(File::hash).collect();
        let mut all_of: Vec<(String, String)> = Vec::new();
        for block in all(old, "blocks") {
            let (what, albums, things) = match text_of(block, "type") {
                "music" => ("music", "tracks", "tracks"),
                "gallery" | "art" => ("art", "pieces", "images"),
                _ => continue,
            };
            // Before there were albums, there was one that they called this.
            let whole = serde_json::json!([{ "id": "a0", albums: block[things] }]);
            let albums_of = if block["albums"].is_array() { all(block, "albums") } else { whole.as_array().map(Vec::as_slice).unwrap_or_default() };
            for (at, album) in albums_of.iter().enumerate() {
                let name = album["id"].as_str().filter(|id| is_old_key(id)).map_or(format!("a{at}"), str::to_owned);
                let keys: Vec<Option<String>> = all(album, albums).iter().map(|one| {
                    let hash = self.files.get(one["url"].as_str()?)?.hash();
                    there.contains(hash).then(|| format!("{what}/{}", hash.chars().take(16).collect::<String>()))
                }).collect();
                // A whole album by one of its pictures that visitors see too, if it has any.
                let covered = |at: &usize| all(album, albums)[*at]["rating"] == "mature";
                let first = (0..keys.len()).filter(|at| keys[*at].is_some()).min_by_key(covered).and_then(|at| keys[at].as_deref());
                all_of.extend(first.map(|first| (format!("{what}/{name}"), first.replacen(what, &format!("{what}-album"), 1))));
                all_of.extend(keys.into_iter().enumerate().filter_map(|(at, key)| Some((format!("{what}/{name}/{}", at + 1), key?))));
            }
        }
        let offers: Vec<&str> = page.0.iter().flat_map(|block| if let PageBlock::Commissions { offers, .. } = block { offers.as_slice() } else { &[] }).map(|offer| offer.name.as_str()).collect();
        for one in all(room.set("xyz.nekous.commission_prices"), "types") {
            let name = crate::embed::html::line(&say::cut(text_of(one, "name"), MAX_OFFER), MAX_OFFER);
            if let (Some(key), true) = (one["id"].as_str().filter(|id| is_old_key(id)), offers.contains(&name.as_str())) {
                all_of.push((format!("commissions/{key}"), format!("commissions/{}", utf8_percent_encode(&name, NON_ALPHANUMERIC))));
            }
        }
        for (what, leads) in all_of {
            self.link(me, &what, &format!("/u/{}/{leads}", self.called(me))).await?;
        }
        Ok(())
    }

    async fn link(&mut self, me: Uuid, what: &str, leads: &str) -> Result<()> {
        sqlx::query("insert into old_links (account, what, leads) values ($1, $2, $3) on conflict do nothing").bind(me).bind(what).bind(leads).execute(&mut *self.db).await?;
        Ok(())
    }

    /// What someone is called here, without the server.
    fn called(&self, account: Uuid) -> String {
        self.people.values().find(|(id, _)| id.0 == account).map(|(_, name)| name.trim_start_matches('@').split(':').next().unwrap_or_default().to_owned()).unwrap_or_default()
    }

    /// What was reported to the moderators of a Space, and what they did about it.
    async fn reports(&mut self) -> Result<()> {
        const WHAT: &str = "reports";
        let world = self.world;
        for list in world.rooms.values().filter(|room| room.is_reports()) {
            let of = world.rooms.values().find(|room| room.is_space() && room.set("xyz.nekous.moderation")["review_room"] == list.id.as_str());
            let space = of.and_then(|room| self.spaces.get(&room.id)).copied();
            let space_name: Option<String> = match space {
                Some(space) => sqlx::query_scalar("select name from spaces where id = $1").bind(space.0).fetch_optional(&mut *self.db).await?,
                None => None,
            };
            // Only what moderators put in there was shown.
            let counts = |event: &Event| !event.gone && list.level(&event.by) >= MODERATOR;
            // The last word on each counts.
            let mut done: HashMap<&str, (Outcome, &Event)> = HashMap::new();
            for event in list.history.iter().filter(|event| event.kind == "xyz.nekous.report_resolution" && counts(event)) {
                let outcome = Outcome::from_name(text_of(&event.content, "action"));
                if let Some(report) = event.about("m.reference").filter(|_| outcome != Outcome::Unknown) {
                    done.insert(report, (outcome, event));
                }
            }
            let mut seen = HashSet::new();
            for event in list.history.iter().filter(|event| event.kind == "xyz.nekous.report" && !event.gone) {
                self.tally.found(WHAT, 1);
                let said = &event.content;
                let (Some(space), Some(space_name)) = (space, &space_name) else {
                    self.tally.left(WHAT, if of.is_some() { "of Spaces that aren't here" } else { "in a list that no Space has any more" });
                    continue;
                };
                if !counts(event) {
                    self.tally.left(WHAT, "put there by someone who is no moderator");
                    continue;
                }
                // Each moderator's app could file the same one.
                if !seen.insert(text_of(said, "report_id")) {
                    self.tally.left(WHAT, "there twice");
                    continue;
                }
                let from = said["reporter"].as_str().unwrap_or(&event.by);
                let Some(by) = self.local(from) else {
                    self.tally.left(WHAT, self.missing(from));
                    continue;
                };
                let (room, about) = (text_of(said, "room_id"), text_of(said, "event_id"));
                let feed = world.rooms.get(room).filter(|room| room.feed().is_some());
                // A video is known by the first version of it.
                let post = |event: &str| feed.and_then(|room| {
                    let video = room.all("xyz.nekous.video").into_iter().find(|video| video.id == event || video.content["anchor"] == event)?;
                    Some(video_id(room, video.key.as_deref().unwrap_or_default()))
                }).unwrap_or_else(|| id(event));
                let whose = || feed.and_then(|room| self.spaces.get(text(room.set("xyz.nekous.feed"), &["spaceId"]))).map_or("everyone", |_| space_name);
                let (about, place) = match text_of(said, "content_kind") {
                    "comment" => (Reported::Comment { post: post(text_of(said, "post_id")), comment: id(about) }, format!("a comment · {}", whose())),
                    kind if kind == "post" || feed.is_some() => (Reported::Post { post: post(about) }, format!("a post · {}", whose())),
                    _ => {
                        let channel: Option<String> = sqlx::query_scalar("select name from channels where id = $1").bind(uuid(room)).fetch_optional(&mut *self.db).await?;
                        let channel = channel.map_or_else(|| "a channel that isn't here".into(), |name| format!("#{name}"));
                        (Reported::Message { space, channel: id(room), message: id(about) }, format!("{channel} · {space_name}"))
                    }
                };
                let who = text_of(said, "reported_user");
                let author = Account { id: self.local(who).map_or_else(|| id(who), Id), name: self.full(who) };
                let reason = text_of(said, "reason");
                let reason = if said["automod"].is_object() { format!("Found by the list of blocked words: {reason}") } else { reason.to_owned() };
                let at = said["reported_at"].as_i64().filter(|at| *at > 0 && *at <= event.at).unwrap_or(event.at);
                let done = done.get(event.id.as_str());
                // It can be here without its Space, if that was deleted here.
                sqlx::query("delete from reports where id = $1").bind(uuid(&event.id)).execute(&mut *self.db).await?;
                let new = sqlx::query("insert into reports (id, space, at, by, about, author, author_name, place, text, reason, done_by, done_at, outcome) values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) on conflict do nothing")
                    .bind(uuid(&event.id)).bind(space.0).bind(at).bind(by).bind(encode(&about)).bind(author.id.0).bind(author.name).bind(place).bind(say::cut(text_of(said, "excerpt"), 501)).bind(say::cut(&reason, MAX_REASON))
                    .bind(done.map(|(_, event)| self.full(&event.by))).bind(done.map(|(_, event)| event.at)).bind(done.map(|(outcome, _)| outcome.name())).execute(&mut *self.db).await?;
                if new.rows_affected() == 0 {
                    self.tally.left(WHAT, "there twice");
                }
            }
        }
        Ok(())
    }

    /// The post on top of a profile, once posts are there.
    async fn pinned_posts(&mut self) -> Result<()> {
        for (name, person) in &self.world.people {
            let (Some(me), event) = (self.local(name), text_of(&person.profile["xyz.nekous.pinned_post"], "event_id")) else { continue };
            if !event.is_empty() {
                sqlx::query("update profiles set pinned = p.id from posts p where profiles.account = $1 and p.id = $2 and p.account = $1").bind(me).bind(uuid(event)).execute(&mut *self.db).await?;
            }
        }
        Ok(())
    }

    /// Whose page people see who aren't signed in: those who switched theirs on, unless an admin said otherwise.
    async fn pages(&mut self, kept: &Kept) -> Result<()> {
        let world = self.world;
        for name in world.people.keys() {
            let Some(me) = self.local(name) else { continue };
            let on = !kept.off.contains(name) && world.rooms.values().any(|room| room.feed() == Some(name) && room.set("xyz.nekous.public_web")["enabled"] == true);
            // Whoever had it from the last import and switched it off here has it off for good. An older import didn't
            // note whether it was on, and then one that is off stays so.
            let off: bool = sqlx::query_scalar("update old_people o set page_off = (o.page_off or coalesce(o.page_on, true)) and not a.public_page from accounts a where a.id = o.account and a.id = $1 returning o.page_off").bind(me).fetch_one(&mut *self.db).await?;
            if on && off {
                tracing::info!("the page of {name} stays off for people who aren't signed in, as it was here");
            }
            sqlx::query("with last as (update old_people set page_on = $2 where account = $1) update accounts set public_page = $2 where id = $1").bind(me).bind(on && !off).execute(&mut *self.db).await?;
        }
        for name in &kept.hidden {
            if let Some(them) = self.local(name) {
                sqlx::query("update accounts set public_hidden = true where id = $1").bind(them).execute(&mut *self.db).await?;
            }
        }
        Ok(())
    }

    /// How a page looked, or `None` if that was how the old app looked itself.
    fn style(&self, old: &Value) -> Option<PageStyle> {
        // What a page had that said nothing else.
        let was = PageStyle {
            back: "#0d0a13".into(), text: "#f4effa".into(), accent: "#ffb547".into(), link: "#ffcb7a".into(), block: "#1a1524".into(), line: "#2b2439".into(),
            background: Background::Plain, heading: Font::Display, body: Font::Figtree, corners: 12, border: Border::Solid, solid: 90, effect: Effect::None,
        };
        let color = |value: &Value, fallback: &str| value.as_str().map(str::to_lowercase).filter(|color| is_color(color)).unwrap_or_else(|| fallback.into());
        let whole = |value: &Value, fallback: u8, from: u8, to: u8| value.as_f64().map_or(fallback, |number| number.round().clamp(from.into(), to.into()) as u8);
        let (colors, back) = (&old["colors"], &old["background"]);
        let background = match text_of(back, "kind") {
            "gradient" if [&back["from"], &back["to"]].into_iter().all(|end| end.as_str().is_some_and(is_color)) => Background::Blend {
                from: color(&back["from"], ""), to: color(&back["to"], ""), turn: back["angle"].as_f64().map_or(180, |turn| turn.round().clamp(0., 359.) as u16),
            },
            "image" => self.picture(&back["url"]).map_or(Background::Plain, |file| Background::Picture { file, fit: if back["fit"] == "tile" { Fit::Tile } else { Fit::Fill } }),
            _ => Background::Plain,
        };
        // It was a part of one before it was in hundredths.
        let solid = old["blockOpacity"].as_f64().map_or(was.solid, |part| (if part > 1. { part } else { part * 100. }).round().clamp(30., 100.) as u8);
        let style = PageStyle {
            back: color(&colors["bg"], &was.back), text: color(&colors["text"], &was.text), accent: color(&colors["accent"], &was.accent), link: color(&colors["link"], &was.link),
            block: color(&colors["block"], &was.block), line: color(&old["borderColor"], &was.line), background,
            heading: choice(&old["fonts"]["heading"], was.heading), body: choice(&old["fonts"]["body"], was.body),
            corners: whole(&old["corners"], was.corners, 0, 32), border: choice(&old["border"], was.border), solid, effect: choice(&old["effect"], was.effect),
        };
        (style != was).then_some(style)
    }

    /// The parts of a page that there are here. The others wait in `old_data`.
    fn page(&self, old: &Value, room: &Room) -> Page {
        let mut page = Page::default();
        for block in old["blocks"].as_array().into_iter().flatten() {
            let Some(block) = self.block(block, room) else { continue };
            // One that would be too much is left out, and what fits after it still comes.
            page.0.push(block);
            if pages::check(&mut page).is_err() {
                page.0.pop();
            }
        }
        page
    }

    fn block(&self, block: &Value, room: &Room) -> Option<PageBlock> {
        let line = |value: &Value, key: &str, most: usize| crate::embed::html::line(&say::cut(text_of(value, key), most), most);
        let (kind, title) = (text_of(block, "type"), line(block, "title", MAX_LINE_LENGTH));
        let side = match (text_of(block, "side"), kind) {
            ("left", _) => Side::Left,
            ("right", _) | (_, "gallery" | "art" | "music" | "friends" | "guestbook" | "videos" | "commissions") => Side::Right,
            _ => Side::Left,
        };
        Some(match kind {
            "text" => PageBlock::Text { title, side, text: say::cut(&self.said(&serde_json::json!({ "body": block["body"], "formatted_body": block["formatted"] })), MAX_PAGE_TEXT) },
            "links" => {
                let links = all(block, "items").iter().map(|link| PageLink {
                    title: line(link, "label", MAX_LINE_LENGTH), url: text_of(link, "url").into(), color: Some(text_of(link, "color").to_lowercase()).filter(|color| is_color(color)).unwrap_or_default(), emote: self.picture(&link["emote"]),
                }).filter(|link| is_page_link(&link.url)).collect();
                PageBlock::Links { title, side, links }
            }
            "image" => PageBlock::Picture { side, file: self.picture(&block["url"])?, caption: line(block, "caption", MAX_CAPTION), link: Some(text_of(block, "link")).filter(|link| is_page_link(link)).unwrap_or_default().into() },
            "gallery" | "art" => {
                let piece = |piece: &Value, about: &str, mature: bool| Some(Piece {
                    file: self.picture(&piece["url"])?, title: line(piece, "title", MAX_LINE_LENGTH), about: line(piece, about, MAX_CAPTION),
                    tags: all(piece, "tags").iter().filter_map(Value::as_str).map(|tag| say::cut(tag.trim_start_matches('#'), 24)).take(MAX_TAGS).collect(), mature,
                });
                let rated = kind == "art" || block["ratings"] == true;
                let mut albums: Vec<Album> = all(block, "albums").iter().map(|album| Album {
                    title: line(album, "title", MAX_LINE_LENGTH), about: line(album, "description", MAX_CAPTION),
                    pieces: all(album, "pieces").iter().filter_map(|one| piece(one, "description", rated && one["rating"] == "mature")).collect(),
                }).collect();
                // Before there were albums.
                albums.push(Album { pieces: all(block, "images").iter().filter_map(|one| piece(one, "caption", false)).collect(), ..Album::default() });
                albums.retain(|album| !album.pieces.is_empty());
                PageBlock::Gallery { title, side, albums }
            }
            "song" => PageBlock::Song { title, side, url: text_of(block, "url").into(), player: crate::embed::player_of(text_of(block, "url")) },
            "music" => {
                let tracks = |album: &Value| all(album, "tracks").iter().filter_map(|track| Some(Track {
                    file: track["url"].as_str().and_then(|address| self.file(address)).map(File::as_sound).filter(|file| shows(&file.kind) == Shows::Audio)?,
                    title: line(track, "title", MAX_LINE_LENGTH), artist: line(track, "artist", MAX_LINE_LENGTH), seconds: track["duration"].as_f64().map_or(0, |seconds| seconds.clamp(0., 86_400.) as u32),
                })).collect::<Vec<_>>();
                let mut records: Vec<Record> = all(block, "albums").iter().map(|album| Record {
                    title: line(album, "title", MAX_LINE_LENGTH), year: album["year"].as_u64().filter(|year| (1000..=2200).contains(year)).map(|year| year as u16),
                    about: line(album, "description", MAX_CAPTION), cover: self.picture(&album["cover"]), tracks: tracks(album),
                }).collect();
                records.push(Record { tracks: tracks(block), ..Record::default() });
                records.retain(|record| !record.tracks.is_empty());
                PageBlock::Music { title, side, records }
            }
            "friends" => {
                let people: Vec<Person> = all(block, "users").iter().filter_map(|who| self.local(who.as_str()?)).take(MAX_FRIENDS)
                    .map(|account| Person { account: Id(account), name: String::new(), display: String::new(), avatar: None, color: None }).collect();
                if people.is_empty() {
                    return None;
                }
                PageBlock::Friends { title, side, people }
            }
            "spaces" => {
                let spaces: Vec<PageSpace> = all(block, "spaces").iter().filter_map(|space| Some(PageSpace { space: *self.spaces.get(text_of(space, "roomId"))?, name: line(space, "name", MAX_LINE_LENGTH), server: None })).take(MAX_PAGE_SPACES).collect();
                if spaces.is_empty() {
                    return None;
                }
                PageBlock::Spaces { title, side, spaces }
            }
            "guestbook" => PageBlock::Guestbook {
                title, side, followed: block["who"] == "following", wait: block["slowmode"].as_f64().map_or(0, |wait| wait.clamp(0., MAX_WAIT.into()) as u32),
                words: all(block, "blockedWords").iter().filter_map(Value::as_str).map(|word| say::cut(word, MAX_WORD)).filter(|word| !word.is_empty()).take(MAX_WORDS).collect(),
            },
            "videos" => {
                // Those that are gone stay out.
                let there = room.all("xyz.nekous.video").into_iter().filter(|event| event.content["url"].is_string()).filter_map(|event| event.key.as_deref()).collect::<HashSet<_>>();
                let lists: Vec<VideoList> = all(block, "playlists").iter().map(|list| VideoList {
                    title: line(list, "title", MAX_LINE_LENGTH),
                    posts: all(list, "videoIds").iter().filter_map(Value::as_str).filter(|key| there.contains(key)).map(|key| video_id(room, key)).collect(),
                }).filter(|list| !list.posts.is_empty()).collect();
                if lists.is_empty() {
                    return None;
                }
                PageBlock::Videos { title, side, lists }
            }
            "commissions" => {
                let (status, prices, queue) = (room.set("xyz.nekous.commission_status"), room.set("xyz.nekous.commission_prices"), room.set("xyz.nekous.commission_queue"));
                let mut stages: Vec<String> = all(queue, "stages").iter().filter_map(Value::as_str).map(|stage| crate::embed::html::line(stage, MAX_STAGE)).filter(|stage| !stage.is_empty()).take(MAX_STAGES).collect();
                if stages.is_empty() {
                    stages = ["Waiting", "Sketch", "Colour", "Done"].map(str::to_owned).to_vec();
                }
                let count = |value: &Value| value.as_f64().map_or(0, |count| count.round().clamp(0., MAX_PLACES.into()) as u8);
                let offers = all(prices, "types").iter().map(|one| {
                    let places = count(&one["slots"]["total"]);
                    Offer { name: line(one, "name", MAX_OFFER), price: line(one, "price", MAX_PRICE), about: line(one, "description", MAX_OFFER_ABOUT), example: self.picture(&one["example"]), places, free: count(&one["slots"]["open"]).min(places) }
                }).filter(|offer| !offer.name.is_empty() && !offer.price.is_empty()).take(MAX_OFFERS).collect();
                let mut seen = HashSet::new();
                let jobs = all(queue, "slots").iter().filter_map(|slot| Some(Commission {
                    id: commission_id(room, slot["id"].as_str().filter(|id| seen.insert(*id))?), title: Some(line(slot, "title", MAX_LINE_LENGTH)).filter(|title| !title.is_empty())?,
                    stage: count(&slot["stage"]).min(stages.len() as u8 - 1), agreed: false,
                    client: slot["client"].as_str().and_then(|who| self.local(who)).map(|account| Person { account: Id(account), name: String::new(), display: String::new(), avatar: None, color: None }),
                })).take(MAX_JOBS).collect();
                let taking = match text_of(status, "status") { "open" => Taking::Open, "waitlist" => Taking::Waitlist, _ => Taking::Closed };
                PageBlock::Commissions { title, side, taking, note: line(status, "note", MAX_CAPTION), offers, stages, jobs }
            }
            "divider" => {
                let emote = self.picture(&block["emote"]).filter(|_| block["style"] == "emote");
                PageBlock::Divider { side, stroke: if emote.is_some() { Stroke::Emotes } else if block["style"] == "dots" { Stroke::Dots } else { Stroke::Line }, emote }
            }
            _ => return None,
        })
    }

    // ---- Posts ----

    async fn posts(&mut self, views: &HashMap<String, i64>, thumbnail: media::Ready) -> Result<()> {
        let world = self.world;
        let mut all: Vec<Post> = Vec::new();
        // What each event is a post of, since comments and likes hang on the first version of a video.
        let mut known: HashMap<String, usize> = HashMap::new();
        let feeds: Vec<(&Room, &str)> = world.rooms.values().filter_map(|room| Some((room, room.feed()?))).filter(|(_, owner)| world.people.contains_key(*owner)).collect();
        for (room, owner) in &feeds {
            let Some(me) = self.local(owner) else { continue };
            let there = text(room.set("xyz.nekous.feed"), &["spaceId"]);
            let to = if there.is_empty() { Some(Audience::Public) } else { self.spaces.get(there).map(|space| Audience::Space(*space)) };
            // Of a public Space everyone saw them, apart from those that were written while it wasn't.
            let open = world.rooms.get(there).filter(|space| space.public && open_since(space).is_some()).and_then(|_| open_since(room));
            for said in latest(&room.history).into_iter().filter(|said| said.event.kind == POST && said.event.by == **owner) {
                self.tally.found("posts", 1);
                let Some(to) = to else {
                    self.tally.left("posts", "in Spaces of other servers");
                    continue;
                };
                let copy = &said.content["xyz.nekous.repost_of"];
                let mut post = self.post(said.content, id(&said.event.id), me, said.event.at, to);
                post.edited = said.edited;
                post.open = matches!(to, Audience::Space(_)) && open.is_some_and(|since| said.event.at >= since);
                if copy.is_object() {
                    post.of_comment = copy["commentOn"].is_object();
                    post.of = Some(text_of(copy, "eventId").to_owned());
                }
                known.insert(said.event.id.clone(), all.len());
                all.push(post);
            }
            for event in room.all("xyz.nekous.video").into_iter().filter(|event| event.content["url"].is_string()) {
                self.tally.found("videos", 1);
                let (video, key) = (&event.content, event.key.as_deref().unwrap_or_default());
                let Some(mut file) = video["url"].as_str().and_then(|address| self.file(address)).filter(|file| matches!(file.kind.as_str(), "video/mp4" | "video/webm")) else {
                    self.tally.left("videos", "their file is lost");
                    continue;
                };
                let side = |name: &str| video[name].as_u64().filter(|side| *side <= 16_384).unwrap_or(0) as u32;
                if file.width == 0 {
                    (file.width, file.height) = (side("w"), side("h"));
                }
                let title = Some(crate::embed::html::line(text_of(video, "title"), MAX_TITLE)).filter(|title| !title.is_empty()).unwrap_or("Video".into());
                file.name = title.clone();
                let duration = (video["duration"].as_f64().unwrap_or(0.0).round() as i64).clamp(1, i64::from(MAX_DURATION)) as i32;
                let mut post = Post::new(video_id(room, key), me, video["uploaded_at"].as_i64().filter(|at| *at > 0 && *at <= event.at).unwrap_or(event.at), if video["visibility"] == "private" { Audience::SignedIn } else { Audience::Public });
                post.text = say::cut(text_of(video, "description"), MAX_TEXT);
                post.files = vec![file];
                post.video = Some((title, duration, self.picture(&video["thumbnail"]), views.get(&format!("{owner}|{key}")).copied().unwrap_or(0).max(0)));
                if is_old_key(key) {
                    self.link(me, &format!("video/{key}"), &format!("/p/{}", post.id)).await?;
                }
                known.insert(video["anchor"].as_str().unwrap_or(&event.id).into(), all.len());
                all.push(post);
            }
        }
        for (name, person) in &world.people {
            let Some(me) = self.local(name) else { continue };
            for post in person.kept["xyz.nekous.private_posts"]["items"].as_array().into_iter().flatten() {
                self.tally.found("posts", 1);
                all.push(self.post(post, id(&format!("{name} private {}", text_of(post, "id"))), me, post["createdAt"].as_i64().unwrap_or(1), Audience::OnlyMe));
            }
        }
        // Reposts of what isn't here, or what can't be reposted, keep only what was said with them.
        let mut bare = HashSet::new();
        let mut leave = vec![false; all.len()];
        for at in 0..all.len() {
            let Some(of) = all[at].of.clone().filter(|_| !all[at].of_comment) else { continue };
            let mut original = known.get(&of).copied();
            // Reposting a repost without a word reposts what that shows.
            if let Some(there) = original.filter(|there| all[*there].is_bare()) {
                original = all[there].of.as_ref().and_then(|of| known.get(of)).copied().filter(|there| !all[*there].is_bare());
            }
            // A video for people who are signed in stays so when it is reposted, and so does what an open Space shows them.
            if all[at].to == Audience::Public && original.is_some_and(|there| all[there].to == Audience::SignedIn || all[there].open) {
                all[at].to = Audience::SignedIn;
            }
            let may = original.filter(|there| all[at].to.may_repost_open(all[*there].to, all[*there].open) && *there != at);
            all[at].original = may.map(|there| all[there].id);
            if all[at].is_bare() {
                leave[at] = match all[at].original {
                    None => {
                        self.tally.left("posts", match original {
                            Some(_) => STAYS,
                            None => GONE,
                        });
                        true
                    }
                    Some(original) => {
                        let again = !bare.insert((all[at].by, original));
                        if again {
                            self.tally.left("posts", "reposted twice");
                        }
                        again
                    }
                };
            }
        }
        // The same of comments, once it is known which posts they can be on. One on a repost of a comment comes after it.
        let comments: HashMap<String, usize> = feeds.iter().flat_map(|(room, _)| latest(&room.history)).filter(|said| said.event.kind == COMMENT && self.local(&said.event.by).is_some())
            .filter_map(|said| Some((said.event.id.clone(), *known.get(said.event.about("m.reference")?)?))).collect();
        let mut remarks: Vec<(usize, Uuid)> = Vec::new();
        let mut again: Vec<usize> = (0..all.len()).filter(|at| all[*at].of_comment).collect();
        again.sort_by_key(|at| all[*at].at);
        for at in again {
            let of = all[at].of.clone().unwrap_or_default();
            let under = comments.get(&of).copied().filter(|there| !leave[*there]);
            if all[at].to == Audience::Public && under.is_some_and(|there| all[there].to == Audience::SignedIn || all[there].open) {
                all[at].to = Audience::SignedIn;
            }
            let comment = uuid(&of);
            let why = match under {
                None => Some(GONE),
                Some(there) if !all[at].to.may_repost_open(all[there].to, all[there].open) => Some(STAYS),
                Some(_) if all[at].is_bare() && !bare.insert((all[at].by, Id(comment))) => Some("reposted twice"),
                Some(_) => None,
            };
            match why {
                None => remarks.push((at, comment)),
                Some(why) if all[at].is_bare() => {
                    self.tally.left("posts", why);
                    leave[at] = true;
                }
                Some(_) => {}
            }
        }
        let mut order: Vec<usize> = (0..all.len()).filter(|at| !leave[*at]).collect();
        order.sort_by_key(|at| all[*at].at);
        let mut n = 0;
        let blank = media::keep(self.app, &mut *self.db, &thumbnail).await?;
        for at in order {
            n = all[at].at.max(n + 1);
            self.store(&all[at], n, &blank).await?;
        }
        for post in all.iter().zip(&leave).filter(|(_, leave)| !**leave).map(|(post, _)| post) {
            if let Some(original) = post.original {
                sqlx::query("update posts set original = $2, bare = $3 where id = $1").bind(post.id.0).bind(original.0).bind(post.is_bare()).execute(&mut *self.db).await?;
            }
        }
        for (room, _) in &feeds {
            self.answers(room, &known, &all, &leave).await?;
        }
        for (at, comment) in remarks {
            sqlx::query("update posts p set of_comment = c.id, of_post = c.post, bare = $3 from comments c where p.id = $1 and c.id = $2").bind(all[at].id.0).bind(comment).bind(all[at].is_bare()).execute(&mut *self.db).await?;
            sqlx::query("update comments set reposts = reposts + 1 where id = $1").bind(comment).execute(&mut *self.db).await?;
        }
        sqlx::query("update posts p set likes = (select count(*) from post_likes where post = p.id), comments = (select count(*) from comments where post = p.id), reposts = (select count(*) from posts where original = p.id) where p.account = any($1)")
            .bind(self.people.values().map(|(id, _)| id.0).collect::<Vec<_>>()).execute(&mut *self.db).await?;
        sqlx::query("update feed_clock set last = greatest(last, (select coalesce(max(n), 0) from posts))").execute(&mut *self.db).await?;
        // None of it is new to anyone.
        sqlx::query("insert into posts_seen (space, account, n) select m.space, m.account, (select max(n) from posts where space = m.space) from members m where m.space = any($1) and exists (select from posts where space = m.space) on conflict (space, account) do update set n = excluded.n")
            .bind(self.spaces.values().map(|id| id.0).collect::<Vec<_>>()).execute(&mut *self.db).await?;
        Ok(())
    }

    fn post(&self, content: &Value, post: Id, by: Uuid, at: i64, to: Audience) -> Post {
        let mut post = Post::new(post, by, at, to);
        post.text = self.said(content);
        post.warning = crate::embed::html::line(text_of(content, "xyz.nekous.content_warning"), MAX_WARNING);
        // It was covered there, so it stays covered here.
        post.nsfw = !post.warning.is_empty() || content["xyz.nekous.sensitive"] == true;
        self.attached(content, &mut post.text, &mut post.files);
        post.emotes = say::emotes(text_of(content, "formatted_body")).into_iter().filter_map(|(_, address)| self.file(&address)).map(|file| file.hash().to_owned()).collect();
        post
    }

    /// Its pictures and videos, with a word on those that got lost.
    fn attached(&self, content: &Value, said: &mut String, files: &mut Vec<File>) {
        let all = content[FILES].as_array().or(content["attachments"].as_array());
        for (old, (file, whole)) in all.into_iter().flatten().take(purrlor_protocol::MAX_POST_FILES).map(|file| (file, self.shown(file))) {
            let people = || {
                let mut people: Vec<Tagged> = Vec::new();
                let place = |value: &Value| value.as_f64().map_or(0, |at| at.round().clamp(0., TAG_SCALE.into()) as u16);
                for tag in old["tags"].as_array().into_iter().flatten() {
                    let Some(who) = tag["user_id"].as_str().filter(|who| self.local(who).is_some()).map(|who| self.full(who)) else { continue };
                    if people.len() < MAX_TAGGED && !people.iter().any(|one| one.name == who) {
                        people.push(Tagged { name: who, x: place(&tag["x"]), y: place(&tag["y"]) });
                    }
                }
                people
            };
            files.extend(file.map(|file| if shows(&file.kind) == Shows::Picture { File { people: people(), ..file } } else { file }).filter(|file| matches!(shows(&file.kind), Shows::Picture | Shows::Video)));
            if !whole {
                *said = format!("{said}\n[a picture was lost]").trim_start().to_owned();
            }
        }
    }

    async fn store(&mut self, post: &Post, n: i64, blank: &File) -> Result<()> {
        let (name, space) = match post.to {
            Audience::Space(space) => ("space", Some(space.0)),
            Audience::OnlyMe => ("only_me", None),
            Audience::SignedIn => ("signed_in", None),
            _ => ("public", None),
        };
        let mut files = post.files.clone();
        let video = post.video.as_ref().map(|(title, duration, thumbnail, views)| (title, duration, thumbnail.clone().unwrap_or(blank.clone()), views));
        sqlx::query("insert into posts (id, account, n, at, audience, space, text, edited, files, mentions, repost, title, duration, thumbnail, views, nsfw, warning, open) values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18)")
            .bind(post.id.0).bind(post.by).bind(n).bind(post.at).bind(name).bind(space).bind(say::cut(&post.text, MAX_TEXT)).bind(post.edited).bind((!files.is_empty()).then(|| encode(&files))).bind(self.named(&post.text)).bind(post.of.is_some())
            .bind(video.as_ref().map(|video| video.0)).bind(video.as_ref().map(|video| video.1)).bind(video.as_ref().map(|video| encode(&video.2))).bind(video.as_ref().map_or(0, |video| *video.3)).bind(post.nsfw).bind(&post.warning).bind(post.open).execute(&mut *self.db).await?;
        files.extend(video.map(|video| video.2));
        let shown: BTreeSet<&str> = files.iter().map(File::hash).chain(post.emotes.iter().map(String::as_str)).collect();
        sqlx::query("insert into post_media (post, hash, embed) select $1, unnest($2::text[]), false").bind(post.id.0).bind(shown.into_iter().collect::<Vec<_>>()).execute(&mut *self.db).await?;
        Ok(())
    }

    /// The people of this server a text names.
    fn named(&self, said: &str) -> Option<Vec<u8>> {
        let mut found: Vec<String> = Vec::new();
        for mention in written::mentions(said, &[]) {
            if let Mention::Name(name) = mention {
                let full = self.app.full_name(&self.app.stored_name(&name));
                if found.len() < MAX_PEOPLE && !found.contains(&full) && self.people.values().any(|(_, name)| self.app.full_name(name) == full) {
                    found.push(full);
                }
            }
        }
        (!found.is_empty()).then(|| encode(&found))
    }

    /// Likes and comments on the posts of one feed.
    async fn answers(&mut self, room: &Room, known: &HashMap<String, usize>, all: &[Post], leave: &[bool]) -> Result<()> {
        let post = |about: Option<&str>| about.and_then(|about| known.get(about)).filter(|at| !leave[**at]).map(|at| all[*at].id.0);
        let mut last: HashMap<Uuid, i64> = HashMap::new();
        let mut made: HashSet<&str> = HashSet::new();
        for said in latest(&room.history) {
            let (event, content) = (said.event, said.content);
            match event.kind.as_str() {
                "m.reaction" => {
                    if text(&event.content, &["m.relates_to", "key"]).trim_end_matches('\u{fe0f}') != "\u{2764}" {
                        continue;
                    }
                    self.tally.found("likes", 1);
                    let Some(post) = post(event.about("m.annotation")) else {
                        self.tally.left("likes", "of posts that are gone");
                        continue;
                    };
                    let Some(by) = self.local(&event.by) else {
                        self.tally.left("likes", self.missing(&event.by));
                        continue;
                    };
                    let new = sqlx::query("insert into post_likes (post, account, at) values ($1, $2, $3) on conflict do nothing").bind(post).bind(by).bind(event.at).execute(&mut *self.db).await?;
                    if new.rows_affected() == 0 {
                        self.tally.left("likes", "made twice");
                    }
                }
                "xyz.nekous.comment_like" => {
                    self.tally.found("likes of comments", 1);
                    let Some(comment) = event.content["xyz.nekous.comment"].as_str().filter(|comment| made.contains(comment)).map(uuid) else {
                        self.tally.left("likes of comments", "of comments that are gone");
                        continue;
                    };
                    let Some(by) = self.local(&event.by) else {
                        self.tally.left("likes of comments", self.missing(&event.by));
                        continue;
                    };
                    let new = sqlx::query("insert into comment_likes (comment, account, at) values ($1, $2, $3) on conflict do nothing").bind(comment).bind(by).bind(event.at).execute(&mut *self.db).await?;
                    if new.rows_affected() == 0 {
                        self.tally.left("likes of comments", "made twice");
                    }
                    sqlx::query("update comments set likes = likes + $2 where id = $1").bind(comment).bind(new.rows_affected() as i64).execute(&mut *self.db).await?;
                }
                COMMENT => {
                    self.tally.found("comments", 1);
                    let Some(post) = post(event.about("m.reference")) else {
                        self.tally.left("comments", "under posts that are gone");
                        continue;
                    };
                    let Some(by) = self.local(&event.by) else {
                        self.tally.left("comments", self.missing(&event.by));
                        continue;
                    };
                    let (mut text, mut files) = (self.said(content), Vec::new());
                    self.attached(content, &mut text, &mut files);
                    let text = say::cut(&text, MAX_COMMENT);
                    let n = event.at.max(last.get(&post).map_or(1, |last| last + 1));
                    last.insert(post, n);
                    let reply = content["xyz.nekous.reply_to"]["event_id"].as_str().filter(|reply| made.contains(reply)).map(uuid);
                    let comment = uuid(&event.id);
                    sqlx::query("insert into comments (id, post, n, account, at, text, edited, reply, files, mentions) values ($1, $2, $3, $4, $5, $6, $7, (select id from comments where id = $8 and post = $2), $9, $10)")
                        .bind(comment).bind(post).bind(n).bind(by).bind(event.at).bind(&text).bind(said.edited).bind(reply).bind((!files.is_empty()).then(|| encode(&files))).bind(self.named(&text)).execute(&mut *self.db).await?;
                    made.insert(&event.id);
                    let emotes = say::emotes(text_of(content, "formatted_body")).into_iter().filter_map(|(_, address)| self.file(&address));
                    let shown: BTreeSet<String> = files.into_iter().chain(emotes).map(|file| file.hash().to_owned()).collect();
                    sqlx::query("insert into post_media (post, comment, hash, embed) select $1, $2, unnest($3::text[]), false").bind(post).bind(comment).bind(shown.into_iter().collect::<Vec<_>>()).execute(&mut *self.db).await?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Counts what is here now, from the tables themselves.
    async fn count(&mut self) -> Result<()> {
        const HERE: [(&str, &str); 26] = [
            ("accounts", "select count(*) from old_people"),
            ("Spaces", "select count(*) from old_spaces"),
            ("members", "select count(*) from members m join old_spaces o on o.space = m.space"),
            ("bans", "select count(*) from bans b join old_spaces o on o.space = b.space"),
            ("channels", "select count(*) from channels c join old_spaces o on o.space = c.space where c.kind <> 'category'"),
            ("emotes", "select count(*) from emotes e join old_spaces o on o.space = e.space"),
            ("emotes for everyone", "select count(*) from server_emotes e join old_people o on o.account = e.account"),
            ("badges given", "select count(*) from badge_given g join old_people o on o.account = g.account"),
            ("messages", "select count(*) from messages m join channels c on c.id = m.channel join old_spaces o on o.space = c.space where not m.deleted"),
            ("pins", "select count(*) from messages m join channels c on c.id = m.channel join old_spaces o on o.space = c.space where m.pinned"),
            ("posts", "select count(*) from posts p join old_people o on o.account = p.account where p.title is null"),
            ("videos", "select count(*) from posts p join old_people o on o.account = p.account where p.title is not null"),
            ("likes", "select count(*) from post_likes l join posts p on p.id = l.post join old_people o on o.account = p.account"),
            ("comments", "select count(*) from comments c join posts p on p.id = c.post join old_people o on o.account = p.account"),
            ("follows", "select count(*) from follows f join old_people o on o.account = f.account"),
            ("blocks", "select count(*) from blocks b join old_people o on o.account = b.account where b.brought"),
            ("reports", "select count(*) from reports r join old_spaces o on o.space = r.space"),
            ("page drafts", "select count(*) from page_drafts d join old_people o on o.account = d.account"),
            ("status texts", "select count(*) from statuses s join old_people o on o.account = s.account where s.text <> ''"),
            ("likes of comments", "select count(*) from comment_likes l join comments c on c.id = l.comment join posts p on p.id = c.post join old_people o on o.account = p.account"),
            ("webhooks", "select count(*) from webhooks w join channels c on c.id = w.channel join old_spaces o on o.space = c.space"),
            ("events", "select count(*) from calendar c join old_spaces o on o.space = c.space"),
            ("reminders", "select count(*) from reminders r join old_people o on o.account = r.account"),
            ("keywords", "select coalesce(sum(cardinality(h.words)), 0) from hearing h join old_people o on o.account = h.account"),
            ("saved messages", "select count(*) from saved s join old_people o on o.account = s.account"),
            ("files", "select count(*) from old_files where address = any($1)"),
        ];
        let wanted: Vec<&str> = self.files.keys().map(String::as_str).collect();
        for (what, how) in HERE {
            let ask = sqlx::query_scalar(how);
            let here: i64 = if what == "files" { ask.bind(&wanted) } else { ask }.fetch_one(&mut *self.db).await?;
            self.tally.0.entry(what).or_default().here = here;
        }
        // These are inside the messages.
        let marks: Vec<Vec<u8>> = sqlx::query_scalar("select marks from messages m join channels c on c.id = m.channel join old_spaces o on o.space = c.space where marks is not null").fetch_all(&mut *self.db).await?;
        let marks: Vec<Marks> = marks.iter().map(|bytes| purrlor_protocol::decode(bytes).map_err(Error::ours)).collect::<Result<_>>()?;
        self.tally.0.entry("reactions").or_default().here = marks.iter().flat_map(|marks| &marks.reactions).map(|reaction| reaction.by.len() as i64).sum();
        self.tally.0.entry("polls").or_default().here = marks.iter().filter(|marks| marks.poll.is_some()).count() as i64;
        Ok(())
    }
}

/// Why a repost without a word of its own stays behind.
const GONE: &str = "reposts of what is gone or on another server";
const STAYS: &str = "reposts of what was posted in a Space, outside of it and without a word of their own: here it stays in there";

struct Post {
    id: Id,
    by: Uuid,
    at: i64,
    to: Audience,
    text: String,
    files: Vec<File>,
    emotes: Vec<String>,
    edited: bool,
    /// The event it reposts, if it does, and the post that is here.
    of: Option<String>,
    /// That is a comment.
    of_comment: bool,
    original: Option<Id>,
    /// Title, seconds, picture and views.
    video: Option<(String, i32, Option<File>, i64)>,
    nsfw: bool,
    warning: String,
    /// Of a Space, and for people who aren't in it too.
    open: bool,
}

impl Post {
    fn new(id: Id, by: Uuid, at: i64, to: Audience) -> Self {
        Self { id, by, at, to, text: String::new(), files: vec![], emotes: vec![], edited: false, of: None, of_comment: false, original: None, video: None, nsfw: false, warning: String::new(), open: false }
    }

    /// A repost without a word.
    fn is_bare(&self) -> bool {
        self.of.is_some() && self.text.trim().is_empty() && self.files.is_empty()
    }
}

/// From when on everyone can read what is said in a room, if they can.
fn open_since(room: &Room) -> Option<i64> {
    room.all("m.room.history_visibility").into_iter().find(|event| event.key.as_deref() == Some("") && event.content["history_visibility"] == "world_readable").map(|event| event.at)
}

fn text_of<'a>(value: &'a Value, key: &str) -> &'a str {
    text(value, &[key])
}

/// What a video of a profile's room is as a post here.
fn video_id(room: &Room, key: &str) -> Id {
    id(&format!("{} video {key}", room.id))
}

/// Whether a link of the old app could name something by this.
pub fn is_old_key(key: &str) -> bool {
    (1..=16).contains(&key.len()) && key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

/// What a place in an artist's queue is here.
fn commission_id(room: &Room, slot: &str) -> Id {
    id(&format!("{} commission {slot}", room.id))
}

fn all<'v>(value: &'v Value, key: &str) -> &'v [Value] {
    value[key].as_array().map(Vec::as_slice).unwrap_or_default()
}

/// One of a fixed set by what the old app called it, which is what it is called here.
fn choice<T: serde::de::DeserializeOwned>(value: &Value, fallback: T) -> T {
    // The old app knew no more than there are here, but a page can say anything.
    match value.as_str() {
        Some(name) if !name.is_empty() => serde_json::from_value(value.clone()).unwrap_or(fallback),
        _ => fallback,
    }
}

/// What everyone in a Space may do.
fn everyone(room: &Room) -> BTreeSet<Permission> {
    let mut can: BTreeSet<Permission> = Permission::EVERYONE.iter().copied().collect();
    if room.takes("invite", 0) > 0 {
        can.remove(&Permission::InviteCreate);
    }
    if calls_all(room) <= 0 {
        can.insert(Permission::MentionEveryone);
    }
    if room.takes_to_set(EVENT) <= 0 {
        can.insert(Permission::EventManage);
    }
    can
}

/// What an event in a calendar is called here.
fn event_of(key: &str) -> Id {
    id(&format!("event {key}"))
}

/// The level that `@room` takes.
fn calls_all(room: &Room) -> i64 {
    room.set("m.room.power_levels")["notifications"]["room"].as_i64().unwrap_or(50)
}

/// What someone of this level could do beyond everyone.
fn tier(room: &Room, level: i64) -> BTreeSet<Permission> {
    use Permission::*;
    let mut can: BTreeSet<Permission> = [
        (room.takes("redact", 50), MessageDelete), (room.takes_to_set("m.room.pinned_events"), MessagePin), (room.takes("kick", 50), MemberKick), (room.takes("kick", 50), MemberTimeout), (room.takes("ban", 50), MemberBan),
        (room.takes("invite", 0), InviteCreate), (room.takes_to_set("xyz.nekous.space_news"), NewsEdit), (room.takes_to_set(EVENT), EventManage), (room.takes_to_set("m.space.child"), ChannelManage), (room.takes_to_set(EMOTES), EmoteManage),
        (room.takes_to_set("m.room.name"), SpaceManage), (room.takes_to_set("m.room.power_levels"), RoleManage), (calls_all(room), MentionEveryone),
        (MODERATOR, SlowmodeExempt), (MODERATOR, VoiceMute), (MODERATOR, VoiceMove), (MODERATOR, ReportReview), (MODERATOR, AuditRead), (ADMIN, Admin),
    ].into_iter().filter(|(takes, _)| *takes <= level).map(|(_, permission)| permission).collect();
    // Whoever can't do more than anyone has a name and a colour.
    can.retain(|permission| !everyone(room).contains(permission));
    can
}

/// What a poll asks, the poll, and the names of its options there.
fn poll(event: &Event) -> Option<(String, Poll, Vec<String>)> {
    if event.gone || !matches!(event.kind.as_str(), "m.poll.start" | "org.matrix.msc3381.poll.start") {
        return None;
    }
    let poll = ["m.poll", "m.poll.start", "org.matrix.msc3381.poll.start"].iter().map(|key| &event.content[*key]).find(|poll| poll.is_object())?;
    let said = |value: &Value| {
        let text = ["org.matrix.msc1767.text", "m.text", "body"].iter().find_map(|key| value[*key].as_str().or(value[*key][0]["body"].as_str()));
        text.unwrap_or_default().to_owned()
    };
    let asked = Some(say::cut(&said(&poll["question"]), MAX_TEXT)).filter(|asked| !asked.is_empty())?;
    let answers: Vec<(String, String)> = poll["answers"].as_array()?.iter().take(MAX_OPTIONS).filter_map(|answer| {
        let name = answer["id"].as_str().or(answer["m.id"].as_str())?;
        Some((name.to_owned(), Some(say::cut(&said(answer), MAX_OPTION)).filter(|said| !said.is_empty()).unwrap_or("?".into())))
    }).collect();
    let (names, options): (Vec<String>, Vec<String>) = answers.into_iter().unzip();
    let most = poll["max_selections"].as_u64().unwrap_or(1).clamp(1, options.len().max(1) as u64) as u32;
    let hidden = !text(poll, &["kind"]).ends_with("poll.disclosed") && poll["kind"] != "m.disclosed";
    (!options.is_empty()).then(|| (asked, Poll { options, most, hidden, ended: false, votes: vec![] }, names))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use serde_json::json;

    use super::*;

    fn event(id: &str, by: &str, at: i64, kind: &str, content: Value) -> Event {
        Event { id: id.into(), kind: kind.into(), by: by.into(), at, key: None, content, gone: false }
    }

    fn set(kind: &str, content: Value) -> Event {
        Event { key: Some(String::new()), ..event(&format!("${kind}"), "@a:b", 1, kind, content) }
    }

    #[test]
    fn only_someones_own_newest_edit_counts() {
        let edit = |id: &str, by: &str, at, said: &str| event(id, by, at, "m.room.message", json!({ "body": "* x", "m.new_content": { "body": said }, "m.relates_to": { "rel_type": "m.replace", "event_id": "$1" } }));
        let mut history = vec![event("$1", "@a:b", 1, "m.room.message", json!({ "body": "first" })), edit("$3", "@a:b", 5, "third"), edit("$2", "@a:b", 3, "second"), edit("$4", "@evil:b", 9, "never said")];
        let said = latest(&history);
        assert_eq!((said.len(), &said[0].content["body"], said[0].edited), (1, &json!("third"), true));
        history[1].gone = true;
        assert_eq!(latest(&history)[0].content["body"], "second");
        history[0].gone = true;
        assert!(latest(&history).is_empty());
    }

    #[test]
    fn levels_become_what_they_could_do() {
        let room = |levels: Value| Room::of("!r:b", vec![set("m.room.create", json!({ "room_version": "11" })), set("m.room.power_levels", levels)]);
        let plain = room(json!({}));
        let (moderator, admin) = (tier(&plain, 50), tier(&plain, 100));
        assert!(moderator.contains(&Permission::MessageDelete) && moderator.contains(&Permission::MemberBan) && !moderator.contains(&Permission::Admin));
        assert!(admin.is_superset(&moderator) && admin.contains(&Permission::Admin));
        assert!(tier(&plain, 25).is_empty() && everyone(&plain).contains(&Permission::InviteCreate) && !everyone(&plain).contains(&Permission::MentionEveryone));
        let strict = room(json!({ "ban": 100, "invite": 50, "kick": 25, "events": { "m.room.pinned_events": 25, "m.room.power_levels": 100 }, "users": { "@m:b": 50 } }));
        assert_eq!(tier(&strict, 25), BTreeSet::from([Permission::MessagePin, Permission::MemberKick, Permission::MemberTimeout]));
        let moderator = tier(&strict, 50);
        assert!(!moderator.contains(&Permission::MemberBan) && !moderator.contains(&Permission::RoleManage) && moderator.contains(&Permission::InviteCreate));
        assert!(!everyone(&strict).contains(&Permission::InviteCreate));
        // Whoever made an older room holds the level it was given; of a newer one, every level.
        assert_eq!((strict.level("@a:b"), strict.level("@m:b")), (0, 50));
        let newer = Room::of("!r", vec![set("m.room.create", json!({ "room_version": "12", "additional_creators": ["@c:b"] })), set("m.room.power_levels", json!({}))]);
        assert_eq!((newer.level("@a:b"), newer.level("@c:b"), newer.level("@d:b")), (i64::MAX, i64::MAX, 0));
    }

    #[test]
    fn two_names_that_become_one_stay_two() {
        let people = ["@felix=cat:b", "@felix_cat:b", "@Mochi:b"].map(str::to_owned);
        let named: Vec<(&str, String)> = names(&people, "b").into_iter().map(|(who, name)| (who.as_str(), name)).collect();
        assert_eq!(named, [("@felix_cat:b", "felix_cat".into()), ("@Mochi:b", "mochi".into()), ("@felix=cat:b", "felix_cat_2".into())]);
    }

    #[test]
    fn both_ways_to_write_a_poll_are_read() {
        let old = json!({ "org.matrix.msc3381.poll.start": { "question": { "org.matrix.msc1767.text": "Nap?" }, "kind": "org.matrix.msc3381.poll.disclosed", "max_selections": 9,
            "answers": [{ "id": "a", "org.matrix.msc1767.text": "Yes" }, { "id": "b", "org.matrix.msc1767.text": "" }] } });
        let (asked, poll, names) = super::poll(&event("$1", "@a:b", 1, "org.matrix.msc3381.poll.start", old)).unwrap();
        assert_eq!((asked.as_str(), poll.options, poll.most, poll.hidden, names), ("Nap?", vec!["Yes".into(), "?".into()], 2, false, vec!["a".into(), "b".into()]));
        let new = json!({ "m.poll": { "question": { "m.text": [{ "body": "Nap?" }] }, "kind": "m.undisclosed", "answers": [{ "m.id": "a", "m.text": [{ "body": "Yes" }] }] } });
        let (asked, poll, _) = super::poll(&event("$1", "@a:b", 1, "m.poll.start", new)).unwrap();
        assert_eq!((asked.as_str(), poll.options, poll.most, poll.hidden), ("Nap?", vec!["Yes".into()], 1, true));
        assert!(super::poll(&event("$1", "@a:b", 1, "m.poll.start", json!({ "m.poll": 3 }))).is_none());
    }
}
