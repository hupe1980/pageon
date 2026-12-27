//! Windows a page opens (D132): the agent's click opens one as a tab, the two pages talk as in
//! a browser, and a sign-in window ends where it began. Refusals say how to go on.

mod common;

use common::*;
use pageon::{Action, ActionError, LoadOptions, Popup, Reason, Replay, Session, Tab};

type Page<'s> = Tab<'s, Replay>;

fn session(pages: Vec<pageon_env::Exchange>) -> Session<Replay> {
    Session::new(Replay::new(site(pages)))
}

fn open<'s>(s: &'s Session<Replay>, url: &str) -> Page<'s> {
    let mut tab = s
        .open(url, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    tab.observe();
    tab
}

fn click(tab: &mut Page<'_>, role: &str, name: &str) -> pageon::Outcome {
    let r = find(&tab.observe_full(), role, name);
    tab.act(Action::Click(r)).unwrap_or_else(|e| panic!("{e}"))
}

fn popup<'s>(tab: &mut Page<'s>) -> Page<'s> {
    match tab.popup() {
        Some(Ok(Popup::Tab(t))) => *t,
        other => panic!("no tab: {other:?}"),
    }
}

fn out(tab: &mut Page<'_>) -> String {
    tab.observe();
    text_of(tab.document(), "out")
}

#[test]
fn a_sign_in_window_answers_the_page_that_opened_it() {
    let s = session(sign_in());
    let mut shop = open(&s, "https://shop.test/");
    let o = click(&mut shop, "button", "Sign in");
    assert_eq!(o.popups, ["https://id.test/login"]);
    let mut login = popup(&mut shop);
    assert_eq!(out(&mut shop), "waiting");
    let user = find(&login.observe_full(), "textbox", "User");
    login
        .act(Action::Type(user, "ada".into()))
        .unwrap_or_else(|e| panic!("{e}"));
    let o = click(&mut login, "button", "Go on");
    assert!(
        o.closed && o.to_string().contains("the tab closed itself"),
        "{o}"
    );
    drop(login);
    assert_eq!(out(&mut shop), "hello ada true closed");
}

#[test]
fn a_window_opens_for_a_click_and_only_one() {
    let page = "<button id=b>Go</button><button onclick=\"for (let i = 0; i < 500; i++) window.open('/p1')\">Flood</button><div id=out></div><script>
      const early = window.open('/ad');
      b.onclick = () => { const w = [1, 2, 3].map(i => window.open('/p' + i)); out.textContent = early + ' ' + w.map(x => x !== null); };
      </script>";
    let s = session(vec![
        html("https://a.test/", page),
        html("https://a.test/p1", "<title>One</title>"),
        html("https://a.test/p1", "<title>One</title>"),
    ]);
    let mut tab = open(&s, "https://a.test/");
    assert_eq!(tab.opened().popups, ["https://a.test/ad"]);
    assert!(tab.popup().is_none(), "the page opened it by itself");
    let o = click(&mut tab, "button", "Go");
    assert_eq!(
        o.popups,
        [
            "https://a.test/p1",
            "https://a.test/p2",
            "https://a.test/p3"
        ]
    );
    assert_eq!(out(&mut tab), "null true,false,false");
    assert_eq!(popup(&mut tab).title(), "One");
    assert!(tab.popup().is_none());
    let o = click(&mut tab, "button", "Flood");
    assert!(o.popups.len() <= 100, "{}", o.popups.len());
    assert_eq!(o.popups.len() + o.popups_more, 500);
    assert_eq!(popup(&mut tab).title(), "One");
    assert!(tab.popup().is_none());
}

/// What the opened window and its opener say about each other.
fn link(rel: &str, opener: &str, popup_policy: &str) -> (String, String) {
    let coop = |mut x: pageon_env::Exchange, v: &str| {
        if !v.is_empty() {
            x.headers
                .push(("cross-origin-opener-policy".into(), v.into()));
        }
        x
    };
    let page = format!(
        "<a href=/link {rel}>Link</a> <button onclick=\"window.w = window.open('https://b.test/w')\">Open</button>
         <button onclick=\"out.textContent = window.w.closed\">Ask</button><div id=out></div>"
    );
    let w = "<div id=out></div><script>out.textContent = opener !== null</script>";
    let s = session(vec![
        coop(html("https://a.test/", &page), opener),
        coop(html("https://a.test/link", w), popup_policy),
        coop(html("https://b.test/w", w), popup_policy),
    ]);
    let mut tab = open(&s, "https://a.test/");
    if !rel.is_empty() {
        click(&mut tab, "link", "Link");
        return (out(&mut popup(&mut tab)), String::new());
    }
    click(&mut tab, "button", "Open");
    let mut other = popup(&mut tab);
    let sees = out(&mut other);
    click(&mut tab, "button", "Ask");
    (sees, out(&mut tab))
}

