//! Navigation Timing: `performance.timing`, `performance.navigation` and the timeline's
//! `navigation` entry, on the virtual clock. The network takes no page time, so its points are
//! the time origin; the document's points are when its state changed and its events fired.

use super::events::now;
use crate::cv::{Cx, Obj, R, Value};
use crate::dom::timing::{Entry, hand_to_observers};
use crate::generated::Iface;
use crate::realm::Slot;

/// When a document reached its milestones (ms since the time origin); 0 before. One reached as
/// the clock starts reads [`FIRST`], since scripts take 0 for "not yet".
#[derive(Debug, Clone, Copy, Default)]
pub struct Milestones {
    interactive: f64,
    content: [f64; 2],
    complete: f64,
    load: [f64; 2],
}

impl Milestones {
    /// Of a document that loaded before scripts could run in it.
    pub fn passed() -> Self {
        Self {
            interactive: FIRST,
            content: [FIRST; 2],
            complete: FIRST,
            load: [FIRST; 2],
        }
    }

    /// Whether the document has loaded, with what ran for `load`.
    pub(crate) fn loaded(&self) -> bool {
        self.load[1] > 0.0
    }
}

/// The clock's first step after the origin, at the resolution browsers show.
const FIRST: f64 = 0.1;

/// How the document came to be shown, in Navigation Timing's words.
fn came_by(cx: &Cx<'_, '_, '_>) -> &'static str {
    match cx.st().history.arrival.as_ref().map(|a| a.kind) {
        Some("reload") => "reload",
        Some("traverse") => "back_forward",
        _ => "navigate",
    }
}

/// Notes a `readyState`.
pub(crate) fn state(m: &mut Milestones, state: &str, now: f64) {
    let now = now.max(FIRST);
    match state {
        "interactive" => m.interactive = now,
        "complete" => m.complete = now,
        _ => {}
    }
}

/// Notes that the document's own `DOMContentLoaded` or `load` begins, or has run.
pub(crate) fn event(cx: &mut Cx<'_, '_, '_>, ty: &str, ended: bool) {
    let now = now(cx).max(FIRST);
    let m = &mut cx.st().milestones;
    let at = match ty {
        "DOMContentLoaded" => &mut m.content,
        _ => &mut m.load,
    };
    at[usize::from(ended)] = now;
}

/// After `load`: observers of `navigation` get the entry.
pub(crate) fn loaded(cx: &mut Cx<'_, '_, '_>) {
    let observed = !cx.st().perf_observers.is_empty();
    if observed && let Some(id) = entry(cx) {
        hand_to_observers(cx, id, "navigation");
    }
}

/// The document's `navigation` entry (none in workers), made when it is first asked for.
pub(crate) fn entry(cx: &Cx<'_, '_, '_>) -> Option<u32> {
    if cx.realm.worker.is_some() {
        return None;
    }
    if let Some(&id) = cx.st().window_same.get("navigation entry") {
        return Some(id);
    }
    let name = cx.st().url.clone();
    let mut st = cx.st();
    let id = st.alloc(
        Iface::PerformanceNavigationTiming,
        Slot::PerfEntry(Box::new(Entry {
            kind: "navigation",
            name,
            start: 0.0,
            duration: 0.0,
            detail: None,
        })),
    );
    st.window_same.insert("navigation entry", id);
    Some(id)
}

/// Whether the page has loaded: the entry is final.
pub(crate) fn done(cx: &Cx<'_, '_, '_>) -> bool {
    cx.st().milestones.load[1] > 0.0
}

/// The entry's duration: until `load` has run.
pub(crate) fn duration(cx: &Cx<'_, '_, '_>) -> f64 {
    cx.st().milestones.load[1]
}

/// A timing point by its attribute's name: `None` for one that did not happen (a redirect, a
/// previous document's unload, a milestone not reached).
pub(crate) fn point(cx: &Cx<'_, '_, '_>, name: &str) -> Option<f64> {
    let m = cx.st().milestones;
    let reached = |t: f64| (t > 0.0).then_some(t);
    match name {
        "domInteractive" => reached(m.interactive),
        "domContentLoadedEventStart" => reached(m.content[0]),
        "domContentLoadedEventEnd" => reached(m.content[1]),
        "domComplete" => reached(m.complete),
        "loadEventStart" => reached(m.load[0]),
        "loadEventEnd" => reached(m.load[1]),
        "unloadEventStart" | "unloadEventEnd" | "redirectStart" | "redirectEnd" => None,
        "secureConnectionStart" => cx.st().client.url.scheme().eq("https").then_some(0.0),
        _ => Some(0.0),
    }
}

/// An object of numbers and strings (`toJSON`).
pub(crate) fn object(
    cx: &mut Cx<'_, '_, '_>,
    numbers: &[(&str, f64)],
    texts: &[(&str, String)],
) -> Value {
    let o = v8::Object::new(cx.scope);
    for (k, v) in texts {
        let (k, v) = (cx.str(k), cx.str(v));
        o.set(cx.scope, k.into(), v.into());
    }
    for (k, v) in numbers {
        let k = cx.str(k);
        let v = v8::Number::new(cx.scope, *v);
        o.set(cx.scope, k.into(), v.into());
    }
    cx.keep(o.into())
}

/// Getters for timing points and the list of their names.
macro_rules! points {
    ($read:ident -> $t:ty, $names:ident, $($get:ident = $name:literal),+ $(,)?) => {
        /// The points of this interface.
        pub(super) const $names: &[&str] = &[$($name),+];
        $(pub fn $get(cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<$t> {
            Ok($read(cx, $name))
        })+
    };
}

pub mod performance_timing {
    use super::*;

    /// Unix ms; 0 for a point that did not happen.
    fn unix(cx: &Cx<'_, '_, '_>, name: &str) -> u64 {
        let origin = cx.realm.shared.borrow().origin;
        point(cx, name).map_or(0, |t| (origin + t) as u64)
    }

    points!(unix -> u64, NAMES,
        get_navigation_start = "navigationStart",
        get_unload_event_start = "unloadEventStart",
        get_unload_event_end = "unloadEventEnd",
        get_redirect_start = "redirectStart",
        get_redirect_end = "redirectEnd",
        get_fetch_start = "fetchStart",
        get_domain_lookup_start = "domainLookupStart",
        get_domain_lookup_end = "domainLookupEnd",
        get_connect_start = "connectStart",
        get_connect_end = "connectEnd",
        get_secure_connection_start = "secureConnectionStart",
        get_request_start = "requestStart",
        get_response_start = "responseStart",
        get_response_end = "responseEnd",
        get_dom_loading = "domLoading",
        get_dom_interactive = "domInteractive",
        get_dom_content_loaded_event_start = "domContentLoadedEventStart",
        get_dom_content_loaded_event_end = "domContentLoadedEventEnd",
        get_dom_complete = "domComplete",
        get_load_event_start = "loadEventStart",
        get_load_event_end = "loadEventEnd",
    );

    pub fn to_json(cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<Value> {
        let all: Vec<_> = NAMES.iter().map(|n| (*n, unix(cx, n) as f64)).collect();
        Ok(object(cx, &all, &[]))
    }
}

pub mod performance_navigation {
    use super::*;

    pub fn get_type_(cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<u16> {
        Ok(match came_by(cx) {
            "reload" => 1,
            "back_forward" => 2,
            _ => 0,
        })
    }

    pub fn get_redirect_count(_cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<u16> {
        Ok(0)
    }

    pub fn to_json(cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<Value> {
        Ok(object(cx, &[("type", 0.0), ("redirectCount", 0.0)], &[]))
    }
}

fn since(cx: &Cx<'_, '_, '_>, name: &str) -> f64 {
    point(cx, name).unwrap_or(0.0)
}

pub mod performance_resource_timing {
    use super::*;

    points!(since -> f64, NAMES,
        get_redirect_start = "redirectStart",
        get_redirect_end = "redirectEnd",
        get_fetch_start = "fetchStart",
        get_domain_lookup_start = "domainLookupStart",
        get_domain_lookup_end = "domainLookupEnd",
        get_connect_start = "connectStart",
        get_connect_end = "connectEnd",
        get_secure_connection_start = "secureConnectionStart",
        get_request_start = "requestStart",
        get_response_start = "responseStart",
        get_response_end = "responseEnd",
    );

    pub fn get_initiator_type(_cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<String> {
        Ok("navigation".into())
    }

    /// Not told apart.
    pub fn get_next_hop_protocol(_cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<String> {
        Ok(String::new())
    }

    pub fn get_worker_start(_cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<f64> {
        Ok(0.0)
    }

    pub fn get_transfer_size(_cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<u64> {
        Ok(0)
    }

    pub fn get_encoded_body_size(_cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<u64> {
        Ok(0)
    }

    pub fn get_decoded_body_size(_cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<u64> {
        Ok(0)
    }

    pub fn to_json(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Value> {
        performance_navigation_timing::to_json(cx, this)
    }
}

pub mod performance_navigation_timing {
    use super::*;

    points!(since -> f64, NAMES,
        get_unload_event_start = "unloadEventStart",
        get_unload_event_end = "unloadEventEnd",
        get_dom_interactive = "domInteractive",
        get_dom_content_loaded_event_start = "domContentLoadedEventStart",
        get_dom_content_loaded_event_end = "domContentLoadedEventEnd",
        get_dom_complete = "domComplete",
        get_load_event_start = "loadEventStart",
        get_load_event_end = "loadEventEnd",
    );

    pub fn get_type_(cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<String> {
        Ok(came_by(cx).into())
    }

    pub fn get_redirect_count(_cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<u16> {
        Ok(0)
    }

    pub fn to_json(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Value> {
        let name = crate::dom::timing::performance_entry::get_name(cx, this)?;
        let mut all = vec![("startTime", 0.0), ("duration", duration(cx))];
        let names = performance_resource_timing::NAMES.iter().chain(NAMES);
        all.extend(names.map(|n| (*n, since(cx, n))));
        for zero in [
            "workerStart",
            "transferSize",
            "encodedBodySize",
            "decodedBodySize",
            "redirectCount",
        ] {
            all.push((zero, 0.0));
        }
        let texts = [
            ("name", name),
            ("entryType", "navigation".into()),
            ("initiatorType", "navigation".into()),
            ("nextHopProtocol", String::new()),
            ("type", "navigate".into()),
        ];
        Ok(object(cx, &all, &texts))
    }
}
