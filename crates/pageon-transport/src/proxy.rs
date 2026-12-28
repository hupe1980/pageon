//! Proxies: HTTP and HTTPS proxies (absolute-form requests for `http:`, a `CONNECT` tunnel for
//! everything else) and SOCKS5 tunnels. With `socks5://` pageon resolves and vets the
//! destination itself and hands the proxy an address; with `socks5h://` the proxy resolves.

use std::net::IpAddr;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::Error;

/// Longest proxy reply head to a `CONNECT`.
const MAX_REPLY: usize = 8 * 1024;

/// How pageon talks to a proxy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scheme {
    /// `http://`: plain HTTP to the proxy.
    Http,
    /// `https://`: TLS to the proxy, then HTTP; a site's TLS runs inside that.
    Https,
    /// `socks5://`: pageon resolves and vets the destination, the proxy gets its address.
    Socks5,
    /// `socks5h://`: the proxy resolves the destination's name.
    Socks5h,
}

/// One proxy server.
#[derive(Clone, PartialEq, Eq)]
pub struct Server {
    /// Protocol to the proxy.
    pub scheme: Scheme,
    /// Host name or literal.
    pub host: String,
    /// Port.
    pub port: u16,
    /// `Proxy-Authorization` value, from the URL's user info.
    pub auth: Option<String>,
    /// User name and password, from the URL's user info (SOCKS5).
    user: Option<(String, String)>,
}

impl std::fmt::Debug for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?} {}:{}", self.scheme, self.host, self.port)?;
        if self.auth.is_some() {
            f.write_str(" (with credentials)")?;
        }
        Ok(())
    }
}

impl Server {
    fn parse(url: &str) -> Result<Self, Error> {
        // Never echo the URL: it may carry credentials.
        let bad = || Error::Network("invalid proxy URL".into());
        let uri: http::Uri = url.parse().map_err(|_| bad())?;
        let (scheme, default_port) = match uri.scheme_str() {
            Some("http") => (Scheme::Http, 80),
            Some("https") => (Scheme::Https, 443),
            Some("socks5") => (Scheme::Socks5, 1080),
            Some("socks5h") => (Scheme::Socks5h, 1080),
            _ => {
                return Err(Error::Network(
                    "unsupported proxy: use http://, https://, socks5:// or socks5h://".into(),
                ));
            }
        };
        let authority = uri.authority().ok_or_else(bad)?;
        let user = authority.as_str().rsplit_once('@').map(|(info, _)| {
            let (name, pass) = info.split_once(':').unwrap_or((info, ""));
            {
                let decode = |s| {
                    percent_encoding::percent_decode_str(s)
                        .decode_utf8_lossy()
                        .into_owned()
                };
                (decode(name), decode(pass))
            }
        });
        let auth = user.as_ref().map(|(name, pass)| {
            use base64::Engine as _;
            format!(
                "Basic {}",
                base64::engine::general_purpose::STANDARD.encode(format!("{name}:{pass}"))
            )
        });
        let host = authority.host();
        if host.is_empty() {
            return Err(bad());
        }
        Ok(Self {
            scheme,
            host: host.to_string(),
            port: authority.port_u16().unwrap_or(default_port),
            auth,
            user,
        })
    }
}

/// Proxies by scheme, with `NO_PROXY` exceptions.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Proxy {
    http: Option<Server>,
    https: Option<Server>,
    no_proxy: Vec<String>,
    /// Why a proxy variable cannot be used: every request it stands for fails, none goes
    /// direct.
    invalid: [Option<String>; 2],
}

impl Proxy {
    /// One proxy for every request.
    pub fn all(url: &str) -> Result<Self, Error> {
        let s = Server::parse(url)?;
        Ok(Self {
            http: Some(s.clone()),
            https: Some(s),
            no_proxy: Vec::new(),
            invalid: [None, None],
        })
    }

