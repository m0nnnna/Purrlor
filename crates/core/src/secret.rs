//! The encryption of DMs that isn't MLS: an account's keys, what a message is locked in, the recovery key,
//! and the codes people compare. `docs/protocol.md`, "DMs", says what each is for.
use bip39::{Language, Mnemonic};
use chacha20poly1305::{ChaCha20Poly1305, KeyInit, aead::{Aead, Payload}};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use hkdf::Hkdf;
use openmls_rust_crypto::RustCrypto;
use openmls_traits::{crypto::OpenMlsCrypto, types::{HpkeAeadType, HpkeCiphertext, HpkeConfig, HpkeKdfType, HpkeKemType, HpkeKeyPair}};
use purrlor_protocol::{AccountKeys, ByteBuf, Device, Embed, File, Id, MAX_BODY, Poll, Seal, Secret, decode, encode};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub type Key = [u8; 32];

const HPKE: HpkeConfig = HpkeConfig(HpkeKemType::DhKem25519, HpkeKdfType::HkdfSha256, HpkeAeadType::ChaCha20Poly1305);
/// An X25519 public key, which every seal starts with.
const POINT: usize = 32;
/// The smallest body. Larger ones are the next power of two, so their size says little.
const PAD: usize = 256;
/// The most that fits into a message. Anything more is padded to [`MAX_BODY`], and with the lock's own bytes that is too much.
const ROOM: usize = MAX_BODY / 2 - 4;

pub fn random() -> Key {
    rand::random()
}

pub fn sha(bytes: &[u8]) -> Key {
    Sha256::digest(bytes).into()
}

fn derive(secret: &[u8], what: &str) -> Key {
    let mut key = [0; 32];
    let _ = Hkdf::<Sha256>::new(None, secret).expand(what.as_bytes(), &mut key);
    key
}

fn verified(key: &[u8], what: &[u8], signed: &[u8]) -> Option<()> {
    let key = VerifyingKey::from_bytes(key.try_into().ok()?).ok()?;
    key.verify_strict(what, &Signature::from_slice(signed).ok()?).ok()
}

/// With a key that is used once, so the number that must never come twice can be nothing.
fn lock(key: &Key, about: &[u8], text: &[u8]) -> Option<Vec<u8>> {
    ChaCha20Poly1305::new(key.into()).encrypt(&Default::default(), Payload { msg: text, aad: about }).ok()
}

fn unlock(key: &Key, about: &[u8], locked: &[u8]) -> Option<Vec<u8>> {
    ChaCha20Poly1305::new(key.into()).decrypt(&Default::default(), Payload { msg: locked, aad: about }).ok()
}

/// The two halves of an X25519 key made from a secret.
fn pair(secret: &[u8]) -> Option<HpkeKeyPair> {
    RustCrypto::default().derive_hpke_keypair(HPKE, secret).ok()
}

/// Locks something so that only who holds the other half of a public key can open it.
fn seal(to: &[u8], what: &str, about: &[u8], text: &[u8]) -> Option<ByteBuf> {
    let sealed = RustCrypto::default().hpke_seal(HPKE, to, what.as_bytes(), about, text).ok()?;
    Some([sealed.kem_output.as_slice(), sealed.ciphertext.as_slice()].concat().into())
}

fn unseal(with: &HpkeKeyPair, what: &str, about: &[u8], sealed: &[u8]) -> Option<Vec<u8>> {
    let (point, text) = sealed.split_at_checked(POINT)?;
    let sealed = HpkeCiphertext { kem_output: point.to_vec().into(), ciphertext: text.to_vec().into() };
    RustCrypto::default().hpke_open(HPKE, &sealed, &with.private, what.as_bytes(), about).ok()
}

/// The one secret an account's devices share. Everything else that is the account's is made from it.
pub struct Whole(pub Key);

impl Whole {
    fn identity(&self) -> SigningKey {
        SigningKey::from_bytes(&derive(&self.0, "purrlor identity 1"))
    }

    fn archive(&self) -> Option<HpkeKeyPair> {
        pair(&derive(&self.0, "purrlor archive 1"))
    }

    pub fn is(&self, identity: &[u8]) -> bool {
        self.identity().verifying_key().as_bytes() == identity
    }

    /// What everyone may know.
    pub fn public(&self, account: Id) -> Option<AccountKeys> {
        let (identity, archive) = (self.identity(), self.archive()?.public);
        let signed = identity.sign(&archive_words(account, &archive)).to_bytes();
        Some(AccountKeys { account, identity: identity.verifying_key().to_bytes().to_vec().into(), archive: archive.into(), signed: signed.to_vec().into() })
    }

