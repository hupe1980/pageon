//! `CompressionStream` and `DecompressionStream`: the coders. The streams around them are in
//! `engine/prelude.js`, over the Streams standard.

use crate::cv::{Cx, Error, R, Value, call};
use brotli::enc::StandardAlloc;
use flate2::write::{DeflateEncoder, GzDecoder, GzEncoder, ZlibEncoder};
use flate2::{Compression, Decompress, FlushDecompress, Status};
use std::collections::HashMap;
use std::io::Write as _;

/// Most bytes a document may unpack: a small body can hold gigabytes.
const MAX_UNPACKED: usize = 512 << 20;
/// What a coder that has not ended counts for.
const CODER: usize = 512 << 10;
/// The output grows by this much, and is compared with the limit as often.
const PIECE: usize = 32 << 10;

/// The coders of a document that have not ended.
#[derive(Default)]
pub struct Coders {
    next: u32,
    running: HashMap<u32, Coder>,
    /// The bytes unpacked so far.
    unpacked: usize,
}

impl std::fmt::Debug for Coders {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Coders({})", self.running.len())
    }
}

type Unbrotli = brotli::BrotliState<StandardAlloc, StandardAlloc, StandardAlloc>;

enum Coder {
    Gzip(GzEncoder<Vec<u8>>),
    Deflate(ZlibEncoder<Vec<u8>>),
    Raw(DeflateEncoder<Vec<u8>>),
    Brotli(Box<brotli::CompressorWriter<Vec<u8>>>),
    Gunzip(Box<GzDecoder<Vec<u8>>>),
    /// `deflate` and `deflate-raw`.
    Inflate(Decompress),
    Unbrotli(Box<Unbrotli>),
}

/// Why a stream fails.
#[derive(Debug, PartialEq, Eq)]
enum Fault {
    Broken,
    CutOff,
    More,
    TooMuch,
}

impl Fault {
    fn say(&self) -> String {
        match self {
            Self::Broken => "The compressed data was not valid.".into(),
            Self::CutOff => "Compressed input was truncated.".into(),
            Self::More => "Junk found after end of compressed data.".into(),
            Self::TooMuch => format!(
                "The document unpacked more than {} MiB, the most pageon allows.",
                MAX_UNPACKED >> 20
            ),
        }
    }
}

impl Coder {
    fn new(format: &str, unpack: bool) -> Option<Self> {
        let level = Compression::default();
        Some(match (format, unpack) {
            ("gzip", false) => Self::Gzip(GzEncoder::new(Vec::new(), level)),
            ("deflate", false) => Self::Deflate(ZlibEncoder::new(Vec::new(), level)),
            ("deflate-raw", false) => Self::Raw(DeflateEncoder::new(Vec::new(), level)),
            ("brotli", false) => Self::Brotli(Box::new(brotli::CompressorWriter::new(
                Vec::new(),
                4096,
                5,
                22,
            ))),
            ("gzip", true) => Self::Gunzip(Box::new(GzDecoder::new(Vec::new()))),
            ("deflate", true) => Self::Inflate(Decompress::new(true)),
            ("deflate-raw", true) => Self::Inflate(Decompress::new(false)),
            ("brotli", true) => {
                let a = StandardAlloc::default;
                Self::Unbrotli(Box::new(Unbrotli::new_strict(a(), a(), a())))
            }
            _ => return None,
        })
    }

    /// Codes `input` and, if it is the `last`, what is left; at most `room` bytes when it
    /// unpacks. What came out counts also when it fails.
    fn run(&mut self, input: &[u8], last: bool, room: usize) -> (Vec<u8>, Option<Fault>) {
        let packed = |w: &mut dyn std::io::Write| w.write_all(input).is_ok();
        match self {
            Self::Gzip(w) => {
                let ok = packed(w) && (!last || w.try_finish().is_ok());
                (std::mem::take(w.get_mut()), (!ok).then_some(Fault::Broken))
            }
            Self::Deflate(w) => {
                let ok = packed(w) && (!last || w.try_finish().is_ok());
                (std::mem::take(w.get_mut()), (!ok).then_some(Fault::Broken))
            }
            Self::Raw(w) => {
                let ok = packed(w) && (!last || w.try_finish().is_ok());
                (std::mem::take(w.get_mut()), (!ok).then_some(Fault::Broken))
            }
            Self::Brotli(w) => {
                let ok = packed(w);
                if !last {
                    return (std::mem::take(w.get_mut()), (!ok).then_some(Fault::Broken));
                }
                // The end is written when the writer is taken apart.
                let end = brotli::CompressorWriter::new(Vec::new(), 1, 0, 10);
                (std::mem::replace(&mut **w, end).into_inner(), None)
            }
            Self::Gunzip(w) => gunzip(w, input, last, room),
            Self::Inflate(d) => inflate(d, input, last, room),
            Self::Unbrotli(s) => unbrotli(s, input, last, room),
        }
    }
}

