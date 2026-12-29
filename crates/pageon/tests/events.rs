//! Clicks, events and files as pages make them: what a script's click does, what a form sends
//! after its page had a say, and files that a page made.

mod common;

use common::*;
use pageon::{LoadOptions, Policy, Popup, Session, Tab};
use pageon_env::{Env, Exchange, Replay};

const TOP: &str = "https://a.test/";

fn open<'s, E: Env>(s: &'s Session<E>) -> Tab<'s, E> {
    s.open(TOP, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"))
}

fn click<E: Env>(tab: &mut Tab<'_, E>, role: &str, name: &str) -> pageon::Outcome {
    let r = find(&tab.observe_full(), role, name);
    let action = format!("click {r}").parse();
    tab.act(action.unwrap_or_else(|e| panic!("{e}")))
        .unwrap_or_else(|e| panic!("{e}"))
}

/// What the page wrote into `#out` once its scripts ran.
fn out(body: &str) -> String {
    let s = Session::new(Replay::new(site(vec![html(TOP, body)])));
    let tab = open(&s);
    let errors: Vec<_> = tab
        .document()
        .errors()
        .iter()
        .map(|e| e.message.clone())
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
    text_of(tab.document(), "out")
}

/// The files an action brought: name, type, content.
fn files(o: &pageon::Outcome) -> Vec<(String, String, String)> {
    o.downloads
        .iter()
        .map(|d| {
            let text = String::from_utf8_lossy(&d.bytes).into_owned();
            (d.filename.clone(), d.content_type.clone(), text)
        })
        .collect()
}

fn file(name: &str, content_type: &str, text: &str) -> (String, String, String) {
    (name.into(), content_type.into(), text.into())
}

/// A script's click acts like a person's: once, on the control around what was clicked, and
/// taken back when a listener cancels it (`#c2`).
#[test]
fn a_dispatched_click_acts() {
    let page = "<input type=checkbox id=c><input type=checkbox id=c2>\
        <input type=radio name=r id=r1 checked><input type=radio name=r id=r2>\
        <label for=c3><b id=in>Name</b></label><input type=checkbox id=c3>\
        <details id=d><summary id=s><i id=si>More</i></summary>Text</details>\
        <form id=f onsubmit='sent++; return false'><button id=b><u id=bi>Go</u></button></form>\
        <p id=out></p><script>\
        let sent = 0, seen = [];\
        const $ = id => document.getElementById(id);\
        const go = id => $(id).dispatchEvent(new MouseEvent('click', {bubbles: true, cancelable: true, view: window}));\
        $('c').addEventListener('click', () => seen.push($('c').checked));\
        $('c2').addEventListener('click', e => { seen.push($('c2').checked); e.preventDefault(); });\
        const said = ['c', 'c2', 'r2', 'in', 'si', 'bi'].map(go);\
        $('c').dispatchEvent(new Event('click', {bubbles: true}));\
        $('out').textContent = JSON.stringify([said, seen, $('c').checked, $('c2').checked, $('r1').checked, \
        $('r2').checked, $('c3').checked, $('d').open, sent]);</script>";
    assert_eq!(
        out(page),
        "[[true,false,true,true,true,true],[true,true,true],true,false,false,true,true,true,1]"
    );
}

#[test]
fn clicks_and_submissions_that_lead_to_each_other_end() {
    let page = "<label id=l1 for=l2>One</label><button id=l2 onclick='n++; one.click()'>B</button>\
        <label id=l3><select id=s><option>x</select><input type=checkbox id=c></label>\
        <form id=f><input name=a value=1></form><p id=out></p><script>\
        let n = 0, m = 0; const one = document.getElementById('l1');\
        const f = document.getElementById('f');\
        f.addEventListener('formdata', () => { if (m++ < 5) { \
        try { new FormData(f); } catch (e) { out.dataset.e = e.name; } } });\
        const out = document.getElementById('out');\
        document.getElementById('c').click();\
        new FormData(f);\
        f.addEventListener('submit', e => { e.preventDefault(); });\
        f.requestSubmit();\
        out.textContent = [m, out.dataset.e, document.getElementById('c').checked].join();\
        </script>";
    assert_eq!(out(page), "1,InvalidStateError,true");
    // A form that is sent again while it lists its entries.
    let page = "<form id=f action=/go><input name=a value=1></form><p id=out></p><script>\
        let n = 0; const f = document.getElementById('f');\
        f.addEventListener('formdata', () => { n++; f.requestSubmit(); f.submit(); });\
        f.addEventListener('submit', () => { document.getElementById('out').textContent += 's'; });\
        try { new FormData(f); } catch {}\
        document.getElementById('out').textContent += n;</script>";
    let s = Session::new(Replay::new(site(vec![html(TOP, page)])));
    let tab = open(&s);
    assert_eq!(text_of(tab.document(), "out"), "s1");
    // Two labels, each inside what the other names.
    let page = "<label id=a for=b><span>A</span></label><label id=b for=a>B</label>\
        <p id=out></p><script>document.getElementById('a').click();\
        document.getElementById('b').dispatchEvent(new MouseEvent('click', {bubbles: true}));\
        document.getElementById('out').textContent = 'alive'</script>";
    assert_eq!(out(page), "alive");
}

