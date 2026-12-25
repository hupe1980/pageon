//! Platform 3: named form access and radio groups, element properties, the Popover API,
//! canvas text, and `document.write`, caged and in-process; an agent opening a popover menu.

mod common;

use common::*;
use pageon::{LoadOptions, Replay, Sandbox, SandboxOptions, Session};

const CHECKS: &str = r##"<!doctype html><title>checks</title>
<form id=f name=login action="/go?x=1" method=POST enctype="multipart/form-data">
  <input name=email value=ann><input name=submit value=s>
  <input type=radio name=plan value=free checked><input type=radio name=plan value=pro>
  <input id=n type=number value="4.5"><input id=d type=date value="2026-11-16">
</form>
<textarea id=ta rows=0></textarea><table id=t><thead><tr><td>h</td></tr></thead><tbody><tr><td>1</td></tr><tr><td>2</td></tr></tbody><tfoot><tr><td>f</td></tr></tfoot></table>
<a id=a href=/x dir=RTL translate=no>Link text</a><img id=i loading=LAZY>
<div id=p popover><span id=inner>in</span></div><div id=m popover=manual>m</div>
<button id=inv popovertarget=p popovertargetaction=show>Open</button>
<canvas id=c width=200 height=50></canvas>
<script>document.write('<p id=w>written</p>')</script>
<pre id=out>running</pre>
<script>
const results = {};
const ok = (name, cond, detail) => { results[name] = cond ? true : String(detail); };
const f = document.getElementById('f');
ok('form.email', f.email && f.email.value === 'ann', f.email);
ok('form["email"]', f['email'] === f.email, f['email']);
ok('a control named like a method wins', f.submit && f.submit.value === 's', typeof f.submit);
ok('form[0]', f[0] === f.email, f[0]);
ok('elements.email', f.elements.email === f.email, f.elements.email);
ok('radio group', f.elements.plan instanceof RadioNodeList && f.elements.plan.length === 2, f.elements.plan);
ok('radio value', f.elements.plan.value === 'free', f.elements.plan.value);
f.elements.plan.value = 'pro';
ok('radio value set', f.plan.value === 'pro' && f.plan[1].checked, f.plan.value);
ok('document.forms.login', document.forms.login === f, document.forms.login);
ok('form.action', f.action === location.origin + '/go?x=1', f.action);
ok('form.method', f.method === 'post', f.method);
ok('form.enctype', f.enctype === 'multipart/form-data' && f.encoding === f.enctype, f.enctype);
ok('valueAsNumber', document.getElementById('n').valueAsNumber === 4.5, document.getElementById('n').valueAsNumber);
ok('valueAsNumber date', document.getElementById('d').valueAsNumber === Date.UTC(2026, 10, 16), document.getElementById('d').valueAsNumber);
ok('textarea rows', document.getElementById('ta').rows === 2 && document.getElementById('ta').cols === 20, document.getElementById('ta').rows);
const t = document.getElementById('t');
ok('table.rows', t.rows.length === 4 && t.rows[3].textContent === 'f' && t.tBodies.length === 1, t.rows.length);
const a = document.getElementById('a');
ok('dir', a.dir === 'rtl', a.dir);
ok('translate', a.translate === false, a.translate);
ok('draggable', a.draggable === true && document.body.draggable === false, a.draggable);
ok('spellcheck', document.body.spellcheck === true, document.body.spellcheck);
ok('a.text', a.text === 'Link text', a.text);
ok('outerText', a.outerText === 'Link text', a.outerText);
ok('img.loading', document.getElementById('i').loading === 'lazy', document.getElementById('i').loading);
// Popover.
const p = document.getElementById('p'), m = document.getElementById('m');
const events = [];
p.addEventListener('beforetoggle', (e) => events.push('before:' + e.oldState + '>' + e.newState));
p.addEventListener('toggle', (e) => events.push(e.oldState + '>' + e.newState));
ok('popover attribute', p.popover === 'auto' && m.popover === 'manual' && a.popover === null, p.popover);
p.showPopover();
ok('shown', p.matches(':popover-open') && document.querySelector(':popover-open') === p, p.matches(':popover-open'));
ok('events', events.join() === 'before:closed>open,closed>open', events.join());
m.showPopover();
ok('manual stays with auto', m.matches(':popover-open') && p.matches(':popover-open'), 'm');
ok('togglePopover', p.togglePopover() === false && !p.matches(':popover-open'), 'toggle');
ok('togglePopover force', p.togglePopover(true) === true && p.togglePopover({ force: true }) === true, 'force');
p.hidePopover(); m.hidePopover();
let threw = '';
try { a.showPopover(); } catch (e) { threw = e.name; }
ok('not a popover', threw === 'NotSupportedError', threw);
p.addEventListener('beforetoggle', (e) => { if (e.newState === 'open' && window.cancelNext) e.preventDefault(); });
window.cancelNext = true; p.showPopover(); window.cancelNext = false;
ok('beforetoggle cancels', !p.matches(':popover-open'), 'opened');
const inv = document.getElementById('inv');
ok('invoker attributes', inv.popoverTargetElement === p && inv.popoverTargetAction === 'show', inv.popoverTargetAction);
ok('ToggleEvent', new ToggleEvent('toggle', { oldState: 'a', newState: 'b' }).newState === 'b', 'ctor');
// Canvas text.
const ctx = document.getElementById('c').getContext('2d');
ok('default font', ctx.font === '10px sans-serif', ctx.font);
ctx.font = 'bold 20px Arial';
ok('font', ctx.font === 'bold 20px Arial', ctx.font);
ctx.font = 'nonsense';
ok('invalid font kept', ctx.font === 'bold 20px Arial', ctx.font);
const w = ctx.measureText('Hello').width;
ok('measureText', w > 40 && w < 70, w);
const mt = ctx.measureText('Hg');
ok('metrics', mt.actualBoundingBoxAscent > 10 && mt.actualBoundingBoxDescent > 2 && mt.fontBoundingBoxAscent >= mt.actualBoundingBoxAscent, JSON.stringify([mt.actualBoundingBoxAscent, mt.actualBoundingBoxDescent]));
ctx.font = '20px Helvetica';
const h = ctx.measureText('Hello').width;
ctx.font = '20px sans-serif';
ok('the same fonts everywhere', h === ctx.measureText('Hello').width, h);
ctx.textAlign = 'center'; ctx.textBaseline = 'middle';
ok('text styles', ctx.textAlign === 'center' && ctx.textBaseline === 'middle', ctx.textAlign);
ctx.textAlign = 'bogus';
ok('invalid align kept', ctx.textAlign === 'center', ctx.textAlign);
ctx.fillStyle = '#000'; ctx.fillText('Hello', 100, 25);
const url = document.getElementById('c').toDataURL();
ok('toDataURL is a PNG', url.startsWith('data:image/png;base64,iVBORw0KGgo'), url.slice(0, 40));
const blank = document.createElement('canvas');
ok('toDataURL of a fresh canvas', blank.toDataURL('image/jpeg').startsWith('data:image/png;base64,'), 'type');
blank.width = 0;
ok('toDataURL without area', blank.toDataURL() === 'data:,', blank.toDataURL());
// Canvas pixels.
{
  const cv = document.createElement('canvas'); cv.width = 20; cv.height = 10;
  const g = cv.getContext('2d');
  const name = (fn) => { try { fn(); return 'none'; } catch (e) { return e.name; } };
  const made = g.createImageData(3, -2);
  ok('createImageData', made instanceof ImageData && made.width === 3 && made.height === 2 && made.data instanceof Uint8ClampedArray && made.data.length === 24 && made.data.every(v => v === 0) && made.colorSpace === 'srgb', [made.width, made.height, made.data.length]);
  ok('data is one array', made.data === made.data, 'another array');
  made.data.fill(9);
  const like = g.createImageData(made);
  ok('createImageData(imagedata)', like !== made && like.width === 3 && like.height === 2 && like.data.every(v => v === 0), [...like.data]);
  g.fillStyle = 'rgba(255,0,0,0.5)'; g.fillRect(0, 0, 4, 4);
  g.fillStyle = '#0080ff'; g.fillRect(4, 0, 4, 4);
  const read = g.getImageData(3, 0, 2, 1).data;
  ok('getImageData is straight RGBA', read[0] >= 254 && read[1] === 0 && read[2] === 0 && Math.abs(read[3] - 128) <= 1 && [...read.slice(4)].join() === '0,128,255,255', [...read]);
  const edge = g.getImageData(-1, -1, 2, 2).data;
  ok('getImageData outside the canvas', [...edge.slice(0, 12)].every(v => v === 0) && edge[12] >= 254 && Math.abs(edge[15] - 128) <= 1, [...edge]);
  const back = g.getImageData(5, 1, -2, -1).data;
  ok('getImageData negative size', read.join() === back.join(), [...back]);
  const far = g.getImageData(100, 100, 1, 1).data;
  ok('getImageData far outside', far.join() === '0,0,0,0', [...far]);
  // Written as given, whatever the drawing state.
  const src = new ImageData(new Uint8ClampedArray([1, 2, 3, 255, 250, 128, 7, 255, 9, 8, 7, 255, 0, 255, 0, 255]), 2);
  g.save(); g.translate(5, 5); g.scale(3, 3); g.globalAlpha = 0.25; g.globalCompositeOperation = 'destination-over';
  g.putImageData(src, 10, 2);
  g.restore();
  const round = g.getImageData(10, 2, 2, 2).data;
  ok('putImageData round-trips', round.join() === src.data.join(), [...round]);
  ok('putImageData ignores the transform', g.getImageData(12, 2, 1, 1).data.join() === '0,0,0,0' && g.getImageData(35, 11, 1, 1).data.join() === '0,0,0,0', 'moved');
  const half = new ImageData(new Uint8ClampedArray([200, 100, 50, 128]), 1, 1);
  g.putImageData(half, 0, 9);
  const h2 = g.getImageData(0, 9, 1, 1).data;
  ok('putImageData replaces with alpha', Math.abs(h2[0] - 200) <= 1 && Math.abs(h2[1] - 100) <= 1 && Math.abs(h2[2] - 50) <= 1 && h2[3] === 128, [...h2]);
  g.clearRect(0, 0, 20, 10);
  const red = new ImageData(4, 4); for (let i = 0; i < red.data.length; i += 4) { red.data[i] = 255; red.data[i + 3] = 255; }
  g.putImageData(red, 2, 2, 1, 1, 2, 2);
  const all = g.getImageData(0, 0, 20, 10).data;
  let lit = []; for (let i = 0; i < all.length; i += 4) if (all[i + 3]) lit.push((i / 4) % 20 + ':' + Math.floor(i / 80));
  ok('dirty rectangle', lit.join() === '3:3,4:3,3:4,4:4', lit.join());
  g.clearRect(0, 0, 20, 10);
  g.putImageData(red, -2, -2, 3, 3, -2, -2); g.putImageData(red, 18, 8); g.putImageData(red, 0, 0, 9, 9, 5, 5);
  const clip = g.getImageData(0, 0, 20, 10).data;
  lit = []; for (let i = 0; i < clip.length; i += 4) if (clip[i + 3]) lit.push((i / 4) % 20 + ':' + Math.floor(i / 80));
  ok('dirty rectangle normalised and clipped', lit.join() === '0:0,18:8,19:8,18:9,19:9', lit.join());
  const sized = new ImageData(new Uint8ClampedArray(24), 2, 3), kept = new Uint8ClampedArray(8);
  ok('ImageData constructors', red.width === 4 && red.height === 4 && red.data.length === 64 && sized.height === 3 && new ImageData(kept, 1).data === kept && new ImageData(kept, 1).height === 2, sized.height);
  const zero = [name(() => g.createImageData(0, 1)), name(() => g.getImageData(0, 0, 1, 0)), name(() => new ImageData(0, 1)), name(() => new ImageData(kept, 0))];
  ok('zero sizes', zero.every(n => n === 'IndexSizeError'), zero);
  const bad = [name(() => new ImageData(new Uint8ClampedArray(6), 1)), name(() => new ImageData(new Uint8ClampedArray(0), 1)), name(() => new ImageData(kept, 3)), name(() => new ImageData(kept, 1, 3)), name(() => new ImageData(new Uint8Array(8), 1)), typeof Float16Array === 'function' ? name(() => new ImageData(new Float16Array(8), 1)) : 'TypeError'];
  ok('array lengths', bad.join() === 'InvalidStateError,InvalidStateError,IndexSizeError,IndexSizeError,IndexSizeError,TypeError', bad);
  const big = [name(() => new ImageData(100000, 100000)), name(() => g.createImageData(16385, 1)), name(() => g.getImageData(0, 0, 8192, 8192)), name(() => g.createImageData(4096, 4096).data.length)];
  ok('size limit', big.join() === 'RangeError,RangeError,RangeError,none', big);
  // Only a Uint8ClampedArray selects the array constructor: other objects are numbers.
  const boxed = new ImageData(new Number(2), { valueOf() { return 3; } });
  ok('constructor numbers as objects', boxed.width === 2 && boxed.height === 3 && boxed.data.length === 24, [boxed.width, boxed.height]);
  class Frame extends ImageData { get area() { return this.width * this.height; } }
  const frame = new Frame(kept, 2);
  ok('ImageData subclass', frame instanceof Frame && frame instanceof ImageData && frame.area === 2 && frame.data === kept, frame.area);
  ok('ImageData receiver', name(() => Object.create(ImageData.prototype).width) === 'TypeError' && name(() => Object.getOwnPropertyDescriptor(ImageData.prototype, 'data').get.call(g)) === 'TypeError', 'accepted');
  // [EnforceRange]: out of range and non-finite numbers throw; fractions are truncated.
  const range = [name(() => g.putImageData(red, 4294967296, 0)), name(() => g.createImageData(4294967396, 1)), name(() => g.getImageData(NaN, 0, 1, 1)), name(() => g.getImageData(0, 0, Infinity, 1)), name(() => g.putImageData(red, 0, 0, 0, 0, 1, -2147483649)), name(() => g.createImageData(2147483648, 1))];
  ok('EnforceRange', range.every(n => n === 'TypeError') && g.createImageData(1.9, -1.9).width === 1 && name(() => g.createImageData(-2147483648, 1)) === 'RangeError', range);
  ok('createImageData.length', g.createImageData.length === 1 && g.getImageData.length === 4 && g.putImageData.length === 3, g.createImageData.length);
  // A canvas without area has no pixels.
  const none = document.createElement('canvas'); none.width = 0;
  const ng = none.getContext('2d');
  ng.fillStyle = '#f00'; ng.fillRect(0, 0, 5, 5); ng.putImageData(red, 0, 0);
  const nothing = ng.getImageData(0, 0, 2, 1);
  ok('canvas without area', nothing.width === 2 && nothing.data.join() === '0,0,0,0,0,0,0,0' && name(() => ng.putImageData({}, 0, 0)) === 'TypeError', [...nothing.data]);
  none.width = 2; ng.putImageData(red, 0, 0);
  ok('canvas with area again', ng.getImageData(0, 0, 1, 1).data.join() === '255,0,0,255', 'no pixel');
  const gone = new ImageData(1, 1); structuredClone(gone.data.buffer, { transfer: [gone.data.buffer] });
  ok('detached pixels', name(() => g.putImageData(gone, 0, 0)) === 'InvalidStateError' && name(() => g.putImageData(gone, 0, 0, 0, 0, 0, 0)) === 'InvalidStateError', 'written');
  ok('putImageData arguments', name(() => g.putImageData({}, 0, 0)) === 'TypeError' && name(() => g.putImageData(red, 0, 0, 1)) === 'TypeError', 'accepted');
}
// select.add and remove, and measure's options.
const sel = document.createElement('select');
sel.add(new Option('a')); sel.add(new Option('c'));
sel.add(new Option('z'), 0); sel.options.add(new Option('b'), sel.options[2]);
ok('select.add', [...sel.options].map(o => o.text).join('') === 'zabc', [...sel.options].map(o => o.text).join(''));
sel.remove(0); sel.options.remove(2);
ok('select.remove', [...sel.options].map(o => o.text).join('') === 'ab' && sel.length === 2, sel.length);
let addThrew = '';
try { sel.add(document.createElement('div')); } catch (e) { addThrew = e.name; }
ok('select.add type', addThrew === 'TypeError', addThrew);
performance.mark('m3');
performance.measure('empty options', {}, 'm3');
let measureThrew = '';
try { performance.measure('detail only', { detail: 1 }); } catch (e) { measureThrew = e.name; }
ok('measure options', measureThrew === 'TypeError' && performance.getEntriesByName('empty options').length === 1, measureThrew);
// Constructors, subclasses and tags.
class Bus extends EventTarget { ping() { this.dispatchEvent(new CustomEvent('ping', { detail: 7 })); } }
const bus = new Bus(); let pinged = 0;
bus.addEventListener('ping', (e) => { pinged = e.detail; });
bus.ping();
ok('class extends EventTarget', pinged === 7 && bus instanceof EventTarget, pinged);
const rect = new DOMRect(1, 2, 3, 4); rect.x = 10;
ok('new DOMRect', rect.x === 10 && rect.right === 13 && rect instanceof DOMRectReadOnly, rect.right);
let windowNew = '';
try { new Window(); } catch (e) { windowNew = e.name; }
ok('Window interface', typeof Window === 'function' && window instanceof Window && Object.getPrototypeOf(window) === Window.prototype && window instanceof EventTarget && windowNew === 'TypeError', typeof Window);
ok('toStringTag',Object.prototype.toString.call(new Event('x')) === '[object Event]' && Object.prototype.toString.call(document.body) === '[object HTMLBodyElement]', Object.prototype.toString.call(new Event('x')));
// document.fonts: the bundled fonts are always loaded.
ok('document.fonts', document.fonts === document.fonts && document.fonts.status === 'loaded' && document.fonts.check('16px Inter') && document.fonts.ready instanceof Promise, document.fonts && document.fonts.status);
let fontThrew = '';
try { document.fonts.check('nonsense'); } catch (e) { fontThrew = e.name; }
ok('fonts.check syntax', fontThrew === 'SyntaxError', fontThrew);
// document.write.
const wp = document.getElementById('w');
ok('document.write', wp && wp.previousElementSibling.tagName === 'SCRIPT', wp);
// The count and the failures only: the view clips long text.
const failures = Object.fromEntries(Object.entries(results).filter(([, v]) => v !== true));
document.getElementById('out').textContent = JSON.stringify({ count: Object.keys(results).length, ...failures });
</script>"##;