fn gunzip(
    w: &mut GzDecoder<Vec<u8>>,
    mut input: &[u8],
    last: bool,
    room: usize,
) -> (Vec<u8>, Option<Fault>) {
    let mut fault = None;
    while !input.is_empty() && fault.is_none() {
        match w.write(input) {
            Ok(0) => fault = Some(Fault::More),
            Ok(n) => input = &input[n..],
            Err(_) => fault = Some(Fault::Broken),
        }
        if w.get_ref().len() > room {
            fault = Some(Fault::TooMuch);
        }
    }
    if last && fault.is_none() {
        fault = match w.try_finish() {
            Ok(()) => None,
            Err(_) => Some(Fault::CutOff),
        };
    } else if fault.is_none() && w.flush().is_err() {
        fault = Some(Fault::Broken);
    }
    (std::mem::take(w.get_mut()), fault)
}

fn inflate(
    d: &mut Decompress,
    mut input: &[u8],
    last: bool,
    room: usize,
) -> (Vec<u8>, Option<Fault>) {
    let (mut out, mut piece) = (Vec::new(), vec![0; PIECE]);
    loop {
        let (read, written) = (d.total_in(), d.total_out());
        let status = d.decompress(input, &mut piece, FlushDecompress::None);
        let used = (d.total_in() - read) as usize;
        let made = (d.total_out() - written) as usize;
        out.extend_from_slice(&piece[..made]);
        input = &input[used..];
        let fault = match status {
            Err(_) => Some(Fault::Broken),
            Ok(Status::StreamEnd) if input.is_empty() => return (out, None),
            Ok(Status::StreamEnd) => Some(Fault::More),
            Ok(_) if out.len() > room => Some(Fault::TooMuch),
            Ok(_) if used > 0 || made > 0 => continue,
            Ok(_) => last.then_some(Fault::CutOff),
        };
        return (out, fault);
    }
}

fn unbrotli(s: &mut Unbrotli, input: &[u8], last: bool, room: usize) -> (Vec<u8>, Option<Fault>) {
    use brotli::BrotliResult as B;
    let (mut left, mut at, mut total) = (input.len(), 0, 0);
    let mut out = Vec::new();
    loop {
        let start = out.len();
        out.resize(start + PIECE, 0);
        let (mut free, mut end) = (PIECE, start);
        let result = brotli::BrotliDecompressStream(
            &mut left, &mut at, input, &mut free, &mut end, &mut out, &mut total, s,
        );
        out.truncate(end);
        let fault = match result {
            B::NeedsMoreOutput if out.len() > room => Some(Fault::TooMuch),
            B::NeedsMoreOutput => continue,
            B::ResultSuccess => (left > 0).then_some(Fault::More),
            B::NeedsMoreInput => last.then_some(Fault::CutOff),
            B::ResultFailure => Some(Fault::Broken),
        };
        return (out, fault);
    }
}

/// `host.coder(format, unpack)`: a new coder's number, or `undefined` for another format.
pub(crate) fn make(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    call(scope, &args, &mut rv, |cx, args| {
        let format = crate::cv::string(cx, args.get(0))?;
        let Some(coder) = Coder::new(&format, args.get(1).is_true()) else {
            return cx.ret(());
        };
        let id = {
            let coders = &mut cx.st().coders;
            coders.next += 1;
            coders.running.insert(coders.next, coder);
            coders.next
        };
        cx.ret(id)
    });
}

