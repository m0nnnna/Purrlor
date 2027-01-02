//! The engine's part in DMs: reading and writing them, and this account's keys.
use super::*;

/// The words of a recovery key, and what the server keeps for it.
pub struct Recovery {
    pub words: String,
    pub sealed: ByteBuf,
    /// Which secret it is for.
    pub identity: ByteBuf,
}

impl Engine {
    // --- Reading.

    /// Opens a DM's messages, as far as this device can. The rest stay as they came, to be tried again.
    pub(super) fn read_all(&mut self, space: Id, channel: Id, messages: &mut [Message], now: i64) -> Stored<()> {
        if self.store.dm(space)?.is_some() {
            for message in messages {
                self.read(space, channel, message, false, now)?;
            }
        }
        Ok(())
    }

    pub(super) fn read_events(&mut self, space: Id, after: i64, mut events: Vec<(Event, Option<What>)>, now: i64) -> Stored<Vec<(Event, Option<What>)>> {
        if self.store.dm(space)?.is_some() {
            for (event, what) in events.iter_mut().filter(|(event, _)| event.n > after) {
                if let (Some(What::MessageNew(message) | What::MessageEdited(message)), Some(channel)) = (what, event.channel) {
                    self.read(space, channel, message, true, now)?;
                }
            }
        }
        Ok(events)
    }

    fn read(&mut self, space: Id, channel: Id, message: &mut Message, live: bool, now: i64) -> Stored<()> {
        if message.deleted {
            return Ok(());
        }
        // Nothing the server says of what is in it counts.
        (message.embeds, message.mentions) = (Vec::new(), Default::default());
        // Reactions, pins, votes and how much there is in a thread are its word. What a poll asks isn't.
        message.marks.poll = message.marks.poll.take().filter(Poll::is_sealed);
        let Some(secret) = message.secret.take() else {
            // Nobody writes in the clear here, so whoever this is from, it isn't from them.
            message.text.clear();
            message.files.clear();
            let nobody = Device { account: Id(Default::default()), session: Id(Default::default()), key: ByteBuf::new(), identity: ByteBuf::new(), signed: ByteBuf::new() };
            message.secret = Some(Box::new(Secret { body: vec![0].into(), seals: Vec::new(), mls: None, from: nobody, signed: ByteBuf::new() }));
            return Ok(());
        };
        if let Some(mls) = &secret.mls {
            if let (Some(starts), Some(session)) = (&mls.starts, self.session) {
                self.keys.join(space, mls.group, starts, session, now);
            }
            let missed = !self.keys.is_in(space, mls.group) && self.known.get(&space).is_none_or(|known| known.group < mls.group);
            if live && missed && !self.keys.second {
                self.look(space, false);
            }
        }
        let at = Stands { space, channel, message: message.id, edited: message.edited };
        let Some(inside) = self.keys.open(at, &secret) else {
            message.secret = Some(secret);
            return Ok(());
        };
        if self.store.pinned(&message.by, &secret.from.identity)? != Some(true) && (live || !self.known.contains_key(&space)) {
            // Someone new, or someone who started over: the server says which.
            self.look(space, false);
        }
        message.embeds = carried(inside.embeds, &inside.text);
        (message.text, message.reply, message.files) = (inside.text, inside.reply, inside.files);
        // An app that knows no threads in DMs leaves it out when it edits one.
        message.thread = inside.thread.or(message.thread.filter(|_| message.edited));
        message.marks.poll = message.marks.poll.take().zip(inside.poll).and_then(|(known, poll)| known.opened(poll));
        message.secret = Some(Box::new(secret.opened()));
        Ok(())
    }

    /// Opens what the server answered a question with, wherever it is of a DM. `place` is what was asked about.
    pub(super) fn read_answer(&mut self, place: Option<(Id, Id)>, answer: &mut Answer, now: i64) -> Stored<()> {
        let all: Vec<(Id, Id, &mut [Message])> = match (answer, place) {
            (Answer::Messages { messages, .. }, Some((space, channel))) => vec![(space, channel, messages)],
            (Answer::Saved { saved, .. }, _) => saved.iter_mut().map(|one| (one.space, one.channel, one.message.as_mut_slice())).collect(),
            _ => return Ok(()),
        };
        let mut secret = false;
        for (space, channel, messages) in all {
            if self.store.dm(space)?.is_some() {
                secret = true;
                self.read_all(space, channel, messages, now)?;
            }
        }
        if secret { self.keep_keys() } else { Ok(()) }
    }

    /// Stores what reading changed about the keys, where nothing else is stored.
    pub(super) fn keep_keys(&mut self) -> Stored<()> {
        write(&mut self.store, &mut self.keys, |_| Ok(()))
    }

