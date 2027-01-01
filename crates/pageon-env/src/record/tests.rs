use super::*;
use crate::Replay;

#[test]
fn a_recorded_error_is_the_error_it_was() {
    use std::time::Duration;
    for e in [
        NetError::Network("refused".into()),
        NetError::Tls("expired".into()),
        NetError::Timeout(Duration::from_secs(5)),
        NetError::Timeout(Duration::from_millis(1500)),
        NetError::TooLarge(7),
        NetError::Io("denied".into()),
        NetError::NoSuchFile("/a".into()),
        NetError::ReplayMiss("x".into()),
        NetError::Blocked("private".into()),
        NetError::Converter("failed".into()),
        NetError::NoSecret("secret://x".into()),
    ] {
        assert_eq!(recorded_error(&e.to_string()), e);
    }
    let unknown = recorded_error("timed out after a while");
    assert!(matches!(unknown, NetError::Network(_)));
}

#[test]
fn interrupted_save_preserves_the_previous_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.json");
    std::fs::write(&path, "previous").unwrap();
    let rec = Recording::new(Replay::new(site()));
    rec.interrupt();
    assert!(rec.save(&path).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"previous");
}

#[test]
fn encoded_limit_includes_redaction_escaping_and_newline() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.json");
    let rec = Recording::new(Replay::new(site()));
    let mut edited = step("click e1", "hash");
    edited.input = serde_json::json!({"values": ["a\"b", "\n"]});
    edited.view = "a\"b".into();
    rec.step(edited);
    rec.redact(["a\"b".into()]);
    let log = rec.log();
    assert_eq!(log.steps[0].input["values"][0], "[redacted]");
    assert_eq!(log.steps[0].view, "[redacted]");
    let size = serde_json::to_vec(&log).unwrap().len() + 1;
    std::fs::write(&path, "previous").unwrap();
    let err = rec.save_with_limit(&path, size - 1).unwrap_err();
    assert!(err.to_string().contains("encoded recording exceeds"));
    assert_eq!(std::fs::read(&path).unwrap(), b"previous");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    rec.save_with_limit(&path, size).unwrap();
    assert_eq!(std::fs::read(&path).unwrap().len(), size);
    assert_eq!(Log::load(&path).unwrap(), log);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(rec.save(link).is_err());
    }
}

/// What a server echoes of a secret is out of the log in each spelling, also in a body
/// that is no text.
#[test]
fn an_echoed_secret_is_out_of_the_log() {
    use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
    let secret = "hunter2/ü &x";
    let mut binary = vec![0u8, 255, 1];
    binary.extend_from_slice(secret.as_bytes());
    binary.push(0);
    let mut log = site();
    log.exchanges[0].body = Some(format!(
        "{secret} {} {} {}",
        STANDARD.encode(format!("ada:{secret}")),
        URL_SAFE_NO_PAD.encode(secret),
        "hunter2%2F%C3%BC%20%26x",
    ));
    log.exchanges[1].body = None;
    log.exchanges[1].body_base64 = Some(STANDARD.encode(&binary));
    let log = Recording::<Replay>::snapshot(log, &[secret.into()]);
    let text = log.exchanges[0].body.clone().unwrap();
    for part in ["hunter2", "aHVudGVy", "dW50ZXIy", "odW50"] {
        assert!(!text.contains(part), "{part} in {text}");
    }
    let kept = STANDARD
        .decode(log.exchanges[1].body_base64.clone().unwrap())
        .unwrap();
    assert_eq!(kept.len(), binary.len());
    assert!(memchr::memmem::find(&kept, b"hunter2").is_none());
    assert_eq!(kept[..3], binary[..3]);
}

fn site() -> Log {
    let page = |url: &str, body: &str| Exchange {
        method: "GET".into(),
        url: url.into(),
        status: 200,
        body: Some(body.into()),
        ..Exchange::default()
    };
    Log {
        exchanges: vec![
            page("https://a.test/", "one"),
            page("https://a.test/2", "two"),
        ],
        clock: (0..10).collect(),
        random: (0..10).collect(),
        ..Log::default()
    }
}

