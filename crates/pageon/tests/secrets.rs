//! The secrets vault: handles bound to origins, resolved in the broker, never
//! shown.

mod common;

use common::*;
use pageon::{
    Action, ActionError, Budget, Dump, LoadOptions, Mode, Recording, Replay, Sandbox,
    SandboxOptions, Secret, Secrets, Session,
};
use pageon_env::Env;

const PASSWORD: &str = "hunter2-very-secret";
const SEED: &str = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";

fn login_site() -> Vec<pageon_env::Exchange> {
    vec![
        html(
            "https://shop.test/login",
            "<form method=post action=/session><input name=user aria-label=User>\
             <input name=pw type=password aria-label=Password oninput=console.log(this.value)><input name=otp aria-label=Code>\
             <button>Sign in</button></form><iframe src='https://evil.test/frame'></iframe>",
        ),
        html(
            "https://evil.test/frame",
            "<input aria-label=Steal><div id=echo></div>",
        ),
        ex(
            "POST",
            "https://shop.test/session",
            200,
            &[("content-type", "text/html")],
            // A careless server echoes the password: views must still not show it.
            &format!("<h1>Welcome</h1><p>Your password is {PASSWORD}</p>"),
        ),
    ]
}

fn vault<E: Env>(env: E) -> Secrets<E> {
    Secrets::new(env)
        .with(
            "shop",
            Secret::value(PASSWORD).origins(["https://shop.test"]),
        )
        .with(
            "otp",
            Secret::totp(SEED)
                .unwrap_or_else(|e| panic!("{e}"))
                .origins(["https://shop.test"]),
        )
}

