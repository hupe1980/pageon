//! `IntersectionObserver`: margins, thresholds, clipping boxes and roots, with the numbers of
//! web-platform-tests `intersection-observer/`, and one layout for all observers.

mod common;

use common::*;
use pageon::{LoadOptions, Replay, Session};
use serde_json::{Value, json};

/// Loads a page whose script fills `out` with JSON (the viewport is 1280 × 720).
fn run(style: &str, body: &str, script: &str) -> Value {
    let page = format!(
        "<style>body {{ margin: 0 }} {style}</style>{body}<pre id=out></pre><script>
const rect = (r) => r && [r.left, r.top, r.right, r.bottom];
const show = (e) => ({{ on: e.isIntersecting, ratio: e.intersectionRatio, box: rect(e.boundingClientRect), seen: rect(e.intersectionRect), root: rect(e.rootBounds) }});
const first = (target, options) => new Promise((done) => new IntersectionObserver((es, o) => {{ o.disconnect(); done(show(es[0])); }}, options).observe(target));
const frames = async (n) => {{ for (let i = 0; i < n; i++) await new Promise(requestAnimationFrame); }};
(async () => {{ {script} }})().then((v) => {{ out.textContent = JSON.stringify(v); }}, (e) => {{ out.textContent = JSON.stringify(String(e)); }});
</script>"
    );
    let env = Replay::new(site(vec![html("https://io.test/", &page)]));
    let doc = pageon::load("https://io.test/", &env, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    serde_json::from_str(&text_of(&doc, "out"))
        .unwrap_or_else(|e| panic!("{e}: {:?}", doc.errors()))
}

#[test]
fn a_root_margin_moves_the_edges() {
    let v = run(
        "#far { position: absolute; top: 870px; width: 100px; height: 100px }
         #near { position: absolute; top: 550px; width: 100px; height: 20px }",
        "<div id=far></div><div id=near></div>",
        "return [
            await first(far, {}),
            await first(far, { rootMargin: '200px 0px' }),
            await first(near, {}),
            await first(near, { rootMargin: '-200px 0px' }),
            await first(far, { rootMargin: '10px 20% 40% 30px' }),
        ]",
    );
    let on: Vec<_> = v
        .as_array()
        .into_iter()
        .flatten()
        .map(|e| &e["on"])
        .collect();
    assert_eq!(on, [false, true, true, false, true], "{v}");
    assert_eq!(v[1]["seen"], json!([0, 870, 100, 920]), "{v}");
    // Percentages: of the height below, of the width at the side.
    assert_eq!(v[4]["root"], json!([-30, -10, 1536, 1008]), "{v}");
}

#[test]
fn margins_and_thresholds_are_checked_and_read_back() {
    let v = run(
        "",
        "",
        "const make = (o) => { try { const io = new IntersectionObserver(() => {}, o); return [io.rootMargin, io.scrollMargin, io.thresholds]; } catch (e) { return e.name; } };
         return [
            {}, { rootMargin: ' ', threshold: [] }, { rootMargin: '10% 20px', scrollMargin: '5px', threshold: [1, 0.25] },
            { rootMargin: '1' }, { rootMargin: '2em' }, { rootMargin: 'auto' }, { rootMargin: 'calc(1px + 2px)' },
            { rootMargin: '1px !important' }, { rootMargin: '1px 1px 1px 1px 1px' }, { scrollMargin: '1e999px' },
            { threshold: [1.1] }, { threshold: ['foo'] },
         ].map(make)",
    );
    let zero = "0px 0px 0px 0px";
    let bad = "SyntaxError";
    assert_eq!(
        v,
        json!([
            [zero, zero, [0]],
            [zero, zero, [0]],
            ["10% 20px 10% 20px", "5px 5px 5px 5px", [0.25, 1]],
            bad,
            bad,
            bad,
            bad,
            bad,
            bad,
            bad,
            "RangeError",
            "TypeError"
        ])
    );
}

/// `initial-observation-with-threshold.html`: below the smallest threshold nothing
/// "intersects", though the visible part is reported; the root is its padding box.
#[test]
fn below_the_smallest_threshold_nothing_intersects() {
    let v = run(
        "#root { margin: 8px; width: 100px; height: 240px; overflow-y: scroll; border: 3px solid }
         #target { width: 100px; height: 100px; margin-top: 200px }",
        "<div id=root><div id=target></div></div>",
        "const all = [];
         new IntersectionObserver((es) => all.push(...es.map(show)), { root, threshold: [0.5] }).observe(target);
         await frames(3); root.scrollTop = 5; await frames(3); root.scrollTop = 20; await frames(3);
         return all",
    );
    assert_eq!(
        v,
        json!([
            {"on": false, "ratio": 0.4, "box": [11, 211, 111, 311], "seen": [11, 211, 111, 251], "root": [11, 11, 111, 251]},
            {"on": true, "ratio": 0.6, "box": [11, 191, 111, 291], "seen": [11, 191, 111, 251], "root": [11, 11, 111, 251]},
        ]),
        "{v}"
    );
}

