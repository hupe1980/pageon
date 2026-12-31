//! Code of an embedder takes part in a session: every event, and what a failure does.

mod common;

use std::cell::RefCell;
use std::io::{Read as _, Write as _};
use std::net::TcpStream;
use std::rc::Rc;
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

use common::{Capture, ex, find, html, site};
use pageon::extension::{
    Acting, Approval, Event, Extension, Handoff, OnRequest, Outgoing, Page, Seen,
};
use pageon::{Action, Config, LoadOptions, Response, Session, Verdict};
use serde_json::{Value, json};

const SHOP: &str = "<title>Shop</title><main><h1>Shop</h1><p id=a></p><p id=b></p>\
<input id=k type=password aria-label=Key><p id=out></p><button>Pay now</button>\
<button onclick=\"fetch('/order', {method: 'POST', body: 'n=1'}).then(() => out.textContent = 'sent', () => out.textContent = 'held')\">Order</button>\
</main><script>\
const get = (url, to) => fetch(url).then((r) => r.text()).then((t) => to.textContent = t, () => to.textContent = 'refused');\
get('/blocked', a); get('/plain', b);\
k.oninput = () => out.textContent = k.value === 'sesame 7&' ? 'right' : 'wrong';</script>";

fn shop() -> Capture {
    Capture::new(site(vec![
        html("https://shop.test/", SHOP),
        ex(
            "GET",
            "https://shop.test/plain",
            200,
            &[("content-type", "text/plain"), ("set-cookie", "c=1")],
            "served",
        ),
        ex("POST", "https://shop.test/order", 200, &[], "ok"),
    ]))
}

/// An extension that takes every event and writes down what it gets.
#[derive(Clone, Default)]
struct All {
    log: Rc<RefCell<Vec<String>>>,
    /// What it answers to an approval.
    yes: Option<bool>,
}

impl All {
    fn say(&self, what: String) {
        self.log.borrow_mut().push(what);
    }
}

impl Extension for All {
    fn name(&self) -> &str {
        "all"
    }

    fn events(&self) -> Vec<Event> {
        use Event::*;
        vec![Request, Response, Page, Action, Secret, Approve, End]
    }

    fn wants(&self, event: Event, seen: &Seen<'_>) -> bool {
        event != Event::Response || seen.content_type == Some("text/plain")
    }

    fn request(&self, r: &Outgoing) -> Result<OnRequest, String> {
        self.say(format!("request {} {}", r.kind, r.url));
        Ok(match r.url.as_str() {
            "https://shop.test/blocked" => OnRequest::Block("not needed".into()),
            _ if r.kind == "document" => OnRequest::Headers(vec![("x-team".into(), "blue".into())]),
            _ => OnRequest::Send,
        })
    }

    fn response(&self, r: &Outgoing, answer: &Response) -> Result<Option<Response>, String> {
        self.say(format!("response {} {}", r.url, answer.status));
        let mut other = answer.clone();
        other.body = b"changed".to_vec();
        Ok(Some(other))
    }

    fn page(&self, page: &Page) -> Result<Vec<String>, String> {
        Ok(vec![format!(
            "{} pays: {}",
            page.title,
            page.text.contains("Pay now")
        )])
    }

    fn action(&self, a: &Acting) -> Result<Verdict, String> {
        self.say(format!("action {}", a.kind()));
        let on = |name: &str| a.target.as_deref().is_some_and(|t| t.contains(name));
        Ok(if on("Pay now") {
            Verdict::Deny("people pay here".into())
        } else if on("Order") {
            Verdict::Ask
        } else {
            Verdict::Allow
        })
    }

    fn secret(&self, name: &str, origin: &str) -> Result<Option<String>, String> {
        self.say(format!("secret {name} {origin}"));
        Ok((name == "key").then(|| "sesame 7&".to_owned()))
    }

    fn approve(&self, what: Approval<'_>) -> Result<bool, String> {
        self.say(match what {
            Approval::Act(a) => format!("approve action {}", a.kind()),
            Approval::Send(e) => format!("approve {} {}", e.method, e.url),
            _ => String::new(),
        });
        self.yes.ok_or_else(|| "nobody is there".into())
    }

    fn end(&self) {
        self.say("end".into());
    }
}

/// The operator lets the agent write to the shop, once somebody says yes.
fn shop_writes() -> Config {
    Config::new().origin("https://shop.test")
}