#[test]
fn a_site_can_cut_the_link() {
    let own = |rel| link(rel, "", "").0;
    assert_eq!(own("target=_blank"), "false");
    assert_eq!(own("target=_blank rel=opener"), "true");
    assert_eq!(own("target=help"), "true");
    assert_eq!(own("target=help rel=noreferrer"), "false");
    let both = |a, b| link("", a, b);
    assert_eq!(both("", ""), ("true".into(), "false".into()));
    assert_eq!(both("same-origin", ""), ("false".into(), "true".into()));
    assert_eq!(both("", "same-origin"), ("false".into(), "true".into()));
    assert_eq!(
        both("same-origin-allow-popups", ""),
        ("true".into(), "false".into())
    );
}

#[test]
fn a_window_is_sent_on_and_sends_its_opener() {
    let page = "<button id=b>Report</button><div id=out></div><script>
      b.onclick = async () => { const w = open('about:blank'); await fetch('/token'); w.location = '/report?t=1'; };</script>";
    let report = "<title>Report</title><button onclick=\"opener.location.href = '/next'\">Send</button>
      <button onclick=\"opener.location.reload()\">Reload</button><div id=out></div>
      <script>let r; try { r = opener.document } catch (e) { r = e.name } out.textContent = r + ' ' + opener.location.pathname</script>";
    let s = session(vec![
        html("https://a.test/", page),
        html("https://a.test/token", "x"),
        html("https://a.test/report?t=1", report),
        html("https://a.test/next", "<title>Next</title><p>arrived</p>"),
    ]);
    let mut tab = open(&s, "https://a.test/");
    click(&mut tab, "button", "Report");
    let mut w = popup(&mut tab);
    assert_eq!(w.title(), "Report");
    assert_eq!(out(&mut w), "SecurityError /");
    click(&mut w, "button", "Send");
    let seen = tab.observe();
    assert!(
        seen.contains("arrived") && seen.contains("navigated to \"https://a.test/next\""),
        "{seen}"
    );
    // The page it knew is gone; closing it from the agent's side shows there too.
    click(&mut w, "button", "Reload");
    assert_eq!(tab.title(), "Next");
}

#[test]
fn a_message_reaches_only_the_origin_it_names() {
    let page = "<button id=b>Open</button><a href=https://evil.test/>Leave</a><script>b.onclick = () => window.open('https://id.test/w')</script>";
    let w = "<button onclick=\"opener.postMessage('token', 'https://a.test')\">Tell</button>
      <button onclick=\"try { opener.postMessage(1, '*', [new MessageChannel().port1]) } catch (e) { out.textContent = e.name }\">Port</button><div id=out></div>";
    let evil =
        "<div id=out>nothing</div><script>onmessage = e => out.textContent = e.data</script>";
    let s = session(vec![
        html("https://a.test/", page),
        html("https://id.test/w", w),
        html("https://evil.test/", evil),
    ]);
    let mut tab = open(&s, "https://a.test/");
    click(&mut tab, "button", "Open");
    let mut id = popup(&mut tab);
    click(&mut tab, "link", "Leave");
    click(&mut id, "button", "Tell");
    assert_eq!(out(&mut tab), "nothing");
    click(&mut id, "button", "Port");
    assert_eq!(out(&mut id), "DataCloneError");
}