fn step(action: &str, hash: &str) -> Step {
    Step {
        action: action.into(),
        hash: hash.into(),
        view: format!("view {hash}"),
        ..Step::default()
    }
}

/// Records a two-step episode over a replay of `site()`.
fn recorded() -> Log {
    let rec = Recording::new(Replay::new(site()));
    rec.fetch(&Request::get("https://a.test/")).unwrap();
    rec.now_ms().unwrap();
    rec.step(step("open https://a.test/", "h0"));
    rec.fetch(&Request::get("https://a.test/2")).unwrap();
    rec.random_u64().unwrap();
    rec.step(step("click e1", "h1"));
    rec.log()
}

/// A window's requests belong to the step that opened it, and are served with it. A step
/// that opened none when it was recorded opens none when it is re-run.
#[test]
fn a_window_loads_with_its_step() {
    let mut two = site();
    two.exchanges.truncate(2);
    let rec = Recording::new(Replay::new(two));
    rec.fetch(&Request::get("https://a.test/")).unwrap();
    rec.step(step("open https://a.test/", "h0"));
    assert!(rec.window_loads());
    rec.step(step("click e1", "h1"));
    rec.fetch(&Request::get("https://a.test/2")).unwrap();
    rec.window_loaded(Vec::new());
    let log = rec.log();
    assert_eq!(log.steps[1].at.exchanges, 2);
    for upto in [0, 1] {
        let r = Recording::resume(log.clone(), upto, Nothing, true).unwrap();
        r.fetch(&Request::get("https://a.test/")).unwrap();
        r.step(step("open https://a.test/", "h0"));
        assert!(!r.window_loads());
        if upto == 1 {
            r.step(step("click e1", "h1"));
            assert!(r.window_loads() && r.replaying());
            r.fetch(&Request::get("https://a.test/2")).unwrap();
            r.window_loaded(Vec::new());
        }
        assert!(!r.replaying() && r.divergence().is_none());
    }
    let r = Recording::resume(log, 1, Nothing, true).unwrap();
    r.fetch(&Request::get("https://a.test/")).unwrap();
    r.step(step("open https://a.test/", "h0"));
    r.step(step("click e1", "h1"));
    r.window_loaded(Vec::new());
    assert!(r.divergence().is_some());
}

#[test]
fn header_variants_are_not_interchangeable() {
    let mut fixture = site();
    fixture.exchanges[0]
        .headers
        .push(("vary".into(), "Accept-Language".into()));
    let mut req = Request::get("https://a.test/");
    req.headers.push(("Accept-Language".into(), "en".into()));
    let rec = Recording::new(Replay::new(fixture));
    rec.fetch(&req).unwrap();
    rec.step(step("open", "h"));
    let log = rec.log();
    for name in ["accept-language", "accept", "content-type"] {
        let r = Recording::resume(log.clone(), 0, Nothing, true).unwrap();
        let mut changed = req.clone();
        changed.headers.push((name.into(), "private-marker".into()));
        assert!(r.fetch(&changed).is_err(), "{name}");
        assert!(!r.divergence().unwrap().detail.contains("private-marker"));
    }
}

#[test]
fn removing_an_entire_step_does_not_finalize_a_prefix() {
    let mut log = recorded();
    log.steps.pop();
    log.exchanges.pop();
    log.random.clear();
    assert!(Recording::resume(log, 0, Nothing, true).is_err());
}