/// Clicks a button of the shop: the outcome, and the page afterwards.
fn click(config: Config, net: &Capture, name: &str) -> (Result<String, String>, String) {
    config
        .run_on(net, |env| {
            let session = Session::new(env);
            let mut tab = session
                .open("https://shop.test/", LoadOptions::default())
                .unwrap();
            let at = find(&tab.observe(), "button", name);
            let done = tab.act(Action::Click(at));
            let done = done.map(|o| o.to_string()).map_err(|e| e.to_string());
            (done, tab.observe())
        })
        .unwrap()
}

#[test]
fn code_of_the_embedder_takes_part_in_all_that_happens() {
    let all = All {
        yes: Some(true),
        ..All::default()
    };
    let log = all.log.clone();
    let net = shop();
    let config = Config::new().extension(all).unwrap();
    config
        .run_on(&net, |env| {
            let session = Session::new(env);
            let mut tab = session
                .open("https://shop.test/", LoadOptions::default())
                .unwrap();
            let view = tab.observe();
            assert!(
                view.contains("refused") && view.contains("changed") && !view.contains("served"),
                "{view}"
            );
            let note = "note from extension all: \"Shop pays: true\"";
            let notes = &tab.opened().notes;
            assert!(notes.iter().any(|n| n == note), "{notes:?}");
            let denied = tab.act(Action::Click(find(&view, "button", "Pay now")));
            let denied = denied.unwrap_err().to_string();
            let why = "the extension all says \"people pay here\"";
            assert!(denied.contains(why), "{denied}");
            let key = find(&view, "textbox", "Key");
            tab.act(Action::Type(key, "secret://all/key".into()))
                .unwrap();
            let view = tab.observe();
            assert!(view.contains("right") && !view.contains("sesame"), "{view}");
        })
        .unwrap();
    assert_eq!(
        net.header("GET", "https://shop.test/", "x-team").as_deref(),
        Some("blue")
    );
    assert!(!net.urls().iter().any(|u| u.contains("blocked")));
    let log = log.borrow();
    for want in [
        "request document https://shop.test/",
        "request fetch https://shop.test/blocked",
        "response https://shop.test/plain 200",
        "action click",
        "secret key https://shop.test",
        "end",
    ] {
        assert!(log.iter().any(|l| l == want), "{want}: {log:?}");
    }
    // The document is no plain text: `wants` left it out.
    let pages = log.iter().filter(|l| l.starts_with("response"));
    assert_eq!(pages.count(), 1, "{log:?}");
}

#[test]
fn an_action_waits_for_a_yes_and_only_a_yes_does_it() {
    for (yes, sent) in [(Some(true), true), (Some(false), false), (None, false)] {
        let all = All {
            yes,
            ..All::default()
        };
        let log = all.log.clone();
        let net = shop();
        let (done, view) = click(shop_writes().extension(all).unwrap(), &net, "Order");
        assert_eq!(done.is_ok(), sent, "{yes:?}: {done:?}");
        assert_eq!(view.contains("sent"), sent, "{view}");
        let posted = net.urls().iter().any(|u| u.ends_with("/order"));
        assert_eq!(posted, sent, "{yes:?}");
        if let Err(why) = done {
            let said = "the extension all asked for approval, and nobody gave it";
            assert!(why.contains(said), "{why}");
        }
        let asked = |l: &&String| *l == "approve action click";
        assert_eq!(log.borrow().iter().filter(asked).count(), 1, "{log:?}");
    }
}

/// Takes `approve` only.
struct Desk(Rc<RefCell<Vec<String>>>, bool);

impl Extension for Desk {
    fn name(&self) -> &str {
        "desk"
    }

    fn events(&self) -> Vec<Event> {
        vec![Event::Approve]
    }

    fn approve(&self, what: Approval<'_>) -> Result<bool, String> {
        self.0.borrow_mut().push(what.question());
        Ok(self.1)
    }
}

#[test]
fn a_held_write_goes_with_the_yes_of_all_who_are_asked() {
    for (own, desk, sent) in [
        (true, true, true),
        (false, true, false),
        (true, false, false),
    ] {
        let asked = Rc::new(RefCell::new(Vec::new()));
        let net = shop();
        let config = Config::new()
            .origin("https://shop.test")
            .hold_writes(true)
            .approver(move |_| own)
            .extension(Desk(asked.clone(), desk))
            .unwrap();
        let (_, view) = click(config, &net, "Order");
        assert_eq!(view.contains("\"sent\""), sent, "{own} {desk}: {view}");
        let posted = net.urls().iter().any(|u| u.ends_with("/order"));
        assert_eq!(posted, sent, "{own} {desk}");
        if own {
            let asked = asked.borrow();
            assert_eq!(asked.len(), 1, "{asked:?}");
            assert!(
                asked[0].starts_with("POST https://shop.test/order") && asked[0].contains("Order"),
                "{asked:?}"
            );
        }
    }
}

