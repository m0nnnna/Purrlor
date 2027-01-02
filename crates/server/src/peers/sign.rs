//! How servers know each other's requests: signed with Ed25519 as in RFC 9421, over the method, the whole address
//! and what is in it, with a time and a value used once.
use axum::http::{HeaderMap, HeaderName, HeaderValue};
use data_encoding::{BASE64, HEXLOWER};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use sha2::{Digest, Sha256};

const COVERED: &str = r#"("@method" "@target-uri" "content-digest")"#;
const DIGEST: HeaderName = HeaderName::from_static("content-digest");
const INPUT: HeaderName = HeaderName::from_static("signature-input");
const SIGNATURE: HeaderName = HeaderName::from_static("signature");

pub fn digest(body: &[u8]) -> String {
    format!("sha-256=:{}:", BASE64.encode(&Sha256::digest(body)))
}

fn base(method: &str, address: &str, digest: &str, parameters: &str) -> String {
    format!("\"@method\": {method}\n\"@target-uri\": {address}\n\"content-digest\": {digest}\n\"@signature-params\": {parameters}")
}

/// The headers that sign a request. `who` is the name of the server it is from.
pub fn sign(key: &SigningKey, who: &str, method: &str, address: &str, body: &[u8], at: i64) -> HeaderMap {
    let (digest, nonce) = (digest(body), HEXLOWER.encode(&rand::random::<[u8; 16]>()));
    let parameters = format!("{COVERED};created={at};nonce=\"{nonce}\";keyid=\"{who}\"");
    let signature = key.sign(base(method, address, &digest, &parameters).as_bytes());
    let mut headers = HeaderMap::new();
    for (name, value) in [(DIGEST, digest), (INPUT, format!("purrlor={parameters}")), (SIGNATURE, format!("purrlor=:{}:", BASE64.encode(&signature.to_bytes())))] {
        headers.insert(name, HeaderValue::from_str(&value).expect("only plain letters"));
    }
    headers
}

/// What a request says about who signed it. Nothing of it is true before `good` says so.
pub struct Claim {
    pub who: String,
    pub nonce: String,
    pub at: i64,
    pub digest: String,
    parameters: String,
    signature: Signature,
}

/// Only the form `sign` makes is read. Anything else isn't from a Purrlor server.
pub fn read(headers: &HeaderMap) -> Option<Claim> {
    let one = |name: HeaderName| {
        let mut all = headers.get_all(name).iter();
        let value = all.next()?.to_str().ok()?;
        all.next().is_none().then_some(value)
    };
    let parameters = one(INPUT)?.strip_prefix("purrlor=")?;
    let rest = parameters.strip_prefix(COVERED)?.strip_prefix(";created=")?;
    let (at, rest) = rest.split_once(";nonce=\"")?;
    let (nonce, rest) = rest.split_once("\";keyid=\"")?;
    let who = rest.strip_suffix('"')?;
    if !(16..=64).contains(&nonce.len()) || !nonce.bytes().all(|byte| byte.is_ascii_alphanumeric()) || !is_domain(who) {
        return None;
    }
    let signature = BASE64.decode(one(SIGNATURE)?.strip_prefix("purrlor=:")?.strip_suffix(':')?.as_bytes()).ok()?;
    Some(Claim { who: who.into(), nonce: nonce.into(), at: at.parse().ok()?, digest: one(DIGEST)?.into(), parameters: parameters.into(), signature: Signature::from_slice(&signature).ok()? })
}

impl Claim {
    /// Whether this key signed this request.
    pub fn good(&self, key: &VerifyingKey, method: &str, address: &str) -> bool {
        key.verify_strict(base(method, address, &self.digest, &self.parameters).as_bytes(), &self.signature).is_ok()
    }
}

/// Whether a server can be called this: `purr.example`, or `localhost:8080` for trying things out.
pub fn is_domain(text: &str) -> bool {
    let (host, port) = text.split_once(':').map_or((text, None), |(host, port)| (host, Some(port)));
    let host = (1..=253).contains(&host.len()) && host.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b".-".contains(&byte)) && !host.starts_with(['.', '-']) && !host.ends_with(['.', '-']);
    host && port.is_none_or(|port| (1..=5).contains(&port.len()) && port.bytes().all(|byte| byte.is_ascii_digit()))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const AT: &str = "https://purr.example/api/v1/peer/ask";

    #[test]
    fn a_signature_is_for_one_request_from_one_server() {
        let key = SigningKey::from_bytes(&[1; 32]);
        let headers = sign(&key, "other.example", "POST", AT, b"hello", 1000);
        let claim = read(&headers).unwrap();
        assert_eq!((claim.who.as_str(), claim.at, claim.digest == digest(b"hello")), ("other.example", 1000, true));
        assert!(claim.good(&key.verifying_key(), "POST", AT));
        assert!(!claim.good(&key.verifying_key(), "GET", AT));
        assert!(!claim.good(&key.verifying_key(), "POST", "https://third.example/api/v1/peer/ask"));
        assert!(!claim.good(&SigningKey::from_bytes(&[2; 32]).verifying_key(), "POST", AT));
        // Any part changed on the way.
        for (name, from, to) in [("signature-input", "created=1000", "created=1001"), ("signature-input", "other.example", "thirds.example"), ("content-digest", "sha-256=:", "sha-256=:A")] {
            let mut headers = headers.clone();
            let changed = headers[name].to_str().unwrap().replace(from, to);
            headers.insert(HeaderName::from_static(name), changed.parse().unwrap());
            assert!(!read(&headers).is_some_and(|claim| claim.good(&key.verifying_key(), "POST", AT)), "{name} {to}");
        }
        // Not everything is covered.
        let mut less = headers.clone();
        less.insert(INPUT, r#"purrlor=("@method");created=1000;nonce="0123456789abcdef";keyid="other.example""#.parse().unwrap());
        assert!(read(&less).is_none());
        let mut twice = headers.clone();
        twice.append(INPUT, headers[INPUT].clone());
        assert!(read(&twice).is_none());
    }

    #[test]
    fn names_of_servers() {
        for good in ["purr.example", "localhost:8080", "a", "xn--e1afmkfd.example"] {
            assert!(is_domain(good), "{good}");
        }
        for bad in ["", "Purr.example", "purr.example/", "a b", ".a", "a.", "a:", "a:b", "a:123456", "a\"b", "a:1:2", "[::1]"] {
            assert!(!is_domain(bad), "{bad}");
        }
    }
}
