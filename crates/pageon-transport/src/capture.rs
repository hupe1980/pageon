//! Fingerprints of a client's first bytes, for tests and for capturing a real Chrome:
//! JA4 (FoxIO, BSD-3-Clause) of a TLS ClientHello and the Akamai fingerprint of an HTTP/2
//! connection preface. Malformed input yields `None`, never a panic.

use std::io::{self, Read};

/// Reads one TLS record (the ClientHello) from a fresh connection.
pub fn read_hello(s: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut head = [0u8; 5];
    s.read_exact(&mut head)?;
    let len = u16::from_be_bytes([head[3], head[4]]) as usize;
    let mut all = head.to_vec();
    all.resize(5 + len, 0);
    s.read_exact(&mut all[5..])?;
    Ok(all)
}

/// Whether a TLS value is a GREASE value (RFC 8701).
pub fn grease(v: u16) -> bool {
    v & 0x0f0f == 0x0a0a && (v >> 8) == (v & 0xff)
}

struct Cursor<'a>(&'a [u8]);

impl Cursor<'_> {
    fn u8(&self, i: usize) -> Option<usize> {
        self.0.get(i).map(|b| *b as usize)
    }
    fn u16(&self, i: usize) -> Option<u16> {
        Some(u16::from_be_bytes([*self.0.get(i)?, *self.0.get(i + 1)?]))
    }
    fn list16(&self, start: usize, len: usize) -> Option<Vec<u16>> {
        (0..len / 2).map(|k| self.u16(start + 2 * k)).collect()
    }
}

/// The parts of a ClientHello that fingerprints use, GREASE included.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hello {
    /// Cipher suites in order.
    pub ciphers: Vec<u16>,
    /// Extension types in order.
    pub extensions: Vec<u16>,
    /// Signature algorithms in order.
    pub sigalgs: Vec<u16>,
    /// ALPN protocols in order.
    pub alpn: Vec<String>,
    /// Supported versions in order.
    pub versions: Vec<u16>,
    /// Whether a server name was sent.
    pub sni: bool,
    /// Every extension's type and contents, in order.
    pub data: Vec<(u16, Vec<u8>)>,
}

impl Hello {
    fn ext(&self, t: u16) -> Option<&[u8]> {
        self.data
            .iter()
            .find(|(k, _)| *k == t)
            .map(|(_, v)| v.as_slice())
    }

    fn list16(b: &[u8], skip: usize) -> Vec<u16> {
        b.get(skip..)
            .unwrap_or_default()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_be_bytes(*c))
            .collect()
    }

    /// The values that identify a client beyond JA4, GREASE removed: cipher order, groups,
    /// key-share groups, signature algorithms, versions, certificate compression, PSK modes,
    /// point formats, ALPS and trust-anchor contents. Per-connection random values are left out.
    pub fn profile(&self) -> Vec<(String, String)> {
        let hex = |v: &[u16]| {
            v.iter()
                .filter(|x| !grease(**x))
                .map(|x| format!("{x:04x}"))
                .collect::<Vec<_>>()
                .join(",")
        };
        let bytes = |b: Option<&[u8]>| {
            b.map(|b| b.iter().map(|x| format!("{x:02x}")).collect::<String>())
                .unwrap_or_default()
        };
        let mut shares = Vec::new();
        if let Some(b) = self.ext(0x0033) {
            let mut i = 2;
            while let (Some(g), Some(l)) = (
                b.get(i..i + 2).map(|c| u16::from_be_bytes([c[0], c[1]])),
                b.get(i + 2..i + 4)
                    .map(|c| u16::from_be_bytes([c[0], c[1]]) as usize),
            ) {
                shares.push(g);
                i += 4 + l;
            }
        }
        vec![
            ("ciphers".into(), hex(&self.ciphers)),
            (
                "groups".into(),
                hex(&Self::list16(self.ext(0x000a).unwrap_or_default(), 2)),
            ),
            ("key_shares".into(), hex(&shares)),
            ("sigalgs".into(), hex(&self.sigalgs)),
            ("versions".into(), hex(&self.versions)),
            (
                "cert_compression".into(),
                hex(&Self::list16(self.ext(0x001b).unwrap_or_default(), 1)),
            ),
            ("psk_modes".into(), bytes(self.ext(0x002d))),
            ("point_formats".into(), bytes(self.ext(0x000b))),
            ("alps".into(), bytes(self.ext(0x44cd).or(self.ext(0x4469)))),
            ("trust_anchors".into(), bytes(self.ext(0xca34))),
            ("status_request".into(), bytes(self.ext(0x0005))),
        ]
    }
}

