//! Scripting across frames: `contentWindow`, `contentDocument`, `parent`/`top`,
//! cross-origin windows, `postMessage`, and nodes between documents — in-process, caged and
//! replayed.

mod common;

use common::*;
use pageon::replay::{Caged, InProcess, rerun};
use pageon::{LoadOptions, Recording, Replay, Sandbox, SandboxOptions, Session};

const SHOP: &str = include_str!("fixtures/frames/shop.html");
const FIELD: &str = include_str!("fixtures/frames/field.html");
const CHECKS: &str = include_str!("fixtures/frames/checks.html");

fn checks_site() -> Replay {
    Replay::new(site(vec![
        html("https://a.test/", CHECKS),
        html(
            "https://a.test/same.html",
            include_str!("fixtures/frames/same.html"),
        ),
        html(
            "https://b.test/remote.html",
            include_str!("fixtures/frames/remote.html"),
        ),
        html(
            "https://a.test/inner.html",
            include_str!("fixtures/frames/inner.html"),
        ),
    ]))
}

fn shop() -> pageon_env::Log {
    site(vec![
        html("https://shop.test/", SHOP),
        html("https://pay.test/field.html", FIELD),
    ])
}

fn act<E: pageon_env::Env>(tab: &mut pageon::Tab<'_, E>, a: &str) -> String {
    tab.act(a.parse().unwrap_or_else(|e| panic!("{e}")))
        .map_or_else(|e| format!("error {e}"), |o| o.to_string())
}

