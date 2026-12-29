//! Requests a script waits for: a synchronous `XMLHttpRequest` and `importScripts`.
//!
//! V8 calls bindings without anything of ours, so the environment a script may ask is kept in a
//! scope around everything that runs scripts ([`within`]).

use pageon_env::Env;
use pageon_net::{FetchError, FetchRequest, Fetched};

use crate::cv::Cx;

scoped_tls_hkt::scoped_thread_local!(static ENV: for<'a> &'a (dyn Env + 'a));

/// Most answers one task waits for: a script that asks until it likes the answer would use up
/// the requests of the whole session.
const MAX_WAITED: u32 = 500;

/// Runs `f`; scripts that run in it can wait for answers of `env`.
pub fn within<T>(env: &dyn Env, f: impl FnOnce() -> T) -> T {
    ENV.set(env, f)
}

/// Asks and waits. The page's clock stands still, and the time does not count to the limit of
/// the script. Everything else is as for a request nobody waits for.
pub(crate) fn fetch(cx: &mut Cx<'_, '_, '_>, req: FetchRequest) -> Result<Fetched, FetchError> {
    let refused = |why: &str| Err(FetchError::Cors(why.into()));
    if !crate::dom::net::count_request(cx) {
        return refused("this document made too many requests");
    }
    let waited = {
        let mut sh = cx.realm.shared.borrow_mut();
        sh.waited += 1;
        sh.waited
    };
    if waited > MAX_WAITED {
        let msg = format!("this script waited for {MAX_WAITED} requests; further ones fail");
        crate::dom::internals::refuse(cx, "waited requests", msg);
        return refused("this script waited for too many requests");
    }
    if !ENV.is_set() {
        return refused("no network here");
    }
    let net = cx.st().net.clone();
    let now = cx.realm.shared.borrow().now as u64;
    let _held = crate::engine::hold();
    ENV.with(|env| net.borrow_mut().fetch(env, req, now))
}
