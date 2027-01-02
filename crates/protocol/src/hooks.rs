//! Webhooks: addresses at which something that isn't a person writes into a channel.
use serde::{Deserialize, Serialize};

use crate::Id;

/// How many a channel can have.
pub const MAX_WEBHOOKS: i64 = 10;
/// How long a webhook's name can be, in characters.
pub const MAX_HOOK_NAME: usize = 80;

/// What wrote a message that no person wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hook {
    /// The webhook.
    pub id: Id,
    /// What it called itself this time.
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

impl Hook {
    /// Who such a message is by, which can't be anyone's name.
    pub fn author(domain: &str) -> String {
        format!("~webhook:{domain}")
    }
}

/// A webhook as those see it who look after the channel. Its secret is known to nobody but who made it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Webhook {
    pub id: Id,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Who made it, if that account is still there.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub by: String,
    pub at: i64,
}
