//! Following other servers: their Spaces, as far as people here are in them, are kept in the same tables as those
//! of this server, with the numbers they have at home.
use std::{collections::{BTreeMap, BTreeSet}, sync::Arc, time::Duration};

use futures_util::{SinkExt, StreamExt};
use purrlor_protocol::{Account, Attending, CalendarEvent, Change, Channel, Code, Coming, Emote, Event, File, FromPeer, FromServer, Hook, Id, InCall, Kind, LogId, MAX_DISPLAY, MAX_HOOK_NAME, MAX_MARKS, MAX_OPTION, MAX_OPTIONS, MAX_PEER_FRAME, MAX_REACTIONS, MAX_TEXT, Marks, Member, Mentions, Message, PAGE, PEER_PROTOCOL, PeerAsk, Placed, Position, Rule, SIGNED_IN, THREAD, Space, State, ToPeer, decode, encode, hash_of, is_hash, is_reaction, text};
use sqlx::{PgConnection, types::Uuid};
use tokio::time::{Instant, sleep, timeout};
use tokio_tungstenite::{client_async_tls_with_config, connect_async_with_config, tungstenite::{Message as Frame, client::IntoClientRequest, protocol::WebSocketConfig}};

use super::{Peer, files, malformed, news, own_calls, people, send, sign, told};
use crate::{App, actions::{self, Stored}, calendar, error::Result, here, hub::{Stop, Writes}, log::{Write, now}, notify::Job, outgoing::To, read};

const FIRST_TRY: Duration = Duration::from_secs(1);
const LAST_TRY: Duration = Duration::from_secs(60);
const MOST_MEMBERS: usize = 500_000;
const SILENCE: Duration = Duration::from_secs(60);
/// Someone's own server is asked for so many pages of a channel in a row before others get a turn.
const REST: Duration = Duration::from_millis(20);
/// Messages older than this, in milliseconds, ring for nobody when they arrive.
const OLD_NEWS: i64 = 60 * 60 * 1000;

/// Keeps a connection to a server, for as long as it is a peer.
pub async fn follow(app: App, peer: Arc<Peer>) {
    // The desktop's libraries bring another one.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let mut wait = FIRST_TRY;
    loop {
        let begun = Instant::now();
        let end = run(&app, &peer).await;
        peer.up.send_replace(false);
        here::lost(&app, &peer);
        match end {
            Ok(()) => tracing::debug!("{} hung up", peer.domain),
            // Only an update helps, and its own tries to reach us are no reason to try sooner.
            Err(error) if error.0.code == Code::TooOld => {
                tracing::warn!("{} speaks another version: update the older of the two", peer.domain);
                sleep(LAST_TRY).await;
                continue;
            }
            Err(error) => tracing::info!("the connection to {}: {:?}", peer.domain, error.0.code),
        }
        if begun.elapsed() > LAST_TRY {
            wait = FIRST_TRY;
        }
        // Spread out, so that many don't come back to a server at once.
        let jitter = wait.mul_f64(0.5 + f64::from(rand::random::<u8>()) / 512.0);
        tokio::select! {
            () = sleep(jitter) => {}
            () = peer.awake.notified() => sleep(Duration::from_millis(200)).await,
        }
        wait = (wait * 2).min(LAST_TRY);
    }
}

async fn run(app: &App, peer: &Arc<Peer>) -> Result<()> {
    let address = format!("{}/api/v1/peer/live", peer.origin);
    let mut request = address.replacen("http", "ws", 1).into_client_request().map_err(|_| Code::BadRequest)?;
    request.headers_mut().extend(sign::sign(&app.peers.key, &app.config.domain, "GET", &address, b"", now() / 1000));
    let limits = WebSocketConfig::default().max_message_size(Some(MAX_PEER_FRAME)).max_frame_size(Some(MAX_PEER_FRAME));
    let connect = async {
        // If nobody here chose it, its name must not lead inside.
        let strange = peer.relayed && app.config.secure();
        if strange || app.peers.way.is_proxy() {
            let to = reqwest::Url::parse(&peer.origin).ok()?;
            let stream = app.peers.way.reach(&to, if strange { To::Anywhere } else { To::Approved }).await?;
            return Some(client_async_tls_with_config(request, stream, Some(limits), None).await);
        }
        Some(connect_async_with_config(request, Some(limits), true).await)
    };
    let (mut socket, _) = timeout(Duration::from_secs(20), connect).await.ok().flatten().ok_or(Code::HomeOffline)?.map_err(|error| {
        tracing::debug!("{}: {error}", peer.domain);
        Code::HomeOffline
    })?;
    let rows: Vec<(Uuid, i32, i64)> = sqlx::query_as("select s.id, s.epoch, l.last from spaces s join logs l on l.id = 's/' || s.id where s.home = $1").bind(&peer.domain).fetch_all(&app.db).await?;
    let spaces = rows.into_iter().map(|(id, epoch, n)| (Id(id), Position { epoch, n })).collect();
    let (epoch, n): (i32, i64) = sqlx::query_as("select epoch, news from peers where id = $1").bind(peer.id.0).fetch_optional(&app.db).await?.ok_or(Code::NotFound)?;
    let hello = FromPeer::Hello { protocol: PEER_PROTOCOL, everyone: peer.everyone, calls: own_calls(app), spaces, news: Position { epoch, n }, knows: vec![SIGNED_IN.into(), THREAD.into()] };
    socket.send(Frame::binary(encode(&hello))).await.map_err(|_| Code::HomeOffline)?;

    // Members of a Space that is on its way whole.
    let mut coming: Option<(Id, Position, State, Vec<Placed>)> = None;
    loop {
        let frame = match timeout(SILENCE, socket.next()).await {
            Ok(Some(Ok(Frame::Binary(bytes)))) => decode::<ToPeer>(&bytes).map_err(|why| malformed(peer, &why))?,
            Ok(Some(Ok(Frame::Close(_)) | Err(_)) | None) | Err(_) => return Ok(()),
            Ok(Some(Ok(_))) => continue,
        };
        match frame {
            ToPeer::Welcome { protocol, everyone, calls, .. } => {
                if protocol != PEER_PROTOCOL {
                    return Err(Code::TooOld.into());
                }
                told(app, peer, everyone, calls).await?;
                peer.up.send_replace(true);
                here::introduce(app, peer).await?;
            }
            ToPeer::Whole { space, at, state } => coming = Some((space, at, state, Vec::new())),
            ToPeer::Members { space, members, more } => {
                let Some((_, _, _, all)) = coming.as_mut().filter(|coming| coming.0 == space) else { continue };
                all.extend(members);
                if all.len() > MOST_MEMBERS {
                    return Err(malformed(peer, "a Space with more people than there are"));
                }
                if !more && let Some((space, at, state, members)) = coming.take() {
                    if let Err(error) = whole(app, peer, space, at, state, members).await {
                        tracing::warn!("copying a Space of {}: {:?}", peer.domain, error.0);
                    }
                    peer.arrived.send_modify(|count| *count += 1);
                }
            }
            ToPeer::Batch { space, epoch, from, to, events, state } => {
                if let Err(error) = batch(app, peer, space, epoch, (from, to), events, state).await {
                    // It is asked for whole next time. An older copy can still be read until then.
                    sqlx::query("update spaces set epoch = -1 where id = $1 and home = $2").bind(space.0).bind(&peer.domain).execute(&app.db).await?;
                    return Err(error);
                }
                peer.arrived.send_modify(|count| *count += 1);
            }
            ToPeer::Gone { space } => {
                forget_space(app, &peer.domain, space).await?;
                peer.arrived.send_modify(|count| *count += 1);
            }
            ToPeer::News { at, news: items } => {
                news::take(app, peer, items).await?;
                if at.epoch != 0 {
                    sqlx::query("update peers set epoch = $2, news = $3 where id = $1").bind(peer.id.0).bind(at.epoch).bind(at.n).execute(&app.db).await?;
                }
                peer.arrived.send_modify(|count| *count += 1);
            }
            ToPeer::Here { people } => here::heard(app, peer, people).await?,
            ToPeer::Typing { space, channel, name, words, on } => {
                let theirs = peers_space(app, peer, space).await?;
                if theirs && here::sane(&name, &words) && app.stored_name(&name).contains(':') {
                    app.hub.typing(space, Writes { channel, name, words, on });
                }
            }
            ToPeer::Reads { space, channel, reads } => here::read_there(app, peer, space, channel, reads).await?,
            ToPeer::Unknown => {}
        }
    }
}

