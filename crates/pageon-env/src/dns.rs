//! System lookups can outlive a session. Only address resolution runs on
//! the shared pool, so a late answer cannot initiate a connection.
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::sync::LazyLock;
use tokio::runtime::{Builder, Runtime};
use tokio::sync::Semaphore;

use crate::NetError;

const MAX_LOOKUPS: usize = 32;
static SLOTS: Semaphore = Semaphore::const_new(MAX_LOOKUPS);
static POOL: LazyLock<std::io::Result<Runtime>> = LazyLock::new(|| {
    Builder::new_current_thread()
        .max_blocking_threads(MAX_LOOKUPS)
        .thread_name("pageon-dns")
        .build()
});

async fn lookup(
    slots: &'static Semaphore,
    work: impl FnOnce() -> std::io::Result<Vec<SocketAddr>> + Send + 'static,
) -> Result<Vec<SocketAddr>, NetError> {
    // Tokio's blocking queue has no admission limit. Keep the permit in
    // the worker even if the caller times out and drops its join handle.
    let slot = slots
        .try_acquire()
        .map_err(|_| NetError::Network("DNS lookup capacity reached".into()))?;
    let pool = POOL
        .as_ref()
        .map_err(|e| NetError::Network(e.to_string()))?;
    pool.spawn_blocking(move || {
        let _slot = slot;
        work()
    })
    .await
    .map_err(|_| NetError::Network("DNS worker failed".into()))?
    .map_err(|e| NetError::Network(e.to_string()))
}

#[derive(Clone, Copy)]
pub(crate) struct Resolver {
    pub public_only: bool,
}

impl Resolver {
    pub(crate) async fn addresses(
        &self,
        host: &str,
        port: u16,
    ) -> Result<Vec<SocketAddr>, NetError> {
        let mut addresses = if let Ok(ip) = host.parse::<IpAddr>() {
            vec![SocketAddr::new(ip, port)]
        } else {
            let name = host.to_owned();
            lookup(&SLOTS, move || {
                (name.as_str(), port)
                    .to_socket_addrs()
                    .map(Iterator::collect)
            })
            .await?
        };
        let first = addresses
            .first()
            .ok_or_else(|| NetError::Network(format!("{host} has no address")))?
            .ip();
        if self.public_only {
            addresses.retain(|a| crate::is_public(a.ip()));
            if addresses.is_empty() {
                return Err(NetError::Blocked(format!(
                    "{host} resolves to the private network address {first}"
                )));
            }
        }
        Ok(addresses)
    }
}

impl reqwest::dns::Resolve for Resolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let resolver = *self;
        Box::pin(async move {
            let addresses = resolver.addresses(name.as_str(), 0).await?;
            Ok(Box::new(addresses.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

#[cfg(feature = "chrome")]
impl wreq::dns::Resolve for Resolver {
    fn resolve(&self, name: wreq::dns::Name) -> wreq::dns::Resolving {
        let resolver = *self;
        Box::pin(async move {
            let addresses = resolver.addresses(name.as_str(), 0).await?;
            Ok(Box::new(addresses.into_iter()) as wreq::dns::Addrs)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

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
                Err(NetError::Network(_))
            ));
        });
        drop(rt);
        release.send(()).unwrap();
        assert!(finished.recv_timeout(Duration::from_secs(1)).unwrap());
    }

    #[test]
    fn numeric_destinations_still_obey_the_address_policy() {
        let rt = Builder::new_current_thread().build().unwrap();
        for host in ["127.0.0.1", "::1", "::ffff:127.0.0.1"] {
            let public = Resolver { public_only: true };
            assert!(matches!(
                rt.block_on(public.addresses(host, 80)),
                Err(NetError::Blocked(_))
            ));
            let direct = Resolver { public_only: false };
            let resolved = rt.block_on(direct.addresses(host, 80)).unwrap();
            assert_eq!(resolved, [SocketAddr::new(host.parse().unwrap(), 80)]);
        }
    }
}
