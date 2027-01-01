//! What people do with what the server has for everyone: emotes, badges and bug reports. `directory.rs` has the rest.
use super::*;
use crate::media;
use purrlor_protocol::{MAX_ALL_SHARED, MAX_BUG, MAX_EMOTE_SIZE, MAX_GIVEN, MAX_SHARED, Shows, Used, is_emote_name, is_hash, shows};

/// What an app may say of itself.
const MAX_APP: usize = 80;

impl Doing<'_> {
    pub(super) async fn emote_share(&mut self, id: Id, name: &str, media: &str, used: Used) -> Done {
        let (me, at) = (self.who.account, self.write.at);
        // One at a time, so that the counts below are right.
        sqlx::query("select pg_advisory_xact_lock(hashtext('server emotes'))").execute(self.write.db()).await?;
        let may: bool = sqlx::query_scalar("select may_share and server is null from accounts where id = $1").bind(me.0).fetch_one(self.write.db()).await?;
        if !may {
            return Err(Code::Forbidden.into());
        }
        if !is_emote_name(name) {
            return Err(Code::BadRequest.into());
        }
        let hash = Some(purrlor_protocol::hash_of(media)).filter(|hash| is_hash(hash)).ok_or(Code::NotFound)?;
        let there: Option<(String, String, Uuid)> = sqlx::query_as("select name, media, account from server_emotes where id = $1 and server is null").bind(id.0).fetch_optional(self.write.db()).await?;
        if let Some((named, file, whose)) = there {
            return if named == name && file == hash && whose == me.0 { self.done().await } else { Err(Code::Conflict.into()) };
        }
        let (mine, all, taken, refused): (i64, i64, bool, bool) = sqlx::query_as(
            "select count(*) filter (where account = $1), count(*), coalesce(bool_or(name = $2 and not hidden), false), coalesce(bool_or(media = $3 and hidden), false) from server_emotes where server is null",
        ).bind(me.0).bind(name).bind(hash).fetch_one(self.write.db()).await?;
        if refused {
            return Err(Code::Forbidden.into());
        }
        if mine >= MAX_SHARED || all >= MAX_ALL_SHARED {
            return Err(Code::TooLarge.into());
        }
        if taken {
            return Err(Code::Conflict.into());
        }
        let file = media::Sight::new(me).find(self.app, self.write.db(), hash).await?.ok_or(Code::NotFound)?;
        if shows(&file.kind) != Shows::Picture {
            return Err(Code::BadRequest.into());
        }
        if file.size > MAX_EMOTE_SIZE {
            return Err(Code::TooLarge.into());
        }
        let made = sqlx::query("insert into server_emotes (id, account, by, name, media, used, at) values ($1, $2, $3, $4, $5, $6, $7) on conflict do nothing")
            .bind(id.0).bind(me.0).bind(&self.who.name).bind(name).bind(hash).bind(read::used_as(used)).bind(at).execute(self.write.db()).await?;
        if made.rows_affected() == 0 { Err(Code::Conflict.into()) } else { self.done().await }
    }

    /// One that an admin hid isn't theirs to take out, or they could share it again.
    pub(super) async fn emote_unshare(&mut self, id: Id) -> Done {
        let gone: Option<String> = sqlx::query_scalar("delete from server_emotes where id = $1 and account = $2 and not hidden returning media").bind(id.0).bind(self.who.account.0).fetch_optional(self.write.db()).await?;
        self.freed.extend(gone);
        self.done().await
    }

    pub(super) async fn badges_wear(&mut self, badges: &[Id]) -> Done {
        if badges.len() as i64 > MAX_GIVEN {
            return Err(Code::TooLarge.into());
        }
        let me = self.who.account.0;
        sqlx::query("update badge_given g set place = (select min(v.place)::integer from unnest($2::uuid[]) with ordinality v(badge, place) where v.badge = g.badge) where account = $1")
            .bind(me).bind(badges.iter().map(|id| id.0).collect::<Vec<_>>()).execute(self.write.db()).await?;
        self.done().await
    }

    pub(super) async fn bug_report(&mut self, id: Id, space: Option<Id>, project: &str, text: &str, from: &str) -> Done {
        let (text, at) = (note(text, MAX_BUG)?, self.write.at);
        if text.is_empty() {
            return Err(Code::BadRequest.into());
        }
        let place = match space {
            Some(space) => Some(Here::find(self.app, self.write.db(), self.who, space, at).await?.space).filter(|space| space.dm.is_none()).map(|space| space.name).unwrap_or_default(),
            // Of this server only its own people.
            None if self.who.name.ends_with(&format!(":{}", self.app.config.domain)) => String::new(),
            None => return Err(Code::Forbidden.into()),
        };
        let project = project.to_lowercase();
        if !self.app.settings.now().bug_projects.contains(&project) {
            return Err(Code::NotFound.into());
        }
        self.app.buckets.take(format!("bug {}", self.who.account), self.app.config.limits.reports)?;
        // Nothing that could move what an admin reads in a terminal.
        let clean = |text: &str| text.chars().filter(|letter| *letter == '\n' || !letter.is_control()).collect::<String>();
        let from: String = clean(from).chars().filter(|letter| *letter != '\n').take(MAX_APP).collect();
        let made = sqlx::query("insert into bug_reports (id, at, account, by, project, text, app, space) values ($1, $2, $3, $4, $5, $6, $7, $8) on conflict do nothing")
            .bind(id.0).bind(at).bind(self.who.account.0).bind(&self.who.name).bind(&project).bind(clean(text)).bind(from).bind(place).execute(self.write.db()).await?;
        if made.rows_affected() == 1 {
            self.write.jobs.push(Job::Bug(id));
        }
        self.done().await
    }
}
