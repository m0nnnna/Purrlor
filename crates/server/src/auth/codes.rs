//! Authenticator codes, recovery codes and the server's key.
use chacha20poly1305::{AeadInOut, KeyInit, XChaCha20Poly1305};
use hmac::{Hmac, Mac};
use sha1::Sha1;
use sha2::{Digest, Sha256};

pub fn sha256(what: &[u8]) -> [u8; 32] {
    Sha256::digest(what).into()
}

/// Encrypts something small for the database.
pub fn seal(key: &[u8; 32], plain: &[u8]) -> Vec<u8> {
    let nonce: [u8; 24] = rand::random();
    let mut sealed = plain.to_vec();
    XChaCha20Poly1305::new(key.into()).encrypt_in_place(&nonce.into(), b"", &mut sealed).expect("a few bytes always fit");
    [&nonce[..], &sealed].concat()
}

pub fn unseal(key: &[u8; 32], sealed: &[u8]) -> Option<Vec<u8>> {
    let (nonce, sealed) = sealed.split_first_chunk::<24>()?;
    let mut plain = sealed.to_vec();
    XChaCha20Poly1305::new(key.into()).decrypt_in_place(&(*nonce).into(), b"", &mut plain).ok()?;
    Some(plain)
}

/// The six digits an authenticator app shows for a 30-second step (RFC 6238).
fn code_at(secret: &[u8], step: i64) -> u32 {
    let mut mac = Hmac::<Sha1>::new_from_slice(secret).expect("any length is a key");
    mac.update(&step.to_be_bytes());
    let hash = mac.finalize().into_bytes();
    let at = usize::from(hash[19] & 15);
    let number = u32::from_be_bytes([hash[at], hash[at + 1], hash[at + 2], hash[at + 3]]) & 0x7fff_ffff;
    number % 1_000_000
}

/// Which step a code belongs to: now, or one either side for a clock that is a little off.
pub fn step_of(secret: &[u8], code: &str, seconds: i64) -> Option<i64> {
    let digits: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    if digits.len() != 6 || !digits.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let code: u32 = digits.parse().ok()?;
    let step = seconds / 30;
    (step - 1..=step + 1).find(|step| code_at(secret, *step) == code)
}

const LETTERS: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";

/// Something like `k3v9q-0zt7m`: 50 random bits, with no letters that look like others.
pub fn recovery_code() -> String {
    let mut code: String = rand::random::<[u8; 10]>().iter().map(|byte| char::from(LETTERS[usize::from(byte & 31)])).collect();
    code.insert(5, '-');
    code
}

/// How a recovery code is stored. Without the server's key, 50 bits could be guessed from a stolen copy.
pub fn hash_recovery(key: &[u8; 32], account: &[u8; 16], code: &str) -> Vec<u8> {
    let plain: String = code.to_lowercase().chars().filter(char::is_ascii_alphanumeric).map(|c| match c {
        'o' => '0',
        'i' | 'l' => '1',
        c => c,
    }).collect();
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("any length is a key");
    mac.update(b"recovery code");
    mac.update(account);
    mac.update(plain.as_bytes());
    mac.finalize().into_bytes().to_vec()
}

#[cfg(test)]
pub fn code_for_test(secret: &[u8], seconds: i64) -> String {
    format!("{:06}", code_at(secret, seconds / 30))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_standards_examples() {
        // RFC 6238, appendix B, its last six digits.
        for (seconds, code) in [(59, "287082"), (1111111109, "081804"), (1111111111, "050471"), (1234567890, "005924"), (2000000000, "279037"), (20000000000, "353130")] {
            assert_eq!(code_for_test(b"12345678901234567890", seconds), code);
        }
    }

    #[test]
    fn a_code_works_for_one_step_either_side() {
        let (secret, now) = (b"12345678901234567890", 1_000_000);
        for (then, found) in [(-60, false), (-30, true), (0, true), (30, true), (60, false)] {
            assert_eq!(step_of(secret, &code_for_test(secret, now + then), now).is_some(), found, "{then}");
        }
        let code = code_for_test(secret, now);
        assert!(step_of(secret, &format!("{} {}", &code[..3], &code[3..]), now).is_some(), "as apps show it");
        assert!(step_of(secret, "+12345", now).is_none() && step_of(secret, "", now).is_none());
    }

    #[test]
    fn sealed_things_open_only_with_the_key() {
        let sealed = seal(&[1; 32], b"secret");
        assert_eq!(unseal(&[1; 32], &sealed).as_deref(), Some(&b"secret"[..]));
        assert_eq!(unseal(&[2; 32], &sealed), None);
        assert_eq!(unseal(&[1; 32], &sealed[..20]), None);
    }

    #[test]
    fn a_recovery_code_can_be_typed_carelessly() {
        let hash = |code: &str| hash_recovery(&[1; 32], &[2; 16], code);
        assert_eq!(hash("k3v9q-0zt1m"), hash(" K3V9Q OZTLM "));
        assert_ne!(hash("k3v9q-0zt1m"), hash_recovery(&[1; 32], &[3; 16], "k3v9q-0zt1m"));
        assert_eq!(recovery_code().len(), 11);
    }
}