    /// Tries what couldn't be opened again: now there is a key.
    fn read_closed(&mut self, now: i64) -> Stored<()> {
        let mut all = self.store.closed()?;
        for (space, channel, message) in &mut all {
            self.read(*space, *channel, message, false, now)?;
        }
        // What is on the screen and not stored.
        let is_closed = |message: &&mut Message| message.secret.as_ref().is_some_and(|secret| !secret.is_open());
        if let Some(mut past) = self.past.take() {
            for message in past.messages.iter_mut().filter(is_closed) {
                self.read(past.space, past.channel, message, false, now)?;
            }
            self.past = Some(past);
        }
        if let Some(mut thread) = self.thread.take() {
            for message in thread.messages.iter_mut().chain(&mut thread.about).filter(is_closed) {
                self.read(thread.space, thread.channel, message, false, now)?;
            }
            self.thread = Some(thread);
        }
        write(&mut self.store, &mut self.keys, |change| all.iter().try_for_each(|(_, channel, message)| change.set_message(*channel, message)))
    }

    // --- Writing.

    /// Something unsent as it goes to the server: what is written in a DM is encrypted now, for whoever is there
    /// now. `None` if something has to be found out first.
    pub(super) fn close_up(&mut self, pending: &Pending, now: i64) -> Stored<Option<Action>> {
        let mut action = pending.action.clone();
        let (space, channel, id, edited) = match &action {
            Action::MessageSend { space, channel, message, .. } => (*space, *channel, *message, false),
            Action::MessageEdit { space, channel, message, .. } => (*space, *channel, *message, true),
            _ => return Ok(Some(action)),
        };
        let Some(there) = self.store.space(space)? else {
            // It was just made. Until it is here, nobody knows whether this has to be encrypted.
            self.later.insert(pending.seq, now + 500);
            return Ok(None);
        };
        let (Some(dm), Some(session)) = (there.dm, self.session) else { return Ok(Some(action)) };
        if !self.registered {
            return Ok(None);
        }
        let Some(known) = self.known.get_mut(&space) else {
            self.look(space, false);
            return Ok(None);
        };
        // Only for those this person can see are there.
        let named: BTreeSet<Id> = known.people.iter().map(|person| person.keys.account).collect();
        if named != dm.people.iter().map(|person| person.id).collect() {
            self.known.remove(&space);
            self.later.insert(pending.seq, now + 1000);
            return Ok(None);
        }
        let said = if let Action::MessageSend { text, .. } | Action::MessageEdit { text, .. } = &action { text.clone() } else { String::new() };
        let Some(embeds) = self.looked_up(pending.seq, &said, now)? else { return Ok(None) };
        let Some(known) = self.known.get_mut(&space) else { return Ok(None) };
        let mut inside = match &action {
            Action::MessageSend { text, reply, files, thread, poll, .. } => Inside { text: text.clone(), reply: *reply, files: files.clone(), embeds, thread: *thread, poll: poll.as_deref().cloned() },
            Action::MessageEdit { text, .. } => {
                let held = self.past.iter().flat_map(|past| &past.messages).chain(self.thread.iter().flat_map(|thread| thread.messages.iter().chain(&thread.about)));
                let past = held.into_iter().find(|message| message.id == id).cloned();
                let Some(old) = self.store.message(id)?.or(past) else {
                    self.store.fail(pending.seq, Some(Code::NotFound))?;
                    return Ok(None);
                };
                let poll = old.marks.poll.map(|poll| Poll { ended: false, votes: Vec::new(), ..poll });
                Inside { text: text.clone(), reply: old.reply, files: old.files, embeds, thread: old.thread, poll }
            }
            _ => return Ok(Some(action)),
        };
        inside.fit();
        // What is shown here once it is sent is what the others see.
        if let Some(Looked::Done(embeds)) = self.looked.get_mut(&pending.seq) {
            embeds.clone_from(&inside.embeds);
        }
        let Some((mut closed, key)) = self.keys.close(Stands { space, channel, message: id, edited }, &inside, session, &known.people) else {
            self.store.fail(pending.seq, Some(Code::Unknown))?;
            return Ok(None);
        };
        // After a few tries without the groups: the copies sealed to the accounts are enough to read it.
        let way = if self.tries.get(&pending.seq).is_some_and(|tries| *tries >= TRIES / 2) { Way::None } else { self.keys.send(space, session, known, &key, now) };
        match way {
            Way::None => {}
            Way::Mls(mls) => closed.mls = Some(mls),
            Way::Claim => {
                self.look(space, true);
                return Ok(None);
            }
        }
        match &mut action {
            Action::MessageSend { text, reply, files, poll, secret, .. } => {
                (*text, *reply, *secret) = (String::new(), None, Some(Box::new(closed)));
                *poll = poll.take().map(|_| Box::new(Poll::sealed()));
                // Only which they are, so that they stay as long as the message does.
                *files = files.iter().map(|file| File { media: file.media.clone(), ..File::default() }).collect();
            }
            Action::MessageEdit { text, secret, .. } => (*text, *secret) = (String::new(), Some(Box::new(closed))),
            _ => {}
        }
        Ok(Some(action))
    }

