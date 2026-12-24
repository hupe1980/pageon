//! A crawl's archive: a WARC/1.1 file (ISO 28500:2017) of every exchange the crawl's network
//! makes, written by an [`Env`] layer below the session policy (refused requests never reach
//! it) and above the transport (signatures are added below it).
//!
//! One gzip member per record, flushed as written, so a killed crawl leaves whole records.
//! Responses are stored as pageon received them after content decoding: the encoding headers
//! are removed and `Content-Length` is the stored body's. A `304` is a `revisit` record
//! (server-not-modified); a response served from the cache without a request adds nothing.
//! Signature headers are dropped and cookie values removed (names kept).

use std::cell::{Cell, RefCell};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use pageon_env::{
    CacheUse, Env, NetError, PasskeyCall, PasskeyReply, Profile, Recorder, Replay, Request,
    Response, StagedFile, StreamCall, StreamReply,
};
use sha1::Digest as _;

/// The most an archive file may grow to; beyond it, archiving stops and the summary says so.
pub const MAX_ARCHIVE_BYTES: u64 = 1 << 30;

/// Where a crawl's archive goes and what became of it, shared between the crawl and the layer.
#[derive(Debug)]
pub struct Archive {
    dir: PathBuf,
    cap: u64,
    path: RefCell<Option<PathBuf>>,
    file: RefCell<Option<std::fs::File>>,
    written: Cell<u64>,
    full: Cell<bool>,
    error: RefCell<Option<String>>,
    obey: bool,
}

impl Archive {
    /// An archive in `dir` (created on the first record), at most `cap` bytes; `obey` says
    /// whether the crawl respected robots.txt.
    pub fn new(dir: &Path, cap: u64, obey: bool) -> Rc<Self> {
        Rc::new(Self {
            obey,
            dir: dir.to_path_buf(),
            cap,
            path: RefCell::new(None),
            file: RefCell::new(None),
            written: Cell::new(0),
            full: Cell::new(false),
            error: RefCell::new(None),
        })
    }

    /// The archive file, once a record was written.
    pub fn path(&self) -> Option<PathBuf> {
        self.path.borrow().clone()
    }

    /// Whether archiving stopped at the size limit.
    pub fn full(&self) -> bool {
        self.full.get()
    }

    /// Why archiving stopped early (the file could not be written).
    pub fn error(&self) -> Option<String> {
        self.error.borrow().clone()
    }

