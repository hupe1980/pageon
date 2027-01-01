//! A short view must still contain the article's outline.
use pageon_agent::{Budget, Capture, ax, ax::LineKind, page::Page, refs::RefTable};

#[test]
#[ignore = "requires local real-page captures from tests/corpus/SOURCES.md"]
fn keeps_main_headings() {
    for (name, limit, required) in [
        ("mdn", 4000, 15),
        ("python-docs", 4000, 12),
        ("mdn", 2000, 15),
        ("bbc-news", 2000, 6),
        ("github", 2000, 23),
    ] {
        let c = Capture::load(format!("tests/corpus/real-{name}.capture.json.gz"))
            .unwrap_or_else(|e| panic!("{e}"));
        let page = Page::build(&c);
        let mut table = RefTable::default();
        table.reconcile(&ax::collect(&page), page.nav, 0);
        let lines = ax::build(&page, &mut table);
        let budget = Budget::o200k(limit);
        let fitted = ax::fit_lines(
            &lines,
            &ax::header(&c, &page, 1, budget, false, false),
            budget,
        );
        let headings = |ls: &[ax::Line]| {
            ls.iter()
                .filter(|l| l.kind == LineKind::Heading && l.priority <= 4)
                .count()
        };
        let kept = headings(&fitted);
        eprintln!("{name} @ {limit}: {kept}/{}", headings(&lines));
        assert_eq!(kept, headings(&lines));
        assert!(kept >= required, "{name} @ {limit}: {kept}");
    }
}

#[test]
fn a_complete_view_needs_no_summary_reserve() {
    let c =
        Capture::load("tests/corpus/landmarks.capture.json.gz").unwrap_or_else(|e| panic!("{e}"));
    let page = Page::build(&c);
    let mut table = RefTable::default();
    table.reconcile(&ax::collect(&page), page.nav, c.meta.step);
    let full = ax::build(&page, &mut table);
    let header = "@page";
    let size = pageon_agent::count_tokens(&ax::render_lines(header, &full));
    assert_eq!(ax::fit_lines(&full, header, Budget::o200k(size)), full);
}
