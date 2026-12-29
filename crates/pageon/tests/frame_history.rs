//! One history for a page and its frames: `back` undoes what happened last, wherever it did.

mod common;

use common::*;
use pageon::{Document, LoadOptions, Session, Tab};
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

fn click<E: Env>(tab: &mut Tab<'_, E>, role: &str, name: &str) -> pageon::Outcome {
    let r = find(&tab.observe_full(), role, name);
    act(tab, &format!("click {r}"))
}

/// The address of the tab and those of its frames.
fn shown<E: Env>(tab: &Tab<'_, E>) -> String {
    fn walk(d: &Document, out: &mut Vec<String>) {
        for f in d.frames() {
            out.push(f.url().trim_start_matches("https://").to_string());
            if let Some(d) = f.document() {
                walk(d, out);
            }
        }
    }
    let mut out = vec![tab.url().trim_start_matches("https://").to_string()];
    walk(tab.document(), &mut out);
    out.join(" ")
}

fn frame<'a, E: Env>(tab: &'a Tab<'_, E>, i: usize) -> &'a Document {
    tab.document().frames()[i]
        .document()
        .unwrap_or_else(|| panic!("frame {i} has no document"))
}

/// Tells what a page knows of its history.
const TELL: &str = "<p id=out></p><script>const tell = () => {\
    document.getElementById('out').textContent = history.length + ' ' + JSON.stringify(history.state) + ' ' +\
    navigation.entries().map(e => new URL(e.url).pathname + new URL(e.url).hash).join() + ' at ' + navigation.currentEntry.index; };\
    addEventListener('popstate', tell); tell();</script>";

fn menu() -> String {
    "<input aria-label=Note><iframe name=main src=/f1></iframe><a href=/f2 target=main>Two</a>\
     <a href=https://b.test/x target=main>Else</a><a href=/next>Next</a>\
     <button onclick=\"history.back()\">Own back</button>"
        .to_string()
}

#[test]
fn back_undoes_the_move_of_a_frame() {
    let s = Session::new(Replay::new(site(vec![
        html(TOP, &menu()),
        html("https://a.test/f1", &format!("{TELL}<h1>First</h1>")),
        html("https://a.test/f2", &format!("{TELL}<a href=/f3>Three</a>")),
        html("https://a.test/f3", TELL),
        html("https://a.test/f2", TELL),
        html("https://a.test/f1", TELL),
        html("https://a.test/f2", TELL),
        html("https://a.test/f1", TELL),
    ])));
    let mut tab = go(&s, TOP);
    let note = find(&tab.observe_full(), "textbox", "Note");
    act(&mut tab, &format!("type {note} \"kept\""));
    assert_eq!(text_of(frame(&tab, 0), "out"), "1 null /f1 at 0");
    click(&mut tab, "link", "Two");
    assert_eq!(shown(&tab), "a.test/ a.test/f2");
    assert_eq!(text_of(frame(&tab, 0), "out"), "2 null /f1,/f2 at 1");
    click(&mut tab, "link", "Three");
    assert_eq!(text_of(frame(&tab, 0), "out"), "3 null /f1,/f2,/f3 at 2");
    let back = act(&mut tab, "back").to_string();
    assert!(back.contains("frame \"https://a.test/f3\""), "{back}");
    assert_eq!(shown(&tab), "a.test/ a.test/f2");
    assert_eq!(text_of(frame(&tab, 0), "out"), "3 null /f1,/f2,/f3 at 1");
    act(&mut tab, "back");
    assert_eq!(shown(&tab), "a.test/ a.test/f1");
    // The page around it was not loaded again.
    assert!(tab.observe_full().contains("kept"));
    act(&mut tab, "forward");
    assert_eq!(shown(&tab), "a.test/ a.test/f2");
    // A page goes through the same history.
    click(&mut tab, "button", "Own back");
    assert_eq!(shown(&tab), "a.test/ a.test/f1");
    assert!(
        tab.act("back".parse().unwrap_or_else(|e| panic!("{e}")))
            .is_err()
    );
}

