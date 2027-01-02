//! The pages people make of their profiles: checked when they are saved, filled in when they are looked at, and their
//! guestbooks. `docs/protocol.md`, "Pages".
use std::collections::{BTreeMap, HashMap};

use purrlor_protocol::{
    Answer, Code, File, Id, MAX_ALBUMS, MAX_BLOCKS, MAX_CAPTION, MAX_FRIENDS, MAX_JOBS, MAX_LINE_LENGTH, MAX_LISTED, MAX_LISTS, MAX_OFFER, MAX_OFFERS, MAX_OFFER_ABOUT, MAX_PLACES, MAX_PRICE, MAX_STAGE, MAX_STAGES, MAX_PAGE_LINKS, MAX_PAGE_PICTURES, MAX_PAGE_SPACES, MAX_PAGE_TEXT, MAX_PIECES, MAX_RECORDS, MAX_TAGS, MAX_TRACKS,
    MAX_WAIT, MAX_WORDS, Page, PageBlock, PageStyle, Person, SIGNATURES, Signature, Stroke, Taking, decode, hash_of, is_color, is_hash, is_page_link,
};
use sqlx::{PgConnection, types::Uuid};

use crate::{App, auth::sessions::Who, embed, error::Result, posts::{self, Opens}, words};

/// The most bytes a page may take.
pub const PAGE: usize = 256 * 1024;

/// What is shown of someone: their page and how it looks, from how those are stored.
pub fn read(page: Option<Vec<u8>>, style: Option<Vec<u8>>) -> (Page, Option<Box<PageStyle>>) {
    (page.and_then(|bytes| decode(&bytes).ok()).unwrap_or_default(), style.and_then(|bytes| decode(&bytes).ok()))
}

/// Every file a profile shows, by hash, and whether only people with an account may see it.
pub fn files_of(avatar: Option<&str>, banner: Option<&File>, page: &Page, style: Option<&PageStyle>) -> (Vec<String>, Vec<bool>) {
    let mut all: BTreeMap<String, bool> = BTreeMap::new();
    for block in &page.0 {
        match block {
            PageBlock::Gallery { albums, .. } => all.extend(albums.iter().flat_map(|album| &album.pieces).filter(|piece| piece.mature).map(|piece| (piece.file.hash().to_owned(), true))),
            PageBlock::Commissions { .. } => all.extend(block.files().into_iter().map(|file| (file.hash().to_owned(), true))),
            _ => {}
        }
    }
    let open = Page(page.0.clone()).for_visitors();
    for file in open.files().chain(banner).chain(style.and_then(PageStyle::picture)) {
        all.insert(file.hash().to_owned(), false);
    }
    if let Some(avatar) = avatar {
        all.insert(hash_of(avatar).to_owned(), false);
    }
    all.into_iter().unzip()
}

/// The pictures of emotes that are written in a page's texts: `<:name:hash>`. Nothing says yet whether they may be shown.
pub fn emotes_of(page: &Page) -> Vec<String> {
    let texts = page.0.iter().filter_map(|block| if let PageBlock::Text { text, .. } = block { Some(text) } else { None });
    texts.flat_map(|text| text.split("<:").skip(1)).filter_map(|rest| rest.split_once(':')?.1.split_once('>')).map(|(hash, _)| hash).filter(|hash| is_hash(hash)).map(str::to_owned).collect()
}

/// Adds those that this person has, or had on their page before, to what their page shows.
pub async fn with_emotes(db: &mut PgConnection, account: Uuid, page: &Page, (hashes, members): &mut (Vec<String>, Vec<bool>)) -> Result<()> {
    let asked = emotes_of(page);
    if asked.is_empty() {
        return Ok(());
    }
    let theirs: Vec<String> = sqlx::query_scalar(
        "select distinct hash from unnest($2::text[]) hash where hash <> all($3) and exists (select from media where media.hash = hash.hash) and (
            exists (select from profile_media p where p.account = $1 and p.hash = hash.hash)
            or exists (select from emotes e join members m on m.space = e.space where m.account = $1 and e.media = hash.hash)
            or exists (select from server_emotes e where e.media = hash.hash and not e.hidden))",
    ).bind(account).bind(asked).bind(&*hashes).fetch_all(db).await?;
    members.extend(theirs.iter().map(|_| false));
    hashes.extend(theirs);
    Ok(())
}