    /// `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY` and `NO_PROXY` (either case), if any is set.
    /// `HTTP_PROXY` is ignored in a CGI process (`REQUEST_METHOD` set), as curl does.
    pub fn from_env() -> Option<Self> {
        let var = |n: &str| {
            std::env::var(n)
                .or_else(|_| std::env::var(n.to_ascii_lowercase()))
                .ok()
                .filter(|v| !v.trim().is_empty())
        };
        let all = var("ALL_PROXY");
        let http = if std::env::var_os("REQUEST_METHOD").is_some() {
            None
        } else {
            var("HTTP_PROXY")
        }
        .or_else(|| all.clone());
        let https = var("HTTPS_PROXY").or(all);
        let mut invalid = [None, None];
        let mut parse = |value: Option<String>, i: usize| {
            let value = value?;
            // As curl reads it: without a scheme it is an HTTP proxy.
            let url = if value.contains("://") {
                value
            } else {
                format!("http://{value}")
            };
            Server::parse(&url)
                .map_err(|e| invalid[i] = Some(e.to_string()))
                .ok()
        };
        let (http, https) = (parse(http, 0), parse(https, 1));
        let p = Self {
            http,
            https,
            invalid,
            no_proxy: var("NO_PROXY")
                .map(|v| {
                    v.split(',')
                        .map(|s| s.trim().trim_start_matches('.').to_ascii_lowercase())
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default(),
        };
        (p != Self::default()).then_some(p)
    }

    /// The proxy for a destination, if any.
    pub(crate) fn server(&self, https: bool, host: &str) -> Result<Option<&Server>, Error> {
        let host = host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .trim_end_matches('.')
            .to_ascii_lowercase();
        if self
            .no_proxy
            .iter()
            .any(|n| n == "*" || host == *n || host.ends_with(&format!(".{n}")))
        {
            return Ok(None);
        }
        if let Some(why) = &self.invalid[usize::from(https)] {
            return Err(Error::Network(format!(
                "the proxy variable for {} cannot be used: {why}",
                if https { "https" } else { "http" }
            )));
        }
        Ok(if https { &self.https } else { &self.http }.as_ref())
    }
}

/// Opens a `CONNECT` tunnel to `host:port` over a connection to the proxy. The reply must be a
/// 2xx with no bytes after its head.
pub async fn tunnel<S: AsyncRead + AsyncWrite + Unpin>(
    io: &mut S,
    server: &Server,
    host: &str,
    port: u16,
) -> Result<(), Error> {
    let target = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let mut head = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n");
    if let Some(a) = &server.auth {
        head.push_str(&format!("Proxy-Authorization: {a}\r\n"));
    }
    head.push_str("\r\n");
    io.write_all(head.as_bytes()).await.map_err(crate::net)?;
    io.flush().await.map_err(crate::net)?;
    let mut reply = Vec::with_capacity(256);
    let mut b = [0u8; 1];
    // Byte by byte: anything after the head belongs to the tunnel.
    while !reply.ends_with(b"\r\n\r\n") {
        if reply.len() >= MAX_REPLY {
            return Err(Error::Network("the proxy's reply is too long".into()));
        }
        if io.read(&mut b).await.map_err(crate::net)? == 0 {
            return Err(Error::Network("the proxy closed the connection".into()));
        }
        reply.push(b[0]);
    }
    let line = reply
        .split(|c| *c == b'\n')
        .next()
        .map(|l| String::from_utf8_lossy(l).trim().to_string())
        .unwrap_or_default();
    let mut parts = line.split_whitespace();
    let (version, status) = (
        parts.next(),
        parts.next().and_then(|s| s.parse::<u16>().ok()),
    );
    match (version, status) {
        (Some("HTTP/1.1" | "HTTP/1.0"), Some(200..=299)) => Ok(()),
        (_, Some(407)) => Err(Error::Network(
            "the proxy needs credentials: put them in the proxy URL (http://user:pass@host:port)"
                .into(),
        )),
        _ => Err(Error::Network(format!(
            "the proxy refused the tunnel: {line}"
        ))),
    }
}

/// Where a SOCKS5 tunnel goes.
#[derive(Clone, Copy, Debug)]
pub enum Dest<'a> {
    /// An address pageon resolved and vetted (`socks5://`).
    Ip(IpAddr),
    /// A name the proxy resolves (`socks5h://`).
    Name(&'a str),
}

/// Opens a SOCKS5 tunnel (RFC 1928, with RFC 1929 user and password when the URL has them).
pub async fn socks5<S: AsyncRead + AsyncWrite + Unpin>(
    io: &mut S,
    server: &Server,
    dest: Dest<'_>,
    port: u16,
) -> Result<(), Error> {
    let io_err = |e: std::io::Error| Error::Network(format!("SOCKS5 proxy: {e}"));
    let greeting: &[u8] = if server.user.is_some() {
        &[5, 2, 0, 2]
    } else {
        &[5, 1, 0]
    };
    io.write_all(greeting).await.map_err(io_err)?;
    let mut choice = [0u8; 2];
    io.read_exact(&mut choice).await.map_err(io_err)?;
    match (choice, &server.user) {
        ([5, 0], _) => {}
        ([5, 2], Some((name, pass))) => {
            if name.len() > 255 || pass.len() > 255 {
                return Err(Error::Network(
                    "SOCKS5 credentials are limited to 255 bytes each".into(),
                ));
            }
            let mut m = vec![1, name.len() as u8];
            m.extend_from_slice(name.as_bytes());
            m.push(pass.len() as u8);
            m.extend_from_slice(pass.as_bytes());
            io.write_all(&m).await.map_err(io_err)?;
            let mut status = [0u8; 2];
            io.read_exact(&mut status).await.map_err(io_err)?;
            if status[1] != 0 {
                return Err(Error::Network(
                    "the SOCKS5 proxy refused the credentials in the proxy URL".into(),
                ));
            }
        }
        ([5, 0xff], None) | ([5, 2], None) => {
            return Err(Error::Network(
                "the SOCKS5 proxy needs credentials: put them in the proxy URL (socks5://user:pass@host:port)"
                    .into(),
            ));
        }
        _ => return Err(Error::Network("the proxy does not speak SOCKS5".into())),
    }
    let mut req = vec![5, 1, 0];
    match dest {
        Dest::Ip(IpAddr::V4(v4)) => {
            req.push(1);
            req.extend_from_slice(&v4.octets());
        }
        Dest::Ip(IpAddr::V6(v6)) => {
            req.push(4);
            req.extend_from_slice(&v6.octets());
        }
        Dest::Name(name) => {
            let name = name.trim_start_matches('[').trim_end_matches(']');
            if name.len() > 255 {
                return Err(Error::Network(
                    "the host name is too long for SOCKS5".into(),
                ));
            }
            req.push(3);
            req.push(name.len() as u8);
            req.extend_from_slice(name.as_bytes());
        }
    }
    req.extend_from_slice(&port.to_be_bytes());
    io.write_all(&req).await.map_err(io_err)?;
    let mut head = [0u8; 4];
    io.read_exact(&mut head).await.map_err(io_err)?;
    if head[0] != 5 {
        return Err(Error::Network("the proxy does not speak SOCKS5".into()));
    }
    if head[1] != 0 {
        let why = match head[1] {
            2 => "not allowed by its rules",
            3 => "network unreachable",
            4 => "host unreachable",
            5 => "connection refused",
            6 => "TTL expired",
            7 => "command not supported",
            8 => "address type not supported",
            _ => "general failure",
        };
        return Err(Error::Network(format!(
            "the SOCKS5 proxy could not connect: {why}"
        )));
    }
    // The bound address, unused.
    let skip = match head[3] {
        1 => 4,
        4 => 16,
        3 => {
            let mut n = [0u8; 1];
            io.read_exact(&mut n).await.map_err(io_err)?;
            usize::from(n[0])
        }
        _ => {
            return Err(Error::Network(
                "the SOCKS5 proxy's reply is malformed".into(),
            ));
        }
    };
    let mut rest = vec![0u8; skip + 2];
    io.read_exact(&mut rest).await.map_err(io_err)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_credentials_and_hides_them() {
        let p = Proxy::all("http://user:p%40ss@proxy.test:3128").unwrap();
        let s = p.server(true, "example.com").unwrap().unwrap();
        assert_eq!((s.host.as_str(), s.port), ("proxy.test", 3128));
        assert_eq!(s.auth.as_deref(), Some("Basic dXNlcjpwQHNz"));
        assert!(!format!("{p:?}").contains("pss"));
        assert!(Proxy::all("ftp://x:1").is_err());
        let socks = Proxy::all("socks5h://u:p@proxy.test").unwrap();
        let s = socks.server(true, "example.com").unwrap().unwrap();
        assert_eq!((s.scheme, s.port), (Scheme::Socks5h, 1080));
        assert_eq!(s.user, Some(("u".into(), "p".into())));
    }

    #[test]
    fn a_broken_proxy_variable_fails_its_requests() {
        let p = Proxy {
            invalid: [None, Some("unsupported proxy".into())],
            ..Proxy::default()
        };
        assert!(p.server(true, "example.com").is_err());
        assert!(matches!(p.server(false, "example.com"), Ok(None)));
    }

    #[test]
    fn no_proxy_matches_domains() {
        let mut p = Proxy::all("http://proxy:1").unwrap();
        p.no_proxy = vec!["internal.test".into()];
        assert!(p.server(true, "internal.test").unwrap().is_none());
        assert!(p.server(true, "a.internal.test").unwrap().is_none());
        assert!(p.server(true, "notinternal.test").unwrap().is_some());
    }

    #[tokio::test]
    async fn a_tunnel_needs_a_2xx_head_only() {
        let s = Server::parse("http://proxy:1").unwrap();
        for (reply, ok) in [
            (&b"HTTP/1.1 200 Connection established\r\n\r\n"[..], true),
            (b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n", false),
            (b"HTTP/1.1 302 Found\r\nLocation: /\r\n\r\n", false),
            (b"SSH-2.0\r\n\r\n", false),
        ] {
            let (mut a, mut b) = tokio::io::duplex(1 << 16);
            b.write_all(reply).await.unwrap();
            assert_eq!(tunnel(&mut a, &s, "example.com", 443).await.is_ok(), ok);
            let mut sent = vec![0; 128];
            let n = b.read(&mut sent).await.unwrap();
            assert!(sent[..n].starts_with(b"CONNECT example.com:443 HTTP/1.1\r\n"));
        }
    }

    #[tokio::test]
    async fn socks5_authenticates_and_names_the_destination() {
        let s = Server::parse("socks5h://user:pw@proxy:1080").unwrap();
        let (mut a, mut b) = tokio::io::duplex(1 << 16);
        // Method 2, credentials accepted, connected (bound 0.0.0.0:0).
        b.write_all(&[5, 2, 1, 0, 5, 0, 0, 1, 0, 0, 0, 0, 0, 0])
            .await
            .unwrap();
        socks5(&mut a, &s, Dest::Name("example.com"), 443)
            .await
            .unwrap();
        let mut sent = vec![0; 128];
        let n = b.read(&mut sent).await.unwrap();
        let mut want = vec![5, 2, 0, 2, 1, 4];
        want.extend_from_slice(b"user");
        want.push(2);
        want.extend_from_slice(b"pw");
        want.extend_from_slice(&[5, 1, 0, 3, 11]);
        want.extend_from_slice(b"example.com");
        want.extend_from_slice(&443u16.to_be_bytes());
        assert_eq!(sent[..n], want);
    }

    #[tokio::test]
    async fn socks5_reports_a_refusal() {
        let s = Server::parse("socks5://proxy:1080").unwrap();
        let (mut a, mut b) = tokio::io::duplex(1 << 16);
        b.write_all(&[5, 0, 5, 5, 0, 1, 0, 0, 0, 0, 0, 0])
            .await
            .unwrap();
        let ip: IpAddr = "93.184.216.34".parse().unwrap();
        let e = socks5(&mut a, &s, Dest::Ip(ip), 80).await.unwrap_err();
        assert_eq!(
            e,
            Error::Network("the SOCKS5 proxy could not connect: connection refused".into())
        );
    }
}
