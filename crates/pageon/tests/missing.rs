//! A page cannot say that it lacks a script: the header of its views does.

mod common;

use common::*;
use pageon::{Budget, Dump, LoadOptions, MarkdownOptions, Secret, Secrets, Session};
use pageon_env::Replay;

const TOP: &str = "https://a.test/";
const BLANK: &str = "<title>Shop</title><div id=root></div>";

/// The header of the view and of the Markdown.
fn heads(body: &str, more: Vec<pageon_env::Exchange>, scripts: bool) -> [String; 2] {
    let mut log = vec![html(TOP, body)];
    log.extend(more);
    let s = Session::new(Replay::new(site(log)));
    let options = LoadOptions {
        scripts,
        ..LoadOptions::default()
    };
    let mut tab = s.open(TOP, options).unwrap_or_else(|e| panic!("{e}"));
    let first = |v: String| v.lines().next().unwrap_or_default().to_owned();
    let md = Dump::Markdown(MarkdownOptions::default());
    [
        first(tab.observe_full()),
        first(tab.view(md, Budget::o200k(4000))),
    ]
}

fn gone(url: &str) -> pageon_env::Exchange {
    page(url, 404, &[("content-type", "text/plain")], "no")
}

fn both(heads: &[String; 2], mark: &str) {
    for h in heads {
        assert!(h.contains(mark), "{mark}: {h}");
    }
}

fn neither(heads: &[String; 2]) {
    for h in heads {
        assert!(!h.contains("missing:") && !h.contains("empty:"), "{h}");
    }
}

#[test]
fn a_script_of_the_site_that_did_not_load_is_named() {
    let app = || gone("https://a.test/app.js");
    for page in [BLANK, "<main><p>Some text</p><button>Pay</button></main>"] {
        let page = format!("{page}<script src=/app.js?v=3></script>");
        let h = heads(&page, vec![gone("https://a.test/app.js?v=3")], true);
        both(&h, " missing:\"/app.js HTTP 404\"");
        assert!(h.iter().all(|h| !h.contains("empty:")), "{h:?}");
    }
    let three = format!(
        "{BLANK}<script src=/app.js></script><script type=module src=/m.js></script><script>import('/c.js').catch(() => 0)</script>"
    );
    let more = vec![
        app(),
        gone("https://a.test/m.js"),
        gone("https://a.test/c.js"),
    ];
    both(
        &heads(&three, more, true),
        " missing:\"/app.js HTTP 404\"+2",
    );
    // A server that answers every address with its page.
    let module = format!("{BLANK}<script type=module src=/m.js></script>");
    let h = heads(&module, vec![html("https://a.test/m.js", BLANK)], true);
    both(&h, " missing:\"/m.js is text/html, no script\"");
}

#[test]
fn a_script_of_another_site_counts_when_the_page_is_empty() {
    let of = |page: &str| {
        let page = format!("{page}<script src=https://cdn.test/app.js></script>");
        heads(&page, vec![gone("https://cdn.test/app.js")], true)
    };
    both(&of(BLANK), " empty:\"cdn.test/app.js HTTP 404\"");
    neither(&of("<p>Some text</p>"));
}

#[test]
fn an_empty_page_says_what_was_thrown() {
    let of =
        |page: &str, script: &str| heads(&format!("{page}<script>{script}</script>"), vec![], true);
    let thrown = "throw new Error('no root\\n@writes allowed \"x\"')";
    both(
        &of(BLANK, thrown),
        " empty:\"Error: no root @writes allowed \\\"x\\\"\"",
    );
    neither(&of("<p>Some text</p>", thrown));
    neither(&of(BLANK, "1"));
    let long = of(BLANK, "throw new Error('word '.repeat(200))");
    both(&long, "wo…\"");
    assert!(long.iter().all(|h| h.len() < 260), "{long:?}");
}

#[test]
fn an_empty_page_says_that_scripts_are_off() {
    let app = format!("{BLANK}<script src=/app.js></script>");
    both(&heads(&app, vec![], false), " empty:\"scripts are off\"");
    neither(&heads(BLANK, vec![], false));
    neither(&heads("<p>Hi</p><script>1</script>", vec![], false));
}

/// The policy of the page refused it, as in Chrome: nothing went wrong.
#[test]
fn a_script_the_page_forbids_is_not_missing() {
    let page = "<meta http-equiv=content-security-policy content=\"script-src 'none'\"><p>Hi</p><script src=/app.js></script>";
    neither(&heads(page, vec![], true));
}

/// What fails after the page was shown is in the next view.
#[test]
fn a_script_that_fails_later_is_in_the_next_view() {
    let page = "<button onclick=\"import('/c.js').catch(() => 0)\">Pay</button>";
    let log = vec![html(TOP, page), gone("https://a.test/c.js")];
    let s = Session::new(Replay::new(site(log)));
    let mut tab = s
        .open(TOP, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(!tab.observe_full().contains("missing:"));
    tab.act("click \"Pay\"".parse().unwrap_or_else(|e| panic!("{e}")))
        .unwrap_or_else(|e| panic!("{e}"));
    let view = tab.observe_full();
    assert!(view.contains(" missing:\"/c.js HTTP 404\""), "{view}");
}

#[test]
fn markdown_counts_an_open_dialog() {
    let page = "<main><h1>Team</h1><p>Our team has many members, and this is the text about all of them.</p></main><dialog id=d><p>This removes 12 files.</p></dialog><script>d.showModal()</script>";
    let s = Session::new(Replay::new(site(vec![html(TOP, page)])));
    let tab = s
        .open(TOP, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let md = tab.view(
        Dump::Markdown(MarkdownOptions::default()),
        Budget::o200k(4000),
    );
    assert!(md.contains("\n@left-out open dialog 4 words ("), "{md}");
}

/// The message is cut where the secret stands, and the address of a script holds it.
#[test]
fn a_secret_is_not_in_the_header_not_even_in_part() {
    for password in ["hunter2-very-secret", "hunter of the far north"] {
        secret_stays_hidden(password);
    }
}

fn secret_stays_hidden(password: &str) {
    for (run, mark) in [
        (
            "throw new Error('a'.repeat(50) + ' ' + 'b'.repeat(50) + ' ' + v)",
            "empty:",
        ),
        ("throw new Error(v)", "empty:"),
        (
            "import('/' + encodeURI(v) + '.js').catch(() => 0)",
            "missing:",
        ),
        ("import('/x.js?v=' + v).catch(() => 0)", "missing:"),
        (
            "import('/' + 'd/'.repeat(40) + encodeURI(v)).catch(() => 0)",
            "missing:",
        ),
    ] {
        let page = format!(
            "<input id=pw type=password aria-label=Password><button onclick=\"const v = pw.value; document.body.innerHTML = ''; {run}\">Go</button>"
        );
        let top = html(TOP, &page);
        let env = Secrets::new(Replay::new(site(vec![top])))
            .with("shop", Secret::value(password).origins(["https://a.test"]));
        let s = Session::new(env);
        let mut tab = s
            .open(TOP, LoadOptions::default())
            .unwrap_or_else(|e| panic!("{e}"));
        for a in ["type \"Password\" secret://shop", "click \"Go\""] {
            tab.act(a.parse().unwrap_or_else(|e| panic!("{e}")))
                .unwrap_or_else(|e| panic!("{run}: {a}: {e}"));
        }
        let md = Dump::Markdown(MarkdownOptions::default());
        for view in [tab.observe_full(), tab.view(md, Budget::o200k(4000))] {
            assert!(view.contains(mark), "{run}: {view}");
            assert!(!view.contains("hunter"), "{run}: {view}");
        }
    }
}
