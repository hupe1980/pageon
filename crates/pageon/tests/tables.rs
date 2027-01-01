//! Big tables: their text costs time in step with their rows, and `find` shows a row.

mod common;

use std::time::{Duration, Instant};

use common::*;
use pageon::{Dump, LoadOptions, Read, Session};
use pageon_agent::Budget;
use pageon_env::Replay;

const TOP: &str = "https://a.test/";

const FIRMS: &str = "<h1>Firms</h1><table><tr><th>Number</th><th>Name</th><th>Capital</th><th>Paid in</th></tr>
    <tr><td>R-36811</td><td>Oak Glazing</td><td>EUR 751,000</td><td>EUR 12,000</td></tr>
    <tr><td>R-36812</td><td>Oak Joinery</td><td>EUR 90,000</td><td></td></tr>
    <tr><td>R-40000</td><td><a href=/b>Birch Tailoring</a></td><td>EUR 5,000</td><td>EUR 5,000</td></tr></table>
    <p>R-36811 was struck off.</p>";

fn found(page: &str, query: &str) -> String {
    let s = Session::new(Replay::new(site(vec![html(TOP, page)])));
    let mut tab = s
        .open(TOP, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    tab.read(&Read::Find {
        query: query.into(),
        limit: 20,
    })
    .unwrap_or_else(|e| panic!("{e}"))
}

const COLUMNS: &str = "columns \"Number\" | \"Name\" | \"Capital\" | \"Paid in\"";

#[test]
fn a_cell_is_found_with_its_row() {
    let out = found(FIRMS, "R-36811");
    let lines: Vec<&str> = out.lines().collect();
    assert!(lines[0].contains("2 in text"), "{out}");
    assert_eq!(lines[1], COLUMNS, "{out}");
    assert_eq!(
        lines[2], "row \"R-36811\" | \"Oak Glazing\" | \"EUR 751,000\" | \"EUR 12,000\"",
        "{out}"
    );
    // A text beside the table stays one.
    assert_eq!(
        lines[3], "text \"R-36811 was struck off.\" under:\"Firms\"",
        "{out}"
    );
}

#[test]
fn words_of_a_query_may_stand_in_several_cells() {
    for query in ["36812 joinery", "capital 36812"] {
        let out = found(FIRMS, query);
        assert!(out.contains("row \"R-36812\" | \"Oak Joinery\""), "{out}");
        assert!(!out.contains("R-36811"), "{out}");
    }
    // The name of a column alone finds no row.
    assert!(!found(FIRMS, "capital").contains("row "));
}

#[test]
fn the_columns_are_named_once() {
    let out = found(FIRMS, "oak");
    assert_eq!(out.matches("columns ").count(), 1, "{out}");
    assert_eq!(out.matches("\nrow ").count(), 2, "{out}");
    // A control is found itself.
    let out = found(FIRMS, "birch");
    assert!(out.contains("link e1 \"Birch Tailoring\""), "{out}");
}

/// A word that only the name of a column holds asks for the control in the row.
#[test]
fn a_control_goes_before_its_row() {
    let page = "<table><tr><th>Name</th><th>Delete</th></tr><tr><td>Ada</td><td><button>Delete</button></td></tr>
        <tr><td>Bob</td><td><button>Delete</button></td></tr></table>";
    let out = found(page, "delete bob");
    assert!(
        out.contains("button e2 \"Delete\" (2 of 2, in \"Bob\")"),
        "{out}"
    );
    assert!(!out.contains("row "), "{out}");
}

#[test]
fn a_long_row_is_cut() {
    let cell = "word ".repeat(40);
    let page = format!(
        "<table><tr><th>A</th><th>B</th></tr><tr><td>key</td>{}</tr></table>",
        format!("<td>{cell}</td>").repeat(30)
    );
    let out = found(&page, "key");
    let row = out
        .lines()
        .find(|l| l.starts_with("row "))
        .unwrap_or_else(|| panic!("{out}"));
    assert!(row.ends_with('…') && row.chars().count() <= 1_000, "{row}");
}

/// The box of a table body is made from all its cells: once, not for each text between rows.
#[test]
fn the_text_of_a_long_table_takes_time_in_step_with_it() {
    #[expect(clippy::disallowed_methods, reason = "measures the time it takes")]
    let read = |rows: usize| {
        let body: String = (0..rows)
            .map(|i| format!("<tr>{}</tr>\n", format!("<td>{i}</td>").repeat(8)))
            .collect();
        let page = format!("<table><tbody>{body}</tbody></table>");
        let s = Session::new(Replay::new(site(vec![html(TOP, &page)])));
        let tab = s
            .open(TOP, LoadOptions::default())
            .unwrap_or_else(|e| panic!("{e}"));
        let doc = tab.document();
        // The first look makes the layout.
        doc.view(Dump::Ax, Budget::o200k(100));
        (0..3)
            .map(|_| {
                let start = Instant::now();
                assert!(doc.dump(Dump::Text).len() > rows);
                start.elapsed()
            })
            .min()
            .unwrap_or(Duration::MAX)
    };
    let (small, large) = (read(500), read(2_000));
    assert!(large < small * 10, "{small:?} {large:?}");
}

/// The box of a row goes with its cells.
#[test]
fn the_box_of_a_sticky_row_moves() {
    let page = "<style>body{margin:0} th{position:sticky;top:0;height:20px;padding:0} td{height:100px}</style>
        <table><thead id=h><tr><th>A</th></tr></thead><tbody></tbody></table><p id=out></p><script>
        for (let i = 0; i < 50; i++) document.querySelector('tbody').insertRow().insertCell().textContent = i;
        const top_ = () => Math.round(h.getBoundingClientRect().top);
        const before = top_(); scrollTo(0, 500); const after = top_(); scrollTo(0, 0);
        out.textContent = [before, after, top_()].join();</script>";
    let s = Session::new(Replay::new(site(vec![html(TOP, page)])));
    let tab = s
        .open(TOP, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let out = text_of(tab.document(), "out");
    let tops: Vec<i32> = out.split(',').filter_map(|v| v.parse().ok()).collect();
    assert!(
        tops.len() == 3 && tops[0] == tops[2] && (tops[1] - tops[0]).abs() <= 2,
        "{out}"
    );
}
