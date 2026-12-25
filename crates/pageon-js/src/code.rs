//! Compiling scripts and modules with the session's compiled code
//! ([`pageon_net::code::CodeCache`]). An engine remembers what it compiled from text; when the
//! page is left for another of its site, [`Engine::keep_code`] stores that code with every
//! function the page called compiled in.

use std::sync::Arc;

use pageon_net::code::{CodeCache, Key};
use v8::script_compiler::{self as sc, CompileOptions, NoCacheReason, Source};

use crate::engine::Engine;

enum Unbound {
    Script(v8::Global<v8::UnboundScript>),
    Module(v8::Global<v8::UnboundModuleScript>),
}

/// What an engine compiled, and for whom it may be kept.
#[derive(Default)]
pub(crate) struct Code {
    /// The top-level origin and the engine's; `None` keeps and uses nothing.
    pub(crate) partition: Option<String>,
    compiled: Vec<(v8::Global<v8::String>, Unbound)>,
}

impl Code {
    /// The code kept for `text`.
    pub(crate) fn find(
        &self,
        cache: &mut CodeCache,
        module: bool,
        text: &str,
    ) -> Option<Arc<[u8]>> {
        if cache.is_empty() {
            return None;
        }
        cache.get(&Key::new(self.partition.as_ref()?, module, text)?)
    }

    /// Compiles a classic script, from `kept` code when V8 accepts it.
    pub(crate) fn script<'s>(
        &mut self,
        scope: &v8::PinScope<'s, '_>,
        text: v8::Local<'s, v8::String>,
        origin: &v8::ScriptOrigin<'_>,
        kept: Option<&[u8]>,
    ) -> Option<v8::Local<'s, v8::Script>> {
        let (mut source, options) = source(text, origin, kept);
        let script =
            sc::compile_unbound_script(scope, &mut source, options, NoCacheReason::NoReason)?;
        if self.wants(text, &source) {
            self.compiled.push((
                v8::Global::new(scope, text),
                Unbound::Script(v8::Global::new(scope, script)),
            ));
        }
        Some(script.bind_to_current_context(scope))
    }

    /// Compiles a module, from `kept` code when V8 accepts it.
    pub(crate) fn module<'s>(
        &mut self,
        scope: &v8::PinScope<'s, '_>,
        text: v8::Local<'s, v8::String>,
        origin: &v8::ScriptOrigin<'_>,
        kept: Option<&[u8]>,
    ) -> Option<v8::Local<'s, v8::Module>> {
        let (mut source, options) = source(text, origin, kept);
        let module = sc::compile_module2(scope, &mut source, options, NoCacheReason::NoReason)?;
        if self.wants(text, &source) {
            let script = module.get_unbound_module_script(scope);
            self.compiled.push((
                v8::Global::new(scope, text),
                Unbound::Module(v8::Global::new(scope, script)),
            ));
        }
        Some(module)
    }

    /// Whether what was just compiled is worth remembering: its code did not come from the cache.
    fn wants(&self, text: v8::Local<'_, v8::String>, source: &Source) -> bool {
        self.partition.is_some()
            && text.length() >= pageon_net::code::MIN_TEXT / 3
            && source.get_cached_data().is_none_or(|d| d.rejected())
    }
}

fn source(
    text: v8::Local<'_, v8::String>,
    origin: &v8::ScriptOrigin<'_>,
    kept: Option<&[u8]>,
) -> (Source, CompileOptions) {
    match kept {
        Some(code) => (
            Source::new_with_cached_data(text, Some(origin), sc::CachedData::new(code)),
            CompileOptions::ConsumeCodeCache,
        ),
        None => (
            Source::new(text, Some(origin)),
            CompileOptions::NoCompileOptions,
        ),
    }
}

impl Engine {
    /// Lets this engine use and keep compiled code for scripts of `origin` in pages of `top`
    /// (never for opaque origins, which no later page shares).
    pub fn share_code(&mut self, top: &str, origin: &str) {
        self.code.partition =
            (top != "null" && origin != "null").then(|| format!("{top} {origin}"));
    }

    /// Stores the code of the scripts and modules compiled since the last call that `cache`
    /// lacks. A page that ran out of memory leaves nothing.
    pub fn keep_code(&mut self, cache: &mut CodeCache) {
        let compiled = std::mem::take(&mut self.code.compiled);
        if self.exhausted() || compiled.is_empty() {
            return;
        }
        let Some(partition) = self.code.partition.clone() else {
            return;
        };
        let mut locker = self.isolate.lock();
        for (text, unbound) in compiled {
            let hs = std::pin::pin!(v8::HandleScope::new(&mut *locker));
            let hs = &mut hs.init();
            let text = v8::Local::new(hs, &text).to_rust_string_lossy(hs);
            let module = matches!(unbound, Unbound::Module(_));
            let Some(key) = Key::new(&partition, module, &text) else {
                continue;
            };
            if cache.contains(&key) {
                continue;
            }
            let code = match &unbound {
                Unbound::Script(s) => v8::Local::new(hs, s).create_code_cache(),
                Unbound::Module(m) => v8::Local::new(hs, m).create_code_cache(),
            };
            if let Some(code) = code {
                cache.put(key, &code);
            }
        }
    }
}
