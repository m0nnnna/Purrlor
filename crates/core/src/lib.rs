//! What every Purrlor app shares. The [`Store`] is the app's own copy of what it has seen, the [`Engine`]
//! keeps it in step with the server and knows nothing of networks, and the [`Client`] connects the two.
#[cfg(not(target_family = "wasm"))]
mod client;
mod engine;
mod store;

#[cfg(not(target_family = "wasm"))]
pub use client::{Client, Options, Status};
pub use engine::{Engine, Verdict};
pub use purrlor_protocol as protocol;
pub use store::{Badge, Pending, Place, Shown, Store};