    /// What the links of a message show, if this person wants that in DMs. `None` while the server looks; if that
    /// takes too long the message goes without.
    fn looked_up(&mut self, seq: i64, text: &str, now: i64) -> Stored<Option<Vec<Embed>>> {
        if !self.store.previews()?.dms {
            return Ok(Some(Vec::new()));
        }
        let links: Vec<String> = purrlor_protocol::text::links(text).into_iter().take(MAX_EMBEDS).collect();
        if links.is_empty() {
            return Ok(Some(Vec::new()));
        }
        match self.looked.get(&seq) {
            Some(Looked::Done(embeds)) => Ok(Some(carried(embeds.clone(), text))),
            Some(Looked::Until(then)) if *then <= now => Ok(Some(Vec::new())),
            Some(Looked::Until(then)) => {
                self.later.insert(seq, *then);
                Ok(None)
            }
            None => {
                self.looked.insert(seq, Looked::Until(now + LOOK));
                self.later.insert(seq, now + LOOK);
                let id = self.ask(Asked::Links(seq));
                self.out.push(FromApp::Get { id, query: Query::LinksLook { links, space: None, post: false } });
                Ok(None)
            }
        }
    }

    /// The server has looked, or couldn't. Too late, and the message has gone without.
    pub(super) fn links_came(&mut self, seq: i64, embeds: Vec<Embed>, now: i64) -> Stored<()> {
        if self.looked.get(&seq).is_some_and(|looked| matches!(looked, Looked::Until(then) if *then > now)) {
            self.looked.insert(seq, Looked::Done(embeds));
            self.later.remove(&seq);
        }
        self.flush(now)
    }

    /// The server knows other people or devices than a message was encrypted for. True if it is to be done anew.
    pub(super) fn again(&mut self, pending: &Pending) -> Stored<bool> {
        let (space, ..) = about(&pending.action);
        if !matches!(pending.action, Action::MessageSend { .. } | Action::MessageEdit { .. }) || self.store.dm(space)?.is_none() {
            return Ok(false);
        }
        let tries = self.tries.entry(pending.seq).or_default();
        *tries += 1;
        if *tries >= TRIES {
            self.tries.remove(&pending.seq);
            return Ok(false);
        }
        self.known.remove(&space);
        // It may be this device's own key that it doesn't have.
        self.ask_keys();
        self.look(space, false);
        Ok(true)
    }

    /// Asks who is in a DM, with which devices.
    pub(super) fn look(&mut self, space: Id, claim: bool) {
        if self.greeted && !self.has_asked(|asked| matches!(asked, Asked::DmKeys { space: there, .. } if *there == space)) {
            let id = self.ask(Asked::DmKeys { space, claim });
            self.out.push(FromApp::Get { id, query: Query::DmKeys { space, claim } });
        }
    }

    pub(super) fn dm_keys_came(&mut self, space: Id, claimed: bool, people: Vec<PersonKeys>, group: i64, starts: Option<Starts>, now: i64) -> Stored<()> {
        // What doesn't fit together isn't used, so what is unsent stays where it is.
        let Some(known) = known(people, group, claimed) else { return Ok(()) };
        self.store.write(|change| {
            known.people.iter().try_for_each(|person| change.pin(&Account { id: person.keys.account, name: person.name.clone() }, &person.keys.identity))
        })?;
        if let (Some(starts), Some(session)) = (starts, self.session) {
            self.keys.join(space, group, &starts, session, now);
        }
        self.known.insert(space, known);
        self.flush(now)
    }

    // --- This account's keys.

    pub(super) fn ask_keys(&mut self) {
        if self.greeted && !self.has_asked(|asked| matches!(asked, Asked::Keys)) {
            let id = self.ask(Asked::Keys);
            self.out.push(FromApp::Get { id, query: Query::Keys {} });
        }
    }

    fn keys_do(&mut self, action: Action) {
        let id = self.ask(Asked::KeysDo);
        self.out.push(FromApp::Do { id, action });
    }

