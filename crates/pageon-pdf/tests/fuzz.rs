//! Mutated PDFs never panic in the reader and stay within its bounds (SR-001).
//!
//! `PAGEON_PDF_FUZZ_CASES=10000 cargo test --release -p pageon-pdf --test fuzz` runs the full
//! campaign; the default is a quick pass.

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use common::{Builder, text};
use lopdf::dictionary;
use pageon_pdf::Limits;

static OURS: AtomicUsize = AtomicUsize::new(0);
static THEIRS: AtomicUsize = AtomicUsize::new(0);

fn seeds() -> Vec<Vec<u8>> {
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../pageon/tests/fixtures/documents");
    let mut out: Vec<Vec<u8>> = ["datasheet.pdf", "paper.pdf", "memo.pdf"]
        .iter()
        .filter_map(|n| std::fs::read(dir.join(n)).ok())
        .collect();
    let mut b = Builder::new();
    b.form(
        "Fm1",
        dictionary! {},
        "BT /F1 12 Tf 72 600 Td (Form text) Tj ET /Fm1 Do",
    );
    b.page(
        &(text(72.0, 700.0, 12.0, "Seed page")
            + "/Fm1 Do /P << /MCID 0 /ActualText (A) >> BDC BT /F2 9 Tf (B) Tj ET EMC"),
    );
    out.push(b.finish());
    out
}

/// xorshift64*: deterministic, no dependency.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

fn mutate(seed: &[u8], rng: &mut Rng) -> Vec<u8> {
    const TOKENS: [&[u8]; 10] = [
        b"0",
        b"-1",
        b"999999999",
        b"<<",
        b">>",
        b"[",
        b"]",
        b"/Fm1 Do ",
        b" R ",
        b"q ",
    ];
    let mut v = seed.to_vec();
    for _ in 0..=rng.below(8) {
        let at = rng.below(v.len());
        match rng.below(5) {
            0 => v[at] = rng.next() as u8,
            1 => v.truncate(at.max(16)),
            2 => {
                let len = rng.below(64).min(v.len() - at);
                let chunk = v[at..at + len].to_vec();
                let to = rng.below(v.len());
                v.splice(to..to, chunk);
            }
            3 => {
                let t = TOKENS[rng.below(TOKENS.len())];
                v.splice(at..at, t.iter().copied());
            }
            _ => {
                let len = rng.below(32).min(v.len() - at);
                v.drain(at..at + len);
            }
        }
        if v.is_empty() {
            break;
        }
    }
    v
}

#[test]
#[allow(clippy::disallowed_methods)] // wall time bounds the campaign itself
fn mutated_pdfs_never_panic_in_the_reader() {
    std::panic::set_hook(Box::new(|info| {
        let ours = info
            .location()
            .is_some_and(|l| l.file().contains("pageon-pdf"));
        if ours {
            OURS.fetch_add(1, Ordering::SeqCst);
            eprintln!("reader panic: {info}");
        } else {
            THEIRS.fetch_add(1, Ordering::SeqCst);
        }
    }));
    let cases: usize = std::env::var("PAGEON_PDF_FUZZ_CASES")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(500);
    let seeds = seeds();
    let limits = Limits {
        operators: 200_000,
        glyphs: 50_000,
        ..Limits::default()
    };
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut slowest = Duration::ZERO;
    for i in 0..cases {
        let input = mutate(&seeds[i % seeds.len()], &mut rng);
        let start = Instant::now();
        if let Ok(doc) = pageon_pdf::read(&input, &limits) {
            for p in &doc.pages {
                let chars: usize = p.blocks.iter().map(|b| b.text().chars().count()).sum();
                assert!(
                    chars <= limits.glyphs * 8,
                    "case {i}: {chars} characters on a page"
                );
            }
        }
        slowest = slowest.max(start.elapsed());
    }
    let _ = std::panic::take_hook();
    eprintln!(
        "{cases} cases, slowest {slowest:?}, {} panics in lopdf caught",
        THEIRS.load(Ordering::SeqCst)
    );
    assert_eq!(OURS.load(Ordering::SeqCst), 0, "the reader panicked");
    assert!(slowest < Duration::from_secs(5), "a case took {slowest:?}");
}
