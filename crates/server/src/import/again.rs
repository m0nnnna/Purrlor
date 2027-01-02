//! What doing it again would take from people: what they did here since the last time in what it replaces.
use serde_json::{Map, Value};
use sqlx::{AssertSqlSafe, PgConnection, PgPool};

const SPACES: &str = "what was written and changed in the Spaces that came along";
const POSTS: &str = "posts";

/// Everything `Writer::clear` takes away and what hangs on it, each as lines that say what people made of it. What
/// changes by itself isn't in them: first sign-ins, what was read or watched, who had the guide, reminders that rang.
const MADE: [(&str, &str); 15] = [
    (SPACES, "select (a.id, a.action)::text from space_audit a join old_spaces o on o.space = a.space
        union all select i.id::text from invites i join old_spaces o on o.space = i.space
        union all select (c.event, c.account, c.going)::text from calendar_answers c join calendar e on e.id = c.event join old_spaces o on o.space = e.space"),
    (POSTS, "select (p.id, p.text, p.edited, p.audience, p.space, p.title, p.unembed, p.nsfw, p.nsfw_forced, p.hidden)::text from posts p join old_people o on o.account = p.account"),
    ("comments", "select (c.id, c.text, c.edited, c.nsfw, c.nsfw_forced)::text from comments c join posts p on p.id = c.post join old_people o on o.account = p.account"),
    ("likes", "select (l.post, l.account)::text from post_likes l join posts p on p.id = l.post join old_people o on o.account = p.account
        union all select (l.comment, l.account)::text from comment_likes l join comments c on c.id = l.comment join posts p on p.id = c.post join old_people o on o.account = p.account"),
    ("profiles and pages", "select (p.account, p.display, p.bio, p.color, p.avatar, p.banner, p.page, p.style, p.brought, p.pinned)::text from profiles p join old_people o on o.account = p.account
        union all select (a.id, a.public_page, a.public_hidden, a.gone)::text from accounts a join old_people o on o.account = a.id"),
    ("pages they were still building", "select (d.account, d.draft)::text from page_drafts d join old_people o on o.account = d.account"),
    ("guestbooks", "select g.id::text from guestbook g join old_people o on o.account = g.account"),
    ("whom they follow", "select (f.account, f.person)::text from follows f join old_people o on o.account = f.account
        union all select (f.account, f.space)::text from space_follows f join old_spaces o on o.space = f.space"),
    ("whom they no longer block", "select (b.account, b.blocked)::text from blocks b join old_people o on o.account = b.account where b.brought"),
    ("status texts", "select (s.account, s.state, s.text, s.typing, s.receipts)::text from statuses s join old_people o on o.account = s.account"),
    ("saved messages and reminders", "select (s.account, s.message)::text from saved s join old_people o on o.account = s.account
        union all select (r.account, r.message, r.at)::text from reminders r join old_people o on o.account = r.account"),
    ("what they chose in the settings", "select (h.account, h.likes, h.comments, h.follows, h.words)::text from hearing h join old_people o on o.account = h.account
        union all select (m.account, m.post)::text from post_mutes m join old_people o on o.account = m.account
        union all select (f.account, f.hash, f.dim)::text from feed_pictures f join old_people o on o.account = f.account
        union all select (l.account, l.space, l.level)::text from space_levels l join old_spaces o on o.space = l.space
        union all select (l.account, l.channel, l.level)::text from channel_levels l join old_spaces o on o.space = l.space
        union all select (s.account, s.spaces)::text from space_order s join old_people o on o.account = s.account
        union all select (a.id, a.previews, a.preview_dms)::text from accounts a join old_people o on o.account = a.id"),
    ("commissions", "select (c.account, c.job, c.client, c.title)::text from commission_agreed c join old_people o on o.account = c.account
        union all select (w.account, w.artist)::text from commission_waits w join old_people o on o.account = w.account"),
    ("emotes for everyone and badges", "select (e.id, e.name, e.hidden)::text from server_emotes e join old_people o on o.account = e.account
        union all select (b.badge, b.account, b.place)::text from badge_given b join old_people o on o.account = b.account
        union all select (a.id, a.may_share)::text from accounts a join old_people o on o.account = a.id"),
    ("reports", "select (r.id, r.outcome)::text from reports r left join old_spaces o on o.space = r.space where r.brought or o.space is not null"),
];

/// A short mark of each of them as it is now.
pub async fn marks(db: &mut PgConnection) -> sqlx::Result<Value> {
    let mut all = Map::new();
    for (what, lines) in MADE {
        let mark: String = sqlx::query_scalar(AssertSqlSafe(format!("select coalesce(md5(string_agg(md5(line), '' order by md5(line))), '') from ({lines}) as lines (line)"))).fetch_one(&mut *db).await?;
        all.insert(what.into(), mark.into());
    }
    Ok(all.into())
}

/// What people did here since the last time that doing it again would take, in words.
pub async fn used(db: &PgPool) -> sqlx::Result<Vec<&'static str>> {
    let last: Option<(i64, Option<Value>)> = sqlx::query_as("select feed, made from old_imports").fetch_optional(db).await?;
    let Some((feed, made)) = last else { return Ok(Vec::new()) };
    let (said, posted): (bool, bool) = sqlx::query_as("select exists (select from old_spaces o join logs l on l.id = 's/' || o.space where l.last > o.last), (select last from feed_clock) > $1").bind(feed).fetch_one(db).await?;
    let now = marks(&mut *db.acquire().await?).await?;
    let mut lost: Vec<&str> = MADE.iter().map(|(what, _)| *what).filter(|what| (*what == SPACES && said) || (*what == POSTS && posted) || made.as_ref().is_some_and(|made| made[*what] != now[*what])).collect();
    if made.is_none() {
        // That import took no marks. Whoever never came did nothing.
        let came: bool = sqlx::query_scalar("select exists (select from old_people o join accounts a on a.id = o.account where a.password <> '' or exists (select from sessions s where s.account = a.id))").fetch_one(db).await?;
        if came {
            lost.push("whatever else the people who have signed in did");
        }
    }
    Ok(lost)
}

/// Which of these names someone else has here, and whose they are in the old server.
pub async fn taken(db: &PgPool, named: &[(&String, String)]) -> sqlx::Result<Vec<String>> {
    let mut taken = Vec::new();
    for (who, name) in named {
        let there: bool = sqlx::query_scalar("select exists (select from accounts where name = $1 and id <> $2)").bind(name).bind(super::id(who).0).fetch_one(db).await?;
        if there {
            taken.push(format!("{name} (is {who} there)"));
        }
    }
    Ok(taken)
}
