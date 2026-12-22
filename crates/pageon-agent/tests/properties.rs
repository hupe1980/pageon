//! Properties of every view over every capture: within budget, no line
//! starts with a quote, every quoted run is a JSON string, element lines follow the grammar, and
//! malformed captures are errors, never panics.

use std::path::{Path, PathBuf};

use pageon_agent::{Budget, Capture, ax};

fn all_captures() -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.to_string_lossy().ends_with(".capture.json.gz") {
                out.push(p);
            }
        }
    }
    let mut v = Vec::new();
    walk(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus"),
        &mut v,
    );
    v.sort();
    v
}

/// Splits a line into quoted runs; returns false if quotes are unbalanced.
fn quoted_runs(line: &str) -> Option<Vec<String>> {
    let mut runs = Vec::new();
    let mut chars = line.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if c != '"' {
            continue;
        }
        let mut escaped = false;
        let mut end = None;
        for (j, d) in chars.by_ref() {
            if escaped {
                escaped = false;
            } else if d == '\\' {
                escaped = true;
            } else if d == '"' {
                end = Some(j);
                break;
            }
        }
        let j = end?;
        runs.push(line[i..=j].to_string());
    }
    Some(runs)
}

const ROLES: &[&str] = &[
    "button",
    "link",
    "textbox",
    "searchbox",
    "checkbox",
    "radio",
    "switch",
    "slider",
    "spinbutton",
    "combobox",
    "menuitem",
    "menuitemcheckbox",
    "menuitemradio",
    "option",
    "tab",
    "treeitem",
    "disclosure",
    "color",
    "date",
    "clickable",
    "dialog",
    "alertdialog",
    "listbox",
    "menu",
    "menubar",
    "tablist",
    "radiogroup",
    "tree",
    "grid",
];

#[test]
fn every_view_meets_the_grammar() {
    let landmark = fancy_regex::Regex::new(
        r#"^## [a-z]+(?: "(?:[^"\\]|\\.)*")?(?: … [1-9][0-9]* more:(?: [a-z-]+×[1-9][0-9]*){1,6})?$"#,
    ).unwrap_or_else(|e| panic!("{e}"));
    let caps = all_captures();
    assert!(!caps.is_empty());
    for path in caps {
        let capture = Capture::load(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        for max in [200, 300, 1000, 2000, 4000, 16000] {
            let budget = Budget::o200k(max);
            let text = ax(&capture, budget);
            assert!(
                budget.count(&text) <= max,
                "{} @ {max}: over budget",
                path.display()
            );
            for line in text.lines() {
                let t = line.trim_start();
                assert!(!t.starts_with('"'), "line starts with a quote: {line}");
                if t.starts_with("## ") {
                    assert!(landmark.is_match(t).unwrap_or(false), "{t}");
                }
                let runs = quoted_runs(t).unwrap_or_else(|| panic!("unbalanced quotes: {line}"));
                for r in runs {
                    serde_json::from_str::<String>(&r)
                        .unwrap_or_else(|e| panic!("bad quoted run {r}: {e}"));
                }
                let first = t.split(' ').next().unwrap_or_default();
                if ROLES.contains(&first) {
                    let second = t.split(' ').nth(1).unwrap_or_default();
                    assert!(
                        second.starts_with('e') && second[1..].chars().all(|c| c.is_ascii_digit()),
                        "element line without ref: {line}"
                    );
                }
            }
        }
    }
}

#[test]
fn malformed_captures_are_errors_not_panics() {
    let good = all_captures()
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("empty corpus"));
    let text = {
        use std::io::Read;
        let mut s = String::new();
        flate2::read::GzDecoder::new(std::fs::File::open(good).unwrap_or_else(|e| panic!("{e}")))
            .read_to_string(&mut s)
            .unwrap_or_else(|e| panic!("{e}"));
        s
    };
    let cases = [
        text[..text.len() / 2].to_string(),
        text.replacen("\"schema\":1", "\"schema\":2", 1),
        text.replacen("\"frames\":[", "\"frames\":7,\"x\":[", 1),
        "{}".to_string(),
        "[]".to_string(),
        "{\"schema\":1}".to_string(),
    ];
    for c in cases {
        assert!(Capture::from_json(&c).is_err());
    }
    // A structurally valid capture with dangling references renders without panicking.
    let mut v: serde_json::Value = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{e}"));
    if let Some(nodes) = v
        .pointer_mut("/frames/0/ax_nodes")
        .and_then(|n| n.as_array_mut())
    {
        for n in nodes.iter_mut() {
            n["childIds"] = serde_json::json!(["missing-1", "missing-2"]);
        }
    }
    let c = Capture::from_json(&v.to_string()).unwrap_or_else(|e| panic!("{e}"));
    let _ = ax(&c, Budget::o200k(500));
}

