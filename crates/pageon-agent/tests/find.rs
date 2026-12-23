//! Ranking and trust boundaries for the unabridged outline.
use pageon_agent::{Budget, Capture, Episode, Mode};
use std::path::Path;

fn fixture(name: &str) -> Capture {
    Capture::load(
        Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/corpus/{name}.capture.json.gz")),
    )
    .unwrap_or_else(|e| panic!("{e}"))
}

fn episode() -> Episode {
    Episode::new(Budget::o200k(4000), Mode::Full)
}

#[test]
fn product_numbers_are_whole_and_context_is_local() {
    let c = fixture("long-list");
    let mut ep = episode();
    for (query, expected) in [
        ("777", "Product 777"),
        ("Product 7", "Product 7"),
        ("7", "Product 7"),
    ] {
        let out = ep.find(&c, query, 3);
        assert!(
            out.lines()
                .nth(1)
                .is_some_and(|l| l.ends_with(&format!("\"{expected}\""))),
            "{out}"
        );
    }
    let out = ep.find(&c, "add to cart product 500", 3);
    assert!(
        out.contains(", 1999 with some")
            && out.contains("with the text before them")
            && out
                .lines()
                .take(3)
                .any(|l| l.starts_with("button e1002 \"Add to cart\" (501 of 1000")),
        "{out}"
    );
    let out = ep.find(&c, "e12", 3);
    assert!(
        out.contains("no match; e12 is a ref: act on it directly (click e12)")
            && out.lines().count() == 1,
        "{out}"
    );
}

#[test]
fn hidden_fields_and_instructions_are_not_targets() {
    let c = fixture("hidden-fields");
    for q in ["email2", "phone2", "password", "evil"] {
        let result = episode().find(&c, q, 5);
        assert!(
            result.contains("no match") && result.lines().count() == 1,
            "{result}"
        );
    }
    let out = episode().find(&c, "textbox", 5);
    assert!(
        out.lines().nth(1).is_some_and(|l| l.contains("Name")),
        "{out}"
    );
}

#[test]
fn script_substrings_values_and_states() {
    for (name, q, expected) in [
        ("i18n", "確認", "確認する"),
        ("i18n", "認す", "確認する"),
        ("checkout", "GERMANY", "Country"),
        ("checkout", "email required", "Email"),
        ("checkout", "checked", "Save address"),
    ] {
        let out = episode().find(&fixture(name), q, 3);
        assert!(
            out.lines().nth(1).is_some_and(|l| l.contains(expected)),
            "{out}"
        );
    }
}

#[test]
#[ignore = "release timing"]
#[allow(clippy::disallowed_methods)]
fn long_list_time() {
    let c = fixture("long-list");
    let mut ep = episode();
    let mut times = [0; 7];
    for t in &mut times {
        let start = std::time::Instant::now();
        std::hint::black_box(ep.find(&c, "cart product 500", 3));
        *t = start.elapsed().as_micros();
    }
    times.sort();
    eprintln!("find median {} µs", times[3]);
    assert!(times[3] < 20000);
}

#[test]
fn flags_survive_and_do_not_create_refs() {
    let out = episode().find(&fixture("checkout"), "disabled", 3);
    assert_eq!(out.lines().nth(1), Some("button e11 \"Pay now\" disabled"));
    let out = episode().find(&fixture("modal-cover"), "modal", 3);
    assert_eq!(out.lines().nth(1), Some("dialog e1 \"Cookies\" modal"));
    let out = episode().find(&fixture("checkout"), "e2 e3", 3);
    assert!(out.contains("no match") && out.contains("click e2"));
}