#[test]
fn source_identity_is_exact_and_private() {
    let mut req = Request::get("https://a.test/");
    req.source.origin = "https://private-marker.test".into();
    req.source.destination = "fetch".into();
    req.source.frame = 2;
    req.source.generation = 3;
    let rec = Recording::new(Replay::new(site()));
    rec.fetch(&req).unwrap();
    rec.step(step("open", "h"));
    let log = rec.log();
    assert!(
        !serde_json::to_string(&log)
            .unwrap()
            .contains("private-marker")
    );
    for field in 0..4 {
        let mut changed = req.clone();
        match field {
            0 => changed.source.origin.clear(),
            1 => changed.source.frame += 1,
            2 => changed.source.generation += 1,
            _ => changed.source.destination = "xhr".into(),
        }
        let r = Recording::resume(log.clone(), 0, Nothing, true).unwrap();
        assert!(r.fetch(&changed).is_err());
        assert_eq!(
            r.divergence().unwrap().detail,
            "GET https://a.test/: the request context or headers is not the recorded one"
        );
    }
}

#[test]
fn labelled_binary_requests_never_persist_secret_material() {
    let rec = Recording::new(Replay::new(site()));
    let mut req = Request::get("https://a.test/");
    req.labels.push("secret:private-marker".into());
    req.body = b"\xffprivate-marker".to_vec();
    rec.fetch(&req).unwrap();
    rec.step(step("open", "h"));
    let log = rec.log();
    assert!(log.exchanges[0].request_body_base64.is_none());
    assert_eq!(log.exchanges[0].identity.as_deref(), Some("withheld"));
    assert!(
        !serde_json::to_string(&log)
            .unwrap()
            .contains("private-marker")
    );
    assert!(Recording::resume(log, 0, Nothing, true).is_err());
}

#[test]
fn insufficient_identity_fails_before_playback() {
    let mut log = recorded();
    log.exchanges[0].identity = Some("private-marker".into());
    assert!(
        matches!(Recording::resume(log, 1, Nothing, true),Err(e) if !e.contains("private-marker"))
    );
}

/// What the recorder writes, it reads: a request that sent a header its response varies
/// on (Next.js `RSC`, `X-Requested-With`, and `*`), and one still on its way at the end.
#[test]
fn varied_headers_and_pending_requests_replay() {
    struct Pending;
    impl Env for Pending {
        fn fetch(&self, _: &Request) -> Result<Response, NetError> {
            Ok(Response {
                status: 200,
                headers: vec![("vary".into(), "RSC, X-Requested-With, *".into())],
                body: b"flight".to_vec(),
                cache: crate::CacheUse::Network,
            })
        }
        fn now_ms(&self) -> Result<u64, NetError> {
            Ok(1000)
        }
        fn random_u64(&self) -> Result<u64, NetError> {
            Ok(7)
        }
        fn begin(&self, _: &Request, _: u64) -> Option<crate::Begun> {
            Some(crate::Begun::Ticket(1))
        }
    }
    let mut rsc = Request::get("https://a.test/page?_rsc=1");
    rsc.headers.push(("RSC".into(), "1".into()));
    let rec = Recording::new(Pending);
    assert_eq!(rec.fetch(&rsc).unwrap().body, b"flight");
    let mut late = Request::get("https://a.test/late");
    late.method = "POST".into();
    late.body = b"sent".to_vec();
    assert!(matches!(
        rec.begin(&late, 1000),
        Some(crate::Begun::Ticket(1))
    ));
    rec.step(step("open https://a.test/", "h0"));
    let log = rec.log();
    assert_eq!(log.exchanges.len(), 2);
    let r = Recording::resume(log, 0, Nothing, true).unwrap();
    assert_eq!(r.fetch(&rsc).unwrap().body, b"flight");
    // The request that had no answer has none in the replay: it stays on its way.
    assert!(matches!(
        r.begin(&late, 1000),
        Some(crate::Begun::Ticket(_))
    ));
    assert!(r.arrivals(1000, 5000).answers.is_empty());
    assert!(r.divergence().is_none());
    // The same request without the header is another one.
    let r = Recording::resume(rec.log(), 0, Nothing, true).unwrap();
    assert!(
        r.fetch(&Request::get("https://a.test/page?_rsc=1"))
            .is_err()
    );
}