fn sandbox<E: pageon_env::Env>(env: E) -> Sandbox<E> {
    Sandbox::new(
        env,
        SandboxOptions {
            program: Some(env!("CARGO_BIN_EXE_pageon").into()),
            ..SandboxOptions::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"))
}

fn failed(results: &[(String, bool)]) -> Vec<&String> {
    results
        .iter()
        .filter(|(_, ok)| !ok)
        .map(|(n, _)| n)
        .collect()
}

#[test]
fn the_cross_frame_checks_pass() {
    let doc = pageon::load("https://a.test/", &checks_site(), LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let out = text_of(&doc, "out");
    let results: Vec<(String, bool)> = serde_json::from_str(&out)
        .unwrap_or_else(|e| panic!("{e}: {out:?}\nerrors: {:#?}", doc.errors()));
    assert!(results.len() >= 40, "{}", results.len());
    assert!(
        failed(&results).is_empty(),
        "failed: {:#?}\nerrors: {:#?}",
        failed(&results),
        doc.errors()
    );
    assert!(doc.errors().is_empty(), "{:#?}", doc.errors());
}

#[test]
fn the_cross_frame_checks_pass_caged() {
    let env = checks_site();
    let mut sb = sandbox(&env);
    let mut tab = sb
        .open("https://a.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let text = tab
        .view(
            pageon::Dump::Text,
            pageon::Viewport::default(),
            pageon::Budget::o200k(100_000),
        )
        .unwrap_or_else(|e| panic!("{e}"));
    let json = text
        .find("[[")
        .map(|i| text[i..].lines().next().unwrap_or_default())
        .unwrap_or_else(|| panic!("{text}"));
    let results: Vec<(String, bool)> = serde_json::from_str(json).unwrap_or_else(|e| panic!("{e}"));
    assert!(
        results.len() >= 40 && failed(&results).is_empty(),
        "{:#?}",
        failed(&results)
    );
}

/// The agent pays in a cross-origin card field; the host hears about it by message.
fn pay<E: pageon_env::Env>(tab: &mut pageon::Tab<'_, E>) -> (String, String) {
    let obs = tab.observe();
    assert!(obs.contains("Amount 42"), "the field got the amount: {obs}");
    let typed = act(
        tab,
        &format!(
            "type {} \"4242424242424242\"",
            find(&obs, "textbox", "Card number")
        ),
    );
    let clicked = act(tab, &format!("click {}", find(&obs, "button", "Pay")));
    (typed, clicked)
}

#[test]
fn an_embedded_payment_field_talks_to_its_host() {
    let env = Replay::new(shop());
    let session = Session::new(&env);
    let mut tab = session
        .open("https://shop.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(tab.opened().errors.is_empty(), "{:#?}", tab.opened().errors);
    let (typed, clicked) = pay(&mut tab);
    assert!(!typed.starts_with("error"), "{typed}");
    assert!(!clicked.contains("error"), "{clicked}");
    let obs = tab.observe();
    assert!(obs.contains("Paid with tok_4242"), "{obs}");
}

#[test]
fn an_embedded_payment_field_works_caged() {
    let env = Replay::new(shop());
    let mut sb = sandbox(&env);
    let mut tab = sb
        .open("https://shop.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let obs = tab.observe().unwrap_or_else(|e| panic!("{e}"));
    assert!(obs.contains("Amount 42"), "{obs}");
    let field = find(&obs, "textbox", "Card number");
    let button = find(&obs, "button", "Pay");
    for a in [
        format!("type {field} \"4242424242424242\""),
        format!("click {button}"),
    ] {
        tab.act(a.parse().unwrap_or_else(|e| panic!("{e}")))
            .unwrap_or_else(|e| panic!("{e}"));
    }
    let obs = tab.observe().unwrap_or_else(|e| panic!("{e}"));
    assert!(obs.contains("Paid with tok_4242"), "{obs}");
}

#[test]
fn a_payment_session_replays_caged_and_in_process() {
    let rec = Recording::new(Replay::new(shop()));
    {
        let session = Session::new(&rec);
        let mut tab = session
            .open("https://shop.test/", LoadOptions::default())
            .unwrap_or_else(|e| panic!("{e}"));
        let _ = pay(&mut tab);
        let _ = tab.observe();
    }
    let log = rec.log();
    let last = log.steps.len() - 1;
    for caged in [false, true] {
        let again = Recording::resume(log.clone(), last, Replay::new(log.clone()), true)
            .unwrap_or_else(|e| panic!("{e}"));
        let r = if caged {
            let mut sb = sandbox(&again);
            rerun(&mut Caged::new(&mut sb), &log.steps, last, &mut |_, _| {})
        } else {
            let session = Session::new(&again);
            rerun(
                &mut InProcess::new(&session),
                &log.steps,
                last,
                &mut |_, _| {},
            )
        };
        r.unwrap_or_else(|d| panic!("caged={caged}: {}", pageon::replay::report(&d)));
    }
}

const EDITOR: &str = r#"<!doctype html><title>Editor</title>
<p id=saved>Not saved</p>
<iframe id=area src="/area.html" title="Editor"></iframe>
<script>
window.saveDraft = (text) => { saved.textContent = 'Saved: ' + text; };
area.addEventListener('load', () => {
  area.contentDocument.body.innerHTML = '<p id=draft>Draft one</p><button id=save>Save</button><button id=boom>Break</button>';
  area.contentDocument.getElementById('save').addEventListener('click', () => {
    parent.saveDraft(area.contentDocument.getElementById('draft').textContent);
  });
  area.contentWindow.document.getElementById('boom').addEventListener('click', () => { area.contentWindow.explode(); });
});
</script>"#;

const AREA: &str = r#"<!doctype html><title>Area</title><body></body>
<script>window.explode = () => { throw new Error('the frame broke'); };</script>"#;

#[test]
fn a_same_origin_editor_scripts_its_frame() {
    let env = Replay::new(site(vec![
        html("https://edit.test/", EDITOR),
        html("https://edit.test/area.html", AREA),
    ]));
    let session = Session::new(&env);
    let mut tab = session
        .open("https://edit.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(tab.opened().errors.is_empty(), "{:#?}", tab.opened().errors);
    let obs = tab.observe();
    assert!(obs.contains("Draft one"), "the host wrote the frame: {obs}");
    let out = act(&mut tab, &format!("click {}", find(&obs, "button", "Save")));
    assert!(!out.contains("error"), "{out}");
    let obs = tab.observe();
    assert!(obs.contains("Saved: Draft one"), "{obs}");
    // An error in the frame's script is reported by the action and attributed to the frame.
    let out = act(
        &mut tab,
        &format!("click {}", find(&obs, "button", "Break")),
    );
    assert!(out.contains("the frame broke"), "{out}");
    let doc = tab.document();
    let frame = doc.frames()[0]
        .document()
        .unwrap_or_else(|| panic!("frame"));
    assert!(
        frame
            .errors()
            .iter()
            .any(|e| e.message.contains("the frame broke")),
        "{:#?}",
        frame.errors()
    );
    assert!(doc.errors().is_empty(), "{:#?}", doc.errors());
}

#[test]
fn a_message_flood_is_bounded() {
    let page = r#"<!doctype html><p id=out></p><script>
let n = 0;
addEventListener('message', () => { n++; });
for (let i = 0; i < 5000; i++) postMessage(i, '*');
setTimeout(() => { out.textContent = String(n); }, 100);
</script>"#;
    let env = Replay::new(site(vec![html("https://flood.test/", page)]));
    let doc = pageon::load("https://flood.test/", &env, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(text_of(&doc, "out"), "1024");
    let drops: Vec<_> = doc
        .errors()
        .iter()
        .filter(|e| e.message.contains("further messages are dropped"))
        .collect();
    assert_eq!(drops.len(), 1, "{:#?}", doc.errors());
}

#[test]
#[allow(clippy::disallowed_methods)] // wall time: the action must return
fn frames_answering_each_other_forever_do_not_hold_an_action() {
    let host = r#"<!doctype html><button id=go>Go</button><p id=n>0</p>
<iframe id=f src="https://echo.test/"></iframe><script>
let n = 0;
addEventListener('message', (e) => { n++; e.source.postMessage(n, '*'); });
go.addEventListener('click', () => { f.contentWindow.postMessage(0, '*'); });
setInterval(() => { document.getElementById('n').textContent = String(n); }, 50);
</script>"#;
    let echo = r#"<!doctype html><script>
addEventListener('message', (e) => { e.source.postMessage(e.data + 1, '*'); });
</script>"#;
    let env = Replay::new(site(vec![
        html("https://loop.test/", host),
        html("https://echo.test/", echo),
    ]));
    let session = Session::new(&env);
    let mut tab = session
        .open("https://loop.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let obs = tab.observe();
    let started = std::time::Instant::now();
    let out = act(&mut tab, &format!("click {}", find(&obs, "button", "Go")));
    assert!(!out.starts_with("error"), "{out}");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(20),
        "{:?}",
        started.elapsed()
    );
    // Some rounds ran, then the action returned; the next action carries on.
    let first = text_of(tab.document(), "n");
    assert!(first.parse::<u32>().unwrap_or(0) >= 1, "{first}");
}

#[test]
fn sibling_frames_bind_their_own_request_identity() {
    let source = site(vec![
        html(
            "https://a.test/",
            "<iframe src=/one></iframe><iframe src=/two></iframe>",
        ),
        html("https://a.test/one", "<script>fetch('/shared')</script>"),
        html("https://a.test/two", "<script>fetch('/shared')</script>"),
        html("https://a.test/shared", "first"),
        html("https://a.test/shared", "second"),
    ]);
    let rec = Recording::new(Replay::new(source));
    {
        let session = Session::new(&rec);
        let _tab = session
            .open("https://a.test/", LoadOptions::default())
            .unwrap();
    }
    let mut log = rec.log();
    let hits: Vec<_> = log
        .exchanges
        .iter()
        .enumerate()
        .filter_map(|(i, e)| e.url.ends_with("/shared").then_some(i))
        .collect();
    assert_eq!(hits.len(), 2);
    assert_ne!(
        log.exchanges[hits[0]].identity,
        log.exchanges[hits[1]].identity
    );
    // Each frame finds its own answer, in whatever order they stand; another frame's fits none.
    log.exchanges.swap(hits[0], hits[1]);
    let run = |log: &pageon_env::Log| {
        let again = Recording::resume(log.clone(), 0, Replay::new(log.clone()), true).unwrap();
        let mut sb = sandbox(&again);
        rerun(&mut Caged::new(&mut sb), &log.steps, 0, &mut |_, _| {})
    };
    run(&log).unwrap_or_else(|e| panic!("{e}"));
    log.exchanges[hits[0]].identity = log.exchanges[hits[1]].identity.clone();
    let mismatch = run(&log).unwrap_err();
    assert_eq!(
        mismatch.detail,
        "GET https://a.test/shared: the request context or headers is not the recorded one"
    );
}

#[test]
fn replacing_only_the_child_document_invalidates_its_targets() {
    use pageon_agent::{Budget, Episode, Mode, RefError};
    let url = "https://a.test/";
    let load = || {
        let session = Session::new(Replay::new(site(vec![
            html(url, "<button>Parent</button><iframe src=/child></iframe>"),
            html("https://a.test/child", "<button>Edit</button>"),
        ])));
        let tab = session.open(url, LoadOptions::default()).unwrap();
        tab.document().clone()
    };
    let first = load();
    let second = load();
    let mut capture = std::rc::Rc::unwrap_or_clone(first.capture(Default::default()));
    let mut episode = Episode::new(Budget::o200k(4000), Mode::Full);
    let view = episode.observe(&capture);
    let parent = find(&view, "button", "Parent");
    let child = find(&view, "button", "Edit");
    let target = episode.key(&child).unwrap();
    assert!(first.node_for(&target).is_some());
    assert!(second.node_for(&target).is_none());
    // Simulate a child navigation with an identical tree and stable frame slot.
    let next = second.capture(Default::default());
    capture.frames[1] = next.frames[1].clone();
    assert!(matches!(
        episode.resolve(&child, &capture),
        Err(RefError::Stale { .. })
    ));
    let updated = episode.observe(&capture);
    assert_ne!(find(&updated, "button", "Edit"), child);
    assert_eq!(find(&updated, "button", "Parent"), parent);
    assert!(episode.key(&child).is_none());
}

#[test]
fn a_frame_losing_interaction_access_cannot_receive_an_old_click() {
    for mutation in ["remove()", "hidden = true", "setAttribute('inert','')"] {
        let url = "https://a.test/";
        let page = format!(
            r#"<button id="stop">Stop</button><iframe id="field" src="/child"></iframe>
            <script>document.getElementById('stop').onclick = () => document.getElementById('field').{mutation};</script>"#
        );
        let session = Session::new(Replay::new(site(vec![
            html(url, &page),
            html(
                "https://a.test/child",
                r#"<button onclick="this.textContent='wrong'">Edit</button>"#,
            ),
        ])));
        let mut tab = session.open(url, LoadOptions::default()).unwrap();
        let view = tab.observe();
        let child = find(&view, "button", "Edit");
        act(
            &mut tab,
            &format!("click {}", find(&view, "button", "Stop")),
        );
        let result = act(&mut tab, &format!("click {child}"));
        assert!(result.starts_with("error"), "{mutation}: {result}");
        assert!(!tab.observe().contains("wrong"));
    }
}

#[test]
fn a_visible_frame_edge_does_not_authorize_a_covered_child_button() {
    let url = "https://a.test/";
    let page = r#"<iframe style="position:absolute;left:0;top:0;width:400px;height:200px" src="/child"></iframe>
        <div style="position:absolute;left:0;top:0;width:140px;height:80px;z-index:5;background:red"></div>"#;
    let session = Session::new(Replay::new(site(vec![
        html(url, page),
        html("https://a.test/child", "<button>Edit</button>"),
    ])));
    let mut tab = session.open(url, LoadOptions::default()).unwrap();
    let child = find(&tab.observe(), "button", "Edit");
    let result = act(&mut tab, &format!("click {child}"));
    assert!(result.contains("covered"), "{result}");
}

const SHADOWED: &str = r#"<!doctype html><title>Shadowed</title>
<iframe src="https://host.test/plain.html" title="Plain"></iframe>
<x-gate><template shadowrootmode="closed"><iframe src="https://widget.test/check.html" title="Check"></iframe></template></x-gate>
<x-late></x-late>
<p id="out">pending</p>
<script>
  const root = document.querySelector('x-late').attachShadow({mode: 'open'});
  const f = document.createElement('iframe');
  f.title = 'Late';
  f.src = 'https://host.test/nested.html';
  f.addEventListener('load', () => {
    document.getElementById('out').textContent = 'late loaded, frames.length ' + frames.length;
  });
  root.append(f);
</script>"#;

#[test]
fn iframes_in_shadow_trees_load_but_are_not_indexed_frames() {
    let env = Replay::new(site(vec![
        html("https://host.test/", SHADOWED),
        html("https://host.test/plain.html", "<p>Plain frame</p>"),
        html(
            "https://widget.test/check.html",
            "<button>Verify you are human</button>",
        ),
        html(
            "https://host.test/nested.html",
            r#"<p>Late frame</p><iframe src="https://host.test/plain.html" title="Inner"></iframe>"#,
        ),
    ]));
    let session = Session::new(&env);
    let mut tab = session
        .open("https://host.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(tab.opened().errors.is_empty(), "{:#?}", tab.opened().errors);
    let doc = tab.document();
    let urls: Vec<&str> = doc.frames().iter().map(|f| f.url()).collect();
    assert_eq!(
        urls,
        [
            "https://host.test/plain.html",
            "https://widget.test/check.html",
            "https://host.test/nested.html"
        ],
        "shadow-including tree order"
    );
    // The late frame's own frame loads too.
    let late = doc.frames()[2]
        .document()
        .unwrap_or_else(|| panic!("late frame"));
    assert_eq!(late.frames().len(), 1);
    let obs = tab.observe();
    // `load` fires at a shadow tree's iframe; `frames` lists only the document tree's.
    assert!(obs.contains("late loaded, frames.length 1"), "{obs}");
    // The agent sees inside the closed tree's frame, as a person does.
    assert!(obs.contains("Verify you are human"), "{obs}");
}

const PORTS_TOP: &str = r#"<!doctype html><title>Ports</title>
<p id="frame">waiting</p><p id="worker">waiting</p><p id="self">waiting</p>
<iframe name="kid" src="https://b.test/port.html"></iframe>
<script>
  const out = (id, t) => { document.getElementById(id).textContent = t; };
  const ch = new MessageChannel();
  ch.port1.onmessage = e => out('frame', 'frame said: ' + e.data);
  document.querySelector('iframe').addEventListener('load', () => {
    // `window.kid` is the child's window (a cross-origin one) and carries the port over.
    window.kid.postMessage('hello', '*', [ch.port2]);
  });
  const w = new Worker('/worker.js');
  const ch2 = new MessageChannel();
  ch2.port1.onmessage = e => out('worker', 'worker said: ' + e.data);
  w.postMessage('ping', [ch2.port2]);
  // Both overloads: options, and an array read as options (target origin "/").
  let n = 0;
  addEventListener('message', e => { if (e.source === window) out('self', 'self messages: ' + ++n); });
  window.postMessage('a', {targetOrigin: '*'});
  window.postMessage('b', []);
</script>"#;

const PORTS_KID: &str = r#"<!doctype html><title>Kid</title><script>
  onmessage = e => {
    const found = parent[window.name] !== undefined;
    e.ports[0].postMessage(e.data + ' back, name ' + window.name + ', found by name ' + found
      + ', ports ' + e.ports.length);
  };
</script>"#;

#[test]
fn message_ports_travel_to_frames_and_workers() {
    let env = Replay::new(site(vec![
        html("https://a.test/", PORTS_TOP),
        html("https://b.test/port.html", PORTS_KID),
        page(
            "https://a.test/worker.js",
            200,
            &[("content-type", "text/javascript")],
            "onmessage = e => e.ports[0].postMessage(e.data + ' pong');",
        ),
    ]));
    let session = Session::new(&env);
    let mut tab = session
        .open("https://a.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(tab.opened().errors.is_empty(), "{:#?}", tab.opened().errors);
    let obs = tab.observe();
    assert!(
        obs.contains("frame said: hello back, name kid, found by name true, ports 1"),
        "{obs}"
    );
    assert!(obs.contains("worker said: ping pong"), "{obs}");
    assert!(obs.contains("self messages: 2"), "{obs}");
}

#[test]
fn a_presentational_iframe_still_shows_its_document() {
    let env = Replay::new(site(vec![
        html(
            "https://a.test/",
            r#"<iframe role="presentation" src="https://b.test/w.html"></iframe>
            <iframe aria-hidden="true" src="https://b.test/h.html"></iframe>"#,
        ),
        html(
            "https://b.test/w.html",
            "<input type=checkbox aria-label=\"I'm not a robot\">",
        ),
        html(
            "https://b.test/h.html",
            "<button>Hidden from everyone</button>",
        ),
    ]));
    let session = Session::new(&env);
    let mut tab = session
        .open("https://a.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let obs = tab.observe();
    assert!(obs.contains("checkbox e2 \"I'm not a robot\""), "{obs}");
    assert!(!obs.contains("Hidden from everyone"), "{obs}");
}

/// A frame's window has the size of its box, for its scripts, its styles, the view and clicks;
/// also for a document of another origin, and one a script inserts.
#[test]
fn a_frame_s_window_has_the_size_of_its_box() {
    let inner = "<!doctype html><style>body{margin:0}@media(min-width:500px){#wide{display:block!important}}</style>\
        <p id=size></p><button id=wide style='display:none' onclick=\"size.append(' clicked')\">Wide</button>\
        <script>const say=()=>{size.textContent=innerWidth+'x'+innerHeight};say();onresize=say</script>";
    let session = Session::new(Replay::new(site(vec![
        html(
            "https://a.test/",
            "<!doctype html><style>*{margin:0}</style><iframe id=f src=https://b.test/ style='width:300px;height:120px;border:0'></iframe>\
             <pre id=out></pre><button onclick=\"f.style.width='600px'\">Widen</button>\
             <script>const n=document.createElement('iframe');n.style.cssText='width:210px;height:99px;border:0';document.body.append(n);\
             out.textContent=n.contentWindow.innerWidth+' '+n.contentWindow.innerHeight</script>",
        ),
        html("https://b.test/", inner),
    ])));
    let mut tab = session
        .open("https://a.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let obs = tab.observe();
    assert!(obs.contains("300x120") && obs.contains("210 99"), "{obs}");
    assert!(!obs.contains("Wide\""), "{obs}");
    act(
        &mut tab,
        &format!("click {}", find(&obs, "button", "Widen")),
    );
    tab.set_view(pageon::Budget::o200k(4000), pageon::Mode::Full);
    let wide = tab.observe();
    assert!(wide.contains("600x120"), "{wide}");
    act(
        &mut tab,
        &format!("click {}", find(&wide, "button", "Wide")),
    );
    let clicked = tab.observe();
    assert!(clicked.contains("600x120 clicked"), "{clicked}");
}
