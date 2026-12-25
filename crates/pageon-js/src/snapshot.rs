//! The startup snapshot: an isolate with every interface template and one Window context
//! with the interfaces, the host seam and the prelude in it. A build makes it with
//! [`create`] and hands it back with [`install`] before the first engine starts; engines then
//! start from it instead of building all of that per isolate and per document. It holds no
//! per-realm state: the clock, seed, document, origin and security token are attached after
//! a context starts. Without an installed blob, engines build everything per isolate.

use std::sync::OnceLock;

static BLOB: OnceLock<&'static [u8]> = OnceLock::new();

/// Starts engines from `blob`, a snapshot [`create`] made in the same build. Only the first
/// call counts; call it before the first engine.
pub fn install(blob: &'static [u8]) {
    let _ = BLOB.set(blob);
}

/// The installed snapshot, if any.
pub(crate) fn blob() -> Option<&'static [u8]> {
    BLOB.get().copied()
}

/// The external references: every native callback the snapshot can reach, in the same order
/// at build time and run time (V8 matches them by position).
pub(crate) fn refs() -> Vec<v8::ExternalReference> {
    let mut out = Vec::with_capacity(3_300);
    crate::generated::external_refs(&mut out);
    crate::dom::hooks::external_refs(&mut out);
    crate::engine::seam_refs(&mut out);
    out
}

/// The interface templates of an isolate created from the snapshot, in `Iface` order.
pub(crate) fn templates(
    scope: &mut v8::PinScope<'_, '_, ()>,
) -> Vec<v8::Global<v8::FunctionTemplate>> {
    // Snapshot data is read inside a context: a plain one, dropped after.
    let context = v8::Context::new(scope, v8::ContextOptions::default());
    let scope = &mut v8::ContextScope::new(scope, context);
    (0..crate::generated::Iface::ALL.len())
        .map(|i| {
            let t = scope
                .get_isolate_data_from_snapshot_once::<v8::FunctionTemplate>(i)
                .unwrap_or_else(|e| panic!("startup snapshot template {i}: {e:?}"));
            v8::Global::new(scope, t)
        })
        .collect()
}

/// Builds the startup snapshot. V8 aborts the process when a callback the snapshot reaches
/// has no external reference, so a test that calls this catches a missing entry.
pub fn create() -> Vec<u8> {
    crate::engine::platform();
    let mut isolate = v8::Isolate::snapshot_creator(Some(refs().into()), None);
    {
        let hs = std::pin::pin!(v8::HandleScope::new(&mut isolate));
        let hs = &mut hs.init();
        let templates = crate::generated::templates(hs);
        for t in &templates {
            let t = v8::Local::new(hs, t);
            hs.add_isolate_data(t);
        }
        // The default context is a plain one: workers and isolated worlds build theirs as
        // before.
        let plain = v8::Context::new(hs, v8::ContextOptions::default());
        hs.set_default_context(plain);
        let window = v8::Local::new(hs, &templates[crate::generated::Iface::Window as usize]);
        let global_template = window.instance_template(hs);
        let context = v8::Context::new(
            hs,
            v8::ContextOptions {
                global_template: Some(global_template),
                ..Default::default()
            },
        );
        {
            let scope = &mut v8::ContextScope::new(hs, context);
            let global = context.global(scope);
            crate::engine::fill_window(scope, global, &templates);
            crate::engine::fill_seam(scope, global);
        }
        let index = hs.add_context(context);
        assert_eq!(
            index,
            crate::engine::WINDOW_CONTEXT,
            "the Window context's index"
        );
        drop(templates);
    }
    isolate
        .create_blob(v8::FunctionCodeHandling::Keep)
        .map(|b| b.to_vec())
        .unwrap_or_else(|| panic!("V8 could not create the startup snapshot"))
}
