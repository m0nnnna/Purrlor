//! Messages brought from the old Purrlor ("Move my messages" there): opening the file, and reading what came.
//! They are for the person who brought them only, sealed so that the server can't read them.
use std::{collections::BTreeSet, rc::Rc, time::Duration};

use dioxus::prelude::*;
use futures_channel::oneshot;
use purrlor_core::{Client, OldLine, OldPart, OldPiece, OldSaid, OldShelf, OldTake, OldTalk, Status, now, old_id, old_ids, old_merge, protocol::{Action, Code, File, Id}};
use serde::Deserialize;
use serde_json::json;

use crate::{chat::Text, host, dms::use_privacy, files::Files, page::{self, use_page}, state::{App, Ask, At, Open, use_app}, ui::{Avatar, Icon, Spinner}, upload::{self, Sending, use_uploads}, words};

/// What the button picks for, and the element whose files are encrypted and sent.
const PICK: &str = "bring";
const SENDER: &str = "bring-files";
/// How many pieces go before what there is so far is noted.
const NOTED: usize = 10;
/// How much goes into a piece that is put together here, as `page.js` cuts a file into them.
const PIECE: usize = 100;
const PIECE_BYTES: usize = 150_000;

#[derive(Clone, Copy)]
pub struct Olds {
    /// `None` until it was asked for.
    shelf: Signal<Option<Result<OldShelf, Code>>>,
    run: Signal<Option<Run>>,
    /// Whether the old Purrlor can still be read in, beside this one.
    beside: Signal<bool>,
}

/// Where that is, and where in it one's messages set out from.
pub const OLD_APP: &str = "/old/";
const OLD_MOVE: &str = "/old/?move";

/// Whether to offer the way to the old Purrlor.
pub fn use_beside() -> Signal<bool> {
    use_context::<Olds>().beside
}

/// How far bringing them has come.
#[derive(Debug, Clone, PartialEq, Default)]
struct Run {
    name: String,
    done: u64,
    total: u64,
    /// Files that didn't come along.
    lost: u64,
    stopped: bool,
    /// How it ended, and whether well.
    over: Option<(String, bool)>,
}

/// What the page read of the file, without the messages.
#[derive(Debug, Deserialize)]
struct Book {
    id: Id,
    /// When the file was made.
    #[serde(default)]
    at: i64,
    talks: Vec<BookTalk>,
}

#[derive(Debug, Clone, Deserialize)]
struct BookTalk {
    /// Older files don't say.
    #[serde(default)]
    room: String,
    name: String,
    dm: bool,
    people: Vec<String>,
    pieces: Vec<(i64, u32)>,
}

#[derive(Debug, Deserialize)]
struct BookLine {
    at: i64,
    by: String,
    #[serde(default)]
    me: bool,
    text: String,
    #[serde(default)]
    files: Vec<BookFile>,
    #[serde(default)]
    lost: Vec<String>,
    #[serde(default)]
    reacted: Vec<(String, Vec<String>)>,
}

#[derive(Debug, Clone, Deserialize)]
struct BookFile {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    from: u64,
    size: u64,
}

/// A line to bring, and the files that are still to come with it.
struct Line {
    line: OldLine,
    wanted: Vec<BookFile>,
}

/// A conversation that is being put together from several copies.
struct Web {
    one: OldTalk,
    pieces: Vec<OldPiece>,
    /// As the server has it on the list.
    noted: OldTalk,
    /// For new pieces.
    ids: Box<dyn Iterator<Item = Id>>,
}

pub fn provide() {
    let olds = use_context_provider(|| Olds { shelf: Signal::new(None), run: Signal::new(None), beside: Signal::new(false) });
    // It has the same address, so only a browser can get there.
    #[cfg(target_family = "wasm")]
    use_future(move || async move {
        let mut beside = olds.beside;
        if let Ok(about) = host::request("GET", "server", None).await {
            beside.set(about["old_app"] == true);
        }
    });
    let _ = olds;
}

/// Why it stopped before the end.
enum Stop {
    Asked,
    Failed(Code),
}

impl From<Code> for Stop {
    fn from(code: Code) -> Self {
        Self::Failed(code)
    }
}