    /// This account's word that a device is one of its own.
    pub fn vouch(&self, account: Id, session: Id, key: &SigningKey) -> Device {
        let (identity, key) = (self.identity(), key.verifying_key().to_bytes());
        let signed = identity.sign(&device_words(account, session, &key)).to_bytes();
        Device { account, session, key: key.to_vec().into(), identity: identity.verifying_key().to_bytes().to_vec().into(), signed: signed.to_vec().into() }
    }

    /// Seals something for this account alone. It can be sealed again as another text: each time has its own salt,
    /// and so its own key.
    pub fn seal_own(&self, account: Id, id: Id, what: &impl Serialize) -> Option<Vec<u8>> {
        let salt = random();
        let locked = lock(&self.own_key(&salt), &own_words(account, id), &encode(what))?;
        Some([&salt[..], &locked].concat())
    }

    pub fn read_own<T: serde::de::DeserializeOwned>(&self, account: Id, id: Id, sealed: &[u8]) -> Option<T> {
        let (salt, locked) = sealed.split_first_chunk()?;
        decode(&unlock(&self.own_key(salt), &own_words(account, id), locked)?).ok()
    }

    fn own_key(&self, salt: &Key) -> Key {
        derive(&[&derive(&self.0, "purrlor old messages 1")[..], salt].concat(), "purrlor old piece 1")
    }

    /// The key to a message, from the copy that was sealed to this account.
    pub fn unseal(&self, account: Id, message: Id, seals: &[Seal]) -> Option<Key> {
        let mine = seals.iter().find(|seal| seal.account == account)?;
        unseal(&self.archive()?, "purrlor seal 1", message.0.as_bytes(), &mine.sealed)?.try_into().ok()
    }
}

fn own_words(account: Id, id: Id) -> Vec<u8> {
    [&account.0.as_bytes()[..], id.0.as_bytes()].concat()
}

fn archive_words(account: Id, archive: &[u8]) -> Vec<u8> {
    [b"purrlor archive key 1", &account.0.as_bytes()[..], archive].concat()
}

fn device_words(account: Id, session: Id, key: &[u8]) -> Vec<u8> {
    [b"purrlor device 1", &account.0.as_bytes()[..], session.0.as_bytes(), key].concat()
}

/// Whether an account's keys belong together.
pub fn genuine(keys: &AccountKeys) -> bool {
    verified(&keys.identity, &archive_words(keys.account, &keys.archive), &keys.signed).is_some()
}

/// Whether an account says that a device is its own.
pub fn vouched(device: &Device) -> bool {
    verified(&device.identity, &device_words(device.account, device.session, &device.key), &device.signed).is_some()
}

/// What is inside a message.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Inside {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<Id>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<File>,
    /// What its links show, if its writer wants that. See [`purrlor_protocol::carried`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub embeds: Vec<Embed>,
    /// Whose thread it is in. The server is told too, so that it can count them, but this is what is believed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<Id>,
    /// What the text asks, without votes: those the server counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll: Option<Poll>,
}

impl Inside {
    /// Leaves out so much of the previews that the server takes the message: the pictures first, from the last one on.
    pub fn fit(&mut self) {
        while !self.embeds.is_empty() && encode(self).len() > ROOM {
            match self.embeds.iter_mut().rev().find(|embed| embed.image.is_some()) {
                Some(embed) => embed.image = None,
                None => drop(self.embeds.pop()),
            }
        }
    }
}

/// Where a message stands, which its writer signs too: it can't be passed off as another one.
#[derive(Clone, Copy)]
pub struct Stands {
    pub space: Id,
    pub channel: Id,
    pub message: Id,
    pub edited: bool,
}

/// What the writer's device signs. The key is part of it, so there is one text it can stand for.
fn message_words(at: Stands, from: &Device, body: &[u8], key: &Key) -> Vec<u8> {
    let ids = [at.space, at.channel, at.message, from.account, from.session];
    let mut words = b"purrlor message 1".to_vec();
    ids.iter().for_each(|id| words.extend(id.0.as_bytes()));
    words.push(at.edited.into());
    words.extend(sha(body));
    words.extend(sha(key));
    words
}

/// Encrypts a message for these people. The MLS part is for the caller to add: it carries the key.
pub fn close(at: Stands, inside: &Inside, from: Device, device: &SigningKey, people: &[AccountKeys]) -> Option<(Secret, Key)> {
    let (key, text) = (random(), encode(inside));
    let mut padded = u32::try_from(text.len()).ok()?.to_be_bytes().to_vec();
    padded.extend(text);
    padded.resize(padded.len().next_power_of_two().max(PAD), 0);
    let body = lock(&key, at.message.0.as_bytes(), &padded)?;
    let seals = people.iter().map(|person| {
        let sealed = seal(&person.archive, "purrlor seal 1", at.message.0.as_bytes(), &key)?;
        Some(Seal { account: person.account, to: person.archive.clone(), sealed })
    }).collect::<Option<_>>()?;
    let signed = device.sign(&message_words(at, &from, &body, &key)).to_bytes().to_vec().into();
    Some((Secret { body: body.into(), seals, mls: None, from, signed }, key))
}

