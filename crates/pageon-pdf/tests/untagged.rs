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