async fn online(app: App) {
    while *app.status.peek() != Status::Online {
        purrlor_core::sleep(Duration::from_millis(500)).await;
    }
}

/// Asks again when what is in the way may pass. Everything sent here can be sent twice.
async fn patient<T>(app: App, work: impl AsyncFn(Rc<Client>) -> Result<T, Code>) -> Result<T, Code> {
    let mut tries = 0;
    loop {
        online(app).await;
        let client = app.now().ok_or(Code::SignedOut)?;
        match work(client).await {
            Err(Code::HomeOffline | Code::SlowDown | Code::ServerError) if tries < 8 => {
                tries += 1;
                purrlor_core::sleep(Duration::from_secs(tries.min(5))).await;
            }
            answer => return answer,
        }
    }
}

/// One conversation's messages at a time, from the page.
type Asked = CopyValue<Option<oneshot::Sender<Result<Vec<BookLine>, ()>>>>;

struct Bringer {
    app: App,
    olds: Olds,
    files: Signal<Vec<Sending>>,
    asked: Asked,
}

impl Bringer {
    fn change(&mut self, work: impl FnOnce(&mut Run)) {
        if let Some(run) = self.olds.run.write().as_mut() {
            work(run);
        }
    }

    fn go_on(&self) -> Result<(), Stop> {
        if self.olds.run.peek().as_ref().is_some_and(|run| !run.stopped) { Ok(()) } else { Err(Stop::Asked) }
    }

    async fn all(&mut self, book: &Book) -> Result<(), Stop> {
        let shelf = patient(self.app, async |client| client.old_shelf().await).await?.unwrap_or_default();
        for (number, talk) in book.talks.iter().cloned().enumerate() {
            let number = number as u32;
            self.change(|run| run.name.clone_from(&talk.name));
            let new = OldTalk { book: book.id, number, name: talk.name, dm: talk.dm, people: talk.people, pieces: vec![], whole: false, room: talk.room, made: book.at };
            let mut here = self.here(&shelf, &new, talk.pieces.len()).await?;
            let plain = match &here[..] {
                [] => true,
                [one] => one.is_as_in(book.id, number) || (one.whole && (one.book, one.number) == (book.id, number)),
                _ => false,
            };
            if !plain {
                self.weave(new, talk.pieces.len(), here).await?;
                continue;
            }
            // What an earlier try brought of it stays, and this goes on after that.
            let mut one = here.pop().unwrap_or(new);
            let there: u64 = one.pieces.iter().map(|part| u64::from(part.count)).sum();
            self.change(|run| run.done += there);
            if one.whole {
                continue;
            }
            for (piece, (at, count)) in talk.pieces.into_iter().enumerate().skip(one.pieces.len()) {
                let id = old_id(book.id, number, piece as u32);
                let lines = self.piece(number, piece).await?;
                patient(self.app, async |client| client.keep_piece(id, &lines).await).await?;
                one.pieces.push(OldPart { id, at, count });
                self.change(|run| run.done += u64::from(count));
                if one.pieces.len() % NOTED == 0 {
                    self.note(&one, &[]).await?;
                }
            }
            one.whole = true;
            self.note(&one, &[]).await?;
        }
        Ok(())
    }

    /// What was brought of a conversation before, from this file or another. More than one where that left copies beside
    /// each other, as it did once.
    async fn here(&mut self, shelf: &OldShelf, new: &OldTalk, pieces: usize) -> Result<Vec<OldTalk>, Stop> {
        let mut moments = BTreeSet::new();
        if shelf.talks.iter().any(|one| one.room.is_empty() || new.room.is_empty()) {
            for piece in 0..pieces {
                moments.extend(self.ask(new.number, piece).await?.into_iter().map(|one| one.line.at));
            }
        }
        let same = |one: &&OldTalk| (one.book, one.number) == (new.book, new.number) || one.is_same(new, |at| moments.contains(&at));
        Ok(shelf.talks.iter().filter(same).cloned().collect())
    }