    pub(super) fn keys_came(&mut self, mine: MyKeys, now: i64) -> Stored<()> {
        let (Some(session), Some(account)) = (self.session, self.keys.account()) else { return Ok(()) };
        let was_open = self.keys.is_open();
        self.registered = false;
        self.creating = None;
        match &mine.keys {
            // The other tab does it.
            None if self.keys.second => {}
            // The account's first device to look.
            None => {
                let whole = self.keys.whole().unwrap_or_else(|| Whole(secret::random()));
                self.keys.set_secret(Some(whole.0));
                self.creating = whole.public(account);
                if !self.unsafe_store {
                    self.saved(true);
                }
            }
            Some(keys) => {
                if let Some(next) = self.keys.next().filter(|next| next.is(&keys.identity)) {
                    self.keys.set_secret(Some(next.0));
                }
                if self.keys.whole().is_some_and(|whole| !whole.is(&keys.identity)) {
                    // They started over on another device.
                    self.keys.set_secret(None);
                }
                let given = mine.given.as_ref().zip(self.keys.ask()).and_then(|(given, (asked, _))| secret::take(asked, account, given));
                if let Some(whole) = given.filter(|whole| !self.keys.is_open() && whole.is(&keys.identity)) {
                    self.keys.set_secret(Some(whole.0));
                    self.keys_do(Action::KeysGot { recovered: false });
                }
                if let Some(device) = self.keys.device(session, now) {
                    self.registered = mine.device.as_ref() == Some(&device.key);
                    // The device first, and then its packages.
                    if self.keys.second {
                    } else if self.registered {
                        self.packages = mine.packages;
                        if mine.packages < LOW_PACKAGES && !self.has_asked(|asked| matches!(asked, Asked::Packages)) {
                            self.top_up(device);
                        }
                    } else if let Some(mut packages) = self.keys.packages(&device, true) {
                        let last = packages.pop();
                        self.keys_do(Action::KeysDevice { device, packages, last });
                    }
                }
            }
        }
        self.mine = Some(mine);
        if !was_open && self.keys.is_open() {
            self.read_closed(now)?;
        }
        // This also stores them, before anything of it is sent.
        self.flush(now)
    }

    /// Gives the server a few more key packages. Not all at once: on a bad line that would never get through.
    fn top_up(&mut self, device: Device) {
        if let Some(packages) = self.keys.packages(&device, false) {
            let id = self.ask(Asked::Packages);
            self.out.push(FromApp::Do { id, action: Action::KeysDevice { device, packages, last: None } });
        }
    }

    pub(super) fn packages_given(&mut self, now: i64) -> Stored<()> {
        self.packages += SOME as i64;
        if self.packages < PACKAGES && self.registered && let Some(session) = self.session && let Some(device) = self.keys.device(session, now) {
            self.top_up(device);
            // Their other halves are kept before anyone can use them.
            write(&mut self.store, &mut self.keys, |_| Ok(()))?;
        }
        Ok(())
    }

    /// Whether another tab has this browser's saved copy, and with it the groups.
    pub fn set_second(&mut self, second: bool) {
        self.keys.second = second;
    }

    /// The store is only in memory, and is saved by whoever made it. They say so with [`Engine::saved`].
    pub fn set_unsafe(&mut self) {
        self.unsafe_store = true;
    }

    /// Whether there is something that has to be saved before it can be used. Ask before copying the store, and
    /// say it back in [`Engine::saved`] afterwards.
    pub fn waits_for_saving(&self) -> bool {
        self.creating.is_some()
    }

    pub fn saved(&mut self, waited: bool) {
        // Without a connection the server is asked again first, and then there may be keys from another device.
        if waited && self.greeted && let Some(keys) = self.creating.take() {
            self.keys_do(Action::KeysCreate { keys });
        }
    }

    /// Goes on with what another copy of the store held of keys: that tab is gone.
    pub fn adopt_keys(&mut self, other: &Store) -> Stored<()> {
        let shared = self.keys.share();
        let mut keys = load(other, false);
        if keys.account() == self.keys.account() {
            if let (Some(shared), Some(whole)) = (shared, self.keys.whole()) && !keys.is_open() && let Some(account) = keys.account() && let Some(public) = whole.public(account) {
                keys.take_share(&shared, &public.identity);
            }
            self.keys = keys;
            self.keys.unsaved();
            self.store.write(|change| change.keep_nothing())?;
            write(&mut self.store, &mut self.keys, |_| Ok(()))?;
        } else {
            self.keys.second = false;
        }
        self.registered = false;
        self.ask_keys();
        Ok(())
    }