/// Has these be the files of someone's profile, and gives those that no longer are.
pub async fn keep_files(db: &mut PgConnection, account: Uuid, (hashes, members): &(Vec<String>, Vec<bool>)) -> Result<Vec<String>> {
    let gone = sqlx::query_scalar("delete from profile_media where account = $1 and hash <> all($2) returning hash").bind(account).bind(hashes).fetch_all(&mut *db).await?;
    sqlx::query("insert into profile_media (account, hash, members) select $1, * from unnest($2::text[], $3::boolean[]) on conflict (account, hash) do update set members = excluded.members where profile_media.members <> excluded.members")
        .bind(account).bind(hashes).bind(members).execute(db).await?;
    Ok(gone)
}

fn long(text: &str, most: usize) -> bool {
    text.chars().count() > most
}

/// Whether a page is within its limits and links only to sites, apart from what its files are. The words of single
/// lines are put on one line.
pub fn check(page: &mut Page) -> Result<()> {
    let (mut pictures, mut links, mut albums, mut pieces, mut records, mut tracks, mut books) = (0, 0, 0, 0, 0, 0, 0);
    let (mut lists, mut listed, mut artists) = (0, 0, 0);
    let line = |text: &mut String, most: usize| {
        if long(text, most) {
            return Err(Code::TooLarge);
        }
        *text = embed::html::line(text, most);
        Ok(())
    };
    for block in &mut page.0 {
        if let Some(title) = block.title_mut() {
            line(title, MAX_LINE_LENGTH)?;
        }
        match block {
            PageBlock::Text { title, text, .. } => {
                if long(text, MAX_PAGE_TEXT) {
                    return Err(Code::TooLarge.into());
                }
                if title.is_empty() && text.trim().is_empty() {
                    return Err(Code::BadRequest.into());
                }
            }
            PageBlock::Links { links: some, .. } => {
                links += some.len();
                for link in some.iter_mut() {
                    line(&mut link.title, MAX_LINE_LENGTH)?;
                }
                if some.is_empty() || some.iter().any(|link| !is_page_link(&link.url) || !(link.color.is_empty() || is_color(&link.color))) {
                    return Err(Code::BadRequest.into());
                }
            }
            PageBlock::Picture { caption, link, .. } => {
                pictures += 1;
                line(caption, MAX_CAPTION)?;
                if !link.is_empty() && !is_page_link(link) {
                    return Err(Code::BadRequest.into());
                }
            }
            PageBlock::Gallery { albums: some, .. } => {
                albums += some.len();
                if some.is_empty() || some.iter().any(|album| album.pieces.is_empty()) {
                    return Err(Code::BadRequest.into());
                }
                for album in some {
                    pieces += album.pieces.len();
                    line(&mut album.title, MAX_LINE_LENGTH)?;
                    line(&mut album.about, MAX_CAPTION)?;
                    for piece in &mut album.pieces {
                        line(&mut piece.title, MAX_LINE_LENGTH)?;
                        line(&mut piece.about, MAX_CAPTION)?;
                        if piece.tags.len() > MAX_TAGS {
                            return Err(Code::TooLarge.into());
                        }
                        for tag in &mut piece.tags {
                            line(tag, 24)?;
                        }
                        piece.tags.retain(|tag| !tag.is_empty());
                    }
                }
            }
            PageBlock::Song { url, .. } => {
                if !is_page_link(url) {
                    return Err(Code::BadRequest.into());
                }
            }
            PageBlock::Music { records: some, .. } => {
                records += some.len();
                if some.is_empty() || some.iter().any(|record| record.tracks.is_empty() || record.year.is_some_and(|year| !(1000..=2200).contains(&year))) {
                    return Err(Code::BadRequest.into());
                }
                for record in some {
                    tracks += record.tracks.len();
                    pictures += usize::from(record.cover.is_some());
                    line(&mut record.title, MAX_LINE_LENGTH)?;
                    line(&mut record.about, MAX_CAPTION)?;
                    for track in &mut record.tracks {
                        line(&mut track.title, MAX_LINE_LENGTH)?;
                        line(&mut track.artist, MAX_LINE_LENGTH)?;
                    }
                }
            }
            PageBlock::Friends { people, .. } => {
                if people.len() > MAX_FRIENDS {
                    return Err(Code::TooLarge.into());
                }
            }
            PageBlock::Spaces { spaces, .. } => {
                if spaces.len() > MAX_PAGE_SPACES {
                    return Err(Code::TooLarge.into());
                }
                for space in spaces {
                    line(&mut space.name, MAX_LINE_LENGTH)?;
                }
            }
            PageBlock::Guestbook { wait, words, .. } => {
                books += 1;
                if *wait > MAX_WAIT || words.len() > MAX_WORDS || words.iter().any(|word| long(word, purrlor_protocol::MAX_WORD)) {
                    return Err(Code::TooLarge.into());
                }
                words.retain(|word| words::is_one(word));
            }
            PageBlock::Videos { lists: some, .. } => {
                lists += some.len();
                listed += some.iter().map(|list| list.posts.len()).sum::<usize>();
                if some.is_empty() || some.iter().any(|list| list.posts.is_empty()) {
                    return Err(Code::BadRequest.into());
                }
                for list in some {
                    line(&mut list.title, MAX_LINE_LENGTH)?;
                }
            }
            PageBlock::Commissions { note, offers, stages, jobs, .. } => {
                artists += 1;
                line(note, MAX_CAPTION)?;
                if offers.len() > MAX_OFFERS || stages.len() > MAX_STAGES || jobs.len() > MAX_JOBS {
                    return Err(Code::TooLarge.into());
                }
                for offer in offers.iter_mut() {
                    line(&mut offer.name, MAX_OFFER)?;
                    line(&mut offer.price, MAX_PRICE)?;
                    line(&mut offer.about, MAX_OFFER_ABOUT)?;
                    if offer.name.is_empty() || offer.price.is_empty() || offer.places > MAX_PLACES || offer.free > offer.places {
                        return Err(Code::BadRequest.into());
                    }
                }
                for stage in stages.iter_mut() {
                    line(stage, MAX_STAGE)?;
                }
                let mut ids: Vec<Id> = jobs.iter().map(|job| job.id).collect();
                ids.sort_unstable();
                ids.dedup();
                if ids.len() < jobs.len() || stages.iter().any(String::is_empty) || (stages.is_empty() && !jobs.is_empty()) {
                    return Err(Code::BadRequest.into());
                }
                for job in jobs.iter_mut() {
                    line(&mut job.title, MAX_LINE_LENGTH)?;
                    if job.title.is_empty() || usize::from(job.stage) >= stages.len() {
                        return Err(Code::BadRequest.into());
                    }
                }
            }
            PageBlock::Divider { stroke, emote, .. } => {
                if (*stroke == Stroke::Emotes) != emote.is_some() {
                    return Err(Code::BadRequest.into());
                }
            }
            PageBlock::Unknown => return Err(Code::BadRequest.into()),
        }
    }
    let many = page.0.len() > MAX_BLOCKS || pictures > MAX_PAGE_PICTURES || links > MAX_PAGE_LINKS || albums > MAX_ALBUMS || pieces > MAX_PIECES || records > MAX_RECORDS || tracks > MAX_TRACKS || books > 1 || artists > 1 || lists > MAX_LISTS || listed > MAX_LISTED;
    if many { Err(Code::TooLarge.into()) } else { Ok(()) }
}