    /// Puts what the file has of a conversation together with what is here of it, so that each message is there once. What
    /// is on the list is whole at any time, so this can be broken off and done again.
    async fn weave(&mut self, new: OldTalk, pieces: usize, here: Vec<OldTalk>) -> Result<(), Stop> {
        let ids = old_ids(new.book, new.number, here.iter().flat_map(|one| &one.pieces).map(|part| part.id).collect());
        let mut here = here.into_iter();
        let Some(one) = here.next() else { return Ok(()) };
        let mut web = Web { pieces: self.read(&one).await?, noted: one.clone(), one, ids: Box::new(ids) };
        for other in here {
            let pieces = self.read(&other).await?;
            // What can't be read can't be put anywhere else either.
            if pieces.iter().any(|piece| piece.lines.is_empty()) {
                continue;
            }
            let lines: Vec<Line> = pieces.into_iter().flat_map(|piece| piece.lines).map(|line| Line { line, wanted: vec![] }).collect();
            let newer = other.made > web.one.made;
            self.join(&mut web, &lines, newer, false).await?;
            web.one.made = web.one.made.max(other.made);
            self.note(&web.one, &[web.noted, other]).await?;
            web.noted = web.one.clone();
        }
        let mut lines = vec![];
        for piece in 0..pieces {
            lines.extend(self.ask(new.number, piece).await?);
        }
        let newer = new.made > web.one.made;
        self.join(&mut web, &lines, newer, true).await?;
        let Web { mut one, noted, .. } = web;
        if newer {
            (one.name, one.dm, one.people, one.made) = (new.name, new.dm, new.people, new.made);
        }
        if one.room.is_empty() {
            one.room = new.room;
        }
        (one.book, one.number, one.whole) = (new.book, new.number, true);
        Ok(self.note(&one, &[noted]).await?)
    }

    /// Adds what `lines` have and `web` doesn't. `count` says that they are the file's, for how far it is.
    async fn join(&mut self, web: &mut Web, lines: &[Line], newer: bool, count: bool) -> Result<(), Stop> {
        let said: Vec<OldSaid> = lines.iter().map(|Line { line, wanted }| OldSaid { at: line.at, me: line.me, text: &line.text, files: !(wanted.is_empty() && line.files.is_empty()) }).collect();
        let all = old_merge(&web.pieces, &said, newer);
        if count {
            let known = lines.len() - all.iter().flatten().filter(|take| take.new.is_some()).count();
            self.change(|run| run.done += known as u64);
        }
        let (parts, there) = (std::mem::take(&mut web.one.pieces), std::mem::take(&mut web.pieces));
        let (mut done, mut sent) = (Vec::with_capacity(parts.len()), 0);
        for (at, takes) in all.into_iter().enumerate() {
            let mut before = parts.get(at).cloned().zip(there.get(at));
            let same = takes.iter().all(|take| take.new.is_none());
            // One that can't be read stays where it is, too.
            if let Some((part, piece)) = before.take_if(|(_, piece)| same || piece.lines.is_empty()) {
                done.push(part);
                web.pieces.push(piece.clone());
            }
            if same {
                continue;
            }
            let mut left = takes.iter().filter(|take| take.there.is_some()).count();
            let mut takes = takes.into_iter().peekable();
            while takes.peek().is_some() {
                self.go_on()?;
                let (mut piece, mut size, mut new) = (OldPiece::default(), 0, 0);
                while let Some(take) = takes.next_if(|_| piece.lines.len() < PIECE && size < PIECE_BYTES) {
                    let line = self.take(&there, lines, take, newer).await?;
                    size += line.text.len() + 200 + 600 * line.files.len();
                    left -= usize::from(take.there.is_some());
                    new += u64::from(take.new.is_some());
                    piece.lines.push(line);
                }
                done.push(match before.take_if(|(_, before)| **before == piece) {
                    Some((part, _)) => part,
                    None => {
                        let (Some(id), Some(first)) = (web.ids.next(), piece.lines.first()) else { continue };
                        patient(self.app, async |client| client.keep_piece(id, &piece).await).await?;
                        sent += 1;
                        OldPart { id, at: first.at, count: piece.lines.len() as u32 }
                    }
                });
                web.pieces.push(piece);
                if count {
                    self.change(|run| run.done += new);
                }
                // Only what has every line that was there before goes on the list.
                if sent >= NOTED && left == 0 {
                    web.one.pieces = done.iter().chain(parts.iter().skip(at + 1)).cloned().collect();
                    self.note(&web.one, std::slice::from_ref(&web.noted)).await?;
                    web.noted = web.one.clone();
                    sent = 0;
                }
            }
        }
        web.one.pieces = done;
        Ok(())
    }