    /// Something other tabs have to be told: the account's secret and this device's key.
    pub fn share(&self) -> Option<Vec<u8>> {
        self.keys.share()
    }

    /// Whether another tab may have what this one lacks.
    pub fn wants_share(&self) -> bool {
        self.mine.as_ref().is_some_and(|mine| mine.keys.is_some()) && (!self.keys.is_open() || (self.keys.second && !self.registered))
    }

    pub fn take_share(&mut self, shared: &[u8], now: i64) -> Stored<()> {
        let Some(identity) = self.mine.as_ref().and_then(|mine| mine.keys.as_ref()).map(|keys| keys.identity.clone()) else { return Ok(()) };
        let was_open = self.keys.is_open();
        if self.wants_share() && self.keys.take_share(shared, &identity) {
            if !was_open {
                self.read_closed(now)?;
            }
            self.ask_keys();
        }
        Ok(())
    }

    /// The account's secret, if this device has it.
    pub(crate) fn whole(&self) -> Option<secret::Whole> {
        self.keys.whole()
    }

    pub fn privacy(&self) -> Privacy {
        let mine = self.mine.as_ref();
        Privacy {
            known: mine.is_some(),
            open: self.keys.is_open(),
            backup: mine.is_some_and(|mine| mine.backup.is_some()),
            old: mine.is_some_and(|mine| mine.old),
            asking: mine.map(|mine| mine.asking.clone()).unwrap_or_default(),
            code: self.keys.ask().map(|(_, code)| code.clone()),
        }
    }

    /// How many messages were opened over MLS, and how many with the copy sealed to the account.
    pub fn opened_over(&self) -> (u64, u64) {
        self.keys.opened
    }

    /// Lets this device in with the recovery key. False if those aren't its words.
    pub fn recover(&mut self, words: &str, now: i64) -> Stored<bool> {
        let Some(mine) = &self.mine else { return Ok(false) };
        let found = mine.backup.as_ref().and_then(|sealed| secret::recover(words, sealed));
        let Some(whole) = found.filter(|whole| mine.keys.as_ref().is_some_and(|keys| whole.is(&keys.identity))) else { return Ok(false) };
        self.keys.set_secret(Some(whole.0));
        self.keys_do(Action::KeysGot { recovered: true });
        self.read_closed(now)?;
        Ok(true)
    }

    /// Asks the account's other devices to let this one in. [`Privacy::code`] is what to type there.
    pub fn ask_devices(&mut self) -> Stored<()> {
        let asked = secret::random();
        if let Some(key) = secret::asking(&asked) && let Some(code) = secret::code(&key) {
            self.keys.set_ask(Some((asked, code)));
            self.keys_do(Action::KeysAsk { key });
        }
        write(&mut self.store, &mut self.keys, |_| Ok(()))
    }

    /// Lets another device of this account in. False if it isn't the one that shows this code.
    pub fn give(&mut self, session: Id, code: &str) -> bool {
        let Some(ask) = self.mine.as_ref().and_then(|mine| mine.asking.iter().find(|ask| ask.session == session)) else { return false };
        let right = secret::code(&ask.key).is_some_and(|right| secret::same_code(code, &right));
        let (Some(whole), Some(account), true) = (self.keys.whole(), self.keys.account(), right) else { return false };
        let Some(sealed) = secret::give(&whole, account, &ask.key) else { return false };
        self.keys_do(Action::KeysGive { session, sealed });
        true
    }

    /// Makes a new recovery key. It counts once the server has its part, which takes the place of the last one's.
    pub fn new_recovery(&self) -> Option<Recovery> {
        let whole = self.keys.whole()?;
        let (words, sealed) = secret::recovery(&whole)?;
        Some(Recovery { words, sealed, identity: whole.public(self.keys.account()?)?.identity })
    }

    /// New keys for the account, for when everything that opens the old ones is lost. They count once the server
    /// has them.
    pub fn start_over(&mut self) -> Stored<Option<AccountKeys>> {
        let keys = self.keys.account().and_then(|account| self.keys.make_next().public(account));
        write(&mut self.store, &mut self.keys, |_| Ok(()))?;
        Ok(keys)
    }

    /// What this person and another can compare to be sure that nobody is between them. `None` until the
    /// other's keys are known.
    pub fn compare(&mut self, space: Id, account: Id) -> Option<String> {
        let Some(known) = self.known.get(&space) else {
            self.look(space, false);
            return None;
        };
        let theirs = known.people.iter().find(|person| person.keys.account == account)?;
        let mine = self.keys.whole()?.public(self.keys.account()?)?;
        Some(secret::compare(&mine.identity, &theirs.keys.identity))
    }
}