#[test]
fn a_page_comes_back_with_its_frames() {
    let s = Session::new(Replay::new(site(vec![
        html(TOP, &menu()),
        html("https://a.test/f1", "<h1>First</h1>"),
        html("https://a.test/f2", "<h1>Second</h1>"),
        html("https://a.test/next", "<h1>Next</h1>"),
        html(TOP, &menu()),
        html("https://a.test/f2", TELL),
        html("https://a.test/f1", TELL),
        html("https://a.test/next", "<h1>Next</h1>"),
        // The site changed meanwhile: its frame names another page.
        html(TOP, "<iframe src=/new></iframe>"),
        html("https://a.test/new", "<h1>New</h1>"),
    ])));
    let mut tab = go(&s, TOP);
    click(&mut tab, "link", "Two");
    click(&mut tab, "link", "Next");
    act(&mut tab, "back");
    assert_eq!(shown(&tab), "a.test/ a.test/f2");
    assert_eq!(text_of(frame(&tab, 0), "out"), "3 null /f1,/f2 at 1");
    act(&mut tab, "back");
    assert_eq!(shown(&tab), "a.test/ a.test/f1");
    click(&mut tab, "link", "Next");
    act(&mut tab, "back");
    assert_eq!(shown(&tab), "a.test/ a.test/new");
}

#[test]
fn a_page_in_a_frame_has_a_history() {
    let inner = format!(
        "{TELL}<button onclick=\"history.pushState({{n: 1}}, '', '/deep'); tell()\">Push</button>\
         <button onclick=\"history.back()\">Inner back</button><a href=#part>Part</a>"
    );
    let s = Session::new(Replay::new(site(vec![
        html(TOP, "<iframe src=/f></iframe><h1>Top</h1>"),
        html("https://a.test/f", &inner),
    ])));
    let mut tab = go(&s, TOP);
    click(&mut tab, "button", "Push");
    assert_eq!(shown(&tab), "a.test/ a.test/deep");
    assert_eq!(text_of(frame(&tab, 0), "out"), "2 {\"n\":1} /f,/deep at 1");
    click(&mut tab, "link", "Part");
    assert_eq!(shown(&tab), "a.test/ a.test/deep#part");
    act(&mut tab, "back");
    assert_eq!(shown(&tab), "a.test/ a.test/deep");
    assert_eq!(
        text_of(frame(&tab, 0), "out"),
        "3 {\"n\":1} /f,/deep,/deep#part at 1"
    );
    click(&mut tab, "button", "Inner back");
    assert_eq!(shown(&tab), "a.test/ a.test/f");
    assert_eq!(
        text_of(frame(&tab, 0), "out"),
        "3 null /f,/deep,/deep#part at 0"
    );
}

/// What replaces makes no step: the first address, one set early, `location.replace`.
#[test]
fn a_frame_that_replaces_makes_no_step() {
    let top = "<iframe id=f></iframe><button onclick=\"f.src = '/f1'\">Fill</button>\
        <button onclick=\"f.contentWindow.location.replace('/f2')\">Replace</button>\
        <button onclick=\"f.src = '/f3'\">Source</button><button onclick=\"f.remove()\">Remove</button>";
    let s = Session::new(Replay::new(site(vec![
        html("https://a.test/start", "<h1>Start</h1>"),
        html(TOP, top),
        html("https://a.test/f1", "1"),
        html("https://a.test/f2", "2"),
        html("https://a.test/f3", "3"),
        html("https://a.test/f2", "2"),
        html("https://a.test/f3", "3"),
        html("https://a.test/start", "<h1>Start</h1>"),
    ])));
    let mut tab = go(&s, "https://a.test/start");
    act(&mut tab, "goto https://a.test/");
    click(&mut tab, "button", "Fill");
    click(&mut tab, "button", "Replace");
    assert_eq!(shown(&tab), "a.test/ a.test/f2");
    assert_eq!(tab.history().0.len(), 2);
    click(&mut tab, "button", "Source");
    assert_eq!(tab.history().0.len(), 3);
    act(&mut tab, "back");
    assert_eq!(shown(&tab), "a.test/ a.test/f2");
    act(&mut tab, "forward");
    // The steps of a frame go with it.
    click(&mut tab, "button", "Remove");
    assert_eq!(shown(&tab), "a.test/");
    assert_eq!(tab.history().0.len(), 2);
    act(&mut tab, "back");
    assert_eq!(shown(&tab), "a.test/start");
}

