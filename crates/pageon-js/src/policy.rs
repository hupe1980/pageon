//! A document's content security policies where its code runs: what `<meta>` and `<base>` say,
//! what vouches for a script, strings that become code, and telling the page what was refused.

use pageon_dom::{Dom, NodeId};
use pageon_net::csp::{Code, Pass, Violation};
use pageon_net::{Client, ReferrerPolicy};

use crate::cv::{Cx, Obj};
use crate::engine::Engine;
use crate::generated::{Iface, SecurityPolicyViolationEventInit};
use crate::realm::{EventData, Realm, Slot, Target};

/// What vouches for the script (or link) `node`; `parsed` when the parser made it.
pub fn pass_of(dom: &Dom, node: NodeId, parsed: bool) -> Pass {
    let Some(n) = dom.get(node) else {
        return Pass::default();
    };
    // An unclosed attribute before the element swallows its nonce into injected markup.
    let swallowed = |s: &str| {
        let s = s.to_ascii_lowercase();
        ["<script", "<style", "<link"].iter().any(|t| s.contains(t))
    };
    let nonceable = !dom.has_duplicate_attributes(node)
        && !n
            .attrs()
            .iter()
            .any(|a| swallowed(a.local_name()) || swallowed(&a.value));
    Pass {
        nonce: n.attr("nonce").filter(|_| nonceable).map(str::to_string),
        integrity: n.attr("integrity").map(str::to_string),
        parsed,
        trusted: false,
        referrer: referrer_of(n),
    }
}

/// The referrer policy an element asks for.
pub fn referrer_of(n: &pageon_dom::Node) -> Option<ReferrerPolicy> {
    ReferrerPolicy::of_element(n.attr("rel"), n.attr("referrerpolicy"))
}

/// Applies what the document's `<head>` says of its policies: each `<meta>` with one, and
/// whether its `<base>` counts.
pub fn read_head(dom: &mut Dom, client: &Client) {
    let Some(head) = dom.head() else { return };
    let policies = &client.policies;
    for id in dom.children(head) {
        let Some(n) = dom.get(id).filter(|n| n.is_html("meta")) else {
            continue;
        };
        if (n.attr("name")).is_some_and(|k| k.trim().eq_ignore_ascii_case("referrer"))
            && let Some(p) = n.attr("content").and_then(ReferrerPolicy::of_meta)
        {
            policies.set_referrer(p);
        }
        let equiv = n.attr("http-equiv").unwrap_or_default().trim();
        if equiv.eq_ignore_ascii_case("content-security-policy")
            && let Some(text) = n.attr("content")
        {
            policies.add_meta(text, &client.url);
        }
    }
    if policies.is_empty() {
        return;
    }
    let was = std::mem::take(&mut dom.base_refused);
    let base = dom.base_url(client.base());
    if base != *client.base() {
        let refused = policies.base(&base);
        dom.base_refused = !refused.is_empty();
        if !was {
            for v in refused {
                policies.refuse(v);
            }
        }
    }
}

impl Realm {
    /// Whether the document's policies let `text` run; what they refuse is told to the page.
    pub(crate) fn may_run(&self, kind: Code, text: &str, pass: &Pass) -> bool {
        let policies = self.st.borrow().client.policies.clone();
        allowed(&policies, policies.code(kind, text, pass))
    }

    /// Whether a string may become code. Code of the client may do so in the call it makes.
    pub(crate) fn may_eval(&self, text: &str) -> bool {
        let st = self.st.borrow();
        let policies = &st.client.policies;
        st.client_code || policies.is_empty() || allowed(policies, policies.strings(text))
    }

    fn may_compile_wasm(&self) -> bool {
        let st = self.st.borrow();
        let policies = &st.client.policies;
        st.client_code || policies.is_empty() || allowed(policies, policies.wasm())
    }
}

fn allowed(policies: &pageon_net::csp::Policies, refused: Vec<Violation>) -> bool {
    let ok = refused.is_empty();
    for v in refused {
        policies.refuse(v);
    }
    ok
}

/// V8 asks before a string becomes code (`eval`, `new Function`) in a main world.
pub(crate) fn strings_hook<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    source: v8::Local<'s, v8::Value>,
    _code_like: bool,
) -> v8::ModifyCodeGenerationFromStringsResult<'s> {
    // Anything but a string is handed back as it is.
    let codegen_allowed = !source.is_string()
        || crate::realm::current(scope).is_none_or(|(realm, world)| {
            world != 0
                || realm.st.borrow().client.policies.is_empty()
                || realm.may_eval(&source.to_rust_string_lossy(scope))
        });
    v8::ModifyCodeGenerationFromStringsResult {
        codegen_allowed,
        modified_source: None,
    }
}