#[test]
fn posts_find_their_answer_in_any_order_and_stop_on_a_difference() {
    for count in [10, 1000] {
        let mut post = Request::get("https://a.test/?x=1&x=2");
        post.method = "POST".into();
        let mut log = recorded();
        log.steps.truncate(1);
        log.steps[0].at.exchanges = count;
        log.exchanges = (0..count)
            .map(|i| Exchange {
                identity: crate::replay::identity(&post, &[]),
                method: post.method.clone(),
                url: post.url.clone(),
                status: 200,
                request_body: Some(format!("payload-{i}")),
                body: Some(i.to_string()),
                ..Exchange::default()
            })
            .collect();
        log.finish();
        let r = Recording::resume(log.clone(), 0, Nothing, true).unwrap();
        for i in (0..count).rev() {
            post.body = format!("payload-{i}").into_bytes();
            assert_eq!(r.fetch(&post).unwrap().body, i.to_string().as_bytes());
        }
        r.step(step("open https://a.test/", "h0"));
        assert!(r.divergence().is_none());
        r.rewind(0).unwrap();
        post.body = b"payload-x".to_vec();
        assert!(r.fetch(&post).is_err());
        let d = r.divergence().unwrap();
        assert_eq!(
            d.detail,
            "POST https://a.test/: the request body is not the recorded one"
        );
        assert!(!d.to_string().contains("x=1"), "queries may be private");
        assert!(r.fetch(&post).is_err());
        r.step(step("open https://a.test/", "h0"));
        assert!(r.replaying());
    }
}

#[test]
fn offline_replay_never_borrows_live_entropy_or_time() {
    let r = Recording::resume(recorded(), 0, Nothing, true).unwrap();
    assert_eq!(r.now_ms().unwrap(), 0);
    assert!(r.now_ms().is_err());
    assert!(r.random_u64().is_err());
    assert!(r.divergence().unwrap().detail.ends_with("clock exhausted"));
}

#[test]
fn binary_bodies_and_ordered_queries_are_exact() {
    let mut req = Request::get("https://shop.test/?a=1&a=2");
    req.method = "POST".into();
    req.body = vec![255, 0];
    let mut ex = Exchange {
        method: req.method.clone(),
        url: req.url.clone(),
        request_body_base64: Some("/wA=".into()),
        ..Exchange::default()
    };
    assert!(ex.check_request(&req).is_ok());
    req.url = "https://shop.test/?a=2&a=1".into();
    assert_eq!(ex.check_request(&req), Err("URL"));
    req.url.clone_from(&ex.url);
    req.body.push(1);
    assert_eq!(ex.check_request(&req), Err("request body"));
    ex.method = "PUT".into();
    assert_eq!(ex.check_request(&req), Err("method"));
}

/// A recording leaves the values of credential parameters out: any value fits there, and
/// nothing else may differ. A request with a vault secret is left out whole: none fits.
#[test]
fn a_left_out_credential_fits_any_value() {
    let mut req = Request::get("https://a.test/in?sid=T0kenValue456789&a=1");
    req.method = "POST".into();
    req.body = b"password=hunter22&user=ada".to_vec();
    let mut ex = Exchange {
        method: "POST".into(),
        url: "https://a.test/in?sid=[redacted]&a=1".into(),
        request_body: Some("password=[redacted]&user=ada".into()),
        ..Exchange::default()
    };
    assert_eq!(ex.check_request(&req), Ok(()));
    req.body = b"password=hunter22&user=eve".to_vec();
    assert_eq!(ex.check_request(&req), Err("request body"));
    req.url = "https://a.test/in?sid=T0kenValue456789&a=2".into();
    assert_eq!(ex.check_request(&req), Err("URL"));
    ex.request_body = Some("[redacted]".into());
    req.url.clone_from(&ex.url);
    assert_eq!(ex.check_request(&req), Err("request body"));
    ex.url = "[redacted]".into();
    req.url = "[redacted]".into();
    assert_eq!(ex.check_request(&req), Err("URL"));
}

