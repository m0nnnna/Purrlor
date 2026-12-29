//! What this device holds for DMs: the account's secret, its own key, and an MLS group for each DM. It is
//! kept in the store, and written together with what was read with it.
use std::{collections::{BTreeMap, BTreeSet, HashMap}, sync::PoisonError};

use ed25519_dalek::SigningKey;
use openmls::prelude::{tls_codec::{Deserialize as _, Serialize as _}, *};
use openmls_basic_credential::SignatureKeyPair;
use openmls_memory_storage::MemoryStorage;
use openmls_rust_crypto::RustCrypto;
use openmls_traits::{OpenMlsProvider, types::SignatureScheme};
use purrlor_protocol::{AccountKeys, ByteBuf, Device, Id, Mls, PersonKeys, Secret, Starts, decode, encode};
use serde::{Deserialize, Serialize};

use crate::secret::{Inside, Key, Stands, Whole, close, open, random, sha, vouched};

const SUITE: Ciphersuite = Ciphersuite::MLS_128_DHKEMX25519_CHACHA20POLY1305_SHA256_Ed25519;
const DAY: i64 = 24 * 60 * 60 * 1000;
/// A group goes on for this long. The next one has new keys throughout.
const GROUP: i64 = 7 * DAY;
/// A device's key and its packages do for this long. The packages would be too old after 84 days.
const DEVICE: i64 = 60 * DAY;
/// How many packages a device leaves with the server.
pub const PACKAGES: i64 = 40;
/// How many go in one frame. A line that keeps breaking would never let all of them through at once.
pub const SOME: usize = 4;

/// Where in the store everything but the MLS library's own things are.
const STATE: &[u8] = b"state";

#[derive(Default)]
struct Kit {
    crypto: RustCrypto,
    storage: MemoryStorage,
}

impl OpenMlsProvider for Kit {
    type CryptoProvider = RustCrypto;
    type RandProvider = RustCrypto;
    type StorageProvider = MemoryStorage;

    fn storage(&self) -> &MemoryStorage {
        &self.storage
    }

    fn crypto(&self) -> &RustCrypto {
        &self.crypto
    }

    fn rand(&self) -> &RustCrypto {
        &self.crypto
    }
}

/// This device.
#[derive(Clone, Serialize, Deserialize)]
struct Own {
    session: Id,
    key: Key,
    made: i64,
}

/// A device as a group knows it.
type Named = (Id, ByteBuf);

#[derive(Clone, Serialize, Deserialize)]
struct Group {
    number: i64,
    id: ByteBuf,
    at: i64,
    /// Tells this group from another that was given the same number.
    welcome: Key,
    devices: BTreeSet<Named>,
}

#[derive(Default, Serialize, Deserialize)]
struct State {
    secret: Option<Key>,
    /// The secret to go on with once the server has taken it.
    next: Option<Key>,
    /// What this device asked the others with, and the code it shows for it.
    ask: Option<(Key, String)>,
    own: Option<Own>,
    groups: BTreeMap<Id, Group>,
}

/// How a message's key goes to the other devices.
pub enum Way {
    /// There are none, or one of them can't be reached so.
    None,
    Mls(Mls),
    /// First their key packages are needed.
    Claim,
}

/// What the server said of a DM's people, as far as it is right.
pub struct Known {
    pub people: Vec<PersonKeys>,
    pub group: i64,
    pub claimed: bool,
    /// Nothing of it was left out. A group has to be for all the devices the server names.
    pub all: bool,
}

pub struct Keys {
    kit: Kit,
    state: State,
    saved: HashMap<Vec<u8>, Vec<u8>>,
    account: Option<Id>,
    /// Another tab of the same browser has the groups, and two can't use them.
    pub second: bool,
    /// How many messages were opened over MLS, and how many with the copy sealed to the account.
    pub opened: (u64, u64),
}

impl Keys {
    pub fn load(account: Option<Id>, saved: HashMap<Vec<u8>, Vec<u8>>, second: bool) -> Self {
        let state = saved.get(STATE).and_then(|bytes| decode(bytes).ok()).unwrap_or_default();
        let kit = Kit::default();
        let mls = saved.iter().filter(|(key, _)| key.first() == Some(&b'm')).map(|(key, value)| (key[1..].to_vec(), value.clone())).collect();
        *kit.storage.values.write().unwrap_or_else(PoisonError::into_inner) = mls;
        Self { kit, state, saved, account, second, opened: (0, 0) }
    }

