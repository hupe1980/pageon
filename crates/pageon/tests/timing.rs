//! Navigation Timing on the page's clock, and the Geometry Interfaces.

mod common;

use common::*;
use pageon::{Dump, LoadOptions, Replay};

fn run(script: &str) -> String {
    let page = format!(
        "<!doctype html><title>t</title><div id=t style='transform: translate(30px, 40px) scale(2)'>x</div>
         <pre id=out></pre><script>
         const out = [];
         const ok = (name, cond, detail) => {{ if (!cond) out.push(name + ': ' + detail); }};
         const show = () => {{ document.getElementById('out').textContent = out.length ? out.join(' | ') : 'all pass'; }};
         {script}</script>"
    );
    let log = site(vec![html("https://t.test/a?b=1", &page)]);
    let doc = pageon::load(
        "https://t.test/a?b=1",
        &Replay::new(log),
        LoadOptions::default(),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    format!("{}\n{}", doc.dump(Dump::Text), doc.dump(Dump::Errors))
}

#[test]
fn navigation_timing_agrees_with_the_page_clock() {
    let out = run(r#"
      const t = performance.timing;
      const [n] = performance.getEntriesByType('navigation');
      ok('early', t.loadEventEnd === 0 && t.domInteractive === 0 && n.duration === 0, t.loadEventEnd);
      ok('same', performance.timing === t && performance.getEntriesByType('navigation')[0] === n, 'new objects');
      const seen = [];
      new PerformanceObserver((l) => seen.push(...l.getEntries())).observe({ type: 'navigation', buffered: true });
      let dcl, load;
      document.addEventListener('DOMContentLoaded', () => { dcl = performance.now(); });
      addEventListener('load', () => {
        load = performance.now();
        ok('running', t.loadEventStart > 0 && t.loadEventEnd === 0, t.loadEventEnd);
        setTimeout(() => {
          const o = performance.timeOrigin;
          ok('start', t.navigationStart === Math.floor(o) && t.fetchStart === t.navigationStart && t.navigationStart <= t.responseEnd && t.responseEnd <= t.domInteractive, JSON.stringify(t));
          ok('order', o <= t.domInteractive && t.domInteractive <= t.domContentLoadedEventStart && t.domContentLoadedEventEnd <= t.domComplete && t.domComplete <= t.loadEventStart && t.loadEventStart <= t.loadEventEnd && t.loadEventEnd <= Date.now(), JSON.stringify(t));
          const near = (a, b) => Math.abs(a - b) <= 0.1;
          ok('events', near(n.domContentLoadedEventStart, dcl) && near(n.loadEventStart, load) && n.loadEventEnd >= load, JSON.stringify(n));
          ok('entry', n instanceof PerformanceNavigationTiming && n instanceof PerformanceResourceTiming && n.name === location.href && n.type === 'navigate' && n.duration === n.loadEventEnd && n.duration > 0, JSON.stringify(n));
          ok('absent', t.redirectStart === 0 && t.unloadEventEnd === 0 && t.secureConnectionStart === t.navigationStart, JSON.stringify(t));
          ok('observer', seen.length === 1 && seen[0] === n, seen.length);
          ok('lists', performance.getEntries()[0] === n && performance.getEntriesByName(location.href)[0] === n, 'missing');
          ok('json', JSON.parse(JSON.stringify(n)).loadEventEnd === n.loadEventEnd && performance.toString() === '[object Performance]', JSON.stringify(n));
          ok('legacy', performance.navigation.type === performance.navigation.TYPE_NAVIGATE && performance.navigation.redirectCount === 0, performance.navigation.type);
          ok('measure', performance.measure('m', 'navigationStart', 'loadEventEnd').duration === n.loadEventEnd, 'other');
          ok('types', PerformanceObserver.supportedEntryTypes.includes('navigation'), PerformanceObserver.supportedEntryTypes);
          show();
        }, 5);
      });"#);
    assert!(
        out.contains("all pass") && out.contains("no script errors"),
        "{out}"
    );
}

#[test]
fn matrices_points_and_quads() {
    let out = run(r#"
      const style = new DOMMatrix(getComputedStyle(document.getElementById('t')).transform);
      ok('computed', style.m41 === 30 && style.f === 40 && style.a === 2 && style.is2D, style);
      const near = (a, b) => Math.abs(a - b) < 1e-9;
      const is = (name, m, want) => ok(name, m.toFloat64Array().every((v, i) => near(v, want.toFloat64Array()[i])), m);
      is('list', new DOMMatrix('translate(10px, 1in) rotate(90deg)'), new DOMMatrix([0, 1, -1, 0, 10, 96]));
      is('inverse', style.multiply(style.inverse()), new DOMMatrix());
      is('chain', new DOMMatrix().translate(5, 6).scale(2, 3), new DOMMatrix([2, 0, 0, 3, 5, 6]));
      is('axis', new DOMMatrix().rotate(0, 0, 30), new DOMMatrix().rotateAxisAngle(0, 0, 1, 30));
      is('x', new DOMMatrix('rotateX(30deg)'), new DOMMatrix().rotateAxisAngle(1, 0, 0, 30));
      const p = new DOMPoint(1, 0).matrixTransform({ a: 0, b: 1, c: -1, d: 0, e: 10, f: 5 });
      ok('point', p.x === 10 && p.y === 6 && p instanceof DOMPointReadOnly, JSON.stringify(p));
      const m = new DOMMatrix(); m.m33 = 2;
      ok('3d', !m.is2D && String(m).startsWith('matrix3d(') && !m.isIdentity, m);
      ok('text', String(new DOMMatrix([1, 2, 3, 4, 5, 6])) === 'matrix(1, 2, 3, 4, 5, 6)', new DOMMatrix([1, 2, 3, 4, 5, 6]));
      ok('singular', Number.isNaN(new DOMMatrix([0, 0, 0, 0, 0, 0]).inverse().a), 'finite');
      ok('quad', DOMQuad.fromRect({ x: 1, y: 2, width: 3, height: 4 }).getBounds().right === 4, 'wrong');
      ok('alias', WebKitCSSMatrix === DOMMatrix && Object.prototype.toString.call(m) === '[object DOMMatrix]', String(WebKitCSSMatrix));
      for (const [what, f, name] of [
        ['percent', () => new DOMMatrix('translate(10%)'), 'SyntaxError'],
        ['unknown', () => new DOMMatrix('turn(1)'), 'SyntaxError'],
        ['length', () => new DOMMatrix([1, 2, 3]), 'TypeError'],
        ['conflict', () => DOMMatrix.fromMatrix({ a: 1, m11: 2 }), 'TypeError'],
      ]) {
        try { f(); ok(what, false, 'no error'); } catch (e) { ok(what, e.name === name, e.name); }
      }
      show();"#);
    assert!(
        out.contains("all pass") && out.contains("no script errors"),
        "{out}"
    );
}
