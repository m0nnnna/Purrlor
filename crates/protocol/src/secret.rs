//! What encrypted DMs are made of, as the server sees them: `docs/protocol.md`, "DMs". `purrlor-core` makes
//! and reads what is inside.
use serde::{Deserialize, Serialize};
pub use serde_bytes::ByteBuf;

use crate::{Account, Id};

/// People in a group DM.
pub const MAX_DM: usize = 25;
/// The largest body of an encrypted message, in bytes. The longest text fits, with what is said of its files.
pub const MAX_BODY: usize = 128 * 1024;
/// The largest piece of what someone brought from the old server, and how many one account can keep.
pub const MAX_OLD: usize = 512 * 1024;
pub const MOST_OLD: usize = 2000;
/// The largest welcome to an MLS group.
pub const MAX_WELCOME: usize = 512 * 1024;
/// A device's one-time key packages on the server. An app adds some when fewer than [`LOW_PACKAGES`] are left.
pub const MAX_PACKAGES: usize = 100;
pub const LOW_PACKAGES: i64 = 20;

/// What makes a Space a DM: nobody runs it, and its messages are encrypted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dm {
    /// Between two people, for good. Nobody can be added.
    pub pair: bool,
    pub people: Vec<Account>,
}

/// An account's public keys, which its devices share the private halves of.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountKeys {
    pub account: Id,
    /// Ed25519. This is who they are: it signs the other key and each of their devices.
    pub identity: ByteBuf,
    /// X25519. The key to each message is sealed to this one, so their old messages stay readable.
    pub archive: ByteBuf,
    /// `identity` over `archive`.
    pub signed: ByteBuf,
}

/// One device of an account, and the account's word that it is one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub account: Id,
    pub session: Id,
    /// Ed25519. The device's own, which signs its messages and is its name in MLS groups.
    pub key: ByteBuf,
    pub identity: ByteBuf,
    /// `identity` over the rest.
    pub signed: ByteBuf,
}

/// The key to a message, for one person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seal {
    pub account: Id,
    /// The archive key it is sealed to.
    pub to: ByteBuf,
    pub sealed: ByteBuf,
}

/// A message's encrypted part.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Secret {
    /// Text and what is said of files, padded, under a key made for this message alone.
    pub body: ByteBuf,
    /// That key for each person in the DM. Someone reading gets only their own.
    pub seals: Vec<Seal>,
    /// That key for each device in the MLS group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mls: Option<Mls>,
    pub from: Device,
    /// `from.key` over what this message is and where it stands.
    pub signed: ByteBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mls {
    /// Which of the DM's groups. They are never changed, only followed by the next.
    pub group: i64,
    /// An MLS message to that group.
    pub message: ByteBuf,
    /// For the first message of a group: the way in, and every device the server named when it was made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starts: Option<Starts>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Starts {
    pub welcome: ByteBuf,
    pub sessions: Vec<Id>,
}

impl Secret {
    /// What an app keeps of one it has opened: who signed it.
    pub fn opened(&self) -> Self {
        let from = Device { key: ByteBuf::new(), signed: ByteBuf::new(), ..self.from.clone() };
        Self { body: ByteBuf::new(), seals: Vec::new(), mls: None, from, signed: ByteBuf::new() }
    }

    pub fn is_open(&self) -> bool {
        self.body.is_empty()
    }

    pub fn weight(&self) -> usize {
        let starts = self.mls.as_ref().and_then(|mls| mls.starts.as_ref()).map_or(0, |starts| starts.welcome.len() + starts.sessions.len() * 20);
        600 + self.body.len() + self.seals.iter().map(|seal| 100 + seal.sealed.len()).sum::<usize>() + self.mls.as_ref().map_or(0, |mls| mls.message.len()) + starts
    }

    /// As one person reading it needs it: with their own seal and no way into a group that has long begun.
    pub fn trim_for(&mut self, account: Id) {
        self.seals.retain(|seal| seal.account == account);
        if let Some(mls) = &mut self.mls {
            mls.starts = None;
        }
    }
}

/// Someone in a DM: their keys and devices.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonKeys {
    pub keys: AccountKeys,
    pub name: String,
    pub devices: Vec<DeviceKeys>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceKeys {
    pub device: Device,
    /// An MLS key package, if some were asked for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<ByteBuf>,
}

/// A device of one's own that asks for the account's secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asking {
    pub session: Id,
    pub app: String,
    pub at: i64,
    /// X25519, made for this. Its owner compares a code made from it on both devices.
    pub key: ByteBuf,
}

/// How an account's keys stand, for one of its own devices.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MyKeys {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keys: Option<AccountKeys>,
    /// The account's secret, which only the recovery key opens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup: Option<ByteBuf>,
    /// This session's device key, if the server has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<ByteBuf>,
    /// One-time key packages left.
    #[serde(default)]
    pub packages: i64,
    #[serde(default)]
    pub asking: Vec<Asking>,
    /// The account's secret, sealed to the key this session asked with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub given: Option<ByteBuf>,
    /// They brought messages from the old server.
    #[serde(default)]
    pub old: bool,
}
