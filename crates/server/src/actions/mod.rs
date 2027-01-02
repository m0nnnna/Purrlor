//! What people do. Each takes its log's lock first, checks, and then writes the change and its event
//! together. Doing one twice does nothing the second time and gives the same answer.
mod calendar;
mod directory;
mod channels;
mod dms;
mod emotes;
mod hooks;
mod marks;
mod members;
pub(crate) mod mentions;
mod notify;
mod nsfw;
mod old;
mod posts;
mod reports;
mod saved;
mod roles;
mod spaces;
mod stories;
mod streams;
mod voice;

pub use dms::store_keys;
pub use marks::{keep_marks, marks};
pub(crate) use streams::by_order as stream_by_order;
use std::time::Instant;

use purrlor_protocol::{Action, Change, Channel, Code, Embed, File, Id, Kind, LogId, MAX_FILES, MAX_NEWS, MAX_STATUS, MAX_TEXT, MAX_TYPING, Marks, Message, Permission, Poll, Secret, Status, Voice, decode, encode, is_hash, text};
use sqlx::{FromRow, types::Uuid};

use crate::{App, auth::sessions::Who, embed, error::{Error, Result}, log::Write, media, metrics, notify::Job, read::{self, FITS, Here}};

/// A message as it is stored.
#[derive(FromRow)]
pub struct Stored {
    pub id: Uuid,
    pub n: i64,
    pub changed: i64,
    pub at: i64,
    pub by: String,
    pub text: String,
    pub reply: Option<Uuid>,
    pub edited: bool,
    pub deleted: bool,
    pub files: Option<Vec<u8>>,
    pub embeds: Option<Vec<u8>>,
    pub mentions: Option<Vec<u8>>,
    pub secret: Option<Vec<u8>>,
    pub thread: Option<Uuid>,
    pub marks: Option<Vec<u8>>,
    pub hook: Option<Vec<u8>>,
}

pub fn list<T: serde::de::DeserializeOwned>(bytes: Option<Vec<u8>>) -> Vec<T> {
    bytes.and_then(|bytes| decode(&bytes).ok()).unwrap_or_default()
}

impl From<Stored> for Message {
    fn from(row: Stored) -> Self {
        let Stored { id, n, changed, at, by, text, reply, edited, deleted, files, embeds, mentions, secret, thread, marks, hook } = row;
        let marks = marks.and_then(|bytes| decode(&bytes).ok()).unwrap_or_default();
        Self { id: Id(id), n, changed, at, by, text, reply: reply.map(Id), thread: thread.map(Id), marks, edited, deleted, files: list(files), embeds: list(embeds), mentions: mentions.and_then(|bytes| decode(&bytes).ok()).unwrap_or_default(), secret: secret.and_then(|bytes| decode(&bytes).ok()), hook: hook.and_then(|bytes| decode(&bytes).ok()) }
    }
}

fn name(text: &str) -> Result<&str> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > 100 { Err(Code::BadRequest.into()) } else { Ok(text) }
}

/// Text that may be empty, such as a reason.
fn note(text: &str, most: usize) -> Result<&str> {
    let text = text.trim();
    if text.chars().count() > most { Err(Code::TooLarge.into()) } else { Ok(text) }
}

/// What a message says. It may say nothing if it has files.
fn message(text: &str, files: bool) -> Result<()> {
    if text.chars().count() > MAX_TEXT {
        return Err(Code::TooLarge.into());
    }
    if !files && text.trim().is_empty() { Err(Code::BadRequest.into()) } else { Ok(()) }
}

/// Does it, and says where it was written.
pub async fn act(app: &App, who: &Who, action: Action) -> Result<(LogId, i64)> {
    let (which, from) = (metrics::name(&action), Instant::now());
    let done = hurried(app, who, action).await;
    app.metrics.took("do", &which, &metrics::how(&done), from.elapsed());
    done
}

/// As often as they may.
async fn hurried(app: &App, who: &Who, action: Action) -> Result<(LogId, i64)> {
    app.buckets.take(format!("act {}", who.account), app.config.limits.actions)?;
    if let Action::MessageSend { channel, .. } = &action {
        app.buckets.take(format!("say {} {channel}", who.account), app.config.limits.messages)?;
    }
    match action {
        Action::PostCreate { .. } | Action::CommentRepost { .. } => app.buckets.take(format!("post {}", who.account), app.config.limits.posts)?,
        Action::CommentCreate { .. } | Action::GuestbookSign { .. } => app.buckets.take(format!("comment {}", who.account), app.config.limits.comments)?,
        Action::StreamSay { stream, .. } => app.buckets.take(format!("say {} {stream}", who.account), app.config.limits.messages)?,
        Action::StoryCreate { .. } => app.buckets.take(format!("story {}", who.account), app.config.limits.stories)?,
        _ => {}
    }
    unhurried(app, who, action).await
}

