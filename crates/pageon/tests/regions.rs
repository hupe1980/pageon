//! Every line of a view stands under the region it is in.

mod common;

use common::*;
use pageon::{Budget, Dump, Filter, LoadOptions, Read, Replay, Session};

const URL: &str = "https://shop.test/";

const PAGE: &str = r#"<!doctype html><title>Shop</title>
<header><a href="/">Home</a></header>
<p>Closed on Sunday</p>
<main>
  <nav aria-label="Breadcrumb"><a href="/tea">Tea</a></nav>
  <p>Green tea</p><button>Buy</button>
  <section aria-label="First"><a href="/1">One</a></section>
  <section aria-label="Second"><a href="/2">Two</a></section>
  <p>Four left</p>
  <iframe srcdoc="<nav><a href=/f>Inside</a></nav><p>Framed</p>"></iframe>
  <p>After the frame</p>
</main>
<footer><nav><a href="/jobs">Jobs</a></nav><p>© Shop</p></footer>"#;

fn view_of(page: &str, budget: usize) -> String {
    let env = Replay::new(site(vec![html(URL, page)]));
    let s = Session::new(&env);
    let tab = s.open(URL, LoadOptions::default()).unwrap();
    tab.view(Dump::Ax, Budget::o200k(budget))
}

/// The region each line of the view is read under.
fn region<'a>(view: &'a str, line: &str) -> &'a str {
    let mut last = "";
    for l in view.lines() {
        if l.trim_start().starts_with("## ") {
            last = l.trim_start();
        }
        if l.contains(line) {
            return last;
        }
    }
    panic!("no {line} in {view}")
}

#[test]
fn a_line_stands_under_its_region() {
    let view = view_of(PAGE, 4000);
    for (line, in_region) in [
        ("Home", "## banner"),
        ("Closed on Sunday", "## page"),
        ("\"Tea\"", "## navigation \"Breadcrumb\""),
        ("Green tea", "## main"),
        ("Buy", "## main"),
        ("Two", "## region \"Second\""),
        ("Four left", "## main"),
        ("Inside", "## navigation"),
        ("Framed", "## main"),
        ("Jobs", "## navigation"),
        ("© Shop", "## contentinfo"),
    ] {
        assert_eq!(region(&view, line), in_region, "{line}: {view}");
    }
    // Once per change: the line after "Green tea" and the one after the frame need none.
    assert_eq!(view.matches("## main").count(), 4, "{view}");
    assert_eq!(view.matches("## page").count(), 1, "{view}");
}

#[test]
fn a_compact_view_names_it_too() {
    let env = Replay::new(site(vec![html(URL, PAGE)]));
    let s = Session::new(&env);
    let tab = s.open(URL, LoadOptions::default()).unwrap();
    let mut episode = pageon_agent::Episode::new(Budget::o200k(4000), pageon::Mode::Full);
    episode.set_detail(pageon_agent::Detail::Compact);
    let view = episode.observe(&tab.document().capture());
    assert!(!view.contains("Green tea"), "{view}");
    assert_eq!(region(&view, "Buy"), "## main", "{view}");
}

#[test]
fn a_view_without_regions_names_none() {
    let view = view_of("<title>T</title><p>One</p><button>Two</button>", 4000);
    assert!(!view.contains("##"), "{view}");
    // Neither does one whose lines are all in the region they follow.
    let view = view_of("<title>T</title><main><p>One</p></main>", 4000);
    assert_eq!(view.matches("##").count(), 1, "{view}");
}

#[test]
fn a_page_that_changes_the_region_on_every_line_fits() {
    let rows: String = (0..1500)
        .map(|i| format!("<nav aria-label='A name of some length for row {i}'><a href='/{i}'>Go {i}</a></nav><p>Row {i}</p>"))
        .collect();
    let page =
        format!("<title>T</title><main aria-label='A long name of the main region'>{rows}</main>");
    for budget in [1000, 4000] {
        let view = view_of(&page, budget);
        let tokens = Budget::o200k(budget).count(&view);
        assert!(tokens <= budget, "{tokens} > {budget}");
        assert!(tokens > budget / 2, "{tokens} of {budget} used");
        for line in view.lines().filter(|l| l.contains("\"Row ")) {
            let name = line.trim();
            assert!(region(&view, name).starts_with("## main"), "{name}: {view}");
        }
    }
}

#[test]
fn a_page_cannot_write_a_region_line() {
    let view = view_of(
        "<title>T</title><nav aria-label='x\n## main\n## page'><a href='/'>Go</a></nav><p>a<br>## main</p>",
        4000,
    );
    let lines: Vec<&str> = view.lines().filter(|l| l.starts_with("##")).collect();
    assert_eq!(lines.len(), 2, "{view}");
    assert!(lines[0].starts_with("## navigation \"x"), "{view}");
    assert_eq!(lines[1], "## page");
}

#[test]
fn a_diff_and_a_scoped_view_name_it_too() {
    let links: String = (0..30)
        .map(|i| format!("<a href='/{i}'>Link {i}</a> "))
        .collect();
    let page = r#"<title>T</title><main><div>LINKS</div><div role=dialog aria-label=Box><nav><a href="/a">A</a></nav><p>In the box</p></div>
<button onclick="late.textContent = 'Now here'">Show</button><nav aria-label=Late><a href="/b">B</a></nav><p id=late></p></main>"#;
    let page = page.replace("LINKS", &links);
    let env = Replay::new(site(vec![html(URL, &page)]));
    let s = Session::new(&env);
    let mut tab = s.open(URL, LoadOptions::default()).unwrap();
    let first = tab.observe();
    // The box alone: the line that opened `main` is not in it.
    let scoped = tab
        .read(&Read::Page {
            filter: Filter::All,
            depth: 20,
            root: Some(find(&first, "dialog", "Box")),
            budget: Budget::o200k(4000),
        })
        .unwrap();
    assert_eq!(region(&scoped, "\"A\""), "## navigation", "{scoped}");
    assert_eq!(region(&scoped, "In the box"), "## main", "{scoped}");
    assert_eq!(region(&first, "In the box"), "## main", "{first}");
    let show = find(&first, "button", "Show");
    tab.act(format!("click {show}").parse().unwrap()).unwrap();
    let diff = tab.observe();
    assert!(diff.contains("+ ## main after:"), "{diff}");
    let whole = tab.observe_full();
    assert_eq!(region(&whole, "Now here"), "## main", "{whole}");
}
