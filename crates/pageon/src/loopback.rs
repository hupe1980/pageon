//! HTTP/1.1 for the servers on this machine (MCP, DevTools, the viewer, a takeover): one
//! request per connection, read under one deadline and with a bounded body.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

/// The longest request head.
const MAX_HEAD: usize = 64 * 1024;

/// 128 random bits as hex.
pub(crate) fn token() -> Result<String, String> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|e| format!("no randomness for the token: {e}"))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

/// One request.
pub(crate) struct Request {
    pub(crate) method: String,
    pub(crate) path: String,
    headers: Vec<(String, String)>,
    /// The body its `Content-Length` announces; `None` when that is over the limit.
    pub(crate) body: Option<Vec<u8>>,
}

impl Request {
    /// Reads a request that must have arrived within `patience`, however its bytes trickle in.
    /// `None`: too slow, too long a head, or not HTTP.
    #[allow(clippy::disallowed_methods)] // a socket deadline is real time
    pub(crate) fn read(stream: &TcpStream, patience: Duration, max_body: usize) -> Option<Self> {
        let deadline = Deadline {
            stream,
            until: Instant::now() + patience,
        };
        let mut r = BufReader::new(deadline.take((MAX_HEAD + max_body) as u64));
        let mut line = String::new();
        r.read_line(&mut line).ok()?;
        let mut parts = line.split_whitespace();
        let (method, path) = (parts.next()?.to_string(), parts.next()?.to_string());
        let mut headers = Vec::new();
        let mut head = line.len();
        loop {
            let mut h = String::new();
            if r.read_line(&mut h).ok()? == 0 {
                return None;
            }
            head += h.len();
            if head > MAX_HEAD {
                return None;
            }
            let h = h.trim_end();
            if h.is_empty() {
                break;
            }
            if let Some((k, v)) = h.split_once(':') {
                headers.push((k.trim().to_string(), v.trim().to_string()));
            }
        }
        let mut request = Self {
            method,
            path,
            headers,
            body: None,
        };
        let len = match request.header("content-length") {
            Some(v) => v.parse().ok()?,
            None => 0,
        };
        if len <= max_body {
            let mut body = vec![0; len];
            r.read_exact(&mut body).ok()?;
            request.body = Some(body);
        }
        Some(request)
    }

    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub(crate) fn cookie(&self, name: &str) -> Option<&str> {
        self.header("cookie")?.split(';').find_map(|c| {
            let (k, v) = c.trim().split_once('=')?;
            (k == name).then_some(v)
        })
    }

    /// Whether its `Host` names this machine: a foreign name is DNS rebinding.
    pub(crate) fn is_for_loopback(&self) -> bool {
        let Some(host) = self.header("host") else {
            return false;
        };
        let name = match host.strip_prefix('[') {
            Some(v6) => v6.split(']').next().unwrap_or_default(),
            None => host.rsplit_once(':').map_or(host, |(name, _)| name),
        };
        ["127.0.0.1", "localhost", "::1"]
            .iter()
            .any(|own| name.eq_ignore_ascii_case(own))
    }

    /// Whether its `Host` names the server on `port` of this machine.
    pub(crate) fn is_for(&self, port: u16) -> bool {
        self.header("host")
            .is_some_and(|h| h == format!("127.0.0.1:{port}") || h == format!("localhost:{port}"))
    }

    /// Whether a page of another origin than the server on `port` sent it.
    pub(crate) fn is_foreign(&self, port: u16) -> bool {
        self.header("origin").is_some_and(|o| {
            o != format!("http://127.0.0.1:{port}") && o != format!("http://localhost:{port}")
        })
    }
}

/// A socket whose reads fail once a deadline has passed (a total, not a per-read, timeout).
struct Deadline<'a> {
    stream: &'a TcpStream,
    until: Instant,
}

impl Read for Deadline<'_> {
    #[allow(clippy::disallowed_methods)] // a socket deadline is real time
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let left = self.until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        self.stream.set_read_timeout(Some(left))?;
        (&mut &*self.stream).read(buf)
    }
}

/// Answers a request and ends its connection; `ctype` is empty for no body, `extra` holds
/// further header lines.
pub(crate) fn respond(mut s: &TcpStream, status: &str, ctype: &str, extra: &str, body: &[u8]) {
    let ctype = if ctype.is_empty() {
        String::new()
    } else {
        format!("Content-Type: {ctype}\r\n")
    };
    let head = format!(
        "HTTP/1.1 {status}\r\n{ctype}Content-Length: {}\r\nCache-Control: no-store\r\nX-Frame-Options: DENY\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n{extra}\r\n",
        body.len()
    );
    let _ = s.write_all(head.as_bytes());
    let _ = s.write_all(body);
    let _ = s.flush();
}

/// Answers with a line of text.
pub(crate) fn plain(s: &TcpStream, status: &str, msg: &str) {
    respond(s, status, "text/plain; charset=utf-8", "", msg.as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a server reads of `sent`, with 8 bytes of body at most.
    fn read(sent: &'static [u8]) -> Option<Request> {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let to = l.local_addr().unwrap();
        let client = std::thread::spawn(move || {
            let mut s = TcpStream::connect(to).unwrap();
            // A server may answer an oversized head before all of it is sent.
            let _ = s.write_all(sent);
            s
        });
        let (s, _) = l.accept().unwrap();
        let r = Request::read(&s, Duration::from_millis(300), 8);
        drop(client.join());
        r
    }

    #[test]
    fn reads_a_request_and_its_bounded_body() {
        let r = read(b"POST /a HTTP/1.1\r\nHost: localhost:1\r\nContent-Length: 2\r\nCookie: a=1; b=2\r\n\r\nhi").unwrap();
        assert_eq!((r.method.as_str(), r.path.as_str()), ("POST", "/a"));
        assert_eq!(r.body.as_deref(), Some(&b"hi"[..]));
        assert_eq!(r.cookie("b"), Some("2"));
        assert!(r.is_for(1) && !r.is_for(2) && !r.is_foreign(1));
        let long = read(b"POST /a HTTP/1.1\r\nContent-Length: 9\r\n\r\n123456789").unwrap();
        assert!(long.body.is_none());
    }

    #[test]
    fn drops_what_is_slow_or_not_http() {
        assert!(
            read(b"POST /a HTTP/1.1\r\nHost: x\r\n").is_none(),
            "no end of head"
        );
        assert!(read(b"\r\n\r\n").is_none());
        assert!(read(b"POST /a HTTP/1.1\r\nContent-Length: -1\r\n\r\n").is_none());
        assert!(read(b"POST /a HTTP/1.1\r\nContent-Length: 5\r\n\r\nhi").is_none());
    }

    #[test]
    fn knows_its_own_names() {
        let host = |h: &str| {
            Request {
                method: String::new(),
                path: String::new(),
                headers: vec![("Host".into(), h.into())],
                body: None,
            }
            .is_for_loopback()
        };
        for own in [
            "127.0.0.1:9",
            "localhost",
            "LOCALHOST:80",
            "[::1]:9",
            "[::1]",
        ] {
            assert!(host(own), "{own}");
        }
        for foreign in ["evil.example", "127.0.0.1.evil.example:9", "[::2]:9", ""] {
            assert!(!host(foreign), "{foreign}");
        }
    }
}
