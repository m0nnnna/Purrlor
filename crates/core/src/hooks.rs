//! The secret in a webhook's address.
use sha2::{Digest, Sha256};

/// A new one, and what the server is told of it: only its hash.
pub fn new_secret() -> (String, Vec<u8>) {
    let bytes: [u8; 32] = rand::random();
    let secret: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let hash = Sha256::digest(secret.as_bytes()).to_vec();
    (secret, hash)
}
