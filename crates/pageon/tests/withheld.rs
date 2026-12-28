//! What the policy refused a page is said: the page itself shows a gap as a fact ("0 results").

mod common;

use common::*;
use pageon::{Budget, Config, Dump, LoadOptions, Mode, Replay, Session, Tab, Viewport};
use pageon_env::Env;

const SEARCH: &str = r#"<main><h1>Search</h1><p id=n>0 results</p>
<button onclick="ask('https://api.more.test/x')">More</button> <a href=/about>About</a></main>
<script>
function ask(url) {
  fetch(url, {method: 'POST', mode: 'no-cors', body: '{}'}).then(() => n.textContent = '7 results', () => {});
}
ask('https://key-1.search.test/q?token=abc');
new Image().src = 'https://pixel.test/a.gif';
</script>"#;

fn pages() -> pageon_env::Log {
    let many = (1..=5)
        .map(|i| format!("fetch('https://a{i}.s{i}.test/p', {{method: 'POST', mode: 'no-cors'}}).catch(() => {{}});"))
        .collect::<String>();
    site(vec![
        html("https://news.test/", SEARCH),
        html("https://news.test/about", "<h1>About</h1>"),
        html(
            "https://news.test/many",
            &format!("<h1>Many</h1><script>{many}</script>"),
        ),
        html(
            "https://news.test/reads",
            "<h1>Reads</h1><script>fetch('https://cdn.test/list', {mode: 'no-cors'}).catch(() => {})</script>",
        ),
    ])
}

fn header<E: Env>(tab: &mut Tab<'_, E>) -> String {
    tab.set_view(Budget::o200k(4000), Mode::Full);
    let view = tab.observe();
    let line = view.lines().find(|l| l.starts_with("@page "));
    line.unwrap_or_else(|| panic!("{view}")).to_string()
}

fn markdown<E: Env>(tab: &mut Tab<'_, E>) -> String {
    let md = tab.view(
        Dump::Markdown(Default::default()),
        Viewport::default(),
        Budget::o200k(4000),
    );
    md.lines().next().unwrap_or_default().to_string()
}

/// A session with the user's identity: what a page sends on load is held.
fn signed_in() -> Config {
    Config::new().secret(
        "pw",
        pageon::Secret::value("x").origins(["https://news.test"]),
    )
}

fn with(config: Config, url: &str, f: impl FnOnce(&mut Tab<'_, &dyn Env>)) {
    let base = Replay::new(pages());
    config
        .run_on(&base, |env| {
            let s = Session::new(env);
            let mut tab = s
                .open(url, LoadOptions::default())
                .unwrap_or_else(|e| panic!("{e}"));
            f(&mut tab);
        })
        .unwrap_or_else(|e| panic!("{e}"));
}

#[test]
fn the_views_and_the_outcome_name_the_site() {
    with(signed_in(), "https://news.test/", |tab| {
        let line = tab.document().status_line();
        assert!(line.contains(" · held:search.test"), "{line}");
        let opened = tab.opened().to_string();
        assert!(
            opened.contains("POST \"key-1.search.test/q\" held"),
            "{opened}"
        );
        assert!(header(tab).contains(" held:search.test"));
        assert!(!header(tab).contains("pixel.test"), "no picture is named");
        assert!(markdown(tab).ends_with(" held:search.test"));
        // The page does not change, and the header does.
        let more = find(&tab.observe(), "button", "More");
        let out = tab
            .act(format!("click {more}").parse().unwrap())
            .unwrap()
            .to_string();
        assert!(
            out.contains("more.test/") && out.contains("\" held"),
            "{out}"
        );
        assert!(!out.contains("search.test"), "{out}");
        let h = header(tab);
        assert!(h.contains(" held:search.test,more.test"), "{h}");
        // Another page has nothing to say.
        let about = find(&tab.observe(), "link", "About");
        tab.act(format!("click {about}").parse().unwrap()).unwrap();
        let h = header(tab);
        assert!(h.contains("/about") && !h.contains("held:"), "{h}");
        assert!(!markdown(tab).contains("held:"));
    });
}

#[test]
fn many_sites_are_counted_and_only_registrable_names_shown() {
    with(signed_in(), "https://news.test/many", |tab| {
        let h = header(tab);
        assert!(h.contains(" held:s1.test,s2.test,s3.test+2"), "{h}");
        assert!(!h.contains("a1."), "{h}");
    });
}

#[test]
fn reads_outside_the_origins_are_named_and_failures_are_not() {
    let scoped = Config::new().read_origin("https://news.test");
    with(scoped, "https://news.test/reads", |tab| {
        assert!(header(tab).contains(" held:cdn.test"));
    });
    // Without origins the request goes out, and fails: nothing was withheld.
    with(Config::new(), "https://news.test/reads", |tab| {
        assert!(!header(tab).contains("held:"));
    });
}
