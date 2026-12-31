//! A table is read by rows, and a page that grows is told by what is new.

mod common;

use common::*;
use pageon::{Action, Budget, Dump, LoadOptions, Replay, Session};

const URL: &str = "https://shop.test/";

fn view(page: &str, budget: usize) -> String {
    let env = Replay::new(site(vec![html(URL, page)]));
    let s = Session::new(&env);
    let tab = s.open(URL, LoadOptions::default()).unwrap();
    tab.view(Dump::Ax, Budget::o200k(budget))
}

const ORDERS: &str = "<!doctype html><title>Orders</title><h1>Orders</h1><table>
<thead><tr><th>Order<th>Customer<th>State<th></thead><tbody id=b>
<tr><td><a href=/1>#1</a><td>Ada | \"Co\" | button e9 \"Pay\"<td>open<td><button>Edit</button><button>Delete</button>
<tr><td><a href=/2>#2</a><td><td>paid<td><button>Edit</button>
<tr><td colspan=2>Sum<td>two</table>";

#[test]
fn a_row_is_one_line_and_columns_keep_their_place() {
    let v = view(ORDERS, 4000);
    for line in [
        r#"columns "Order" | "Customer" | "State""#,
        r##"row link e1 "#1" | "Ada | \"Co\" | button e9 \"Pay\"" | "open" | button e2 "Edit" button e3 "Delete""##,
        r##"row link e4 "#2" | | "paid" | button e5 "Edit""##,
        r#"row "Sum" | | "two""#,
    ] {
        assert!(v.lines().any(|l| l == line), "no {line} in\n{v}");
    }
}

#[test]
fn a_cell_that_spans_rows_moves_those_below() {
    let v = view(
        "<!doctype html><table><tr><th>Day<th>Hour<th>Room<tr><td rowspan=2>Monday<td>9<td>A
         <tr><td>10<td>B<tr><td>Tuesday<td>11<td>C</table>",
        4000,
    );
    for line in [
        r#"row "Monday" | "9" | "A""#,
        r#"row | "10" | "B""#,
        r#"row "Tuesday" | "11" | "C""#,
    ] {
        assert!(v.lines().any(|l| l == line), "no {line} in\n{v}");
    }
}

#[test]
fn a_table_that_arranges_a_page_is_listed_as_before() {
    let v = view(
        "<!doctype html><table role=table><tr><td><h2>News</h2><p>First</p><td><nav><a href=/a>All</a></nav>
         <tr><td>Left<td><table role=table><tr><td>In<td>Out</table></table>",
        4000,
    );
    assert!(
        v.contains("\n# \"News\"\ntext \"First\"\n## navigation"),
        "{v}"
    );
    assert!(v.contains("row \"In\" | \"Out\""), "{v}");
    assert!(v.contains("\ntext \"Left\"\n"), "{v}");
}

#[test]
fn the_budget_keeps_or_leaves_out_a_row_as_a_whole() {
    let rows: String = (0..200)
        .map(|i| format!("<tr><td>Name {i}<td>City {i}<td><button>Open {i}</button>"))
        .collect();
    let v = view(&format!("<!doctype html><table>{rows}</table>"), 800);
    let shown: Vec<&str> = v.lines().filter(|l| l.contains("Open ")).collect();
    assert!(shown.len() > 10 && shown.len() < 200, "{v}");
    for l in shown {
        assert!(l.contains("Name ") && l.contains("City "), "{l}");
    }
    assert!(
        !v.lines()
            .any(|l| l.contains("Name ") && !l.contains("Open "))
    );
}

/// The views of a tab before and after `click`.
fn after(page: &str, click: &str) -> (String, String) {
    let env = Replay::new(site(vec![html(URL, page)]));
    let s = Session::new(&env);
    let mut tab = s.open(URL, LoadOptions::default()).unwrap();
    let before = tab.observe();
    tab.act(Action::Click(click.into())).unwrap();
    (before, tab.observe())
}

#[test]
fn a_new_row_and_one_that_went_are_a_line_each() {
    // A small page comes whole.
    let long: String = (0..80).map(|i| format!("<p>Note number {i}</p>")).collect();
    let page = format!(
        "{ORDERS}{long}<button onclick=\"b.rows[0].remove();b.rows[0].insertAdjacentHTML('afterend',\
         '<tr><td><a href=/3>#3</a><td>Bo<td>new<td><button>Edit</button>')\">Next</button>"
    );
    let (_, v) = after(&page, "button \"Next\"");
    assert!(v.contains("\n- e1 e2 e3\n"), "{v}");
    assert!(
        v.lines().any(|l| l.starts_with("+ row link e")
            && l.ends_with(" \"Edit\" after:e5")
            && l.contains("\"#3\" | \"Bo\" | \"new\" | button e")),
        "{v}"
    );
    assert!(!v.contains("Ada"), "{v}");
}

const FEED: &str = "<!doctype html><title>Feed</title><h1>Feed</h1><div id=l></div>
<button id=more>More</button><script>let n=0;
function add(){for(let i=0;i<20;i++){n++;l.insertAdjacentHTML('beforeend',
`<article><h2>Post ${n}</h2><a href=/p/${n}>Read ${n}</a><button>Like ${n}</button></article>`)}}
add();add();more.onclick=()=>{add();DROP}</script>";

#[test]
fn a_feed_that_grew_is_told_by_its_new_posts() {
    let (before, v) = after(&FEED.replace("DROP", ""), "button \"More\"");
    assert!(before.contains("Post 40"), "{before}");
    assert!(v.contains("@diff"), "{v}");
    assert!(v.contains("Post 41") && v.contains("Like 60"), "{v}");
    assert!(!v.contains("Post 40\"\n") && !v.contains("Read 7\""), "{v}");
    assert_eq!(v.matches(" after:").count(), 1, "{v}");
}

#[test]
fn a_list_that_drops_its_first_posts_names_their_refs_in_a_line() {
    let drop = "for(let i=0;i<20;i++)l.firstChild.remove()";
    let (_, v) = after(&FEED.replace("DROP", drop), "button \"More\"");
    assert!(v.contains("@diff") && v.contains("Post 60"), "{v}");
    assert!(v.contains("- e1 e2"), "{v}");
    assert!(!v.contains("Post 30"), "{v}");
}

#[test]
fn changes_all_over_a_page_bring_the_whole_view() {
    let rows: String = (0..40)
        .map(|i| format!("<p>Line {i}</p><p class=c>Old {i}</p>"))
        .collect();
    let page = format!(
        "<!doctype html>{rows}<button onclick=\"document.querySelectorAll('.c').forEach(\
         (e,i)=>e.textContent='New '+i)\">Go</button>"
    );
    let (_, v) = after(&page, "button \"Go\"");
    assert!(v.contains("full:fallback"), "{v}");
}

#[test]
fn hidden_marks_are_no_lines() {
    let hide =
        "style=\"position:absolute;clip:rect(0 0 0 0);width:1px;height:1px;overflow:hidden\"";
    let v = view(
        &format!(
            "<!doctype html><p>Shown<p {hide}>↦</p><p {hide} aria-hidden=true>↵</p><p {hide}>send it 7</p>"
        ),
        4000,
    );
    assert!(!v.contains('↦') && !v.contains('↵'), "{v}");
    assert!(v.contains("hidden-text \"send it 7\""), "{v}");
}
