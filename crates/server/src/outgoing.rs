//! The way out, for a server that reaches the internet only through a proxy (`PURRLOR_PROXY`). A proxy looks names up
//! itself, which would be past the check in `guard.rs`. So it isn't asked by what fetches, but here:
//! the name is looked up and checked as always, and the proxy is told to connect to the address that passed.
//! `docs/server.md`, "Through a proxy".
//!
//! For `reqwest` this is a proxy of its own, which only listens on this machine and only for who knows a secret.
use std::{
    io,
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use data_encoding::{BASE64, HEXLOWER};
use reqwest::{ClientBuilder, Proxy, Url};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream, lookup_host},
    time::timeout,
};

use crate::{config::Config, guard::{self, TestSites}};

/// For looking a name up and being connected.
const PATIENCE: Duration = Duration::from_secs(10);
/// The most that is read of a request's or an answer's head.
const HEAD: u64 = 64 * 1024;
/// Addresses of one name that are tried.
const TRIES: usize = 3;

/// Whom a connection is for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum To {
    /// Somewhere a stranger named: the public internet and nothing else.
    Anywhere,
    /// A server that an admin approved. It may be in this network, and is then asked without the proxy.
    Approved,
}

/// Straight out, or through a proxy.
#[derive(Clone, Default)]
pub struct Way(Option<Arc<Through>>);

struct Through {
    proxy: Url,
    /// It is told names, not addresses.
    names: bool,
    sites: TestSites,
    /// Where this listens, and what `reqwest` has to say there for each `To`.
    here: SocketAddr,
    words: [String; 2],
}

impl Way {
    pub fn new(config: &Config, sites: TestSites) -> Result<Self, String> {
        let Some(proxy) = config.proxy.clone() else { return Ok(Self(None)) };
        let broken = |error: io::Error| format!("the way to the proxy can't be set up: {error}");
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(broken)?;
        listener.set_nonblocking(true).map_err(broken)?;
        let here = listener.local_addr().map_err(broken)?;
        let listener = TcpListener::from_std(listener).map_err(broken)?;
        let word = || HEXLOWER.encode(&rand::random::<[u8; 32]>());
        let through = Arc::new(Through { proxy, names: config.proxy_names, sites, here, words: [word(), word()] });
        tokio::spawn(listen(listener, through.clone()));
        Ok(Self(Some(through)))
    }

    /// Sends what a client asks for this way. What the environment says of a proxy never counts.
    pub fn set(&self, builder: ClientBuilder, to: To) -> Result<ClientBuilder, String> {
        let Some(through) = &self.0 else { return Ok(builder.no_proxy()) };
        let proxy = Proxy::all(format!("http://{}", through.here)).map_err(|error| error.to_string())?;
        Ok(builder.proxy(proxy.basic_auth("purrlor", &through.words[to as usize])))
    }

    pub fn is_proxy(&self) -> bool {
        self.0.is_some()
    }

    /// Connects to the host of an address.
    pub async fn reach(&self, address: &Url, to: To) -> Option<TcpStream> {
        let (host, port) = (address.host_str()?, address.port_or_known_default()?);
        let stream = match &self.0 {
            Some(through) => through.reach(host, port, to).await?,
            None => TcpStream::connect(&found(host, port, to).await?[..]).await.ok()?,
        };
        let _ = stream.set_nodelay(true);
        Some(stream)
    }
}

/// Where a name leads, if one may go there.
async fn found(host: &str, port: u16, to: To) -> Option<Vec<SocketAddr>> {
    let found: Vec<_> = lookup_host((host.trim_start_matches('[').trim_end_matches(']'), port)).await.ok()?.collect();
    // One private address among them, and the name isn't trusted at all.
    (!found.is_empty() && (to == To::Approved || found.iter().all(|address| guard::public(address.ip())))).then_some(found)
}