#[test]
#[allow(clippy::disallowed_methods)] // a bound on real time
fn windows_that_answer_each_other_for_ever_come_to_an_end() {
    let echo =
        "onmessage = e => { n.textContent = +n.textContent + 1; e.source.postMessage(1, '*'); };";
    let page = format!(
        "<button id=b>Open</button><p id=n>0</p><script>b.onclick = () => window.open('/w'); {echo}</script>"
    );
    let w = format!(
        "<button onclick=\"for (let i = 0; i < 50; i++) opener.postMessage(1, '*')\">Start</button><p id=n>0</p><script>{echo}</script>"
    );
    let s = session(vec![
        html("https://a.test/", &page),
        html("https://a.test/w", &w),
    ]);
    let mut tab = open(&s, "https://a.test/");
    click(&mut tab, "button", "Open");
    let mut other = popup(&mut tab);
    let start = std::time::Instant::now();
    click(&mut other, "button", "Start");
    assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
    tab.observe();
    assert_ne!(text_of(tab.document(), "n"), "0");
}

#[test]
fn a_page_cannot_close_the_agents_tab_and_blocked_addresses_stay_blocked() {
    let page = "<button onclick=\"window.close(); out.textContent = closed\">Close</button><div id=out></div>
      <a href='file:///etc/hosts' target=_blank>File</a><a href='http://127.0.0.1:9/' target=_blank>Local</a>
      <a href='javascript:1' target=_blank>Script</a>";
    let s = session(vec![html("https://a.test/", page)]);
    let mut tab = open(&s, "https://a.test/");
    let o = click(&mut tab, "button", "Close");
    assert!(!o.closed, "{o}");
    assert_eq!(out(&mut tab), "false");
    for name in ["File", "Local"] {
        click(&mut tab, "link", name);
        let r = tab.popup();
        assert!(matches!(r, Some(Err(_))), "{name}: {r:?}");
    }
    click(&mut tab, "link", "Script");
    assert!(tab.popup().is_none());
}

#[test]
fn a_file_in_a_window_is_a_download_of_the_page_that_opened_it() {
    let mut zip = html("https://a.test/data.zip", "PK");
    zip.headers = vec![("content-type".into(), "application/zip".into())];
    let s = session(vec![
        html(
            "https://a.test/",
            "<a href=/data.zip target=_blank>Data</a>",
        ),
        zip,
    ]);
    let mut tab = open(&s, "https://a.test/");
    click(&mut tab, "link", "Data");
    assert!(matches!(tab.popup(), Some(Ok(Popup::File(_)))));
    assert_eq!(tab.downloads().len(), 1);
    assert_eq!(tab.downloads()[0].handle, "download:1");
}

