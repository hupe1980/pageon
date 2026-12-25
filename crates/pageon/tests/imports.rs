//! Sheets named by `@import` style the page as those that name them.

mod common;

use common::*;
use pageon::{Budget, LoadOptions, Mode, Replay, Session, Tab};
use pageon_env::Env;

fn css(url: &str, body: &str) -> pageon_env::Exchange {
    ex("GET", url, 200, &[("content-type", "text/css")], body)
}

fn open<'s, E: Env>(session: &'s Session<E>, url: &str) -> (Tab<'s, E>, String) {
    let mut tab = session
        .open(url, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    tab.set_view(Budget::o200k(4000), Mode::Full);
    let obs = tab.observe();
    (tab, obs)
}

fn shown(obs: &str, there: &[&str], gone: &[&str]) {
    for t in there {
        assert!(obs.contains(t), "{t} is missing:\n{obs}");
    }
    for t in gone {
        assert!(!obs.contains(t), "{t} is shown:\n{obs}");
    }
}

const SHEETS: &[(&str, &str)] = &[
    (
        "https://i.test/css/main.css",
        "@import 'deep/one.css'; @import 'print.css' print; @import 'no.css' supports(display: nonsense);
         @import 'missing.css'; .own { display: none }",
    ),
    (
        "https://i.test/css/deep/one.css",
        "@import '../../two.css'; .one { display: none } .back { display: none }",
    ),
    ("https://i.test/two.css", ".two { display: none }"),
    ("https://i.test/css/print.css", ".print { display: none }"),
    ("https://i.test/css/no.css", ".no { display: none }"),
    (
        "https://i.test/style.css",
        "@import 'style.css'; @import '/loop.css'; .style { display: none }",
    ),
    ("https://i.test/loop.css", "@import 'style.css'; .loop { display: none }"),
    ("https://i.test/late.css", ".late { display: none }"),
];

fn exchanges(page: &str) -> Vec<pageon_env::Exchange> {
    let mut all: Vec<_> = SHEETS.iter().map(|(u, b)| css(u, b)).collect();
    all.push(html("https://i.test/", page));
    all
}

const PAGE: &str = "<!doctype html><link rel=stylesheet href=/css/main.css>
    <style>@import url(/style.css); .back { display: block }</style>
    <p class=own>Own</p><p class=one>First level</p><p class=two>Second level</p>
    <p class=print>Printed</p><p class=no>Unsupported</p>
    <p class=style>Styled</p><p class=loop>Looped</p><p class=back>Overridden</p>";

const THERE: &[&str] = &["Printed", "Unsupported", "Overridden"];
const GONE: &[&str] = &["Own", "First level", "Second level", "Styled", "Looped"];

#[test]
fn imported_sheets_apply_where_they_are_named() {
    let session = Session::new(Replay::new(site(exchanges(PAGE))));
    let (_, obs) = open(&session, "https://i.test/");
    shown(&obs, THERE, GONE);

    // A script reads the styles of what is parsed before it.
    let page = format!(
        "{PAGE}<p id=o></p><script>o.textContent = [...document.querySelectorAll('p[class]')]
            .map(p => getComputedStyle(p).display).join()</script>"
    );
    let session = Session::new(Replay::new(site(exchanges(&page))));
    let (_, obs) = open(&session, "https://i.test/");
    shown(&obs, THERE, GONE);
    assert!(
        obs.contains("none,none,none,block,block,none,none,block"),
        "{obs}"
    );
}

#[test]
fn sheets_that_import_each_other_load_once() {
    let page =
        "<!doctype html><style>@import '/style.css'</style><p class=style>Styled</p><p>Shown</p>";
    let spy = Capture::new(site(exchanges(page)));
    let session = Session::new(spy);
    let (_, obs) = open(&session, "https://i.test/");
    shown(&obs, &["Shown"], &["Styled"]);
    let urls = session.env().urls();
    for one in ["https://i.test/style.css", "https://i.test/loop.css"] {
        assert_eq!(
            urls.iter()
                .filter(|u| u.strip_prefix("GET ") == Some(one))
                .count(),
            1,
            "{urls:?}"
        );
    }
}

/// Sheets that scripts add, in the document and in a shadow tree, bring their imports; a rule
/// inserted into such a `<style>` does not drop them.
#[test]
fn sheets_that_scripts_add_import_too() {
    let page = "<!doctype html><p class=late>Late</p><p class=one>First level</p><p class=two>Second level</p>
        <p class=extra>Extra</p><div id=host></div><p>Shown</p><script>
        const s = document.createElement('style');
        s.textContent = '@import url(/late.css);';
        document.head.append(s);
        s.sheet.insertRule('.extra { display: none }', 1);
        const l = document.createElement('link');
        l.rel = 'stylesheet';
        l.href = '/css/main.css';
        document.head.append(l);
        host.attachShadow({ mode: 'open' }).innerHTML =
            '<style>@import \"/loop.css\";</style><p class=loop>In the shadow</p><p>In its light</p>';
        </script>";
    let session = Session::new(Replay::new(site(exchanges(page))));
    let (_, obs) = open(&session, "https://i.test/");
    shown(
        &obs,
        &["Shown", "In its light"],
        &[
            "Late",
            "First level",
            "Second level",
            "Extra",
            "In the shadow",
        ],
    );
}