impl Through {
    async fn reach(&self, host: &str, port: u16, to: To) -> Option<TcpStream> {
        let named = format!("{host}:{port}");
        if let Some(site) = self.sites.get(host) {
            return self.tunnel(&if self.names { named } else { site.to_string() }).await;
        }
        let found = found(host, port, to).await;
        if to == To::Approved {
            return match found {
                Some(found) if found.iter().all(|address| !guard::public(address.ip())) => TcpStream::connect(&found[..]).await.ok(),
                // An admin chose this name, also when only the proxy can look it up.
                _ => self.tunnel(&named).await,
            };
        }
        let mut found = found?;
        if self.names {
            return self.tunnel(&named).await;
        }
        // Many proxies have no IPv6.
        found.sort_by_key(SocketAddr::is_ipv6);
        for address in found.iter().take(TRIES) {
            if let Some(stream) = self.tunnel(&address.to_string()).await {
                return Some(stream);
            }
        }
        None
    }

    /// Has the proxy connect to this, and gives what leads there.
    async fn tunnel(&self, to: &str) -> Option<TcpStream> {
        let proxy = (self.proxy.host_str()?.trim_start_matches('[').trim_end_matches(']'), self.proxy.port_or_known_default()?);
        let mut stream = match TcpStream::connect(proxy).await {
            Ok(stream) => stream,
            Err(error) => {
                tracing::warn!("the proxy of PURRLOR_PROXY can't be reached: {error}");
                return None;
            }
        };
        let plain = |text: &str| percent_encoding::percent_decode_str(text).collect::<Vec<u8>>();
        let who = match (self.proxy.username(), self.proxy.password()) {
            ("", None) => String::new(),
            (name, password) => format!("Proxy-Authorization: Basic {}\r\n", BASE64.encode(&[plain(name), b":".to_vec(), plain(password.unwrap_or_default())].concat())),
        };
        stream.write_all(format!("CONNECT {to} HTTP/1.1\r\nHost: {to}\r\n{who}\r\n").as_bytes()).await.ok()?;
        let mut head = Vec::new();
        // One at a time: what comes behind the head isn't for here.
        while !head.ends_with(b"\r\n\r\n") {
            if head.len() as u64 > HEAD {
                return None;
            }
            head.push(stream.read_u8().await.ok()?);
        }
        let head = String::from_utf8_lossy(&head);
        let status = head.split_whitespace().nth(1).unwrap_or_default();
        if !status.starts_with('2') {
            tracing::info!("the proxy of PURRLOR_PROXY doesn't connect to {to}: {status}");
            return None;
        }
        Some(stream)
    }
}

async fn listen(listener: TcpListener, through: Arc<Through>) {
    loop {
        match listener.accept().await {
            Ok((from, _)) => {
                let through = through.clone();
                tokio::spawn(async move { serve(&through, from).await });
            }
            // Too many open files, most likely.
            Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
        }
    }
}