    pub fn account(&self) -> Option<Id> {
        self.account
    }

    /// What has changed since last asked, to be stored: names, and values or nothing.
    pub fn changes(&mut self) -> Vec<(Vec<u8>, Option<Vec<u8>>)> {
        let state = encode(&self.state);
        let mls = self.kit.storage.values.read().unwrap_or_else(PoisonError::into_inner);
        let named = |key: &Vec<u8>| [b"m", &key[..]].concat();
        let mut found = Vec::new();
        for (key, value) in mls.iter().map(|(key, value)| (named(key), value)).chain([(STATE.to_vec(), &state)]) {
            if self.saved.get(&key) != Some(value) {
                self.saved.insert(key.clone(), value.clone());
                found.push((key, Some(value.clone())));
            }
        }
        let gone: Vec<Vec<u8>> = self.saved.keys().filter(|key| key[..] != *STATE && !mls.contains_key(&key[1..])).cloned().collect();
        for key in gone {
            self.saved.remove(&key);
            found.push((key, None));
        }
        found
    }

    /// The last changes were not stored after all.
    pub fn unsaved(&mut self) {
        self.saved.values_mut().for_each(Vec::clear);
    }

    pub fn whole(&self) -> Option<Whole> {
        self.state.secret.map(Whole)
    }

    pub fn is_open(&self) -> bool {
        self.state.secret.is_some()
    }

    /// Goes on with this secret. What was made under another is of no use any more.
    pub fn set_secret(&mut self, secret: Option<Key>) {
        if self.state.secret != secret {
            self.state.secret = secret;
            self.new_device();
        }
        if secret.is_some() {
            (self.state.next, self.state.ask) = (None, None);
        }
    }

    pub fn next(&self) -> Option<Whole> {
        self.state.next.map(Whole)
    }

    /// Makes the secret to start over with.
    pub fn make_next(&mut self) -> Whole {
        let next = random();
        self.state.next = Some(next);
        Whole(next)
    }

    pub fn ask(&self) -> Option<&(Key, String)> {
        self.state.ask.as_ref()
    }

    pub fn set_ask(&mut self, ask: Option<(Key, String)>) {
        self.state.ask = ask;
    }

    fn new_device(&mut self) {
        self.state.own = None;
        self.state.groups.clear();
        self.kit = Kit::default();
    }

    /// What the server should have of this device in this session. Makes it a key if it has none, or an old one.
    pub fn device(&mut self, session: Id, now: i64) -> Option<Device> {
        let whole = self.whole()?;
        let good = |own: &Own| own.session == session && (self.second || now - own.made < DEVICE);
        if !self.state.own.as_ref().is_some_and(good) {
            if self.second {
                return None;
            }
            self.new_device();
            self.state.own = Some(Own { session, key: random(), made: now });
        }
        Some(whole.vouch(self.account?, session, &self.signing()?))
    }

    fn signing(&self) -> Option<SigningKey> {
        self.state.own.as_ref().map(|own| SigningKey::from_bytes(&own.key))
    }

    fn signer(&self) -> Option<SignatureKeyPair> {
        let key = self.signing()?;
        Some(SignatureKeyPair::from_raw(SignatureScheme::ED25519, key.to_bytes().to_vec(), key.verifying_key().to_bytes().to_vec()))
    }

    fn named(device: &Device) -> CredentialWithKey {
        CredentialWithKey { credential: BasicCredential::new(encode(device)).into(), signature_key: device.key[..].into() }
    }

    /// Key packages for the server to give to those who start a group: some to use once, or one for when they
    /// run out.
    pub fn packages(&self, device: &Device, last: bool) -> Option<Vec<ByteBuf>> {
        let signer = self.signer()?;
        let make = |last: bool| {
            let builder = KeyPackage::builder();
            let builder = if last { builder.mark_as_last_resort() } else { builder };
            let made = builder.build(SUITE, &self.kit, &signer, Self::named(device)).ok()?;
            Some(ByteBuf::from(made.key_package().tls_serialize_detached().ok()?))
        };
        (0..if last { 1 } else { SOME }).map(|_| make(last)).collect()
    }

