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
