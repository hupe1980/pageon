//! Name resolution with vetting and a bounded cache.
//!
//! System lookups run on a shared blocking pool with an admission limit, so a slow resolver
//! cannot pile up threads and a dropped session never waits for one. Answers are cached for
//! [`TTL`] (getaddrinfo exposes no TTL), and every address is vetted against the grant at
//! dial time, cached or not.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use tokio::runtime::{Builder, Runtime};
use tokio::sync::Semaphore;

use crate::{Error, Grant};

/// How long an answer is reused.
pub const TTL: Duration = Duration::from_secs(60);
/// Most cached names per transport.
pub const MAX_NAMES: usize = 256;
const MAX_LOOKUPS: usize = 32;

static SLOTS: Semaphore = Semaphore::const_new(MAX_LOOKUPS);
static POOL: LazyLock<std::io::Result<Runtime>> = LazyLock::new(|| {
    Builder::new_current_thread()
        .max_blocking_threads(MAX_LOOKUPS)
        .thread_name("pageon-dns")
        .build()
});

/// The loopback addresses `localhost` means. Never asks DNS.
pub const LOCALHOST: [IpAddr; 2] = [
    IpAddr::V4(Ipv4Addr::LOCALHOST),
    IpAddr::V6(Ipv6Addr::LOCALHOST),
];

async fn lookup(
    slots: &'static Semaphore,
    work: impl FnOnce() -> std::io::Result<Vec<SocketAddr>> + Send + 'static,
) -> Result<Vec<SocketAddr>, Error> {
    // Tokio's blocking queue has no admission limit. Keep the permit in
    // the worker even if the caller times out and drops its join handle.
    let slot = slots
        .try_acquire()
        .map_err(|_| Error::Network("DNS lookup capacity reached".into()))?;
    let pool = POOL.as_ref().map_err(crate::net)?;
    pool.spawn_blocking(move || {
        let _slot = slot;
        work()
    })
    .await
    .map_err(|_| Error::Network("DNS worker failed".into()))?
    .map_err(crate::net)
}

/// Each address once, in the order first given: `getaddrinfo` answers once per socket type,
/// and a repeated address would be dialed again.
fn distinct(ips: impl Iterator<Item = IpAddr>) -> Vec<IpAddr> {
    let mut out: Vec<IpAddr> = Vec::new();
    for ip in ips {
        if !out.contains(&ip) {
            out.push(ip);
        }
    }
    out
}

#[test]
fn each_address_is_kept_once_in_first_seen_order() {
    let a: IpAddr = "2001:db8::1".parse().unwrap_or_else(|e| panic!("{e}"));
    let b: IpAddr = "192.0.2.1".parse().unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(distinct([a, a, b, a, b].into_iter()), [a, b]);
}

/// Cached answers by host name.
#[derive(Default)]
pub struct Resolver {
    cache: Mutex<HashMap<String, (Vec<IpAddr>, Instant)>>,
}

impl Resolver {
    /// The addresses `host` may be dialed at under `grant`, vetted.
    pub async fn resolve(&self, host: &str, grant: Grant) -> Result<Vec<IpAddr>, Error> {
        let host = host.trim_start_matches('[').trim_end_matches(']');
        let all = if let Ok(ip) = host.parse::<IpAddr>() {
            vec![ip]
        } else if grant == Grant::Loopback {
            let d = host.trim_end_matches('.').to_ascii_lowercase();
            if d != "localhost" && !d.ends_with(".localhost") {
                return Err(Error::Blocked(format!(
                    "{host} is not a loopback destination"
                )));
            }
            LOCALHOST.to_vec()
        } else {
            self.lookup(host).await?
        };
        vet(host, all, grant)
    }