/// Parses a ClientHello record.
pub fn hello(rec: &[u8]) -> Option<Hello> {
    let c = Cursor(rec);
    // record (5) + handshake header (4) + version (2) + random (32)
    let mut i = 5 + 4 + 2 + 32;
    i += 1 + c.u8(i)?;
    let n = c.u16(i)? as usize;
    let mut h = Hello {
        ciphers: c.list16(i + 2, n)?,
        ..Hello::default()
    };
    i += 2 + n;
    i += 1 + c.u8(i)?;
    let end = i + 2 + c.u16(i)? as usize;
    i += 2;
    while i + 4 <= end {
        let (t, l) = (c.u16(i)?, c.u16(i + 2)? as usize);
        let d = i + 4;
        h.extensions.push(t);
        h.data.push((t, rec.get(d..d + l)?.to_vec()));
        match t {
            0x0000 => h.sni = true,
            0x0010 => {
                let total = c.u16(d)? as usize;
                let mut j = d + 2;
                while j < d + 2 + total {
                    let p = c.u8(j)?;
                    let v = rec.get(j + 1..j + 1 + p)?;
                    h.alpn.push(String::from_utf8_lossy(v).into_owned());
                    j += 1 + p;
                }
            }
            0x002b => h.versions = c.list16(d + 1, c.u8(d)?)?,
            0x000d => h.sigalgs = c.list16(d + 2, c.u16(d)? as usize)?,
            _ => {}
        }
        i = d + l;
    }
    Some(h)
}

fn sha12(s: &str) -> String {
    let d = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, s.as_bytes());
    d.as_ref()
        .iter()
        .take(6)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// JA4 of a ClientHello record.
pub fn ja4(rec: &[u8]) -> Option<String> {
    let h = hello(rec)?;
    let ciphers: Vec<u16> = h.ciphers.iter().copied().filter(|c| !grease(*c)).collect();
    let exts: Vec<u16> = h
        .extensions
        .iter()
        .copied()
        .filter(|e| !grease(*e))
        .collect();
    let version = h
        .versions
        .iter()
        .copied()
        .filter(|v| !grease(*v))
        .max()
        .unwrap_or(0x0303);
    let ver = match version {
        0x0304 => "13",
        0x0303 => "12",
        _ => "00",
    };
    let alpn = h
        .alpn
        .first()
        .and_then(|a| Some(format!("{}{}", a.chars().next()?, a.chars().last()?)))
        .unwrap_or_else(|| "00".into());
    let sni = if h.sni { 'd' } else { 'i' };
    let a = format!(
        "t{ver}{sni}{:02}{:02}{alpn}",
        ciphers.len().min(99),
        exts.len().min(99)
    );
    let mut c: Vec<String> = ciphers.iter().map(|c| format!("{c:04x}")).collect();
    c.sort();
    let mut e: Vec<String> = exts
        .iter()
        .filter(|e| !matches!(e, 0x0000 | 0x0010))
        .map(|e| format!("{e:04x}"))
        .collect();
    e.sort();
    let s: Vec<String> = h
        .sigalgs
        .iter()
        .filter(|s| !grease(**s))
        .map(|s| format!("{s:04x}"))
        .collect();
    Some(format!(
        "{a}_{}_{}",
        sha12(&c.join(",")),
        sha12(&format!("{}_{}", e.join(","), s.join(",")))
    ))
}

/// The first frames of an HTTP/2 connection, up to the first HEADERS frame.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Preface {
    /// SETTINGS as `(id, value)` in order.
    pub settings: Vec<(u16, u32)>,
    /// The connection WINDOW_UPDATE increment.
    pub window: u32,
    /// PRIORITY frames before HEADERS.
    pub priorities: usize,
    /// Pseudo-headers of the first HEADERS frame, in order (`m`, `a`, `s`, `p`).
    pub pseudo: Vec<char>,
    /// The HEADERS frame's own priority: (exclusive, dependency, weight).
    pub priority: Option<(bool, u32, u8)>,
}

impl Preface {
    /// The Akamai fingerprint: `settings|window|priorities|pseudo`.
    pub fn akamai(&self) -> String {
        let s: Vec<String> = self
            .settings
            .iter()
            .map(|(k, v)| format!("{k}:{v}"))
            .collect();
        let p: Vec<String> = self.pseudo.iter().map(char::to_string).collect();
        format!(
            "{}|{}|{}|{}",
            s.join(";"),
            self.window,
            self.priorities,
            p.join(",")
        )
    }
}