    /// Creates `warc/<timestamp>.warc.gz` (0600, never an existing file) with its `warcinfo`.
    fn open(&self, now_ms: u64, user_agent: &str, id: String) -> Result<(), String> {
        crate::crawl::output::mkdir(&self.dir)?;
        let stamp: String = crate::trace::iso8601(now_ms)
            .chars()
            .filter(char::is_ascii_digit)
            .take(14)
            .collect();
        for n in 1..100 {
            let name = if n == 1 {
                format!("pageon-{stamp}.warc.gz")
            } else {
                format!("pageon-{stamp}-{n}.warc.gz")
            };
            let path = self.dir.join(name);
            let mut o = std::fs::OpenOptions::new();
            o.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
            match o.open(&path) {
                Ok(f) => {
                    *self.file.borrow_mut() = Some(f);
                    *self.path.borrow_mut() = Some(path.clone());
                    let fields = format!(
                        "software: pageon/{}\r\nformat: WARC File Format 1.1\r\nconformsTo: http://iipc.github.io/warc-specifications/specifications/warc-format/warc-1.1/\r\nrobots: {}\r\nhttp-header-user-agent: {user_agent}\r\ndescription: response bodies are stored after content decoding (Content-Encoding removed); request headers are those given to pageon's network layer, signatures and cookie values removed\r\n",
                        env!("CARGO_PKG_VERSION"),
                        if self.obey { "obey" } else { "ignore" }
                    );
                    let file_name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    return self.write(&record(
                        &[
                            ("WARC-Type", "warcinfo".into()),
                            ("WARC-Record-ID", id),
                            ("WARC-Date", crate::trace::iso8601(now_ms)),
                            ("WARC-Filename", file_name),
                            ("Content-Type", "application/warc-fields".into()),
                        ],
                        fields.as_bytes(),
                    ));
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(format!("{}: {e}", path.display())),
            }
        }
        Err(format!("{}: no free archive name", self.dir.display()))
    }

    /// Appends one record (a gzip member) unless that would pass the limit.
    fn write(&self, rec: &[u8]) -> Result<(), String> {
        self.write_all(&[rec])
    }

    /// Appends records (one gzip member each) together, or none of them when they would pass
    /// the limit: a request is never archived without its response.
    fn write_all(&self, recs: &[&[u8]]) -> Result<(), String> {
        let mut members = Vec::new();
        for rec in recs {
            let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            members.push(
                gz.write_all(rec)
                    .and_then(|()| gz.finish())
                    .map_err(|e| e.to_string())?,
            );
        }
        let size: u64 = members.iter().map(|m| m.len() as u64).sum();
        if self.written.get() + size > self.cap {
            self.full.set(true);
            return Ok(());
        }
        let mut file = self.file.borrow_mut();
        let Some(f) = file.as_mut() else {
            return Ok(());
        };
        for m in &members {
            f.write_all(m).map_err(|e| e.to_string())?;
        }
        f.flush().map_err(|e| e.to_string())?;
        self.written.set(self.written.get() + size);
        Ok(())
    }

    fn stopped(&self) -> bool {
        self.full.get() || self.error.borrow().is_some()
    }

    fn fail(&self, e: String) {
        *self.error.borrow_mut() = Some(e);
    }
}

/// The archive layer over `inner`.
pub struct Warc<E> {
    inner: E,
    archive: Rc<Archive>,
    /// Begun exchanges, archived when they arrive.
    begun: std::cell::RefCell<std::collections::HashMap<u64, Request>>,
}

impl<E: Env> Warc<E> {
    /// Archives `inner`'s exchanges into `archive`.
    pub fn new(inner: E, archive: Rc<Archive>) -> Self {
        Self {
            inner,
            archive,
            begun: Default::default(),
        }
    }

    fn id(&self) -> String {
        let a = self.inner.random_u64().unwrap_or(0);
        let b = self.inner.random_u64().unwrap_or(0);
        // A version 4, variant 1 UUID.
        let a = (a & 0xffff_ffff_ffff_0fff) | 0x4000;
        let b = (b & 0x3fff_ffff_ffff_ffff) | 0x8000_0000_0000_0000;
        format!(
            "<urn:uuid:{:08x}-{:04x}-{:04x}-{:04x}-{:012x}>",
            a >> 32,
            (a >> 16) & 0xffff,
            a & 0xffff,
            b >> 48,
            b & 0xffff_ffff_ffff
        )
    }

    fn archive(&self, req: &Request, res: &Response) -> Result<(), String> {
        let now = self.inner.now_ms().unwrap_or(0);
        if self.archive.file.borrow().is_none() {
            let ua = self.inner.profile().user_agent();
            self.archive.open(now, &ua, self.id())?;
        }
        let Ok(url) = url::Url::parse(&req.url) else {
            return Ok(());
        };
        let date = crate::trace::iso8601(now);
        let (req_id, res_id) = (self.id(), self.id());
        let request = request_block(req, &url, &self.inner.profile().user_agent());
        let revisit = res.cache == CacheUse::Revalidated;
        let response = response_block(res, revisit);
        let mut fields = vec![
            (
                "WARC-Type",
                if revisit { "revisit" } else { "response" }.to_string(),
            ),
            ("WARC-Record-ID", res_id.clone()),
            ("WARC-Date", date.clone()),
            ("WARC-Target-URI", req.url.clone()),
            ("WARC-Concurrent-To", req_id.clone()),
            ("Content-Type", "application/http;msgtype=response".into()),
            ("WARC-Payload-Digest", digest(&res.body)),
            ("WARC-Block-Digest", digest(&response)),
        ];
        if revisit {
            fields.push((
                "WARC-Profile",
                "http://netpreserve.org/warc/1.1/revisit/server-not-modified".into(),
            ));
            fields.push(("WARC-Refers-To-Target-URI", req.url.clone()));
        }
        let request = record(
            &[
                ("WARC-Type", "request".into()),
                ("WARC-Record-ID", req_id),
                ("WARC-Date", date),
                ("WARC-Target-URI", req.url.clone()),
                ("WARC-Concurrent-To", res_id),
                ("Content-Type", "application/http;msgtype=request".into()),
                ("WARC-Block-Digest", digest(&request)),
            ],
            &request,
        );
        self.archive
            .write_all(&[&request, &record(&fields, &response)])
    }
}

impl<E: Env> Warc<E> {
    /// Archives a fresh http(s) answer that carries no secret.
    fn keep(&self, req: &Request, r: &Result<Response, NetError>) {
        if let Ok(res) = r
            && res.cache != CacheUse::Fresh
            && !self.archive.stopped()
            && (req.url.starts_with("http://") || req.url.starts_with("https://"))
            && !req.labels.iter().any(|l| l.starts_with("secret:"))
            && let Err(e) = self.archive(req, res)
        {
            self.archive.fail(e);
        }
    }
}

impl<E: Env> Env for Warc<E> {
    fn note(&self, note: pageon_env::Note) {
        self.inner.note(note)
    }

