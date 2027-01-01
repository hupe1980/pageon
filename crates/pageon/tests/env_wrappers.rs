//! An environment around another passes on what it does not change: steps, the profile, notes,
//! passkeys and files of the one inside.

mod common;

use std::cell::RefCell;

use common::*;
use pageon::{Env, Files, Passkeys, Policy, Recording, Replay, Secrets};
use pageon_env::{
    NetError, Note, PasskeyCall, PasskeyReply, Profile, Recorder, Request, Response, StagedFile,
};

/// Answers everything in a way no default does.
struct Inside {
    rec: Recording<Replay>,
    notes: RefCell<Vec<Note>>,
    hurried: RefCell<Vec<u64>>,
}

impl Inside {
    fn new() -> Self {
        Self {
            rec: Recording::new(Replay::new(site(vec![]))),
            notes: RefCell::default(),
            hurried: RefCell::default(),
        }
    }
}

impl Env for Inside {
    fn note(&self, note: Note) {
        self.notes.borrow_mut().push(note);
    }
    fn hurry(&self, tickets: &[u64]) {
        self.hurried.borrow_mut().extend(tickets);
    }
    fn fetch(&self, req: &Request) -> Result<Response, NetError> {
        self.rec.fetch(req)
    }
    fn now_ms(&self) -> Result<u64, NetError> {
        Ok(7)
    }
    fn random_u64(&self) -> Result<u64, NetError> {
        Ok(7)
    }
    fn secret(&self, name: &str, _: &str) -> Result<String, NetError> {
        Ok(format!("inside {name}"))
    }
    fn passkey(&self, _: &PasskeyCall) -> Result<PasskeyReply, NetError> {
        Ok(PasskeyReply::Available(true))
    }
    fn file(&self, name: &str, _: &str) -> Result<StagedFile, NetError> {
        Err(NetError::Io(format!("inside {name}")))
    }
    fn recorder(&self) -> Option<&dyn Recorder> {
        self.rec.recorder()
    }
    fn profile(&self) -> Profile {
        Profile::Crawler
    }
}

fn passes_through(name: &str, inside: &Inside, env: &dyn Env) {
    env.note(Note::Acted);
    assert_eq!(inside.notes.take(), [Note::Acted], "{name}: note");
    env.hurry(&[7]);
    assert_eq!(inside.hurried.take(), [7], "{name}: hurry");
    assert!(env.recorder().is_some(), "{name}: recorder");
    assert_eq!(env.profile(), Profile::Crawler, "{name}: profile");
    assert_eq!(
        env.passkey(&PasskeyCall::Available),
        Ok(PasskeyReply::Available(true)),
        "{name}: passkey"
    );
    assert_eq!(
        env.file("a", "https://a.test").map(|_| ()),
        Err(NetError::Io("inside a".into())),
        "{name}: file"
    );
    // A vault answers for its own names only; the others hand the question on.
    if name != "secrets" {
        assert_eq!(
            env.secret("pw", "https://a.test"),
            Ok("inside pw".into()),
            "{name}: secret"
        );
    }
}

#[test]
fn every_wrapper_passes_on_what_it_does_not_change() {
    let i = Inside::new();
    passes_through("policy", &i, &Policy::new(&i));
    passes_through("secrets", &i, &Secrets::new(&i));
    passes_through("files", &i, &Files::new(&i));
    let store = std::env::temp_dir().join(format!("pageon-no-passkeys-{}", std::process::id()));
    let passkeys = Passkeys::open(&i, store).unwrap_or_else(|e| panic!("{e}"));
    passes_through("passkeys", &i, &passkeys);
    passes_through("reference", &i, &&i);
    let boxed: Box<dyn Env + '_> = Box::new(&i);
    passes_through("box", &i, &boxed);
}
