//! Serialization speed on real pages (plan: under 20 ms per page in release builds).
//! Run with `cargo test --release -p pageon-agent --test perf -- --ignored`.
// A timing harness measures wall time on purpose; it is not engine code.
#![allow(clippy::disallowed_methods)]

use std::path::Path;
use std::time::Instant;

use pageon_agent::{Budget, Capture, ax};

#[test]
#[ignore = "timing; run in release"]
fn ax_is_fast_on_real_pages() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus");
    let budget = Budget::o200k(4000);
    let mut worst = (0.0_f64, String::new());
    for e in std::fs::read_dir(&dir).unwrap() {
        let p = e.unwrap().path();
        let name = p
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        if !name.starts_with("real-") {
            continue;
        }
        let capture = Capture::load(&p).unwrap_or_else(|e| panic!("{e}"));
        let _ = ax(&capture, budget); // warm the tokenizer
        let t = Instant::now();
        for _ in 0..5 {
            let _ = ax(&capture, budget);
        }
        let ms = t.elapsed().as_secs_f64() * 1000.0 / 5.0;
        println!("{name}: {ms:.1} ms");
        if ms > worst.0 {
            worst = (ms, name);
        }
    }
    assert!(!worst.1.is_empty(), "missing real-page captures");
    assert!(
        worst.0 < 20.0,
        "slowest page {} took {:.1} ms",
        worst.1,
        worst.0
    );
}

#[test]
#[ignore = "timing; run in release on an idle host"]
fn first_count_in_fresh_process() {
    const CHILD: &str = "PAGEON_FIRST_COUNT_CHILD";
    if let Some(mode) = std::env::var_os(CHILD) {
        let mut text = "Checkout, shipping and payment. ".repeat(330);
        if mode == "unicode" {
            text.replace_range(..2, "É");
        }
        let start = Instant::now();
        let tokens = pageon_agent::count_tokens(&text[..10_000]);
        let elapsed = start.elapsed();
        println!("first count: {mode:?} {elapsed:?}");
        assert!(tokens > 0);
        assert!(elapsed < std::time::Duration::from_millis(5), "{elapsed:?}");
        return;
    }
    let exe = std::env::current_exe().unwrap_or_else(|e| panic!("{e}"));
    for mode in ["ascii", "unicode"] {
        let output = std::process::Command::new(&exe)
            .env(CHILD, mode)
            .args([
                "--ignored",
                "--exact",
                "first_count_in_fresh_process",
                "--nocapture",
            ])
            .output()
            .unwrap_or_else(|e| panic!("{e}"));
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("first count:"),
            "{stdout}{}",
            String::from_utf8_lossy(&output.stderr)
        );
        print!("{stdout}");
    }
}