    /// One line of what is being put together.
    async fn take(&mut self, there: &[OldPiece], lines: &[Line], OldTake { there: old, new }: OldTake, newer: bool) -> Result<OldLine, Stop> {
        let old = old.and_then(|(piece, line)| there.get(piece)?.lines.get(line)).cloned();
        let new = new.and_then(|new| lines.get(new));
        match (old, new) {
            (Some(mut old), Some(new)) => {
                if old.files.is_empty() && !old.lost.is_empty() && !(new.wanted.is_empty() && new.line.files.is_empty()) {
                    OldLine { files: old.files, lost: old.lost, .. } = self.come(new).await?;
                }
                if newer {
                    old.text.clone_from(&new.line.text);
                    old.reacted.clone_from(&new.line.reacted);
                }
                Ok(old)
            }
            (Some(old), None) => Ok(old),
            (None, Some(new)) => self.come(new).await,
            (None, None) => Err(Code::BadRequest.into()),
        }
    }

    /// The pieces of a conversation that is here. One that can't be read is empty.
    async fn read(&mut self, one: &OldTalk) -> Result<Vec<OldPiece>, Stop> {
        let mut pieces = Vec::with_capacity(one.pieces.len());
        for part in &one.pieces {
            self.go_on()?;
            pieces.push(match patient(self.app, async |client| client.old_piece(part.id).await).await {
                Ok(piece) => piece.unwrap_or_default(),
                Err(Code::BadRequest) => OldPiece::default(),
                Err(code) => return Err(code.into()),
            });
        }
        Ok(pieces)
    }

    /// Notes what is there of one conversation, in the place of what `was` there of it. Another device may have noted
    /// something meanwhile.
    async fn note(&mut self, one: &OldTalk, was: &[OldTalk]) -> Result<(), Code> {
        let is = |there: &OldTalk| was.iter().chain([one]).any(|talk| (talk.book, talk.number) == (there.book, there.number));
        let shelf = patient(self.app, async |client| {
            let mut shelf = client.old_shelf().await?.unwrap_or_default();
            let at = shelf.talks.iter().position(is).unwrap_or(shelf.talks.len());
            shelf.talks.retain(|there| !is(there));
            shelf.talks.insert(at, one.clone());
            client.keep_shelf(&shelf).await?;
            Ok(shelf)
        }).await?;
        self.olds.shelf.set(Some(Ok(shelf)));
        // Only now is there nothing that leads to these.
        let kept: BTreeSet<Id> = one.pieces.iter().map(|part| part.id).collect();
        for part in was.iter().flat_map(|talk| &talk.pieces).filter(|part| !kept.contains(&part.id)) {
            let _ = patient(self.app, async |client| client.drop_piece(part.id).await).await;
        }
        Ok(())
    }

    /// A piece of the file, without what is in its files.
    async fn ask(&mut self, talk: u32, piece: usize) -> Result<Vec<Line>, Stop> {
        self.go_on()?;
        let (tell, told) = oneshot::channel();
        self.asked.set(Some(tell));
        page::call("bringPiece", &[json!(PICK), json!(talk), json!(piece)]);
        let lines = told.await.ok().and_then(Result::ok).ok_or(Code::BadRequest)?;
        Ok(lines.into_iter().map(|BookLine { at, by, me, text, files: wanted, lost, reacted }| Line { line: OldLine { at, by, me, text, files: vec![], lost, reacted }, wanted }).collect())
    }

    async fn piece(&mut self, talk: u32, piece: usize) -> Result<OldPiece, Stop> {
        let asked = self.ask(talk, piece).await?;
        let mut lines = Vec::with_capacity(asked.len());
        for line in &asked {
            lines.push(self.come(line).await?);
        }
        Ok(OldPiece { lines })
    }

    /// A line with its files, once they are here.
    async fn come(&mut self, Line { line, wanted }: &Line) -> Result<OldLine, Stop> {
        let mut line = line.clone();
        for file in wanted {
            match self.file(file).await? {
                Some(sent) => line.files.push(sent),
                None => {
                    self.change(|run| run.lost += 1);
                    line.lost.push(file.name.clone());
                }
            }
        }
        Ok(line)
    }