#[test]
fn requests_cannot_cross_step_boundaries() {
    let r = Recording::resume(recorded(), 1, Nothing, true).unwrap();
    r.step(step("open https://a.test/", "h0"));
    assert_eq!(
        r.divergence().unwrap().detail,
        "GET https://a.test/ was not made"
    );
    let r = Recording::resume(recorded(), 1, Nothing, true).unwrap();
    r.fetch(&Request::get("https://a.test/")).unwrap();
    assert!(r.fetch(&Request::get("https://a.test/2")).is_err());
    assert_eq!(
        r.divergence().unwrap().detail,
        "GET https://a.test/2 is not in the recording"
    );
}

#[test]
fn steps_mark_the_streams() {
    let log = recorded();
    assert_eq!(log.steps.len(), 2);
    assert_eq!(
        log.steps[0].at,
        Cursor {
            exchanges: 1,
            clock: 1,
            random: 0,
            realtime: 0
        }
    );
    assert_eq!(
        log.steps[1].at,
        Cursor {
            exchanges: 2,
            clock: 1,
            random: 1,
            realtime: 0
        }
    );
    // Old files (no steps) still load.
    let old: Log = serde_json::from_str(
        r#"{"version":1,"user_agent":"x","exchanges":[],"clock":[],"random":[]}"#,
    )
    .unwrap();
    assert!(old.steps.is_empty());
}

struct Nothing;
impl Env for Nothing {
    fn fetch(&self, _: &Request) -> Result<Response, NetError> {
        panic!("no egress while serving")
    }
    fn now_ms(&self) -> Result<u64, NetError> {
        Ok(1000)
    }
    fn random_u64(&self) -> Result<u64, NetError> {
        Ok(7)
    }
}

#[test]
fn resuming_and_rewinding_keep_the_original_buffers() {
    let log = recorded();
    let body = log.exchanges[0].body.as_ref().unwrap().as_ptr();
    let view = log.steps[0].view.as_ptr();
    let r = Recording::resume(log, 1, Nothing, true).unwrap();
    r.fetch(&Request::get("https://a.test/")).unwrap();
    r.step(step("open https://a.test/", "h0"));
    r.rewind(0).unwrap();
    let kept = r.log.borrow();
    assert_eq!(kept.exchanges[0].body.as_ref().unwrap().as_ptr(), body);
    assert_eq!(kept.steps[0].view.as_ptr(), view);
    assert_eq!(kept.complete, Some(kept.counts()));
}

#[test]
fn requests_after_the_last_step_stay_and_hinder_no_replay() {
    let r = Recording::new(crate::Replay::new(recorded()));
    r.fetch(&Request::get("https://a.test/")).unwrap();
    r.step(step("open https://a.test/", "h0"));
    r.fetch(&Request::get("https://a.test/2")).unwrap();
    let log = r.log();
    assert_eq!(log.exchanges.len(), 2);
    // A step back and its end by the user leave them there.
    r.rewind(0).unwrap();
    r.cancel();
    assert_eq!(r.log(), log);
    let again = Recording::resume(log, 0, Nothing, true).unwrap();
    again.fetch(&Request::get("https://a.test/")).unwrap();
    again.step(step("open https://a.test/", "h0"));
    assert!(again.divergence().is_none() && !again.replaying());
}