    /// Encrypts a message. `None` if it can't be done now.
    pub fn close(&self, at: Stands, inside: &Inside, session: Id, people: &[PersonKeys]) -> Option<(Secret, Key)> {
        let (whole, key) = (self.whole()?, self.signing()?);
        let people: Vec<AccountKeys> = people.iter().map(|person| person.keys.clone()).collect();
        close(at, inside, whole.vouch(self.account?, session, &key), &key, &people)
    }

    /// Hands a message's key to every device there is, in a group made for just those.
    pub fn send(&mut self, space: Id, session: Id, known: &mut Known, key: &Key, now: i64) -> Way {
        let all: BTreeSet<Named> = known.people.iter().flat_map(|person| &person.devices).map(|other| (other.device.session, other.device.key.clone())).collect();
        if self.second || !known.all || all.iter().all(|(other, _)| *other == session) {
            return Way::None;
        }
        let goes_on = self.state.groups.get(&space).is_some_and(|group| group.number == known.group && group.devices == all && now - group.at < GROUP);
        if goes_on && let Some(message) = self.say(space, key) {
            return Way::Mls(Mls { group: known.group, message, starts: None });
        }
        if !known.claimed {
            return Way::Claim;
        }
        let Some(welcome) = self.start(space, session, known, all, now) else { return Way::None };
        let Some(message) = self.say(space, key) else { return Way::None };
        known.group += 1;
        // Those packages are used up.
        known.claimed = false;
        let sessions = known.people.iter().flat_map(|person| &person.devices).map(|other| other.device.session).collect();
        Way::Mls(Mls { group: known.group, message, starts: Some(Starts { welcome, sessions }) })
    }

    fn say(&self, space: Id, key: &Key) -> Option<ByteBuf> {
        let mut group = self.group(space)?;
        let message = group.create_message(&self.kit, &self.signer()?, key).ok()?;
        Some(message.tls_serialize_detached().ok()?.into())
    }

    fn group(&self, space: Id) -> Option<MlsGroup> {
        let id = GroupId::from_slice(&self.state.groups.get(&space)?.id);
        MlsGroup::load(self.kit.storage(), &id).ok()?
    }

    fn start(&mut self, space: Id, session: Id, known: &Known, devices: BTreeSet<Named>, now: i64) -> Option<ByteBuf> {
        let packages = known.people.iter().flat_map(|person| &person.devices).filter(|other| other.device.session != session).map(|other| {
            let package = KeyPackageIn::tls_deserialize_exact(&other.package.as_ref()?[..]).ok()?.validate(&self.kit.crypto, ProtocolVersion::Mls10).ok()?;
            let leaf = package.leaf_node();
            // It has to be the device the account vouches for, and no other.
            (device_of(leaf.credential())? == other.device && leaf.signature_key().as_slice() == &other.device.key[..]).then_some(package)
        }).collect::<Option<Vec<_>>>()?;
        let me = known.people.iter().flat_map(|person| &person.devices).find(|other| other.device.session == session)?;
        let signer = self.signer()?;
        let id = GroupId::from_slice(&[&space.0.as_bytes()[..], &random()[..16]].concat());
        let config = MlsGroupCreateConfig::builder().ciphersuite(SUITE).use_ratchet_tree_extension(true).sender_ratchet_configuration(patience()).build();
        let mut group = MlsGroup::new_with_group_id(&self.kit, &signer, &config, id.clone(), Self::named(&me.device)).ok()?;
        let made = group.add_members(&self.kit, &signer, &packages).ok().and_then(|(_, welcome, _)| {
            group.merge_pending_commit(&self.kit).ok()?;
            welcome.tls_serialize_detached().ok()
        });
        let Some(welcome) = made else {
            let _ = group.delete(self.kit.storage());
            return None;
        };
        self.set_group(space, Group { number: known.group + 1, id: id.as_slice().to_vec().into(), at: now, welcome: sha(&welcome), devices });
        Some(welcome.into())
    }

    /// There is one for each DM. What was written in the one before is read or can be read with its seal.
    fn set_group(&mut self, space: Id, group: Group) {
        if let Some(mut old) = self.group(space) {
            let _ = old.delete(self.kit.storage());
        }
        self.state.groups.insert(space, group);
    }

