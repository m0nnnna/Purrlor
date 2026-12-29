//! One guarded request: redirects followed by hand so each is checked, a limit on time and size, and nothing
//! of ours sent along, neither cookies nor a name.
use std::{sync::Arc, time::Duration};

use purrlor_protocol::{Shows, shows};
use reqwest::{Client, Url, header, redirect};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use super::guard::{self, Resolver, TestSites};

pub const PAGE: u64 = 1024 * 1024;
pub const IMAGE: u64 = 8 * 1024 * 1024;
pub const MEDIA: u64 = 25 * 1024 * 1024;
const REDIRECTS: usize = 5;
/// For a page and everything it redirects through.
pub const TIME: Duration = Duration::from_secs(10);
/// What the server calls itself to the sites it asks. Nothing about who runs it.
const AGENT: &str = "Mozilla/5.0 (compatible; LinkPreview/1.0)";

/// Answers larger than a page that are held in memory at once.
const LARGE: usize = 4;

pub struct Fetcher {
    client: Client,
    large: Arc<Semaphore>,
}

/// What came back.
pub struct Answer {
    /// Where it came from, after redirects.
    pub url: Url,
    /// The type it claims, without parameters, in small letters.
    pub kind: String,
    pub charset: Option<String>,
    pub body: Vec<u8>,
    /// Larger than allowed. A page keeps its start, anything else is empty.
    pub cut: bool,
    /// Its place among the large ones, until it is dropped.
    _room: Option<OwnedSemaphorePermit>,
}

pub fn is_page(kind: &str) -> bool {
    matches!(kind, "text/html" | "application/xhtml+xml")
}

/// The most of each type that is read. 0 for what nobody asked for.
pub fn page_or_file(kind: &str) -> u64 {
    match shows(kind) {
        _ if is_page(kind) => PAGE,
        Shows::Picture => IMAGE,
        Shows::Video | Shows::Audio => MEDIA,
        Shows::Nothing if matches!(kind, "video/quicktime" | "audio/mp3" | "audio/x-wav" | "audio/aac" | "audio/x-m4a" | "audio/x-flac") => MEDIA,
        Shows::Nothing => 0,
    }
}

impl Fetcher {
    pub fn new(sites: TestSites) -> std::result::Result<Self, String> {
        let client = Client::builder()
            .dns_resolver(Arc::new(Resolver(sites)))
            .redirect(redirect::Policy::none())
            // A proxy from the environment would look names up itself, past the check.
            .no_proxy()
            .referer(false)
            // Every request connects anew, to an address just checked.
            .pool_max_idle_per_host(0)
            .connect_timeout(Duration::from_secs(5))
            .user_agent(AGENT)
            .build()
            .map_err(|error| error.to_string())?;
        Ok(Self { client, large: Arc::new(Semaphore::new(LARGE)) })
    }

    /// `None` for anything refused, too slow, broken, or not a success.
    pub async fn get(&self, url: &Url, accept: &str, limit: impl Fn(&str) -> u64) -> Option<Answer> {
        tokio::time::timeout(TIME, self.follow(url, accept, limit)).await.ok().flatten()
    }

    async fn follow(&self, url: &Url, accept: &str, limit: impl Fn(&str) -> u64) -> Option<Answer> {
        let mut url = guard::address(url.as_str())?;
        for _ in 0..=REDIRECTS {
            let mut response = self.client.get(url.clone()).header(header::ACCEPT, accept).header(header::ACCEPT_LANGUAGE, "en").send().await.ok()?;
            let status = response.status();
            if status.is_redirection() {
                let to = response.headers().get(header::LOCATION)?.to_str().ok()?;
                url = guard::address(url.join(to).ok()?.as_str())?;
                continue;
            }
            if status.as_u16() != 200 {
                return None;
            }
            let full = response.headers().get(header::CONTENT_TYPE).and_then(|value| value.to_str().ok()).unwrap_or("").to_ascii_lowercase();
            let kind = full.split(';').next().unwrap_or("").trim().to_owned();
            let charset = full.split_once("charset=").map(|(_, rest)| rest.split(';').next().unwrap_or("").trim_matches(['"', ' ']).to_owned());
            let most = limit(&kind);
            if most == 0 {
                return None;
            }
            let page = is_page(&kind);
            let mut answer = Answer { url, kind, charset, body: Vec::new(), cut: false, _room: None };
            if !page && response.content_length().is_some_and(|length| length > most) {
                answer.cut = true;
                return Some(answer);
            }
            while let Some(chunk) = response.chunk().await.ok()? {
                if answer.body.len() as u64 + chunk.len() as u64 > most {
                    answer.cut = true;
                    if page {
                        answer.body.extend_from_slice(&chunk[..(most as usize - answer.body.len())]);
                    } else {
                        answer.body = Vec::new();
                    }
                    break;
                }
                if answer._room.is_none() && answer.body.len() as u64 + chunk.len() as u64 > PAGE {
                    answer._room = Some(self.large.clone().acquire_owned().await.ok()?);
                }
                answer.body.extend_from_slice(&chunk);
            }
            return Some(answer);
        }
        None
    }

    /// A site's own answer about one of its pages.
    pub async fn json(&self, url: &str, most: u64) -> Option<serde_json::Value> {
        let answer = self.get(&Url::parse(url).ok()?, "application/json", |_| most).await?;
        if answer.cut {
            return None;
        }
        serde_json::from_slice(&answer.body).ok()
    }
}