async fn peers_space(app: &App, peer: &Peer, space: Id) -> Result<bool> {
    Ok(sqlx::query_scalar("select exists (select from spaces where id = $1 and home = $2)").bind(space.0).bind(&peer.domain).fetch_one(&app.db).await?)
}

/// Whether this is a Space of that server as far as is known here. False if it isn't known at all.
async fn known(db: &mut PgConnection, peer: &Peer, space: Id) -> Result<bool> {
    match sqlx::query_scalar::<_, Option<String>>("select home from spaces where id = $1").bind(space.0).fetch_optional(db).await? {
        None => Ok(false),
        Some(Some(home)) if home == peer.domain => Ok(true),
        Some(_) => Err(malformed(peer, "a Space that is somewhere else")),
    }
}

/// New DMs a second for people here from a server that came through a relay, and how many at once.
const COME: (f64, f64) = (0.1, 200.0);

/// Who of ours in this Space really asked to be there: its home can't put them in.
async fn willing(app: &App, db: &mut PgConnection, peer: &Peer, space: Id, dm: bool, members: &[&Member]) -> Result<BTreeSet<Id>> {
    let accounts: Vec<Uuid> = members.iter().map(|member| member.account.0).collect();
    // Or is in the copy already, which was settled when they came.
    let asked: Vec<Uuid> = sqlx::query_scalar("select account from joins where space = $1 and account = any($2) union select account from members where space = $1 and account = any($2)").bind(space.0).bind(&accounts).fetch_all(&mut *db).await?;
    let mut all: BTreeSet<Id> = asked.into_iter().map(Id).collect();
    if dm {
        // Anyone may write to them, as here, apart from those they blocked. A server nobody chose can't do that
        // without end.
        let new: Vec<Uuid> = sqlx::query_scalar("select a.id from accounts a where a.id = any($1) and a.server is null and not a.id = any($2) and not exists (select from blocks b where b.account = a.id and b.blocked = any($1))")
            .bind(&accounts).bind(all.iter().map(|id| id.0).collect::<Vec<_>>()).fetch_all(&mut *db).await?;
        all.extend(new.into_iter().take_while(|_| peer.room(app, "dms", COME)).map(Id));
    }
    let servers = people::servers(db, &members.iter().map(|member| member.account).collect::<Vec<_>>()).await?;
    let away: BTreeSet<Id> = servers.into_values().flatten().collect();
    let refused = members.iter().filter(|member| !away.contains(&member.account) && !all.contains(&member.account)).count();
    if refused > 0 {
        tracing::warn!("{refused} people of {} were put into a Space elsewhere without asking for it", app.config.domain);
    }
    // Those of other servers are their servers' to answer for.
    all.extend(away);
    Ok(all)
}

fn sane_channel(channel: &Channel) -> bool {
    channel.name.chars().count() <= 200 && channel.topic.len() <= 20_000
}

/// A picture of theirs as it is called here, once it is noted.
async fn picture(app: &App, db: &mut PgConnection, peer: &Peer, media: Option<&str>) -> Result<Option<String>> {
    let Some(media) = media else { return Ok(None) };
    let fine = files::note(app, db, &peer.domain, &File { media: media.to_owned(), kind: "image/png".into(), ..Default::default() }).await?;
    Ok(fine.then(|| app.media_name(hash_of(media))))
}

/// A Space of another server as it is called here, with its picture noted.
pub async fn as_here(app: &App, db: &mut PgConnection, peer: &Peer, space: &Space) -> Result<Space> {
    let icon = picture(app, db, peer, space.icon.as_deref()).await?;
    Ok(Space { server: Some(peer.domain.clone()), icon, open: space.open && space.public && space.dm.is_none(), ..space.clone() })
}

