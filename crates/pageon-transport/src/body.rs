//! Response bodies, decoded (gzip, deflate, brotli, zstd) and capped.

use std::pin::Pin;

use bytes::Bytes;
use futures_util::StreamExt as _;
use http_body_util::BodyExt as _;
use tokio::io::{AsyncBufRead, AsyncBufReadExt as _, AsyncRead, AsyncReadExt as _, BufReader};
use wreq_proto::body::Incoming;

use crate::Error;

type Chunks = Pin<Box<dyn futures_util::Stream<Item = std::io::Result<Bytes>> + Send>>;

type Coded = BufReader<tokio_util::io::StreamReader<Chunks, Bytes>>;

/// Most codings one body may have.
const MAX_CODINGS: usize = 5;

enum Inner {
    Empty,
    Raw(Incoming),
    /// Coded, before its first byte came.
    Coded(Coded, Vec<&'static str>),
    Decoded(Pin<Box<dyn AsyncRead + Send>>),
}

/// A response body. Chunks are decoded; their total never passes the transport's cap.
pub struct Body {
    inner: Inner,
    max: u64,
    seen: u64,
}

/// The codings that `content-encoding` headers name, in the order they were applied. Empty when
/// one is unknown, as in browsers: the body stays as it came.
pub(crate) fn codings<'a>(values: impl Iterator<Item = &'a str>) -> Vec<&'static str> {
    let mut all = Vec::new();
    for value in values.flat_map(|v| v.split(',')) {
        all.push(match value.trim().to_ascii_lowercase().as_str() {
            "" | "identity" => continue,
            "gzip" | "x-gzip" => "gzip",
            "deflate" => "deflate",
            "br" => "br",
            "zstd" => "zstd",
            _ => return Vec::new(),
        });
    }
    if all.len() > MAX_CODINGS {
        all.clear();
    }
    all
}

/// Undoes `codings`, the last one first.
fn decoder(reader: Coded, codings: &[&str]) -> Pin<Box<dyn AsyncRead + Send>> {
    let mut codings = codings.iter().rev();
    let first = codings.next().copied().unwrap_or_default();
    codings.fold(one(reader, first), |inner, c| one(BufReader::new(inner), c))
}

fn one(reader: impl AsyncBufRead + Send + 'static, coding: &str) -> Pin<Box<dyn AsyncRead + Send>> {
    use async_compression::tokio::bufread as d;
    match coding {
        "gzip" => Box::pin(d::GzipDecoder::new(reader)),
        "deflate" => Box::pin(d::ZlibDecoder::new(reader)),
        "br" => Box::pin(d::BrotliDecoder::new(reader)),
        _ => Box::pin(d::ZstdDecoder::new(reader)),
    }
}

impl Body {
    /// An empty body.
    pub fn empty() -> Self {
        Self {
            inner: Inner::Empty,
            max: 0,
            seen: 0,
        }
    }

    pub(crate) fn new(incoming: Incoming, codings: Vec<&'static str>, max: u64) -> Self {
        let inner = match codings.is_empty() {
            true => Inner::Raw(incoming),
            false => {
                let chunks: Chunks = Box::pin(
                    incoming
                        .into_data_stream()
                        .map(|r| r.map_err(std::io::Error::other)),
                );
                let reader = BufReader::new(tokio_util::io::StreamReader::new(chunks));
                Inner::Coded(reader, codings)
            }
        };
        Self {
            inner,
            max,
            seen: 0,
        }
    }

    /// The next decoded chunk; `None` at the end.
    pub async fn chunk(&mut self) -> Option<Result<Bytes, Error>> {
        // Servers name a coding for bodies they leave empty (redirects): no bytes are an empty
        // body in every coding, as browsers have it.
        if let Inner::Coded(reader, _) = &mut self.inner
            && reader.fill_buf().await.is_ok_and(<[u8]>::is_empty)
        {
            self.inner = Inner::Empty;
        }
        self.inner = match std::mem::replace(&mut self.inner, Inner::Empty) {
            Inner::Coded(reader, codings) => Inner::Decoded(decoder(reader, &codings)),
            other => other,
        };
        let next = match &mut self.inner {
            Inner::Empty | Inner::Coded(..) => None,
            Inner::Raw(b) => loop {
                match b.frame().await {
                    None => break None,
                    Some(Err(e)) => break Some(Err(crate::net(e))),
                    Some(Ok(f)) => {
                        if let Ok(data) = f.into_data() {
                            if data.is_empty() {
                                continue;
                            }
                            break Some(Ok(data));
                        }
                    }
                }
            },
            Inner::Decoded(r) => {
                let mut buf = vec![0u8; 16 * 1024];
                match r.read(&mut buf).await {
                    Ok(0) => None,
                    Ok(n) => {
                        buf.truncate(n);
                        Some(Ok(Bytes::from(buf)))
                    }
                    Err(e) => Some(Err(Error::Network(format!("decoding the response: {e}")))),
                }
            }
        };
        if let Some(Ok(c)) = &next {
            self.seen += c.len() as u64;
            if self.seen > self.max {
                self.inner = Inner::Empty;
                return Some(Err(Error::TooLarge(self.max)));
            }
        }
        if next.is_none() {
            self.inner = Inner::Empty;
        }
        next
    }
}