/// Puts into a page what has to be looked up each time: how its owner's friends look, those of them who follow the
/// owner back, and what the Spaces on it are called now. The owner alone is told which words their guestbook refuses.
pub async fn fill(app: &App, db: &mut PgConnection, owner: Id, viewer: Option<Id>, page: &mut Page) -> Result<()> {
    for block in &mut page.0 {
        match block {
            PageBlock::Friends { people, .. } => {
                let ids: Vec<Uuid> = people.iter().map(|person| person.account.0).collect();
                // The owner sees everyone they chose, or saving the page would lose those who don't follow back.
                // Someone who isn't signed in sees only those whose own page they could open.
                let back: Vec<Uuid> = sqlx::query_scalar("select a.id from accounts a where a.id = any($1) and a.gone is null and ($4 or exists (select from follows f where f.account = a.id and f.person = $2)) and ($3 or (a.server is null and a.public_page and not a.public_hidden))")
                    .bind(&ids).bind(owner.0).bind(viewer.is_some()).bind(viewer == Some(owner)).fetch_all(&mut *db).await?;
                let mut now: HashMap<Id, Person> = posts::persons(app, db, &back).await?.into_iter().map(|person| (person.account, person)).collect();
                *people = people.iter().filter_map(|person| now.remove(&person.account)).collect();
            }
            PageBlock::Spaces { spaces, .. } => {
                let ids: Vec<Uuid> = spaces.iter().map(|space| space.space.0).collect();
                let now: HashMap<Uuid, String> = sqlx::query_as("select id, name from spaces where id = any($1) and dm is null").bind(&ids).fetch_all(&mut *db).await?.into_iter().collect();
                for space in spaces {
                    if let Some(name) = now.get(&space.space.0) {
                        space.name.clone_from(name);
                    }
                }
            }
            PageBlock::Guestbook { words, .. } if viewer != Some(owner) => words.clear(),
            PageBlock::Commissions { jobs, .. } => {
                let ids: Vec<Uuid> = jobs.iter().filter_map(|job| Some(job.client.as_ref()?.account.0)).collect();
                let people: HashMap<Id, Person> = posts::persons(app, db, &ids).await?.into_iter().map(|person| (person.account, person)).collect();
                let agreed: Vec<(Uuid, Uuid, String)> = sqlx::query_as("select job, client, title from commission_agreed where account = $1").bind(owner.0).fetch_all(&mut *db).await?;
                for job in jobs {
                    let client = job.client.as_ref().and_then(|client| people.get(&client.account)).cloned();
                    job.agreed = client.as_ref().is_some_and(|client| agreed.iter().any(|(id, who, title)| (*id, *who, title) == (job.id.0, client.account.0, &job.title)));
                    // Who it is for is between the two until the client says that others may know.
                    job.client = client.filter(|client| job.agreed || viewer == Some(owner) || viewer == Some(client.account));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// What a page of another server says to one person alone: which of an artist's commissions are theirs.
pub fn mine(shown: &mut Page, answer: &Page, viewer: Id) {
    let all = |page: &Page| page.0.iter().filter_map(|block| match block { PageBlock::Commissions { jobs, .. } => Some(jobs.clone()), _ => None }).flatten().collect::<Vec<_>>();
    let theirs = all(answer);
    for block in &mut shown.0 {
        let PageBlock::Commissions { jobs, .. } = block else { continue };
        for job in jobs.iter_mut().filter(|job| job.client.is_none()) {
            job.client = theirs.iter().find(|one| one.id == job.id).and_then(|one| one.client.clone()).filter(|client| client.account == viewer);
        }
    }
}

/// Whether the artist of a page takes commissions, if they are one.
pub fn taking(page: &Page) -> Option<Taking> {
    page.0.iter().find_map(|block| match block { PageBlock::Commissions { taking, .. } => Some(*taking), _ => None })
}

/// The guestbook on someone's stored page: only people they follow, how long one waits, and the words it refuses.
pub async fn guestbook_of(db: &mut PgConnection, account: Id) -> Result<Option<(bool, u32, Vec<String>)>> {
    let page: Option<Option<Vec<u8>>> = sqlx::query_scalar("select page from profiles where account = $1").bind(account.0).fetch_optional(db).await?;
    Ok(read(page.flatten(), None).0.0.into_iter().find_map(|block| match block {
        PageBlock::Guestbook { followed, wait, words, .. } => Some((followed, wait, words)),
        _ => None,
    }))
}

/// What was written in someone's guestbook, the newest first. Without the block it is closed, and nothing shows.
pub async fn guestbook(app: &App, db: &mut PgConnection, who: &Who, account: Id, before: Option<i64>) -> Result<Answer> {
    if guestbook_of(db, account).await?.is_none() {
        return Err(Code::NotFound.into());
    }
    type Row = (Uuid, Uuid, String, i64);
    // Not from people whom the one who looks has blocked.
    let mut rows: Vec<Row> = sqlx::query_as("select g.id, g.by, g.text, g.at from guestbook g where g.account = $1 and g.at < $2 and not exists (select from blocks b where b.account = $3 and b.blocked = g.by) order by g.at desc, g.id limit $4")
        .bind(account.0).bind(before.unwrap_or(i64::MAX)).bind(who.account.0).bind(SIGNATURES as i64 + 1).fetch_all(&mut *db).await?;
    let more = rows.len() > SIGNATURES;
    rows.truncate(SIGNATURES);
    let by: Vec<Uuid> = rows.iter().map(|row| row.1).collect();
    let people: HashMap<Id, Person> = posts::persons(app, db, &by).await?.into_iter().map(|person| (person.account, person)).collect();
    let mut opens = Opens::new(app, who.account);
    let signatures: Vec<Signature> = rows.into_iter().filter_map(|(id, by, text, at)| Some(Signature { id: Id(id), by: people.get(&Id(by))?.clone(), at, text })).collect();
    signatures.iter().for_each(|one| opens.person(&one.by));
    Ok(Answer::Guestbook { signatures, more, files: opens.done() })
}
