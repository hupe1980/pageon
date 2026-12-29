//! Pages that stay open: what they drop is given back, and what is left is what it was.

mod common;

use common::*;
use pageon::{LoadOptions, Session, Tab};
use pageon_env::{Env, Replay};

const TOP: &str = "https://a.test/";

fn go<'s, E: Env>(s: &'s Session<E>, url: &str) -> Tab<'s, E> {
    s.open(url, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"))
}

fn act<E: Env>(tab: &mut Tab<'_, E>, action: &str) -> pageon::Outcome {
    tab.act(action.parse().unwrap_or_else(|e| panic!("{e}")))
        .unwrap_or_else(|e| panic!("{action}: {e}"))
}

/// A table that shows 200 rows at a time, each with 16 kB of data of the page: 40 steps are
/// more than the heap holds.
const GRID: &str = "<table><tbody id=rows></tbody></table><button onclick=step()>More</button><script>\
    let at = 0;\
    function step() { let n = 0; (function next() {\
      const body = document.getElementById('rows'), rows = [];\
      for (let i = 0; i < 200; i++) { const tr = document.createElement('tr'), td = document.createElement('td');\
        td.textContent = 'Row ' + (at + i); td.data = new Array(2000).fill(at + 0.5); td.onclick = () => td.data;\
        td.addEventListener('focus', () => tr.remove()); tr.append(td); rows.push(tr); }\
      body.replaceChildren(...rows); at += 200;\
      if (++n < 120) setTimeout(next, 1); })(); }\
    step();</script>";

#[test]
fn a_grid_that_makes_its_rows_anew_stays_whole() {
    let views: Vec<String> = (0..2)
        .map(|_| {
            let s = Session::new(Replay::new(site(vec![html(TOP, GRID)])));
            let mut tab = go(&s, TOP);
            let more = find(&tab.observe_full(), "button", "More");
            act(&mut tab, &format!("click {more}"));
            assert!(
                tab.document().errors().is_empty(),
                "{:?}",
                tab.document().errors()
            );
            tab.observe_full()
        })
        .collect();
    // 240 steps of 200.
    assert!(
        views[0].contains("Row 47800") && views[0].contains("Row 47999"),
        "{}",
        views[0]
    );
    assert_eq!(views[0], views[1]);
}

#[test]
fn a_field_that_is_gone_is_no_other_field() {
    let page = "<input aria-label=Code id=code><p id=out></p><button onclick=\"\
        document.getElementById('code').remove();\
        let n = 0; (function next() { const all = [];\
          for (let i = 0; i < 5000; i++) { const f = document.createElement('input'); f.setAttribute('aria-label', 'Other'); all.push(f); }\
          document.getElementById('out').replaceChildren(...all.slice(0, 50));\
          if (++n < 8) setTimeout(next, 1); })()\">Swap</button>";
    let s = Session::new(Replay::new(site(vec![html(TOP, page)])));
    let mut tab = go(&s, TOP);
    let view = tab.observe_full();
    let code = find(&view, "textbox", "Code");
    let swap = find(&view, "button", "Swap");
    act(&mut tab, &format!("click {swap}"));
    let typed = tab.act(
        format!("type {code} \"4711\"")
            .parse()
            .unwrap_or_else(|e| panic!("{e}")),
    );
    assert!(typed.is_err(), "{typed:?}");
    assert!(!tab.observe_full().contains("4711"));
}

#[test]
fn a_page_knows_how_long_it_took_to_arrive() {
    let page = "<p id=out></p><script>\
        const p = performance, t = p.timing, n = p.getEntriesByType('navigation')[0], first = p.now(); p.mark('m');\
        document.getElementById('out').textContent = [first > 0, p.getEntriesByName('m')[0].startTime === first,\
          t.navigationStart === Math.floor(p.timeOrigin), Date.now() - p.timeOrigin === first,\
          n.responseStart > 0, n.responseEnd <= first, t.domLoading >= t.responseEnd, n.fetchStart].join(' ');</script>\
        <iframe src=/in></iframe>";
    let inner = "<p id=out></p><script>\
        document.getElementById('out').textContent = [performance.now() > 0, performance.now() < parent.performance.now() + 1000].join(' ')</script>";
    let mut log = site(vec![html(TOP, page), html("https://a.test/in", inner)]);
    // The answer took 240 ms.
    for c in log.clock.iter_mut().skip(1) {
        *c += 240;
    }
    let s = Session::new(Replay::new(log));
    let tab = go(&s, TOP);
    assert_eq!(
        text_of(tab.document(), "out"),
        "true true true true true true true 0"
    );
    let frame = tab.document().frames()[0]
        .document()
        .unwrap_or_else(|| panic!("no frame"));
    assert_eq!(text_of(frame, "out"), "true true");
}