/// The same however often: for what the server does in someone's name.
pub(crate) async fn unhurried(app: &App, who: &Who, action: Action) -> Result<(LogId, i64)> {
    let faced = matches!(&action, Action::ProfileChange { display, avatar, color, .. } if display.is_some() || avatar.is_some() || color.is_some());
    let chose = matches!(action, Action::StatusSet { .. });
    let nicked = if let Action::MemberNick { space, .. } = action { Some(space) } else { None };
    let mut tries = 1;
    let (done, links, freed) = loop {
        match attempt(app, who, action.clone()).await {
            Err(error) if error.is_clash() && tries < 5 => tries += 1,
            done => break done?,
        }
    };
    if let Some(on) = links {
        embed::later(app, who.account, on);
    }
    if chose {
        let status = crate::here::chosen(&mut *app.db.acquire().await?, who.account).await?;
        app.here.chose(who.account, status);
        app.hub.wires().iter().filter(|wire| wire.account == who.account).for_each(|wire| wire.look_again());
    }
    if let Some(space) = nicked {
        app.notifier.renamed(&[space]);
    }
    if faced {
        app.faced(&app.stored_name(&who.name)).await;
    }
    if let Err(error) = media::sweep(app, &freed).await {
        // Done is done. The hourly tidying gets them.
        tracing::warn!("freeing files: {error:?}");
    }
    Ok(done)
}

/// All of it, or nothing.
async fn attempt(app: &App, who: &Who, action: Action) -> Result<((LogId, i64), Option<embed::On>, Vec<String>)> {
    let mut write = Write::begin(&app.db).await?;
    // What an admin decides about another server's post for this server is written into the copy.
    let here = crate::peers::for_here(write.db(), who, &action).await?;
    let (mut links, mut freed) = (None, Vec::new());
    // What it is done to, which `route` found to be here, or nowhere.
    let at = action.space().map(|space| ("select exists (select from spaces where id = $1 and home is not null)", space))
        .or_else(|| action.post().filter(|_| !here).map(|post| ("select exists (select from posts where id = $1 and home is not null)", post)));
    let done = Doing { app, who, write: &mut write, links: &mut links, freed: &mut freed }.perform(action).await?;
    // A copy of it may have come since. Nothing is ever written into one from here: asked again, it goes to its home.
    if let Some((elsewhere, id)) = at && sqlx::query_scalar(elsewhere).bind(id.0).fetch_one(write.db()).await? {
        return Err(Code::HomeOffline.into());
    }
    write.commit(app).await?;
    Ok((done, links, freed))
}

/// Something being done: who does it, and the write it goes into.
struct Doing<'a> {
    app: &'a App,
    who: &'a Who,
    write: &'a mut Write,
    /// What has links that are to be read once this is stored.
    links: &'a mut Option<embed::On>,
    /// Files that may have nothing left that shows them.
    freed: &'a mut Vec<String>,
}

type Done = Result<(LogId, i64)>;