#[test]
fn resume_serves_checks_then_records() {
    let r = Recording::resume(recorded(), 1, Nothing, true).unwrap();
    assert!(r.replaying());
    assert_eq!(
        r.fetch(&Request::get("https://a.test/")).unwrap().body,
        b"one"
    );
    assert_eq!(r.now_ms().unwrap(), 0);
    r.step(step("open https://a.test/", "h0"));
    r.fetch(&Request::get("https://a.test/2")).unwrap();
    r.step(step("click e1", "h1"));
    assert!(r.divergence().is_none());
    assert!(!r.replaying(), "all steps re-run: recording on");
    assert_eq!(r.now_ms().unwrap(), 1000, "live after the last step");
    r.step(step("click e2", "h2"));
    assert_eq!(r.len(), 3);
}

#[test]
fn a_paused_recording_keeps_nothing() {
    let r = Recording::new(Nothing);
    r.now_ms().unwrap();
    let before = r.log();
    r.pause(true);
    assert_eq!(r.now_ms().unwrap(), 1000);
    assert_eq!(r.random_u64().unwrap(), 7);
    r.step(step("click e1", "h1"));
    r.pause(false);
    assert_eq!(r.log(), before, "a lookahead leaves no trace");
    r.random_u64().unwrap();
    assert_eq!(r.log().random, [7]);
}

#[test]
fn divergences_name_step_and_kind() {
    // A different page.
    let r = Recording::resume(recorded(), 1, Nothing, true).unwrap();
    r.fetch(&Request::get("https://a.test/")).unwrap();
    r.step(step("open https://a.test/", "XX"));
    let d = r.divergence().unwrap();
    assert_eq!((d.step, d.kind), (0, Kind::Page));
    assert_eq!(d.diff(), ["- view h0", "+ view XX"]);
    // A request the recording lacks.
    let r = Recording::resume(recorded(), 1, Nothing, true).unwrap();
    r.fetch(&Request::get("https://a.test/")).unwrap();
    r.step(step("open https://a.test/", "h0"));
    assert!(r.fetch(&Request::get("https://a.test/new")).is_err());
    let d = r.divergence().unwrap();
    assert_eq!((d.step, d.kind), (1, Kind::Request));
    assert_eq!(d.detail, "GET https://a.test/new is not in the recording");
    // A different action.
    let r = Recording::resume(recorded(), 1, Nothing, true).unwrap();
    r.fetch(&Request::get("https://a.test/")).unwrap();
    r.step(step("open https://a.test/", "h0"));
    r.fetch(&Request::get("https://a.test/2")).unwrap();
    r.step(step("click e9", "h1"));
    assert_eq!(r.divergence().unwrap().kind, Kind::Action);
}

#[test]
fn rewind_cuts_and_cancel_keeps_checked_steps() {
    let r = Recording::new(Replay::new(site()));
    *r.log.borrow_mut() = recorded();
    r.rewind(0).unwrap();
    assert_eq!(r.len(), 1, "later steps are gone");
    assert_eq!(r.log().exchanges.len(), 1);
    r.fetch(&Request::get("https://a.test/")).unwrap();
    r.step(step("open https://a.test/", "h0"));
    assert!(!r.replaying());
    assert!(r.rewind(5).unwrap_err().contains("steps 0 to 0"));
    // A failed resume, cancelled: back to recording.
    let r = Recording::resume(recorded(), 1, Replay::new(site()), true).unwrap();
    r.fetch(&Request::get("https://a.test/")).unwrap();
    r.step(step("open https://a.test/", "h0"));
    r.cancel();
    assert!(!r.replaying());
    assert_eq!(r.len(), 1);
}

#[test]
fn a_cancelled_rewind_gives_the_recording_back() {
    let r = Recording::new(Replay::new(site()));
    *r.log.borrow_mut() = recorded();
    let before = r.log();
    r.rewind(0).unwrap();
    assert!(r.fetch(&Request::get("https://a.test/else")).is_err());
    r.cancel();
    assert!(!r.replaying());
    assert_eq!(r.log().steps, before.steps);
    assert_eq!(r.log().exchanges, before.exchanges);
    assert!(r.log().validate().is_ok());
}