/// Opens a message with its key. `None` too for one that isn't what its writer signed.
pub fn open(at: Stands, secret: &Secret, key: &Key) -> Option<Inside> {
    if !vouched(&secret.from) {
        return None;
    }
    verified(&secret.from.key, &message_words(at, &secret.from, &secret.body, key), &secret.signed)?;
    let padded = unlock(key, at.message.0.as_bytes(), &secret.body)?;
    let (length, text) = padded.split_first_chunk::<4>()?;
    decode(text.get(..u32::from_be_bytes(*length) as usize)?).ok()
}

/// A new recovery key, as the words to write down, and the account's secret locked with it.
pub fn recovery(secret: &Whole) -> Option<(String, ByteBuf)> {
    let entropy: [u8; 16] = rand::random();
    let words = Mnemonic::from_entropy_in(Language::English, &entropy).ok()?;
    // The key locks this one thing, ever: each backup has words of its own.
    let sealed = lock(&derive(&entropy, "purrlor recovery 1"), b"", &secret.0)?;
    Some((words.to_string(), sealed.into()))
}

/// The account's secret, from the words. `None` if they aren't the ones.
pub fn recover(words: &str, sealed: &[u8]) -> Option<Whole> {
    let words = words.split(|letter: char| !letter.is_alphabetic()).filter(|word| !word.is_empty()).map(str::to_lowercase).collect::<Vec<_>>().join(" ");
    let entropy = Mnemonic::parse_in_normalized(Language::English, &words).ok()?.to_entropy();
    let secret = unlock(&derive(&entropy, "purrlor recovery 1"), b"", sealed)?;
    Some(Whole(secret.try_into().ok()?))
}

/// The public half of what a new device asks with.
pub fn asking(secret: &Key) -> Option<ByteBuf> {
    Some(pair(secret)?.public.into())
}

const LETTERS: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

/// What a new device shows and an old one is told, so that nobody else's key is taken for it. It is short, so
/// it is made to be slow: finding another key with the same one takes longer than anyone has.
pub fn code(key: &[u8]) -> Option<String> {
    let mut found = [0; 10];
    let slow = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, argon2::Params::new(19 * 1024, 2, 1, Some(10)).ok()?);
    slow.hash_password_into(key, b"purrlor device code 1", &mut found).ok()?;
    let letters: String = found.iter().map(|byte| LETTERS[usize::from(byte % 32)] as char).collect();
    Some(format!("{}-{}", &letters[..5], &letters[5..]))
}

pub fn same_code(typed: &str, code: &str) -> bool {
    let plain = |text: &str| text.chars().filter(char::is_ascii_alphanumeric).map(|letter| letter.to_ascii_uppercase()).collect::<String>();
    plain(typed) == plain(code)
}

/// Gives the account's secret to a device that asked with this key.
pub fn give(secret: &Whole, account: Id, to: &[u8]) -> Option<ByteBuf> {
    seal(to, "purrlor give 1", account.0.as_bytes(), &secret.0)
}

pub fn take(asked: &Key, account: Id, given: &[u8]) -> Option<Whole> {
    Some(Whole(unseal(&pair(asked)?, "purrlor give 1", account.0.as_bytes(), given)?.try_into().ok()?))
}