    // A DNS answer's age is real time, as a network deadline is.
    #[allow(clippy::disallowed_methods)]
    async fn lookup(&self, host: &str) -> Result<Vec<IpAddr>, Error> {
        let key = host.to_ascii_lowercase();
        if let Ok(c) = self.cache.lock()
            && let Some((ips, at)) = c.get(&key)
            && at.elapsed() < TTL
        {
            return Ok(ips.clone());
        }
        let name = key.clone();
        let ips = distinct(
            lookup(&SLOTS, move || {
                (name.as_str(), 0).to_socket_addrs().map(Iterator::collect)
            })
            .await?
            .into_iter()
            .map(|a: SocketAddr| a.ip()),
        );
        if let Ok(mut c) = self.cache.lock() {
            if c.len() >= MAX_NAMES {
                c.retain(|_, (_, at)| at.elapsed() < TTL);
                if c.len() >= MAX_NAMES
                    && let Some(oldest) = c
                        .iter()
                        .min_by_key(|(_, (_, at))| *at)
                        .map(|(k, _)| k.clone())
                {
                    c.remove(&oldest);
                }
            }
            c.insert(key, (ips.clone(), Instant::now()));
        }
        Ok(ips)
    }
}

/// Keeps the addresses `grant` allows. Refuses when none is left.
pub fn vet(host: &str, mut ips: Vec<IpAddr>, grant: Grant) -> Result<Vec<IpAddr>, Error> {
    let first = *ips
        .first()
        .ok_or_else(|| Error::Network(format!("{host} has no address")))?;
    match grant {
        Grant::Any => {}
        Grant::Public => ips.retain(|ip| is_public(*ip)),
        Grant::Loopback => ips.retain(IpAddr::is_loopback),
    }
    if ips.is_empty() {
        return Err(Error::Blocked(match grant {
            Grant::Loopback => format!("{host} is not a loopback address"),
            _ => format!("{host} resolves to the private network address {first}"),
        }));
    }
    Ok(ips)
}

/// Whether `ip` is a public unicast address. Everything else (loopback, private, link-local,
/// unique-local, CGNAT, benchmarking, unspecified, multicast, reserved, broadcast; IPv4
/// embedded in IPv6) is the private network.
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => is_public_v6(v6),
    }
}

/// Whether a host (name or literal) is on the private network without asking DNS: an IP
/// literal that is not public, or `localhost` / `*.localhost` (trailing dots ignored).
pub fn private_host(host: &str) -> bool {
    let h = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = h.parse::<IpAddr>() {
        return !is_public(ip);
    }
    let d = h.trim_end_matches('.').to_ascii_lowercase();
    d == "localhost" || d.ends_with(".localhost")
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(a == 0                                   // "this network", 0.0.0.0
        || a == 10                             // private
        || a == 127                            // loopback
        || (a == 100 && (64..128).contains(&b)) // CGNAT 100.64/10
        || (a == 169 && b == 254)              // link-local (cloud metadata)
        || (a == 172 && (16..32).contains(&b)) // private
        || (a == 192 && b == 0 && c == 0)      // IETF protocol assignments
        || (a == 192 && b == 168)              // private
        || (a == 198 && (b == 18 || b == 19))  // benchmarking
        || (a == 192 && b == 0 && c == 2)      // documentation TEST-NET-1
        || (a == 198 && b == 51 && c == 100)   // documentation TEST-NET-2
        || (a == 203 && b == 0 && c == 113)    // documentation TEST-NET-3
        || a >= 224) // multicast, reserved, broadcast
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = embedded_v4(ip) {
        return is_public_v4(v4);
    }
    let s = ip.segments();
    !(ip.is_unspecified()
        || ip.is_loopback()
        || (s[0] & 0xfe00) == 0xfc00 // unique local fc00::/7
        || (s[0] & 0xffc0) == 0xfe80 // link-local fe80::/10
        || (s[0] & 0xffc0) == 0xfec0 // site-local (deprecated) fec0::/10
        || (s[0] & 0xff00) == 0xff00 // multicast
        || (s[0] == 0x2001 && s[1] == 0x0db8) // documentation
        || (s[0] == 0x0064 && s[1] == 0xff9b && s[2] == 0x0001) // local-use NAT64 64:ff9b:1::/48
        || (s[0] == 0x0100 && s[1..4] == [0, 0, 0]) // discard-only 100::/64
        || s[..6] == [0, 0, 0, 0, 0, 0]) // IPv4-compatible (deprecated) and the rest of ::/96
}

