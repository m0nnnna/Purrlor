//! DMs, and what makes them private: `docs/protocol.md`, "DMs". The server checks that a message is sealed to
//! everyone who should read it, and can read none of it.
use std::collections::BTreeSet;

use super::*;
use crate::auth::tell;
use purrlor_protocol::{AccountKeys, ByteBuf, Device, MAX_BODY, MAX_DM, MAX_PACKAGES, MAX_WELCOME, Role, Secret};

/// A public key.
const KEY: usize = 32;
const SIGNATURE: usize = 64;
/// More than any seal or MLS message holding a key needs.
const SMALL: usize = 4096;

fn sized(keys: &AccountKeys) -> bool {
    (keys.identity.len(), keys.archive.len(), keys.signed.len()) == (KEY, KEY, SIGNATURE)
}

/// Stores an account's keys, in place of any it had.
pub async fn store_keys(write: &mut Write, keys: &AccountKeys) -> Result<()> {
    if !sized(keys) {
        return Err(Code::BadRequest.into());
    }
    sqlx::query("insert into account_keys (account, identity, archive, signed) values ($1, $2, $3, $4)")
        .bind(keys.account.0).bind(&keys.identity[..]).bind(&keys.archive[..]).bind(&keys.signed[..]).execute(write.db()).await?;
    Ok(())
}