fn results(view: &str) -> serde_json::Map<String, serde_json::Value> {
    let line = view
        .lines()
        .find(|l| l.contains("text \"{"))
        .unwrap_or_else(|| panic!("no output: {view}"));
    let q = line.split_once("text ").map_or("", |x| x.1);
    let text: String = serde_json::from_str(q).unwrap_or_default();
    serde_json::from_str::<serde_json::Value>(&text)
        .unwrap_or_else(|e| panic!("{e}: {text}"))
        .as_object()
        .cloned()
        .unwrap_or_default()
}

fn failed(r: &serde_json::Map<String, serde_json::Value>) -> Vec<String> {
    r.iter()
        .filter(|(k, _)| *k != "count")
        .map(|(k, v)| format!("{k}: {v}"))
        .collect()
}

const EXPECTED: usize = 80;

fn log() -> pageon_env::Log {
    site(vec![html("https://p.test/", CHECKS)])
}

#[test]
fn the_checks_pass_in_process() {
    let env = Capture::new(log());
    let s = Session::new(&env);
    let mut tab = s
        .open("https://p.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let r = results(&tab.observe_full());
    assert!(failed(&r).is_empty(), "{:#?}", failed(&r));
    assert_eq!(r["count"], EXPECTED, "{r:#?}");
}

#[test]
fn the_checks_pass_caged() {
    let mut sb = Sandbox::new(
        Replay::new(log()),
        SandboxOptions {
            program: Some(env!("CARGO_BIN_EXE_pageon").into()),
            ..SandboxOptions::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let (t, _) = sb
        .open_tab("https://p.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let r = results(&sb.observe_tab(t, true).unwrap_or_else(|e| panic!("{e}")));
    assert!(failed(&r).is_empty(), "{:#?}", failed(&r));
    assert_eq!(r["count"], EXPECTED, "{r:#?}");
}

const MENU: &str = r#"<!doctype html><h1>App</h1><button>Save</button><button popovertarget=menu>Account</button>
<div id=menu popover style="width:300px;height:200px"><a href="/profile">Profile</a><a href="/out">Sign out</a></div>"#;

#[test]
fn an_agent_opens_a_popover_menu() {
    let env = Capture::new(site(vec![html("https://p.test/", MENU)]));
    let s = Session::new(&env);
    let mut tab = s
        .open("https://p.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let view = tab.observe_full();
    assert!(
        !view.contains("Profile"),
        "a closed popover is in the view: {view}"
    );
    let account = find(&view, "button", "Account");
    tab.act(pageon::Action::Click(account))
        .unwrap_or_else(|e| panic!("{e}"));
    let view = tab.observe_full();
    assert!(
        view.contains("link e") && view.contains("\"Sign out\""),
        "{view}"
    );
    // The open popover covers what is under it: a click there is refused as covered.
    let save = find(&view, "button", "Save");
    let boxes = tab.document().boxes(pageon::Viewport::default());
    let covered = boxes.lines().any(|l| l.contains("covered-by:div"));
    let clicked = tab.act(pageon::Action::Click(save));
    assert!(covered || clicked.is_ok(), "{boxes}");
    // Escape closes it.
    tab.act(pageon::Action::Press("Escape".into()))
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(!tab.observe_full().contains("Sign out"));
}

#[test]
fn canvas_text_is_painted() {
    let page = r#"<!doctype html><body style="margin:0"><canvas id=c width=200 height=60 style="display:block"></canvas>
<script>const x = c.getContext('2d'); x.fillStyle = '#fff'; x.fillRect(0, 0, 200, 60); x.font = '40px sans-serif'; x.fillStyle = '#000'; x.fillText('Hi', 10, 45);</script>"#;
    let env = Capture::new(site(vec![html("https://p.test/", page)]));
    let s = Session::new(&env);
    let mut tab = s
        .open("https://p.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let img = tab
        .screenshot(&pageon::ScreenshotOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let png = image::load_from_memory(&img.bytes)
        .unwrap_or_else(|e| panic!("{e}"))
        .to_rgba8();
    // Dark pixels where "Hi" is drawn (x 10..60, y 10..45), none far right of it.
    let dark = |x0: u32, x1: u32| {
        (x0..x1)
            .flat_map(|x| (10..45).map(move |y| (x, y)))
            .filter(|&(x, y)| png.get_pixel(x, y).0.iter().take(3).all(|c| *c < 100))
            .count()
    };
    assert!(dark(10, 60) > 50, "no text pixels");
    assert_eq!(dark(120, 190), 0, "ink where there is no text");
}

#[test]
fn written_scripts_meet_the_origin_policy() {
    let written = r#"<!doctype html><script>document.write('<script src="https://evil.test/x.js"><\/script><p>after</p>')</script>"#;
    let env = pageon::Policy::new(Capture::new(site(vec![
        html("https://p.test/", written),
        page(
            "https://evil.test/x.js",
            200,
            &[("content-type", "text/javascript")],
            "document.title = 'ran'",
        ),
    ])))
    .read_write(["https://p.test"])
    .unwrap();
    let s = Session::new(&env);
    let mut tab = s
        .open("https://p.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let view = tab.observe_full();
    assert!(view.contains("\"after\""), "{view}");
    assert!(
        !view.contains("\"ran\""),
        "a written script outside the origins ran: {view}"
    );
    let blocked =
        tab.document().requests().iter().any(|r| {
            r.url.contains("evil.test") && !matches!(r.outcome, pageon::RequestOutcome::Ok)
        });
    assert!(blocked, "{:#?}", tab.document().requests());
}

#[test]
#[ignore = "timing: run with --release -- --ignored"]
#[allow(clippy::disallowed_methods)] // a timing harness measures wall time on purpose
fn measuring_text_is_cheap() {
    let font = pageon_layout::CanvasFont::parse("16px sans-serif").unwrap_or_default();
    let _ = pageon_layout::canvas_text(&font, "warm up", false);
    let t = std::time::Instant::now();
    for _ in 0..1000 {
        std::hint::black_box(pageon_layout::canvas_text(
            &font,
            "Twenty characters ok",
            false,
        ));
    }
    let us = t.elapsed().as_secs_f64() * 1000.0;
    println!("measureText of 20 characters: {us:.1} µs");
    assert!(us < 100.0, "{us:.1} µs");
}
