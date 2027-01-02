//! Where the server will connect because a stranger said so: a link in a message, or where to push someone's
//! notifications. It must be the public web and nothing else: every name is looked up once, every address it
//! gives is checked, and the connection goes to one of those. The same rules again for every redirect.
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::{Arc, RwLock},
    time::Duration,
};

use reqwest::{Client, ClientBuilder, Url, dns, redirect};

use crate::outgoing::{To, Way};

const PORTS: [u16; 4] = [80, 443, 8080, 8443];
const PRIVATE_ENDINGS: [&str; 6] = [".local", ".localhost", ".internal", ".lan", ".home", ".arpa"];

fn v4(address: Ipv4Addr) -> bool {
    let [a, b, c, _] = address.octets();
    !(a == 0
        || a == 10
        || a == 127
        // Carrier-grade NAT, and the metadata service of one cloud.
        || (a == 100 && (64..128).contains(&b))
        // Link-local, where most clouds keep theirs.
        || (a == 169 && b == 254)
        || (a == 172 && (16..32).contains(&b))
        || (a == 192 && b == 168)
        || (a == 192 && b == 0 && (c == 0 || c == 2))
        || (a == 192 && b == 88 && c == 99)
        || (a == 198 && (18..20).contains(&b))
        || (a == 198 && b == 51 && c == 100)
        || (a == 203 && b == 0 && c == 113)
        // Multicast, reserved and broadcast.
        || a >= 224)
}

fn v6(address: Ipv6Addr) -> bool {
    let s = address.segments();
    let inside = || Ipv4Addr::from((u32::from(s[6]) << 16) | u32::from(s[7]));
    // An IPv4 address written as IPv6, or one that a translator turns back into IPv4: judged as that.
    if s[..5] == [0; 5] && (s[5] == 0xffff || (s[5] == 0 && (s[6] != 0 || s[7] > 1))) || s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        return v4(inside());
    }
    // Only what is handed out as the public internet.
    if s[0] & 0xe000 != 0x2000 {
        return false;
    }
    // Teredo, benchmarking and documentation, 6to4, and the newer documentation block.
    !((s[0] == 0x2001 && (s[1] == 0 || s[1] == 2 || s[1] == 0xdb8)) || s[0] == 0x2002 || (s[0] == 0x3fff && s[1] < 0x1000))
}

/// Whether an address is one on the public internet.
pub fn public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => v4(address),
        IpAddr::V6(address) => v6(address),
    }
}