    /// Encrypts and sends one. `None` if this server won't have it.
    async fn file(&mut self, file: &BookFile) -> Result<Option<File>, Stop> {
        if file.size == 0 || file.size > upload::limit(self.app, false) {
            return Ok(None);
        }
        let mut failed = 0;
        loop {
            online(self.app).await;
            page::call("bringFile", &[json!(PICK), json!(SENDER), json!(file.from), json!(file.size), json!(file.name), json!(file.kind)]);
            let started = now();
            let again = loop {
                purrlor_core::sleep(Duration::from_millis(20)).await;
                let one = self.files.peek().first().cloned();
                let stop = self.go_on();
                match one {
                    Some(Sending { file: Some(sent), .. }) => {
                        self.files.write().clear();
                        return Ok(Some(sent));
                    }
                    Some(one) if one.failed.is_some() || stop.is_err() => {
                        page::call("unpick", &[json!(one.key)]);
                        self.files.write().clear();
                        stop?;
                        break !one.is_refused();
                    }
                    // The page looks at a video before it says that it has it.
                    None if now() - started > 30_000 => break true,
                    None => stop?,
                    Some(_) => {}
                }
            };
            failed += 1;
            if !again {
                return Ok(None);
            }
            if failed == 4 {
                return Err(Code::HomeOffline.into());
            }
            purrlor_core::sleep(Duration::from_secs(failed)).await;
        }
    }
}