/// `host.code(coder, chunk)`: `[bytes, error]`, either of them `null`. Without a chunk the
/// data end.
pub(crate) fn run(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    call(scope, &args, &mut rv, |cx, args| {
        let id = args.get(0).uint32_value(cx.scope).unwrap_or(0);
        let last = args.length() < 2;
        let input = if last {
            Vec::new()
        } else {
            bytes(cx, args.get(1))?
        };
        let (out, fault) = {
            let coders = &mut cx.st().coders;
            let others = coders.running.len().saturating_sub(1) * CODER;
            let Some(coder) = coders.running.get_mut(&id) else {
                return Err(Error::Type(Fault::More.say()));
            };
            let room = MAX_UNPACKED.saturating_sub(coders.unpacked + others);
            let unpacks = matches!(
                coder,
                Coder::Gunzip(_) | Coder::Inflate(_) | Coder::Unbrotli(_)
            );
            let (out, mut fault) = coder.run(&input, last, room);
            if unpacks {
                coders.unpacked += out.len();
            }
            if room == 0 {
                fault = Some(Fault::TooMuch);
            }
            if last || fault.is_some() {
                coders.running.remove(&id);
            }
            (out, fault)
        };
        let out = (!out.is_empty() && fault != Some(Fault::TooMuch)).then(|| {
            let a = super::platform::uint8_array(cx, out);
            cx.keep(a)
        });
        let why = match fault {
            Some(f) => {
                let s = cx.str(&f.say());
                Some(cx.keep(s.into()))
            }
            None => None,
        };
        cx.ret(vec![out, why])
    });
}

/// The bytes of a chunk: a `BufferSource` that is not shared.
fn bytes(cx: &mut Cx<'_, '_, '_>, chunk: v8::Local<'_, v8::Value>) -> R<Vec<u8>> {
    let shared = v8::Local::<v8::ArrayBufferView>::try_from(chunk).is_ok_and(|v| {
        v.buffer(cx.scope).is_some_and(|b| {
            let b: v8::Local<v8::Value> = b.into();
            b.is_shared_array_buffer()
        })
    });
    if shared {
        return Err(Error::Type("The provided value must not be shared.".into()));
    }
    let chunk: Value = cx.keep(chunk);
    super::subtle::bytes(cx, &chunk)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FORMATS: [&str; 4] = ["gzip", "deflate", "deflate-raw", "brotli"];

    fn coder(format: &str, unpack: bool) -> Coder {
        Coder::new(format, unpack).unwrap_or_else(|| panic!("{format}"))
    }

    fn packed(format: &str, data: &[u8]) -> Vec<u8> {
        let (out, fault) = coder(format, false).run(data, true, 0);
        assert_eq!(fault, None, "{format}");
        out
    }

    #[test]
    fn what_was_packed_is_unpacked_in_any_pieces() {
        let data: Vec<u8> = (0..100_000_u32)
            .flat_map(|i| (i / 7).to_le_bytes())
            .collect();
        for format in FORMATS {
            let packed = packed(format, &data);
            for size in [1, 1000, packed.len()] {
                let mut c = coder(format, true);
                let mut all = Vec::new();
                for piece in packed.chunks(size) {
                    let (out, fault) = c.run(piece, false, usize::MAX);
                    assert_eq!(fault, None, "{format} {size}");
                    all.extend(out);
                }
                let (out, fault) = c.run(&[], true, usize::MAX);
                assert_eq!(fault, None, "{format} {size}");
                all.extend(out);
                assert!(all == data, "{format} {size}");
            }
        }
    }

    #[test]
    fn broken_data_fail() {
        for format in FORMATS {
            let mut more = packed(format, b"expected output");
            let cut = more[..more.len() - 1].to_vec();
            let (_, fault) = coder(format, true).run(&cut, true, 1000);
            assert_eq!(fault, Some(Fault::CutOff), "{format}");
            assert_eq!(
                coder(format, true).run(&[], true, 1000).1,
                Some(Fault::CutOff),
                "{format}"
            );
            more.push(0);
            let (out, fault) = coder(format, true).run(&more, false, 1000);
            assert_eq!(fault, Some(Fault::More), "{format}");
            assert_eq!(out, b"expected output", "{format}");
        }
    }

    #[test]
    fn a_small_body_does_not_unpack_without_end() {
        let zeros = vec![0; 64 << 20];
        for format in FORMATS {
            let small = packed(format, &zeros);
            assert!(small.len() < 100_000, "{format}");
            let (out, fault) = coder(format, true).run(&small, false, 1 << 20);
            assert_eq!(fault, Some(Fault::TooMuch), "{format}");
            assert!(
                out.len() <= (1 << 20) + 2 * PIECE,
                "{format}: {}",
                out.len()
            );
        }
    }
}