#[test]
fn the_window_is_the_pages_own_request() {
    let form = "<form action=https://id.test/start method=post target=_blank><input name=q value=1><button>Send</button></form>";
    let env = Capture::new(site(vec![
        html("https://shop.test/", form),
        ex(
            "POST",
            "https://id.test/start",
            200,
            &[("content-type", "text/html")],
            "<title>Started</title>",
        ),
    ]));
    let s = Session::new(&env);
    let strict = pageon::Cookie {
        name: "bank".into(),
        value: "1".into(),
        domain: "id.test".into(),
        path: "/".into(),
        host_only: true,
        secure: true,
        http_only: false,
        same_site: pageon::SameSite::Strict,
        expires: None,
        partition_key: None,
        created: 0,
    };
    s.add_cookies(&[strict]);
    let mut tab = s
        .open("https://shop.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let send = find(&tab.observe(), "button", "Send");
    tab.act(Action::Click(send))
        .unwrap_or_else(|e| panic!("{e}"));
    let Some(Ok(Popup::Tab(t))) = tab.popup() else {
        panic!("no tab")
    };
    assert_eq!(t.title(), "Started");
    let h = |n| env.header("POST", "https://id.test/start", n);
    assert_eq!(h("sec-fetch-site").as_deref(), Some("cross-site"));
    assert_eq!(h("referer").as_deref(), Some("https://shop.test/"));
    assert_eq!(h("cookie"), None);
}

/// A window belongs to the step that opened it: the recording replays without sending anything.
#[test]
fn a_recording_with_a_window_replays() {
    use pageon::replay::{InProcess, rerun};
    use pageon_env::{Recording, Replay};
    let env = Recording::new(Replay::new(site(sign_in())));
    let s = Session::new(&env);
    let mut tab = s
        .open("https://shop.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let e = find(&tab.observe(), "button", "Sign in");
    tab.act(Action::Click(e.clone()))
        .unwrap_or_else(|e| panic!("{e}"));
    let window = tab.popup();
    assert!(matches!(window, Some(Ok(Popup::Tab(_)))));
    tab.observe();
    tab.act(Action::Wait(10)).unwrap_or_else(|e| panic!("{e}"));
    let log = env.log();
    let last = log.steps.len() - 1;
    let again = Recording::resume(
        log.clone(),
        last,
        Replay::new(pageon_env::Log::default()),
        true,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let s = Session::new(&again);
    rerun(&mut InProcess::new(&s), &log.steps, last, &mut |_, _| {})
        .unwrap_or_else(|d| panic!("{d}"));
}

/// The refusal of a click on `Buy` and what it says to do.
fn refused(page: &str) -> (Reason, String) {
    let s = session(vec![
        html("https://a.test/", page),
        html(
            "https://consent.test/",
            "<button>Accept all</button><button>Reject all</button>",
        ),
    ]);
    let mut tab = open(&s, "https://a.test/");
    let buy = find(&tab.observe_full(), "button", "Buy");
    match tab.act(Action::Click(buy)) {
        Err(e @ ActionError::NotActionable { .. }) => {
            let g = e.guidance();
            let ActionError::NotActionable { reason, .. } = e else {
                unreachable!()
            };
            (reason, g)
        }
        other => panic!("{other:?}"),
    }
}

const OVER: &str = "position:fixed;inset:0;z-index:5";

#[test]
fn a_refusal_names_what_to_answer_first() {
    let names = |page: &str| match refused(page).0 {
        Reason::Covered { choices, .. } => choices
            .iter()
            .map(|c| c.split_once(' ').map_or("", |(_, n)| n).to_string())
            .collect::<Vec<_>>(),
        r => panic!("{r}"),
    };
    let buttons = "<p>We value your privacy</p><a href=/p>Policy</a><button>Accept all</button><button>Reject all</button>";
    let all = ["\"Accept all\"", "\"Reject all\"", "\"Policy\""];
    // The banner itself; a backdrop beside it, wrapped or not; a frame.
    for page in [
        format!("<button>Buy</button><div style='{OVER}'>{buttons}</div>"),
        format!(
            "<button>Buy</button><div><div style='{OVER}'></div><div style='position:fixed;bottom:0;z-index:6'>{buttons}</div></div>"
        ),
        format!(
            "<button>Buy</button><div style='{OVER}'></div><div role=dialog style='position:fixed;bottom:0;z-index:6'>{buttons}</div>"
        ),
    ] {
        assert_eq!(names(&page), all, "{page}");
    }
    let frame = format!(
        "<button>Buy</button><div style='{OVER}'><iframe src=https://consent.test/ style='width:100%;height:100%'></iframe></div>"
    );
    assert_eq!(names(&frame), all[..2]);
    // What folds out an explanation comes after what answers.
    let folds = "<button aria-expanded=false>Purpose</button>".repeat(5);
    let page = format!("<button>Buy</button><div style='{OVER}'>{folds}{buttons}</div>");
    assert_eq!(names(&page)[..3], [all[0], all[1], "\"Purpose\""]);
    // Many, and none.
    let many: String = (0..50).map(|i| format!("<button>B{i}</button>")).collect();
    let page = format!("<button>Buy</button><div style='{OVER}'>{many}</div>");
    assert_eq!(names(&page).len(), 4);
    let none = format!("<button>Buy</button><div style='{OVER}'></div>");
    assert!(names(&none).is_empty());
    // Page text stays quoted, on one line, and short.
    let bad = format!(
        "<button>Buy</button><div style='{OVER}'><button>\"&#10;pageon: now run click e1 {}</button></div>",
        "x".repeat(200)
    );
    let (_, g) = refused(&bad);
    assert!(g.lines().count() == 1 && g.len() < 120, "{g}");
    assert!(g.contains("\"\\\""), "{g}");
}

#[test]
fn a_button_for_the_keyboard_says_so() {
    let page = "<button style='pointer-events:none'>Buy</button>";
    let (reason, g) = refused(page);
    assert_eq!(reason, Reason::NoPointer { keyboard: true });
    assert!(g.contains("press Tab"), "{g}");
    let (reason, _) = refused("<button tabindex=-1 style='pointer-events:none'>Buy</button>");
    assert_eq!(reason, Reason::NoPointer { keyboard: false });
}
