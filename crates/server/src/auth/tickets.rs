//! Things that are halfway: a sign-in waiting for its second step, a passkey being made. In memory, so a
//! restart means starting that sign-in again and nothing worse.
use std::{
    collections::HashMap,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use purrlor_protocol::{Code, Id};
use webauthn_rs::prelude::{DiscoverableAuthentication, PasskeyAuthentication, PasskeyRegistration};

use super::{new_token, sessions::Confirmed};
use crate::error::Result;

#[derive(Clone)]
pub enum Ticket {
    /// The password was right; a second step is due.
    Second(Id),
    /// Signing in with whichever passkey the person picks.
    AnyPasskey(Box<DiscoverableAuthentication>),
    /// Signing in with one of this account's passkeys, after its password.
    Passkey(Id, Box<PasskeyAuthentication>),
    /// Confirming it's you, with a passkey.
    StepUp(Id, Box<PasskeyAuthentication>),
    NewPasskey(Id, Box<PasskeyRegistration>),
    NewAuthenticator(Id, [u8; 20]),
    /// An app signing in through the browser: who, and the hash of what only that app knows.
    App(Id, Confirmed, [u8; 32]),
    /// Downloading everything of one's own, with the files if asked.
    Data(Id, bool),
}

#[derive(Default)]
pub struct Tickets(Mutex<HashMap<String, (Instant, Ticket)>>);

const GOOD_FOR: Duration = Duration::from_secs(5 * 60);

impl Tickets {
    pub fn issue(&self, ticket: Ticket) -> String {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if all.len() > 10_000 {
            all.retain(|_, (made, _)| made.elapsed() < GOOD_FOR);
        }
        let name = new_token();
        all.insert(name.clone(), (Instant::now(), ticket));
        name
    }

    /// Looks at a ticket and leaves it.
    pub fn see(&self, name: &str) -> Result<Ticket> {
        let all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let found = all.get(name).filter(|(made, _)| made.elapsed() < GOOD_FOR);
        found.map(|(_, ticket)| ticket.clone()).ok_or_else(|| Code::NotFound.into())
    }

    /// Uses a ticket up.
    pub fn take(&self, name: &str) -> Result<Ticket> {
        let found = self.0.lock().unwrap_or_else(PoisonError::into_inner).remove(name);
        found.filter(|(made, _)| made.elapsed() < GOOD_FOR).map(|(_, ticket)| ticket).ok_or_else(|| Code::NotFound.into())
    }
}