    fn fetch(&self, req: &Request) -> Result<Response, NetError> {
        let r = self.inner.fetch(req);
        self.keep(req, &r);
        r
    }

    fn fetch_all(&self, reqs: &[Request]) -> Vec<Result<Response, NetError>> {
        let all = self.inner.fetch_all(reqs);
        for (req, r) in reqs.iter().zip(&all) {
            self.keep(req, r);
        }
        all
    }

    fn begin(&self, req: &Request, now_ms: u64) -> Option<pageon_env::Begun> {
        let begun = self.inner.begin(req, now_ms)?;
        match &begun {
            pageon_env::Begun::Done(r) => self.keep(req, r),
            pageon_env::Begun::Ticket(t) => {
                self.begun.borrow_mut().insert(*t, req.clone());
            }
        }
        Some(begun)
    }

    fn arrivals(&self, now_ms: u64, wait_ms: u64) -> pageon_env::Arrivals {
        let a = self.inner.arrivals(now_ms, wait_ms);
        for (t, r) in &a.answers {
            if let Some(req) = self.begun.borrow_mut().remove(t) {
                self.keep(&req, r);
            }
        }
        a
    }

    fn now_ms(&self) -> Result<u64, NetError> {
        self.inner.now_ms()
    }

    fn random_u64(&self) -> Result<u64, NetError> {
        self.inner.random_u64()
    }

    fn secret(&self, name: &str, origin: &str) -> Result<String, NetError> {
        self.inner.secret(name, origin)
    }

    fn passkey(&self, call: &PasskeyCall) -> Result<PasskeyReply, NetError> {
        self.inner.passkey(call)
    }

    fn file(&self, name: &str, origin: &str) -> Result<StagedFile, NetError> {
        self.inner.file(name, origin)
    }

    fn stream(&self, call: &StreamCall) -> Result<StreamReply, NetError> {
        self.inner.stream(call)
    }

    fn preconnect(&self, req: &Request) {
        self.inner.preconnect(req);
    }

    fn recorder(&self) -> Option<&dyn Recorder> {
        self.inner.recorder()
    }

    fn preview(&self) -> Option<Replay> {
        None
    }