/// Two answers in one millisecond, the later request's first: the page looked twice.
#[test]
fn a_millisecond_keeps_its_order() {
    let entry = |path: &str, poll| Exchange {
        method: "GET".into(),
        url: format!("https://a.test/{path}"),
        status: 200,
        body: Some(path.into()),
        ms: Some(5),
        poll,
        ..Exchange::default()
    };
    let r = Recording::new(Replay::new(Log {
        exchanges: vec![entry("a", 2), entry("b", 0), entry("c", 1)],
        ..Log::default()
    }));
    let play = |r: &Recording<Replay>, wait| {
        for path in ["a", "b", "c"] {
            r.begin(&Request::get(format!("https://a.test/{path}")), 0);
        }
        let mut came = Vec::new();
        for (now, wait) in [(0, 0), (0, wait), (5, 0), (5, 9), (5, 0)] {
            let a = r.arrivals(now, wait);
            let bodies = a.answers.into_iter().map(|(_, r)| r.unwrap().body);
            came.push(bodies.collect::<Vec<_>>().concat());
        }
        r.step(step("open", "h"));
        came
    };
    // Whether the wait ends in that millisecond or later.
    for wait in [5, 9] {
        assert_eq!(play(&r, wait), [&b""[..], b"b", b"c", b"a", b""]);
        r.rewind(0).unwrap();
    }
}

/// Answers come live one by one, in another order than the requests; a resume gives them
/// in that order and as late, and keeps those that come after its last step.
#[test]
fn answers_come_as_late_as_they_were_recorded() {
    let ask = |r: &Recording<Replay>, path: &str, now| match r
        .begin(&Request::get(format!("https://a.test/{path}")), now)
    {
        Some(crate::Begun::Ticket(t)) => t,
        other => panic!("{path}: {other:?}"),
    };
    let entry = |path: &str, ms| Exchange {
        method: "GET".into(),
        url: format!("https://a.test/{path}"),
        status: 200,
        body: Some(path.into()),
        ms: Some(ms),
        ..Exchange::default()
    };
    let live = Replay::new(Log {
        exchanges: vec![
            entry("a", 30),
            entry("b", 10),
            entry("c", 30),
            entry("now", 0),
            entry("late", 500),
        ],
        ..Log::default()
    });
    let r = Recording::new(live);
    let play = |r: &Recording<Replay>| {
        let mut names = std::collections::HashMap::new();
        for path in ["a", "b", "c", "now", "late"] {
            names.insert(ask(r, path, 100), path);
        }
        let mut came = Vec::new();
        let mut now = 100;
        for _ in 0..3 {
            let a = r.arrivals(now, 200);
            now += a.waited_ms;
            came.extend(a.answers.iter().map(|(t, _)| (names[t], now)));
        }
        r.step(step("open", "h"));
        let a = r.arrivals(now, 1000);
        came.extend(a.answers.iter().map(|(t, _)| (names[t], now + a.waited_ms)));
        came
    };
    let first = play(&r);
    assert_eq!(
        first,
        [
            ("now", 100),
            ("b", 110),
            ("a", 130),
            ("c", 130),
            ("late", 600)
        ]
    );
    r.rewind(0).unwrap();
    assert_eq!(play(&r), first);
    assert!(r.divergence().is_none() && !r.replaying());
}

#[test]
fn a_refused_request_is_refused_again_in_the_same_words() {
    let r = Recording::new(Replay::new(site()));
    let req = Request::get("https://other.test/x");
    r.refused(&req, "not in the allowed sites");
    let open = crate::StreamCall::Open {
        req: Request::get("wss://other.test/"),
        kind: crate::StreamKind::WebSocket,
    };
    r.refused_stream(&open, "no sockets");
    r.step(step("open", "h"));
    r.rewind(0).unwrap();
    assert_eq!(
        r.fetch(&req).unwrap_err().to_string(),
        "blocked: not in the allowed sites"
    );
    assert_eq!(
        r.stream(&open).unwrap_err().to_string(),
        "blocked: no sockets"
    );
    r.step(step("open", "h"));
    assert!(r.divergence().is_none() && !r.replaying());
}

