//! Frames load while the page's clock stands still, and go to new addresses: links, forms,
//! scripts and sources that change.

mod common;

use common::*;
use pageon::{Document, LoadOptions, Policy, Session, Tab};
use pageon_env::{Env, Exchange};

const TOP: &str = "https://a.test/";

fn open_page(env: &dyn Env) -> Document {
    pageon::load(TOP, &env, LoadOptions::default()).unwrap_or_else(|e| panic!("{e}"))
}

fn open<'s, E: Env>(s: &'s Session<E>) -> Tab<'s, E> {
    s.open(TOP, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"))
}

fn act<E: Env>(tab: &mut Tab<'_, E>, action: &str) -> String {
    let action = action.parse().unwrap_or_else(|e| panic!("{e}"));
    tab.act(action)
        .map_or_else(|e| format!("error {e}"), |o| o.to_string())
}

fn click<E: Env>(tab: &mut Tab<'_, E>, role: &str, name: &str) -> String {
    let r = find(&tab.observe_full(), role, name);
    act(tab, &format!("click {r}"))
}

/// A page with `body`, and a frame document at `https://a.test/f`, answered up to 40 times.
fn around(body: &str, frame: &str) -> Vec<Exchange> {
    let mut all = vec![html(TOP, body)];
    all.extend((0..40).map(|_| html("https://a.test/f", frame)));
    all
}

fn errors(doc: &Document) -> String {
    let all: Vec<String> = doc.errors().iter().map(|e| e.message.clone()).collect();
    all.join("\n")
}

#[test]
fn a_page_that_waits_for_its_frame_shows_it() {
    let doc = open_page(&Capture::new(site(around(
        "<p id=out>waiting</p><script>\
         const f = document.createElement('iframe'); f.src = '/f';\
         const out = document.getElementById('out');\
         const t = setTimeout(() => { out.textContent = 'fallback'; f.remove(); }, 50);\
         f.onload = () => { clearTimeout(t); out.textContent = 'loaded'; };\
         document.body.append(f);</script>",
        "<p>In the frame</p>",
    ))));
    assert_eq!(text_of(&doc, "out"), "loaded");
    assert_eq!(doc.frames().len(), 1);
}

#[test]
fn a_form_in_a_frame_is_sent_and_answered_there() {
    let env = Capture::new(site(vec![
        html(
            TOP,
            "<h1>Shop</h1><iframe src='https://id.test/in'></iframe>",
        ),
        html(
            "https://id.test/in",
            "<form method=post action=/check><input name=user aria-label=User>\
             <button>Sign in</button></form>",
        ),
        ex(
            "POST",
            "https://id.test/check",
            200,
            &[("content-type", "text/html")],
            "<p>Hello Ada</p>",
        ),
    ]));
    let s = Session::new(&env);
    let mut tab = open(&s);
    let user = find(&tab.observe_full(), "textbox", "User");
    act(&mut tab, &format!("type {user} \"Ada\""));
    let said = click(&mut tab, "button", "Sign in");
    assert!(
        said.contains("frame \"https://id.test/in\" went to \"https://id.test/check\""),
        "{said}"
    );
    let seen = env.seen.borrow();
    let post = seen
        .iter()
        .find(|r| r.method == "POST")
        .unwrap_or_else(|| panic!("nothing was sent"));
    assert_eq!(post.body, b"user=Ada");
    drop(seen);
    let header = |name: &str| env.header("POST", "https://id.test/check", name);
    assert_eq!(header("origin").as_deref(), Some("https://id.test"));
    assert_eq!(header("referer").as_deref(), Some("https://id.test/in"));
    assert_eq!(header("sec-fetch-dest").as_deref(), Some("iframe"));
    let view = tab.observe_full();
    assert!(
        view.contains("Hello Ada") && view.contains("Shop"),
        "{view}"
    );
    assert!(!view.contains("Sign in"), "{view}");
}