    fn profile(&self) -> Profile {
        self.inner.profile()
    }
}

/// A WARC record: version line, `fields`, `Content-Length`, the block, two line ends.
fn record(fields: &[(&str, String)], block: &[u8]) -> Vec<u8> {
    let mut out = b"WARC/1.1\r\n".to_vec();
    for (k, v) in fields {
        out.extend_from_slice(format!("{k}: {}\r\n", one_line(v)).as_bytes());
    }
    out.extend_from_slice(format!("Content-Length: {}\r\n\r\n", block.len()).as_bytes());
    out.extend_from_slice(block);
    out.extend_from_slice(b"\r\n\r\n");
    out
}

/// `sha1:` and the base32 (RFC 4648) SHA-1 of `bytes`, as WARC readers verify it.
pub fn digest(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let hash = sha1::Sha1::digest(bytes);
    let mut out = String::from("sha1:");
    let (mut buf, mut bits) = (0u32, 0u32);
    for &b in hash.iter() {
        buf = (buf << 8) | u32::from(b);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[((buf >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(ALPHABET[((buf << (5 - bits)) & 31) as usize] as char);
    }
    out
}

fn one_line(v: &str) -> String {
    v.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// A header as archived: signatures dropped, cookie values removed.
fn header(name: &str, value: &str) -> Option<(String, String)> {
    let n = name.to_ascii_lowercase();
    match n.as_str() {
        "signature" | "signature-input" => None,
        "cookie" => Some((
            n,
            value
                .split(';')
                .filter_map(|c| c.split('=').next())
                .map(|k| format!("{}=", k.trim()))
                .collect::<Vec<_>>()
                .join("; "),
        )),
        "set-cookie" => Some((
            n,
            format!("{}=", value.split('=').next().unwrap_or_default().trim()),
        )),
        _ => Some((n, one_line(value))),
    }
}

fn request_block(req: &Request, url: &url::Url, user_agent: &str) -> Vec<u8> {
    let target = match url.query() {
        Some(q) => format!("{}?{q}", url.path()),
        None => url.path().to_string(),
    };
    let host = match url.port() {
        Some(p) => format!("{}:{p}", url.host_str().unwrap_or_default()),
        None => url.host_str().unwrap_or_default().to_string(),
    };
    let mut out = format!("{} {target} HTTP/1.1\r\nhost: {host}\r\n", req.method);
    let mut ua = false;
    for (k, v) in &req.headers {
        if let Some((k, v)) = header(k, v) {
            ua |= k == "user-agent";
            out.push_str(&format!("{k}: {v}\r\n"));
        }
    }
    if !ua {
        out.push_str(&format!("user-agent: {user_agent}\r\n"));
    }
    out.push_str("\r\n");
    let mut out = out.into_bytes();
    out.extend_from_slice(&req.body);
    out
}

fn response_block(res: &Response, revisit: bool) -> Vec<u8> {
    let (status, reason) = if revisit {
        (304, "Not Modified")
    } else {
        (res.status, reason(res.status))
    };
    let mut out = format!("HTTP/1.1 {status} {reason}\r\n");
    for (k, v) in &res.headers {
        if matches!(
            k.as_str(),
            "content-encoding" | "transfer-encoding" | "content-length"
        ) {
            continue;
        }
        if let Some((k, v)) = header(k, v) {
            out.push_str(&format!("{k}: {v}\r\n"));
        }
    }
    if revisit {
        out.push_str("\r\n");
        return out.into_bytes();
    }
    out.push_str(&format!("content-length: {}\r\n\r\n", res.body.len()));
    let mut out = out.into_bytes();
    out.extend_from_slice(&res.body);
    out
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        206 => "Partial Content",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        304 => "Not Modified",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        402 => "Payment Required",
        403 => "Forbidden",
        404 => "Not Found",
        410 => "Gone",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read as _;

    /// A network that answers every request with `res`.
    struct Fixed(Response);

    impl Env for Fixed {
        fn fetch(&self, _: &Request) -> Result<Response, NetError> {
            Ok(self.0.clone())
        }
        fn now_ms(&self) -> Result<u64, NetError> {
            Ok(1_800_000_000_000)
        }
        fn random_u64(&self) -> Result<u64, NetError> {
            Ok(42)
        }
    }

    fn members(path: &Path) -> Vec<String> {
        let bytes = std::fs::read(path).unwrap_or_default();
        let mut d = flate2::read::MultiGzDecoder::new(&bytes[..]);
        let mut raw = Vec::new();
        let _ = d.read_to_end(&mut raw);
        let all = String::from_utf8_lossy(&raw);
        all.split("WARC/1.1\r\n")
            .filter(|r| !r.is_empty())
            .map(str::to_string)
            .collect()
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pageon-warc-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn digests_are_sha1_base32() {
        // The SHA-1 of the empty string, in base32.
        assert_eq!(digest(b""), "sha1:3I42H3S6NNFQ2MSVX7XZKYAYSCX5QBYJ");
    }

    #[test]
    fn records_pair_redact_and_respect_the_cache() {
        let dir = tmp("records");
        let archive = Archive::new(&dir, MAX_ARCHIVE_BYTES, true);
        let res = Response {
            status: 200,
            headers: vec![
                ("content-encoding".into(), "br".into()),
                ("content-length".into(), "3".into()),
                ("set-cookie".into(), "sid=hunter2; HttpOnly".into()),
                ("content-type".into(), "text/html".into()),
            ],
            body: b"<p>hi</p>".to_vec(),
            cache: CacheUse::Network,
        };
        let env = Warc::new(Fixed(res.clone()), archive.clone());
        let mut req = Request::get("https://a.test/x?y=1");
        req.headers = vec![
            ("cookie".into(), "a=secret1; b=secret2".into()),
            ("signature".into(), "sig1=:abc:".into()),
            ("signature-input".into(), "sig1=(\"@authority\")".into()),
        ];
        assert!(env.fetch(&req).is_ok());
        let path = archive.path().unwrap_or_else(|| panic!("an archive"));
        let text = members(&path).join("");
        for secret in ["hunter2", "secret1", "secret2", "abc:", "@authority"] {
            assert!(!text.contains(secret), "{secret} in {text}");
        }
        let recs = members(&path);
        assert_eq!(recs.len(), 3, "warcinfo, request, response");
        assert!(recs[0].contains("WARC-Type: warcinfo"));
        assert!(recs[1].contains("GET /x?y=1 HTTP/1.1\r\nhost: a.test\r\ncookie: a=; b=\r\n"));
        assert!(recs[1].contains("user-agent: pageon"));
        assert!(recs[2].contains("HTTP/1.1 200 OK\r\n") && !recs[2].contains("content-encoding"));
        assert!(recs[2].contains("content-length: 9\r\n\r\n<p>hi</p>"));
        assert!(recs[2].contains(&format!("WARC-Payload-Digest: {}", digest(b"<p>hi</p>"))));
        let id = |r: &str, k: &str| {
            r.lines()
                .find_map(|l| l.strip_prefix(k))
                .unwrap_or_default()
                .to_string()
        };
        assert_eq!(
            id(&recs[1], "WARC-Concurrent-To: "),
            id(&recs[2], "WARC-Record-ID: ")
        );
        assert_eq!(
            id(&recs[2], "WARC-Concurrent-To: "),
            id(&recs[1], "WARC-Record-ID: ")
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path)
                .map(|m| m.permissions().mode())
                .unwrap_or(0);
            assert_eq!(mode & 0o777, 0o600);
        }
        // A fresh cache hit adds nothing; a revalidation is a revisit.
        let fresh = Warc::new(
            Fixed(Response {
                cache: CacheUse::Fresh,
                ..res.clone()
            }),
            archive.clone(),
        );
        assert!(fresh.fetch(&req).is_ok());
        assert_eq!(members(&path).len(), 3);
        let again = Warc::new(
            Fixed(Response {
                cache: CacheUse::Revalidated,
                ..res
            }),
            archive.clone(),
        );
        assert!(again.fetch(&req).is_ok());
        let recs = members(&path);
        assert_eq!(recs.len(), 5);
        assert!(
            recs[4].contains("WARC-Type: revisit") && recs[4].contains("HTTP/1.1 304 Not Modified")
        );
        assert!(recs[4].contains("revisit/server-not-modified"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_archive_stops_at_its_limit() {
        let dir = tmp("cap");
        let archive = Archive::new(&dir, 2_000, true);
        let env = Warc::new(
            Fixed(Response {
                status: 200,
                headers: Vec::new(),
                // Incompressible: an LCG's high bytes.
                body: (0..1_000u64)
                    .map(|i| {
                        (i.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1) >> 56) as u8
                    })
                    .collect(),
                cache: CacheUse::Network,
            }),
            archive.clone(),
        );
        for _ in 0..5 {
            assert!(env.fetch(&Request::get("https://a.test/")).is_ok());
        }
        assert!(archive.full());
        // Whole pairs only: warcinfo, then request/response pairs.
        assert_eq!(members(&archive.path().unwrap_or_default()).len() % 2, 1);
        let size = std::fs::metadata(archive.path().unwrap_or_default()).map_or(0, |m| m.len());
        assert!(size <= 2_000, "{size}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