/// Fails at one event, or answers `ask` with nobody to ask.
struct Fails(Event);

impl Extension for Fails {
    fn name(&self) -> &str {
        "fails"
    }

    fn events(&self) -> Vec<Event> {
        vec![self.0]
    }

    fn request(&self, _: &Outgoing) -> Result<OnRequest, String> {
        Err("sorry".into())
    }

    fn response(&self, _: &Outgoing, _: &Response) -> Result<Option<Response>, String> {
        Err("sorry".into())
    }

    fn page(&self, _: &Page) -> Result<Vec<String>, String> {
        Err("sorry".into())
    }

    fn action(&self, _: &Acting) -> Result<Verdict, String> {
        Ok(Verdict::Ask)
    }

    fn secret(&self, _: &str, _: &str) -> Result<Option<String>, String> {
        Err("sorry".into())
    }
}

#[test]
fn what_it_could_refuse_is_refused_when_it_fails() {
    let run = |event: Event| {
        let net = shop();
        let config = Config::new().extension(Fails(event)).unwrap();
        let said = config
            .run_on(&net, |env| {
                let session = Session::new(env);
                let mut tab = match session.open("https://shop.test/", LoadOptions::default()) {
                    Ok(tab) => tab,
                    Err(e) => return e.to_string(),
                };
                let opened = tab.opened().notes.join("\n");
                let view = format!("{opened}\n{}", tab.observe());
                if !view.contains("Key") {
                    return view;
                }
                let key = find(&view, "textbox", "Key");
                match tab.act(Action::Type(key, "secret://fails/x".into())) {
                    Ok(o) => format!("{view}\n{o}"),
                    Err(e) => format!("{view}\n{e}"),
                }
            })
            .unwrap();
        (said, net.urls())
    };
    for event in [Event::Request, Event::Response] {
        let (said, urls) = run(event);
        assert!(said.contains("the extension fails failed: sorry"), "{said}");
        assert_eq!(urls.is_empty(), event == Event::Request, "{urls:?}");
    }
    let (said, _) = run(Event::Page);
    assert!(
        said.contains("the extension fails failed: sorry") && said.contains("Shop"),
        "{said}"
    );
    // What a secret's code says may hold the value.
    let (said, _) = run(Event::Secret);
    assert!(
        said.contains("the extension fails failed; its log says why") && !said.contains("failed: "),
        "{said}"
    );
    let (said, _) = run(Event::Action);
    assert!(said.contains("no handler takes \"approve\""), "{said}");
}

