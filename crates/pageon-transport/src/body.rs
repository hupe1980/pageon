//! Response bodies, decoded (gzip, deflate, brotli, zstd) and capped.

use std::pin::Pin;

use bytes::Bytes;
use futures_util::StreamExt as _;
use http_body_util::BodyExt as _;
use tokio::io::{AsyncRead, AsyncReadExt as _, BufReader};
use wreq_proto::body::Incoming;

use crate::Error;

type Chunks = Pin<Box<dyn futures_util::Stream<Item = std::io::Result<Bytes>> + Send>>;

enum Inner {
    Empty,
    Raw(Incoming),
    Decoded(Pin<Box<dyn AsyncRead + Send>>),
}

/// A response body. Chunks are decoded; their total never passes the transport's cap.
pub struct Body {
    inner: Inner,
    max: u64,
    seen: u64,
}

/// The decoder a `content-encoding` names, if supported.
pub(crate) fn coding(value: &str) -> Option<&'static str> {
    match value.trim().to_ascii_lowercase().as_str() {
        "gzip" | "x-gzip" => Some("gzip"),
        "deflate" => Some("deflate"),
        "br" => Some("br"),
        "zstd" => Some("zstd"),
        _ => None,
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

    pub(crate) fn new(incoming: Incoming, coding: Option<&'static str>, max: u64) -> Self {
        let inner = match coding {
            None => Inner::Raw(incoming),
            Some(c) => {
                let chunks: Chunks = Box::pin(
                    incoming
                        .into_data_stream()
                        .map(|r| r.map_err(std::io::Error::other)),
                );
                let reader = BufReader::new(tokio_util::io::StreamReader::new(chunks));
                use async_compression::tokio::bufread as d;
                let decoded: Pin<Box<dyn AsyncRead + Send>> = match c {
                    "gzip" => Box::pin(d::GzipDecoder::new(reader)),
                    "deflate" => Box::pin(d::ZlibDecoder::new(reader)),
                    "br" => Box::pin(d::BrotliDecoder::new(reader)),
                    _ => Box::pin(d::ZstdDecoder::new(reader)),
                };
                Inner::Decoded(decoded)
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
        let next = match &mut self.inner {
            Inner::Empty => None,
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