/// What two people see the same of if nobody stands between them: 40 digits of both their keys.
pub fn compare(mine: &[u8], theirs: &[u8]) -> String {
    let (first, second) = if mine < theirs { (mine, theirs) } else { (theirs, mine) };
    let hash = Sha256::digest([b"purrlor compare 1", first, second].concat());
    let groups = hash.as_chunks::<4>().0.iter().map(|part| u32::from_be_bytes(*part) % 100_000);
    groups.map(|group| format!("{group:05}")).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn previews_make_room_for_the_message() {
        let picture = |length: usize| Some(File { media: "x".repeat(length), ..File::default() });
        let with = |text: usize, pictures: &[usize]| Inside { text: "x".repeat(text), embeds: pictures.iter().map(|length| Embed { title: "A cat".into(), image: picture(*length), ..Embed::default() }).collect(), ..Inside::default() };
        let whole = Whole(random());
        let device = SigningKey::from_bytes(&random());
        let at = Stands { space: Id::new(), channel: Id::new(), message: Id::new(), edited: false };
        // How many previews are left, and how many of them with a picture.
        for (text, pictures, left) in [(100, &[40_000; 3][..], (3, 1)), (100, &[18_000; 3], (3, 3)), (32_000, &[40_000], (1, 0)), (100, &[], (0, 0)), (65_500, &[10], (0, 0))] {
            let mut inside = with(text, pictures);
            inside.fit();
            assert_eq!((inside.embeds.len(), inside.embeds.iter().filter(|embed| embed.image.is_some()).count()), left, "{text} {pictures:?}");
            let (secret, _) = close(at, &inside, whole.vouch(Id::new(), Id::new(), &device), &device, &[]).unwrap();
            assert!(secret.body.len() <= MAX_BODY, "{text} {pictures:?}");
        }
    }

    #[test]
    fn a_message_opens_for_whom_it_is_and_only_as_it_was_written() {
        let (mochi, luna, tofu) = (Whole(random()), Whole(random()), Whole(random()));
        let (me, her) = (Id::new(), Id::new());
        let device = SigningKey::from_bytes(&random());
        let from = mochi.vouch(me, Id::new(), &device);
        let at = Stands { space: Id::new(), channel: Id::new(), message: Id::new(), edited: false };
        let inside = Inside { text: "a nap at three".into(), reply: Some(Id::new()), ..Inside::default() };
        let people = [mochi.public(me).unwrap(), luna.public(her).unwrap()];
        assert!(people.iter().all(genuine) && vouched(&from));
        let (secret, key) = close(at, &inside, from, &device, &people).unwrap();
        assert_eq!(secret.body.len(), 256 + 16);
        for (who, whole) in [(me, &mochi), (her, &luna)] {
            let found = whole.unseal(who, at.message, &secret.seals).unwrap();
            assert_eq!(open(at, &secret, &found).unwrap(), inside);
        }
        assert!(tofu.unseal(her, at.message, &secret.seals).is_none());

        // Somewhere else, as an edit, by another device, or changed.
        for other in [Stands { space: Id::new(), ..at }, Stands { channel: Id::new(), ..at }, Stands { message: Id::new(), ..at }, Stands { edited: true, ..at }] {
            assert!(open(other, &secret, &key).is_none());
        }
        let mut stolen = secret.clone();
        stolen.from = luna.vouch(her, Id::new(), &SigningKey::from_bytes(&random()));
        let mut unvouched = secret.clone();
        unvouched.from.identity = people[1].identity.clone();
        let mut changed = secret.clone();
        changed.body[3] ^= 1;
        for wrong in [&stolen, &unvouched, &changed] {
            assert!(open(at, wrong, &key).is_none());
        }
        assert!(open(at, &secret, &random()).is_none());
    }

    #[test]
    fn the_size_says_little() {
        let whole = Whole(random());
        let (me, device) = (Id::new(), SigningKey::from_bytes(&random()));
        let at = Stands { space: Id::new(), channel: Id::new(), message: Id::new(), edited: false };
        let size = |count| {
            let inside = Inside { text: "x".repeat(count), ..Inside::default() };
            close(at, &inside, whole.vouch(me, Id::new(), &device), &device, &[]).unwrap().0.body.len() - 16
        };
        assert_eq!([size(1), size(200), size(300), size(4000)], [256, 256, 512, 4096]);
    }

    #[test]
    fn the_words_bring_the_secret_back() {
        let whole = Whole(random());
        let (words, sealed) = recovery(&whole).unwrap();
        assert_eq!(words.split(' ').count(), 12);
        let typed = format!("  {} ", words.to_uppercase().replace(' ', ",\n "));
        assert_eq!(recover(&typed, &sealed).unwrap().0, whole.0);
        let (others, _) = recovery(&whole).unwrap();
        assert!(recover(&others, &sealed).is_none() && recover("nap nap nap", &sealed).is_none() && recover("", &sealed).is_none());
    }

    #[test]
    fn a_device_is_given_the_secret_by_its_code() {
        let (whole, asked, me) = (Whole(random()), random(), Id::new());
        let key = asking(&asked).unwrap();
        let shown = code(&key).unwrap();
        assert!(shown.len() == 11 && same_code(&shown.to_lowercase().replace('-', " "), &shown));
        assert_ne!(code(&asking(&random()).unwrap()).unwrap(), shown);
        let given = give(&whole, me, &key).unwrap();
        assert_eq!(take(&asked, me, &given).unwrap().0, whole.0);
        assert!(take(&random(), me, &given).is_none() && take(&asked, Id::new(), &given).is_none());
    }

    #[test]
    fn both_see_the_same_digits() {
        let (a, b) = (random(), random());
        assert_eq!(compare(&a, &b), compare(&b, &a));
        assert_eq!(compare(&a, &b).len(), 47);
        assert_ne!(compare(&a, &b), compare(&a, &random()));
    }
}
