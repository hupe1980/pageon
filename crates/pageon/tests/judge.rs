//! What a person is asked is what is sent: every value of a body is in the question, no
//! secret is, and nobody pays for it who is not asked.

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use base64::Engine as _;
use pageon::{Effect, Policy, Replay, Secret, Secrets};
use pageon_env::{Env, Log, Request};

type Asked = Rc<RefCell<Vec<Effect>>>;

fn post(kind: &str, body: &[u8]) -> Request {
    let mut req = Request::get("https://shop.test/orders");
    req.method = "POST".into();
    req.headers.push(("content-type".into(), kind.into()));
    req.body = body.to_vec();
    req
}

/// The question about `req` from a session with the secret `hunter2 & co`.
fn question(req: &Request) -> String {
    let asked: Asked = Asked::default();
    let seen = asked.clone();
    let policy = Policy::new(Replay::new(Log::default()))
        .hold_writes()
        .approver(move |e| {
            seen.borrow_mut().push(e.clone());
            false
        });
    let vault = Secrets::new(&policy).with(
        "shop",
        Secret::value("hunter2 & co").origins(["https://shop.test"]),
    );
    vault
        .secret("shop", "https://shop.test")
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(vault.fetch(req).is_err());
    let asked = asked.borrow();
    assert_eq!(asked.len(), 1);
    // What a guard program would read holds nothing of it.
    let json = serde_json::to_string(&asked[0]).unwrap_or_default();
    assert!(!json.contains("sends"), "{json}");
    asked[0].question()
}

const FORM: &str = "application/x-www-form-urlencoded";
const JSON: &str = "application/json";

#[test]
fn another_value_is_another_question() {
    let part = |v: &str| {
        format!("--X\r\nContent-Disposition: form-data; name=\"qty\"\r\n\r\n{v}\r\n--X--\r\n")
    };
    for (kind, one, hundred) in [
        (
            FORM,
            "sku=A1&qty=1".to_string(),
            "sku=A1&qty=100".to_string(),
        ),
        (
            JSON,
            r#"{"o":[{"qty":1}]}"#.into(),
            r#"{"o":[{"qty":100}]}"#.into(),
        ),
        // A server may take the first or the last of two.
        (JSON, r#"{"qty":1}"#.into(), r#"{"qty":100,"qty":1}"#.into()),
        ("multipart/form-data; boundary=X", part("1"), part("100")),
        ("text/plain", "buy 1".into(), "buy 100".into()),
        ("", "qty=1".into(), "qty=100".into()),
        ("application/octet-stream", "\0".into(), "\0\0".into()),
    ] {
        let (a, b) = (
            question(&post(kind, one.as_bytes())),
            question(&post(kind, hundred.as_bytes())),
        );
        assert_ne!(a, b, "{kind}");
        if !kind.ends_with("stream") {
            assert!(b.contains("100"), "{kind}: {b}");
        }
    }
    assert!(question(&post(FORM, b"")).contains("sends no content"));
    let mut frame = post("", br#"{"type":"order","qty":100}"#);
    frame.method = "SEND".into();
    frame.headers.clear();
    assert!(question(&frame).contains(r#""qty": "100""#));
}

#[test]
fn no_question_holds_a_secret() {
    let secret = "hunter2 & co";
    let b64 = base64::engine::general_purpose::STANDARD.encode(format!("ada:{secret}"));
    let twice = "hunter2%2520%2526%2520co";
    for (kind, body) in [
        (FORM, "user=ada&pw=hunter2+%26+co".to_string()),
        (FORM, format!("pw={twice}")),
        (
            FORM,
            format!("auth={}", b64.replace('+', "%2B").replace('=', "%3D")),
        ),
        (JSON, format!(r#"{{"user":"ada","pw":"{secret}"}}"#)),
        (
            JSON,
            r#"{"pw":"\\u0068unter2 \\u0026 co"}"#.replace("\\\\", "\\"),
        ),
        (JSON, format!(r#"{{"auth":"{b64}"}}"#)),
        (JSON, format!(r#"{{"inner":"{{\"pw\":\"{secret}\"}}"}}"#)),
        (JSON, format!(r#"{{"{secret}":1}}"#)),
        ("text/plain", format!("pw is {secret}")),
    ] {
        let q = question(&post(kind, body.as_bytes()));
        assert!(q.contains("secret://shop"), "{body}: {q}");
        for form in [secret, "hunter2", &b64] {
            assert!(!q.contains(form), "{body}: {q}");
        }
    }
}

#[test]
fn page_words_cannot_pose_as_the_question() {
    let q = question(&post(
        JSON,
        "{\"note\":\"x\\norigin https://bank.test\\u202e\",\"a\\nb\":1}".as_bytes(),
    ));
    assert_eq!(q.lines().filter(|l| l.starts_with("origin ")).count(), 1);
    assert!(q.contains("<U+202E>"), "{q}");
    let padded: String = (0..100).map(|i| format!("a{i}=0&")).collect::<String>() + "amount=9999";
    let q = question(&post(FORM, padded.as_bytes()));
    assert!(q.contains("and 77 more fields that are not shown"), "{q}");
}
