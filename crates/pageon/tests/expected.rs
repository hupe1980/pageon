//! What pages call without asking whether it is there (spec 185): buttons that name a command,
//! pointer capture, documents that scripts write into frames.

mod common;

use common::*;
use pageon::{Action, Budget, Dump, LoadOptions, Session, Tab};
use pageon_env::Exchange;

const TOP: &str = "https://a.test/";
type Page<'s> = Tab<'s, Capture>;

fn session(policy: &str, body: &str, more: Vec<Exchange>) -> Session<Capture> {
    let headers = [
        ("content-type", "text/html"),
        ("content-security-policy", policy),
    ];
    let mut all = vec![page(TOP, 200, &headers, body)];
    all.extend(more);
    Session::new(Capture::new(site(all)))
}

fn plain(body: &str) -> Session<Capture> {
    session("", &format!("{LOG}{body}"), Vec::new())
}

fn open(s: &Session<Capture>) -> Page<'_> {
    s.open(TOP, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"))
}

/// Does `step`, in which `role "name"` stands for its ref.
fn act(tab: &mut Page<'_>, verb: &str, targets: &[(&str, &str)]) -> String {
    let view = tab.observe_full();
    let mut step = verb.to_string();
    for (role, name) in targets {
        step += " ";
        step += &find(&view, role, name);
    }
    let action: Action = step.parse().unwrap_or_else(|e| panic!("{step}: {e}"));
    let out = tab.act(action).unwrap_or_else(|e| panic!("{step}: {e}"));
    out.to_string()
}

fn click(tab: &mut Page<'_>, name: &str) -> String {
    act(tab, "click", &[("button", name)])
}

/// The value of `code` in the page's own scripts.
fn run(tab: &mut Page<'_>, code: &str) -> String {
    let code = serde_json::to_string(code).unwrap_or_default();
    let step = format!(
        "(h => {{ h.dataset.run = {code}; document.dispatchEvent(new Event('run')); return h.dataset.ran; }})(document.documentElement)"
    );
    let out = tab
        .act(Action::Eval(step))
        .unwrap_or_else(|e| panic!("{code}: {e}"));
    out.value.unwrap_or_default().trim_matches('"').to_string()
}

fn js(url: &str, body: &str) -> Exchange {
    page(url, 200, &[("content-type", "text/javascript")], body)
}

const LOG: &str = "<div id=out></div><script nonce=n>
  function log(t) { out.textContent += t + ';'; }
  document.addEventListener('run', () => { const h = document.documentElement; h.dataset.ran = (0, eval)(h.dataset.run); });
  function on(el, ...types) { for (const t of types) el.addEventListener(t, e => log(t + (e.source ? ' ' + e.source.id : ''))); }
</script>";

#[test]
fn a_button_opens_and_closes_a_dialog_without_a_script() {
    let s = plain(
        "<button id=o command=show-modal commandfor=d>Open</button>
         <dialog id=d>Hello <button id=c command=close commandfor=d value=done>Shut</button>
         <button command=request-close commandfor=d>Leave</button></dialog>
         <script>on(d, 'command', 'beforetoggle', 'toggle', 'close', 'cancel');</script>",
    );
    let mut tab = open(&s);
    let view = tab.observe_full();
    assert!(view.contains("\"Open\" collapsed"), "{view}");
    assert!(!view.contains("Hello"), "{view}");
    let out = click(&mut tab, "Open");
    assert!(!out.contains("no effect"), "{out}");
    let view = tab.observe_full();
    assert!(view.contains("Hello"), "{view}");
    // A button that closes what it stands in opens nothing.
    assert!(!view.contains("\"Shut\" expanded"), "{view}");
    assert_eq!(
        text_of(tab.document(), "out"),
        "command o;beforetoggle o;toggle o;"
    );
    click(&mut tab, "Shut");
    assert!(!tab.observe_full().contains("Hello"));
    assert_eq!(
        text_of(tab.document(), "out"),
        "command o;beforetoggle o;toggle o;command c;beforetoggle c;toggle c;close;"
    );
    let v = run(&mut tab, "d.returnValue + ' ' + document.activeElement.id");
    assert_eq!(v, "done o");
    click(&mut tab, "Open");
    run(
        &mut tab,
        "d.addEventListener('cancel', e => e.preventDefault(), {once: true})",
    );
    click(&mut tab, "Leave");
    assert!(tab.observe_full().contains("Hello"), "the page kept it");
    click(&mut tab, "Leave");
    assert!(!tab.observe_full().contains("Hello"));
}