/// Makes the tables say what this state says. `held` is the number from which on a new channel's messages come by
/// themselves. True if someone may see something else than before.
async fn store_state(app: &App, db: &mut PgConnection, peer: &Peer, state: &State, held: i64) -> Result<bool> {
    let space = &state.space;
    if state.owner.id != space.owner || !people::note_one(app, db, &peer.domain, &state.owner).await? {
        return Err(malformed(peer, "a Space without an owner"));
    }
    if let Some(dm) = &space.dm {
        people::note(app, db, &peer.domain, &dm.people).await?;
    }
    let old = read::space(app, db, space.id).await?;
    let there = as_here(app, db, peer, space).await?;
    let icon = there.icon.as_deref().map(hash_of).map(str::to_owned);
    let there_open = there.open;
    let mut changed = old != Some(there);
    sqlx::query("update spaces set name = $2, description = $3, owner = $4, public = $5, dm = $6, icon = $7, news = $8, open_posts = $9 where id = $1").bind(space.id.0).bind(&space.name).bind(&space.description).bind(space.owner.0).bind(space.public)
        .bind(space.dm.as_ref().map(|dm| if dm.pair { "pair" } else { "group" })).bind(icon).bind(space.news).bind(there_open).execute(&mut *db).await?;
    if !there_open {
        sqlx::query("update posts set open = false where space = $1 and open").bind(space.id.0).execute(&mut *db).await?;
    }

    let roles = read::roles(db, space.id).await?;
    if roles != state.roles {
        changed = true;
        sqlx::query("delete from roles where space = $1 and not id = any($2)").bind(space.id.0).bind(state.roles.iter().map(|role| role.id.0).collect::<Vec<_>>()).execute(&mut *db).await?;
        for role in state.roles.iter().filter(|role| !roles.contains(role)) {
            let can = role.can.names();
            let done = sqlx::query("insert into roles (id, space, name, color, position, can) values ($1, $2, $3, $4, $5, $6) on conflict (id) do update set name = $3, color = $4, position = $5, can = $6 where roles.space = $2")
                .bind(role.id.0).bind(space.id.0).bind(&role.name).bind(&role.color).bind(role.position).bind(can).execute(&mut *db).await?;
            if done.rows_affected() == 0 {
                return Err(malformed(peer, "a role of another Space"));
            }
        }
    }

    let channels = read::channels(&app.config.domain, db, space.id, None).await?;
    let there: BTreeSet<Id> = state.channels.iter().map(|channel| channel.id).collect();
    // Those whose category isn't for anyone here stand by themselves.
    let mut new = state.channels.clone();
    for channel in &mut new {
        channel.parent = channel.parent.filter(|parent| there.contains(parent));
        channel.icon = picture(app, db, peer, channel.icon.as_deref()).await?;
    }
    if channels.len() != new.len() || new.iter().any(|channel| !channels.contains(channel)) {
        changed = true;
        sqlx::query("delete from channels where space = $1 and not id = any($2)").bind(space.id.0).bind(there.iter().map(|id| id.0).collect::<Vec<_>>()).execute(&mut *db).await?;
        let differ: Vec<&Channel> = new.iter().filter(|channel| !channels.contains(channel)).collect();
        for channel in &differ {
            if !sane_channel(channel) {
                return Err(malformed(peer, "a channel that is too long"));
            }
            let kind = match channel.kind {
                Kind::Voice => "voice",
                Kind::Category => "category",
                _ => "text",
            };
            let done = sqlx::query("insert into channels (id, space, name, kind, position, topic, slowmode, held_from, nsfw, no_players, icon) values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
                on conflict (id) do update set name = $3, kind = $4, position = $5, topic = $6, slowmode = $7, nsfw = $9, no_players = $10, icon = $11, parent = null where channels.space = $2")
                .bind(channel.id.0).bind(space.id.0).bind(&channel.name).bind(kind).bind(channel.position).bind(&channel.topic).bind(channel.slowmode as i32).bind(held).bind(channel.nsfw).bind(channel.no_players).bind(channel.icon.as_deref().map(hash_of)).execute(&mut *db).await?;
            if done.rows_affected() == 0 {
                return Err(malformed(peer, "a channel of another Space"));
            }
        }
        for channel in differ {
            if let Some(parent) = channel.parent {
                sqlx::query("update channels set parent = $2 where id = $1").bind(channel.id.0).bind(parent.0).execute(&mut *db).await?;
            }
            sqlx::query("delete from channel_rules where channel = $1").bind(channel.id.0).execute(&mut *db).await?;
            for Rule { role, allow, deny } in &channel.rules {
                sqlx::query("insert into channel_rules (channel, role, allow, deny) select $1, id, $3, $4 from roles where id = $2 and space = $5 on conflict do nothing")
                    .bind(channel.id.0).bind(role.0).bind(allow.names()).bind(deny.names()).bind(space.id.0).execute(&mut *db).await?;
            }
        }
    }

    let emotes = read::emotes(&app.config.domain, db, space.id).await?;
    let same = |a: &Emote, b: &Emote| (a.id, &a.name, hash_of(&a.media)) == (b.id, &b.name, hash_of(&b.media));
    for old in emotes.iter().filter(|old| !state.emotes.iter().any(|new| same(old, new))) {
        sqlx::query("delete from emotes where id = $1").bind(old.id.0).execute(&mut *db).await?;
    }
    for new in state.emotes.iter().filter(|new| !emotes.iter().any(|old| same(old, new))) {
        store_emote(app, db, peer, space.id, new).await?;
    }
    let there: Vec<Uuid> = state.events.iter().map(|event| event.id.0).collect();
    sqlx::query("delete from calendar where space = $1 and not id = any($2)").bind(space.id.0).bind(&there).execute(&mut *db).await?;
    for event in &state.events {
        store_event(db, peer, space.id, event).await?;
    }
    sqlx::query("delete from calendar_answers using calendar c where c.id = event and c.space = $1").bind(space.id.0).execute(&mut *db).await?;
    for Attending { event, account, coming } in &state.attending {
        attends(db, space.id, *event, *account, Some(*coming)).await?;
    }
    sqlx::query("delete from calls where space = $1").bind(space.id.0).execute(&mut *db).await?;
    for call in &state.calls {
        joined_call(app, db, peer, space.id, call).await?;
    }
    Ok(changed)
}

async fn store_event(db: &mut PgConnection, peer: &Peer, space: Id, event: &CalendarEvent) -> Result<()> {
    // What doesn't look like one isn't worth the rest of the Space.
    if event.plan.is_fine() && event.by.len() <= 400 && !calendar::store(db, space, event).await? {
        return Err(malformed(peer, "an event of another Space"));
    }
    Ok(())
}

/// What one of ours says of an event, as its home has it.
async fn attends(db: &mut PgConnection, space: Id, event: Id, account: Id, coming: Option<Coming>) -> Result<()> {
    let ours: bool = sqlx::query_scalar("select exists (select from calendar where id = $1 and space = $2) and exists (select from accounts where id = $3 and server is null)").bind(event.0).bind(space.0).bind(account.0).fetch_one(&mut *db).await?;
    if ours { calendar::answer(db, event, account, coming, now()).await } else { Ok(()) }
}

async fn store_emote(app: &App, db: &mut PgConnection, peer: &Peer, space: Id, emote: &Emote) -> Result<()> {
    let hash = hash_of(&emote.media);
    if !purrlor_protocol::is_emote_name(&emote.name) || !is_hash(hash) {
        return Ok(());
    }
    files::note(app, db, &peer.domain, &File { media: emote.media.clone(), kind: "image/png".into(), ..Default::default() }).await?;
    sqlx::query("delete from emotes where space = $1 and name = $2 and id <> $3").bind(space.0).bind(&emote.name).bind(emote.id.0).execute(&mut *db).await?;
    sqlx::query("insert into emotes (id, space, name, media) values ($1, $2, $3, $4) on conflict (id) do update set name = $3, media = $4 where emotes.space = $2").bind(emote.id.0).bind(space.0).bind(&emote.name).bind(hash).execute(db).await?;
    Ok(())
}

async fn joined_call(app: &App, db: &mut PgConnection, peer: &Peer, space: Id, call: &InCall) -> Result<()> {
    if people::note_one(app, db, &peer.domain, &Account { id: call.account, name: call.name.clone() }).await? {
        // Its word doesn't end a call that is somewhere else.
        sqlx::query("insert into calls (account, space, channel, since, muted, deaf, screen) select $1, $2, id, $4, $6, $7, $8 from channels where id = $3 and space = $2 on conflict (account) do update set space = $2, channel = $3, since = $4, muted = $6, deaf = $7, screen = $8 where calls.space in (select id from spaces where home = $5)")
            .bind(call.account.0).bind(space.0).bind(call.channel.0).bind(now()).bind(&peer.domain).bind(call.muted).bind(call.deaf).bind(call.screen).execute(db).await?;
    }
    Ok(())
}

/// What a member is, apart from being one.
async fn store_member(db: &mut PgConnection, space: Id, member: &Member) -> Result<()> {
    let account = member.account.0;
    let nick = if sane_member(member) { member.nick.as_str() } else { "" };
    sqlx::query("update members set nick = $3 where space = $1 and account = $2").bind(space.0).bind(account).bind(nick).execute(&mut *db).await?;
    sqlx::query("delete from member_roles where space = $1 and account = $2").bind(space.0).bind(account).execute(&mut *db).await?;
    sqlx::query("insert into member_roles (space, account, role) select $1, $2, id from roles where space = $1 and id = any($3) and id <> $1 on conflict do nothing").bind(space.0).bind(account).bind(member.roles.iter().map(|role| role.0).collect::<Vec<_>>()).execute(&mut *db).await?;
    sqlx::query("delete from timeouts where space = $1 and account = $2").bind(space.0).bind(account).execute(&mut *db).await?;
    if member.timeout > 0 {
        sqlx::query("insert into timeouts (space, account, until) values ($1, $2, $3)").bind(space.0).bind(account).bind(member.timeout).execute(&mut *db).await?;
    }
    sqlx::query("delete from voice_mutes where space = $1 and account = $2").bind(space.0).bind(account).execute(&mut *db).await?;
    if member.muted {
        sqlx::query("insert into voice_mutes (space, account) values ($1, $2)").bind(space.0).bind(account).execute(db).await?;
    }
    Ok(())
}

/// Begins a copy, or begins it again.
async fn whole(app: &App, peer: &Peer, space: Id, at: Position, state: State, members: Vec<Placed>) -> Result<()> {
    if state.space.id != space {
        return Err(malformed(peer, "a Space under another's name"));
    }
    let log = LogId::Space(space);
    let mut write = Write::begin(&app.db).await?;
    let again = known(write.db(), peer, space).await?;
    people::note(app, write.db(), &peer.domain, std::slice::from_ref(&state.owner)).await?;
    if again {
        write.lock(log).await?;
        // Nothing of the old copy counts any more, and apps have to look again.
        sqlx::query("delete from messages using channels c where c.id = messages.channel and c.space = $1").bind(space.0).execute(write.db()).await?;
        sqlx::query("delete from events where log = $1").bind(log.to_string()).execute(write.db()).await?;
        sqlx::query("update channels set held_from = $2 where space = $1").bind(space.0).bind(at.n + 1).execute(write.db()).await?;
        sqlx::query("update logs set epoch = epoch + 1, last = $2, first = $2 + 1, shaped = $2 where id = $1").bind(log.to_string()).bind(at.n).execute(write.db()).await?;
        sqlx::query("update spaces set epoch = $2 where id = $1").bind(space.0).bind(at.epoch).execute(write.db()).await?;
    } else {
        // An epoch of its own that no copy before this one had.
        sqlx::query("insert into logs (id, epoch, last, first, shaped, copied) values ($1, $2, $3, $3 + 1, $3, true)").bind(log.to_string()).bind((now() / 1000) as i32).bind(at.n).execute(write.db()).await?;
        let made = sqlx::query("insert into spaces (id, name, owner, home, epoch) select $1, '', id, $3, $4 from accounts where id = $2 on conflict do nothing").bind(space.0).bind(state.space.owner.0).bind(&peer.domain).bind(at.epoch).execute(write.db()).await?;
        if made.rows_affected() == 0 {
            return Err(malformed(peer, "a Space that can't be stored"));
        }
    }
    store_state(app, write.db(), peer, &state, at.n + 1).await?;

    let named: Vec<Account> = members.iter().map(|placed| Account { id: placed.member.account, name: placed.member.name.clone() }).collect();
    let real: BTreeSet<Id> = people::note(app, write.db(), &peer.domain, &named).await?.into_iter().collect();
    let all: Vec<&Member> = members.iter().map(|placed| &placed.member).filter(|member| real.contains(&member.account)).collect();
    let willing = willing(app, write.db(), peer, space, state.space.dm.is_some(), &all).await?;
    let ours: BTreeSet<Id> = sqlx::query_scalar("select id from accounts where id = any($1) and server is null").bind(all.iter().map(|member| member.account.0).collect::<Vec<_>>()).fetch_all(write.db()).await?.into_iter().map(Id).collect();
    let before: BTreeSet<Id> = sqlx::query_scalar("select account from members where space = $1").bind(space.0).fetch_all(write.db()).await?.into_iter().map(Id).collect();
    let mut now_there = BTreeSet::new();
    for Placed { member, since, changed } in members.iter().filter(|placed| willing.contains(&placed.member.account) && real.contains(&placed.member.account)) {
        sqlx::query("insert into members (space, account, since, changed) values ($1, $2, $3, $4) on conflict (space, account) do update set since = $3, changed = $4").bind(space.0).bind(member.account.0).bind(since).bind(changed).execute(write.db()).await?;
        store_member(write.db(), space, member).await?;
        now_there.insert(member.account);
    }
    for account in before.difference(&now_there) {
        out(&mut write, space, *account, at.n).await?;
    }
    // Those of ours who are new, in the order everyone takes accounts' logs in.
    for account in ours.iter().filter(|account| now_there.contains(account) && !before.contains(account)) {
        let name = app.who_is(write.db(), *account).await?;
        write.add(LogId::Account(*account), &name, None, |_| Change::SpaceJoined { space }).await?;
    }
    write.commit(app).await?;
    if again {
        // Their apps begin again too.
        app.hub.stop(Stop::Going, |account, _| ours.contains(&account));
    }
    Ok(())
}

/// Takes someone out of a copy, as of this number of its log. True if they were in it and are one of ours.
async fn unmember(db: &mut PgConnection, space: Id, account: Id, at: i64) -> Result<bool> {
    let was = sqlx::query("delete from members where space = $1 and account = $2").bind(space.0).bind(account.0).execute(&mut *db).await?;
    if was.rows_affected() == 0 {
        return Ok(false);
    }
    sqlx::query("delete from read_markers using channels where channel = channels.id and channels.space = $1 and account = $2").bind(space.0).bind(account.0).execute(&mut *db).await?;
    sqlx::query("delete from joins where space = $1 and account = $2 and since <= $3").bind(space.0).bind(account.0).bind(at).execute(&mut *db).await?;
    Ok(sqlx::query_scalar("select server is null from accounts where id = $1").bind(account.0).fetch_one(db).await?)
}

/// Someone isn't in a copied Space any more. If they are ours, their apps hear of it.
async fn out(write: &mut Write, space: Id, account: Id, at: i64) -> Result<()> {
    if unmember(write.db(), space, account, at).await? {
        write.add(LogId::Account(account), "", None, |_| Change::SpaceGone { space }).await?;
    }
    Ok(())
}

/// Deletes the copy of a Space. The posts in it go with it.
pub async fn forget_space(app: &App, domain: &str, space: Id) -> Result<()> {
    let mut write = Write::begin(&app.db).await?;
    let there: bool = sqlx::query_scalar("select exists (select from spaces where id = $1 and home = $2)").bind(space.0).bind(domain).fetch_one(write.db()).await?;
    if !there {
        return Ok(());
    }
    let at = write.lock(LogId::Space(space)).await?;
    let members: Vec<Uuid> = sqlx::query_scalar("select m.account from members m join accounts a on a.id = m.account where m.space = $1 and a.server is null order by m.account").bind(space.0).fetch_all(write.db()).await?;
    for account in members {
        out(&mut write, space, Id(account), at).await?;
    }
    sqlx::query("delete from spaces where id = $1").bind(space.0).execute(write.db()).await?;
    sqlx::query("delete from logs where id = $1").bind(LogId::Space(space).to_string()).execute(write.db()).await?;
    write.commit(app).await
}

/// What of a message can be stored here, and the files it shows.
pub fn sane(message: &Message) -> bool {
    message.n > 0 && message.changed >= message.n && message.text.chars().count() <= MAX_TEXT && message.files.len() <= 20 && message.embeds.len() <= 20 && message.by.len() <= 400 && sane_marks(&message.marks)
        && message.hook.as_ref().is_none_or(|hook| hook.name.chars().count() <= MAX_HOOK_NAME && hook.icon.as_ref().is_none_or(|icon| icon.len() <= 400))
}

fn sane_marks(marks: &Marks) -> bool {
    let poll = marks.poll.as_ref().is_none_or(|poll| poll.options.len() <= MAX_OPTIONS && poll.votes.len() <= poll.options.len() && poll.options.iter().all(|option| option.chars().count() <= MAX_OPTION));
    poll && marks.count() <= MAX_MARKS && marks.reactions.len() <= MAX_REACTIONS && marks.reactions.iter().all(|reaction| is_reaction(&reaction.what))
        && marks.reactions.iter().flat_map(|reaction| &reaction.by).chain(marks.poll.iter().flat_map(|poll| poll.votes.iter().flatten())).all(|name| name.len() <= 400)
}

fn sane_member(member: &Member) -> bool {
    member.nick.chars().count() <= MAX_DISPLAY
}

/// The accounts and roles a mention of these counts for here.
async fn mentioned(app: &App, db: &mut PgConnection, space: Id, mentions: &Mentions) -> Result<Vec<Uuid>> {
    let names: Vec<String> = mentions.people.iter().map(|name| app.stored_name(name)).collect();
    let mut to: Vec<Uuid> = sqlx::query_scalar("select m.account from members m join accounts a on a.id = m.account where m.space = $1 and a.name = any($2)").bind(space.0).bind(names).fetch_all(db).await?;
    to.extend(mentions.roles.iter().map(|role| role.0));
    if mentions.everyone {
        to.push(space.0);
    }
    Ok(to)
}

/// Stores a message of a copied Space, unless what is here is as new. False for one that changes nothing.
async fn store_message(app: &App, db: &mut PgConnection, peer: &Peer, space: Id, channel: Id, message: &Message) -> Result<bool> {
    if !sane(message) {
        tracing::warn!("a message of {} is left out", peer.domain);
        return Ok(false);
    }
    let any = !message.mentions.is_empty();
    let mut to = if any { mentioned(app, db, space, &message.mentions).await? } else { Vec::new() };
    let dm = message.secret.is_some() || message.deleted;
    for account in if dm { Vec::new() } else { actions::mentions::others(app, db, space, &message.by, message.reply, &message.text).await? } {
        if !to.contains(&account) {
            to.push(account);
        }
    }
    let mut secret = message.secret.clone();
    if let Some(mls) = secret.as_mut().and_then(|secret| secret.mls.as_mut()) {
        mls.starts = None;
    }
    let done = sqlx::query(
        "insert into messages (id, channel, n, changed, at, by, text, reply, edited, deleted, files, embeds, linked, mentions, mentioned, secret, thread, marks, pinned, replied, hook) values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $21)
         on conflict (id) do update set changed = $4, text = $7, edited = $9, deleted = $10, files = $11, embeds = $12, linked = $13, mentions = $14, mentioned = $15, secret = $16, marks = $18, pinned = $19, replied = $20
         where messages.channel = $2 and messages.changed < $4",
    ).bind(message.id.0).bind(channel.0).bind(message.n).bind(message.changed).bind(message.at).bind(&message.by).bind(&message.text).bind(message.reply.map(|id| id.0)).bind(message.edited).bind(message.deleted)
        .bind((!message.files.is_empty()).then(|| encode(&message.files))).bind((!message.embeds.is_empty()).then(|| encode(&message.embeds))).bind(text::has_link(&message.text))
        .bind(any.then(|| encode(&message.mentions))).bind((!to.is_empty()).then_some(&to)).bind(secret.map(|secret| encode(&secret)))
        .bind(message.thread.map(|id| id.0)).bind(actions::marks(message)).bind(message.marks.pinned).bind(message.marks.replies.map(|replies| replies.at)).bind(message.hook.as_ref().map(|hook| encode::<Hook>(hook))).execute(&mut *db).await?;
    if done.rows_affected() == 0 {
        return Ok(false);
    }
    if message.edited || message.deleted {
        actions::mentions::edited(db, message.id, &to, &message.text).await?;
    }
    let icon = message.hook.iter().filter_map(|hook| hook.icon.clone()).map(|media| File { media, kind: "image/png".into(), ..File::default() });
    show(app, db, peer, message.id, &message.files.iter().cloned().chain(icon).collect::<Vec<_>>(), false).await?;
    show(app, db, peer, message.id, &message.embeds.iter().flat_map(|embed| embed.files()).cloned().collect::<Vec<_>>(), true).await?;
    Ok(true)
}

/// Makes the messages an event touches what they are after it. False if none that is here was.
async fn touch(db: &mut PgConnection, channel: Id, event: &Event, change: &Change) -> Result<bool> {
    let mut any = false;
    for id in change.touches() {
        let row: Option<Stored> = sqlx::query_as("select * from messages where id = $1 and channel = $2").bind(id.0).bind(channel.0).fetch_optional(&mut *db).await?;
        let Some(mut message) = row.map(Message::from) else { continue };
        if message.follow(event.n, event.at, &event.by, change) && sane_marks(&message.marks) {
            actions::keep_marks(db, &message).await?;
            any = true;
        }
    }
    Ok(any)
}

/// Notes which files a message shows.
async fn show(app: &App, db: &mut PgConnection, peer: &Peer, message: Id, files: &[File], embed: bool) -> Result<()> {
    sqlx::query("delete from message_media where message = $1 and embed = $2").bind(message.0).bind(embed).execute(&mut *db).await?;
    for file in files {
        if files::note(app, db, &peer.domain, file).await? {
            sqlx::query("insert into message_media (message, hash, embed) values ($1, $2, $3) on conflict do nothing").bind(message.0).bind(file.hash()).bind(embed).execute(&mut *db).await?;
        }
    }
    Ok(())
}

/// Whether an event is about the Space it came for.
fn about(change: &Change, space: Id, channels: &BTreeMap<Id, i64>, roles: &BTreeSet<Id>) -> bool {
    match change {
        Change::SpaceChanged(there) => there.id == space,
        Change::RoleChanged(role) => roles.contains(&role.id),
        Change::RoleDeleted { role } => !roles.contains(role),
        Change::ChannelChanged(channel) => channels.contains_key(&channel.id),
        Change::SpaceJoined { .. } | Change::SpaceGone { .. } | Change::Read { .. } | Change::PostsSeen { .. } | Change::NewsSeen { .. } | Change::SpacesOrdered { .. } | Change::DmAway { .. } | Change::PreviewsSet(_) | Change::Security { .. } | Change::SecuritySeen { .. } | Change::KeysChanged {} | Change::Level { .. } | Change::PersonBlocked { .. } | Change::NsfwMine { .. } | Change::MessageSaved { .. } => false,
        _ => true,
    }
}

/// Goes on with a copy: the events from one number to another, both included.
async fn batch(app: &App, peer: &Peer, space: Id, epoch: i32, (from, to): (i64, i64), events: Vec<Event>, state: Option<State>) -> Result<()> {
    let log = LogId::Space(space);
    let mut write = Write::begin(&app.db).await?;
    if !known(write.db(), peer, space).await? {
        return Err(malformed(peer, "news of a Space there is no copy of"));
    }
    let at = write.lock(log).await?;
    let (mine, dm): (i32, bool) = sqlx::query_as("select epoch, dm is not null from spaces where id = $1").bind(space.0).fetch_one(write.db()).await?;
    let ordered = events.windows(2).all(|pair| pair[0].n < pair[1].n) && events.first().is_none_or(|event| event.n >= from) && events.last().is_none_or(|event| event.n <= to);
    if mine != epoch || from != at + 1 || to < at || !ordered {
        return Err(malformed(peer, "news that doesn't follow on"));
    }
    let changes: Vec<Option<Change>> = events.iter().map(Event::change).collect();
    let mut named: Vec<Account> = Vec::new();
    for change in changes.iter().flatten() {
        if let Change::MemberJoined(member) | Change::MemberChanged(member) = change {
            named.push(Account { id: member.account, name: member.name.clone() });
        }
    }
    let real: BTreeSet<Id> = people::note(app, write.db(), &peer.domain, &named).await?.into_iter().collect();
    let mut shapes = false;
    if let Some(state) = &state {
        if state.space.id != space {
            return Err(malformed(peer, "a Space under another's name"));
        }
        shapes = store_state(app, write.db(), peer, state, to + 1).await?;
    }
    let channels: BTreeMap<Id, i64> = sqlx::query_as::<_, (Uuid, i64)>("select id, held_from from channels where space = $1").bind(space.0).fetch_all(write.db()).await?.into_iter().map(|(id, held)| (Id(id), held)).collect();
    let roles: BTreeSet<Id> = sqlx::query_scalar("select id from roles where space = $1").bind(space.0).fetch_all(write.db()).await?.into_iter().map(Id).collect();

    // Those of the events that count here.
    // And which of ours came or went by them. The last word counts: someone may have left and come back since we
    // last heard.
    let (mut kept, mut moved) = (Vec::new(), BTreeMap::new());
    for (mut event, change) in events.into_iter().zip(changes) {
        let Some(change) = change.filter(|change| about(change, space, &channels, &roles)) else { continue };
        // Also of one that isn't here yet, for `page`.
        change.touches().for_each(|message| peer.note(message));
        // Where it says that it is, and what it is about.
        if [event.channel, change.call()].into_iter().flatten().any(|channel| !channels.contains_key(&channel)) {
            continue;
        }
        let db = write.db();
        match &change {
            Change::SpaceChanged(there) => event.data = Change::SpaceChanged(as_here(app, db, peer, there).await?).parts().1,
            Change::MemberJoined(member) | Change::MemberChanged(member) if !sane_member(member) => continue,
            Change::MemberJoined(member) => {
                let all = everyone(&mut *db, app, space, member).await?;
                if !real.contains(&member.account) || !willing(app, &mut *db, peer, space, dm, &all.iter().collect::<Vec<_>>()).await?.contains(&member.account) {
                    continue;
                }
                sqlx::query("insert into members (space, account, since, changed) values ($1, $2, $3, $3) on conflict (space, account) do update set since = $3, changed = $3").bind(space.0).bind(member.account.0).bind(event.n).execute(&mut *db).await?;
                store_member(db, space, member).await?;
                let ours: bool = sqlx::query_scalar("select server is null from accounts where id = $1").bind(member.account.0).fetch_one(&mut *db).await?;
                if ours {
                    moved.insert(member.account, true);
                }
            }
            Change::MemberChanged(member) => {
                let is = sqlx::query("update members set changed = $3 where space = $1 and account = $2").bind(space.0).bind(member.account.0).bind(event.n).execute(&mut *db).await?;
                if is.rows_affected() == 0 {
                    continue;
                }
                store_member(db, space, member).await?;
            }
            Change::MemberLeft { account } => {
                if unmember(db, space, *account, event.n).await? {
                    moved.insert(*account, false);
                }
            }
            Change::MessageNew(message) => {
                let Some(channel) = event.channel.filter(|_| message.n == event.n) else { continue };
                if store_message(app, db, peer, space, channel, message).await? && now() - message.at < OLD_NEWS {
                    write.jobs.push(Job::Message { space, channel, message: message.id });
                }
                touch(write.db(), channel, &event, &change).await?;
            }
            Change::MessageEdited(message) => {
                // One from before what is here comes with the rest of that.
                let Some(channel) = event.channel.filter(|channel| channels.get(channel).is_some_and(|held| message.n >= *held)) else { continue };
                store_message(app, db, peer, space, channel, message).await?;
            }
            Change::MessageDeleted { id, .. } => {
                let Some(channel) = event.channel else { continue };
                touch(db, channel, &event, &change).await?;
                sqlx::query("update messages set text = '', deleted = true, changed = $2, files = null, embeds = null, unembed = '{}', linked = false, mentions = null, mentioned = null, secret = null where id = $1 and channel = $3 and changed <= $2")
                    .bind(id.0).bind(event.n).bind(channel.0).execute(&mut *db).await?;
                sqlx::query("delete from message_media using messages m where m.id = message_media.message and m.id = $1 and m.channel = $2").bind(id.0).bind(channel.0).execute(&mut *db).await?;
                actions::mentions::edited(db, *id, &[], "").await?;
                sqlx::query("delete from events where log = $1 and message = $2").bind(log.to_string()).bind(id.0).execute(&mut *db).await?;
                kept.retain(|(_, before): &(Event, Change)| !matches!(before, Change::MessageNew(message) | Change::MessageEdited(message) if message.id == *id));
            }
            Change::MessageEmbeds { id, embeds } => {
                let Some(channel) = event.channel.filter(|_| embeds.len() <= 20) else { continue };
                let done = sqlx::query("update messages set embeds = $2, changed = $3 where id = $1 and channel = $4 and changed < $3 and not deleted").bind(id.0).bind((!embeds.is_empty()).then(|| encode(embeds))).bind(event.n).bind(channel.0).execute(&mut *db).await?;
                if done.rows_affected() == 0 {
                    continue;
                }
                show(app, db, peer, *id, &embeds.iter().flat_map(|embed| embed.files()).cloned().collect::<Vec<_>>(), true).await?;
            }
            Change::MessageReacted { .. } | Change::MessagePinned { .. } | Change::MessageNsfw { .. } | Change::PollVoted { .. } | Change::PollEnded { .. } => {
                let Some(channel) = event.channel else { continue };
                if !touch(db, channel, &event, &change).await? {
                    continue;
                }
            }
            Change::VoiceJoined(call) => joined_call(app, db, peer, space, call).await?,
            Change::VoiceLeft { channel, account } => { sqlx::query("delete from calls where account = $1 and channel = $2").bind(account.0).bind(channel.0).execute(&mut *db).await?; }
            Change::EventChanged(event) => store_event(db, peer, space, event).await?,
            Change::EventDeleted { event } => { sqlx::query("delete from calendar where id = $1 and space = $2").bind(event.0).bind(space.0).execute(&mut *db).await?; }
            Change::EventAnswered { event, account, coming, going, interested } => {
                sqlx::query("update calendar set going = $3, interested = $4 where id = $1 and space = $2").bind(event.0).bind(space.0).bind(going).bind(interested).execute(&mut *db).await?;
                attends(db, space, *event, *account, *coming).await?;
            }
            Change::EmoteChanged(emote) => store_emote(app, db, peer, space, emote).await?,
            Change::EmoteDeleted { emote } => { sqlx::query("delete from emotes where id = $1 and space = $2").bind(emote.0).bind(space.0).execute(&mut *db).await?; }
            _ => {}
        }
        kept.push((event, change));
    }
    if shapes && to < from {
        // How it is has changed and nothing says so. Apps take it as a new copy.
        sqlx::query("update logs set epoch = epoch + 1, shaped = last where id = $1").bind(log.to_string()).execute(write.db()).await?;
    } else if shapes && kept.last().is_none_or(|(event, _)| event.n != to) {
        kept.push((Event::silent(to, write.at), Change::KeysChanged {}));
    }
    let last = kept.last().map(|(event, _)| event.n);
    for (event, _) in kept {
        let marked = shapes && Some(event.n) == last;
        write.put(log, event, marked).await?;
    }
    write.carry_on(log, to).await?;
    // Accounts' logs in the order everyone takes them in.
    for (account, came) in moved {
        if came {
            let name = app.who_is(write.db(), account).await?;
            write.add(LogId::Account(account), &name, None, |_| Change::SpaceJoined { space }).await?;
        } else {
            write.add(LogId::Account(account), "", None, |_| Change::SpaceGone { space }).await?;
        }
    }
    let begin_again = shapes && to < from;
    write.commit(app).await?;
    if begin_again {
        let ours: BTreeSet<Id> = sqlx::query_scalar("select account from members where space = $1").bind(space.0).fetch_all(&app.db).await?.into_iter().map(Id).collect();
        app.hub.stop(Stop::Going, |account, _| ours.contains(&account));
    }
    Ok(())
}

/// Someone new and those who are in a Space already, to find out whether they know each other.
async fn everyone(db: &mut PgConnection, app: &App, space: Id, new: &Member) -> Result<Vec<Member>> {
    let mut all: Vec<Member> = read::members(app, db, space, None, None, 100).await?.into_iter().map(|(member, _)| member).collect();
    all.push(new.clone());
    Ok(all)
}

/// Fetches the page of messages before those that are here. True if there may be more before it.
pub async fn page(app: &App, peer: &Peer, space: Id, channel: Id) -> Result<bool> {
    let _one = peer.turn(format!("channel {channel}")).await;
    let held: Option<i64> = sqlx::query_scalar("select held_from from channels where id = $1").bind(channel.0).fetch_optional(&app.db).await?;
    let Some(held) = held.filter(|held| *held > 0) else { return Ok(false) };
    let mark = peer.mark();
    let answer = send::ask(app, peer, &PeerAsk::Before { space, channel, before: held }, super::PATIENCE).await?;
    let FromServer::History { start, messages, .. } = answer else { return Err(malformed(peer, "an answer to something else")) };
    let first = messages.iter().map(|message| message.n).min();
    if messages.iter().any(|message| message.n >= held) || (first.is_none() && !start) {
        return Err(malformed(peer, "messages nobody asked for"));
    }
    let mut write = Write::begin(&app.db).await?;
    write.lock(LogId::Space(space)).await?;
    let still: Option<i64> = sqlx::query_scalar("select held_from from channels where id = $1").bind(channel.0).fetch_optional(write.db()).await?;
    if still != Some(held) {
        // The copy began again in between.
        return Ok(still.is_some());
    }
    // Changed or deleted while the page was on its way: it may be from before that, and is asked for again.
    if !peer.changed_since(mark, &messages.iter().map(|message| message.id).collect::<Vec<_>>()).is_empty() {
        return Ok(true);
    }
    for message in &messages {
        store_message(app, write.db(), peer, space, channel, message).await?;
    }
    let from = if start { 0 } else { first.unwrap_or(0) };
    sqlx::query("update channels set held_from = $2 where id = $1").bind(channel.0).bind(from).execute(write.db()).await?;
    write.commit(app).await?;
    if !messages.is_empty() {
        app.hub.recount_channel(space, channel);
    }
    Ok(from > 0)
}

/// From which number on a channel's messages are here, and the server of its Space. 0 is all of them.
pub async fn held(db: &mut PgConnection, channel: Id) -> Result<Option<(i64, String)>> {
    Ok(sqlx::query_as("select c.held_from, s.home from channels c join spaces s on s.id = c.space where c.id = $1 and c.held_from > 0 and s.home is not null").bind(channel.0).fetch_optional(db).await?)
}

/// Fetches older messages until there is a page of them before a number, or nothing more. Gives up after a while,
/// and if nothing is here at all, says why.
pub async fn reach(app: &App, space: Id, channel: Id, before: i64) -> Result<()> {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        let Some((from, home)) = held(&mut *app.db.acquire().await?, channel).await? else { return Ok(()) };
        let some: i64 = sqlx::query_scalar("select count(*) from (select from messages where channel = $1 and n < $2 and n >= $3 limit $4) few").bind(channel.0).bind(before).bind(from).bind(PAGE).fetch_one(&app.db).await?;
        if some >= PAGE {
            return Ok(());
        }
        let more = match app.peers.find(&home) {
            Some(peer) => page(app, &peer, space, channel).await,
            None => Err(Code::HomeOffline.into()),
        };
        match more {
            Ok(true) if Instant::now() < until => {}
            Err(error) if some == 0 => return Err(error),
            _ => return Ok(()),
        }
    }
}