/// V8 asks before WebAssembly is compiled.
pub(crate) extern "C" fn wasm_hook(
    context: v8::Local<'_, v8::Context>,
    _source: v8::Local<'_, v8::String>,
) -> bool {
    // Nothing may unwind out of a V8 callback.
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        v8::callback_scope!(unsafe scope, context);
        crate::realm::current(scope)
            .is_none_or(|(realm, world)| world != 0 || realm.may_compile_wasm())
    }))
    .unwrap_or(false)
}

impl Engine {
    /// Whether the policies of the realm's document let the text of a script run.
    pub fn may_run(&self, realm: usize, text: &str, pass: &Pass) -> bool {
        self.realm(realm)
            .is_none_or(|r| r.may_run(Code::Script, text, pass))
    }

    /// Runs `f`, in which code of the client runs: no policy of the page holds it.
    pub fn as_client<T>(&mut self, realm: usize, f: impl FnOnce(&mut Self) -> T) -> T {
        let set = |e: &Self, on: bool| {
            e.realm(realm)
                .is_some_and(|r| std::mem::replace(&mut r.st.borrow_mut().client_code, on))
        };
        let was = set(self, true);
        let out = f(self);
        set(self, was);
        out
    }
}

/// Tells the document what its policies refused: an error of the page, and a
/// `securitypolicyviolation` event. Whether there was anything.
pub(crate) fn deliver(cx: &mut Cx<'_, '_, '_>) -> bool {
    if cx.world != 0 {
        return false;
    }
    let (refused, status, url) = {
        let st = cx.st();
        let policies = &st.client.policies;
        let refused = policies.take_refused();
        if refused.is_empty() {
            return false;
        }
        (refused, policies.status(), st.url.clone())
    };
    let worker = cx.realm.worker.is_some();
    let target = if worker {
        Target::Window
    } else {
        Target::Node(cx.dom().root())
    };
    for v in refused {
        cx.realm.shared.borrow_mut().error(
            crate::PageErrorKind::Policy,
            v.message.clone(),
            url.as_str(),
        );
        let fields = SecurityPolicyViolationEventInit {
            document_uri: url.clone(),
            blocked_uri: v.blocked,
            effective_directive: v.directive.into(),
            violated_directive: v.directive.into(),
            original_policy: v.policy,
            sample: v.sample,
            disposition: "enforce".into(),
            status_code: status,
            ..Default::default()
        };
        let data = EventData {
            ty: "securitypolicyviolation".into(),
            bubbles: true,
            composed: true,
            initialized: true,
            trusted: true,
            time: crate::dom::event_now(cx),
            violation: Some(Box::new(fields)),
            ..EventData::default()
        };
        let e = cx.alloc(
            Iface::SecurityPolicyViolationEvent,
            Slot::Event(Box::new(data)),
        );
        let _ = crate::dom::event_target::dispatch(cx, target, e);
    }
    true
}

/// `SecurityPolicyViolationEvent`.
#[allow(missing_docs)]
pub mod security_policy_violation_event {
    use super::*;
    use crate::cv::{Error, R};

    type Init = SecurityPolicyViolationEventInit;

    pub fn constructor(cx: &mut Cx<'_, '_, '_>, ty: String, init: Init) -> R<Obj> {
        let data = EventData {
            ty,
            bubbles: init.bubbles,
            cancelable: init.cancelable,
            composed: init.composed,
            initialized: true,
            time: crate::dom::event_now(cx),
            violation: Some(Box::new(init)),
            ..EventData::default()
        };
        Ok(cx.alloc(
            Iface::SecurityPolicyViolationEvent,
            Slot::Event(Box::new(data)),
        ))
    }

    fn field<T>(cx: &Cx<'_, '_, '_>, this: Obj, f: impl FnOnce(&Init) -> T) -> R<T> {
        match cx.st().slot(this.slab()?) {
            Some(Slot::Event(e)) => e.violation.as_deref().map(f),
            _ => None,
        }
        .ok_or_else(|| Error::Type("Illegal invocation".into()))
    }

    macro_rules! getters {
        ($($name:ident: $ty:ty = $field:ident;)*) => {$(
            pub fn $name(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<$ty> {
                field(cx, this, |v| v.$field.clone())
            }
        )*};
    }

    getters! {
        get_document_uri: String = document_uri;
        get_referrer: String = referrer;
        get_blocked_uri: String = blocked_uri;
        get_effective_directive: String = effective_directive;
        get_violated_directive: String = violated_directive;
        get_original_policy: String = original_policy;
        get_source_file: String = source_file;
        get_sample: String = sample;
        get_disposition: String = disposition;
        get_status_code: u16 = status_code;
        get_line_number: u32 = line_number;
        get_column_number: u32 = column_number;
    }
}