#[test]
fn a_link_goes_to_the_window_its_target_names() {
    let pages = || {
        let mut all = around(
            "<h1>Top</h1><iframe name=one src=/f></iframe><iframe name=two src=/g></iframe>",
            "<a href=/next>Here</a> <a href=/next target=two>Other</a>\
             <a href=/next target=_top>Whole</a>",
        );
        all.push(html("https://a.test/g", "<p>Second</p>"));
        all.push(html("https://a.test/next", "<p>Next page</p>"));
        all
    };
    for (link, said, first, second) in [
        ("Here", "frame \"https://a.test/f\" went to", false, true),
        ("Other", "frame \"https://a.test/g\" went to", true, false),
    ] {
        let env = Capture::new(site(pages()));
        let s = Session::new(&env);
        let mut tab = open(&s);
        let out = click(&mut tab, "link", link);
        assert!(out.contains(said), "{link}: {out}");
        let view = tab.observe_full();
        assert!(view.contains("Next page"), "{link}: {view}");
        assert_eq!(view.contains("\"Whole\""), first, "{link}: {view}");
        assert_eq!(view.contains("Second"), second, "{link}: {view}");
        assert_eq!(tab.url(), TOP);
    }
    let env = Capture::new(site(pages()));
    let s = Session::new(&env);
    let mut tab = open(&s);
    click(&mut tab, "link", "Whole");
    assert_eq!(tab.url(), "https://a.test/next");
}

#[test]
fn a_new_source_loads_and_fires_load_again() {
    let doc = open_page(&Capture::new(site(around(
        "<iframe id=f src=/f></iframe><p id=out></p><script>\
         const f = document.getElementById('f'), out = document.getElementById('out');\
         let n = 0;\
         f.onload = () => {\
           out.textContent += f.contentDocument.body.textContent.trim() + ';';\
           n += 1;\
           if (n === 1) f.src = '/f';\
           if (n === 2) f.srcdoc = 'inline';\
           if (n === 3) f.removeAttribute('srcdoc');\
         };</script>",
        "<p>file</p>",
    ))));
    assert_eq!(text_of(&doc, "out"), "file;file;inline;file;");
}

#[test]
fn data_and_blob_addresses_load() {
    let env = Capture::new(site(vec![html(
        TOP,
        "<iframe src=\"data:text/html,<p>From data</p><script>\
           let r; try { r = parent.document.title } catch (e) { r = e.name }\
           parent.postMessage(origin + ' ' + r, '*')</script>\"></iframe>\
         <iframe id=b></iframe><p id=out></p>\
         <script>onmessage = e => { document.getElementById('out').textContent = \
           e.origin + ' ' + e.data };\
         document.getElementById('b').src = URL.createObjectURL(\
           new Blob(['<p>From blob</p>'], {type: 'text/html'}));</script>",
    )]));
    let s = Session::new(&env);
    let mut tab = open(&s);
    let view = tab.observe_full();
    assert!(view.contains("From data"), "{view}");
    assert!(view.contains("From blob"), "{view}");
    // The document of a data address has an origin of its own.
    assert!(view.contains("null null SecurityError"), "{view}");
}

#[test]
fn a_file_at_the_address_of_a_frame_is_a_download() {
    let mut all = around(
        "<button onclick=\"document.getElementById('f').src='/file'\">Export</button>\
         <iframe id=f src=/f hidden></iframe>",
        "<p>Empty</p>",
    );
    all.push(page(
        "https://a.test/file",
        200,
        &[
            ("content-type", "text/csv"),
            ("content-disposition", "attachment; filename=list.csv"),
        ],
        "a,b",
    ));
    let env = Capture::new(site(all));
    let s = Session::new(&env);
    let mut tab = open(&s);
    let said = click(&mut tab, "button", "Export");
    assert!(said.contains("list.csv"), "{said}");
    assert_eq!(tab.url(), TOP);
}

#[test]
fn a_frame_sends_the_tab_only_with_a_click() {
    let next = || html("https://a.test/away", "<p>Away</p>");
    let foreign = |frame: &str, sandbox: &str| {
        vec![
            html(
                TOP,
                &format!("<h1>Home</h1><iframe {sandbox} src='https://b.test/f'></iframe>"),
            ),
            html("https://b.test/f", frame),
            next(),
        ]
    };
    // By itself, a frame of another origin does not.
    let env = Capture::new(site(foreign(
        "<script>top.location = 'https://a.test/away'</script>",
        "",
    )));
    let doc = open_page(&env);
    assert_eq!(doc.final_url(), TOP);
    let frame = doc.frames()[0]
        .document()
        .unwrap_or_else(|| panic!("no document"));
    let told = format!("{}\n{}", errors(&doc), errors(frame));
    assert!(told.contains("nobody clicked"), "{told}");
    // A click does, unless a sandbox takes it away.
    let link = "<a href='https://a.test/away' target=_top>Go</a>";
    for (sandbox, goes) in [
        ("", true),
        ("sandbox='allow-scripts'", false),
        ("sandbox='allow-top-navigation'", true),
        ("sandbox='allow-top-navigation-by-user-activation'", true),
    ] {
        let env = Capture::new(site(foreign(link, sandbox)));
        let s = Session::new(&env);
        let mut tab = open(&s);
        let said = click(&mut tab, "link", "Go");
        let at = tab.url() == "https://a.test/away";
        assert_eq!(at, goes, "{sandbox}: {said}");
    }
    // A frame of the same origin does so by itself.
    let mut all = around(
        "<iframe src=/f></iframe>",
        "<script>top.location = '/away'</script>",
    );
    all.push(next());
    let doc = open_page(&Capture::new(site(all)));
    assert_eq!(doc.final_url(), "https://a.test/away");
}