/// IPv4 carried in an IPv6 address: mapped `::ffff:a.b.c.d`, NAT64 `64:ff9b::a.b.c.d`, 6to4
/// `2002:aabb:ccdd::/48`, and Teredo `2001:0::/32` (the client address, inverted).
fn embedded_v4(ip: Ipv6Addr) -> Option<Ipv4Addr> {
    let s = ip.segments();
    let v4 = |hi: u16, lo: u16| Ipv4Addr::new((hi >> 8) as u8, hi as u8, (lo >> 8) as u8, lo as u8);
    let tail = || v4(s[6], s[7]);
    if s[0] == 0x2002 {
        return Some(v4(s[1], s[2]));
    }
    if s[0] == 0x2001 && s[1] == 0 {
        return Some(v4(!s[6], !s[7]));
    }
    if s[..5] == [0, 0, 0, 0, 0] && s[5] == 0xffff {
        return Some(tail());
    }
    if s[0] == 0x64 && s[1] == 0xff9b && s[2..6] == [0, 0, 0, 0] {
        return Some(tail());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropping_a_session_does_not_wait_for_dns_or_free_its_slot() {
        static ONE: Semaphore = Semaphore::const_new(1);
        let (release, wait) = std::sync::mpsc::channel();
        let (done, finished) = std::sync::mpsc::channel();
        let rt = Builder::new_current_thread().enable_time().build().unwrap();
        rt.block_on(async {
            let delayed = lookup(&ONE, move || {
                let released = wait.recv_timeout(Duration::from_secs(3)).is_ok();
                done.send(released).unwrap();
                Ok(vec![])
            });
            assert!(
                tokio::time::timeout(Duration::from_millis(50), delayed)
                    .await
                    .is_err()
            );
            assert!(matches!(
                lookup(&ONE, || panic!("over capacity")).await,
                Err(Error::Network(_))
            ));
        });
        drop(rt);
        release.send(()).unwrap();
        assert!(finished.recv_timeout(Duration::from_secs(1)).unwrap());
    }

    #[test]
    fn numeric_destinations_still_obey_the_grant() {
        let rt = Builder::new_current_thread().build().unwrap();
        let r = Resolver::default();
        for host in ["127.0.0.1", "::1", "::ffff:127.0.0.1", "[::1]"] {
            assert!(matches!(
                rt.block_on(r.resolve(host, Grant::Public)),
                Err(Error::Blocked(_))
            ));
            assert_eq!(rt.block_on(r.resolve(host, Grant::Any)).unwrap().len(), 1);
        }
    }

    #[test]
    #[allow(clippy::disallowed_methods)]
    fn a_cached_answer_is_vetted_again() {
        let rt = Builder::new_current_thread().build().unwrap();
        let r = Resolver::default();
        r.cache.lock().unwrap().insert(
            "rebind.test".into(),
            (vec!["10.0.0.5".parse().unwrap()], Instant::now()),
        );
        assert!(matches!(
            rt.block_on(r.resolve("rebind.test", Grant::Public)),
            Err(Error::Blocked(m)) if m.contains("10.0.0.5")
        ));
        assert!(rt.block_on(r.resolve("rebind.test", Grant::Any)).is_ok());
    }

    #[test]
    fn loopback_grants_never_ask_dns() {
        let rt = Builder::new_current_thread().build().unwrap();
        let r = Resolver::default();
        assert_eq!(
            rt.block_on(r.resolve("localhost", Grant::Loopback))
                .unwrap(),
            LOCALHOST
        );
        assert!(
            rt.block_on(r.resolve("example.com", Grant::Loopback))
                .is_err()
        );
        assert!(rt.block_on(r.resolve("10.0.0.1", Grant::Loopback)).is_err());
    }
}