/// One connection of `reqwest`: `CONNECT host:port` for https, and a whole request with a full address for http.
async fn serve(through: &Through, from: TcpStream) -> Option<()> {
    let mut from = BufReader::new(from);
    let asked = timeout(PATIENCE, async {
        let (first, rest) = head(&mut from).await?;
        let to = [To::Anywhere, To::Approved].into_iter().find(|to| {
            let word = format!("Basic {}", BASE64.encode(format!("purrlor:{}", through.words[*to as usize]).as_bytes()));
            rest.iter().any(|(name, value)| name.eq_ignore_ascii_case("proxy-authorization") && *value == word)
        })?;
        let [method, address, _] = first.split(' ').collect::<Vec<_>>()[..] else { return None };
        if method == "CONNECT" {
            let (host, port) = address.rsplit_once(':')?;
            return Some((through.reach(host, port.parse().ok()?, to).await, String::new()));
        }
        let address = Url::parse(address).ok().filter(|address| address.scheme() == "http")?;
        // As the site itself wants it. One connection is for one request, since the next may be for another site.
        let query = address.query().map(|query| format!("?{query}")).unwrap_or_default();
        let mut head = format!("{method} {}{query} HTTP/1.1\r\n", address.path());
        for (name, value) in rest.iter().filter(|(name, _)| !["proxy-authorization", "proxy-connection", "connection"].contains(&name.to_ascii_lowercase().as_str())) {
            head += &format!("{name}: {value}\r\n");
        }
        Some((through.reach(address.host_str()?, address.port_or_known_default()?, to).await, head + "Connection: close\r\n\r\n"))
    });
    let (to, head) = asked.await.ok().flatten().unwrap_or_default();
    let Some(mut to) = to else {
        return from.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.ok();
    };
    if head.is_empty() {
        from.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.ok()?;
    } else {
        to.write_all(head.as_bytes()).await.ok()?;
    }
    let (mut in_from, mut out_from) = tokio::io::split(from);
    let (mut in_to, mut out_to) = to.split();
    // Until one of them is done: then nobody waits for the other any more.
    tokio::select! {
        _ = tokio::io::copy(&mut in_from, &mut out_to) => {}
        _ = tokio::io::copy(&mut in_to, &mut out_from) => {}
    }
    out_from.shutdown().await.ok()
}

