//! Platform 5, from qq.com: media elements without a media pipeline answer as a browser without
//! the codec does, and `document.domain` accepts a valid value as an origin-keyed page does.

mod common;

use common::*;
use pageon::{LoadOptions, Replay, Session};

const CHECKS: &str = r##"<!doctype html><title>checks</title>
<video id=v muted src="/clip.mp4"></video><audio id=a></audio>
<pre id=out>running</pre>
<script>
const results = {};
const ok = (name, cond, detail) => { results[name] = cond ? true : String(detail); };
const v = document.getElementById('v'), a = document.getElementById('a');
ok('canPlayType', v.canPlayType('video/mp4') === '' && document.createElement('audio').canPlayType('audio/mpeg') === '', v.canPlayType);
ok('idle', v.paused && !v.ended && v.readyState === 0 && Number.isNaN(v.duration), v.readyState);
ok('networkState', v.networkState === v.NETWORK_NO_SOURCE && a.networkState === a.NETWORK_EMPTY, v.networkState + '/' + a.networkState);
ok('muted', v.muted && !a.muted, v.muted);
a.muted = true; a.volume = 0.5; a.currentTime = 3;
ok('set', a.muted && a.volume === 0.5 && a.currentTime === 3, a.volume + '/' + a.currentTime);
let range = '';
try { a.volume = 2; } catch (e) { range = e.name; }
ok('volume range', range === 'IndexSizeError' && a.volume === 0.5, range);
a.pause(); a.load();
ok('pause', a.paused, a.paused);
let domain = '';
document.domain = 'p.test';
try { document.domain = 'other.test'; } catch (e) { domain = e.name; }
let suffix = '';
try { document.domain = 'test'; } catch (e) { suffix = e.name; }
ok('document.domain', domain === 'SecurityError' && suffix === 'SecurityError' && document.domain === 'p.test', domain + '/' + suffix);
v.play().then(() => { ok('play', false, 'resolved'); }, (e) => { ok('play', e.name === 'NotSupportedError', e.name); })
  .then(() => { document.getElementById('out').textContent = JSON.stringify(results); });
</script>"##;

#[test]
fn media_and_document_domain_answer_as_chrome_without_codecs() {
    let env = Replay::new(site(vec![html("https://p.test/", CHECKS)]));
    let s = Session::new(&env);
    let tab = s
        .open("https://p.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let out = text_of(tab.document(), "out");
    let results: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"));
    let failed: Vec<_> = results.iter().filter(|(_, v)| **v != true).collect();
    assert!(failed.is_empty(), "{failed:?}");
    assert_eq!(results.len(), 9, "{results:?}");
    let errors = tab.view(
        pageon::Dump::Errors,
        pageon::Viewport::default(),
        pageon::Budget::o200k(4000),
    );
    assert!(!errors.contains("exception"), "{errors}");
}

/// With Maglev as the top tier (no TurboFan), hot code still tiers up and computes the same,
/// and WebAssembly still compiles and runs.
#[test]
fn hot_scripts_and_wasm_run_without_the_top_tier() {
    const PAGE: &str = r##"<!doctype html><title>t</title><pre id=out>running</pre><script>
function sieve(n){const a=new Uint8Array(n+1);let c=0;for(let i=2;i<=n;i++){if(!a[i]){c++;for(let j=i*2;j<=n;j+=i)a[j]=1}}return c}
let primes = 0; for (let k = 0; k < 20; k++) primes = sieve(200000);
// (module (func (export "add") (param i32 i32) (result i32) local.get 0 local.get 1 i32.add))
const bytes = new Uint8Array([0,97,115,109,1,0,0,0,1,7,1,96,2,127,127,1,127,3,2,1,0,7,7,1,3,97,100,100,0,0,10,9,1,7,0,32,0,32,1,106,11]);
const add = new WebAssembly.Instance(new WebAssembly.Module(bytes)).exports.add;
let sum = 0; for (let i = 0; i < 100000; i++) sum = add(sum, 1);
document.getElementById('out').textContent = primes + ' ' + sum;
</script>"##;
    let env = Replay::new(site(vec![html("https://p.test/", PAGE)]));
    let s = Session::new(&env);
    let tab = s
        .open("https://p.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(text_of(tab.document(), "out"), "17984 100000");
}

#[test]
fn wasm_compiles_from_a_response() {
    const PAGE: &str = r##"<!doctype html><pre id=out>running</pre><script>
const why = async (p) => { try { await p; return 'none'; } catch (e) { return e.constructor.name + ': ' + e.message.split(': ')[1]; } };
(async () => {
  const { instance, module } = await WebAssembly.instantiateStreaming(fetch('/add.wasm'));
  const compiled = await WebAssembly.compileStreaming(fetch('/add.wasm'));
  document.getElementById('out').textContent = JSON.stringify([instance.exports.add(2, 3), module instanceof WebAssembly.Module,
    WebAssembly.Module.exports(compiled)[0].name, await why(WebAssembly.compileStreaming(fetch('/text'))),
    await why(WebAssembly.compileStreaming(fetch('/none'))), await why(WebAssembly.compileStreaming(1))]);
})();
</script>"##;
    const ADD: &[u8] = &[
        0, 97, 115, 109, 1, 0, 0, 0, 1, 7, 1, 96, 2, 127, 127, 1, 127, 3, 2, 1, 0, 7, 7, 1, 3, 97,
        100, 100, 0, 0, 10, 9, 1, 7, 0, 32, 0, 32, 1, 106, 11,
    ];
    let wasm = || bytes("https://p.test/add.wasm", "application/wasm", ADD);
    let env = Replay::new(site(vec![
        html("https://p.test/", PAGE),
        wasm(),
        wasm(),
        page(
            "https://p.test/text",
            200,
            &[("content-type", "text/plain")],
            "x",
        ),
        page(
            "https://p.test/none",
            404,
            &[("content-type", "application/wasm")],
            "",
        ),
    ]));
    let s = Session::new(&env);
    let tab = s
        .open("https://p.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(
        text_of(tab.document(), "out"),
        "[5,true,\"add\",\"TypeError: Incorrect response MIME type. Expected 'application/wasm'.\",\
         \"TypeError: HTTP status code is not ok\",\
         \"TypeError: An argument must be provided, which must be a Response or Promise<Response> object\"]"
    );
}
