//! Untagged PDFs read in a sensible order (US3), on PDFs built in the test.

mod common;

use common::{Builder, blocks, read, text};
use lopdf::{Object, dictionary};

fn lines(x: f64, top: f64, size: f64, lines: &[&str]) -> String {
    lines
        .iter()
        .enumerate()
        .map(|(i, l)| text(x, top - i as f64 * size * 1.25, size, l))
        .collect()
}

#[test]
fn two_columns_under_a_full_width_title() {
    let mut b = Builder::new();
    let content = [
        text(72.0, 740.0, 20.0, "A Study of Two Columns Across the Page"),
        lines(
            72.0,
            700.0,
            10.0,
            &[
                "The left column starts here and",
                "it runs down the page for a",
                "few lines before it ends.",
            ],
        ),
        lines(
            320.0,
            700.0,
            10.0,
            &[
                "The right column comes second",
                "and a reader reaches it only",
                "after the left one is done.",
            ],
        ),
    ]
    .concat();
    b.page(&content);
    assert_eq!(
        blocks(&read(&b.finish())),
        [
            "H1: A Study of Two Columns Across the Page",
            "P: The left column starts here and it runs down the page for a few lines before it ends.",
            "P: The right column comes second and a reader reaches it only after the left one is done.",
        ]
    );
}

#[test]
fn running_headers_and_page_numbers_are_furniture() {
    let mut b = Builder::new();
    for n in 1..=3 {
        b.page(
            &[
                text(72.0, 770.0, 9.0, "ACME Quarterly Report"),
                text(
                    72.0,
                    700.0,
                    11.0,
                    &format!("Body of page {n} says something useful."),
                ),
                text(280.0, 20.0, 9.0, &format!("Page {n} of 3")),
            ]
            .concat(),
        );
    }
    let d = read(&b.finish());
    let all = blocks(&d).join("\n");
    assert!(!all.contains("ACME") && !all.contains("of 3"), "{all}");
    assert!(
        all.contains("Body of page 2 says something useful."),
        "{all}"
    );
    let f: Vec<String> = d.pages[1].furniture.iter().map(pageon_pdf::plain).collect();
    assert_eq!(f, ["ACME Quarterly Report", "Page 2 of 3"]);
}

#[test]
fn hyphenated_line_ends_join_and_bullets_are_items() {
    let mut b = Builder::new();
    let content = [
        lines(
            72.0,
            700.0,
            11.0,
            &[
                "The experi-",
                "ment worked, as the well-",
                "Known result says.",
            ],
        ),
        lines(72.0, 640.0, 11.0, &["\\225 First point"]),
        lines(84.0, 626.25, 11.0, &["continues here"]),
        lines(72.0, 612.5, 11.0, &["2. Second point"]),
    ]
    .concat();
    b.page(&content);
    assert_eq!(
        blocks(&read(&b.finish())),
        [
            "P: The experiment worked, as the well- Known result says.",
            "LI: \u{2022} First point continues here",
            "LI: 2. Second point",
        ]
    );
}

#[test]
fn outline_entries_and_bold_lines_are_headings() {
    let mut b = Builder::new();
    let content = [
        text(72.0, 700.0, 11.0, "Method"),
        text(72.0, 680.0, 11.0, "We measured the pages one by one."),
        "BT /F2 11 Tf 72 640 Td (Results) Tj ET\n".to_string(),
        text(72.0, 620.0, 11.0, "They were good."),
    ]
    .concat();
    b.page(&content);
    let item = b.doc.new_object_id();
    let outlines = b.doc.add_object(
        dictionary! { "Type" => "Outlines", "First" => item, "Last" => item, "Count" => 1 },
    );
    b.doc.objects.insert(
        item,
        Object::Dictionary(
            dictionary! { "Title" => Object::string_literal("Method"), "Parent" => outlines },
        ),
    );
    b.catalog.set("Outlines", outlines);
    assert_eq!(
        blocks(&read(&b.finish())),
        [
            "H2: Method",
            "P: We measured the pages one by one.",
            "H1: Results",
            "P: They were good."
        ]
    );
}

#[test]
fn broken_words_compounds_and_urls_join_across_lines() {
    let mut b = Builder::new();
    b.page(&lines(
        72.0,
        700.0,
        10.0,
        &[
            "The model reads left-to-",
            "right and the hyphen-",
            "ation goes away. Code is at https://github.com/",
            "google-research/bert for all.",
        ],
    ));
    assert_eq!(
        blocks(&read(&b.finish())),
        [
            "P: The model reads left-to-right and the hyphenation goes away. Code is at https://github.com/google-research/bert for all."
        ]
    );
}

fn bold(x: f64, y: f64, size: f64, s: &str) -> String {
    format!("BT /F2 {size} Tf {x} {y} Td ({s}) Tj ET\n")
}

#[test]
fn bold_sections_rank_by_size_and_scaled_figure_labels_are_not_headings() {
    let mut b = Builder::new();
    let body = |y: f64| {
        lines(
            72.0,
            y,
            10.0,
            &[
                "Body text runs for a while here so that",
                "ten points is clearly the size of the text.",
            ],
        )
    };
    let content = [
        text(72.0, 760.0, 17.0, "A Paper Title"),
        // The same label in two figures drawn at different scales.
        bold(72.0, 720.0, 19.5, "Layer Five"),
        bold(300.0, 720.0, 16.0, "Layer Five"),
        bold(72.0, 680.0, 12.0, "1 Introduction"),
        body(660.0),
        bold(72.0, 620.0, 11.0, "1.1 Background"),
        body(600.0),
        // A bold number in a table is no heading.
        bold(72.0, 560.0, 10.0, "41.29"),
        body(540.0),
    ]
    .concat();
    b.page(&content);
    let got = blocks(&read(&b.finish()));
    let heads: Vec<&str> = got
        .iter()
        .filter(|b| b.starts_with('H'))
        .map(String::as_str)
        .collect();
    assert_eq!(
        heads,
        [
            "H1: A Paper Title",
            "H2: 1 Introduction",
            "H3: 1.1 Background"
        ]
    );
}

#[test]
fn a_bold_lead_in_is_a_run_in_heading() {
    let mut b = Builder::new();
    let content = [
        "BT /F2 10 Tf 72 700 Td (Encoder:) Tj /F1 10 Tf 45 0 Td (The encoder is a stack of six identical layers.) Tj ET\n".to_string(),
        text(72.0, 687.5, 10.0, "Each layer has two sub-layers in turn."),
        "BT /F2 10 Tf 72 660 Td (Ada Lovelace) Tj /F1 10 Tf 70 0 Td (London) Tj ET\n".to_string(),
    ]
    .concat();
    b.page(&content);
    assert_eq!(
        blocks(&read(&b.finish())),
        [
            "H1: Encoder:",
            "P: The encoder is a stack of six identical layers. Each layer has two sub-layers in turn.",
            "P: Ada Lovelace London",
        ]
    );
}
