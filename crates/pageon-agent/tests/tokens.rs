//! Check both budgeted and unabridged views against the pinned reference.
use pageon_agent::{Budget, Capture, ax};

#[test]
fn corpus_counts_match_reference() {
    let reference = tiktoken_rs::o200k_base().unwrap_or_else(|e| panic!("{e}"));
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus");
    let mut pages = 0;
    for entry in std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("{e}")) {
        let path = entry.unwrap_or_else(|e| panic!("{e}")).path();
        if !path.to_string_lossy().ends_with(".capture.json.gz") {
            continue;
        }
        let capture = Capture::load(&path).unwrap_or_else(|e| panic!("{e}"));
        for max in [4000, 1000000] {
            let budget = Budget::o200k(max);
            let text = ax(&capture, budget);
            assert_eq!(
                budget.count(&text),
                reference.encode_ordinary(&text).len(),
                "{path:?}"
            );
        }
        pages += 1;
    }
    assert!(pages >= 10);
    let snapshots = dir
        .parent()
        .unwrap_or_else(|| panic!("missing tests"))
        .join("snapshots");
    for entry in std::fs::read_dir(snapshots).unwrap_or_else(|e| panic!("{e}")) {
        let path = entry.unwrap_or_else(|e| panic!("{e}")).path();
        if path.extension().is_some_and(|ext| ext == "snap") {
            let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(
                Budget::o200k(4000).count(&text),
                reference.encode_ordinary(&text).len()
            );
        }
    }
    for text in ["  x", "tail   ", "\n\n\n", "a\u{301}", "👩‍💻", "漢字", "🙂"] {
        let repeated = text.repeat(300);
        assert_eq!(
            Budget::o200k(4000).count(&repeated),
            reference.encode_ordinary(&repeated).len()
        );
    }
}

#[test]
#[ignore = "timing, run in release on an idle host"]
#[allow(clippy::disallowed_methods)]
fn long_runs_stay_bounded() {
    let reference = tiktoken_rs::o200k_base().unwrap_or_else(|e| panic!("{e}"));
    let budget = Budget::o200k(4000);
    for unit in ["a", "🌍", "🙂"] {
        let text = unit.repeat(1_000_000 / unit.len());
        let mut elapsed = [[std::time::Duration::ZERO; 3]; 2];
        for i in 0..3 {
            let start = std::time::Instant::now();
            let expected = reference.encode_ordinary(&text).len();
            elapsed[0][i] = start.elapsed();
            let start = std::time::Instant::now();
            assert_eq!(budget.count(&text), expected);
            elapsed[1][i] = start.elapsed();
        }
        for row in &mut elapsed {
            row.sort();
        }
        println!(
            "{unit} reference {:?}, pageon {:?}",
            elapsed[0][1], elapsed[1][1]
        );
        assert!(elapsed[1][1] <= elapsed[0][1] * 2);
    }
}
