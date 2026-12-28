//! Errors of scripts and promises, and what is told of them.

use super::*;

/// A rejected promise, its reason and the error it is reported as.
pub(super) type Rejected = (v8::Global<v8::Promise>, v8::Global<v8::Value>, PageError);

/// An uncaught exception: its realm, its value and the error it is reported as.
pub(super) type Uncaught = (v8::Global<v8::Context>, v8::Global<v8::Value>, PageError);

/// A promise rejected without a handler, still unhandled after a microtask checkpoint.
#[derive(Debug)]
pub(crate) struct Unhandled {
    pub promise: v8::Global<v8::Promise>,
    pub reason: v8::Global<v8::Value>,
    pub error: PageError,
}

/// An uncaught exception of the current realm, to announce with an `error` event.
pub(crate) struct Thrown {
    pub value: v8::Global<v8::Value>,
    pub error: PageError,
}

/// Takes the unhandled rejections and uncaught exceptions of `context` (the others stay).
pub(crate) fn take_page_errors(
    scope: &mut v8::PinScope<'_, '_>,
    context: v8::Local<'_, v8::Context>,
) -> (Vec<Unhandled>, Vec<Thrown>) {
    let rejected = REJECTED.with(|r| {
        let all = std::mem::take(&mut *r.borrow_mut());
        let (mine, rest): (Vec<_>, Vec<_>) = all.into_iter().partition(|(p, _, _)| {
            v8::Local::new(&*scope, p).get_creation_context(scope) == Some(context)
        });
        *r.borrow_mut() = rest;
        mine.into_iter()
            .map(|(promise, reason, error)| Unhandled {
                promise,
                reason,
                error,
            })
            .collect()
    });
    let thrown = THROWN.with(|t| {
        let all = std::mem::take(&mut *t.borrow_mut());
        let (mine, rest): (Vec<_>, Vec<_>) = all
            .into_iter()
            .partition(|(c, _, _)| v8::Local::new(&*scope, c) == context);
        *t.borrow_mut() = rest;
        mine.into_iter()
            .map(|(_, value, error)| Thrown { value, error })
            .collect()
    });
    (rejected, thrown)
}

/// Reports the rejections still unhandled after a microtask checkpoint.
pub(crate) fn report_rejections(shared: &RefCell<Shared>) {
    let list = REJECTED.with(|r| std::mem::take(&mut *r.borrow_mut()));
    // Exceptions of realms without a window to tell (workers) were recorded already.
    THROWN.with(|t| t.borrow_mut().clear());
    let mut sh = shared.borrow_mut();
    for (_, _, e) in list {
        sh.push_error(e);
    }
}

/// A page error from an uncaught V8 exception and its message; the exception is also kept
/// for the `error` event at the realm's window.
pub fn page_error(
    scope: &v8::PinScope<'_, '_>,
    ex: v8::Local<'_, v8::Value>,
    msg: Option<v8::Local<'_, v8::Message>>,
) -> PageError {
    handler_error(scope, ex, msg, None)
}

/// Attach the same identity to both copies so a cancelled error event removes the right error.
pub(crate) fn handler_error(
    scope: &v8::PinScope<'_, '_>,
    ex: v8::Local<'_, v8::Value>,
    msg: Option<v8::Local<'_, v8::Message>>,
    inline_node: Option<NodeId>,
) -> PageError {
    let mut err = describe(scope, ex, msg);
    err.inline_node = inline_node;
    let context = scope.get_current_context();
    let entry = (
        v8::Global::new(scope, context),
        v8::Global::new(scope, ex),
        err.clone(),
    );
    THROWN.with(|t| {
        let mut t = t.borrow_mut();
        if t.len() < 1000 {
            t.push(entry);
        }
    });
    err
}

/// A page error from a V8 exception and its message.
pub(super) fn describe(
    scope: &v8::PinScope<'_, '_>,
    ex: v8::Local<'_, v8::Value>,
    msg: Option<v8::Local<'_, v8::Message>>,
) -> PageError {
    let mut text = msg
        .map(|m| m.get(scope).to_rust_string_lossy(scope))
        .unwrap_or_else(|| ex.to_rust_string_lossy(scope));
    // A thrown platform object (a `DOMException`) has no message of V8's: "Uncaught
    // DOMException: …", as browsers say.
    if text.trim_end() == "Uncaught"
        && let Ok(o) = v8::Local::<v8::Object>::try_from(ex)
    {
        let read = |k: &str| {
            let key = v8::String::new(scope, k)?;
            let v = o.get(scope, key.into())?;
            (!v.is_undefined()).then(|| v.to_rust_string_lossy(scope))
        };
        if let Some(m) = read("message") {
            let name = read("name").unwrap_or_else(|| "Error".into());
            text = format!("Uncaught {name}: {m}");
        }
    }
    let source = msg
        .and_then(|m| m.get_script_resource_name(scope))
        .map(|n| n.to_rust_string_lossy(scope))
        .unwrap_or_default();
    let line = msg.and_then(|m| m.get_line_number(scope)).unwrap_or(0);
    // V8 reports "no column" (an error raised natively) as -1, which arrives as `usize::MAX`:
    // it wraps to 0, "unknown".
    let column = msg.map_or(0, |m| m.get_start_column().wrapping_add(1));
    PageError {
        kind: PageErrorKind::Exception,
        inline_node: None,
        message: text,
        source,
        line: u32::try_from(line).unwrap_or(0),
        column: u32::try_from(column).unwrap_or(0),
    }
}

impl Engine {
    /// The page errors of one realm (documents sharing an engine have their own) and of the
    /// workers it started.
    pub fn errors_of(&self, realm: usize) -> Vec<PageError> {
        let owner = |r: usize| {
            std::iter::successors(Some(r), |&r| Some(self.realm(r)?.worker?.owner))
                .last()
                .unwrap_or(r)
        };
        let mut sh = self.shared.borrow_mut();
        sh.tag_errors(usize::MAX);
        sh.errors
            .iter()
            .zip(&sh.error_realms)
            .filter(|(_, r)| **r == usize::MAX || owner(**r) == realm)
            .map(|(e, _)| e.clone())
            .collect()
    }

    /// Page errors so far.
    pub fn errors(&self) -> Vec<PageError> {
        self.shared.borrow().errors.clone()
    }

    /// Records a page error (e.g. a script that failed to load).
    pub fn report(
        &mut self,
        kind: PageErrorKind,
        message: impl Into<String>,
        source: impl Into<String>,
    ) {
        self.shared.borrow_mut().error(kind, message, source);
    }

    /// Records a page error of one document (e.g. its script failed to load).
    pub fn report_in(
        &mut self,
        realm: usize,
        kind: PageErrorKind,
        message: impl Into<String>,
        source: impl Into<String>,
    ) {
        let mut sh = self.shared.borrow_mut();
        sh.tag_errors(usize::MAX);
        sh.error(kind, message, source);
        sh.tag_errors(realm);
    }

    /// Console messages (level, text) since the last call.
    pub fn take_console(&mut self) -> Vec<(String, String)> {
        std::mem::take(&mut self.shared.borrow_mut().console)
    }

    /// The console messages recorded since `seen` messages (still kept; at most the latest
    /// 1,000), and the new count to pass next time.
    pub fn console_since(&self, seen: u64) -> (Vec<(String, String)>, u64) {
        let sh = self.shared.borrow();
        let new = usize::try_from(sh.console_total.saturating_sub(seen)).unwrap_or(usize::MAX);
        let n = new.min(sh.console.len());
        (
            sh.console[sh.console.len() - n..].to_vec(),
            sh.console_total,
        )
    }
}