#[test]
fn a_name_is_a_word_and_is_there_once() {
    struct Named(&'static str);
    impl Extension for Named {
        fn name(&self) -> &str {
            self.0
        }
        fn events(&self) -> Vec<Event> {
            Vec::new()
        }
    }
    for wrong in ["", "My", "a/b", "a b"] {
        assert!(Config::new().extension(Named(wrong)).is_err(), "{wrong:?}");
    }
    let one = Config::new().extension(Named("one")).unwrap();
    let why = one.extension(Named("one")).unwrap_err().to_string();
    assert!(why.contains("have the name one"), "{why}");
}

type Answer = fn(Handoff) -> Result<(), String>;

struct People(Answer, Sender<(String, String)>);

impl Extension for People {
    fn name(&self) -> &str {
        "people"
    }

    fn events(&self) -> Vec<Event> {
        vec![Event::Handoff]
    }

    fn handoff(&self, handoff: Handoff) -> Result<(), String> {
        assert_eq!(handoff.url, "https://shop.test/");
        let _ = self.1.send((handoff.reason.clone(), handoff.link.clone()));
        (self.0)(handoff)
    }
}

/// The reply of a takeover that `answer` takes, and what was served all in all.
fn handed(answer: Answer, timeout_s: u64) -> (Value, String) {
    /// A client that stays until the handoff is answered.
    struct Stays(std::io::Cursor<Vec<u8>>, Written);
    impl std::io::Read for Stays {
        fn read(&mut self, to: &mut [u8]) -> std::io::Result<usize> {
            let n = self.0.read(to)?;
            let answered = |out: &Written| {
                let out = out.0.lock().unwrap();
                String::from_utf8_lossy(&out).contains("\"id\":3,")
            };
            for _ in 0..600 {
                if n > 0 || answered(&self.1) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Ok(n)
        }
    }
    #[derive(Clone, Default)]
    struct Written(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
    impl std::io::Write for Written {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().write(b)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let site = common::file(
        "extension-handoff",
        &site(vec![html("https://shop.test/", SHOP)]),
    );
    let (tell, told) = channel();
    let config = Config::new()
        .replay(&site)
        .extension(People(answer, tell))
        .unwrap();
    let call = |id: u32, name: &str, arguments: Value| {
        json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params":
            {"name": name, "arguments": arguments, "_meta": {"progressToken": id}}})
    };
    let input = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18",
            "capabilities": {"elicitation": {"url": {}}}, "clientInfo": {"name": "t", "version": "0"}}}),
        call(2, "browser_open", json!({"url": "https://shop.test/"})),
        call(
            3,
            "browser_takeover",
            json!({"reason": "sign in", "timeout_s": timeout_s}),
        ),
    ];
    let input: String = input.iter().map(|m| format!("{m}\n")).collect();
    let out = Written::default();
    let options = pageon::mcp::McpOptions {
        sandbox: false,
        structured: true,
        ..Default::default()
    };
    pageon::mcp::serve_with(
        &config,
        options,
        std::io::BufReader::new(Stays(std::io::Cursor::new(input.into_bytes()), out.clone())),
        out.clone(),
    )
    .unwrap();
    let out = String::from_utf8(out.0.lock().unwrap().clone()).unwrap();
    let (reason, link) = told.try_recv().unwrap();
    assert_eq!(reason, "sign in");
    assert!(!out.contains(&link), "the link is for the handler: {out}");
    // The view ends with the handoff.
    let host = link.split('/').nth(2).unwrap();
    assert!(TcpStream::connect(host).is_err(), "still open");
    let reply = out
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .find(|m| m["id"] == 3)
        .unwrap();
    (reply["result"].clone(), out)
}

fn text(r: &Value) -> &str {
    r["content"][0]["text"].as_str().unwrap_or_default()
}

fn post(link: &str, path: &str, key: &str) -> String {
    let rest = link.strip_prefix("http://").unwrap();
    let (host, at) = rest.split_once('/').unwrap();
    let mut s = TcpStream::connect(host).unwrap();
    write!(
        s,
        "POST /{at}/{path} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {key}\r\nContent-Length: 0\r\n\r\n"
    )
    .unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    out
}

#[test]
fn a_handoff_goes_to_code_of_the_embedder() {
    // Done at once, and later from another thread.
    let now: Answer = |h| {
        h.done();
        Ok(())
    };
    let later: Answer = |h| {
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            assert!(h.is_open());
            h.done();
        });
        Ok(())
    };
    // It passes the link on; the person presses Done.
    let person: Answer = |h| {
        let link = h.link.clone();
        std::thread::spawn(move || {
            let claimed = post(&link, "claim", "");
            let body = claimed.split("\r\n\r\n").nth(1).unwrap_or_default();
            let body: Value = serde_json::from_str(body).unwrap();
            post(&link, "done", body["key"].as_str().unwrap());
        });
        Ok(())
    };
    for answer in [now, later, person] {
        let (r, _) = handed(answer, 20);
        assert!(text(&r).starts_with("ok takeover"), "{r}");
        assert!(text(&r).contains("@diff"), "a fresh view: {r}");
    }
}

#[test]
fn one_function_takes_the_handoffs() {
    let config = Config::new().on_handoff(|h| h.done()).unwrap();
    let twice = config.on_handoff(|h| h.done()).err().unwrap().to_string();
    assert!(twice.contains("the name person"), "{twice}");
}

#[test]
fn a_handoff_that_nobody_takes_says_why() {
    let kind = |r: &Value| r["structuredContent"]["error"]["kind"].clone();
    let (r, _) = handed(
        |h| {
            h.refuse("the office is closed");
            Ok(())
        },
        20,
    );
    assert_eq!(kind(&r), "declined", "{r}");
    assert!(text(&r).contains("\"the office is closed\""), "{r}");
    let (r, _) = handed(|_| Err("no route to the office".into()), 20);
    assert_eq!(kind(&r), "declined", "{r}");
    let said = "the extension people failed: no route to the office";
    assert!(text(&r).contains(said), "{r}");
    let (r, _) = handed(|_| Ok(()), 1);
    assert_eq!(kind(&r), "timeout", "{r}");
}