#[test]
fn a_button_opens_a_popover_and_sends_the_commands_of_the_page() {
    let s = plain(
        "<button id=t command=toggle-popover commandfor=m>Menu</button>
         <div id=m popover><a href=/x>First</a></div>
         <button id=p popovertarget=n>Old</button><div id=n popover>Second</div>
         <button id=c command=--spin commandfor=box>Spin</button><div id=box></div>
         <button id=w command=show-modal commandfor=box>Wrong</button>
         <script>box.addEventListener('command', e => log(e.command + ' ' + e.source.id));</script>",
    );
    let mut tab = open(&s);
    let view = tab.observe_full();
    assert!(
        view.contains("\"Menu\" collapsed") && view.contains("\"Old\" collapsed"),
        "{view}"
    );
    click(&mut tab, "Menu");
    let view = tab.observe_full();
    assert!(
        view.contains("\"Menu\" expanded") && view.contains("First"),
        "{view}"
    );
    click(&mut tab, "Menu");
    assert!(!tab.observe_full().contains("First"));
    click(&mut tab, "Spin");
    click(&mut tab, "Wrong");
    assert_eq!(text_of(tab.document(), "out"), "--spin c;");
}

#[test]
fn a_command_button_in_a_form_sends_nothing() {
    let s = plain(
        "<form action=/sent><button id=b command=show-modal commandfor=d>Plain</button>
         <button type=button command=show-modal commandfor=d>Typed</button>
         <button command=show-modal commandfor=d type=submit>Send</button></form>
         <dialog id=d>Hello</dialog><script>log(b.type)</script>",
    );
    let mut tab = open(&s);
    click(&mut tab, "Plain");
    assert!(!tab.observe_full().contains("Hello"));
    click(&mut tab, "Typed");
    assert!(tab.observe_full().contains("Hello"));
    assert_eq!(text_of(tab.document(), "out"), "button;");
    assert_eq!(s.env().urls(), [format!("GET {TOP}")]);
}

#[test]
fn a_dialog_says_what_closes_it() {
    let s = plain(
        "<style>dialog{position:fixed;left:200px;top:200px;width:100px;height:50px;margin:0}</style>
         <button onclick=any.showModal()>Any</button><button onclick=no.showModal()>None</button>
         <button onclick=side.show()>Side</button>
         <dialog id=any closedby=any>Hello <b>any</b></dialog><dialog id=no closedby=none>Hello none</dialog>
         <dialog id=side>Hello side</dialog>
         <script>log([any, no, side].map(d => d.closedBy)); any.showModal(); any.close();
           side.showModal(); log(side.closedBy); side.close();</script>",
    );
    let mut tab = open(&s);
    assert_eq!(
        text_of(tab.document(), "out"),
        "any,none,none;closerequest;"
    );
    let step = |tab: &mut Page<'_>, step: &str| {
        let a: Action = step.parse().unwrap_or_else(|e| panic!("{e}"));
        tab.act(a).unwrap_or_else(|e| panic!("{e}"));
        tab.observe_full().contains("Hello")
    };
    click(&mut tab, "Any");
    assert!(step(&mut tab, "click 210,210"), "a click in it keeps it");
    assert!(!step(&mut tab, "click 600,400"), "one beside it closes it");
    click(&mut tab, "Any");
    assert!(!step(&mut tab, "press Escape"));
    click(&mut tab, "None");
    assert!(step(&mut tab, "click 600,400"));
    assert!(step(&mut tab, "press Escape"));
    run(&mut tab, "no.close()");
    click(&mut tab, "Side");
    assert!(step(&mut tab, "press Escape"), "not a modal one");
}

const SLIDER: &str = "<style>#s{width:200px;height:20px;background:#ccc}#far{margin-top:200px;height:40px}</style>
  <div id=s role=slider tabindex=0 aria-label=Volume aria-valuenow=0></div>
  <div id=far role=button tabindex=0>Far</div>
  <script>
    s.addEventListener('pointerdown', e => { s.setPointerCapture(e.pointerId); log('down ' + s.hasPointerCapture(e.pointerId)); });
    s.addEventListener('pointermove', e => { if (s.hasPointerCapture(e.pointerId)) s.moved = e.target.id + ' ' + (e.clientY > 100); });
    s.addEventListener('pointerup', e => { log('up ' + s.moved); });
    on(s, 'gotpointercapture', 'lostpointercapture', 'click');
    on(far, 'pointermove', 'pointerup', 'mouseup', 'click');
  </script>";

