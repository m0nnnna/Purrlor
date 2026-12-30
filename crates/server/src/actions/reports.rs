//! Looking after a Space or the server: words that can't be said, reports, and people one wants nothing to do with.
use super::*;
use crate::words;
use purrlor_protocol::{A_DM, Account, Audience, MAX_DISPLAY, MAX_REASON, MAX_WORD, MAX_WORDS, Outcome, Reported};

/// What a report keeps of what something said.
const SAID: usize = 500;
/// People one person can block.
const MOST_BLOCKED: i64 = 1000;

fn short(text: &str) -> String {
    let mut short: String = text.chars().take(SAID).collect();
    if short.len() < text.len() {
        short.push('…');
    }
    short
}

/// Something that was reported, as the report keeps it.
struct Case {
    space: Option<Id>,
    author: Account,
    place: String,
    text: String,
}

impl Doing<'_> {
    /// Refuses what has a word in it that can't be said here, except from who looks after what is said here.
    pub(super) async fn allowed(&mut self, here: &Here, channel: Option<&Channel>, texts: &[&str]) -> Result<()> {
        if here.space.dm.is_some() || here.can(Permission::MessageDelete, channel) {
            return Ok(());
        }
        let words: Vec<String> = sqlx::query_scalar("select words from spaces where id = $1").bind(here.space.id.0).fetch_one(self.write.db()).await?;
        words::check(&words, texts.iter().copied())
    }

    /// Names someone in a Space, or takes that away.
    pub(super) async fn member_nick(&mut self, space: Id, account: Id, nick: &str) -> Done {
        let nick = note(nick, MAX_DISPLAY)?;
        if nick.chars().any(char::is_control) {
            return Err(Code::BadRequest.into());
        }
        let (here, last) = self.enter(space).await?;
        if here.space.dm.is_some() {
            return Err(Code::Forbidden.into());
        }
        let mine = account == self.who.account;
        if !mine {
            here.need(Permission::MemberTimeout, None)?;
        }
        let mut member = self.beneath(&here, account, mine).await?.ok_or(Code::NotFound)?;
        if member.nick == nick {
            return Ok((LogId::Space(space), last));
        }
        self.allowed(&here, None, &[nick]).await?;
        if !mine {
            self.note(space, "member.nick", &member.name, nick).await?;
        }
        member.nick = nick.into();
        sqlx::query("update members set nick = $3 where space = $1 and account = $2").bind(space.0).bind(account.0).bind(nick).execute(self.write.db()).await?;
        self.member_changed(space, member).await
    }

    pub(super) async fn space_words(&mut self, space: Id, said: Vec<String>) -> Done {
        if said.len() > MAX_WORDS || said.iter().any(|word| word.chars().count() > MAX_WORD) {
            return Err(Code::TooLarge.into());
        }
        let (here, last) = self.enter(space).await?;
        here.need(Permission::SpaceManage, None)?;
        if here.space.dm.is_some() {
            return Err(Code::Forbidden.into());
        }
        let mut words: Vec<String> = Vec::new();
        for word in said.iter().map(|word| word.trim()).filter(|word| words::is_one(word)) {
            if words.iter().all(|other| other.to_lowercase() != word.to_lowercase()) {
                words.push(word.into());
            }
        }
        let changed = sqlx::query("update spaces set words = $2 where id = $1 and words <> $2").bind(space.0).bind(&words).execute(self.write.db()).await?;
        if changed.rows_affected() == 1 {
            // Which ones stays out of it: more people can read the audit log.
            self.note(space, "space.words", &here.space.name, &words.len().to_string()).await?;
        }
        Ok((LogId::Space(space), last))
    }

    pub(super) async fn report_create(&mut self, id: Id, about: Reported, reason: &str, said: &str) -> Done {
        let reason = note(reason, MAX_REASON)?;
        self.app.buckets.take(format!("report {}", self.who.account), self.app.config.limits.reports)?;
        let Case { space, author, place, text } = self.case(about, said).await?;
        if author.id == self.who.account {
            return Err(Code::BadRequest.into());
        }
        let at = self.write.at;
        let made = sqlx::query("insert into reports (id, space, at, by, about, author, author_name, place, text, reason) values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) on conflict do nothing")
            .bind(id.0).bind(space.map(|id| id.0)).bind(at).bind(self.who.account.0).bind(encode(&about)).bind(author.id.0).bind(&author.name).bind(place).bind(short(&text)).bind(reason).execute(self.write.db()).await?;
        if made.rows_affected() == 1 {
            self.write.jobs.push(Job::Report(id));
        }
        self.done().await
    }

    /// What is reported, if this person can see it.
    async fn case(&mut self, about: Reported, said: &str) -> Result<Case> {
        let (app, at) = (self.app, self.write.at);
        match about {
            Reported::Message { space, channel, message } => {
                let here = Here::find(app, self.write.db(), self.who, space, at).await?;
                let there = here.channel(self.write.db(), channel).await?;
                let row = in_there(self.write, channel, message).await?;
                if row.deleted || row.n <= read::floor(self.write.db(), &here.space, self.who.account).await? {
                    return Err(Code::NotFound.into());
                }
                let dm = here.space.dm.is_some();
                let author = self.author(&row.by).await?;
                if dm {
                    return Ok(Case { space: None, author, place: A_DM.into(), text: said.into() });
                }
                Ok(Case { space: Some(space), author, place: format!("#{} · {}", there.name, here.space.name), text: row.text })
            }
            Reported::Post { post } | Reported::Comment { post, .. } => {
                let seen = crate::posts::load(app, self.write.db(), self.who.account, &[post.0]).await?.pop().ok_or(Code::NotFound)?;
                let space = match seen.audience {
                    Audience::Space(space) => read::space(app, self.write.db(), space).await?,
                    _ => None,
                };
                let whose = space.as_ref().map_or_else(|| "everyone".into(), |space| space.name.clone());
                let (author, place, text) = if let Reported::Comment { comment, .. } = about {
                    let row: Option<(Uuid, String, String)> = sqlx::query_as("select a.id, a.name, c.text from comments c join accounts a on a.id = c.account where c.id = $1 and c.post = $2").bind(comment.0).bind(post.0).fetch_optional(self.write.db()).await?;
                    let (id, name, text) = row.ok_or(Code::NotFound)?;
                    (Account { id: Id(id), name: app.full_name(&name) }, format!("a comment · {whose}"), text)
                } else {
                    let title = seen.video.as_ref().map(|video| format!("{}\n", video.title)).unwrap_or_default();
                    (Account { id: seen.by.account, name: seen.by.name }, format!("a post · {whose}"), format!("{title}{}", seen.text))
                };
                Ok(Case { space: space.map(|space| space.id), author, place, text })
            }
            Reported::Story { story } => {
                let row: Option<(Uuid, String, String)> = sqlx::query_as("select a.id, a.name, s.text from stories s join accounts a on a.id = s.account where s.id = $1").bind(story.0).fetch_optional(self.write.db()).await?;
                self.of_everyone(row, "a story")
            }
            Reported::Stream { stream } => {
                let row: Option<(Uuid, String, String)> = sqlx::query_as("select a.id, a.name, s.title from streams s join accounts a on a.id = s.account where s.id = $1").bind(stream.0).fetch_optional(self.write.db()).await?;
                self.of_everyone(row, "a stream")
            }
            Reported::Person { account } => {
                let row: Option<(Uuid, String, String)> = sqlx::query_as("select a.id, a.name, concat_ws(E'\n', nullif(p.display, ''), nullif(p.bio, '')) from accounts a left join profiles p on p.account = a.id where a.id = $1").bind(account.0).fetch_optional(self.write.db()).await?;
                self.of_everyone(row, "a profile")
            }
            Reported::Unknown => Err(Code::BadRequest.into()),
        }
    }

    fn of_everyone(&self, row: Option<(Uuid, String, String)>, place: &str) -> Result<Case> {
        let (id, name, text) = row.ok_or(Code::NotFound)?;
        Ok(Case { space: None, author: Account { id: Id(id), name: self.app.full_name(&name) }, place: place.into(), text })
    }

    /// Whoever wrote a message. Someone who came along from an older server may have no account here.
    async fn author(&mut self, name: &str) -> Result<Account> {
        let id: Option<Uuid> = sqlx::query_scalar("select id from accounts where name = $1").bind(self.app.stored_name(name)).fetch_optional(self.write.db()).await?;
        Ok(Account { id: Id(id.unwrap_or_default()), name: name.into() })
    }

    pub(super) async fn report_close(&mut self, space: Option<Id>, id: Id, outcome: Outcome) -> Done {
        if outcome == Outcome::Unknown {
            return Err(Code::BadRequest.into());
        }
        let last = match space {
            Some(space) => {
                let (here, last) = self.enter(space).await?;
                here.need(Permission::ReportReview, None)?;
                Some((LogId::Space(space), last))
            }
            None if self.who.admin => None,
            None => return Err(Code::Forbidden.into()),
        };
        let row: Option<(String, Option<Uuid>, Option<String>)> = sqlx::query_as("select author_name, space, outcome from reports where id = $1 and ($2::uuid is null or space = $2) for update").bind(id.0).bind(space.map(|id| id.0)).fetch_optional(self.write.db()).await?;
        let (author, of, before) = row.ok_or(Code::NotFound)?;
        if before.is_none() {
            let at = self.write.at;
            sqlx::query("update reports set done_by = $2, done_at = $3, outcome = $4 where id = $1").bind(id.0).bind(&self.who.name).bind(at).bind(outcome.name()).execute(self.write.db()).await?;
            if let Some(of) = of {
                self.note(Id(of), "report.close", &author, outcome.name()).await?;
            }
        }
        match last {
            Some(last) => Ok(last),
            None => self.done().await,
        }
    }

    pub(super) async fn person_block(&mut self, account: Id, blocked: bool) -> Done {
        let (mine, me) = (LogId::Account(self.who.account), self.who.account);
        if account == me {
            return Err(Code::BadRequest.into());
        }
        let last = self.write.lock(mine).await?;
        let name: Option<String> = sqlx::query_scalar("select name from accounts where id = $1").bind(account.0).fetch_optional(self.write.db()).await?;
        let person = Account { id: account, name: self.app.full_name(&name.ok_or(Code::NotFound)?) };
        let changed = if blocked {
            let count: i64 = sqlx::query_scalar("select count(*) from blocks where account = $1").bind(me.0).fetch_one(self.write.db()).await?;
            if count >= MOST_BLOCKED {
                return Err(Code::TooLarge.into());
            }
            sqlx::query("delete from follows where (account, person) in (($1, $2), ($2, $1))").bind(me.0).bind(account.0).execute(self.write.db()).await?;
            sqlx::query("insert into blocks (account, blocked) values ($1, $2) on conflict do nothing").bind(me.0).bind(account.0).execute(self.write.db()).await?
        } else {
            sqlx::query("delete from blocks where account = $1 and blocked = $2").bind(me.0).bind(account.0).execute(self.write.db()).await?
        };
        if changed.rows_affected() == 0 {
            return Ok((mine, last));
        }
        Ok((mine, self.write.add(mine, &self.who.name, None, |_| Change::PersonBlocked { person, blocked }).await?))
    }

    /// Refuses if this person has blocked the one who does it. Then it goes nowhere near what is theirs.
    pub(super) async fn not_blocked(&mut self, by: Uuid) -> Result<()> {
        let blocked: bool = sqlx::query_scalar("select exists (select from blocks where account = $1 and blocked = $2)").bind(by).bind(self.who.account.0).fetch_one(self.write.db()).await?;
        if blocked { Err(Code::Forbidden.into()) } else { Ok(()) }
    }

    /// Refuses if one of these people has blocked this one, or the other way round.
    pub(super) async fn on_terms(&mut self, people: &[Id]) -> Result<()> {
        let blocked: bool = sqlx::query_scalar("select exists (select from blocks where (account = $1 and blocked = any($2)) or (blocked = $1 and account = any($2)))")
            .bind(self.who.account.0).bind(people.iter().map(|id| id.0).collect::<Vec<_>>()).fetch_one(self.write.db()).await?;
        if blocked { Err(Code::Forbidden.into()) } else { Ok(()) }
    }
}
