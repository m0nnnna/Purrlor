//! Messages brought from the old server: a copy for the person who brought it, sealed with the account's own
//! secret. The server keeps the pieces and can't read them.
use purrlor_protocol::{Action, Answer, Code, File, Id, MAX_OLD, Query};
use serde::{Deserialize, Serialize};

use crate::{client::Client, secret::sha};

/// What there is. It is kept as the piece with the account's own ID.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OldShelf {
    pub talks: Vec<OldTalk>,
}

/// One DM or private channel, as far as it has been brought.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OldTalk {
    /// The file it came in and its number there: bringing that file again goes on where it stopped.
    pub book: Id,
    pub number: u32,
    pub name: String,
    pub dm: bool,
    pub people: Vec<String>,
    pub pieces: Vec<OldPart>,
    /// Nothing of it is missing.
    pub whole: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OldPart {
    pub id: Id,
    /// When its first message was written.
    pub at: i64,
    pub count: u32,
}

/// Some messages, oldest first.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OldPiece {
    pub lines: Vec<OldLine>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OldLine {
    pub at: i64,
    pub by: String,
    #[serde(default)]
    pub me: bool,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<File>,
    /// Files that didn't come along, by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lost: Vec<String>,
}

/// The ID of a piece. The same one each time, so that one sent twice is there once.
pub fn old_id(book: Id, number: u32, piece: u32) -> Id {
    let words = [b"purrlor old piece 1", &book.0.as_bytes()[..], &number.to_be_bytes(), &piece.to_be_bytes()].concat();
    let mut half = [0; 16];
    half.copy_from_slice(&sha(&words)[..16]);
    Id(uuid::Builder::from_custom_bytes(half).into_uuid())
}

impl Client {
    /// `None` if nothing was brought. `forbidden` while this device can't open the account's messages.
    pub async fn old_shelf(&self) -> Result<Option<OldShelf>, Code> {
        self.old(self.me()?).await
    }

    pub async fn keep_shelf(&self, shelf: &OldShelf) -> Result<(), Code> {
        self.keep_old(self.me()?, shelf, vec![]).await
    }

    pub async fn old_piece(&self, id: Id) -> Result<Option<OldPiece>, Code> {
        self.old(id).await
    }

    pub async fn keep_piece(&self, id: Id, piece: &OldPiece) -> Result<(), Code> {
        let files = piece.lines.iter().flat_map(|line| &line.files).map(|file| file.media.clone()).collect();
        self.keep_old(id, piece, files).await
    }

    fn me(&self) -> Result<Id, Code> {
        self.account().ok().flatten().map(|account| account.id).ok_or(Code::SignedOut)
    }

    async fn old<T: serde::de::DeserializeOwned>(&self, id: Id) -> Result<Option<T>, Code> {
        let me = self.me()?;
        let Answer::Old { sealed } = self.get(Query::Old { id }).await? else { return Err(Code::ServerError) };
        let Some(sealed) = sealed else { return Ok(None) };
        self.whole(|whole| whole.read_own(me, id, &sealed)).ok_or(Code::Forbidden)?.map(Some).ok_or(Code::BadRequest)
    }

    async fn keep_old(&self, id: Id, what: &impl Serialize, files: Vec<String>) -> Result<(), Code> {
        let me = self.me()?;
        let sealed = self.whole(|whole| whole.seal_own(me, id, what)).ok_or(Code::Forbidden)?.ok_or(Code::Unknown)?;
        if sealed.len() > MAX_OLD {
            return Err(Code::TooLarge);
        }
        self.act_now(Action::OldKeep { id, sealed: sealed.into(), files }).await
    }
}
