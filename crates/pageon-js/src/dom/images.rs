//! The images of a page as its scripts see them. Pictures are fetched only to paint, so an
//! image with a source counts as loaded: it says so in a task of its own, without a request.

use std::collections::{BTreeMap, HashMap};

use pageon_dom::NodeId;

use crate::cv::{Cx, Error, R};
use crate::realm::Target;

/// How long an image takes on the page's clock (ms). Above zero, so that a page which sets
/// the next source in each `load` moves the clock, as with nested timers.
const LOAD_MS: f64 = 4.0;

/// The size of a picture that nothing tells: the default size of replaced elements.
const UNKNOWN: (u32, u32) = (300, 150);

/// The images of a document that a script or the parser gave a source.
#[derive(Debug, Default)]
pub struct Images {
    state: HashMap<NodeId, State>,
    /// Loads that have not told yet, by number.
    due: BTreeMap<u32, NodeId>,
    last: u32,
}

impl Images {
    /// Those whose `load` is still to come.
    pub(crate) fn loading(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.due.values().copied()
    }

    /// Forgets the others.
    pub(crate) fn retain(&mut self, here: impl Fn(&NodeId) -> bool) {
        self.state.retain(|n, _| here(n));
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct State {
    /// The number under which its event is due.
    due: Option<u32>,
    /// Still loading: `complete` is false.
    loading: bool,
}

/// The address an image shows, as written: its own, else that of a `<source>` before it in
/// its `<picture>`.
fn source(dom: &pageon_dom::Dom, id: NodeId) -> Option<String> {
    let own = dom.get(id).and_then(pageon_layout::image_url);
    own.or_else(|| {
        let picture = dom
            .parent(id)
            .filter(|&p| dom.get(p).is_some_and(|n| n.is_html("picture")))?;
        dom.children(picture)
            .take_while(|&c| c != id)
            .filter_map(|c| dom.get(c))
            .filter(|n| n.is_html("source"))
            .find_map(pageon_layout::image_url)
    })
}

/// Whether an image names a source at all, also an empty one: that fails to load.
fn asks(dom: &pageon_dom::Dom, id: NodeId) -> bool {
    dom.get(id)
        .is_some_and(|n| n.attr("src").is_some() || n.attr("srcset").is_some())
        || source(dom, id).is_some()
}

/// Whether there is no picture to show, as far as can be told without a request.
fn broken(cx: &Cx<'_, '_, '_>, id: NodeId) -> bool {
    match source(&cx.dom(), id) {
        None => true,
        Some(url) if is_data(&url) => {
            !pageon_net::data_url(url.trim()).is_some_and(|(_, b)| pageon_layout::is_image(&b))
        }
        Some(_) => false,
    }
}

fn is_data(url: &str) -> bool {
    url.trim_start()
        .get(..5)
        .is_some_and(|s| s.eq_ignore_ascii_case("data:"))
}

/// The `src` or `srcset` of an image was set or removed: it loads anew.
pub(crate) fn source_set(cx: &mut Cx<'_, '_, '_>, id: NodeId) -> R<()> {
    let asks = asks(&cx.dom(), id);
    let token = {
        let images = &mut cx.st().images;
        let old = images.state.insert(id, State::default());
        if let Some(old) = old.and_then(|s| s.due) {
            images.due.remove(&old);
        }
        if !asks {
            return Ok(());
        }
        images.last += 1;
        let token = images.last;
        let state = State {
            due: Some(token),
            loading: true,
        };
        images.state.insert(id, state);
        images.due.insert(token, id);
        token
    };
    let data = v8::Integer::new_from_unsigned(cx.scope, token);
    let f = v8::Function::builder(due)
        .data(data.into())
        .build(cx.scope)
        .ok_or(Error::Terminated)?;
    let timer = crate::realm::Timer {
        id: 0,
        realm: cx.realm.id,
        cb: cx.keep(f.into()),
        args: Vec::new(),
        interval: None,
        frame: false,
        idle: false,
        caused: false,
        nesting: 0,
    };
    cx.realm.shared.borrow_mut().schedule(timer, LOAD_MS);
    Ok(())
}

/// Images came into the document: they load when the call that put them there ends. Those that
/// loaded before stay as they are.
pub(crate) fn inserted(cx: &Cx<'_, '_, '_>, images: Vec<NodeId>) {
    let st = cx.realm.st.borrow();
    let mut dom = cx.realm.dom.borrow_mut();
    for id in images {
        if !st.images.state.contains_key(&id) {
            dom.notice(pageon_dom::Notice::Image(id));
        }
    }
}

fn due(scope: &mut v8::PinScope, args: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue) {
    let token = args.data().uint32_value(scope).unwrap_or(0);
    crate::cv::call(scope, &args, &mut rv, |cx, _| {
        let id = cx.st().images.due.remove(&token);
        if let Some(id) = id {
            cx.st().images.state.insert(id, State::default());
            let kind = if broken(cx, id) { "error" } else { "load" };
            super::event_target::fire(cx, Target::Node(id), kind, false, false)?;
        }
        cx.ret(())
    });
}

/// The images whose event is due before the `load` of the window: those the parser made, then
/// those scripts gave a source. Settles them; each comes with its event.
pub(crate) fn before_load(cx: &mut Cx<'_, '_, '_>) -> Vec<(NodeId, &'static str)> {
    let mut found: Vec<NodeId> = {
        let dom = cx.dom();
        let st = cx.realm.st.borrow();
        dom.traverse(dom.root())
            .filter_map(|e| match e {
                pageon_dom::Edge::Enter(id) => Some(id),
                pageon_dom::Edge::Leave(_) => None,
            })
            .filter(|&id| dom.get(id).is_some_and(|n| n.is_html("img")))
            .filter(|id| !st.images.state.contains_key(id) && asks(&dom, *id))
            .collect()
    };
    let images = &mut cx.st().images;
    found.extend(std::mem::take(&mut images.due).into_values());
    for &id in &found {
        images.state.insert(id, State::default());
    }
    found
        .into_iter()
        .map(|id| (id, if broken(cx, id) { "error" } else { "load" }))
        .collect()
}

/// `complete`.
pub(crate) fn complete(cx: &Cx<'_, '_, '_>, id: NodeId) -> bool {
    let st = cx.realm.st.borrow();
    match st.images.state.get(&id) {
        Some(state) => !state.loading,
        None => st.ready_state == "complete" || !asks(&cx.dom(), id),
    }
}

/// `decode()`: whether there is a picture. The image is complete from here on; its event
/// still comes.
pub(crate) fn decode(cx: &mut Cx<'_, '_, '_>, id: NodeId) -> bool {
    cx.st().images.state.entry(id).or_default().loading = false;
    !broken(cx, id)
}

/// The natural size: that of a picture written into the page, else as the attributes or the
/// box say. A guess, but never the 0×0 by which scripts know a broken picture.
pub(crate) fn natural_size(cx: &mut Cx<'_, '_, '_>, id: NodeId) -> R<(u32, u32)> {
    if !complete(cx, id) {
        return Ok((0, 0));
    }
    let Some(url) = source(&cx.dom(), id) else {
        return Ok((0, 0));
    };
    if is_data(&url) {
        let size =
            pageon_net::data_url(url.trim()).and_then(|(_, b)| pageon_layout::image_size(&b));
        return Ok(size.unwrap_or((0, 0)));
    }
    let side = |cx: &Cx<'_, '_, '_>, name| {
        let v = cx
            .dom()
            .get(id)?
            .attr(name)
            .and_then(pageon_dom::parse_integer)?;
        u32::try_from(v).ok().filter(|&v| v > 0)
    };
    if let (Some(w), Some(h)) = (side(cx, "width"), side(cx, "height")) {
        return Ok((w, h));
    }
    let this = crate::cv::Obj::Node(id);
    let w = super::html_element::get_offset_width(cx, this)?.unsigned_abs();
    let h = super::html_element::get_offset_height(cx, this)?.unsigned_abs();
    Ok(if w > 0 && h > 0 { (w, h) } else { UNKNOWN })
}