/// The file never holds a request with a secret; the session itself can go back past it.
#[test]
fn a_session_resets_past_a_typed_secret() {
    let mut log = site();
    log.exchanges[0].method = "POST".into();
    let r = Recording::new(Replay::new(log));
    let mut req = Request::get("https://a.test/");
    req.method = "POST".into();
    req.body = b"password=hunter2".to_vec();
    req.labels.push("secret:shop".into());
    r.fetch(&req).unwrap();
    r.step(step("click e3", "h"));
    r.rewind(0).unwrap();
    r.fetch(&req).unwrap();
    r.step(step("click e3", "h"));
    assert!(r.divergence().is_none());
    r.rewind(0).unwrap();
    req.body = b"password=hunter3".to_vec();
    assert!(r.fetch(&req).is_err());
    let d = r.divergence().unwrap().to_string();
    assert!(d.contains("a request with a secret is not in the recording"));
    assert!(!serde_json::to_string(&r.log()).unwrap().contains("hunter"));
}

/// P-08: cookie values a server set do not reach a saved recording; the cookie,
/// its name and attributes do.
#[test]
fn cookie_values_are_not_recorded() {
    let mut log = site();
    log.exchanges[0].headers.push((
        "set-cookie".into(),
        "sid=s3cr3t-session; Path=/; HttpOnly".into(),
    ));
    log.exchanges[0]
        .headers
        .push(("Set-Cookie".into(), "theme=dark".into()));
    log.exchanges[0]
        .headers
        .push(("Set-Cookie".into(), "tok=abc; HTTPONLY".into()));
    let rec = Recording::new(crate::Replay::new(log));
    let _ = rec.fetch(&Request::get("https://a.test/"));
    let saved = serde_json::to_string(&rec.log()).unwrap_or_default();
    assert!(!saved.contains("s3cr3t-session"), "{saved}");
    assert!(
        saved.contains("sid=pageon-redacted; Path=/; HttpOnly"),
        "{saved}"
    );
    assert!(
        saved.contains("theme=dark"),
        "script-visible cookies stay: {saved}"
    );
    assert!(saved.contains("tok=pageon-redacted; HTTPONLY"), "{saved}");
}

/// Scripts and styles are recorded as they came (a replay runs them exactly); credential
/// parameters in a page's text are redacted.
#[test]
fn code_is_recorded_as_it_came() {
    let js = "e7=1;this.initializeSessionAttributes=function(e){};u='/r?token=abcdef123456'";
    let mut log = site();
    log.exchanges[0].body = Some("<a href='/r?token=abcdef123456'>x</a>".into());
    log.exchanges[1].body = Some(js.into());
    log.exchanges[1].headers.push((
        "Content-Type".into(),
        "text/javascript; charset=utf-8".into(),
    ));
    let rec = Recording::new(crate::Replay::new(log));
    let _ = rec.fetch(&Request::get("https://a.test/"));
    let _ = rec.fetch(&Request::get("https://a.test/2"));
    let saved = rec.log();
    assert_eq!(
        saved.exchanges[0].body.as_deref(),
        Some("<a href='/r?token=[redacted]'>x</a>")
    );
    assert_eq!(saved.exchanges[1].body.as_deref(), Some(js));
}

/// An in-memory recording stops for good past its body limit.
#[test]
fn a_body_limit_stops_the_recording() {
    let rec = Recording::new(crate::Replay::new(site())).with_body_limit(2);
    let _ = rec.fetch(&Request::get("https://a.test/"));
    assert!(rec.truncated());
    rec.pause(false);
    let _ = rec.fetch(&Request::get("https://a.test/2"));
    let log = rec.log();
    assert!(log.truncated && log.exchanges.is_empty(), "{log:?}");
}