#[test]
fn events_are_made_the_old_ways_too() {
    let page = "<div id=h></div><p id=out></p><script>\
        const r = [];\
        r.push(new MouseEvent('click', {view: window}).view === window, new UIEvent('x').view);\
        try { new UIEvent('x', {view: 7}); r.push('taken') } catch (e) { r.push(e.name) }\
        const m = document.createEvent('MouseEvents');\
        m.initMouseEvent('click', true, true, window, 1, 2, 3, 4, 5, true, false, false, false, 0, null);\
        r.push(m.type, m.view === window, m.clientX, m.ctrlKey);\
        const u = document.createEvent('UIEvent'); u.initUIEvent('y', true, false, null, 3);\
        r.push(u.type, u.view, u.detail);\
        const k = document.createEvent('KeyboardEvent'); k.initKeyboardEvent('keydown', true, true, window, 'a');\
        r.push(k.type, k.key);\
        const root = document.getElementById('h').attachShadow({mode: 'open'}); root.innerHTML = '<b></b>';\
        const b = root.firstChild; b.addEventListener('z', () => r.push(typeof window.event));\
        b.dispatchEvent(new Event('z', {composed: true}));\
        document.getElementById('out').textContent = JSON.stringify(r);</script>";
    assert_eq!(
        out(page),
        "[true,null,\"TypeError\",\"click\",true,4,true,\"y\",null,3,\"keydown\",\"a\",\"undefined\"]"
    );
}

#[test]
fn a_page_adds_to_what_its_form_sends() {
    let page = "<form id=f action=/go><input name=a value=1><button>Send</button></form>\
        <p id=out></p><script>const f = document.getElementById('f');\
        f.addEventListener('formdata', e => { e.formData.append('b', '2'); e.formData.set('a', '3'); });\
        document.getElementById('out').textContent = new URLSearchParams(new FormData(f));</script>";
    let env = Capture::new(site(vec![
        html(TOP, page),
        html("https://a.test/go?a=3&b=2", "<p>Got it</p>"),
    ]));
    let s = Session::new(&env);
    let mut tab = open(&s);
    assert_eq!(text_of(tab.document(), "out"), "a=3&b=2");
    click(&mut tab, "button", "Send");
    assert_eq!(tab.url(), "https://a.test/go?a=3&b=2");
}

#[test]
fn a_page_hears_once_that_it_is_shown() {
    let page = "<p id=out></p><script>const r = [];\
        for (const t of ['load', 'pageshow']) addEventListener(t, e => { \
        r.push(t, e.persisted); document.getElementById('out').textContent = r.join(); });</script>";
    assert_eq!(out(page), "load,,pageshow,false");
}

/// A script's click is no act of a person: what it sends is held like any write of the page.
#[test]
fn a_scripts_click_is_nobodys() {
    let page = |listener: &str| {
        format!(
            "<form method=post action=https://b.test/pay><button id=b>Pay</button></form>\
            <p id=out></p><script>const b = document.getElementById('b');\
            b.addEventListener('click', e => {{ {listener} }});\
            b.dispatchEvent(new MouseEvent('click', {{bubbles: true, cancelable: true}}));</script>"
        )
    };
    let told = "document.getElementById('out').textContent = \
        [e.isTrusted, navigator.userActivation.isActive].join(); e.preventDefault();";
    assert_eq!(out(&page(told)), "false,false");

    let env = Capture::new(site(vec![
        html(TOP, &page("")),
        ex("POST", "https://b.test/pay", 200, &[], "paid"),
    ]));
    let policy = Policy::new(&env).hold_writes();
    let s = Session::new(&policy);
    let held = s.open(TOP, LoadOptions::default()).err();
    let held = held.map(|e| e.to_string()).unwrap_or_default();
    assert!(held.contains("held: POST https://b.test/pay"), "{held}");
    let sent = env.urls();
    assert!(!sent.iter().any(|u| u.contains("/pay")), "{sent:?}");
}