impl Doing<'_> {
    async fn perform(&mut self, action: Action) -> Done {
        match action {
            Action::SpaceCreate { space, name } => self.space_create(space, &name).await,
            change @ Action::SpaceChange { .. } => self.space_change(change).await,
            Action::SpaceGive { space, account } => self.space_give(space, account).await,
            Action::SpaceDelete { space } => self.space_delete(space).await,
            Action::SpaceJoin { space, invite, .. } => self.space_join(space, invite).await,
            Action::SpaceLeave { space } => self.space_leave(space).await,
            Action::InviteCreate { space, invite, uses, hours } => self.invite_create(space, invite, uses, hours).await,
            Action::MemberInvite { space, invite, name } => self.member_invite(space, invite, &name).await,
            Action::InviteDrop { invite } => self.invite_drop(invite).await,
            Action::InviteDelete { space, invite } => self.invite_delete(space, invite).await,
            Action::ChannelCreate { space, channel, name, kind, parent, rules } => {
                self.channel_create(space, Channel { id: channel, name, kind, parent, position: 0, topic: String::new(), slowmode: 0, nsfw: false, no_players: false, icon: None, rules }).await
            }
            change @ Action::ChannelChange { .. } => self.channel_change(change).await,
            Action::ChannelMove { space, channel, parent, after } => self.channel_move(space, channel, parent, after).await,
            Action::ChannelRole { space, channel, role, allow, deny, clear } => self.channel_role(space, channel, role, &allow, &deny, &clear).await,
            Action::ChannelDelete { space, channel } => self.channel_delete(space, channel).await,
            Action::RoleCreate { space, role, name, color, can } => self.role_create(space, role, &name, color, can).await,
            Action::RoleChange { space, role, name, color, add, remove } => self.role_change(space, role, name, color, &add, &remove).await,
            Action::RoleOrder { space, roles } => self.role_order(space, roles).await,
            Action::RoleDelete { space, role } => self.role_delete(space, role).await,
            Action::MemberRole { space, account, role, has } => self.member_role(space, account, role, has).await,
            Action::MemberTimeout { space, account, minutes, reason } => self.member_timeout(space, account, minutes, &reason).await,
            Action::MemberKick { space, account, reason } => self.member_kick(space, account, &reason).await,
            Action::MemberBan { space, account, reason } => self.member_ban(space, account, &reason).await,
            Action::MemberUnban { space, account } => self.member_unban(space, account).await,
            Action::MemberNick { space, account, nick } => self.member_nick(space, account, &nick).await,
            Action::SpaceOpen { space, open } => self.space_open(space, open).await,
            Action::SpaceWords { space, words } => self.space_words(space, words).await,
            Action::NewsWrite { space, text, tell } => self.news_write(space, &text, tell).await,
            Action::NewsSeen { space, at } => self.news_seen(space, at).await,
            Action::SpacesOrder { spaces } => self.spaces_order(spaces).await,
            Action::DmAway { space, n } => self.dm_away(space, n).await,
            Action::PreviewsSet(previews) => self.previews_set(previews).await,
            Action::MessageReact { space, channel, message, what, on } => self.message_react(space, channel, message, what, on).await,
            Action::MessagePin { space, channel, message, pinned } => self.message_pin(space, channel, message, pinned).await,
            Action::PollVote { space, channel, message, options } => self.poll_vote(space, channel, message, options).await,
            Action::PollEnd { space, channel, message } => self.poll_end(space, channel, message).await,
            Action::EmoteShare { emote, name, media, used } => self.emote_share(emote, &name, &media, used).await,
            Action::EmoteUnshare { emote } => self.emote_unshare(emote).await,
            Action::BadgesWear { badges } => self.badges_wear(&badges).await,
            Action::BugReport { report, space, project, text, app } => self.bug_report(report, space, &project, &text, &app).await,
            Action::ReportCreate { report, about, reason, text } => self.report_create(report, about, &reason, &text).await,
            Action::ReportClose { space, report, outcome } => self.report_close(space, report, outcome).await,
            Action::NsfwMark { about, nsfw } => self.nsfw_mark(about, nsfw).await,
            Action::WebhookCreate { space, channel, webhook, name, icon, token } => self.webhook_create(space, channel, webhook, name, icon, &token).await,
            Action::WebhookChange { space, channel, webhook, name, icon } => self.webhook_change(space, channel, webhook, name, icon).await,
            Action::WebhookDelete { space, channel, webhook } => self.webhook_delete(space, channel, webhook).await,
            Action::NsfwMine { id, nsfw } => self.nsfw_mine(id, nsfw).await,
            Action::MessageSave { space, channel, message, saved } => self.message_save(space, channel, message, saved).await,
            Action::EventCreate { space, event, plan, tell } => self.event_create(space, event, *plan, tell).await,
            Action::EventChange { space, event, plan } => self.event_change(space, event, *plan).await,
            Action::EventDelete { space, event } => self.event_delete(space, event).await,
            Action::EventAnswer { space, event, coming } => self.event_answer(space, event, coming).await,
            Action::ReminderSet(reminder) => self.reminder_set(reminder).await,
            Action::ReminderDrop { message } => self.reminder_drop(message).await,
            Action::PostHide { post, hidden } => self.post_hide(post, hidden).await,
            Action::PersonBlock { account, blocked } => self.person_block(account, blocked).await,
            Action::FeedPicture { picture } => self.feed_picture(picture).await,
            Action::HearingSet { hearing } => self.hearing_set(hearing).await,
            Action::PostMute { post, muted } => self.post_mute(post, muted).await,
            Action::StatusSet { status } => self.status_set(status).await,
            Action::MessageSend { space, channel, message, text, reply, thread, poll, files, secret, nsfw } => {
                let marks = Marks { poll: poll.map(|poll| *poll), nsfw, ..Marks::default() };
                let new = Message { hook: None, id: message, n: 0, changed: 0, at: 0, by: self.who.name.clone(), text, reply, thread, marks, edited: false, deleted: false, files, mentions: Default::default(), embeds: Vec::new(), secret };
                self.message_send(space, channel, new).await
            }
            Action::MessageUnembed { space, channel, message, url } => self.message_unembed(space, channel, message, url).await,
            Action::VoiceMute { space, account, muted } => self.voice_mute(space, account, muted).await,
            Action::VoiceMove { space, account, channel } => self.voice_move(space, account, channel).await,
            Action::VoiceState { space, channel, muted, deaf, screen } => self.voice_state(space, channel, muted, deaf, screen).await,
            Action::EmoteAdd { space, emote, name, media, used } => self.emote_add(space, emote, name, media, used).await,
            Action::EmoteRename { space, emote, name, used } => self.emote_rename(space, emote, name, used).await,
            Action::EmoteDelete { space, emote } => self.emote_delete(space, emote).await,
            Action::MessageEdit { space, channel, message, text, secret } => self.message_edit(space, channel, message, text, secret).await,
            Action::MessageDelete { space, channel, message } => self.message_delete(space, channel, message).await,
            Action::Read { space, channel, n } => self.read(space, channel, n).await,
            Action::NotifyLevel { space, channel, level } => self.notify_level(space, channel, level).await,
            Action::SecuritySeen { n } => self.security_seen(n).await,
            Action::DmStart { space, channel, people } => self.dm_start(space, channel, people).await,
            Action::DmAdd { space, people } => self.dm_add(space, people).await,
            Action::KeysCreate { keys } => self.keys_create(keys).await,
            Action::KeysDevice { device, packages, last } => self.keys_device(device, packages, last).await,
            Action::KeysAsk { key } => self.keys_ask(key).await,
            Action::KeysGive { session, sealed } => self.keys_give(session, sealed).await,
            Action::KeysGot { recovered } => self.keys_got(recovered).await,
            Action::OldKeep { id, sealed, files } => self.old_keep(id, sealed, files).await,
            Action::OldDrop {} => self.old_drop().await,
            Action::PostCreate { post, audience, text, files, repost, video, nsfw, warning } => {
                let cover = posts::Cover { nsfw, warning };
                self.post_create(post, audience, (text, files, cover), repost.map_or(posts::Shown::Nothing, posts::Shown::Post), video).await
            }
            Action::CommentRepost { post, of, comment, audience, text, files, nsfw, warning } => {
                let cover = posts::Cover { nsfw, warning };
                self.post_create(post, audience, (text, files, cover), posts::Shown::Comment(of, comment), None).await
            }
            Action::PostWarning { post, text } => self.post_warning(post, &text).await,
            Action::PostEdit { post, text, video } => self.post_edit(post, text, video).await,
            Action::PostView { post } => self.post_view(post).await,
            Action::StoryCreate { story, text, file } => self.story_create(story, text, file).await,
            Action::StoryDelete { story } => self.story_delete(story).await,
            Action::StorySeen { story } => self.story_seen(story).await,
            Action::StreamSet { stream, title, cover } => self.stream_set(stream, title, cover).await,
            Action::StreamKey { key } => self.stream_key(key).await,
            Action::StreamReady {} => self.stream_ready().await,
            Action::StreamEnd { stream } => self.stream_end(stream).await,
            Action::StreamDelete { stream } => self.stream_delete(stream).await,
            Action::StreamSay { stream, line, text } => self.stream_say(stream, line, text).await,
            Action::StreamUnsay { stream, line } => self.stream_unsay(stream, line).await,
            Action::StreamMute { stream, account, minutes } => self.stream_mute(stream, account, minutes).await,
            Action::StreamUnmute { streamer, account } => self.stream_unmute(streamer, account).await,
            Action::PostAudience { post, audience } => self.post_audience(post, audience).await,
            Action::PostDelete { post } => self.post_delete(post).await,
            Action::PostUnembed { post, url } => self.post_unembed(post, url).await,
            Action::PostLike { post, liked } => self.post_like(post, liked).await,
            Action::CommentLike { post, comment, liked } => self.comment_like(post, comment, liked).await,
            Action::CommentCreate { post, comment, text, reply, files } => self.comment_create(post, comment, text, reply, files).await,
            Action::CommentEdit { post, comment, text } => self.comment_edit(post, comment, text).await,
            Action::CommentDelete { post, comment } => self.comment_delete(post, comment).await,
            Action::FollowPerson { account, following } => self.follow_person(account, following).await,
            Action::FollowSpace { space, following, .. } => self.follow_space(space, following).await,
            Action::PostPin { post, pinned } => self.post_pin(post, pinned).await,
            change @ Action::ProfileChange { .. } => self.profile_change(change).await,
            Action::GuestbookSign { account, signature, text } => self.guestbook_sign(account, signature, &text).await,
            Action::CommissionAgree { account, commission, title, agree } => self.commission_agree(account, commission, &title, agree).await,
            Action::CommissionWait { account, on } => self.commission_wait(account, on).await,
            Action::GuestbookRemove { account, signature } => self.guestbook_remove(account, signature).await,
            Action::PostsSeen { space, n } => self.posts_seen(space, n).await,
            Action::ActivitySeen { n } => self.activity_seen(n).await,
        }
    }

    /// Takes the Space's lock and finds out where they stand. Returns the log's last number too.
    async fn enter(&mut self, space: Id) -> Result<(Here, i64)> {
        let last = self.write.lock(LogId::Space(space)).await?;
        let at = self.write.at;
        Ok((Here::find(self.app, self.write.db(), self.who, space, at).await?, last))
    }

    /// Writes an event about the Space itself.
    async fn tell(&mut self, space: Id, change: Change) -> Done {
        let log = LogId::Space(space);
        let n = self.write.add(log, &self.who.name, None, |_| change).await?;
        Ok((log, n))
    }

    async fn note(&mut self, space: Id, action: &str, about: &str, detail: &str) -> Result<()> {
        self.write.note(space, &self.who.name, action, about, detail).await
    }

    /// Refuses a change that would make the Space's roles and channels too long for a frame.
    async fn still_fits(&mut self, space: Id) -> Result<()> {
        let shape = (read::roles(self.write.db(), space).await?, read::channels(&self.app.config.domain, self.write.db(), space, None).await?);
        if purrlor_protocol::encode(&shape).len() > FITS { Err(Code::TooLarge.into()) } else { Ok(()) }
    }

    async fn message_send(&mut self, space: Id, channel: Id, mut new: Message) -> Done {
        if new.files.len() > MAX_FILES {
            return Err(Code::TooLarge.into());
        }
        // Of one in a DM the server sees only that it is there.
        let fine = |poll: &Poll| new.thread.is_none() && if new.secret.is_some() { *poll == Poll::sealed() } else { poll.is_fine() && !new.text.trim().is_empty() };
        if !new.marks.poll.as_ref().is_none_or(fine) {
            return Err(Code::BadRequest.into());
        }
        message(&new.text, !new.files.is_empty() || new.secret.is_some())?;
        let log = LogId::Space(space);
        let (here, last) = self.enter(space).await?;
        let there = here.channel(self.write.db(), channel).await?;
        if let Some((there, row)) = find(self.write, new.id).await? {
            // The answer to the first one got lost. It may have been edited or deleted since.
            let same = there == channel && row.by == self.who.name && (row.text == new.text || row.edited || row.deleted);
            return if same { Ok((log, row.n)) } else { Err(Code::Conflict.into()) };
        }
        here.need(Permission::MessageSend, Some(&there))?;
        if let Some(dm) = &here.space.dm {
            if new.marks.nsfw {
                return Err(Code::BadRequest.into());
            }
            if dm.pair {
                let other: Vec<Id> = dm.people.iter().map(|person| person.id).filter(|id| *id != self.who.account).collect();
                self.on_terms(&other).await?;
            }
        }
        if there.kind == Kind::Category {
            return Err(Code::BadRequest.into());
        }
        let at = self.write.at;
        if there.slowmode > 0 && !here.can(Permission::SlowmodeExempt, Some(&there)) {
            let before: Option<i64> = sqlx::query_scalar("select max(at) from messages where channel = $1 and by = $2").bind(channel.0).bind(&self.who.name).fetch_one(self.write.db()).await?;
            let wait = before.map_or(0, |before| before + i64::from(there.slowmode) * 1000 - at);
            if wait > 0 {
                return Err(Error::wait(wait as u64));
            }
        }
        if let Some(reply) = new.reply {
            let there = find(self.write, reply).await?;
            if there.is_none_or(|(there, _)| there != channel) {
                return Err(Code::BadRequest.into());
            }
        }
        if let Some(root) = new.thread {
            let row = in_there(self.write, channel, root).await?;
            if row.deleted {
                return Err(Code::NotFound.into());
            }
            if row.thread.is_some() {
                return Err(Code::BadRequest.into());
            }
        }
        let said: Vec<&str> = std::iter::once(new.text.as_str()).chain(new.marks.poll.iter().flat_map(|poll| &poll.options).map(String::as_str)).collect();
        self.allowed(&here, Some(&there), &said).await?;
        if !new.files.is_empty() {
            here.need(Permission::MessageFiles, Some(&there))?;
            let said: Vec<(Option<Voice>, bool)> = new.files.iter_mut().map(|file| (file.voice.take(), file.spoiler)).collect();
            new.files = self.files(std::mem::take(&mut new.files)).await?.into_iter().zip(said).map(|(file, (voice, spoiler))| file.spoken(voice).covered(spoiler)).collect();
        }
        self.check_secret(&here, &new.text, new.secret.as_deref()).await?;
        if new.secret.is_some() {
            // What they are called is in the encrypted part, for those who can read it.
            new.files.iter_mut().for_each(|file| (file.name, file.spoiler) = (String::new(), false));
        }
        (new.n, new.changed, new.at) = (last + 1, last + 1, at);
        let mut found = mentions::find(self.app, self.write.db(), &here, &there, &new.text).await?;
        if here.space.dm.is_none() {
            found.also(mentions::others(self.app, self.write.db(), space, &new.by, new.reply, &new.text).await?);
        }
        let (mentions, mentioned) = found.columns();
        new.mentions = found.mentions;
        let files = (!new.files.is_empty()).then(|| encode(&new.files));
        let made = sqlx::query("insert into messages (id, channel, n, changed, at, by, text, reply, files, linked, mentions, mentioned, secret, thread, marks) values ($1, $2, $3, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14) on conflict (id) do nothing")
            .bind(new.id.0).bind(channel.0).bind(new.n).bind(at).bind(&new.by).bind(&new.text).bind(new.reply.map(|id| id.0)).bind(files).bind(text::has_link(&new.text)).bind(mentions).bind(mentioned).bind(kept(new.secret.as_deref())).bind(new.thread.map(|id| id.0)).bind(marks(&new))
            .execute(self.write.db()).await?;
        if made.rows_affected() == 0 {
            return Err(Code::Conflict.into());
        }
        for file in &new.files {
            sqlx::query("insert into message_media (message, hash, embed) values ($1, $2, false) on conflict do nothing").bind(new.id.0).bind(file.hash()).execute(self.write.db()).await?;
        }
        if !embed::wanted(&new.text, &[]).is_empty() {
            *self.links = Some(embed::On::Message { space, message: new.id });
        }
        // One that tells of an event is there to be found, and rings nobody.
        if new.marks.event.is_none() {
            self.write.jobs.push(Job::Message { space, channel, message: new.id });
        }
        let (thread, change) = (new.thread, Change::MessageNew(new));
        let n = self.write.add(log, &self.who.name, Some(channel), |_| change.clone()).await?;
        if let Some(root) = thread {
            self.in_thread(root, n, &change).await?;
        }
        Ok((log, n))
    }

    /// The files of a new message as the server knows them. Each must be one they uploaded or can see already,
    /// so that knowing a hash gets nobody anything.
    async fn files(&mut self, asked: Vec<File>) -> Result<Vec<File>> {
        let most = self.app.settings.now().upload;
        self.files_up_to(asked, most).await
    }

    /// Only the file of a video may be larger than other files, so whatever else uses one asks this.
    async fn files_up_to(&mut self, asked: Vec<File>, most: u64) -> Result<Vec<File>> {
        let mut sight = media::Sight::new(self.who.account);
        let mut files = Vec::new();
        for file in asked {
            // The hash says which it is. Which server is named beside it doesn't matter.
            if !is_hash(file.hash()) {
                return Err(Code::NotFound.into());
            }
            let mut known = sight.find(self.app, self.write.db(), file.hash()).await?.ok_or(Code::NotFound)?;
            if known.size > most {
                return Err(Code::TooLarge.into());
            }
            known.name = embed::html::line(&file.name, 200);
            if known.width == 0 && known.height == 0 && file.width <= 16_384 && file.height <= 16_384 {
                // A video seen elsewhere: what is said about its size is only ever a claim.
                (known.width, known.height) = (file.width, file.height);
            }
            files.push(known);
        }
        Ok(files)
    }

    async fn message_edit(&mut self, space: Id, channel: Id, id: Id, said: String, secret: Option<Box<Secret>>) -> Done {
        let log = LogId::Space(space);
        let (here, last) = self.enter(space).await?;
        let there = here.channel(self.write.db(), channel).await?;
        let row = in_there(self.write, channel, id).await?;
        if row.deleted {
            return Err(Code::NotFound.into());
        }
        if row.by != self.who.name {
            return Err(Code::Forbidden.into());
        }
        message(&said, row.files.is_some() || secret.is_some())?;
        if secret.is_none() && row.text == said {
            return Ok((log, row.changed));
        }
        here.need(Permission::MessageSend, Some(&there))?;
        self.check_secret(&here, &said, secret.as_deref()).await?;
        self.allowed(&here, Some(&there), &[&said]).await?;
        let unembed: Vec<String> = sqlx::query_scalar("select unembed from messages where id = $1").bind(id.0).fetch_one(self.write.db()).await?;
        let wanted = embed::wanted(&said, &unembed);
        // Embeds of links that are still there stay until they are read again.
        let mut embeds: Vec<Embed> = list(row.embeds.clone());
        embeds.retain(|embed| wanted.contains(&embed.url));
        self.freed.extend(embed::set(self.write, id, last + 1, &embeds).await?);
        // An edit changes who is mentioned, and never notifies anyone again.
        let mut found = mentions::find(self.app, self.write.db(), &here, &there, &said).await?;
        if here.space.dm.is_none() {
            found.also(mentions::others(self.app, self.write.db(), space, &row.by, row.reply.map(Id), &said).await?);
        }
        let (mentions, mentioned) = found.columns();
        let fewer = mentions::edited(self.write.db(), id, mentioned.as_deref().unwrap_or_default(), &said).await?;
        self.write.jobs.extend(fewer.into_iter().map(|account| Job::Unseen(Id(account))));
        if secret.is_none() {
            let now = self.write.at;
            sqlx::query("insert into message_versions (message, at, text) select id, coalesce(edited_at, at), text from messages where id = $1 on conflict do nothing").bind(id.0).execute(self.write.db()).await?;
            // The first one stays, and of the others the newest.
            sqlx::query("delete from message_versions v where message = $1 and at > (select min(at) from message_versions where message = $1) and (select count(*) from message_versions w where w.message = $1 and w.at > v.at) >= $2")
                .bind(id.0).bind(VERSIONS).execute(self.write.db()).await?;
            sqlx::query("update messages set edited_at = $2 where id = $1").bind(id.0).bind(now).execute(self.write.db()).await?;
        }
        sqlx::query("update messages set text = $2, edited = true, linked = $3, mentions = $4, mentioned = $5, secret = $6 where id = $1")
            .bind(id.0).bind(&said).bind(text::has_link(&said)).bind(mentions).bind(mentioned).bind(kept(secret.as_deref())).execute(self.write.db()).await?;
        if !wanted.is_empty() {
            *self.links = Some(embed::On::Message { space, message: id });
        }
        let new = Message { text: said, edited: true, changed: last + 1, embeds, mentions: found.mentions, secret, ..row.into() };
        Ok((log, self.write.add(log, &self.who.name, Some(channel), |_| Change::MessageEdited(new)).await?))
    }

    async fn message_unembed(&mut self, space: Id, channel: Id, id: Id, url: String) -> Done {
        let log = LogId::Space(space);
        let (here, last) = self.enter(space).await?;
        here.channel(self.write.db(), channel).await?;
        let row = in_there(self.write, channel, id).await?;
        if row.deleted {
            return Err(Code::NotFound.into());
        }
        if row.by != self.who.name {
            return Err(Code::Forbidden.into());
        }
        if !text::links(&row.text).contains(&url) {
            return Err(Code::BadRequest.into());
        }
        let added = sqlx::query("update messages set unembed = unembed || $2 where id = $1 and not $2 = any(unembed) and cardinality(unembed) < 100")
            .bind(id.0).bind(&url).execute(self.write.db()).await?;
        let mut embeds: Vec<Embed> = list(row.embeds);
        let had = embeds.len();
        embeds.retain(|embed| embed.url != url);
        if added.rows_affected() == 0 || embeds.len() == had {
            return Ok((log, row.changed));
        }
        self.freed.extend(embed::set(self.write, id, last + 1, &embeds).await?);
        Ok((log, self.write.add(log, &self.who.name, Some(channel), |_| Change::MessageEmbeds { id, embeds }).await?))
    }

    async fn message_delete(&mut self, space: Id, channel: Id, id: Id) -> Done {
        let log = LogId::Space(space);
        let (here, last) = self.enter(space).await?;
        let there = here.channel(self.write.db(), channel).await?;
        let row = in_there(self.write, channel, id).await?;
        let mine = row.by == self.who.name;
        if !mine {
            here.need(Permission::MessageDelete, Some(&there))?;
        }
        if row.deleted {
            return Ok((log, row.changed));
        }
        if !mine {
            self.note(space, "message.delete", &row.by, &there.name).await?;
        }
        sqlx::query("update messages set text = '', deleted = true, changed = $2, files = null, embeds = null, unembed = '{}', linked = false, mentions = null, mentioned = null, secret = null where id = $1")
            .bind(id.0).bind(last + 1).execute(self.write.db()).await?;
        sqlx::query("delete from message_versions where message = $1").bind(id.0).execute(self.write.db()).await?;
        let told = mentions::edited(self.write.db(), id, &[], "").await?;
        self.write.jobs.extend(told.into_iter().map(|account| Job::Unseen(Id(account))));
        let files: Vec<String> = sqlx::query_scalar("delete from message_media where message = $1 returning hash").bind(id.0).fetch_all(self.write.db()).await?;
        // Its writer's upload of them is over too, so that they go now if nothing else shows them.
        let writer = self.app.stored_name(&row.by);
        sqlx::query("delete from uploads where hash = any($1) and account = (select id from accounts where name = $2)").bind(&files).bind(writer).execute(self.write.db()).await?;
        self.freed.extend(files);
        // The events that held its text go too. Batches say what they cover, so nobody takes it for a gap.
        sqlx::query("delete from events where message = $1").bind(id.0).execute(self.write.db()).await?;
        let (thread, at) = (row.thread.map(Id), self.write.at);
        let change = Change::MessageDeleted { id, thread };
        let n = self.write.add(log, &self.who.name, Some(channel), |_| change.clone()).await?;
        let mut left = Message::from(row);
        left.follow(n, at, &self.who.name, &change);
        keep_marks(self.write.db(), &left).await?;
        if let Some(root) = thread {
            self.in_thread(root, n, &change).await?;
        }
        Ok((log, n))
    }

    /// It is in no log: whoever is connected is told how it is.
    async fn status_set(&mut self, status: Status) -> Done {
        let mut status = status;
        for (text, most) in [(&mut status.text, MAX_STATUS), (&mut status.typing, MAX_TYPING)] {
            *text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            if text.chars().count() > most || text.chars().any(char::is_control) {
                return Err(Code::BadRequest.into());
            }
        }
        let last = self.write.lock(LogId::Account(self.who.account)).await?;
        sqlx::query("insert into statuses (account, state, text, typing, receipts) values ($1, $2, $3, $4, $5) on conflict (account) do update set state = $2, text = $3, typing = $4, receipts = $5")
            .bind(self.who.account.0).bind(crate::here::state_name(status.state)).bind(&status.text).bind(&status.typing).bind(status.receipts).execute(self.write.db()).await?;
        Ok((LogId::Account(self.who.account), last))
    }

    async fn read(&mut self, space: Id, channel: Id, n: i64) -> Done {
        let (mine, at) = (LogId::Account(self.who.account), self.write.at);
        Here::find(self.app, self.write.db(), self.who, space, at).await?.channel(self.write.db(), channel).await?;
        let last: i64 = sqlx::query_scalar("select last from logs where id = $1").bind(LogId::Space(space).to_string()).fetch_one(self.write.db()).await?;
        let here = self.write.lock(mine).await?;
        let n = n.clamp(0, last);
        let moved = sqlx::query("insert into read_markers as old (account, channel, n) values ($1, $2, $3) on conflict (account, channel) do update set n = $3 where old.n < $3")
            .bind(self.who.account.0).bind(channel.0).bind(n).execute(self.write.db()).await?;
        if moved.rows_affected() == 0 {
            return Ok((mine, here));
        }
        let seen = sqlx::query("update activity set seen = true where account = $1 and channel = $2 and not seen and place <= $3").bind(self.who.account.0).bind(channel.0).bind(n).execute(self.write.db()).await?;
        if seen.rows_affected() > 0 {
            self.write.jobs.push(Job::Unseen(self.who.account));
        }
        Ok((mine, self.write.add(mine, &self.who.name, None, |_| Change::Read { channel, n }).await?))
    }
}

/// What is stored of a message's encrypted part. The way into its group is with the group.
fn kept(secret: Option<&Secret>) -> Option<Vec<u8>> {
    let mut secret = secret?.clone();
    if let Some(mls) = &mut secret.mls {
        mls.starts = None;
    }
    Some(encode(&secret))
}

async fn find(write: &mut Write, id: Id) -> Result<Option<(Id, Stored)>> {
    let channel: Option<Uuid> = sqlx::query_scalar("select channel from messages where id = $1").bind(id.0).fetch_optional(write.db()).await?;
    let Some(channel) = channel else { return Ok(None) };
    let row = sqlx::query_as("select * from messages where id = $1").bind(id.0).fetch_one(write.db()).await?;
    Ok(Some((Id(channel), row)))
}

/// How many earlier versions of a message are kept besides the first.
const VERSIONS: i64 = 50;

async fn in_there(write: &mut Write, channel: Id, id: Id) -> Result<Stored> {
    let found = find(write, id).await?.filter(|(there, _)| *there == channel);
    found.map(|(_, row)| row).ok_or_else(|| Code::NotFound.into())
}