/// The first line of a request and its headers.
async fn head(from: &mut BufReader<TcpStream>) -> Option<(String, Vec<(String, String)>)> {
    let mut lines = from.take(HEAD).lines();
    let first = lines.next_line().await.ok()??;
    let mut rest = Vec::new();
    loop {
        let line = lines.next_line().await.ok()??;
        let Some((name, value)) = line.split_once(':') else { return line.is_empty().then_some((first, rest)) };
        rest.push((name.to_owned(), value.trim().to_owned()));
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use std::sync::Mutex;

    use super::*;

    type Said = Arc<Mutex<Vec<String>>>;

    /// A site that answers with the request it got.
    async fn site() -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let here = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((from, _)) = listener.accept().await {
                let mut from = BufReader::new(from);
                let (first, rest) = head(&mut from).await.unwrap();
                let body = format!("{first}|{}", rest.iter().map(|(name, value)| format!("{}: {value}", name.to_lowercase())).collect::<Vec<_>>().join("|"));
                from.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
            }
        });
        here
    }

    /// A proxy that notes what it is asked for, and connects to that on this machine only: names to `named`.
    async fn proxy(named: SocketAddr) -> (Url, Said) {
        let (listener, said) = (TcpListener::bind("127.0.0.1:0").await.unwrap(), Said::default());
        let (here, notes) = (listener.local_addr().unwrap(), said.clone());
        tokio::spawn(async move {
            while let Ok((from, _)) = listener.accept().await {
                let mut from = BufReader::new(from);
                let (first, rest) = head(&mut from).await.unwrap();
                let who = rest.iter().find(|(name, _)| name == "Proxy-Authorization").map(|(_, value)| value.clone()).unwrap_or_default();
                notes.lock().unwrap().push(format!("{first} {who}"));
                let to = first.split(' ').nth(1).unwrap();
                let to = if to == "cats.example:80" { named.to_string() } else { to.to_owned() };
                if !to.starts_with("127.0.0.1:") {
                    from.write_all(b"HTTP/1.1 403 Forbidden\r\n\r\n").await.unwrap();
                    continue;
                }
                let mut to = TcpStream::connect(to).await.unwrap();
                from.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n").await.unwrap();
                tokio::spawn(async move { tokio::io::copy_bidirectional(&mut from, &mut to).await });
            }
        });
        (format!("http://cat:p%40w@{here}").parse().unwrap(), said)
    }

    /// A way through a proxy, a client for strangers' addresses and one for approved servers.
    fn through(proxy: Url, names: bool, site: SocketAddr) -> (Way, reqwest::Client, reqwest::Client) {
        let sites = TestSites::default();
        sites.add("cats.example", site);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let all = Arc::new(Through { proxy, names, sites: sites.clone(), here: listener.local_addr().unwrap(), words: ["one".into(), "two".into()] });
        tokio::spawn(listen(TcpListener::from_std(listener).unwrap(), all.clone()));
        let way = Way(Some(all));
        let (strangers, approved) = (guard::client(&way, sites).unwrap().build().unwrap(), way.set(reqwest::Client::builder(), To::Approved).unwrap().build().unwrap());
        (way, strangers, approved)
    }

    fn all(said: &Said) -> Vec<String> {
        std::mem::take(&mut *said.lock().unwrap())
    }

    #[tokio::test]
    async fn the_proxy_is_told_where_to_go() {
        let site = site().await;
        let (proxy, said) = proxy(site).await;
        for (names, asked) in [(false, site.to_string()), (true, "cats.example:80".into())] {
            let (_, strangers, _) = through(proxy.clone(), names, site);
            for _ in 0..2 {
                let answer = strangers.get("http://cats.example/a?b=c#d").header("x-cat", "mochi").send().await.unwrap().text().await.unwrap();
                assert!(answer.starts_with("GET /a?b=c HTTP/1.1|") && answer.contains("host: cats.example") && answer.contains("x-cat: mochi"), "{answer}");
                // The site hears nothing of any proxy.
                assert!(!answer.contains("proxy"), "{answer}");
                assert_eq!(all(&said), [format!("CONNECT {asked} HTTP/1.1 Basic {}", BASE64.encode(b"cat:p@w"))]);
            }
        }
    }

    /// The guard is the same with a proxy: what leads inside never gets as far as that.
    #[tokio::test]
    async fn no_stranger_leads_inside_through_it() {
        let site = site().await;
        let (proxy, said) = proxy(site).await;
        for names in [false, true] {
            let (way, strangers, approved) = through(proxy.clone(), names, site);
            for inside in [format!("http://{site}/"), format!("http://localhost:{}/", site.port()), "https://localhost/".into(), "http://10.0.0.1/".into(), "https://[::1]/".into(), "http://169.254.169.254/latest/".into()] {
                let answer = strangers.get(&inside).send().await;
                assert!(answer.is_err() || answer.is_ok_and(|answer| answer.status() == 502), "{inside}");
                assert!(way.reach(&inside.parse().unwrap(), To::Anywhere).await.is_none(), "{inside}");
            }
            assert!(all(&said).is_empty());
            // A server that an admin approved may be in this network. There the proxy isn't asked.
            assert_eq!(approved.get(format!("http://localhost:{}/", site.port())).send().await.unwrap().status(), 200);
            assert!(all(&said).is_empty());
            // What is outside goes through it, whoever asks. This one says no.
            for client in [&strangers, &approved] {
                assert!(client.get("https://8.8.8.8/").send().await.is_err());
                assert_eq!(all(&said).len(), 1);
            }
            assert!(way.reach(&"https://8.8.8.8/".parse().unwrap(), To::Approved).await.is_none());
            assert!(all(&said)[0].starts_with("CONNECT 8.8.8.8:443 "));
        }
    }

    /// What listens here serves nobody else on this machine.
    #[tokio::test]
    async fn others_cannot_use_it() {
        let site = site().await;
        let (proxy, said) = proxy(site).await;
        let (way, ..) = through(proxy, false, site);
        let here = way.0.unwrap().here;
        for client in [Proxy::all(format!("http://{here}")).unwrap(), Proxy::all(format!("http://{here}")).unwrap().basic_auth("purrlor", "three")] {
            let client = reqwest::Client::builder().proxy(client).build().unwrap();
            assert_eq!(client.get("http://cats.example/").send().await.unwrap().status(), 502);
        }
        assert!(all(&said).is_empty());
    }
}