#[test]
fn boxes_between_target_and_root_clip() {
    let v = run(
        ".strip { width: 100px; height: 100px; overflow: hidden; position: relative }
         .strip > div { width: 50px; height: 50px; margin-top: 100px }
         .past { position: absolute; margin: 0 !important; top: 0; left: 150px }
         #cut { width: 0; height: 0; clip-path: inset(50%) }
         #shut { height: 0; overflow: hidden }",
        "<div class=strip><div id=below></div></div>
         <div class=strip style='overflow: auto'><div id=slide class=past></div></div>
         <div class=strip style='position: static'><div id=free class=past></div></div>
         <div style='display: contents; overflow: hidden'><div id=through style='height: 10px'></div></div>
         <div id=cut><div id=clipped style='width: 100px; height: 100px'></div></div>
         <div id=shut><div id=folded style='height: 50px'></div></div>",
        "return [
            await first(below), await first(slide), await first(free), await first(through), await first(clipped), await first(folded),
            await first(below, { scrollMargin: '10px' }), await first(below, { rootMargin: '10px' }),
        ]",
    );
    let on: Vec<_> = v
        .as_array()
        .into_iter()
        .flatten()
        .map(|e| &e["on"])
        .collect();
    // `below` and `folded` touch their box's edge: intersecting, with nothing of them shown.
    assert_eq!(
        on,
        [true, false, true, true, false, true, true, true],
        "{v}"
    );
    assert_eq!(v[0]["ratio"], json!(0), "{v}");
    assert_eq!(v[5]["ratio"], json!(0), "{v}");
    assert_eq!(v[6]["ratio"], json!(0.2), "{v}");
    assert_eq!(v[7]["ratio"], json!(0), "{v}");
}

/// `containing-block.html`, `display-none.html` and `remove-element.html`.
#[test]
fn a_target_outside_the_root_or_without_a_box_reports_nothing() {
    let v = run(
        "#root { width: 170px; height: 200px; overflow-y: scroll }
         #target { position: absolute; left: 50px; top: 10px; width: 100px; height: 100px }",
        "<div id=root style='position: absolute'><div id=target></div></div><p id=other>x</p>",
        "const inside = await first(target, { root });
         root.style.position = 'static';
         const escaped = await first(target, { root });
         const stranger = await first(other, { root });
         const all = [];
         new IntersectionObserver((es) => all.push(...es.map(show))).observe(target);
         await frames(3); target.style.display = 'none';
         await frames(3); target.style.display = '';
         await frames(3); target.remove(); await frames(3);
         return { inside, escaped, stranger, on: all.map((e) => e.on), gone: all[3] }",
    );
    let nothing = json!({"on": false, "ratio": 0, "box": [0, 0, 0, 0], "seen": [0, 0, 0, 0], "root": [0, 0, 0, 0]});
    assert_eq!(v["inside"]["on"], json!(true), "{v}");
    assert_eq!(v["escaped"], nothing, "{v}");
    assert_eq!(v["stranger"], nothing, "{v}");
    assert_eq!(v["on"], json!([true, false, true, false]), "{v}");
    assert_eq!(v["gone"], nothing, "{v}");
}

/// A fully visible target has ratio 1 at any fractional position.
#[test]
fn a_whole_target_has_ratio_one() {
    let v = run(
        ".t { width: 33.3px; height: 17.7px; margin: 0.37px 0 0 100.1px }",
        &"<div class=t></div>".repeat(30),
        "return (await Promise.all([...document.querySelectorAll('.t')].map((t) => first(t, { threshold: 1 })))).filter((e) => !e.on)",
    );
    assert_eq!(v, json!([]));
}

/// Callbacks run after every observer is evaluated: a change made in one is not in the others'
/// entries, and costs them no layout.
#[test]
fn observers_are_evaluated_before_any_callback() {
    let v = run(
        ".t { width: 10px; height: 10px }",
        &"<div class=t></div>".repeat(5),
        "const tops = [];
         document.querySelectorAll('.t').forEach((t) => new IntersectionObserver((es, o) => {
             o.disconnect(); tops.push(es[0].boundingClientRect.top); document.body.prepend(document.createElement('hr'));
         }).observe(t));
         await frames(3); return tops",
    );
    assert_eq!(v, json!([0, 10, 20, 30, 40]));
}

/// Floating widgets make their observer anew in its own callback: as in browsers, each hears
/// of its target one frame later, not all in one frame.
#[test]
fn an_observer_made_in_a_callback_waits_for_the_next_frame() {
    let page = "<!doctype html><title>t</title><p id=x>here</p><p id=out></p><script>let n=0;\
         const watch=()=>{const o=new IntersectionObserver(()=>{o.disconnect();n++;watch()});o.observe(x)};watch();\
         setTimeout(()=>{out.textContent=n<=12?'calm':'busy '+n},160)</script>";
    let env = Replay::new(site(vec![html("https://a.test/", page)]));
    let session = Session::new(&env);
    let mut tab = session
        .open("https://a.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let v = tab.observe();
    assert!(v.contains("\"calm\""), "{v}");
}