const EXPORT: &str = "<button onclick='blob()'>Blob</button><button onclick='data()'>Data</button>\
    <button onclick='bare()'>Bare</button><button onclick='many(3)'>Three</button>\
    <button onclick='many(25)'>Flood</button><button onclick='gone()'>Gone</button>\
    <a href=/list?as=page download='../my list.html'>List</a>\
    <a href=/served download=mine.csv>Served</a>\
    <a href=/missing download>Missing</a><a href=https://b.test/x.html download>Elsewhere</a>\
    <script>\
    const make = (t, type) => URL.createObjectURL(new Blob([t], {type}));\
    const save = (href, name) => { const a = document.createElement('a'); a.href = href; a.download = name; \
    a.dispatchEvent(new MouseEvent('click')); };\
    function blob() { const u = make('a,b\\n1,2', 'text/csv;charset=utf-8'); save(u, 'report.csv'); URL.revokeObjectURL(u); }\
    function data() { save('data:text/plain,hello%20you', 'note.txt'); }\
    function bare() { save(make('{}', 'application/json'), ''); }\
    function many(n) { for (let i = 0; i < n; i++) save(make('' + i, 'text/plain'), i + '.txt'); }\
    function gone() { const u = make('x', 'text/plain'); URL.revokeObjectURL(u); save(u, 'x.txt'); }\
    </script>";

fn exports() -> Vec<Exchange> {
    vec![
        html(TOP, EXPORT),
        html("https://a.test/list?as=page", "<p>rows</p>"),
        page(
            "https://a.test/served",
            200,
            &[
                ("content-type", "text/csv"),
                ("content-disposition", "attachment; filename=theirs.csv"),
            ],
            "1",
        ),
        page("https://a.test/missing", 404, &[], "no"),
        html("https://b.test/x.html", "<p>Another site</p>"),
    ]
}

#[test]
fn files_that_a_page_makes_arrive() {
    let s = Session::new(Replay::new(site(exports())));
    let mut tab = open(&s);
    let o = click(&mut tab, "button", "Blob");
    assert_eq!(files(&o), [file("report.csv", "text/csv", "a,b\n1,2")]);
    assert!(o.to_string().contains("download:1 \"report.csv\""), "{o}");
    let o = click(&mut tab, "button", "Data");
    assert_eq!(files(&o), [file("note.txt", "text/plain", "hello you")]);
    let o = click(&mut tab, "button", "Bare");
    assert_eq!(files(&o), [file("download.json", "application/json", "{}")]);
    let o = click(&mut tab, "button", "Three");
    let names: Vec<_> = files(&o).into_iter().map(|f| f.0 + &f.2).collect();
    assert_eq!(names, ["0.txt0", "1.txt1", "2.txt2"]);
    let o = click(&mut tab, "button", "Flood");
    assert_eq!((o.downloads.len(), o.downloads_more), (20, 5), "{o}");
    let o = click(&mut tab, "button", "Gone");
    assert!(o.downloads.is_empty());
    assert!(o.to_string().contains("not saved"), "{o}");
    assert_eq!(tab.url(), TOP);
}

/// Besides their number (`Flood` above), the bytes that one action saves are bounded.
#[test]
fn the_files_of_one_action_are_bounded() {
    let page = "<button onclick='go()'>Save</button><script>function go() {\
        const u = URL.createObjectURL(new Blob([new Uint8Array(33 << 20)]));\
        for (let i = 0; i < 5; i++) { const a = document.createElement('a'); a.href = u; \
        a.download = i + '.bin'; a.click(); } }</script>";
    let s = Session::new(Replay::new(site(vec![html(TOP, page)])));
    let mut tab = open(&s);
    let o = click(&mut tab, "button", "Save");
    let names: Vec<_> = o.downloads.iter().map(|d| d.filename.as_str()).collect();
    assert_eq!(names, ["0.bin", "1.bin", "2.bin"]);
    let told = o.errors.iter().filter(|e| e.message.contains("128 MiB"));
    assert_eq!(told.count(), 2, "{o}");
}