/// Brings them while someone goes on using the app, and says how far it is.
#[component]
pub fn Bringing() -> Element {
    let app = use_app();
    let olds = use_context::<Olds>();
    let mut run = olds.run;
    let files = use_uploads(SENDER.into(), 1, true);
    let mut asked: Asked = use_hook(|| CopyValue::new(None));
    // What someone else moved in this browser, and who.
    let mut others = use_signal(|| None::<(Rc<Book>, String)>);
    // `left` is what the old Purrlor left here, rather than a file: it is there until all of it has come.
    let mut begin = move |book: Rc<Book>, left: bool| {
        let total: u64 = book.talks.iter().flat_map(|talk| &talk.pieces).map(|(_, count)| u64::from(*count)).sum();
        run.set(Some(Run { total, ..Run::default() }));
        spawn(async move {
            let end = Bringer { app, olds, files, asked }.all(&book).await;
            if left && end.is_ok() {
                page::call("dropMoved", &[]);
            }
            let again = if left { "It goes on the next time you open Purrlor." } else { "Open the same file again to go on." };
            let over = match end {
                Ok(()) => (match run.peek().as_ref().map_or(0, |run| run.lost) {
                    0 => "All your old messages are here.".to_owned(),
                    1 => "All your old messages are here. One file in them was too large or damaged.".to_owned(),
                    lost => format!("All your old messages are here. {lost} files in them were too large or damaged."),
                }, true),
                Err(Stop::Asked) => (format!("Stopped. {again}"), true),
                Err(Stop::Failed(Code::TooLarge)) => ("There is no more room for old messages here.".to_owned(), false),
                Err(Stop::Failed(code)) => (format!("Your old messages aren't all here. {} {again}", words::why(code)), false),
            };
            if let Some(run) = run.write().as_mut() {
                run.over = Some(over);
            }
        });
    };
    use_page("bring", PICK, move |news| {
        if !news["book"].is_null() {
            let Ok(book) = host::from_json::<Book>(&news["book"]) else { return app.say_bad("That file can't be read.") };
            let book = Rc::new(book);
            let Some(by) = news["by"].as_str().map(str::to_owned) else { return begin(book, false) };
            spawn(async move {
                let me = host::request("GET", "auth/me", None).await.unwrap_or_default();
                match me["was"].as_str() {
                    Some(was) if was.eq_ignore_ascii_case(&by) => begin(book, true),
                    _ => others.set(Some((book, by))),
                }
            });
        } else if news["piece"].is_array()  || news["gone"].is_boolean() {
            if let Some(tell) = asked.write().take() {
                let _ = tell.send(host::from_json(&news["piece"]).map_err(drop));
            }
        } else if let Some(why) = news["failed"].as_str() {
            app.say_bad(match why {
                "kind" => "That isn't a file from Move my messages.",
                "empty" => "There are no messages in that file.",
                _ => "That file can't be read.",
            });
        }
    });
    // What the old Purrlor left in this browser, as soon as this device can lock it away.
    let privacy = use_privacy();
    let ready = use_memo(move || privacy.read().known && privacy.read().open && (app.status)() == Status::Online);
    let mut looked = use_hook(|| CopyValue::new(false));
    use_effect(move || {
        if ready() && !looked() {
            looked.set(true);
            page::call("bringMoved", &[json!(PICK)]);
        }
    });
    let stop = move |_| {
        let over = run.peek().as_ref().is_none_or(|run| run.over.is_some());
        if over {
            run.set(None);
        } else if let Some(run) = run.write().as_mut() {
            run.stopped = true;
        }
    };
    rsx! {
        div { id: SENDER, "data-secret": "true", hidden: true }
        if let Some((book, by)) = others() {
            section { class: "bringing", "aria-label": "Someone's old messages",
                b { "{by} moved their messages in this browser. Are they yours?" }
                button { class: "link", r#type: "button", onclick: move |_| { others.set(None); begin(book.clone(), true); }, "Yes, bring them" }
                button { class: "link", r#type: "button", onclick: move |_| { others.set(None); page::call("dropMoved", &[]); }, "No, delete them" }
            }
        }
        if let Some(Run { name, done, total, stopped, over, .. }) = run() {
            section { class: "bringing", "aria-label": "Your old messages", "data-bad": if matches!(over, Some((_, false))) { "true" },
                if let Some((how, _)) = &over {
                    b { role: "status", "{how}" }
                    crate::social::To { at: At::Old(None), class: "link", "Read them" }
                } else {
                    b { "Bringing your old messages" }
                    progress { max: "{total}", value: "{done}", "aria-label": "{done} of {total} messages" }
                    span { class: "where", "{done} of {total} · {name}" }
                }
                button { class: "link", r#type: "button", disabled: stopped && over.is_none(), onclick: stop, if over.is_some() { "Close" } else { "Stop" } }
            }
        }
    }
}

/// In the settings, once this device can open the account's messages.
#[component]
pub fn Bring() -> Element {
    let app = use_app();
    let olds = use_context::<Olds>();
    let running = use_memo(move || olds.run.read().as_ref().is_some_and(|run| run.over.is_none()));
    let privacy = use_privacy();
    rsx! {
        section { class: "old-messages",
            h3 { "Messages from the old Purrlor" }
            if (olds.beside)() {
                p { class: "quiet", "Direct messages and encrypted channels don't come over by themselves: only you can read them. The old Purrlor reads them for you and brings them here." }
                a { class: "wide", href: OLD_MOVE, Icon { name: "upload" } "Bring them over" }
            }
            p { class: "quiet", if (olds.beside)() { "Or with a file:" } else { "Direct messages and encrypted channels don't come over by themselves." } " In the old Purrlor, open Settings, Your data, Move my messages, and then open the file it gives you here. Nobody but you can read what comes from it." }
            button { class: "wide", r#type: "button", disabled: running(), "data-pick": PICK, "data-one": "true", Icon { name: "upload" } if running() { "Bringing them…" } else { "Open the file" } }
            if privacy.read().old {
                button { class: "link", r#type: "button", onclick: move |_| { app.close(); app.go(At::Old(None)) }, "Read your old messages" }
            }
        }
    }
}

/// The list of what was brought.
#[component]
pub fn OldList(open: Option<u32>) -> Element {
    let app = use_app();
    let olds = use_context::<Olds>();
    let mut shelf = olds.shelf;
    let privacy = use_privacy();
    use_effect(move || {
        let privacy = privacy();
        // Also after another device brought some, or let them go.
        if privacy.open && (app.status)() == Status::Online {
            spawn(async move {
                let Some(client) = app.now() else { return };
                match client.old_shelf().await {
                    Ok(found) => shelf.set(Some(Ok(found.unwrap_or_default()))),
                    Err(code) if !matches!(*shelf.peek(), Some(Ok(_))) => shelf.set(Some(Err(code))),
                    Err(_) => {}
                }
            });
        }
    });
    let drop_all = move |_| app.show(Open::Ask(Ask {
        title: "Delete your old messages?".into(),
        text: "Everything you brought from the old Purrlor is deleted here, on all your devices. You can bring it again while you have the file.".into(),
        yes: "Delete them".into(),
        action: Action::OldDrop {},
    }));
    rsx! {
        nav { class: "channels", "aria-label": "Old messages",
            header {
                button { class: "plain", "aria-label": "Back to your direct messages", onclick: move |_| app.go(At::Dms), Icon { name: "back" } }
                h2 { "Old messages" }
            }
            div { class: "list",
                match &*shelf.read() {
                    _ if privacy.read().known && !privacy.read().open => rsx! { p { class: "quiet nobody", "This device can't open your messages yet. " button { class: "link", onclick: move |_| app.show(Open::Keys), "Unlock them" } } },
                    None if (app.status)() == Status::Online => rsx! { p { class: "quiet nobody", "Loading…" } },
                    None => rsx! { p { class: "quiet nobody", "These can only be read with a connection." } },
                    Some(Err(code)) => rsx! { p { class: "quiet nobody", role: "alert", {words::why(*code)} } },
                    Some(Ok(shelf)) if shelf.talks.is_empty() => rsx! { p { class: "quiet nobody", "Nothing was brought from the old Purrlor." } },
                    Some(Ok(shelf)) => rsx! {
                        for (at, talk) in shelf.talks.iter().enumerate() {
                            div { key: "{talk.book}-{talk.number}", class: "channel dm", "data-on": if open == Some(at as u32) { "true" },
                                button { "aria-current": if open == Some(at as u32) { "page" }, onclick: move |_| app.go(At::Old(Some(at as u32))),
                                    if talk.dm { Avatar { name: talk.name.clone(), small: true } } else { Icon { name: "lock" } }
                                    span { "{talk.name}" }
                                }
                            }
                        }
                        button { class: "link", onclick: drop_all, "Delete them all" }
                    },
                }
            }
        }
    }
}

/// One conversation, to read.
#[component]
pub fn OldTalkView(at: u32) -> Element {
    let app = use_app();
    let olds = use_context::<Olds>();
    let talk = use_memo(move || match &*olds.shelf.read() {
        Some(Ok(shelf)) => Some(shelf.talks.get(at as usize).cloned()),
        _ => None,
    });
    let Some(talk) = talk() else {
        return if matches!(*olds.shelf.read(), Some(Err(_))) { rsx! { main { class: "empty" } } } else { rsx! { main { class: "empty", Spinner {} } } };
    };
    let Some(talk) = talk else { return rsx! { main { class: "empty", h1 { "Not here" } p { "This conversation isn't among what you brought." } } } };
    let people = if talk.people.len() > 1 || !talk.dm { talk.people.join(", ") } else { String::new() };
    rsx! {
        main { class: "chat", "aria-label": "{talk.name}",
            header {
                if (app.narrow)() {
                    button { class: "plain", "aria-label": "Back to the list", onclick: move |_| app.go(At::Old(None)), Icon { name: "back" } }
                }
                h2 { Icon { name: "lock" } span { "{talk.name}" } }
                p { class: "topic", title: "{people}", "{people}" }
            }
            // Drawn anew once it was brought again, since its pieces are others then.
            for talk in [&talk] {
                Pages { key: "{talk.book}-{talk.number}", pieces: talk.pieces.clone(), whole: talk.whole }
            }
            p { class: "read-only", "From the old Purrlor. Only you can read this copy." }
        }
    }
}

#[component]
fn Pages(pieces: ReadSignal<Vec<OldPart>>, whole: bool) -> Element {
    let app = use_app();
    let list = use_hook(|| format!("old-{}", Id::new()));
    // The pieces that are drawn, oldest first, up to the newest there was when it was opened.
    let mut drawn = use_signal(Vec::<(usize, Rc<OldPiece>)>::new);
    let mut wants = use_signal(|| true);
    let mut busy = use_signal(|| false);
    let mut failed = use_signal(|| None::<Code>);
    let first = use_memo(move || drawn.read().first().map_or(pieces.read().len(), |(at, _)| *at));
    use_effect(move || {
        let online = (app.status)() == Status::Online;
        let next = first();
        if !wants() || busy() || failed().is_some() || next == 0 || !online {
            return;
        }
        let Some(id) = pieces.read().get(next - 1).map(|part| part.id) else { return };
        busy.set(true);
        spawn(async move {
            let Some(client) = app.now() else { return };
            match client.old_piece(id).await {
                Ok(piece) => {
                    drawn.write().insert(0, (next - 1, Rc::new(piece.unwrap_or_default())));
                    wants.set(false);
                }
                // Asked again once there is a connection.
                Err(Code::HomeOffline) => {}
                Err(code) => failed.set(Some(code)),
            }
            busy.set(false);
        });
    });
    use_page("keep", list.clone(), move |news| {
        if news["more"] == "older" {
            wants.set(true);
        }
    });
    let today = words::day(now());
    // Each piece with the last line of the one before, for whether a line follows it.
    rsx! {
        div { class: "timeline",
            div { id: "{list}", class: "scroller", tabindex: "0", role: "log", "aria-label": "Messages", "data-first": "{first() == 0}", "data-last": "true",
                div { class: "rows",
                    if let Some(code) = failed() {
                        div { class: "start", p { role: "alert", {words::why(code)} } button { class: "link", onclick: move |_| failed.set(None), "Try again" } }
                    } else if first() > 0 {
                        div { class: "start", p { if (app.status)() == Status::Online { "Loading…" } else { "The rest can only be read with a connection." } } }
                    } else if !whole {
                        div { class: "start", p { "Not all of this conversation has come yet." } }
                    }
                    for (at, piece) in drawn() {
                        Page { key: "{at}", piece: Shown(piece), today }
                    }
                }
            }
        }
    }
}

/// A piece is drawn once and never changes.
#[derive(Clone)]
struct Shown(Rc<OldPiece>);

impl PartialEq for Shown {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

#[component]
fn Page(piece: Shown, today: i64) -> Element {
    let mut before: Option<&OldLine> = None;
    rsx! {
        div { class: "piece",
            for (at, line) in piece.0.lines.iter().enumerate() {
                {
                    let day = before.is_none_or(|before| words::day(before.at) != words::day(line.at));
                    let follows = !day && before.is_some_and(|before| before.by == line.by && before.me == line.me && line.at - before.at < 5 * 60 * 1000);
                    before = Some(line);
                    rsx! {
                        div { key: "{at}", class: "line",
                            if day {
                                div { class: "day", role: "separator", span { {words::day_name(words::day(line.at), today)} } }
                            }
                            div { class: if follows { "row follows" } else { "row" },
                                if follows {
                                    time { class: "side", {words::clock(line.at)} }
                                } else {
                                    span { class: "face", Avatar { name: line.by.clone() } }
                                    div { class: "head", b { class: "name", "{line.by}" } time { {words::clock(line.at)} } }
                                }
                                if !line.text.is_empty() {
                                    Text { text: line.text.clone(), edited: false, marks: None }
                                }
                                if !line.files.is_empty() {
                                    Files { files: line.files.clone() }
                                }
                                for name in &line.lost {
                                    p { class: "text gone", "{name} didn't come along." }
                                }
                                if !line.reacted.is_empty() {
                                    p { class: "reactions",
                                        for (what, by) in &line.reacted {
                                            span { class: "reaction", title: by.join(", "), "{what} {by.len()}" }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// On the home page, while someone's messages are still over there.
#[component]
pub fn OldThere() -> Element {
    let app = use_app();
    let beside = use_beside();
    let privacy = use_privacy();
    let mut later = use_signal(move || app.note("old").is_some());
    let olds = use_context::<Olds>();
    let show = use_memo(move || beside() && privacy.read().known && !privacy.read().old && !later() && olds.run.read().is_none() && host::has_old());
    if !show() {
        return rsx! {};
    }
    rsx! {
        section { class: "newcomer old-there",
            h3 { "Bring your messages along" }
            p { "Everything else has moved here. Your direct messages and encrypted channels can only be read by you, so you bring them yourself: the old Purrlor does it with one button." }
            div { class: "row",
                a { class: "main", href: OLD_MOVE, "Bring them over" }
                button { class: "wide", r#type: "button", onclick: move |_| { app.set_note("old", "later"); later.set(true); }, "Not now" }
            }
        }
    }
}