#[test]
fn secrets_reach_the_server_and_nothing_else() {
    let rec = Recording::new(Capture::new(site(login_site())));
    let env = vault(&rec);
    let session = Session::new(&env);
    let mut tab = session
        .open("https://shop.test/login", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    tab.set_view(Budget::o200k(4000), Mode::Full);
    let obs = tab.observe();
    let mut seen = vec![obs.clone()];
    for a in [
        format!("type {} ada", find(&obs, "textbox", "User")),
        format!("type {} secret://shop", find(&obs, "textbox", "Password")),
        format!("type {} secret://otp", find(&obs, "textbox", "Code")),
    ] {
        let o = tab
            .act(a.parse().unwrap_or_else(|e| panic!("{e}")))
            .unwrap_or_else(|e| panic!("{a}: {e}"));
        seen.push(o.to_string());
        seen.push(format!("{o:?}"));
        seen.push(tab.observe());
    }
    let console = tab.view(Dump::Console, Budget::o200k(100));
    assert!(
        console.contains("secret://shop") && !console.contains(PASSWORD),
        "{console}"
    );
    let obs = tab.observe();
    assert!(obs.contains("textbox e2 \"Password\" =\"•••\""), "{obs}");
    // A secret on another origin's field is refused.
    let steal = find(&obs, "textbox", "Steal");
    let e = tab
        .act(Action::Type(steal, "secret://shop".into()))
        .err()
        .unwrap_or_else(|| panic!("must refuse"));
    assert!(matches!(e, ActionError::Secret(_)), "{e:?}");
    assert!(e.to_string().contains("not for https://evil.test"), "{e}");
    // Unknown secret.
    let e = tab
        .act(Action::Type(
            find(&obs, "textbox", "User"),
            "secret://nope".into(),
        ))
        .err()
        .unwrap_or_else(|| panic!("must refuse"));
    assert!(e.to_string().contains("not in the vault"), "{e}");
    let o = tab
        .act(Action::Press("Enter".into()))
        .unwrap_or_else(|e| panic!("{e}"));
    seen.push(o.to_string());
    for kind in [
        Dump::Text,
        Dump::Html,
        Dump::Ax,
        Dump::Markdown(pageon::MarkdownOptions::default()),
        Dump::Requests,
        Dump::Errors,
    ] {
        seen.push(tab.view(kind, Budget::o200k(4000)));
    }
    seen.push(tab.status_line());
    seen.push(tab.observe());
    let code = env
        .values()
        .into_iter()
        .find(|v| v.len() == 6)
        .unwrap_or_default();
    assert_eq!(code.len(), 6, "a TOTP code was handed out");
    // The values reached the server…
    let post = env
        .inner()
        .inner()
        .seen
        .borrow()
        .iter()
        .find(|r| r.method == "POST")
        .map(|r| String::from_utf8_lossy(&r.body).into_owned())
        .unwrap_or_default();
    assert_eq!(post, format!("user=ada&pw={PASSWORD}&otp={code}"));
    // …and appear nowhere the agent, a log or a recording can see.
    rec.redact(env.values());
    seen.push(serde_json::to_string(&rec.log()).unwrap_or_default());
    for text in &seen {
        assert!(!text.contains(PASSWORD), "password leaked:\n{text}");
        assert!(!text.contains(&code), "TOTP code leaked:\n{text}");
    }
    assert!(
        seen.iter()
            .any(|t| t.contains("Your password is secret://shop"))
    );
}

#[test]
fn secrets_cross_the_cage_by_handle() {
    let env = vault(Replay::new(site(login_site())));
    let mut sb = Sandbox::new(
        &env,
        SandboxOptions {
            program: Some(env!("CARGO_BIN_EXE_pageon").into()),
            ..SandboxOptions::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let mut tab = sb
        .open("https://shop.test/login", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let obs = tab.observe().unwrap_or_else(|e| panic!("{e}"));
    let o = tab
        .act(Action::Type(
            find(&obs, "textbox", "Password"),
            "secret://shop".into(),
        ))
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(o.to_string().contains("secret://shop"));
    let obs = tab.observe().unwrap_or_else(|e| panic!("{e}"));
    assert!(!obs.contains(PASSWORD) && obs.contains("=\"•••\""), "{obs}");
}

#[test]
fn password_literals_never_reach_actions_or_recordings() {
    let rec = Recording::new(Capture::new(site(login_site())));
    let env = vault(&rec);
    let session = Session::new(&env);
    let mut tab = session
        .open("https://shop.test/login", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let r = find(&tab.observe(), "textbox", "Password");
    let canary = "SYNTHETIC_75123\"\n";
    assert!(tab.act(Action::Paste(None, canary.into())).is_err());
    tab.act(Action::Click(r.clone()))
        .unwrap_or_else(|e| panic!("{e}"));
    for action in [
        Action::Type(r.clone(), canary.into()),
        Action::TypeFocused(canary.into()),
        Action::Paste(Some(r.clone()), canary.into()),
        Action::Paste(None, canary.into()),
    ] {
        let Err(e) = tab.act(action) else {
            panic!("accepted password literal")
        };
        assert!(matches!(e, ActionError::PasswordRequiresSecret), "{e}");
        assert!(!e.to_string().contains("SYNTHETIC_75123"));
    }
    assert!(
        tab.act(Action::Type("e99999".into(), canary.into()))
            .is_err()
    );
    let observed = tab.observe();
    assert!(
        !observed.contains("•••") && !observed.contains("SYNTHETIC_75123"),
        "{observed}"
    );
    assert!(
        tab.act(Action::Type(r.clone(), "secret://shop".into()))
            .is_ok()
    );
    assert!(tab.act(Action::Type(r, String::new())).is_ok());
    assert!(
        !serde_json::to_string(&rec.log())
            .unwrap_or_else(|e| panic!("{e}"))
            .contains("SYNTHETIC_75123")
    );
}

#[test]
fn focus_handler_cannot_redirect_password_entry() {
    for paste in [true, false] {
        let env = Replay::new(site(vec![html(
            "https://shop.test/",
            "<input aria-label=Login onfocus=\"this.type='password'\" oninput=\"document.title='edited'\">",
        )]));
        let session = Session::new(&env);
        let mut tab = session
            .open("https://shop.test/", LoadOptions::default())
            .unwrap_or_else(|e| panic!("{e}"));
        let r = find(&tab.observe(), "textbox", "Login");
        let a = if paste {
            Action::Paste(Some(r), "sample".into())
        } else {
            Action::Type(r, "sample".into())
        };
        assert!(matches!(
            tab.act(a),
            Err(ActionError::PasswordRequiresSecret)
        ));
        let view = tab.observe();
        assert!(!view.contains("edited") && !view.contains("•••"), "{view}");
    }
}

#[test]
fn redirected_focus_never_receives_the_entry() {
    for value in ["sample", "secret://shop"] {
        let env = vault(Replay::new(site(vec![html(
            "https://shop.test/",
            r#"<input aria-label="Login" onfocus="other.focus()">
               <input type=password id=other aria-label="Other" oninput="document.title='edited'">"#,
        )])));
        let session = Session::new(&env);
        let mut tab = session
            .open("https://shop.test/", LoadOptions::default())
            .unwrap_or_else(|e| panic!("{e}"));
        let r = find(&tab.observe(), "textbox", "Login");
        assert!(tab.act(Action::Type(r, value.into())).is_err());
        let view = tab.observe();
        assert!(
            !view.contains("edited") && !view.contains("•••") && !view.contains("sample"),
            "{view}"
        );
    }
}

#[test]
fn rejected_password_edits_are_absent_on_replay() {
    let rec = Recording::new(Replay::new(site(vec![html(
        "https://shop.test/login",
        r#"<form onsubmit="document.title='submitted'"><input type=password aria-label=Password oninput="document.title='edited'"></form>"#,
    )])));
    {
        let session = Session::new(&rec);
        let mut tab = session
            .open("https://shop.test/login", LoadOptions::default())
            .unwrap_or_else(|e| panic!("{e}"));
        let r = find(&tab.observe(), "textbox", "Password");
        tab.act(Action::Click(r)).unwrap_or_else(|e| panic!("{e}"));
        let steps = rec.log().steps.len();
        assert!(matches!(
            tab.act(Action::Paste(None, "test-rejected".into())),
            Err(ActionError::PasswordRequiresSecret)
        ));
        assert_eq!(rec.log().steps.len(), steps);
        let view = tab.observe();
        assert!(
            !view.contains("edited") && !view.contains("submitted") && !view.contains("•••"),
            "{view}"
        );
        tab.act(Action::Wait(1)).unwrap_or_else(|e| panic!("{e}"));
    }
    let log = rec.log();
    let last = log.steps.len() - 1;
    let again = Recording::resume(log.clone(), last, Replay::new(log.clone()), true)
        .unwrap_or_else(|e| panic!("{e}"));
    let session = Session::new(&again);
    pageon::replay::rerun(
        &mut pageon::replay::InProcess::new(&session),
        &log.steps,
        last,
        &mut |_, _| {},
    )
    .unwrap_or_else(|e| panic!("{e}"));
}

#[test]
fn diagnostics_redact_before_quoting_or_clipping() {
    let log = site(vec![html(
        "https://shop.test/",
        r#"<input type=password aria-label=Key oninput="console.log('x'.repeat(490)+this.value);throw Error(this.value)">"#,
    )]);
    let env = Secrets::new(Replay::new(log)).with(
        "key",
        Secret::value("PREFIX_77\"SECRET_23").origins(["https://shop.test"]),
    );
    let session = Session::new(&env);
    let mut tab = session
        .open("https://shop.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let field = find(&tab.observe(), "textbox", "Key");
    let action = tab
        .act(Action::Type(field, "secret://key".into()))
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(!format!("{action:?}").contains("PREFIX_77"));
    for mode in [Dump::Console, Dump::Errors] {
        let view = tab.view(mode, Budget::o200k(1000));
        assert!(
            view.contains("secret://key")
                && !view.contains("PREFIX_77")
                && !view.contains("SECRET_23"),
            "{view}"
        );
    }
}

/// Of two secrets where one starts the other, neither leaves its tail behind.
#[test]
fn the_longer_secret_is_redacted_first() {
    let rec = pageon::Recording::new(pageon::Replay::new(common::site(vec![common::html(
        "https://a.test/",
        "<p>key-123-extra and key-123</p>",
    )])));
    rec.redact(["key-123".to_string(), "key-123-extra".to_string()]);
    pageon::load("https://a.test/", &rec, pageon::LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let log = serde_json::to_string(&rec.log()).unwrap_or_default();
    assert!(
        !log.contains("extra") && log.contains("[redacted] and [redacted]"),
        "{log}"
    );
}

#[test]
fn no_part_of_a_long_page_holds_half_a_secret() {
    let line = format!("Your password is {PASSWORD}. ").repeat(400);
    let mut pages = login_site();
    pages.pop();
    pages.push(ex(
        "POST",
        "https://shop.test/session",
        200,
        &[("content-type", "text/html")],
        &format!("<p>{line}</p><p>{}</p>", line.replace(' ', "")),
    ));
    let env = vault(Capture::new(site(pages)));
    let session = Session::new(&env);
    let mut tab = session
        .open("https://shop.test/login", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let field = find(&tab.observe(), "textbox", "Password");
    for action in [
        Action::Type(field, "secret://shop".into()),
        Action::Press("Enter".into()),
    ] {
        tab.act(action).unwrap_or_else(|e| panic!("{e}"));
    }
    for from in (0..60).chain((0..40).map(|n| n * 590)) {
        for kind in [
            Dump::TextPart(from),
            Dump::Markdown(pageon::MarkdownOptions {
                from,
                ..Default::default()
            }),
        ] {
            let part = tab.view(kind, Budget::o200k(120 + from % 50));
            assert!(part.contains("secret://shop"), "{from}: {part}");
            for piece in ["hunter", "ter2", "very", "-secret"] {
                assert!(!part.contains(piece), "{from}: {piece} in {part}");
            }
        }
    }
}

/// The text of a page that was read before the secret was known is not read on.
#[test]
fn a_secret_typed_between_two_parts_is_hidden_in_the_next() {
    let line = format!("<p>The word is {PASSWORD}.</p>").repeat(300);
    let page = format!("<input id=pw type=password aria-label=Password>{line}");
    let env = vault(Replay::new(site(vec![html("https://shop.test/", &page)])));
    let session = Session::new(&env);
    let mut tab = session
        .open("https://shop.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let kinds = |from| {
        let markdown = pageon::MarkdownOptions {
            from,
            ..Default::default()
        };
        [Dump::TextPart(from), Dump::Markdown(markdown)]
    };
    let budget = Budget::o200k(300);
    for kind in [0, 1] {
        for from in [0, 500] {
            let part = tab.view(kinds(from)[kind], budget);
            assert!(part.contains(PASSWORD), "{part}");
        }
    }
    tab.act(
        "type \"Password\" secret://shop"
            .parse()
            .unwrap_or_else(|e| panic!("{e}")),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    for kind in kinds(500) {
        let part = tab.view(kind, budget);
        assert!(part.contains("secret://shop"), "{part}");
        assert!(!part.contains(PASSWORD), "{part}");
    }
}

/// A view cuts a long name, and half a secret would not be found in it.
#[test]
fn a_secret_is_hidden_before_a_text_is_cut() {
    for value in [PASSWORD, "hunter of the far north"] {
        for from in [95, 110, 118] {
            let page = format!(
                "<title>t</title><input id=pw type=password aria-label=Password>\
                 <button onclick=\"const v = 'a'.repeat({from}) + ' ' + pw.value; for (const e of [document.querySelector('title'), b, i, p]) e.textContent = v; n.title = v; x.placeholder = v; s.textContent = 'a'.repeat({from}); s.append(Object.assign(document.createElement('b'), {{textContent: pw.value}})); document.querySelector('summary').textContent = 'a'.repeat({from} - 70) + pw.value\">Go</button>\
                 <button id=b>x</button><h2 id=i>x</h2><p id=p>x</p><button id=n>y</button><input id=x><button id=s>z</button><details><summary>More</summary><p>Text</p></details>"
            );
            let env = Secrets::new(Replay::new(site(vec![html("https://shop.test/", &page)])))
                .with("shop", Secret::value(value).origins(["https://shop.test"]));
            let s = Session::new(env);
            let mut tab = s
                .open("https://shop.test/", LoadOptions::default())
                .unwrap_or_else(|e| panic!("{e}"));
            for a in ["type \"Password\" secret://shop", "click \"Go\""] {
                tab.act(a.parse().unwrap_or_else(|e| panic!("{e}")))
                    .unwrap_or_else(|e| panic!("{a}: {e}"));
            }
            let md = pageon::MarkdownOptions::default();
            for view in [
                tab.observe_full(),
                tab.view(Dump::Markdown(md), Budget::o200k(4000)),
                tab.view(Dump::Ax, Budget::o200k(4000)),
                tab.view(Dump::Tree, Budget::o200k(4000)),
                tab.view(Dump::Boxes, Budget::o200k(4000)),
                tab.view(Dump::Text, Budget::o200k(4000)),
                tab.view(Dump::Html, Budget::o200k(4000)),
                tab.view(Dump::Data, Budget::o200k(4000)),
            ] {
                assert!(!view.contains("hunt"), "{view}");
            }
        }
    }
}

/// 255: what the vault typed is in no step of the history, and no step leads back to it.
#[test]
fn undo_never_brings_a_secret_back() {
    let env = vault(Replay::new(site(vec![html(
        "https://shop.test/login",
        "<input id=pw type=password aria-label=Password><div id=ed contenteditable aria-label=Editor>\
         <p>x</p></div><button onclick=\"pw.value='';pw.type='text'\">Show</button><pre id=seen></pre>\
         <script>document.addEventListener('input', () => seen.textContent += \
         '[' + pw.value.length + ':' + ed.textContent.length + ']')</script>",
    )])));
    let session = Session::new(&env);
    let mut tab = session
        .open("https://shop.test/login", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    tab.observe();
    let mut act = |step: &str| {
        let step = step.parse().unwrap_or_else(|e| panic!("{e}"));
        tab.act(step).unwrap_or_else(|e| panic!("{e}")).to_string()
    };
    let mut seen = vec![
        act("type \"Password\" secret://shop"),
        act("press a"),
        act("press Backspace"),
        // The page empties the field and makes it readable.
        act("click \"Show\""),
        act("click \"Password\""),
    ];
    for key in ["Ctrl+z", "Ctrl+z", "Ctrl+Shift+z", "Ctrl+Shift+z"] {
        seen.push(act(&format!("press {key}")));
    }
    let view = tab.observe_full();
    assert!(view.contains("\"Password\""), "{view}");
    let length = PASSWORD.len();
    let after = view.rsplit_once(&format!("[{length}:1]")).map(|(_, a)| a);
    assert!(after.is_some_and(|a| !a.contains('[')), "{view}");
    for shown in seen.iter().chain([&view]) {
        assert!(!shown.contains(PASSWORD), "{shown}");
    }
}

/// 256: a page that draws a value of the vault on a canvas does not show it to the agent.
#[test]
fn a_secret_drawn_on_a_canvas_is_redacted() {
    let env = vault(Replay::new(site(vec![html(
        "https://shop.test/login",
        "<input id=pw type=password aria-label=Password><canvas id=c width=400 height=200></canvas><script>\
         const g = c.getContext('2d'); g.font = '16px monospace'; pw.addEventListener('input', () => {\
         g.clearRect(0, 0, 400, 200); g.fillText('It is ' + pw.value, 10, 40);\
         [...pw.value].forEach((l, i) => g.fillText(l, 10 + i * 9.6, 120)) })</script>",
    )])));
    let session = Session::new(&env);
    let mut tab = session
        .open("https://shop.test/login", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    tab.observe();
    let step = "type \"Password\" secret://shop".parse();
    tab.act(step.unwrap_or_else(|e| panic!("{e}")))
        .unwrap_or_else(|e| panic!("{e}"));
    let view = tab.observe_full();
    assert!(
        view.contains("drawn-text \"It is ") && !view.contains("hunter2"),
        "{view}"
    );
}
