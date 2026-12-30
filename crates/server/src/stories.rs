//! Reading stories. `docs/protocol.md`, "Videos, stories and streams".
use purrlor_protocol::{Answer, File, Id, STORY_LIFE, StoriesOf, Story, decode};
use sqlx::{FromRow, PgConnection, types::Uuid};

use crate::{App, auth::sessions::Who, error::Result, log::now, posts::{Opens, Someone}, read::FITS};

/// The one rule about how long a story lives, for every query and file: `live!("s")` is whether the story `s`
/// still does, cleared away or not. Everyone with an account sees a live one.
macro_rules! live {
    ($story:literal) => {
        concat!("(", $story, ".at > (extract(epoch from now()) * 1000)::bigint - 86400000)")
    };
}
pub(crate) use live;

/// People in one row of stories.
const PEOPLE: i64 = 100;

#[derive(FromRow)]
struct Row {
    id: Uuid,
    at: i64,
    text: String,
    file: Option<Vec<u8>>,
    seen: bool,
    #[sqlx(flatten)]
    by: Someone,
}

/// Their own first, then those with something unseen, each newest first. With `home` only their own and those of
/// people they follow.
pub async fn row(app: &App, db: &mut PgConnection, who: &Who, home: bool) -> Result<Answer> {
    sqlx::query("set local statement_timeout = '3s'").execute(&mut *db).await?;
    let rows: Vec<Row> = sqlx::query_as(concat!(
        "with there as (
            select s.*, exists (select from stories_seen v where v.account = $1 and v.story = s.id) as seen from stories s
            join accounts b on b.id = s.account
            where ", live!("s"), " and ((not $2 and ", crate::posts::shared!("b.server"), ") or s.account = $1 or exists (select from follows f where f.account = $1 and f.person = s.account)) and ", crate::posts::heeds!("$1", "s.account"), "
        ), who as (
            select account, bool_and(seen) as done, max(at) as newest from there group by account
            order by account = $1 desc, done, newest desc, account limit $3
        )
        select t.id, t.at, t.text, t.file, t.seen, t.account, a.name, o.display, o.avatar
        from who w join there t using (account) join accounts a on a.id = w.account left join profiles o on o.account = w.account
        order by w.account = $1 desc, w.done, w.newest desc, w.account, t.at, t.id"
    )).bind(who.account.0).bind(home).bind(PEOPLE + 1).fetch_all(db).await?;
    let (mut people, mut opens, now) = (Vec::<StoriesOf>::new(), Opens::new(app, who.account), now());
    let (mut size, mut more) = (0, false);
    for row in rows {
        if people.last().is_none_or(|last| last.by.account != Id(row.by.account)) {
            // Whole people only: the next one may not fit.
            if people.len() as i64 == PEOPLE || size > FITS {
                more = true;
                break;
            }
            let by = row.by.person(app);
            opens.person(&by);
            people.push(StoriesOf { by, stories: Vec::new() });
        }
        let file: Option<File> = row.file.and_then(|bytes| decode(&bytes).ok());
        opens.files(&file);
        size += 500 + row.text.len() + file.as_ref().map_or(0, |file| 500 + file.name.len());
        let seconds = ((row.at + STORY_LIFE - now) / 1000).max(0) as u64;
        if let Some(last) = people.last_mut() {
            last.stories.push(Story { id: Id(row.id), at: row.at, text: row.text, file, seen: row.seen, seconds });
        }
    }
    Ok(Answer::Stories { people, more, files: opens.done() })
}
