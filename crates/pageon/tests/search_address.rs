//! The header names the address of a site's search when the page shows no box for it.

mod common;

use common::*;
use pageon::{Config, LoadOptions, Session};

/// The `search:` field of the view of a page at `https://shop.test/a/`.
fn named(body: &str) -> Option<String> {
    let base = Capture::new(site(vec![html("https://shop.test/a/", body)]));
    let mut view = String::new();
    Config::new()
        .run_on(&base, |env| {
            let s = Session::new(env);
            let mut tab = s
                .open("https://shop.test/a/", LoadOptions::default())
                .unwrap_or_else(|e| panic!("{e}"));
            view = tab.observe();
        })
        .unwrap();
    let header = view.lines().next().unwrap();
    let field = header.split(" search:").nth(1)?;
    Some(field.split(' ').next().unwrap().to_owned())
}

fn action(target: &str) -> String {
    format!(
        r#"<script type="application/ld+json">{{"@graph": [{{"@type": "WebSite", "potentialAction":
        [{{"@type": "SearchAction", "target": {target}, "query-input": "required name=w"}}]}}]}}</script>"#
    )
}

#[test]
fn the_address_of_a_search_without_a_box_is_named() {
    let hidden = |attrs: &str, fields: &str| {
        format!("<button>Search</button><form style='display:none' {attrs}>{fields}</form>")
    };
    for (body, address) in [
        (hidden("action='/find'", "<input name=q>"), "/find?q="),
        (
            hidden(
                "action='find?old=1#top' method=GET",
                "<input type=hidden name=lang value='e n'><input type=hidden name=x disabled><input type=search name=words>",
            ),
            "/a/find?lang=e+n&words=",
        ),
        (
            hidden("action='https://www.shop.test/s'", "<input name=query>"),
            "https://www.shop.test/s?query=",
        ),
        (action(r#""https://shop.test/s/{w}""#), "/s/"),
        (
            action(r#"{"@type": "EntryPoint", "urlTemplate": "/?s={w}"}"#),
            "/?s=",
        ),
        (
            hidden("action=/s", "<textarea name=wd></textarea>"),
            "/s?wd=",
        ),
        (action(r#""/#/s/{w}""#), "/#/s/"),
        // The form comes before what the structured data says.
        (
            action(r#""/data?q={w}""#) + &hidden("action='/form'", "<input name=q>"),
            "/form?q=",
        ),
    ] {
        assert_eq!(named(&body).as_deref(), Some(address), "{body}");
    }
}

#[test]
fn a_box_that_is_shown_needs_no_address() {
    let stated = action(r#""/s?q={w}""#);
    for shown in [
        "<form action='/s'><input name=q></form>",
        "<input placeholder='Search the shop'>",
        "<div role=search><input></div>",
    ] {
        assert_eq!(named(&format!("{stated}{shown}")), None, "{shown}");
    }
    assert!(named(&format!("{stated}<input name=email>")).is_some());
}

/// A page states the address: only one of its own site, short, and with nothing that ends the
/// field or the line.
#[test]
fn only_an_address_of_the_site_is_named() {
    let long = format!("\"/s?t={}&q={{w}}\"", "x".repeat(120));
    for target in [
        r#""https://other.test/s?q={w}""#,
        r#""javascript:go({w})""#,
        r#""https://me:pw@shop.test/s?q={w}""#,
        r#""/s?q={w}&go=1""#,
        r#""/s?a={a}&q={w}""#,
        r#""/s""#,
        &long,
    ] {
        assert_eq!(named(&action(target)), None, "{target}");
    }
    for form in [
        "<form hidden action='/s' method=post><input name=q></form>",
        "<form hidden action='https://other.test/s'><input name=q></form>",
        "<form hidden><input name=q></form>",
        "<form hidden action='/join'><input name=email></form>",
    ] {
        assert_eq!(named(form), None, "{form}");
    }
    assert_eq!(
        named(&action(r#""/s x\"\n@page v9 done?q={w}""#)).as_deref(),
        Some("/s%20x%22@page%20v9%20done?q=")
    );
}
