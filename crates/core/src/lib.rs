//! What every Purrlor app shares. The [`Store`] is the app's own copy of what it has seen, the [`Engine`]
//! keeps it in step with the server and knows nothing of networks, and the [`Client`] connects the two.
mod around;
mod client;
mod engine;
mod hooks;
mod keys;
mod net;
mod old;
mod room;
mod secret;
mod store;
pub mod text;

pub use around::Writer;
pub use purrlor_protocol::names::{Called, Displays};
pub use client::{Client, Options, Status, ThreadShown};
pub use engine::{Engine, Privacy, Recovery, Verdict};
pub use hooks::new_secret;
pub use net::{now, sleep, within};
pub use old::{OldLine, OldPart, OldPiece, OldSaid, OldShelf, OldTake, OldTalk, old_id, old_ids, old_merge};
pub use room::Room;
pub use purrlor_protocol as protocol;
/// The store could not be read or written.
pub use rusqlite::Error as Broken;
pub use store::{Badge, Held, Pending, Place, Shown, Store};
