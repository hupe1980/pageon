//! The Navigation API (HTML "navigation API"). Its classes, and the course of a navigation that
//! a page takes over, are script (`navigation.js`, evaluated when a page first uses it); here is
//! what tells that script of navigations, and what it asks the host.
//!
//! A page that does not use `navigation` pays nothing: without the script nobody is asked.

use crate::cv::{self, Cx, Error, Obj, Out, R};
use crate::dom::session::{HistoryOp, Place, State, commit, rewritable, state_of};
use crate::generated::Iface;
use crate::realm::{NavRequest, Slot, Target};

/// The script side.
const SOURCE: &str = include_str!("../navigation.js");

/// Who asks for a navigation.
#[derive(Debug, Default)]
pub(crate) struct By {
    /// The link, button or form.
    pub source: Option<pageon_dom::NodeId>,
    /// What a form sends with `POST`.
    pub form: Option<Vec<(String, crate::dom::blobs::Entry)>>,
    /// A new entry, also for the same address.
    pub push: bool,
    /// The state for the new entry; `None`: nobody said, so a move to a fragment keeps it.
    pub shared: Option<Option<State>>,
}

/// What a `navigate` event is about.
#[derive(Debug)]
pub(crate) struct Ask<'a> {
    pub kind: &'static str,
    pub url: &'a str,
    /// The document stays.
    pub same: bool,
    /// Only the fragment changes.
    pub hash: bool,
    /// The entry it goes to, for a move through the history.
    pub to: Option<usize>,
    pub cancelable: bool,
    /// The agent or a person asked.
    pub user: bool,
    pub source: Option<pageon_dom::NodeId>,
    pub form: Option<Vec<(String, crate::dom::blobs::Entry)>>,
    /// The `download` attribute of a link.
    pub download: Option<String>,
}

impl<'a> Ask<'a> {
    /// About `by`'s navigation to `url`.
    pub(crate) fn by(kind: &'static str, url: &'a str, by: &By) -> Self {
        Self {
            kind,
            url,
            same: false,
            hash: false,
            to: None,
            cancelable: true,
            user: false,
            source: by.source,
            form: by.form.clone(),
            download: None,
        }
    }

    /// About a change of the address in place.
    pub(crate) fn within(kind: &'static str, url: &'a str) -> Self {
        Self {
            same: true,
            ..Self::by(kind, url, &By::default())
        }
    }
}

/// Calls the script side; `None` if the page does not use it, or if it failed.
fn tell(cx: &mut Cx<'_, '_, '_>, args: Vec<Out>) -> Option<bool> {
    let f = cx.st().navigation_script.clone()?;
    let args: Vec<_> = args.into_iter().map(|a| cx.js_value(a)).collect();
    let this = v8::undefined(cx.scope).into();
    let said = cx.invoke(&f, this, &args).ok()??;
    Some(cx.local(&said).is_true())
}

/// Fires `navigate`. Whether the navigation goes on: not when the page cancelled it or took it
/// over.
pub(crate) fn ask(cx: &mut Cx<'_, '_, '_>, ask: Ask<'_>) -> bool {
    if cx.st().leaving {
        return false;
    }
    if cx.st().navigation_script.is_none() {
        return true;
    }
    let user = ask.user || (ask.source.is_some() && cx.st().by_user);
    let form = ask
        .form
        .map(|f| cx.alloc(Iface::FormData, Slot::FormData(f)));
    let to = ask.to.and_then(|i| {
        let place = cx.st().history.places.get(i).cloned()?;
        Some(place.id.clone())
    });
    let args = vec![
        Out::Str("ask".into()),
        Out::Str(ask.kind.into()),
        Out::Str(ask.url.into()),
        Out::Bool(ask.same),
        Out::Bool(ask.hash),
        to.map_or(Out::Null, Out::Str),
        Out::Bool(ask.cancelable),
        Out::Bool(user),
        ask.source.map_or(Out::Null, |n| Out::Obj(Obj::Node(n))),
        form.map_or(Out::Null, Out::Obj),
        ask.download.map_or(Out::Null, Out::Str),
    ];
    tell(cx, args).unwrap_or(true)
}

/// The document is at another entry now, or its entry is another one.
pub(crate) fn moved(cx: &mut Cx<'_, '_, '_>, kind: &'static str) {
    tell(cx, vec![Out::Str("moved".into()), Out::Str(kind.into())]);
}

/// Entries went because another document of the tab moved.
pub(crate) fn cut(cx: &mut Cx<'_, '_, '_>) {
    tell(cx, vec![Out::Str("cut".into())]);
}

/// The tab does not go to the entry `to` that the page asked for; `None`: its window is gone, and
/// with it whatever is under way.
pub(crate) fn refuse(cx: &mut Cx<'_, '_, '_>, to: Option<String>) {
    let to = to.map_or(Out::Null, Out::Str);
    tell(cx, vec![Out::Str("refuse".into()), to]);
}