/// Test pages: names that lead to a server on this machine. Only test builds can have any.
#[derive(Clone, Default)]
pub struct TestSites(#[cfg_attr(not(feature = "test-sites"), allow(dead_code))] Arc<RwLock<HashMap<String, SocketAddr>>>);

impl TestSites {
    #[cfg(feature = "test-sites")]
    pub fn add(&self, name: &str, address: SocketAddr) {
        self.0.write().unwrap_or_else(std::sync::PoisonError::into_inner).insert(name.to_owned(), address);
    }

    /// Whether this is one of them. Never, in what ships.
    pub fn has(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    pub fn get(&self, name: &str) -> Option<SocketAddr> {
        self.0.read().unwrap_or_else(std::sync::PoisonError::into_inner).get(name).copied()
    }
}

/// A client for such addresses. It follows no redirect by itself, so that each can be checked.
pub fn client(way: &Way, sites: TestSites) -> Result<ClientBuilder, String> {
    let builder = Client::builder()
        .dns_resolver(Arc::new(Resolver(sites)))
        .redirect(redirect::Policy::none())
        .referer(false)
        // Every request connects anew, to an address just checked.
        .pool_max_idle_per_host(0)
        .connect_timeout(Duration::from_secs(5));
    // A proxy would look names up itself, past the check, so with one the check is made on the way to it.
    way.set(builder, To::Anywhere)
}

/// The address of a page, if it may be asked for at all. Where its name leads is checked when connecting.
pub fn address(text: &str) -> Option<Url> {
    if text.len() > 2048 {
        return None;
    }
    let mut url = Url::parse(text).ok()?;
    url.set_fragment(None);
    let web = matches!(url.scheme(), "http" | "https") && url.username().is_empty() && url.password().is_none();
    if !web || !PORTS.contains(&url.port_or_known_default()?) {
        return None;
    }
    // The parser has already turned every way of writing a number, such as `0x7f.1`, into the plain one.
    let host = url.host_str()?.trim_end_matches('.').to_ascii_lowercase();
    match host.trim_start_matches('[').trim_end_matches(']').parse::<IpAddr>() {
        Ok(ip) if !public(ip) => return None,
        Ok(_) => {}
        Err(_) if !host.contains('.') || host == "localhost" || PRIVATE_ENDINGS.iter().any(|end| host.ends_with(end)) => return None,
        Err(_) => {}
    }
    Some(url)
}

/// Looks a name up for the fetcher, and hands on only addresses that passed. The connection is made to one of
/// these and the name isn't looked up again, so a name that changes its answer gains nothing.
pub struct Resolver(pub TestSites);

impl dns::Resolve for Resolver {
    fn resolve(&self, name: dns::Name) -> dns::Resolving {
        let test = self.0.get(name.as_str());
        Box::pin(async move {
            if let Some(address) = test {
                return Ok(Box::new(std::iter::once(address)) as dns::Addrs);
            }
            let found: Vec<SocketAddr> = tokio::net::lookup_host((name.as_str(), 0)).await?.collect();
            // One private address among them, and the name isn't trusted at all.
            if found.is_empty() || !found.iter().all(|address| public(address.ip())) {
                return Err("refused".into());
            }
            Ok(Box::new(found.into_iter()) as dns::Addrs)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_public_web() {
        for bad in [
            "file:///etc/passwd", "ftp://a.example/", "gopher://a.example/", "data:text/html,x", "http://user@a.example/", "http://a:b@a.example/",
            "http://a.example:22/", "http://a.example:6379/", "http://localhost/", "http://localhost./", "http://db/", "http://printer.local/",
            "http://x.internal/", "http://x.LAN./", "http://a.home.arpa/", "http://127.0.0.1/", "http://127.1/", "http://2130706433/", "http://0x7f.0.0.1/",
            "http://0177.0.0.1/", "http://0/", "http://10.0.0.1/", "http://100.64.0.1/", "http://100.100.100.200/", "http://169.254.169.254/latest/",
            "http://172.16.0.1/", "http://172.31.255.255/", "http://192.168.1.1/", "http://192.0.0.192/", "http://198.18.0.1/", "http://224.0.0.1/",
            "http://255.255.255.255/", "http://[::]/", "http://[::1]/", "http://[::ffff:127.0.0.1]/", "http://[::ffff:a9fe:a9fe]/", "http://[::127.0.0.1]/",
            "http://[64:ff9b::7f00:1]/", "http://[64:ff9b:1::1]/", "http://[fc00::1]/", "http://[fd00:ec2::254]/", "http://[fe80::1]/", "http://[fec0::1]/",
            "http://[ff02::1]/", "http://[100::1]/", "http://[2001:db8::1]/", "http://[2002:7f00:1::]/", "http://[2001:0:4136::1]/", "http://[3fff::1]/",
            "http:///x", "https://",
        ] {
            assert!(address(bad).is_none(), "{bad}");
        }
        for good in ["http://a.example/x?y=1#z", "https://a.example:8443/", "http://8.8.8.8:8080/", "http://172.32.0.1/", "http://[2606:4700::1111]/", "https://[::ffff:8.8.8.8]/"] {
            assert!(address(good).is_some(), "{good}");
        }
    }

    /// The check behind the address check: a name that leads inside.
    #[tokio::test]
    async fn a_name_that_leads_inside_is_refused() {
        use reqwest::dns::Resolve;
        // `localhost` is looked up on this machine, so no name server is asked.
        let answer = Resolver(TestSites::default()).resolve("localhost".parse().expect("a name")).await;
        assert!(answer.is_err());
    }
}
