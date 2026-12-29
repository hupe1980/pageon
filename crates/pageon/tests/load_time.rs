//! What pages need as they load: the focus where they ask for it, data they unpack, and the
//! files they see arrive.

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

fn focused(d: &pageon::Document) -> Option<String> {
    let id = d.focused()?;
    d.dom().get(id)?.attr("id").map(str::to_owned)
}

const LOG: &str = "<p id=out></p><script>\
    addEventListener('focusin', e => { document.getElementById('out').textContent += e.target.id + ' '; });</script>";

#[test]
fn a_page_puts_the_focus_where_it_asks() {
    for (page, want) in [
        // With and without scripts.
        (format!("{LOG}<input id=a><input id=b autofocus><input id=c autofocus>"), Some("b")),
        ("<input id=a><input id=b autofocus><input id=c autofocus>".into(), Some("b")),
        // One that cannot take it.
        (format!("{LOG}<input id=a autofocus disabled><div hidden><input id=b autofocus></div><p autofocus><input id=c autofocus>"), Some("c")),
        ("<input id=a autofocus disabled><dialog><input id=b autofocus></dialog><p autofocus><input id=c autofocus>".into(), Some("c")),
        // The focus is somewhere already.
        (format!("{LOG}<input id=a><input id=b autofocus><script>document.getElementById('a').focus()</script>"), Some("a")),
        (LOG.to_string(), None),
    ] {
        let s = Session::new(Replay::new(site(vec![html(TOP, &page)])));
        let tab = go(&s, TOP);
        assert_eq!(focused(tab.document()).as_deref(), want, "{page}");
        if page.starts_with(LOG) {
            let heard = want.map(|w| format!("{w} ")).unwrap_or_default();
            assert_eq!(text_of(tab.document(), "out").trim(), heard.trim(), "{page}");
        }
    }
}

#[test]
fn the_agent_sees_the_focus_and_types_there() {
    for script in ["", "<script>1</script>"] {
        let page = format!("{script}<input aria-label=Name><input aria-label=Search autofocus>");
        let s = Session::new(Replay::new(site(vec![html(TOP, &page)])));
        let mut tab = go(&s, TOP);
        let view = tab.observe_full();
        let line = |name: &str| {
            let l = view.lines().find(|l| l.contains(name));
            l.unwrap_or_else(|| panic!("{view}")).to_string()
        };
        assert!(line("Search").contains("focused"), "{view}");
        assert!(!line("Name").contains("focused"), "{view}");
        act(&mut tab, "press h i");
        act(&mut tab, "type \"!\"");
        let view = tab.observe_full();
        let l = view.lines().find(|l| l.contains("Search"));
        assert!(l.is_some_and(|l| l.contains("hi!")), "{view}");
    }
}

#[test]
fn an_address_that_names_an_element_keeps_the_focus_away() {
    for script in ["", "<script>1</script>"] {
        let page = format!("{script}<input id=a autofocus><h2 id=part>Part</h2>");
        for (url, want) in [
            ("https://a.test/#part", None),
            ("https://a.test/#none", Some("a")),
        ] {
            let s = Session::new(Replay::new(site(vec![html(url, &page)])));
            let tab = go(&s, url);
            assert_eq!(focused(tab.document()).as_deref(), want, "{url} {script}");
        }
    }
}

#[test]
fn an_element_that_comes_later_gets_the_focus_once() {
    let page = format!(
        "{LOG}<button onclick=\"const i = document.createElement('input'); i.id = 'n' + (window.n = (window.n ?? 0) + 1);\
         i.autofocus = true; document.body.append(i); this.blur()\">Add</button>\
         <script>setTimeout(() => {{ const i = document.createElement('input'); i.id = 'late'; i.autofocus = true;\
         document.body.append(i); }}, 500)</script>"
    );
    let s = Session::new(Replay::new(site(vec![html(TOP, &page)])));
    let mut tab = go(&s, TOP);
    assert_eq!(focused(tab.document()).as_deref(), Some("late"));
    // What the agent types goes there.
    act(&mut tab, "press a");
    let add = find(&tab.observe_full(), "button", "Add");
    act(&mut tab, &format!("click {add}"));
    assert_ne!(focused(tab.document()).as_deref(), Some("n1"));
}

#[test]
fn a_frame_of_another_site_does_not_take_the_focus() {
    let inner = "<script>1</script><input id=theirs autofocus>";
    for frame in [
        "<iframe src=https://b.test/></iframe>",
        "<iframe sandbox src=/own></iframe>",
        "<iframe sandbox=allow-scripts src=/own></iframe>",
    ] {
        let page = format!(
            "<script>setTimeout(() => {{ const i = document.createElement('input'); i.id = 'mine'; i.autofocus = true;\
             document.body.append(i); }}, 1000)</script>{frame}"
        );
        let s = Session::new(Replay::new(site(vec![
            html(TOP, &page),
            html("https://b.test/", inner),
            html("https://a.test/own", inner),
        ])));
        let tab = go(&s, TOP);
        let theirs = tab.document().frames()[0]
            .document()
            .unwrap_or_else(|| panic!("no frame"));
        assert_eq!(focused(theirs), None, "{frame}");
        assert_eq!(focused(tab.document()).as_deref(), Some("mine"), "{frame}");
    }
}