/// Whether the script side scrolls to where the page was, after the page's handlers ran.
pub(crate) fn scrolls(cx: &mut Cx<'_, '_, '_>) -> bool {
    tell(cx, vec![Out::Str("scrolls".into())]).unwrap_or(false)
}

/// `window.stop()`: ends what a page has taken over.
pub(crate) fn stop(cx: &mut Cx<'_, '_, '_>) {
    tell(cx, vec![Out::Str("stop".into())]);
}

/// Sends the document to another address, if its page lets it go.
pub(crate) fn leave(cx: &mut Cx<'_, '_, '_>, request: NavRequest, by: By) {
    cx.st().history.asked = None;
    let kind = if request.reload {
        "reload"
    } else if request.replace {
        "replace"
    } else {
        "push"
    };
    let url = request.url.clone();
    let about = Ask::by(kind, &url, &by);
    if ask(cx, about) {
        crate::frames::leave(cx, request);
    }
}

/// Whether the document has not loaded yet and nobody acts in it: where it goes then takes its
/// place in the history.
pub(crate) fn early(cx: &Cx<'_, '_, '_>) -> bool {
    let now = crate::dom::events::now(cx);
    let st = cx.st();
    !st.milestones.loaded() && !st.history.activated(now)
}

/// Sends a form, as a browser does in a task of its own; the last one of a document wins.
pub(crate) fn submit(cx: &mut Cx<'_, '_, '_>, request: NavRequest, by: By) {
    // Nobody could tell the difference.
    if cx.st().navigation_script.is_none() {
        leave(cx, request, by);
        return;
    }
    let user = cx.st().by_user;
    let first = cx.st().planned.replace((request, by, user)).is_none();
    if first && cx.task(planned, Vec::new()).is_err() {
        cx.st().planned = None;
    }
}

fn planned(scope: &mut v8::PinScope, args: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue) {
    cv::call(scope, &args, &mut rv, |cx, _| {
        let plan = cx.st().planned.take();
        if let Some((request, by, user)) = plan {
            cx.st().by_user = user;
            leave(cx, request, by);
            cx.st().by_user = false;
        }
        Ok(Out::Undefined)
    });
}

/// Loads the document again (`location.reload()`, `history.go(0)`).
pub(crate) fn reload(cx: &mut Cx<'_, '_, '_>, url: String) {
    let request = NavRequest {
        reload: true,
        ..NavRequest::get(url, true)
    };
    leave(cx, request, By::default());
}

/// Fires `navigate` for a move to entry `i`, where the page knows of it.
pub(crate) fn traverse(cx: &mut Cx<'_, '_, '_>, i: usize, forced: bool) -> bool {
    let Some((to, same)) = ({
        let st = cx.st();
        let h = &st.history;
        h.places
            .get(i)
            .map(|p| (p.clone(), p.doc == h.current().doc))
    }) else {
        return true;
    };
    if !near(cx).contains(&i) {
        return true;
    }
    let hash = same && {
        let own = cx.st().url.clone();
        let whole = |u: &str| u.split('#').next().unwrap_or_default().to_owned();
        own != to.url && whole(&own) == whole(&to.url)
    };
    let about = Ask {
        same,
        hash,
        to: Some(i),
        cancelable: same && !forced && crate::frames::is_top(cx),
        user: forced,
        ..Ask::by("traverse", &to.url, &By::default())
    };
    let before = {
        let st = cx.st();
        (st.navigation.clone(), st.history.ops.len())
    };
    let goes = ask(cx, about);
    if forced {
        // The page cannot hold the agent, nor send it elsewhere.
        let mut st = cx.st();
        st.navigation = before.0;
        st.history.ops.truncate(before.1);
    }
    goes || forced
}

/// The entries next to the current one that are of the document's origin.
fn near(cx: &Cx<'_, '_, '_>) -> std::ops::Range<usize> {
    let st = cx.st();
    let h = &st.history;
    // The empty document that a window has before its first address has no entries.
    if st.origin == "null" || st.url == "about:blank" && h.arrival.is_none() {
        return 0..0;
    }
    let ours = |p: &std::rc::Rc<Place>| {
        url::Url::parse(&p.url).is_ok_and(|u| u.origin().ascii_serialization() == st.origin)
    };
    let i = h.index;
    let from = h.places[..i].iter().rposition(|p| !ours(p));
    let to = h.places[i + 1..].iter().position(|p| !ours(p));
    from.map_or(0, |f| f + 1)..to.map_or(h.places.len(), |t| i + 1 + t)
}

/// Scrolls to where the page was at the entry it came back to.
pub(crate) fn restore_scroll(cx: &mut Cx<'_, '_, '_>) {
    let at = cx.st().history.scroll.take();
    if let Some((x, y)) = at {
        crate::dom::scroll::set(cx, crate::Scroller::Viewport, x, y);
    }
}