#[test]
fn held_writes_hold_the_forms_of_frames() {
    let env = Capture::new(site(around(
        "<iframe src=/f></iframe>",
        "<form method=post action=/pay><button>Pay</button></form>",
    )));
    let policy = Policy::new(&env).hold_writes();
    let s = Session::new(&policy);
    let mut tab = open(&s);
    let said = click(&mut tab, "button", "Pay");
    assert!(said.contains("held") || said.contains("approv"), "{said}");
    assert!(!env.urls().iter().any(|u| u.ends_with("/pay")));
}

#[test]
fn a_frames_address_passes_the_policy_around_it() {
    let env = Capture::new(site(vec![
        page(
            TOP,
            200,
            &[
                ("content-type", "text/html"),
                (
                    "content-security-policy",
                    "frame-src 'none'; script-src 'unsafe-inline'",
                ),
            ],
            "<iframe id=f></iframe><script>document.getElementById('f').src = '/f'</script>",
        ),
        html("https://a.test/f", "<p>Inside</p>"),
    ]));
    let doc = open_page(&env);
    assert_eq!(env.urls().len(), 1, "{:?}", env.urls());
    assert!(errors(&doc).contains("frame-src"), "{}", errors(&doc));
    // A local file is no address for a page of the web.
    let secret = root().join("Cargo.toml");
    let env = Capture::new(site(vec![html(
        TOP,
        &format!("<iframe src='file://{}'></iframe>", secret.display()),
    )]));
    let doc = open_page(&env);
    assert!(doc.frames().iter().all(|f| f.document().is_none()));
}

#[test]
fn endless_loads_are_bounded() {
    let mut log = site(around(
        "<h1>Home</h1><iframe src=/f></iframe>",
        "<script>location.reload()</script>",
    ));
    log.random = (1..=1000).collect();
    let env = Capture::new(log);
    let doc = open_page(&env);
    let loads = env.urls().iter().filter(|u| u.ends_with("/f")).count();
    assert_eq!(loads, 33);
    assert!(errors(&doc).contains("at most 32"), "{}", errors(&doc));
}

#[test]
fn the_page_a_frame_leaves_stops() {
    let mut all = around(
        "<iframe src=/f></iframe>",
        "<a href=/next>Next</a><script>setInterval(() => fetch('/poll'), 100)</script>",
    );
    all.push(html("https://a.test/next", "<p>Next page</p>"));
    all.extend((0..200).map(|_| page("https://a.test/poll", 200, &[], "")));
    let env = Capture::new(site(all));
    let s = Session::new(&env);
    let mut tab = open(&s);
    let polls = || env.urls().iter().filter(|u| u.ends_with("/poll")).count();
    assert!(polls() > 0);
    let link = find(&tab.observe_full(), "link", "Next");
    act(&mut tab, &format!("click {link}"));
    let before = polls();
    act(&mut tab, "wait 2000");
    assert_eq!(polls(), before);
    assert!(tab.observe_full().contains("Next page"));
}

#[test]
fn a_refresh_is_followed_in_a_tab_and_in_a_frame() {
    let refresh =
        |to: &str| format!("<meta http-equiv=refresh content='0; url={to}'><p>Please wait</p>");
    let mut all = vec![html(TOP, &refresh("/real"))];
    all.push(html(
        "https://a.test/real",
        "<h1>Real</h1><iframe src=/f></iframe>",
    ));
    all.push(html("https://a.test/f", &refresh("/inner")));
    all.push(html("https://a.test/inner", "<p>Inner text</p>"));
    let env = Capture::new(site(all));
    let s = Session::new(&env);
    let mut tab = open(&s);
    assert_eq!(tab.url(), "https://a.test/real");
    let view = tab.observe_full();
    assert!(
        view.contains("Real") && view.contains("Inner text"),
        "{view}"
    );
    assert!(!view.contains("Please wait"), "{view}");
}