/// Reads an HTTP/2 client preface and frames up to the first HEADERS.
pub fn preface(r: &mut impl Read) -> io::Result<Preface> {
    let bad = || io::Error::new(io::ErrorKind::InvalidData, "not an HTTP/2 preface");
    let mut magic = [0u8; 24];
    r.read_exact(&mut magic)?;
    if &magic != b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n" {
        return Err(bad());
    }
    let mut out = Preface::default();
    loop {
        let mut h = [0u8; 9];
        r.read_exact(&mut h)?;
        let len = u32::from_be_bytes([0, h[0], h[1], h[2]]) as usize;
        let (ty, flags) = (h[3], h[4]);
        let mut p = vec![0u8; len];
        r.read_exact(&mut p)?;
        match ty {
            4 if flags & 1 == 0 => {
                out.settings = p
                    .as_chunks::<6>()
                    .0
                    .iter()
                    .map(|c| {
                        (
                            u16::from_be_bytes([c[0], c[1]]),
                            u32::from_be_bytes([c[2], c[3], c[4], c[5]]),
                        )
                    })
                    .collect();
            }
            8 if p.len() >= 4 => {
                out.window = u32::from_be_bytes([p[0], p[1], p[2], p[3]]) & 0x7fff_ffff;
            }
            2 => out.priorities += 1,
            1 => {
                let mut i = 0;
                if flags & 0x08 != 0 {
                    i += 1;
                }
                if flags & 0x20 != 0 {
                    let d = p.get(..5).ok_or_else(bad)?;
                    let dep = u32::from_be_bytes([d[0], d[1], d[2], d[3]]);
                    out.priority = Some((dep >> 31 == 1, dep & 0x7fff_ffff, d[4]));
                    i += 5;
                }
                out.pseudo = pseudo_order(p.get(i..).ok_or_else(bad)?);
                return Ok(out);
            }
            _ => {}
        }
    }
}

/// The pseudo-header order of an HPACK block, from static-table name indexes.
fn pseudo_order(b: &[u8]) -> Vec<char> {
    fn int(b: &[u8], i: &mut usize, bits: u8) -> Option<usize> {
        let max = (1usize << bits) - 1;
        let mut v = (*b.get(*i)? as usize) & max;
        *i += 1;
        if v == max {
            let mut m = 0;
            loop {
                let x = *b.get(*i)?;
                *i += 1;
                v += ((x & 0x7f) as usize) << m;
                m += 7;
                if x & 0x80 == 0 {
                    break;
                }
            }
        }
        Some(v)
    }
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(&c) = b.get(i) {
        let (idx, literal) = if c & 0x80 != 0 {
            (int(b, &mut i, 7), false)
        } else if c & 0xc0 == 0x40 {
            (int(b, &mut i, 6), true)
        } else if c & 0xe0 == 0x20 {
            if int(b, &mut i, 5).is_none() {
                break;
            }
            continue;
        } else {
            (int(b, &mut i, 4), true)
        };
        let name = match idx {
            Some(1) => 'a',
            Some(2 | 3) => 'm',
            Some(4 | 5) => 'p',
            Some(6 | 7) => 's',
            _ => break,
        };
        out.push(name);
        if literal {
            let Some(n) = int(b, &mut i, 7) else { break };
            i += n;
        }
    }
    out
}

/// An HTTP/2 frame header and payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// Frame type.
    pub kind: u8,
    /// Flags.
    pub flags: u8,
    /// Stream id.
    pub stream: u32,
    /// Payload.
    pub payload: Vec<u8>,
}

impl Frame {
    /// A HEADERS frame's priority: (exclusive, dependency, weight).
    pub fn priority(&self) -> Option<(bool, u32, u8)> {
        if self.kind != 1 || self.flags & 0x20 == 0 {
            return None;
        }
        let i = usize::from(self.flags & 0x08 != 0);
        let d = self.payload.get(i..i + 5)?;
        let dep = u32::from_be_bytes([d[0], d[1], d[2], d[3]]);
        Some((dep >> 31 == 1, dep & 0x7fff_ffff, d[4]))
    }
}

/// Splits a client's HTTP/2 bytes (after TLS) into frames, skipping the preface magic.
pub fn frames(b: &[u8]) -> Vec<Frame> {
    let mut out = Vec::new();
    let mut i = if b.starts_with(b"PRI * HTTP/2.0") {
        24
    } else {
        0
    };
    while let Some(h) = b.get(i..i + 9) {
        let len = u32::from_be_bytes([0, h[0], h[1], h[2]]) as usize;
        let Some(payload) = b.get(i + 9..i + 9 + len) else {
            break;
        };
        out.push(Frame {
            kind: h[3],
            flags: h[4],
            stream: u32::from_be_bytes([h[5], h[6], h[7], h[8]]) & 0x7fff_ffff,
            payload: payload.to_vec(),
        });
        i += 9 + len;
    }
    out
}
