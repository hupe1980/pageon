//! The memory of events, used again when no script holds them.
//!
//! An event is an entry of the realm's slab and an object for scripts. The entry keeps the
//! object only until the task that made or dispatched the event is over: later nothing in here
//! asks for it, except a script that dispatches the event again and so hands the object over
//! ([`hold`]). A `FinalizationRegistry` of the engine then tells when the object is gone
//! ([`forget`]), and the entry is free. (V8's weak handles do not work in an isolate that is
//! used under a lock.)

use crate::cv::{Cx, Obj};
use crate::realm::{Slot, State};

/// Events with an object are looked at in groups of this size: a page that makes fewer pays
/// nothing.
const GROUP: usize = 1_000;

/// Frees the events without an object and lets go of the objects of the others. Runs between
/// tasks.
pub(crate) fn look(cx: &mut Cx<'_, '_, '_>) {
    let mut gone = Vec::new();
    {
        let st = &mut *cx.st();
        if st.loose.is_empty() {
            return;
        }
        let State {
            slab, free, loose, ..
        } = st;
        loose.retain(|&id| {
            let e = &mut slab[id as usize];
            let unused = e.wrappers.is_empty() && !e.watched;
            if unused {
                e.slot = Slot::Free;
                free.push(id);
            }
            !unused
        });
        if loose.len() < GROUP {
            return;
        }
        loose.retain(|&id| {
            let e = &mut slab[id as usize];
            if matches!(&e.slot, Slot::Event(e) if e.dispatching) {
                return true;
            }
            // One that a protocol client's world saw too stays.
            if let [(0, _)] = e.wrappers[..]
                && let Some((_, o)) = e.wrappers.pop()
                && !std::mem::replace(&mut e.watched, true)
            {
                gone.push((o, id));
            }
            false
        });
    }
    cx.realm.shared.borrow_mut().drop_events = true;
    cx.in_world(0, |cx| {
        let mut list = Vec::with_capacity(gone.len() * 2);
        for (o, id) in &gone {
            list.push(v8::Local::new(cx.scope, o).into());
            list.push(v8::Integer::new_from_unsigned(cx.scope, *id).into());
        }
        // Without the helper (the script was stopped) the events stay.
        let _ = crate::dom::bodies::helper(cx, "watch", &list);
    });
}

/// Keeps `v`, the object of the event `o`, again: a script dispatches it once more.
pub(crate) fn hold(cx: &mut Cx<'_, '_, '_>, v: v8::Local<'_, v8::Value>, o: Obj) {
    let (realm, id) = match o {
        Obj::Slab(id) => (cx.realm.clone(), id),
        Obj::Away(realm, id) => match crate::frames::foreign(cx, realm) {
            Ok(realm) => (realm, id),
            Err(_) => return,
        },
        _ => return,
    };
    let mut st = realm.st.borrow_mut();
    let Some(e) = st.slab.get_mut(id as usize) else {
        return;
    };
    if e.watched
        && e.wrappers.is_empty()
        && let Ok(object) = v8::Local::<v8::Object>::try_from(v)
    {
        e.wrappers.push((0, v8::Global::new(cx.scope, object)));
        st.loose.push(id);
    }
}

/// `host.forget(id)`: no script holds the event any more.
pub(crate) fn forget(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    _rv: v8::ReturnValue,
) {
    let (Some((realm, _)), Some(id)) = (
        crate::realm::current(scope),
        args.get(0).uint32_value(scope),
    ) else {
        return;
    };
    let mut st = realm.st.borrow_mut();
    if let Some(e) = st.slab.get_mut(id as usize)
        && e.watched
        && e.wrappers.is_empty()
    {
        e.watched = false;
        e.slot = Slot::Free;
        st.free.push(id);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use crate::engine::{Engine, Limits, RealmConfig};

    #[test]
    fn places_of_events_are_used_again() {
        let mut e = Engine::new(0, 1, Limits::default());
        let dom = pageon_dom::parse_document("<!doctype html>", Default::default());
        let url = url::Url::parse("https://a.test/").unwrap_or_else(|e| panic!("{e}"));
        let realm = e.add_realm(
            Rc::new(RefCell::new(dom)),
            RealmConfig {
                url: url.as_str().into(),
                origin: url.origin().ascii_serialization(),
                navigator: pageon_env::Profile::Agent.navigator(),
                viewport: pageon_layout::Viewport::default(),
                stylesheets: Vec::new(),
                client: pageon_net::Client::top(&url),
                net: Rc::default(),
                accept_dialogs: false,
                crypto_key: [7; 32],
            },
        );
        let run = |e: &mut Engine, src: &str| {
            let h = e
                .evaluate(realm, src)
                .unwrap_or_else(|t| panic!("{}: {src}", t.text));
            let v = e.describe(realm, h, true).unwrap_or_default();
            e.release(h);
            v["value"].clone()
        };
        run(
            &mut e,
            "var told = 0;
             var registry = new FinalizationRegistry(() => told++);
             globalThis.FinalizationRegistry = null; Reflect.apply = null;
             var kept = [], seen = [], t = new EventTarget();
             t.addEventListener('x', (e) => { seen = [e, e.detail]; });
             var make = (n) => { for (let i = 0; i < n; i++) {
               const e = new CustomEvent('x', { detail: [i, 'y'.repeat(100)] });
               t.dispatchEvent(e);
               registry.register(e, i);
               if (i === 5) { e.mark = kept.length; kept.push(e); }
             } }; 0",
        );
        for _ in 0..60 {
            run(&mut e, "make(1000); 0");
            e.settle(1.0, &pageon_env::Replay::new(pageon_env::Log::default()));
        }
        // Of 60,000 events those since the last collection have a place.
        let places = e.realms[realm].1.st.borrow().slab.len();
        assert!(places < 40_000, "{places}");
        // The ones the page kept are what they were, also dispatched again.
        let same = run(
            &mut e,
            "String(kept.length === 60 && kept.every((k, i) => {
               t.dispatchEvent(k);
               return k.mark === i && k.detail[0] === 5 && seen[0] === k && seen[1] === k.detail;
             }))",
        );
        assert_eq!(same, "true");
        // When memory is collected is nothing a page may see: a replay would differ.
        assert_eq!(run(&mut e, "told"), 0);
    }
}