#[test]
fn a_removed_frame_stops() {
    let mut all = around(
        "<button onclick=\"document.querySelector('iframe').remove()\">Close</button>\
         <iframe src=/f></iframe>",
        "<p>Chat</p><script>setInterval(() => fetch('/poll'), 100)</script>",
    );
    all.extend((0..200).map(|_| page("https://a.test/poll", 200, &[], "")));
    let env = Capture::new(site(all));
    let s = Session::new(&env);
    let mut tab = open(&s);
    let polls = || env.urls().iter().filter(|u| u.ends_with("/poll")).count();
    click(&mut tab, "button", "Close");
    let before = polls();
    act(&mut tab, "wait 2000");
    assert_eq!(polls(), before);
    assert!(!tab.observe_full().contains("Chat"));
}

#[test]
fn frames_of_a_page_without_scripts_go_on_too() {
    let mut all = around("<iframe src=/f></iframe>", "<a href=/next>Next</a>");
    all.push(html("https://a.test/next", "<p>Next page</p>"));
    let env = Capture::new(site(all));
    let s = Session::new(&env);
    let options = LoadOptions {
        scripts: false,
        ..LoadOptions::default()
    };
    let mut tab = s.open(TOP, options).unwrap_or_else(|e| panic!("{e}"));
    let said = click(&mut tab, "link", "Next");
    assert!(tab.observe_full().contains("Next page"), "{said}");
}

#[test]
fn a_page_sends_a_frame_of_another_origin_on() {
    let env = Capture::new(site(vec![
        html(
            TOP,
            "<iframe id=f src='https://b.test/f'></iframe>\
             <button onclick=\"document.getElementById('f').contentWindow.location = '/next'\">Go</button>",
        ),
        html("https://b.test/f", "<p>First</p>"),
        html("https://a.test/next", "<p>Next page</p>"),
    ]));
    let s = Session::new(&env);
    let mut tab = open(&s);
    let said = click(&mut tab, "button", "Go");
    let view = tab.observe_full();
    assert!(
        view.contains("Next page") && !view.contains("First"),
        "{said} {view}"
    );
    let referer = env.header("GET", "https://a.test/next", "referer");
    assert_eq!(referer.as_deref(), Some(TOP));
}

/// A page that asks a frame of another origin and gives it some time, as payment pages do.
#[test]
fn a_time_limit_waits_for_the_answer_of_a_frame() {
    let env = Capture::new(site(vec![
        html(
            TOP,
            "<iframe id=f src='https://b.test/f'></iframe><p id=out>open</p>\
             <button onclick=\"ask()\">Pay</button><script>\
             const out = document.getElementById('out'); let t;\
             function ask() {\
               t = setTimeout(() => { out.textContent = 'gave up' }, 100);\
               document.getElementById('f').contentWindow.postMessage('go', '*'); }\
             onmessage = () => { clearTimeout(t); out.textContent = 'answered' };</script>",
        ),
        html(
            "https://b.test/f",
            "<script>onmessage = e => e.source.postMessage('ok', '*')</script>",
        ),
    ]));
    let s = Session::new(&env);
    let mut tab = open(&s);
    let said = click(&mut tab, "button", "Pay");
    let view = tab.observe_full();
    assert!(view.contains("answered"), "{said} {view}");
}

#[test]
fn a_wait_lets_time_pass_in_every_frame() {
    let env = Capture::new(site(vec![
        html(TOP, "<iframe src='https://b.test/f'></iframe>"),
        html(
            "https://b.test/f",
            "<p id=p>soon</p><script>setTimeout(() => { p.textContent = 'ready' }, 60000)</script>",
        ),
    ]));
    let s = Session::new(&env);
    let mut tab = open(&s);
    assert!(tab.observe_full().contains("soon"));
    act(&mut tab, "wait 61000");
    let view = tab.observe_full();
    assert!(view.contains("ready"), "{view}");
}

#[test]
fn frames_that_talk_without_end_do_not_stop_the_page() {
    let talk = "<script>onmessage = e => e.source.postMessage(1, '*')</script>";
    let env = Capture::new(site(vec![
        html(
            TOP,
            &format!(
                "<p id=out>open</p><iframe id=f src='https://b.test/f'></iframe>{talk}<script>\
                 document.getElementById('f').onload = e => {{\
                   e.target.contentWindow.postMessage(1, '*');\
                   setTimeout(() => {{ document.getElementById('out').textContent = 'on' }}, 100) }};\
                 </script>"
            ),
        ),
        html("https://b.test/f", talk),
    ]));
    let doc = open_page(&env);
    assert_eq!(text_of(&doc, "out"), "on");
}