#[test]
fn omission_total_counts_content_once_even_with_regional_summaries() {
    use pageon_agent::{ax::LineKind, page::Page, refs::RefTable};
    let count = |lines: &[ax::Line]| {
        lines
            .iter()
            .filter(|l| {
                !matches!(
                    l.kind,
                    LineKind::Landmark
                        | LineKind::FrameOpen
                        | LineKind::FrameClose
                        | LineKind::Omission
                )
            })
            .count()
    };
    for path in all_captures() {
        let c = Capture::load(&path).unwrap_or_else(|e| panic!("{e}"));
        let page = Page::build(&c);
        let mut table = RefTable::default();
        table.reconcile(&ax::collect(&page), page.nav, c.meta.step);
        let full = ax::build(&page, &mut table);
        for n in [300, 2000, 4000] {
            let b = Budget::o200k(n);
            let kept = ax::fit_lines(&full, &ax::header(&c, &page, 1, b, false), b);
            let omitted = kept
                .last()
                .filter(|l| l.kind == LineKind::Omission)
                .map(|l| {
                    l.text
                        .split_whitespace()
                        .nth(1)
                        .and_then(|s| s.parse::<usize>().ok())
                        .unwrap_or_else(|| panic!("{}", l.text))
                })
                .unwrap_or_default();
            assert_eq!(count(&kept) + omitted, count(&full), "{path:?} at {n}");
        }
    }
}

#[test]
fn shared_signatures_preserve_standalone_views_and_refs() {
    use pageon_agent::{page::Page, refs::RefTable};

    let captures = all_captures();
    assert!(!captures.is_empty());
    for path in captures {
        let c = Capture::load(&path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
        let page = Page::build(&c);
        let mut table = RefTable::default();
        let controls = ax::collect(&page);
        table.reconcile(&controls, page.nav, c.meta.step);
        let full = ax::build(&page, &mut table);
        let refs: Vec<_> = controls
            .into_iter()
            .filter_map(|(key, _)| table.get(&key).map(|id| (key, format!("e{id}"))))
            .collect();
        assert_eq!(pageon_agent::ref_map(&c), refs, "{path:?}");
        for limit in [300, 1_000_000] {
            let budget = Budget::o200k(limit);
            let header = ax::header(&c, &page, 1, budget, false);
            let expected = if limit == 300 {
                ax::render_lines(&header, &ax::fit_lines(&full, &header, budget))
            } else {
                ax::render_lines(&header, &full)
            };
            assert_eq!(ax(&c, budget), expected, "{path:?}");
            assert!(budget.count(&expected) <= limit, "{path:?}");
        }
    }
}

#[test]
fn a_label_in_a_child_frame_is_suppressed_even_before_its_control() {
    use pageon_agent::{Episode, Mode};
    let capture = Capture::load("tests/corpus/xorigin-iframe.capture.json.gz").unwrap();
    let budget = Budget::o200k(4000);
    let view = ax(&capture, budget);
    assert_eq!(view.matches("Card number").count(), 1, "{view}");
    assert!(
        view.lines()
            .any(|line| line.contains("textbox") && line.contains("Card number"))
    );
    let mut episode = Episode::new(budget, Mode::Full);
    assert_eq!(episode.observe(&capture), view);
    assert_eq!(episode.observe(&capture), view);
}
