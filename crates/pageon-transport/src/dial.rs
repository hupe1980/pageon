//! Dialing: Happy Eyeballs over vetted addresses, and a socket that counts its bytes.

use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;

use crate::{Counters, Error};

/// The delay before racing the next address (RFC 8305 recommends 250 ms).
pub const STAGGER: Duration = Duration::from_millis(250);

/// A TCP stream that adds every byte read and written to its transport's counters.
pub struct Counted {
    inner: TcpStream,
    counters: Arc<Counters>,
}

impl Counted {
    pub fn new(inner: TcpStream, counters: Arc<Counters>) -> Self {
        let _ = inner.set_nodelay(true);
        Self { inner, counters }
    }
}

impl AsyncRead for Counted {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let r = Pin::new(&mut self.inner).poll_read(cx, buf);
        let n = buf.filled().len() - before;
        if n > 0 {
            self.counters.add(n as u64, 0);
        }
        r
    }
}

impl AsyncWrite for Counted {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let r = Pin::new(&mut self.inner).poll_write(cx, buf);
        if let Poll::Ready(Ok(n)) = r {
            self.counters.add(0, n as u64);
        }
        r
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[std::io::IoSlice<'_>],
    ) -> Poll<std::io::Result<usize>> {
        let r = Pin::new(&mut self.inner).poll_write_vectored(cx, bufs);
        if let Poll::Ready(Ok(n)) = r {
            self.counters.add(0, n as u64);
        }
        r
    }

    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// Interleaves address families, the first family as resolved first (RFC 8305 §4).
pub(crate) fn interleave(ips: Vec<IpAddr>) -> Vec<IpAddr> {
    let first_v6 = ips.first().is_some_and(IpAddr::is_ipv6);
    let (a, b): (Vec<IpAddr>, Vec<IpAddr>) =
        ips.into_iter().partition(|ip| ip.is_ipv6() == first_v6);
    let mut out = Vec::with_capacity(a.len() + b.len());
    let (mut a, mut b) = (a.into_iter(), b.into_iter());
    loop {
        match (a.next(), b.next()) {
            (None, None) => return out,
            (x, y) => out.extend(x.into_iter().chain(y)),
        }
    }
}

/// Connects to the first address that answers, starting the next attempt after [`STAGGER`]
/// or as soon as one fails.
pub async fn connect(ips: Vec<IpAddr>, port: u16) -> Result<TcpStream, Error> {
    let addrs: Vec<SocketAddr> = interleave(ips)
        .into_iter()
        .map(|ip| SocketAddr::new(ip, port))
        .collect();
    let mut pending = tokio::task::JoinSet::new();
    let mut next = addrs.into_iter();
    let mut last = Error::Network("no address to connect to".into());
    loop {
        if let Some(addr) = next.next() {
            pending.spawn(async move { TcpStream::connect(addr).await.map_err(|e| (addr, e)) });
        } else if pending.is_empty() {
            return Err(last);
        }
        let more = next.len() > 0;
        tokio::select! {
            done = pending.join_next() => match done {
                Some(Ok(Ok(s))) => return Ok(s),
                Some(Ok(Err((addr, e)))) => last = Error::Network(format!("connecting to {addr}: {e}")),
                Some(Err(_)) => {}
                None if !more => return Err(last),
                None => {}
            },
            () = tokio::time::sleep(STAGGER), if more => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interleaves_families() {
        let ips: Vec<IpAddr> = ["::1", "::2", "1.1.1.1", "2.2.2.2", "::3"]
            .iter()
            .map(|s| s.parse().unwrap())
            .collect();
        let got: Vec<String> = interleave(ips).iter().map(ToString::to_string).collect();
        assert_eq!(got, ["::1", "1.1.1.1", "::2", "2.2.2.2", "::3"]);
    }

    #[tokio::test]
    async fn falls_back_to_the_next_address() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        // ::1 refuses this port (nothing listens there on IPv6), 127.0.0.1 accepts.
        let s = connect(
            vec!["::1".parse().unwrap(), "127.0.0.1".parse().unwrap()],
            port,
        )
        .await;
        assert!(s.is_ok(), "{:?}", s.err());
    }
}
