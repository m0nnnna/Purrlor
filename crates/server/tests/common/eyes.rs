//! Someone who looks who is there.
use std::{collections::BTreeMap, time::Duration};

use purrlor_protocol::*;
use tokio::time::{Instant, timeout};

use super::{Live, Server};

/// A connection that wants to hear of it, and what it has heard.
pub struct Eyes {
    pub live: Live,
    pub people: BTreeMap<String, Here>,
    pub me: Option<Status>,
    pub typing: Vec<(String, String, bool)>,
    pub reads: BTreeMap<String, i64>,
}

impl Eyes {
    pub async fn new(server: &Server, token: &str) -> Self {
        let mut live = server.live().await;
        live.send(FromApp::Hello { protocol: 1, app: "test".into(), token: Some(token.into()), features: vec!["here".into()], logs: BTreeMap::new() }).await;
        let mut eyes = Self { live, people: BTreeMap::new(), me: None, typing: vec![], reads: BTreeMap::new() };
        eyes.until("the first word", |eyes| eyes.me.is_some()).await;
        eyes
    }

    fn take(&mut self, frame: FromServer) {
        match frame {
            FromServer::Here { whole, people, me } => {
                if whole {
                    self.people.clear();
                }
                self.people.extend(people.into_iter().map(|here| (here.name.clone(), here)));
                self.me = me.or(self.me.take());
            }
            FromServer::Typing { name, words, on, .. } => self.typing.push((name, words, on)),
            FromServer::Reads { whole, reads, .. } => {
                if whole {
                    self.reads.clear();
                }
                self.reads.extend(reads);
            }
            _ => {}
        }
    }

    pub async fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let end = Instant::now() + Duration::from_secs(15);
        while !done(self) {
            let frame = timeout(end - Instant::now(), self.live.next()).await.unwrap_or_else(|_| panic!("never came: {what}"));
            self.take(frame);
        }
    }

    /// Everything that comes within a moment longer than it takes to be told.
    pub async fn wait(&mut self) {
        let end = Instant::now() + Duration::from_millis(1600);
        while let Ok(frame) = timeout(end.saturating_duration_since(Instant::now()), self.live.next()).await {
            self.take(frame);
        }
    }

    pub fn state(&self, name: &str) -> Presence {
        self.people.get(name).map_or(Presence::Offline, |here| here.state)
    }

    pub async fn sees(&mut self, name: &str, state: Presence) {
        self.until(&format!("{name} as {state:?}"), |eyes| eyes.state(name) == state).await;
    }

    pub async fn open(&mut self, space: Id, channel: Id) {
        self.live.send(FromApp::Open { id: 9000, space, channel, have: 0 }).await;
        loop {
            match self.live.next().await {
                FromServer::Opened { .. } => return,
                frame => self.take(frame),
            }
        }
    }
}

pub fn status(state: Presence, text: &str) -> Action {
    Action::StatusSet { status: Status { state, text: text.into(), typing: String::new(), receipts: true } }
}