#[test]
fn links_save_files_of_their_own_site() {
    let s = Session::new(Replay::new(site(exports())));
    let mut tab = open(&s);
    let o = click(&mut tab, "link", "List");
    assert_eq!(
        files(&o),
        [file("..my list.html", "text/html", "<p>rows</p>")]
    );
    let o = click(&mut tab, "link", "Served");
    assert_eq!(files(&o), [file("theirs.csv", "text/csv", "1")]);
    let o = click(&mut tab, "link", "Missing");
    assert!(
        o.downloads.is_empty() && o.to_string().contains("404"),
        "{o}"
    );
    assert_eq!(tab.url(), TOP);
    click(&mut tab, "link", "Elsewhere");
    assert_eq!(tab.url(), "https://b.test/x.html");
}

#[test]
fn a_sandboxed_frame_saves_nothing_without_the_flag() {
    for (flags, n) in [("allow-scripts", 0), ("allow-scripts allow-downloads", 1)] {
        let s = Session::new(Replay::new(site(vec![
            html(TOP, &format!("<iframe src=/f sandbox='{flags}'></iframe>")),
            html(
                "https://a.test/f",
                "<a href='data:text/plain,x' download=x.txt>Save</a>",
            ),
        ])));
        let mut tab = open(&s);
        let o = click(&mut tab, "link", "Save");
        assert_eq!(o.downloads.len(), n, "{flags}: {o}");
    }
}

/// A page opens what it made in a new window, and lets go of the address at once.
#[test]
fn a_window_shows_what_the_page_made() {
    let page = "<button onclick='made()'>Open</button><button onclick='go()'>Go</button>\
        <button onclick=\"location = 'data:text/html,no'\">Data</button><script>\
        const make = t => URL.createObjectURL(new Blob([t], {type: 'text/html'}));\
        function made() { const u = make('<title>Made</title><p>Here'); open(u); URL.revokeObjectURL(u); }\
        function go() { location = make('<p id=x>In place'); }</script>";
    let s = Session::new(Replay::new(site(vec![html(TOP, page)])));
    let mut tab = open(&s);
    let o = click(&mut tab, "button", "Open");
    assert_eq!(o.popups.len(), 1, "{o}");
    match tab.popup() {
        Some(Ok(Popup::Tab(t))) => assert_eq!(t.title(), "Made"),
        other => panic!("no tab: {other:?}"),
    }
    let r = find(&tab.observe_full(), "button", "Data");
    let refused = tab.act(
        format!("click {r}")
            .parse()
            .unwrap_or_else(|e| panic!("{e}")),
    );
    assert!(refused.is_err(), "a tab goes to no data: address");
    click(&mut tab, "button", "Go");
    assert_eq!(text_of(tab.document(), "x"), "In place");
    assert!(
        tab.url().starts_with("blob:https://a.test/"),
        "{}",
        tab.url()
    );
}

/// Nothing runs for a document whose frame is gone, a form in no document sends nothing, and an
/// event that is over does not name what is in a shadow tree.
#[test]
fn what_is_gone_or_hidden_stays_so() {
    let page = "<iframe id=f></iframe><div id=h></div><p id=out></p><script>\
        const r = [], f = document.getElementById('f'), d = f.contentDocument;\
        const b = d.body.appendChild(d.createElement('b'));\
        b.addEventListener('x', () => r.push('ran')); b.dispatchEvent(new Event('x'));\
        f.remove(); b.dispatchEvent(new Event('x'));\
        const form = document.createElement('form'); form.action = '/gone'; form.requestSubmit();\
        const root = document.getElementById('h').attachShadow({mode: 'open'});\
        const e = new Event('y'); root.appendChild(document.createElement('i')).dispatchEvent(e);\
        r.push(e.target, new KeyboardEvent('k', {isComposing: true}).isComposing);\
        document.getElementById('out').textContent = JSON.stringify(r);</script>";
    assert_eq!(out(page), "[\"ran\",null,true]");
}