#[test]
fn a_captured_pointer_belongs_to_the_slider_until_the_release() {
    let s = plain(SLIDER);
    let mut tab = open(&s);
    act(&mut tab, "drag", &[("slider", "Volume"), ("button", "Far")]);
    assert_eq!(
        text_of(tab.document(), "out"),
        "down true;gotpointercapture;up s true;lostpointercapture;click;"
    );
    // The next press is free again.
    click(&mut tab, "Far");
    let t = text_of(tab.document(), "out");
    assert!(
        t.ends_with("lostpointercapture;click;pointermove;pointerup;mouseup;click;"),
        "{t}"
    );
    let v = run(
        &mut tab,
        "const r = [];
         for (const f of [() => s.setPointerCapture(7), () => document.createElement('p').setPointerCapture(1)])
           try { f() } catch (e) { r.push(e.name) }
         s.setPointerCapture(1); r.push(s.hasPointerCapture(1)); r.join()",
    );
    assert_eq!(v, "NotFoundError,InvalidStateError,false");
}

#[test]
fn a_press_that_moves_clicks_where_it_began_and_ended() {
    let s = plain(
        "<button id=a>One</button><p id=q><button id=b>Two</button> <button id=c>Three</button></p>
         <script>document.addEventListener('click', e => log(e.target.id || e.target.localName));</script>",
    );
    let mut tab = open(&s);
    let (one, two, three) = (("button", "One"), ("button", "Two"), ("button", "Three"));
    act(&mut tab, "drag", &[one, one]);
    act(&mut tab, "drag", &[two, three]);
    assert_eq!(text_of(tab.document(), "out"), "a;q;");
}

#[test]
fn a_page_writes_a_document_into_a_frame() {
    let body = format!(
        "{LOG}<iframe id=f></iframe><script>
          f.onload = () => log('frame ' + f.contentDocument.readyState);
          const d = f.contentDocument;
          log(d.open() === d);
          d.write('<!doctype html><title>Inner</title><body onload=\"parent.log(\\'body\\')\"><p id=a>Wri');
          log(d.getElementById('a').textContent);
          d.write('tten</p><script>parent.log(\"one \" + document.currentScript.localName)<\\/script>');
          d.write('<script src=/late.js><\\/script><script>parent.log(\"three \" + window.late)<\\/script><p>End</p>');
          d.close();
          log('after ' + d.URL + ' ' + d.readyState);
        </script>"
    );
    let s = session(
        "",
        &body,
        vec![js(
            "https://a.test/late.js",
            "late = 5; parent.log('two'); document.write('<b id=w>By the script</b><i>again</i>');",
        )],
    );
    let mut tab = open(&s);
    assert_eq!(
        text_of(tab.document(), "out"),
        "frame complete;true;Wri;one script;after https://a.test/ loading;two;three 5;body;frame complete;"
            .trim_start_matches("frame complete;")
    );
    let view = tab.observe_full();
    for t in ["Written", "By the script", "End"] {
        assert!(view.contains(t), "{t}: {view}");
    }
    let text = run(
        &mut tab,
        "f.contentDocument.body.textContent.replace(/<.*?>/g, '').includes('By the scriptagain') + f.contentDocument.title",
    );
    assert_eq!(text, "trueInner");
}

#[test]
fn a_page_replaces_itself_when_it_writes_after_its_load() {
    let s =
        plain("<button onclick=\"document.write('<h1>New</h1>'); document.close()\">Go</button>");
    let mut tab = open(&s);
    click(&mut tab, "Go");
    let text = tab.view(Dump::Text, Budget::o200k(1000));
    assert_eq!(text.trim(), "New");
}

#[test]
fn a_script_that_loads_late_does_not_replace_the_page() {
    let body = format!(
        "{LOG}<p>Kept</p><script>addEventListener('load', () => {{
           const s = document.createElement('script'); s.src = '/ad.js'; s.onload = () => log('ran'); document.head.append(s); }});</script>"
    );
    let ad = js("https://a.test/ad.js", "document.write('<h1>Advert</h1>');");
    let s = session("", &body, vec![ad]);
    let mut tab = open(&s);
    let view = tab.observe_full();
    assert!(view.contains("Kept") && !view.contains("Advert"), "{view}");
    assert_eq!(text_of(tab.document(), "out"), "ran;");
}