#[test]
fn frames_that_move_by_themselves_do_not_hold_the_agent() {
    let ad = "<script>let n = 0; const next = () => { history.pushState(null, '', '/ad?' + ++n);\
        if (n < 60) setTimeout(next, 10); }; setTimeout(next, 10);\
        document.title = 'ad'</script>";
    let s = Session::new(Replay::new(site(vec![
        html("https://a.test/start", "<h1>Start</h1>"),
        html(
            TOP,
            "<iframe src=https://ads.test/ad></iframe><h1>News</h1>",
        ),
        html("https://ads.test/ad", ad),
        html("https://a.test/start", "<h1>Start</h1>"),
    ])));
    let mut tab = go(&s, "https://a.test/start");
    act(&mut tab, "goto https://a.test/");
    assert_eq!(shown(&tab), "a.test/ ads.test/ad?60");
    assert_eq!(tab.history().0.len(), 50);
    act(&mut tab, "back");
    assert_eq!(shown(&tab), "a.test/start");
}

#[test]
fn a_frame_that_loads_on_by_itself_does_not_hold_the_agent() {
    let ad = "<script>const n = +location.search.slice(1); addEventListener('load', () => {\
        if (n < 60) setTimeout(() => { location.href = '/ad?' + (n + 1); }, 1); });</script>";
    let mut pages = vec![
        html("https://a.test/start", "<h1>Start</h1>"),
        html(
            TOP,
            "<iframe src=https://ads.test/ad?0></iframe><h1>News</h1>",
        ),
    ];
    pages.extend((0..=60).map(|n| html(&format!("https://ads.test/ad?{n}"), ad)));
    pages.push(html("https://a.test/start", "<h1>Start</h1>"));
    let mut log = site(pages);
    // Each page that loads takes random values.
    log.random = (1..=1024).collect();
    log.clock = (0..4096).map(|i| 1_800_000_000_000 + i * 10).collect();
    let s = Session::new(Replay::new(log));
    let mut tab = go(&s, "https://a.test/start");
    act(&mut tab, "goto https://a.test/");
    // One action loads 32 pages of frames; the one after is refused, which ends the chain.
    act(&mut tab, "wait 1000");
    assert_eq!(shown(&tab), "a.test/ ads.test/ad?32");
    assert_eq!(tab.history().0.len(), 34);
    act(&mut tab, "back");
    assert_eq!(shown(&tab), "a.test/start");
}

#[test]
fn a_document_reads_the_entries_of_its_own_frame() {
    let page = |next: &str| format!("{TELL}<a href={next}>{next}</a>");
    let top = "<p id=top></p><iframe src=/f1></iframe><iframe src=/g1></iframe><iframe src=https://b.test/h1></iframe>\
        <button onclick=\"document.getElementById('top').textContent = history.length + ' ' + navigation.entries().map(e => e.url).join()\">Tell</button>";
    let s = Session::new(Replay::new(site(vec![
        html(TOP, top),
        html("https://a.test/f1", &page("/f2")),
        html("https://a.test/g1", &page("/g2")),
        html("https://b.test/h1", &page("https://c.test/h2")),
        html("https://a.test/f2", TELL),
        html("https://a.test/g2", TELL),
        html("https://c.test/h2", TELL),
    ])));
    let mut tab = go(&s, TOP);
    for name in ["/f2", "/g2", "https://c.test/h2"] {
        click(&mut tab, "link", name);
    }
    assert_eq!(text_of(frame(&tab, 0), "out"), "2 null /f1,/f2 at 1");
    assert_eq!(text_of(frame(&tab, 1), "out"), "3 null /g1,/g2 at 1");
    assert_eq!(text_of(frame(&tab, 2), "out"), "4 null /h2 at 0");
    click(&mut tab, "button", "Tell");
    assert_eq!(text_of(tab.document(), "top"), "4 https://a.test/");
}

/// A frame in a sandbox cannot send the tab back, one without can, as in Chrome.
#[test]
fn a_sandbox_keeps_a_frame_from_moving_the_tab() {
    let back = "<script>history.back()</script>";
    let s = Session::new(Replay::new(site(vec![
        html("https://a.test/start", "<h1>Start</h1>"),
        html(
            TOP,
            "<iframe sandbox=allow-scripts src=https://b.test/f></iframe>",
        ),
        html("https://b.test/f", back),
        html("https://a.test/2", "<iframe src=https://b.test/f></iframe>"),
        html("https://b.test/f", back),
        html(TOP, "<h1>Top</h1>"),
    ])));
    let mut tab = go(&s, "https://a.test/start");
    act(&mut tab, "goto https://a.test/");
    assert_eq!(shown(&tab), "a.test/ b.test/f");
    act(&mut tab, "goto https://a.test/2");
    assert_eq!(shown(&tab), "a.test/");
}