    /// Goes into the group someone made for this device.
    pub fn join(&mut self, space: Id, number: i64, starts: &Starts, session: Id, now: i64) -> Option<()> {
        let welcome = sha(&starts.welcome);
        let there = self.state.groups.get(&space).is_some_and(|group| group.number == number && group.welcome == welcome);
        if self.second || there || !starts.sessions.contains(&session) {
            return None;
        }
        let MlsMessageBodyIn::Welcome(way) = MlsMessageIn::tls_deserialize_exact(&starts.welcome[..]).ok()?.extract() else { return None };
        let config = MlsGroupJoinConfig::builder().use_ratchet_tree_extension(true).sender_ratchet_configuration(patience()).build();
        let mut group = StagedWelcome::new_from_welcome(&self.kit, &config, way, None).ok()?.into_group(&self.kit).ok()?;
        let devices = group.members().map(|member| {
            let device = device_of(&member.credential)?;
            (vouched(&device) && member.signature_key == device.key[..]).then_some((device.session, device.key))
        }).collect::<Option<BTreeSet<_>>>();
        let Some(devices) = devices.filter(|_| group.group_id().as_slice().starts_with(space.0.as_bytes())) else {
            let _ = group.delete(self.kit.storage());
            return None;
        };
        let id = group.group_id().as_slice().to_vec().into();
        self.set_group(space, Group { number, id, at: now, welcome, devices });
        Some(())
    }

    /// Whether this device is in that group of a DM.
    pub fn is_in(&self, space: Id, number: i64) -> bool {
        self.state.groups.get(&space).is_some_and(|group| group.number == number)
    }

    /// Opens a message: with what came over MLS, or else with the copy that was sealed to the account.
    pub fn open(&mut self, at: Stands, secret: &Secret) -> Option<Inside> {
        if let Some(key) = self.hear(at.space, secret) && let Some(inside) = open(at, secret, &key) {
            self.opened.0 += 1;
            return Some(inside);
        }
        let key = self.whole()?.unseal(self.account?, at.message, &secret.seals)?;
        let inside = open(at, secret, &key)?;
        self.opened.1 += 1;
        Some(inside)
    }

    fn hear(&mut self, space: Id, secret: &Secret) -> Option<Key> {
        let mls = secret.mls.as_ref().filter(|mls| !self.second && self.is_in(space, mls.group))?;
        // A device can't open what it sent itself.
        if self.state.own.as_ref().is_some_and(|own| own.session == secret.from.session) {
            return None;
        }
        let message = MlsMessageIn::tls_deserialize_exact(&mls.message[..]).ok()?.try_into_protocol_message().ok()?;
        match self.group(space)?.process_message(&self.kit, message).ok()?.into_content() {
            ProcessedMessageContent::ApplicationMessage(key) => key.into_bytes().try_into().ok(),
            _ => None,
        }
    }

    /// The account's secret and this device's key, for another tab of the same browser.
    pub fn share(&self) -> Option<Vec<u8>> {
        self.is_open().then(|| encode(&(self.state.secret, &self.state.own)))
    }

    /// Takes what another tab shared, if it is the secret to these keys. The groups stay with the tab that has them.
    pub fn take_share(&mut self, shared: &[u8], identity: &[u8]) -> bool {
        let Ok((Some(secret), own)) = decode::<(Option<Key>, Option<Own>)>(shared) else { return false };
        if !Whole(secret).is(identity) {
            return false;
        }
        self.set_secret(Some(secret));
        if self.second {
            self.state.own = own;
        }
        true
    }
}

/// How far apart and out of order messages may come: more than ever happens, and they are few.
fn patience() -> SenderRatchetConfiguration {
    SenderRatchetConfiguration::new(20, 2000)
}

fn device_of(credential: &Credential) -> Option<Device> {
    decode(BasicCredential::try_from(credential.clone()).ok()?.identity()).ok()
}

/// What the server said of a DM's people, without what isn't genuine: devices nobody vouches for are left out,
/// and if someone's own keys don't fit, all of it is.
pub fn known(mut people: Vec<PersonKeys>, group: i64, claimed: bool) -> Option<Known> {
    let mut all = true;
    for person in &mut people {
        if !crate::secret::genuine(&person.keys) {
            return None;
        }
        let before = person.devices.len();
        let keys = &person.keys;
        person.devices.retain(|other| other.device.account == keys.account && other.device.identity == keys.identity && vouched(&other.device));
        all &= person.devices.len() == before;
    }
    Some(Known { people, group, claimed, all })
}