#[test]
fn a_written_script_passes_the_policy_of_the_page() {
    let write = "<iframe id=f></iframe><script nonce=n>
        const d = f.contentDocument;
        d.write('<script>parent.log(\"bare\")<\\/script><script nonce=n>parent.log(\"named\")<\\/script>');
        d.write('<script src=/x.js><\\/script>');
        d.close(); log('written');
      </script>";
    for policy in [
        "script-src 'nonce-n'",
        "script-src 'nonce-n' 'strict-dynamic'",
    ] {
        let x = js("https://a.test/x.js", "parent.log('loaded')");
        let s = session(policy, &format!("{LOG}{write}"), vec![x]);
        let mut tab = open(&s);
        tab.observe();
        assert_eq!(text_of(tab.document(), "out"), "named;written;", "{policy}");
    }
}

#[test]
fn writing_without_end_ends() {
    let s = plain(
        "<p>Rest</p><iframe id=f></iframe><script>let n = 0;
           const again = () => { n++; const d = f.contentDocument; d.open(); d.write('<p>Round</p>'); d.close(); };
           f.onload = again;</script>
         <iframe id=g></iframe><script>const big = 'x'.repeat(1 << 20); let m = 0;
           while (m++ < 40) g.contentDocument.write(big);</script>",
    );
    let mut tab = open(&s);
    let view = tab.observe_full();
    assert!(view.contains("Rest") && view.contains("Round"), "{view}");
    let v = run(
        &mut tab,
        "(n <= 65) + ' ' + (g.contentDocument.body.textContent.length <= 1 << 24)",
    );
    assert_eq!(v, "true true");
}

#[test]
fn small_members_are_there() {
    let s = plain(
        "<div id=h part='a b'></div><img id=i src=/p.png><video id=v><source src=/m.mp4></video>",
    );
    let mut tab = open(&s);
    for (code, want) in [
        (
            "h.part.add('c'); h.getAttribute('part') + h.part.length",
            "a b c3",
        ),
        (
            "h.setHTMLUnsafe('<p><template shadowrootmode=open shadowrootserializable><b>in</b></template>x</p>'); h.innerHTML + h.firstChild.shadowRoot.innerHTML",
            "<p>x</p><b>in</b>",
        ),
        ("h.getHTML()", "<p>x</p>"),
        (
            "h.getHTML({serializableShadowRoots: true})",
            "<p><template shadowrootmode=\"open\" shadowrootserializable=\"\"><b>in</b></template>x</p>",
        ),
        (
            "h.firstChild.getHTML({shadowRoots: [h.firstChild.shadowRoot]})",
            "<template shadowrootmode=\"open\" shadowrootserializable=\"\"><b>in</b></template>x",
        ),
        (
            "const t = '<p><template shadowrootmode=open>s</template></p>'; Document.parseHTMLUnsafe(t).body.firstChild.shadowRoot.innerHTML + new DOMParser().parseFromString(t, 'text/html').querySelectorAll('template').length",
            "s1",
        ),
        (
            "i.currentSrc + ' ' + v.currentSrc",
            "https://a.test/p.png https://a.test/m.mp4",
        ),
        (
            "[navigator.maxTouchPoints, crossOriginIsolated, stop()].join()",
            "0,false,",
        ),
        (
            "const r = []; onbeforeprint = () => r.push('b'); onafterprint = () => r.push('a'); print(); r.join()",
            "b,a",
        ),
        (
            "const c = new CompositionEvent('compositionend', {data: 'é'}); c.data + (c instanceof UIEvent)",
            "étrue",
        ),
        (
            "const e = new StorageEvent('storage', {key: 'k', newValue: '1', storageArea: localStorage}); [e.key, e.oldValue === null, e.newValue, e.storageArea === localStorage].join()",
            "k,true,1,true",
        ),
        (
            "const e = new CommandEvent('command', {command: '--x', source: h}); e.command + e.source.id",
            "--xh",
        ),
    ] {
        let got = run(&mut tab, code).replace("\\\"", "\"");
        assert_eq!(got, want, "{code}");
    }
}

#[test]
fn an_editor_in_an_empty_frame_is_seen_and_typed_into() {
    let s = plain(
        "<iframe id=f title=Editor></iframe><script>const b = f.contentDocument.body;
           b.contentEditable = true; b.setAttribute('aria-label', 'Message'); b.innerHTML = '<p>Hi</p>';</script>",
    );
    let mut tab = open(&s);
    let view = tab.observe_full();
    let field = find(&view, "textbox", "Message");
    let step: Action = format!("type {field} There")
        .parse()
        .unwrap_or_else(|e| panic!("{e}"));
    tab.act(step).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(run(&mut tab, "f.contentDocument.body.textContent"), "There");
}