/// An entry as the script side reads it.
fn told(cx: &Cx<'_, '_, '_>, p: &Place) -> Out {
    let same = p.doc == cx.st().history.current().doc;
    Out::List(vec![
        Out::Str(p.id.clone()),
        Out::Str(p.key.clone()),
        Out::Str(p.url.clone()),
        Out::Bool(same),
    ])
}

/// Where the page's script is that runs now: this one has no name.
fn caller(cx: &mut Cx<'_, '_, '_>) -> Option<(String, usize, usize)> {
    let trace = v8::StackTrace::current_stack_trace(cx.scope, 16)?;
    (0..trace.get_frame_count()).find_map(|i| {
        let f = trace.get_frame(cx.scope, i)?;
        let name = f.get_script_name(cx.scope)?.to_rust_string_lossy(cx.scope);
        (!name.is_empty()).then(|| (name, f.get_line_number(), f.get_column()))
    })
}

/// The state a page gives an entry: none for `undefined`.
fn given(cx: &mut Cx<'_, '_, '_>, v: v8::Local<'_, v8::Value>) -> R<Option<State>> {
    if v.is_undefined() {
        return Ok(None);
    }
    let v = cv::value(cx, v);
    state_of(cx, &v).map(Some).map_err(|e| {
        e.unwrap_or_else(|| Error::dom("DataCloneError", "The state is larger than 16 MiB."))
    })
}