/// Moves happen when the task that asks is over, not when the page has come to rest.
#[test]
fn a_page_moves_through_its_history_in_order() {
    let top = "<p id=out></p><iframe name=f src=/f1></iframe>\
        <button onclick=run()>Run</button><button onclick=later()>Later</button><script>\
        const log = t => { document.getElementById('out').textContent += t + ' '; };\
        const wait = ms => new Promise(r => setTimeout(r, ms));\
        addEventListener('popstate', e => log('pop:' + e.state));\
        async function run() {\
          history.pushState(1, '', '/1'); history.pushState(2, '', '/2'); history.back(); log('asked');\
          await wait(10); log(location.pathname + history.length);\
          const f = frames[0]; f.location = '/f2'; await wait(50); log(f.location.pathname + history.length);\
          f.history.back(); await wait(50); log(f.location.pathname + location.pathname);\
          log(f.navigation.activation.navigationType + f.navigation.activation.from.url);\
        }\
        function later() { history.back(); setTimeout(() => { location.href = '/away'; }, 0); }</script>";
    let s = Session::new(Replay::new(site(vec![
        html(TOP, top),
        html("https://a.test/f1", "1"),
        html("https://a.test/f2", "2"),
        html("https://a.test/f1", "1"),
        html("https://a.test/away", "<h1>Away</h1>"),
        html(TOP, "<h1>Home</h1>"),
        html("https://a.test/f1", "1"),
    ])));
    let mut tab = go(&s, TOP);
    click(&mut tab, "button", "Run");
    assert_eq!(
        text_of(tab.document(), "out"),
        "asked pop:1 /13 /f23 /f1/1 traversehttps://a.test/f2"
    );
    click(&mut tab, "button", "Later");
    assert_eq!(shown(&tab), "a.test/away");
    assert_eq!(tab.history().0, [TOP, "https://a.test/away"]);
}

/// A page and its frame act in one task: what they do counts in that order, and each hears of
/// entries that the other cut.
#[test]
fn a_page_and_its_frame_share_an_order() {
    let top = "<p id=out></p><iframe name=f src=/f1></iframe><button onclick=run()>Run</button><script>\
        const log = t => { document.getElementById('out').textContent += t + ' '; };\
        const wait = ms => new Promise(r => setTimeout(r, ms));\
        async function run() {\
          const f = frames[0];\
          location.hash = 'm1'; f.location.hash = 'b1'; location.hash = 'm2';\
          await navigation.back().finished; log(location.hash + f.location.hash);\
          await navigation.forward().finished; await wait(1);\
          for (const e of navigation.entries()) e.ondispose = () => log('gone:' + new URL(e.url).hash);\
          history.go(-2); await wait(1); log(location.hash + f.location.hash + history.length);\
          f.location.hash = 'b2'; await wait(1); log(navigation.entries().length + '/' + history.length);\
        }</script>";
    let s = Session::new(Replay::new(site(vec![
        html(TOP, top),
        html("https://a.test/f1", "1"),
    ])));
    let mut tab = go(&s, TOP);
    click(&mut tab, "button", "Run");
    assert_eq!(text_of(tab.document(), "out"), "#m1#b1 #m14 gone:#m2 2/3");
}

/// What a page awaits comes to an end, also if it may not happen or its frame is gone.
#[test]
fn a_move_that_does_not_happen_is_told() {
    let top = "<p id=out></p><iframe id=f src=/f1 sandbox='allow-scripts allow-same-origin'></iframe>\
        <button onclick=run()>Run</button><script>\
        const log = t => { document.getElementById('out').textContent += t + ' '; };\
        const why = p => p.then(() => log('went'), e => log(e.name));\
        async function run() {\
          const w = f.contentWindow;\
          w.location.hash = 'b'; location.hash = 'end';\
          await why(w.navigation.back().finished); log(location.hash);\
          history.back(); await new Promise(r => setTimeout(r, 1));\
          const p = w.navigation.back().finished; f.remove(); await why(p);\
        }</script>";
    let s = Session::new(Replay::new(site(vec![
        html(TOP, top),
        html("https://a.test/f1", "1"),
    ])));
    let mut tab = go(&s, TOP);
    click(&mut tab, "button", "Run");
    assert_eq!(
        text_of(tab.document(), "out"),
        "SecurityError #end AbortError"
    );
}