impl Doing<'_> {
    pub(super) async fn dm_start(&mut self, id: Id, channel: Id, people: Vec<Id>) -> Done {
        let me = self.who.account;
        self.on_terms(&people).await?;
        let people = self.reachable(people).await?;
        self.app.buckets.take(format!("dm {me}"), self.app.config.limits.dms)?;
        let pair = (people.len() == 1).then(|| {
            let mut pair = vec![me.0, people[0].0];
            pair.sort();
            pair
        });
        if let Some(pair) = &pair {
            // Two who write to each other at the same moment get the same one.
            sqlx::query("select pg_advisory_xact_lock(hashtextextended($1::text, 0))").bind(pair).execute(self.write.db()).await?;
            let there: Option<Uuid> = sqlx::query_scalar("select id from spaces where pair = $1").bind(pair).fetch_optional(self.write.db()).await?;
            if let Some(there) = there {
                let log = LogId::Space(Id(there));
                return Ok((log, self.write.lock(log).await?));
            }
        }
        let log = LogId::Space(id);
        if !self.write.create(log).await? {
            // Theirs from before, if the answer got lost.
            let (here, last) = self.enter(id).await?;
            return if here.space.dm.is_some() { Ok((log, last)) } else { Err(Code::Conflict.into()) };
        }
        sqlx::query("insert into spaces (id, name, owner, dm, pair) values ($1, '', $2, $3, $4)")
            .bind(id.0).bind(me.0).bind(if pair.is_some() { "pair" } else { "group" }).bind(pair).execute(self.write.db()).await?;
        self.store_role(id, &Role { id, name: "Member".into(), color: String::new(), position: 0, can: Default::default() }).await?;
        let made = sqlx::query("insert into channels (id, space, name, position) values ($1, $2, '', 1) on conflict do nothing").bind(channel.0).bind(id.0).execute(self.write.db()).await?;
        if made.rows_affected() == 0 {
            return Err(Code::Conflict.into());
        }
        let done = self.let_in(id, people.into_iter().chain([me]).collect()).await?;
        Ok((log, done))
    }

    pub(super) async fn dm_add(&mut self, id: Id, people: Vec<Id>) -> Done {
        let (here, last) = self.enter(id).await?;
        let there = here.space.dm.ok_or(Code::Forbidden)?;
        if there.pair {
            return Err(Code::Forbidden.into());
        }
        let new: Vec<Id> = people.into_iter().filter(|new| there.people.iter().all(|person| person.id != *new)).collect();
        if new.is_empty() {
            return Ok((LogId::Space(id), last));
        }
        if new.len() + there.people.len() > MAX_DM {
            return Err(Code::TooLarge.into());
        }
        let new = self.reachable(new).await?;
        self.on_terms(&new).await?;
        Ok((LogId::Space(id), self.let_in(id, new).await?))
    }

    /// Those of these that this person may write to: everyone with keys. All or none. Whose ID someone has, they
    /// have by their name: there is no list of people. How often is limited, and blocking is `on_terms`.
    async fn reachable(&mut self, people: Vec<Id>) -> Result<Vec<Id>> {
        let (count, wanted) = (people.len(), people.iter().map(|person| person.0).collect::<BTreeSet<_>>());
        if count == 0 || wanted.len() != count || wanted.contains(&self.who.account.0) {
            return Err(Code::BadRequest.into());
        }
        if count >= MAX_DM {
            return Err(Code::TooLarge.into());
        }
        let found: Vec<Uuid> = sqlx::query_scalar("select account from account_keys where account = any($1)").bind(wanted.into_iter().collect::<Vec<_>>()).fetch_all(self.write.db()).await?;
        if found.len() == count { Ok(people) } else { Err(Code::NotFound.into()) }
    }

    /// Makes these people members of a DM. The accounts' logs are locked in the same order by everyone.
    async fn let_in(&mut self, id: Id, mut people: Vec<Id>) -> Result<i64> {
        people.sort();
        for account in people {
            let name = self.app.who_is(self.write.db(), account).await?;
            self.enrol(id, account, &name).await?;
        }
        self.tell_people(id).await
    }

    /// Says who is in a DM now.
    pub(super) async fn tell_people(&mut self, id: Id) -> Result<i64> {
        let space = read::space(self.app, self.write.db(), id).await?.ok_or(Code::NotFound)?;
        Ok(self.tell(id, Change::SpaceChanged(space)).await?.1)
    }

    /// Whether a message is encrypted as one here has to be: not at all outside a DM, and in one for exactly the
    /// people and devices there are now. `conflict` says that the app has to look again who they are.
    pub(super) async fn check_secret(&mut self, here: &Here, text: &str, secret: Option<&Secret>) -> Result<()> {
        let space = here.space.id.0;
        let Some(secret) = secret else { return if here.space.dm.is_none() { Ok(()) } else { Err(Code::BadRequest.into()) } };
        let from = &secret.from;
        let small = secret.seals.iter().flat_map(|seal| [&seal.to, &seal.sealed]).chain([&from.key, &from.identity, &from.signed, &secret.signed]).chain(secret.mls.as_ref().map(|mls| &mls.message));
        if here.space.dm.is_none() || !text.is_empty() || (from.session, from.account) != (self.who.session, self.who.account) || secret.body.is_empty() || small.into_iter().any(|bytes| bytes.len() > SMALL) {
            return Err(Code::BadRequest.into());
        }
        if secret.body.len() > MAX_BODY || secret.mls.as_ref().and_then(|mls| mls.starts.as_ref()).is_some_and(|starts| starts.welcome.len() > MAX_WELCOME) {
            return Err(Code::TooLarge.into());
        }
        let known: bool = sqlx::query_scalar("select exists (select from devices d join account_keys k on k.account = d.account where d.session = $1 and d.key = $2 and k.identity = $3)")
            .bind(self.who.session.0).bind(&from.key[..]).bind(&from.identity[..]).fetch_one(self.write.db()).await?;
        let people: Vec<(Uuid, Vec<u8>)> = sqlx::query_as("select m.account, coalesce(k.archive, '') from members m left join account_keys k on k.account = m.account where m.space = $1").bind(space).fetch_all(self.write.db()).await?;
        let sealed: BTreeSet<(Uuid, &[u8])> = secret.seals.iter().map(|seal| (seal.account.0, &seal.to[..])).collect();
        if !known || sealed != people.iter().map(|(account, key)| (*account, &key[..])).collect() {
            return Err(Code::Conflict.into());
        }
        let Some(mls) = &secret.mls else { return Ok(()) };
        let devices: BTreeSet<Uuid> = sqlx::query_scalar("select d.session from devices d join members m on m.account = d.account where m.space = $1").bind(space).fetch_all(self.write.db()).await?.into_iter().collect();
        let newest: Option<(i64, Vec<Uuid>)> = sqlx::query_as("select number, sessions from dm_groups where space = $1").bind(space).fetch_optional(self.write.db()).await?;
        let (number, sessions) = newest.unwrap_or_default();
        let right = match &mls.starts {
            Some(starts) => mls.group == number + 1 && starts.sessions.iter().map(|session| session.0).collect::<BTreeSet<_>>() == devices,
            None => number > 0 && mls.group == number && sessions.into_iter().collect::<BTreeSet<_>>() == devices,
        };
        if !right {
            return Err(Code::Conflict.into());
        }
        if let Some(starts) = &mls.starts {
            sqlx::query("insert into dm_groups (space, number, welcome, sessions) values ($1, $2, $3, $4) on conflict (space) do update set number = $2, welcome = $3, sessions = $4")
                .bind(space).bind(mls.group).bind(&starts.welcome[..]).bind(devices.into_iter().collect::<Vec<_>>()).execute(self.write.db()).await?;
        }
        Ok(())
    }

    /// Tells the account's devices to look at their keys again.
    pub(super) async fn keys_changed(&mut self) -> Done {
        let mine = LogId::Account(self.who.account);
        Ok((mine, self.write.add(mine, &self.who.name, None, |_| Change::KeysChanged {}).await?))
    }

    pub(super) async fn keys_create(&mut self, keys: AccountKeys) -> Done {
        let mine = LogId::Account(self.who.account);
        if keys.account != self.who.account {
            return Err(Code::BadRequest.into());
        }
        let last = self.write.lock(mine).await?;
        let there: Option<Vec<u8>> = sqlx::query_scalar("select identity from account_keys where account = $1").bind(keys.account.0).fetch_optional(self.write.db()).await?;
        match there {
            Some(there) if there == keys.identity[..] => Ok((mine, last)),
            Some(_) => Err(Code::Conflict.into()),
            None => {
                store_keys(self.write, &keys).await?;
                self.keys_changed().await
            }
        }
    }

    pub(super) async fn keys_device(&mut self, device: Device, packages: Vec<ByteBuf>, last: Option<ByteBuf>) -> Done {
        let (mine, session) = (LogId::Account(self.who.account), self.who.session.0);
        let sizes = (device.key.len(), device.signed.len()) == (KEY, SIGNATURE) && packages.iter().chain(&last).all(|package| (1..=SMALL).contains(&package.len()));
        if (device.account, device.session) != (self.who.account, self.who.session) || !sizes || packages.len() > MAX_PACKAGES {
            return Err(Code::BadRequest.into());
        }
        let at = self.write.lock(mine).await?;
        let identity: Option<Vec<u8>> = sqlx::query_scalar("select identity from account_keys where account = $1").bind(self.who.account.0).fetch_optional(self.write.db()).await?;
        if identity.is_none_or(|identity| identity != device.identity[..]) {
            return Err(Code::Conflict.into());
        }
        // Signed out, or the account closed, while this was on its way.
        let there: Option<i32> = sqlx::query_scalar("select 1 from sessions where id = $1 for key share").bind(session).fetch_optional(self.write.db()).await?;
        if there.is_none() {
            return Err(Code::SignedOut.into());
        }
        sqlx::query("delete from devices where session = $1 and key <> $2").bind(session).bind(&device.key[..]).execute(self.write.db()).await?;
        sqlx::query("insert into devices (session, account, key, signed, here) values ($1, $2, $3, $4, $1) on conflict do nothing")
            .bind(session).bind(self.who.account.0).bind(&device.key[..]).bind(&device.signed[..]).execute(self.write.db()).await?;
        for package in packages {
            sqlx::query("insert into key_packages (session, package) values ($1, $2)").bind(session).bind(&package[..]).execute(self.write.db()).await?;
        }
        // The newest are the ones it still has the other half of.
        sqlx::query("delete from key_packages where session = $1 and not last and id not in (select id from key_packages where session = $1 and not last order by id desc limit $2)")
            .bind(session).bind(MAX_PACKAGES as i64).execute(self.write.db()).await?;
        if let Some(last) = last {
            sqlx::query("insert into key_packages (session, package, last) values ($1, $2, true) on conflict (session) where last do update set package = $2").bind(session).bind(&last[..]).execute(self.write.db()).await?;
        }
        Ok((mine, at))
    }

    pub(super) async fn keys_ask(&mut self, key: ByteBuf) -> Done {
        if key.len() != KEY {
            return Err(Code::BadRequest.into());
        }
        let at = self.write.at;
        self.write.lock(LogId::Account(self.who.account)).await?;
        sqlx::query("insert into device_asks (session, account, key, at) values ($1, $2, $3, $4) on conflict (session) do update set key = $3, at = $4, given = null")
            .bind(self.who.session.0).bind(self.who.account.0).bind(&key[..]).bind(at).execute(self.write.db()).await?;
        self.keys_changed().await
    }

    pub(super) async fn keys_give(&mut self, session: Id, sealed: ByteBuf) -> Done {
        if sealed.len() > SMALL {
            return Err(Code::TooLarge.into());
        }
        self.write.lock(LogId::Account(self.who.account)).await?;
        let given = sqlx::query("update device_asks set given = $3 where session = $1 and account = $2").bind(session.0).bind(self.who.account.0).bind(&sealed[..]).execute(self.write.db()).await?;
        if given.rows_affected() == 0 {
            return Err(Code::NotFound.into());
        }
        tell(self.write, self.who.account, &self.who.name, Some(self.who.session), "keys.given").await?;
        self.keys_changed().await
    }

    pub(super) async fn keys_got(&mut self, recovered: bool) -> Done {
        self.write.lock(LogId::Account(self.who.account)).await?;
        sqlx::query("delete from device_asks where session = $1").bind(self.who.session.0).execute(self.write.db()).await?;
        if recovered {
            tell(self.write, self.who.account, &self.who.name, Some(self.who.session), "keys.recovered").await?;
        }
        self.keys_changed().await
    }
}