crate::indexeddb::host! {
    /// `script(f)`: the function that is told of navigations.
    host_script "script" |cx, args| {
        // The page's own world only: another one reads.
        if cx.world == 0 {
            let f = cv::value(cx, args.get(0));
            cx.st().navigation_script = Some(f);
        }
        Ok(Out::Undefined)
    }
    /// `entries()`: which entry is current among those the page may know, then these.
    host_entries "entries" |cx, _args| {
        let near = near(cx);
        let (at, places) = {
            let st = cx.st();
            let at = st.history.index as f64 - near.start as f64;
            (at, st.history.places[near].to_vec())
        };
        let mut all = vec![Out::Num(at)];
        all.extend(places.iter().map(|p| told(cx, p)));
        Ok(Out::List(all))
    }
    /// `arrival()`: how the document came to be shown, and the entry before it if it is of the
    /// document's origin.
    host_arrival "arrival" |cx, _args| {
        let Some(by) = cx.st().history.arrival.clone() else {
            return Ok(Out::List(vec![Out::Str("replace".into()), Out::Null]));
        };
        let ours = url::Url::parse(&by.from.url)
            .is_ok_and(|u| u.origin().ascii_serialization() == cx.st().origin);
        let from = if ours { told(cx, &by.from) } else { Out::Null };
        Ok(Out::List(vec![Out::Str(by.kind.into()), from]))
    }
    /// `state(id)`: the state of an entry, made anew.
    host_state "state" |cx, args| {
        let id = cv::string(cx, args.get(0))?;
        let state = cx.st().history.places.iter().find(|p| p.id == id).and_then(|p| p.shared.clone());
        match state {
            Some(s) => crate::dom::session::deserialize(cx, &s).map(Out::Value),
            None => Ok(Out::Undefined),
        }
    }
    /// `setState(value)`: gives the current entry a state.
    host_set_state "setState" |cx, args| {
        let state = given(cx, args.get(0))?;
        let n = crate::dom::session::op_number(cx);
        let mut st = cx.st();
        let h = &mut st.history;
        let i = h.index;
        let place = std::rc::Rc::make_mut(&mut h.places[i]);
        place.shared = state;
        let place = h.places[i].clone();
        h.ops.push((n, HistoryOp::Replace(place)));
        Ok(Out::Undefined)
    }
    /// `resolve(url)`: the absolute address, or `null`.
    host_resolve "resolve" |cx, args| {
        let url = cv::string(cx, args.get(0))?;
        Ok(crate::dom::resolve_url(cx, &url).map_or(Out::Null, Out::Str))
    }
    /// `rewritable(url)`: whether the document could have this address in place.
    host_rewritable "rewritable" |cx, args| {
        let to = cv::string(cx, args.get(0))?;
        let own = cx.st().url.clone();
        Ok(Out::Bool(match (url::Url::parse(&own), url::Url::parse(&to)) {
            (Ok(own), Ok(to)) => rewritable(&own, &to),
            _ => false,
        }))
    }
    /// `navigate(url, replace, push, state)`: goes there as any other navigation of the page;
    /// `push` makes an entry though the address is the same.
    host_navigate "navigate" |cx, args| {
        let url = cv::string(cx, args.get(0))?;
        let by = By {
            shared: Some(given(cx, args.get(3))?),
            push: args.get(2).is_true(),
            ..By::default()
        };
        crate::dom::input::navigate(cx, &url, args.get(1).is_true(), by);
        Ok(Out::Undefined)
    }
    /// `reload(state)`.
    host_reload "reload" |cx, args| {
        let shared = given(cx, args.get(0))?;
        let url = cx.st().url.clone();
        let request = NavRequest { reload: true, shared, ..NavRequest::get(url, true) };
        leave(cx, request, By::default());
        Ok(Out::Undefined)
    }
    /// `go(id, asked)`: to an entry of the history, after this task.
    host_go "go" |cx, args| {
        let to = Some(cv::string(cx, args.get(0))?);
        let asked = args.get(1).is_true();
        let n = crate::dom::session::op_number(cx);
        cx.st().history.ops.push((n, HistoryOp::Traverse { delta: 0, to, asked }));
        crate::frames::wanted(cx);
        Ok(Out::Undefined)
    }
    /// `commit(url, replace, state)`: the address of what the page took over.
    host_commit "commit" |cx, args| {
        let url = cv::string(cx, args.get(0))?;
        let shared = given(cx, args.get(2))?;
        let state = cx.st().history.asked.take();
        commit(cx, &url, state, shared, args.get(1).is_true());
        Ok(Out::Undefined)
    }
    /// `fire(target, event)`: as the browser does; whether nobody cancelled it.
    host_fire "fire" |cx, args| {
        let target = cv::obj(cx, args.get(0), Iface::EventTarget)?;
        let event = cv::obj(cx, args.get(1), Iface::Event)?;
        crate::dom::event_target::trust(cx, event)?;
        let kept = crate::dom::event_target::dispatch(cx, Target::Object(target.slab()?), event)?;
        Ok(Out::Bool(kept))
    }
    /// `clone(value)`: a copy as an entry keeps it.
    host_clone "clone" |cx, args| {
        match given(cx, args.get(0))? {
            Some(s) => crate::dom::session::deserialize(cx, &s).map(Out::Value),
            None => Ok(Out::Undefined),
        }
    }
    /// `where(error)`: the message and place that an uncaught error is reported with.
    host_where "where" |cx, args| {
        let m = v8::Exception::create_message(cx.scope, args.get(0));
        let text = m.get(cx.scope).to_rust_string_lossy(cx.scope);
        let file = m
            .get_script_resource_name(cx.scope)
            .filter(|n| n.is_string())
            .map(|n| n.to_rust_string_lossy(cx.scope))
            .filter(|n| !n.is_empty());
        let (file, line, column) = match file {
            Some(f) => (f, m.get_line_number(cx.scope).unwrap_or(0), m.get_start_column() + 1),
            None => caller(cx).unwrap_or_else(|| (cx.st().url.clone(), 0, 0)),
        };
        Ok(Out::List(vec![
            Out::Str(text),
            Out::Str(file),
            Out::Num(line as f64),
            Out::Num(column as f64),
        ]))
    }
    /// `at()`: where the page is scrolled.
    host_at "at" |cx, _args| {
        let (x, y) = crate::dom::scroll::offset(cx, crate::Scroller::Viewport);
        Ok(Out::Str(format!("{x},{y}")))
    }
    /// `active()`: whether this document is shown still.
    host_active "active" |cx, _args| {
        Ok(Out::Bool(crate::frames::active(&cx.realm)))
    }
    /// `stays()`: whether this document is shown, and not being left.
    host_stays "stays" |cx, _args| {
        let leaving = cx.st().leaving;
        Ok(Out::Bool(!leaving && crate::frames::active(&cx.realm)))
    }
    /// `scroll(url)`: to the fragment of the address, or to where the page was (`null`).
    host_scroll "scroll" |cx, args| {
        if args.get(0).is_null() {
            restore_scroll(cx);
        } else {
            let url = cv::string(cx, args.get(0))?;
            let fragment = url.split_once('#').map(|(_, f)| f.to_owned()).unwrap_or_default();
            crate::dom::scroll::to_fragment(cx, &fragment);
        }
        Ok(Out::Undefined)
    }
}

/// `host.navigation()`: evaluates the script side and returns its classes and `navigation`.
pub(crate) fn load(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    cv::call(scope, &args, &mut rv, |cx, _| {
        let scope = &mut *cx.scope;
        let host = v8::Object::new(scope);
        functions(scope, host);
        let made = crate::engine::evaluate(scope, SOURCE)
            .and_then(|f| v8::Local::<v8::Function>::try_from(f).ok())
            .and_then(|f| {
                let this = v8::undefined(scope).into();
                f.call(scope, this, &[host.into()])
            })
            .ok_or_else(|| Error::Type("the navigation API failed to load".into()))?;
        Ok(Out::Value(v8::Global::new(scope, made)))
    });
}