/// Fetches everything that was said in copied Spaces before the copy began, a little at a time.
pub async fn fill(app: App, peer: Arc<Peer>) {
    let mut arrived = peer.arrived.subscribe();
    loop {
        arrived.borrow_and_update();
        // One page of each channel at a time, so that a long one doesn't keep the others waiting.
        loop {
            let _ = peer.up.subscribe().wait_for(|up| *up).await;
            let rows: std::result::Result<Vec<(Uuid, Uuid)>, _> = sqlx::query_as("select c.space, c.id from channels c join spaces s on s.id = c.space where c.held_from > 0 and s.home = $1 order by c.id").bind(&peer.domain).fetch_all(&app.db).await;
            let Ok(rows) = rows else { break };
            let mut more = false;
            for (space, channel) in rows {
                match page(&app, &peer, Id(space), Id(channel)).await {
                    Ok(there) => more |= there,
                    Err(error) if error.0.code == Code::SlowDown => {
                        sleep(Duration::from_millis(error.0.wait.unwrap_or(1000).min(60_000))).await;
                        more = true;
                    }
                    Err(error) => tracing::debug!("older messages of {}: {:?}", peer.domain, error.0.code),
                }
                sleep(REST).await;
            }
            if !more {
                break;
            }
        }
        // Also now and then, for what failed.
        let _ = timeout(LAST_TRY, arrived.changed()).await;
        sleep(Duration::from_millis(200)).await;
    }
}

/// Everything about a server that is no peer any more: its people leave the Spaces here, and what was copied goes.
pub async fn forget_server(app: &App, domain: &str) -> Result<()> {
    let spaces: Vec<Uuid> = sqlx::query_scalar("select id from spaces where home = $1").bind(domain).fetch_all(&app.db).await?;
    for space in spaces {
        forget_space(app, domain, Id(space)).await?;
    }
    let rows: Vec<(Uuid, Uuid)> = sqlx::query_as("select m.space, m.account from members m join accounts a on a.id = m.account where a.server = $1 order by m.space, m.account").bind(domain).fetch_all(&app.db).await?;
    for (space, account) in rows {
        let mut write = Write::begin(&app.db).await?;
        let log = LogId::Space(Id(space));
        write.lock(log).await?;
        out(&mut write, Id(space), Id(account), i64::MAX).await?;
        write.add(log, "", None, |_| Change::MemberLeft { account: Id(account) }).await?;
        write.commit(app).await?;
    }
    news::forget_server(app, domain).await
}