const CODE: &str = "const code = async (stream, data) => {\
        const w = stream.writable.getWriter(); w.write(data).catch(() => {}); w.close().catch(() => {});\
        return new Uint8Array(await new Response(stream.readable).arrayBuffer()); };\
    const out = document.getElementById('out');";

#[test]
fn a_page_packs_and_unpacks_its_data() {
    let page = format!(
        "<p id=out></p><script type=module>{CODE}\
         const text = 'Prices of today. '.repeat(500), said = [];\
         for (const f of ['gzip', 'deflate', 'deflate-raw', 'brotli']) {{\
           const small = await code(new CompressionStream(f), new TextEncoder().encode(text));\
           const back = new TextDecoder().decode(await code(new DecompressionStream(f), small));\
           const why = await code(new DecompressionStream(f), small.slice(0, -1)).then(() => 'none', e => e.name);\
           said.push([f, small.length < 200, back === text, why].join());\
         }}\
         try {{ new DecompressionStream('zip') }} catch (e) {{ said.push(e.name) }}\
         const gz = Uint8Array.from(atob('H4sIAAAAAAAAE/NIzcnJVyjPL8pJAQBSntaLCwAAAA=='), c => c.charCodeAt(0));\
         said.push(await new Response(new Blob([gz]).stream().pipeThrough(new DecompressionStream('gzip'))).text());\
         out.textContent = said.join(' ')</script>"
    );
    let s = Session::new(Replay::new(site(vec![html(TOP, &page)])));
    let tab = go(&s, TOP);
    assert_eq!(
        text_of(tab.document(), "out"),
        "gzip,true,true,TypeError deflate,true,true,TypeError deflate-raw,true,true,TypeError \
         brotli,true,true,TypeError TypeError Hello world"
    );
}

#[test]
fn what_a_page_unpacks_is_bounded() {
    let page = format!(
        "<h1>Still here</h1><p id=out></p><script type=module>{CODE}\
         const small = await code(new CompressionStream('gzip'), new Uint8Array(64 << 20));\
         const kept = [];\
         try {{ for (;;) kept.push(await code(new DecompressionStream('gzip'), small)); }}\
         catch (e) {{ out.textContent = kept.length + ' ' + e.message; }}</script>"
    );
    let s = Session::new(Replay::new(site(vec![
        html(TOP, &page),
        html(
            "https://b.test/",
            "<script>document.write('<h1>Other</h1>')</script>",
        ),
    ])));
    let mut tab = go(&s, TOP);
    let said = text_of(tab.document(), "out");
    assert!(said.contains("more than 512 MiB"), "{said}");
    assert!(tab.observe_full().contains("Still here"));
    let mut other = go(&s, "https://b.test/");
    assert!(other.observe_full().contains("Other"));
}

#[test]
fn a_page_knows_which_of_its_frames_has_the_focus() {
    let page = "<p id=out></p><button onclick=\"document.getElementById('out').textContent = document.activeElement.id\"\
        onmousedown=\"event.preventDefault()\" id=tell>Tell</button><iframe id=f1 src=/own></iframe><iframe id=f2 src=https://b.test/></iframe>";
    let inner = "<script>1</script><input aria-label=Inner>";
    let s = Session::new(Replay::new(site(vec![
        html(TOP, page),
        html("https://a.test/own", inner),
        html("https://b.test/", inner),
    ])));
    let mut tab = go(&s, TOP);
    let view = tab.observe_full();
    let fields: Vec<String> = view
        .lines()
        .filter(|l| l.contains("Inner"))
        .map(|l| find(l, "textbox", "Inner"))
        .collect();
    assert_eq!(fields.len(), 2, "{view}");
    for (field, frame) in fields.iter().zip(["f1", "f2"]) {
        act(&mut tab, &format!("click {field}"));
        let tell = find(&tab.observe_full(), "button", "Tell");
        act(&mut tab, &format!("click {tell}"));
        assert_eq!(text_of(tab.document(), "out"), frame);
    }
}

/// Animation frames and rendering updates share one clock, whatever the time of day is.
#[test]
fn an_animation_frame_comes_after_the_rendering_update() {
    let page = "<p id=out></p><input id=a autofocus><script>\
        const out = document.getElementById('out'), said = [];\
        new IntersectionObserver(() => said.push('seen')).observe(out);\
        addEventListener('load', () => setTimeout(() => {\
          const i = document.createElement('p'); document.body.append(i);\
          new IntersectionObserver(() => said.push('new')).observe(i);\
          requestAnimationFrame(() => { said.push('frame ' + document.activeElement.id); out.textContent = said.join(); });\
        }, 3));</script>";
    for start in 0..50 {
        let mut log = site(vec![html(TOP, page)]);
        log.clock.iter_mut().for_each(|t| *t += start * 7);
        let s = Session::new(Replay::new(log));
        let tab = go(&s, TOP);
        assert_eq!(
            text_of(tab.document(), "out"),
            "seen,new,frame a",
            "{start}"
        );
    }
}
