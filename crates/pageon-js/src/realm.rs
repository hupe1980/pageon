//! A realm: one document's global, wrappers, listeners and objects; and the page-wide clock.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use pageon_dom::{Dom, NodeId};
use pageon_layout::{Layout, Stylesheet, Viewport};

use crate::cv::Value;
use crate::generated::Iface;
use crate::{PageError, PageErrorKind};

thread_local! {
    /// Live contexts' realms and worlds by key: a context finds its entry through a private
    /// property of its global (context slots use weak handles, which shared isolates do not
    /// support).
    static REALMS: RefCell<foldhash::HashMap<u32, (Rc<Realm>, u32)>> = RefCell::default();
    static NEXT_KEY: std::cell::Cell<u32> = const { std::cell::Cell::new(1) };
    /// What asks for styles or a layout now (see [`cause`]).
    static CAUSE: std::cell::Cell<&'static str> = const { std::cell::Cell::new("other") };
}

/// Names the script-visible API or internal step that asks for styles or a layout until the
/// guard drops (the innermost name counts): [`Realm::layout_causes`] says what each cost.
pub(crate) fn cause(name: &'static str) -> CauseGuard {
    CauseGuard(CAUSE.replace(name))
}

/// Restores the cause before it (see [`cause`]).
pub(crate) struct CauseGuard(&'static str);

impl Drop for CauseGuard {
    fn drop(&mut self) {
        CAUSE.set(self.0);
    }
}

/// What one cause (`offsetWidth`, `IntersectionObserver`, …) asked of styles and layout.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct LayoutCause {
    /// Times it asked for styles or a layout.
    pub asks: u32,
    /// Asks answered with what was at hand: nothing had changed.
    pub hits: u32,
    /// Asks answered with the last layout after a restyle found nothing a layout reads.
    pub kept: u32,
    /// Layouts computed (boxes).
    pub layouts: u32,
    /// Restyles of what the changes reach.
    pub restyles: u32,
    /// Restyles by reason: of every element for a new styler (the first, or another
    /// viewport); of what changed author sheets reach (Stylo's stylesheet invalidation); of
    /// every element for another top layer, or a change log that says "all".
    pub full: [u32; 4],
    /// Elements whose style those restyles computed.
    pub styled: u64,
}

impl LayoutCause {
    /// Restyles and layouts computed: what the cause cost.
    pub fn computed(&self) -> u32 {
        self.layouts + self.restyles + self.full.iter().sum::<u32>()
    }

    /// Adds another count of the same cause.
    pub fn add(&mut self, o: &Self) {
        self.asks += o.asks;
        self.hits += o.hits;
        self.kept += o.kept;
        self.layouts += o.layouts;
        self.restyles += o.restyles;
        for (a, b) in self.full.iter_mut().zip(o.full) {
            *a += b;
        }
        self.styled += o.styled;
    }
}

/// The private property a window's global holds its registry key in, kept by the isolate:
/// making the name again for each call cost more than the lookup itself.
struct Key(v8::Global<v8::Private>);

/// Readies an isolate for [`register`].
pub(crate) fn prepare(scope: &mut v8::PinScope<'_, '_, ()>) {
    let name = v8::String::new(scope, "pageon.realm");
    let key = v8::Private::for_api(scope, name);
    let key = Key(v8::Global::new(scope, key));
    scope.set_slot(key);
}

/// The registry key a global holds (`None`: not a global of an engine).
fn key_of(scope: &v8::PinScope<'_, '_>, global: v8::Local<'_, v8::Object>) -> Option<u32> {
    let key = v8::Local::new(scope, &scope.get_slot::<Key>()?.0);
    let v = global.get_private(scope, key)?;
    v.is_uint32().then(|| v.uint32_value(scope)).flatten()
}

/// The realm and world of the context with this global.
fn entry(
    scope: &v8::PinScope<'_, '_>,
    global: v8::Local<'_, v8::Object>,
) -> Option<(Rc<Realm>, u32)> {
    let key = key_of(scope, global)?;
    REALMS.with(|r| r.borrow().get(&key).cloned())
}

/// The most isolated worlds one document may have.
pub const MAX_WORLDS: usize = 16;

/// Registers a realm's context and tags its global with the realm's key and its world (0 is
/// the main world; isolated worlds are other contexts of the same realm).
pub(crate) fn register(
    scope: &v8::PinScope<'_, '_>,
    global: v8::Local<'_, v8::Object>,
    realm: Rc<Realm>,
    world: u32,
) -> u32 {
    let id = NEXT_KEY.with(|k| {
        let v = k.get();
        k.set(v.wrapping_add(1).max(1));
        v
    });
    REALMS.with(|r| r.borrow_mut().insert(id, (realm, world)));
    if let Some(key) = scope.get_slot::<Key>() {
        let key = v8::Local::new(scope, &key.0);
        let value = v8::Integer::new_from_unsigned(scope, id);
        global.set_private(scope, key, value.into());
    }
    id
}

/// The world of a context, by its global (0: the main world).
pub(crate) fn world_of_global(
    scope: &v8::PinScope<'_, '_>,
    global: v8::Local<'_, v8::Object>,
) -> u32 {
    entry(scope, global).map_or(0, |(_, world)| world)
}

/// Forgets a realm (its engine is going).
pub(crate) fn unregister(key: u32) {
    let _ = REALMS.try_with(|r| r.borrow_mut().remove(&key));
}

/// The realm whose script is running (the entered context): the caller when a script calls a
/// function of another realm, as the sender of `postMessage` is.
pub fn entered(scope: &v8::PinScope<'_, '_>) -> Option<Rc<Realm>> {
    let context = scope.get_entered_or_microtask_context();
    entry(scope, context.global(scope)).map(|(realm, _)| realm)
}

/// The realm and world of the current context.
pub fn current(scope: &v8::PinScope<'_, '_>) -> Option<(Rc<Realm>, u32)> {
    let context = scope.get_current_context();
    entry(scope, context.global(scope))
}

/// The engine realm whose global (window) `o` is, if it is one.
pub(crate) fn of_global(
    scope: &v8::PinScope<'_, '_>,
    o: v8::Local<'_, v8::Object>,
) -> Option<usize> {
    entry(scope, o).map(|(realm, _)| realm.id)
}

/// An event target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Target {
    /// The window.
    Window,
    /// A node.
    Node(NodeId),
    /// A non-node event target (`XMLHttpRequest`, `AbortSignal`) in the slab.
    Object(u32),
}

/// An event handler of a target (`el.onclick`, `onclick="…"`).
#[derive(Debug, Clone)]
pub struct Handler {
    /// The function; `None` when a script set `null` or the attribute does not compile.
    pub callback: Option<Value>,
    /// The content attribute's text when this was set: another text means the attribute
    /// changed since, and is the handler now.
    pub attr: Option<String>,
    /// The attribute's element, for a handler compiled from one.
    pub inline_node: Option<NodeId>,
}

/// An event listener.
#[derive(Debug, Clone)]
pub struct Listener {
    /// Event type.
    pub ty: String,
    /// Callback (function or object with `handleEvent`).
    pub cb: Value,
    /// Capture phase.
    pub capture: bool,
    /// Removed after the first call.
    pub once: bool,
    /// `preventDefault()` does nothing.
    pub passive: bool,
    /// Removed (a removal during dispatch must take effect at once).
    pub removed: Rc<std::cell::Cell<bool>>,
    /// The place of an event handler (`onerror = f`) of this world among the listeners: it
    /// runs where it was first set, not as a listener of its own.
    pub handler: Option<u32>,
}

/// An `ErrorEvent`'s message, filename, lineno, colno and error.
pub type ErrorInfo = (String, String, u32, u32, Option<Value>);

/// What a `StorageEvent` tells.
#[derive(Debug, Clone, Default)]
pub struct StorageChange {
    /// The key; `None` when everything was removed.
    pub key: Option<String>,
    /// The value before.
    pub old: Option<String>,
    /// The value now.
    pub new: Option<String>,
    /// The address of the document that made the change.
    pub url: String,
    /// The `Storage` it is about.
    pub area: Option<crate::cv::Obj>,
}

/// An event's state.
#[derive(Debug, Clone, Default)]
pub struct EventData {
    /// `type`.
    pub ty: String,
    /// `bubbles`.
    pub bubbles: bool,
    /// `cancelable`.
    pub cancelable: bool,
    /// `composed`.
    pub composed: bool,
    /// Set by `preventDefault` (cancelable events only).
    pub canceled: bool,
    /// `stopPropagation`.
    pub stop: bool,
    /// `stopImmediatePropagation`.
    pub stop_immediate: bool,
    /// A passive listener is running.
    pub passive: bool,
    /// Being dispatched.
    pub dispatching: bool,
    /// Initialized (constructor or `initEvent`).
    pub initialized: bool,
    /// Dispatched by the engine (user input), not by script.
    pub trusted: bool,
    /// `target`.
    pub target: Option<Target>,
    /// `currentTarget`.
    pub current: Option<Target>,
    /// `eventPhase`.
    pub phase: u16,
    /// `timeStamp` (ms since the time origin).
    pub time: f64,
    /// `detail` (CustomEvent: any; UIEvent: long).
    pub detail: Option<Value>,
    /// `UIEvent.view` of an event that a script made.
    pub view: Option<crate::cv::Obj>,
    /// `UIEvent.detail`.
    pub ui_detail: i32,
    /// Mouse/keyboard fields.
    pub input: InputData,
    /// `relatedTarget`.
    pub related: Option<Target>,
    /// `SubmitEvent.submitter`.
    pub submitter: Option<NodeId>,
    /// `SubmitEvent.agentInvoked`: an agent's tool call submitted the form.
    pub agent: bool,
    /// `ToolActivatedEvent.toolName`, `ToolCancelEvent.toolName`.
    pub tool: String,
    /// `ToggleEvent.oldState` and `newState`.
    pub toggle: (String, String),
    /// `CommandEvent`: the command.
    pub command: String,
    /// `StorageEvent`: key, old and new value, address and storage.
    pub storage: Option<Box<StorageChange>>,
    /// `AnimationEvent`, `TransitionEvent`.
    pub animation: Option<Box<AnimationInfo>>,
    /// `ToggleEvent.source`: the element that showed or hid the popover.
    pub source: Option<NodeId>,
    /// The path of the current dispatch (for `composedPath()`).
    pub path: Vec<Target>,
    /// `ProgressEvent`: `lengthComputable`, `loaded`, `total`.
    pub progress: (bool, f64, f64),
    /// `MediaQueryListEvent`: media and matches.
    pub media: Option<(String, bool)>,
    /// `MessageEvent`: origin, lastEventId and source (data is in `detail`).
    pub message: Option<Box<(String, String, Option<crate::cv::Obj>)>>,
    /// `MessageEvent`: the ports it carries (slab ids).
    pub ports: Vec<u32>,
    /// `ErrorEvent`: message, filename, lineno, colno, error.
    pub error: Option<Box<ErrorInfo>>,
    /// `PromiseRejectionEvent`: promise and reason.
    pub rejection: Option<Box<(Value, Value)>>,
    /// `SecurityPolicyViolationEvent`.
    pub violation: Option<Box<crate::generated::SecurityPolicyViolationEventInit>>,
    /// `HashChangeEvent`: the old and the new URL.
    pub urls: Option<Box<[String; 2]>>,
    /// `CloseEvent`: wasClean, code, reason.
    pub close: Option<Box<(bool, u16, String)>>,
    /// `BeforeUnloadEvent.returnValue`.
    pub warning: Option<Box<str>>,
    /// `PageTransitionEvent.persisted`.
    pub persisted: bool,
    /// `FormDataEvent`: its `FormData` (slab id).
    pub form_data: Option<u32>,
    /// `DragEvent`, `ClipboardEvent`, `InputEvent`: its `DataTransfer` (slab id).
    pub drag: Option<u32>,
    /// `InputEvent.getTargetRanges()`.
    pub ranges: Vec<(pageon_dom::Boundary, pageon_dom::Boundary)>,
    /// `InputEvent`, `CompositionEvent`, `KeyboardEvent`: `inputType`, `data`, `isComposing`.
    pub input_kind: Option<Box<(String, Option<String>, bool)>>,
}

/// `AnimationEvent` and `TransitionEvent` fields.
#[derive(Debug, Clone, Default)]
pub struct AnimationInfo {
    /// `animationName` or `propertyName`.
    pub name: String,
    /// `elapsedTime` (seconds).
    pub elapsed: f64,
    /// `pseudoElement`.
    pub pseudo: String,
}

/// Mouse and keyboard event fields.
#[derive(Debug, Clone, Default)]
pub struct InputData {
    /// `screenX`, `screenY`, `clientX`, `clientY`.
    pub screen: (i32, i32),
    /// Client coordinates.
    pub client: (f64, f64),
    /// Modifier keys: ctrl, shift, alt, meta.
    pub mods: (bool, bool, bool, bool),
    /// `button`, `buttons`.
    pub button: (i16, u16),
    /// `key`, `code`.
    pub key: (String, String),
    /// `location`, `repeat`, `isComposing`.
    pub location: u32,
    /// `repeat`.
    pub repeat: bool,
    /// Legacy `charCode`, `keyCode`.
    pub legacy: (u32, u32),
    /// What a `PointerEvent` adds.
    pub pointer: Option<Box<Pointer>>,
    /// The viewport's scroll when the event was created (`pageX` = `clientX` + this).
    pub page_offset: (f64, f64),
    /// `WheelEvent`: `deltaX`, `deltaY`, `deltaZ`, `deltaMode`.
    pub delta: (f64, f64, f64, u32),
}

/// A `PointerEvent`'s own attributes.
#[derive(Debug, Clone)]
pub struct Pointer {
    /// `pointerId`.
    pub id: i32,
    /// `pointerType`.
    pub kind: String,
    /// `isPrimary`.
    pub primary: bool,
    /// `width`, `height`.
    pub size: (f64, f64),
    /// `pressure`, `tangentialPressure`.
    pub pressure: (f64, f64),
    /// `tiltX`, `tiltY`, `twist`.
    pub tilt: (i32, i32, i32),
    /// `altitudeAngle`, `azimuthAngle`.
    pub angle: (f64, f64),
    /// `persistentDeviceId`.
    pub device: i32,
}

impl Default for Pointer {
    fn default() -> Self {
        Self {
            id: 0,
            kind: String::new(),
            primary: false,
            size: (1.0, 1.0),
            pressure: (0.0, 0.0),
            tilt: (0, 0, 0),
            angle: (std::f64::consts::FRAC_PI_2, 0.0),
            device: 0,
        }
    }
}

/// A navigation a document asked for (link, form, `location`), performed by the tab after the
/// task that asked.
#[derive(Debug, Clone)]
pub struct NavRequest {
    /// Absolute URL.
    pub url: String,
    /// `GET` or `POST`.
    pub method: String,
    /// Body (`POST`).
    pub body: Vec<u8>,
    /// `Content-Type` of the body.
    pub content_type: Option<String>,
    /// Replace the current history entry (`location.replace`).
    pub replace: bool,
    /// A form's submission.
    pub form: bool,
    /// What a `blob:` address of the document's origin stood for when it asked: the page may
    /// revoke the address right after.
    pub object: Option<Rc<pageon_net::Object>>,
    /// The current entry's address again (`location.reload()`): the entry stays.
    pub reload: bool,
    /// The state for `navigation` that the new entry gets.
    pub shared: Option<crate::dom::session::State>,
    /// The page that asked had a user activation: the agent's `back` returns to what was shown
    /// before.
    pub activated: bool,
    /// The referrer policy the link or form asks for.
    pub referrer: Option<pageon_net::ReferrerPolicy>,
}

impl NavRequest {
    /// A `GET` of `url`.
    pub fn get(url: String, replace: bool) -> Self {
        Self {
            url,
            method: "GET".into(),
            body: Vec::new(),
            content_type: None,
            replace,
            form: false,
            object: None,
            reload: false,
            shared: None,
            activated: false,
            referrer: None,
        }
    }
}

/// A dialog a page opened (`alert`, `confirm`, `prompt`), answered at once by the policy.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Dialog {
    /// `alert`, `confirm` or `prompt`.
    pub kind: String,
    /// The message.
    pub message: String,
    /// Explicit plain text supplied for a prompt. Page-provided defaults stay in the page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    /// Whether it was accepted (alerts are always acknowledged).
    pub accepted: bool,
}

/// A live collection's definition.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Coll {
    /// `getElementsByTagName` (qualified name, `*` for all).
    Tag(NodeId, String),
    /// `getElementsByTagNameNS`.
    TagNs(NodeId, Option<String>, String),
    /// `getElementsByClassName`.
    Class(NodeId, Vec<String>),
    /// `getElementsByName`.
    Name(String),
    /// `document[name]` when several elements have the name.
    Named(String),
    /// `children`.
    Children(NodeId),
    /// `childNodes`.
    ChildNodes(NodeId),
    /// `select.options`.
    Options(NodeId),
    /// `select.selectedOptions`.
    Selected(NodeId),
    /// `form.elements`.
    FormElements(NodeId),
    /// `form.elements[name]` when several controls share it (`RadioNodeList`).
    Radio(NodeId, String),
    /// `table.rows`: its rows, in its head, bodies and foot.
    TableRows(NodeId),
    /// `section.rows` of a table's head, body or foot.
    SectionRows(NodeId),
    /// `row.cells`.
    RowCells(NodeId),
    /// `table.tBodies`.
    TableBodies(NodeId),
    /// `document.images` / `links` / `forms` / `scripts`.
    Doc(&'static str),
}

/// A non-node object.
#[derive(Debug, Clone)]
pub enum Slot {
    /// Nothing: a place to use again.
    Free,
    /// An `ImageData` size: width and height. One entry for every object of that size; the
    /// pixels are on each wrapper, which nothing here keeps (see `dom::canvas`).
    ImageData(u32, u32),
    /// A canvas `TextMetrics`.
    TextMetrics(pageon_layout::CanvasTextMetrics),
    /// An event.
    Event(Box<EventData>),
    /// A plain `EventTarget` (`new EventTarget()`, or a class that extends it).
    Target,
    /// `document.fonts`: the `FontFace`s added to it.
    Fonts(Vec<u32>),
    /// A `FontFace`.
    FontFace(Box<crate::dom::fonts::Face>),
    /// `classList` and other `DOMTokenList`s: element and attribute.
    TokenList(NodeId, &'static str),
    /// An element's `ValidityState`.
    Validity(NodeId),
    /// A custom element's `ElementInternals`.
    Internals(NodeId),
    /// A custom element's `CustomStateSet`.
    States(NodeId),
    /// A constructed `CSSStyleSheet` (index into the realm's sheets).
    Sheet(u32),
    /// A sheet's `cssRules` (the sheet's slab id).
    RuleList(u32),
    /// `MediaList` of a sheet or `@media` rule (their object).
    MediaList(u32),
    /// A rule of a sheet: the sheet's slab id and the rule's index.
    Rule(u32, u32),
    /// The `style` of a rule, named as the rule.
    RuleStyle(u32, u32),
    /// `document.styleSheets` (or a shadow root's).
    SheetList(pageon_dom::NodeId),
    /// `element.style`.
    Style(NodeId),
    /// `getComputedStyle(element)`.
    Computed(NodeId, Option<pageon_style::Pseudo>),
    /// A static `NodeList` (`querySelectorAll`).
    Static(Rc<[NodeId]>),
    /// `childNodes` (live).
    ChildNodes(NodeId),
    /// A live `HTMLCollection`.
    Collection(Coll),
    /// `dataset`.
    DataSet(NodeId),
    /// `location`.
    Location,
    /// `navigator`.
    Navigator,
    /// `navigator.userAgentData`.
    UaData,
    /// `document.modelContext` (WebMCP).
    ModelContext,
    /// `window.toolManager` (WebMCP).
    ToolManager,
    /// A `Tool` (WebMCP): a snapshot of one registration, made by `getTools()`.
    Tool(Box<crate::dom::webmcp::Snapshot>),
    /// `visualViewport`.
    VisualViewport,
    /// `customElements`.
    CustomElements,
    /// `performance`.
    Performance,
    /// `screen`.
    Screen,
    /// `crypto.subtle`.
    Subtle,
    /// A Web Crypto key.
    CryptoKey(Box<crate::dom::subtle::Key>),
    /// A `MessagePort` of a `MessageChannel`.
    Port(Box<crate::dom::basics::Port>),
    /// A `Range`: a live range of the document.
    Range(pageon_dom::RangeId),
    /// A `StaticRange`.
    StaticRange(pageon_dom::Boundary, pageon_dom::Boundary),
    /// The document's `Selection`.
    Selection,
    /// A `CaretPosition`: node and offset.
    CaretPosition(NodeId, u32),
    /// `navigator.clipboard` and `navigator.credentials`.
    Clipboard,
    /// `navigator.permissions`, `navigator.userActivation`, `screen.orientation`,
    /// `navigator.plugins` and `navigator.mimeTypes`: stateless singletons.
    Platform,
    /// A `PermissionStatus`: the permission's name.
    Permission(String),
    /// A `Plugin` (index into the PDF viewer list).
    Plugin(u8),
    /// A `MimeType` (0: `application/pdf`, 1: `text/pdf`) of a plugin.
    MimeType(u8, u8),
    /// A `PublicKeyCredential`.
    Credential(Box<crate::dom::credentials::Cred>),
    /// An authenticator response.
    AuthResponse(Box<crate::dom::credentials::Resp>),
    /// A `BroadcastChannel`: its name, and whether it is open.
    Broadcast(String, bool),
    /// A `MessageChannel`: its two ports.
    Channel(u32, u32),
    /// A `Worker`.
    Worker(Box<crate::dom::workers::Handle>),
    /// A `PerformanceMark` or `PerformanceMeasure`.
    PerfEntry(Box<crate::dom::timing::Entry>),
    /// A `PerformanceObserver`.
    PerfObserver(Box<crate::dom::timing::ObserverData>),
    /// A `PerformanceObserverEntryList`.
    PerfEntryList(Vec<u32>),
    /// A `DOMRect`: x, y, width, height.
    Rect([f64; 4]),
    /// `History`.
    History,
    /// `Crypto`.
    Crypto,
    /// A `MediaQueryList`.
    MediaQuery(Box<crate::dom::platform::MediaData>),
    /// A `TextEncoder`.
    Encoder,
    /// A `TextDecoder`.
    Decoder(Box<crate::dom::platform::DecoderData>),
    /// A `ResizeObserver`.
    Resize(Box<crate::dom::platform::ResizeData>),
    /// A `ResizeObserverEntry`.
    ResizeEntry(Box<crate::dom::platform::ResizeEntryData>),
    /// A `ResizeObserverSize`: inline, block.
    ResizeSize([f64; 2]),
    /// An `IdleDeadline`: the end of its idle period (page time).
    Idle(f64),
    /// A `DOMRectList`.
    RectList(Vec<[f64; 4]>),
    /// `element.attributes`.
    NamedNodeMap(NodeId),
    /// An attribute (element, qualified name).
    Attr(NodeId, String),
    /// `document.implementation`.
    Implementation,
    /// A 2D context, by what it draws on.
    Canvas(crate::dom::canvas::Target),
    /// An `OffscreenCanvas`: width and height.
    Offscreen(u64, u64),
    /// An `ImageBitmap`; `None` once closed or transferred.
    ImageBitmap(Option<Rc<crate::dom::canvas::Bitmap>>),
    /// A `Path2D`.
    Path2D(Box<crate::dom::canvas::Path>),
    /// A `CanvasGradient`.
    Gradient(Box<crate::dom::canvas::Gradient>),
    /// A `CanvasPattern`.
    Pattern(Box<crate::dom::canvas::Pattern>),
    /// `Headers`: the list and whether script may change it.
    Headers(crate::dom::net::HeaderList),
    /// A `Request`.
    Request(Box<crate::dom::net::RequestData>),
    /// A `Response`.
    Response(Box<crate::dom::net::ResponseData>),
    /// A `MutationObserver`.
    Observer(Box<crate::dom::observers::ObserverData>),
    /// A `MutationRecord`.
    Record(Box<crate::dom::observers::RecordData>),
    /// An `IntersectionObserver`.
    Intersection(Box<crate::dom::intersection::IoData>),
    /// An `IntersectionObserverEntry`.
    IoEntry(Box<crate::dom::intersection::EntryData>),
    /// An `XMLSerializer` (stateless).
    Serializer,
    /// An `XPathEvaluator` (stateless).
    XPathEvaluator,
    /// An `XPathExpression`.
    XPathExpression(Rc<pageon_dom::XPath>),
    /// An `XPathResult`.
    XPathResult(Box<crate::dom::xpath::ResultData>),
    /// A `TreeWalker`.
    Walker(Box<crate::dom::traversal::WalkerData>),
    /// An `AbortController` (its signal).
    Controller(u32),
    /// An `AbortSignal`.
    Signal(crate::dom::net::SignalData),
    /// An `XMLHttpRequest`.
    Xhr(Box<crate::dom::net::XhrData>),
    /// A `WebSocket`.
    WebSocket(Box<crate::dom::realtime::WsData>),
    /// A `DataTransfer`.
    DataTransfer(Box<crate::dom::dnd::DtData>),
    /// A `DataTransferItemList` (its data transfer).
    DtItems(u32),
    /// A `DataTransferItem` (its data transfer and index).
    DtItem(u32, usize),
    /// An `EventSource`.
    EventSource(Box<crate::dom::realtime::SseData>),
    /// A `URL` (and its `searchParams` object, once created).
    Url(Box<url::Url>, Option<u32>),
    /// `URLSearchParams` (and the `URL` it belongs to).
    Params(Vec<(String, String)>, Option<u32>),
    /// `FormData`.
    FormData(Vec<(String, crate::dom::blobs::Entry)>),
    /// A `Blob` or `File`.
    Blob(std::rc::Rc<crate::dom::blobs::BlobData>),
    /// A `FileList`.
    FileList(Vec<std::rc::Rc<crate::dom::blobs::BlobData>>),
    /// A `FileReader`.
    Reader(Box<crate::dom::blobs::ReaderData>),
    /// `localStorage` (`true`) or `sessionStorage`.
    Storage(bool),
    /// A `DOMException`.
    Exception {
        /// Name.
        name: String,
        /// Message.
        message: String,
    },
    /// A `QuotaExceededError`: its message, the quota and what was asked for.
    Quota(String, [Option<f64>; 2]),
}

/// A slab entry.
#[derive(Debug)]
pub struct SlabEntry {
    /// Interface of the wrapper.
    pub iface: Iface,
    /// The object.
    pub slot: Slot,
    /// The wrappers, once created: one per world.
    pub wrappers: Vec<(u32, v8::Global<v8::Object>)>,
}

/// How long a frame takes (ms).
const FRAME_MS: f64 = 16.0;

/// A process-wide order of focus changes across realms (frames have their own engines).
pub fn next_focus_seq() -> u64 {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
}

/// The form last asked for a control by name.
#[derive(Debug)]
pub struct FormNames {
    /// The form.
    pub form: NodeId,
    /// The version of the document it was asked at.
    pub version: u64,
    /// Its controls by `id` and `name`, once asked twice between two changes.
    pub index: Option<std::collections::HashMap<String, Vec<NodeId>>>,
}

/// One document's script-side state.
#[derive(Debug)]
pub struct State {
    /// Document URL.
    pub url: String,
    /// Origin (`scheme://host[:port]`).
    pub origin: String,
    /// Node wrappers, per world.
    pub wrappers: HashMap<(u32, NodeId), v8::Global<v8::Object>>,
    /// Nodes that moved to other documents, oldest first: their wrappers are kept a while.
    pub left: std::collections::VecDeque<NodeId>,
    /// What stands for an observer in other documents.
    pub twins: crate::dom::adopt::Twins,
    /// Non-node objects.
    pub slab: Vec<SlabEntry>,
    /// Places of `slab` to use again, for events only: the places of other objects tell the
    /// order they were made in.
    pub free: Vec<u32>,
    /// `pageshow` was fired.
    pub shown: bool,
    /// Forms that are making their entry list.
    pub listing: Vec<NodeId>,
    /// Places of events made or dispatched since they were last looked at.
    pub loose: Vec<u32>,
    /// The slab entry of each `ImageData` size.
    pub image_sizes: HashMap<(u32, u32), u32>,
    /// `[SameObject]` attributes: (node, attribute) → slab id.
    pub same: HashMap<(NodeId, &'static str), u32>,
    /// Window-level `[SameObject]` attributes.
    pub window_same: HashMap<&'static str, u32>,
    /// The page asked for notifications and was refused (pageon grants no permission).
    pub notifications_denied: bool,
    /// Listeners per target.
    pub listeners: HashMap<Target, Vec<Listener>>,
    /// CSS animations and transitions with events to come.
    pub animations: crate::dom::animations::Animations,
    /// Event handler IDL attributes: (world, target, event type) → callback.
    pub handlers: HashMap<(u32, Target, String), Handler>,
    /// The event a listener is being called for (`window.event`).
    pub event: Option<crate::cv::Obj>,
    /// The script element being run.
    pub current_script: Option<NodeId>,
    /// While the parser runs: what `document.write` wrote during the current script, for the
    /// parser to read next. `None` once parsing has ended (writing then throws).
    pub written: Option<String>,
    /// Documents that scripts write after the page was parsed.
    pub writes: crate::dom::document_write::Writes,
    /// The last node a script of a written document wrote, by script.
    pub last_written: Option<(NodeId, NodeId)>,
    /// Scripts that `document.write` made: for a policy, the parser inserted them.
    pub by_parser: std::collections::HashSet<NodeId>,
    /// `document.readyState`.
    pub ready_state: &'static str,
    /// When the document reached its milestones (`performance.timing`).
    pub milestones: crate::dom::navigation_timing::Milestones,
    /// Mutations so far (invalidates the layout cache).
    pub mutations: u64,
    /// [`Self::mutations`] when it was last looked whether the focus can stay where it is.
    pub focus_seen: u64,
    /// Live collections' items as of a document version (`Dom::changes`): reading `length`
    /// and every index in a loop walks the document once, not once per read.
    pub collections: std::collections::HashMap<Coll, (u64, std::rc::Rc<[NodeId]>)>,
    /// The controls of the form asked last by id and name, as of a document version.
    pub form_names: Option<FormNames>,
    /// Cached layout: ((mutations, element scroll generation) at build time, layout).
    pub layout: Option<((u64, u64), Rc<Layout>)>,
    /// Scroll positions.
    pub scroll: crate::dom::scroll::ScrollState,
    /// Custom element definitions and element states.
    pub custom: crate::dom::custom_elements::Registry,
    /// Each slot's assigned nodes at the last `slotchange` check.
    pub slots: HashMap<NodeId, Vec<NodeId>>,
    /// The document's change count when slot assignments were last compared.
    pub slots_checked: Option<u64>,
    /// The window's size: in a frame, its `<iframe>`'s content box.
    pub viewport: Viewport,
    /// The screen's size.
    pub screen: Viewport,
    /// The window's size when `resize` last fired (`None` until a frame's is known).
    pub window_seen: Option<Viewport>,
    /// The document's change count and the time when its frames were last measured.
    pub frames_measured: Option<(u64, f64)>,
    /// Stylesheets loaded with the page.
    pub stylesheets: Vec<Stylesheet>,
    /// Styles computed on the document itself (made on the first computed-style read), with
    /// the viewport it was made for and the author sheets it was given.
    pub styler: Option<Styles>,
    /// Open modal dialogs, in the order they were opened.
    pub modals: Vec<NodeId>,
    /// What `navigator` says: the session's identity profile.
    pub navigator: pageon_env::Navigator,
    /// Layouts computed for this document's scripts (geometry reads after changes).
    pub layouts: u32,
    /// Restyles that gave an element styles a layout reads.
    pub reshaped: u64,
    /// Script elements that must not run (inserted through markup, or already run).
    pub started_scripts: std::collections::HashSet<NodeId>,
    /// Script elements whose "force async" flag is set: made by `createElement`, `async`
    /// not set since (HTML: they run as soon as they load).
    pub force_async: std::collections::HashSet<NodeId>,
    /// Inline scripts the running call inserted: they run before it returns.
    pub inserted_scripts: Vec<NodeId>,
    /// Whether an uncaught exception is being announced: what its listeners throw is not.
    pub reporting: bool,
    /// Rejected promises to announce in a task of its own, unless handled by then.
    pub(crate) rejected: Vec<crate::engine::Unhandled>,
    /// The element a script named in an attribute that holds an id, as `commandForElement`.
    pub referred: HashMap<(NodeId, &'static str), NodeId>,
    /// What had the focus when a dialog opened.
    pub dialog_from: HashMap<NodeId, NodeId>,
    /// The images of the document and which of them have loaded.
    pub images: crate::dom::images::Images,
    /// What asks for the focus as the document is shown.
    pub autofocus: crate::dom::autofocus::Autofocus,
    /// The coders of its compression streams.
    pub coders: crate::dom::compression::Coders,
    /// `dialog.returnValue`.
    pub dialog_return: HashMap<NodeId, String>,
    /// Per media element: `(muted, volume, currentTime)` as the page set them.
    pub media: HashMap<NodeId, (bool, f64, f64)>,
    /// The default of each `<output>` whose value a script set, for a reset.
    pub output_defaults: HashMap<NodeId, String>,
    /// `window.name`.
    pub window_name: String,
    /// Canvases with a context, and the memory pictures may hold.
    pub canvases: crate::dom::Canvases,
    /// Tools the document registered (WebMCP, both APIs: one map), with their provenance.
    pub tools: Vec<crate::dom::webmcp::Registration>,
    /// The document's other WebMCP state: readiness, executions, the legacy warning.
    pub webmcp: crate::dom::webmcp::DocState,
    /// Form tools (WebMCP's declarative API) seen so far: form, name and the id they were
    /// given, so a form keeps its tool's id while it keeps its name.
    pub declared: Vec<(NodeId, String, u64)>,
    /// An agent's tool call is submitting a form (`SubmitEvent.agentInvoked`).
    pub agent_submit: bool,
    /// Code of the client is running: the document's policies do not hold it.
    pub client_code: bool,
    /// What the page answered an agent's submission with (`SubmitEvent.respondWith`).
    pub agent_response: Option<Value>,
    /// The document as a network client (origin, top-level site).
    pub client: pageon_net::Client,
    /// The cookies this document saw last, once it asked to be told of changes.
    pub cookies_seen: Option<Vec<pageon_net::Cookie>>,
    /// The function that takes news of locks and cookies (`dom/services.rs`).
    pub news: Option<Value>,
    /// Its place at the databases of its site, once it used IndexedDB.
    pub idb: Option<Rc<crate::indexeddb::Seat>>,
    /// The version of a service worker that runs here.
    pub service: Option<Rc<pageon_net::service_workers::Version>>,
    /// The function that takes news of service workers (`dom/service_workers`).
    pub service_news: Option<Value>,
    /// The session's network state (cookies, storage).
    pub net: Rc<RefCell<pageon_net::Net>>,
    /// The navigation the document asked for, if any.
    pub navigation: Option<NavRequest>,
    /// Dialogs opened since the last check.
    pub dialogs: Vec<Dialog>,
    /// What the page set `window.opener` to.
    pub opener: Option<Value>,
    /// Popup URLs (`window.open`, `target=_blank`) since the last check.
    pub popups: Vec<String>,
    /// Controls whose validation blocked a submission (or failed `reportValidity()`) since the
    /// last check.
    pub blocked: Vec<crate::dom::validation::Blocked>,
    /// Constructed stylesheets and the trees adopting them.
    pub sheets: crate::dom::sheets::Sheets,
    /// The `style` attribute read last: the element, the text and its declarations.
    pub inline: Option<(NodeId, String, std::rc::Rc<pageon_style::Declarations>)>,
    /// The files of each file input (set by uploads).
    pub files: std::collections::HashMap<NodeId, Vec<std::rc::Rc<crate::dom::blobs::BlobData>>>,
    /// The file input whose file chooser the last activation opened (taken by uploads).
    pub chooser: Option<NodeId>,
    /// Caps already reported (one page error per kind).
    pub refused: std::collections::HashSet<&'static str>,
    /// Dialogs beyond [`MAX_PER_ACTION`] since the last check (answered, counted, not kept).
    pub dialogs_more: usize,
    /// Popups beyond [`MAX_PER_ACTION`] since the last check (not opened, counted).
    pub popups_more: usize,
    /// Requests the document made in this step with `fetch` and XHR.
    pub requests_made: u32,
    /// Module fetch count for this document.
    pub modules_loaded: u32,
    /// Who gets the events of the pointer while its button is held.
    pub capture: crate::dom::pointer::Capture,
    /// The element that was last told that the pointer is over it.
    pub over: Option<NodeId>,
    /// The pointer's button is held (pressed on this element, at this point).
    pub pressed: Option<crate::dom::input::Press>,
    /// An HTML drag and drop in progress.
    pub drag: Option<crate::dom::input::DragSession>,
    /// Marks and measures on the performance timeline (slab ids, in order).
    pub timing: Vec<u32>,
    /// `PerformanceObserver`s observing (slab ids).
    pub perf_observers: Vec<u32>,
    /// `NodeIterator`s (slab ids), adjusted when nodes are removed.
    pub iterators: Vec<u32>,
    /// The `Range` object of the selection's range, once a script asked for it.
    pub sel_obj: Option<(pageon_dom::RangeId, u32)>,
    /// Where the last step up or down left the caret, and the column that the next one keeps.
    pub column: Option<(pageon_dom::Boundary, f32)>,
    /// Text controls whose selection changed (`selectionchange` at them).
    pub control_sel: Vec<NodeId>,
    /// What was edited, to be taken back.
    pub(crate) edits: crate::dom::editing::history::History,
    /// Values the vault filled into this page: never put on the clipboard.
    pub vault_values: Vec<String>,
    /// The modifier keys held during the current input action.
    pub mods: crate::dom::input::Mods,
    /// The mouse button of the current input action.
    pub button: crate::dom::input::Button,
    /// The click count of the current click (1–3; `detail` of mouse events).
    pub click_count: u8,
    /// Accept dialogs (`confirm` → true, `prompt` → its default) instead of dismissing them.
    pub accept_dialogs: bool,
    /// Explicit answer for the current agent action only.
    pub dialog_answer: Option<String>,
    /// `MutationObserver`s with registrations (slab ids, creation order).
    pub observers: Vec<u32>,
    /// The nodes they are registered at (`None`: to be collected).
    pub observed: Option<std::collections::HashMap<NodeId, Vec<(u32, usize)>>>,
    /// The microtask that tells them of changes is queued.
    pub observers_told: bool,
    /// `IntersectionObserver`s with targets to report.
    pub intersections: Vec<u32>,
    /// When focus last moved in this realm ([`next_focus_seq`] order; 0: never), so input can
    /// go to the frame that holds focus.
    pub focus_seq: u64,
    /// The module map.
    pub modules: Vec<crate::modules::ModuleRecord>,
    /// The import map.
    pub import_map: crate::modules::ImportMap,
    /// The session history as this document sees it, and its requests for the tab.
    pub history: crate::dom::session::HistoryState,
    /// The script side of `navigation`, once the page used it.
    pub navigation_script: Option<Value>,
    /// A form that is sent in a task of its own, and whether a user sent it.
    pub(crate) planned: Option<(NavRequest, crate::dom::navigation::By, bool)>,
    /// `MediaQueryList`s (slab ids), re-evaluated when the viewport changes.
    pub media_lists: Vec<u32>,
    /// The viewport the media query lists were last evaluated at.
    pub media_viewport: Option<Viewport>,
    /// `ResizeObserver`s with targets (slab ids, creation order).
    pub resize_observers: Vec<u32>,
    /// The layout (mutations, scroll generation) the resize observers last measured; `None`
    /// after a target was added.
    pub resize_seen: Option<(u64, u64)>,
    /// The document's `crypto` stream.
    pub crypto: crate::dom::platform::CryptoStream,
    /// The page's frame tree and this document's context in it (`None`: a document alone).
    pub frame: Option<(Rc<RefCell<crate::frames::Frames>>, u32)>,
    /// Windows of other frames as this realm sees them, and their cross-origin members, by
    /// (world, context, member; `""` for the window itself).
    pub remote: HashMap<(u32, u32, &'static str), v8::Global<v8::Object>>,
    /// A worker that ended (`terminate`, `close`): no further task runs in it.
    pub closed: bool,
    /// The document is being left: it goes nowhere, opens nothing and asks nobody.
    pub leaving: bool,
    /// The `fetch()` that runs is one of `navigator.sendBeacon()`.
    pub beacon: bool,
    /// What runs is the default of a user's click.
    pub by_user: bool,
    /// Another document is about to take its place.
    pub hidden: bool,
}

impl State {
    /// Adds a non-node object.
    pub fn alloc(&mut self, iface: Iface, slot: Slot) -> u32 {
        let event = matches!(slot, Slot::Event(_));
        let again = crate::dom::reclaim::only_scripts(&slot);
        let entry = SlabEntry {
            iface,
            slot,
            wrappers: Vec::new(),
        };
        let id = if again && let Some(id) = self.free.pop() {
            self.slab[id as usize] = entry;
            id
        } else {
            self.slab.push(entry);
            u32::try_from(self.slab.len() - 1).unwrap_or(u32::MAX)
        };
        if event {
            self.loose.push(id);
        }
        id
    }

    /// Frees the events that no script was given: most are dispatched to nobody.
    pub(crate) fn drop_unseen_events(&mut self) {
        for id in std::mem::take(&mut self.loose) {
            let e = &mut self.slab[id as usize];
            if e.wrappers.is_empty() && matches!(e.slot, Slot::Event(_)) {
                e.slot = Slot::Free;
                self.free.push(id);
            }
        }
    }

    /// The slab entry all `ImageData` objects of a size share.
    pub fn image_size(&mut self, w: u32, h: u32) -> u32 {
        if let Some(id) = self.image_sizes.get(&(w, h)) {
            return *id;
        }
        let id = self.alloc(Iface::ImageData, Slot::ImageData(w, h));
        self.image_sizes.insert((w, h), id);
        id
    }

    /// The slot of an object.
    pub fn slot(&self, id: u32) -> Option<&Slot> {
        self.slab.get(id as usize).map(|e| &e.slot)
    }

    /// The mutable slot of an object.
    pub fn slot_mut(&mut self, id: u32) -> Option<&mut Slot> {
        self.slab.get_mut(id as usize).map(|e| &mut e.slot)
    }
}

/// A timer or animation frame callback.
#[derive(Debug, Clone)]
pub struct Timer {
    /// Id (`setTimeout`'s return value).
    pub id: u32,
    /// Realm it belongs to.
    pub realm: usize,
    /// Callback.
    pub cb: Value,
    /// Extra arguments.
    pub args: Vec<Value>,
    /// Repeat interval (ms) for `setInterval`.
    pub interval: Option<f64>,
    /// An animation frame callback (gets the frame time).
    pub frame: bool,
    /// An idle callback (gets an `IdleDeadline`; runs after other timers due at that time).
    pub idle: bool,
    /// Set by the agent's current action, directly or through timers it set (see
    /// [`crate::Engine::begin_action`]).
    pub caused: bool,
    /// How many timer callbacks deep it was set (`setTimeout` inside `setTimeout`).
    pub nesting: u8,
}

/// The nesting from which `setTimeout` and `setInterval` wait at least 4 ms (HTML; Chrome
/// counts to five).
pub const MAX_NESTING: u8 = 5;

/// A task in the queue that is no timer: a message, or an answer from the network.
#[derive(Debug)]
pub enum Mail {
    /// A message for a `MessagePort` of a realm, with the ports it carries.
    Port {
        /// The port's realm.
        realm: usize,
        /// The port.
        to: u32,
        /// The message.
        data: Value,
        /// The ports.
        ports: Vec<u32>,
    },
    /// A message or an error between a worker and its owner.
    Worker(crate::dom::workers::Mail),
    /// A message for one of the engine's documents.
    Frame(crate::frames::Message),
    /// A `BroadcastChannel` message or storage change for a realm's channel or window.
    Cast {
        /// The realm.
        realm: usize,
        /// The channel.
        to: Option<u32>,
        /// What is told.
        cast: Rc<crate::dom::broadcast::Cast>,
    },
    /// What the script side of a realm's IndexedDB is told.
    Idb {
        /// The realm.
        realm: usize,
        /// What is told.
        news: crate::indexeddb::News,
    },
    /// What the script side of a realm's locks and cookies is told.
    News {
        /// The realm.
        realm: usize,
        /// What is told.
        news: crate::dom::services::News,
    },
    /// An answered request.
    Answer(Box<Pending>),
}

/// When a task is due (µs) and its place among those due then.
pub type Due = (u64, u64);

/// What to do when a script request completes.
#[derive(Debug)]
pub enum Done {
    /// Resolve or reject `fetch()`'s promise (and stop if the signal aborted).
    Fetch {
        /// The promise.
        resolver: v8::Global<v8::PromiseResolver>,
        /// The request's `AbortSignal`.
        signal: u32,
    },
    /// Fire an `XMLHttpRequest`'s events.
    Xhr {
        /// The request object.
        id: u32,
        /// Which of its requests (`open()` and `abort()` start a new count).
        generation: u32,
    },
    /// A script of a service worker that is installed: of which, and the import asked for.
    Service(u64, Option<String>),
}

/// A script request waiting to be sent.
#[derive(Debug)]
pub struct Pending {
    /// The realm that sent it.
    pub realm: usize,
    /// The request.
    pub req: pageon_net::FetchRequest,
    /// It was sent and its answer came: the answer is waiting in the network state.
    pub arrived: bool,
    /// It failed, as one to the same address did just before ([`Shared::failed`]).
    pub again: bool,
    /// The answer.
    pub answer: Option<Result<pageon_net::Fetched, pageon_net::FetchError>>,
    /// The completion.
    pub done: Done,
}

/// Work waiting for an answer on its way ([`pageon_net::Net::fetch_or_wait`]).
#[derive(Debug)]
pub enum Parked {
    /// A `fetch()` or XHR: completed when its answer comes.
    Request(Box<Pending>),
    /// An inserted script or `<link>`: run when its body comes.
    Script(crate::modules::ScriptJob),
}

/// The longest the answer to a request that keeps failing is held back ([`Shared::failed`]).
const MAX_RETRY_MS: u32 = 255;

/// Addresses counted in [`Shared::failures`], at most.
const MAX_FAILURES: usize = 1000;

/// Page-wide state: the virtual clock, the timer queue, the RNG and the errors.
#[derive(Debug, Default)]
pub struct Shared {
    /// Script requests in issue order.
    pub requests: std::collections::VecDeque<Pending>,
    /// Realtime connections (`WebSocket`, `EventSource`) and what documents asked of them.
    pub streams: crate::dom::realtime::Streams,
    /// Messages and answers, in the order they are due; with `timers` the page's one task
    /// queue ([`Shared::next_task`]).
    pub mail: BTreeMap<Due, Mail>,
    /// Too many messages wait, and the page was told once.
    pub mail_full: bool,
    /// How many changes of the history the documents asked for: their order.
    pub history_ops: u64,
    /// The nesting of timers set now: that of the running timer, plus one.
    pub nesting: u8,
    /// The session clipboard, as this page holds it.
    pub clipboard: Option<crate::dom::editing::Clip>,
    /// The page changed the clipboard (copy, cut, `writeText`) since the last action.
    pub clipboard_changed: bool,
    /// The page asked for what it did not copy, and did not get it.
    pub clipboard_kept: bool,
    /// The service workers that run here, and what they are asked.
    pub service: crate::dom::service_workers::Service,
    /// Passkey calls waiting for the environment.
    pub passkey_calls: std::collections::VecDeque<crate::dom::credentials::Waiting>,
    /// Inserted scripts and dynamic imports, run before other tasks.
    pub scripts: std::collections::VecDeque<crate::modules::ScriptJob>,
    /// Work waiting for an answer on its way, by ticket: run again when it comes.
    pub waiting: std::collections::HashMap<u64, Vec<Parked>>,
    /// Inserted external scripts that run in insertion order (`async` false), as (realm,
    /// element): HTML's "list of scripts that will execute in order as soon as possible".
    pub in_order: std::collections::VecDeque<(usize, NodeId)>,
    /// Scripts of `in_order` whose turn has not come, run again when one before them is done.
    pub held: Vec<crate::modules::ScriptJob>,
    /// How often in a row requests to an address (method, URL without its query) failed.
    pub failures: HashMap<String, u32>,
    /// URLs reported as still loading when the page settled (each once).
    pub stragglers: std::collections::HashSet<String>,
    /// Virtual time in ms since the Unix epoch.
    pub now: f64,
    /// Times the running task's scripts read the clock ([`Shared::read_clock`]).
    pub clock_reads: u32,
    /// Requests the running task waited for.
    pub waited: u32,
    /// When the engine started: its frames are counted from here.
    pub origin: f64,
    /// xorshift64* state for `Math.random`.
    pub rng: u64,
    /// Timers by (due in µs, sequence).
    pub timers: BTreeMap<Due, Timer>,
    /// Next sequence number.
    pub seq: u64,
    /// A timer set before the current action is running: timers it sets are not the
    /// action's.
    pub uncaused: bool,
    /// The virtual frame of the last intersection update: observations are made at
    /// most once a frame, as browsers make them when they render.
    pub frame: u64,
    /// Realms whose intersection update waits for the next frame (or for the page to idle).
    pub render_due: std::collections::BTreeSet<usize>,
    /// Next timer id.
    pub next_id: u32,
    /// Next WebMCP tool id (a new one per registration, imperative or declarative).
    pub tool_seq: u64,
    /// Page errors.
    pub errors: Vec<PageError>,
    /// Console messages (level, text): the latest 1,000.
    pub console: Vec<(String, String)>,
    /// Console messages ever recorded (so readers can ask for what is new).
    pub console_total: u64,
    /// Timers cancelled while running (a `clearInterval` from inside its own callback).
    pub cancelled: std::collections::HashSet<u32>,
    /// Protocol binding calls (realm, name, payload), drained by the client.
    pub bindings: Vec<(usize, String, String)>,
    /// The engine's id (distinct for every engine in the process).
    pub engine: u64,
    /// The open `BroadcastChannel`s, in the order they were made.
    pub channels: Vec<crate::dom::broadcast::Channel>,
    /// The Web Locks of the tab.
    pub locks: crate::dom::services::Locks,
    /// Realms that are told of changed cookies, and the change each was last told of.
    pub cookie_watch: Vec<(usize, u64)>,
    /// Workers running in this engine.
    pub workers: usize,
    /// What the page's `blob:` addresses stand for ([`pageon_net::Net::object`] finds them).
    pub objects: HashMap<String, Rc<pageon_net::Object>>,
    /// Revoked ones, until the scripts and workers queued before have read them.
    pub revoked: Vec<Rc<pageon_net::Object>>,
    /// The engine's realms, by index (weak: the engine owns them).
    pub realms: Vec<std::rc::Weak<Realm>>,
    /// Realms made while a script ran (an `about:blank` frame's), with their contexts and
    /// registry keys: the engine adopts them after the task.
    pub adopted: Vec<(v8::Global<v8::Context>, Rc<Realm>, u32)>,
    /// `<iframe>`s a script inserted that get an `about:blank` document: (realm, element).
    pub blank_frames: Vec<(usize, NodeId)>,
    /// The realm each page error happened in (parallel to `errors`, filled as realms run).
    pub error_realms: Vec<usize>,
}

/// Clock reads of one task that leave the clock alone.
const FREE_READS: u32 = 10_000;

/// How far each further read moves the clock (ms; exact in binary).
const READ_STEP: f64 = 1.0 / 128.0;

impl Shared {
    /// The time, for a script that asks. The clock stands still while a task runs, except for
    /// one that keeps reading it: scripts wait for the next tick in a loop (analytics
    /// libraries make ids so). Counted, not timed: a replay reads the same times.
    pub fn read_clock(&mut self) -> f64 {
        self.clock_reads = self.clock_reads.saturating_add(1);
        if self.clock_reads > FREE_READS {
            self.now += READ_STEP;
        }
        self.now
    }

    /// Attributes the errors recorded since the last call to `realm`.
    pub fn tag_errors(&mut self, realm: usize) {
        let n = self.errors.len();
        self.error_realms.resize(n, realm);
    }

    /// The next random number in [0, 1).
    pub fn random(&mut self) -> f64 {
        let mut x = self.rng.max(1);
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng = x;
        let r = x.wrapping_mul(0x2545_F491_4F6C_DD1D);
        (r >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Schedules a timer `delay` ms from now; returns its id.
    pub fn schedule(&mut self, mut t: Timer, delay: f64) -> u32 {
        if t.id == 0 {
            self.next_id += 1;
            t.id = self.next_id;
            t.caused = !self.uncaused;
        }
        let id = t.id;
        let due = self.stamp(delay);
        self.timers.insert(due, t);
        id
    }

    /// The place in the queue of a task due in `delay` ms.
    pub fn stamp(&mut self, delay: f64) -> Due {
        self.seq += 1;
        (((self.now + delay.max(0.0)) * 1000.0) as u64, self.seq)
    }

    /// Whether the page waits for nothing that this work does ([`Service::behind`]).
    pub(crate) fn behind(&self, j: &Parked) -> bool {
        matches!(j, Parked::Request(p) if self.service.behind(p))
    }

    /// Queues a message as a task due now.
    pub fn post(&mut self, m: Mail) {
        let due = self.stamp(0.0);
        self.mail.insert(due, m);
    }

    /// How much later (ms) the answer to `req` comes for the page, when requests to its
    /// address keep failing: 0 for the first, then 1, 3, 7 … up to `MAX_RETRY_MS`. A page
    /// that asks again at each failure would otherwise do so a thousand times in a step.
    pub fn failed(&mut self, req: &pageon_net::FetchRequest, failed: bool) -> f64 {
        let address = format!("{} {}", req.method, &req.url[..url::Position::AfterPath]);
        if !failed {
            self.failures.remove(&address);
            return 0.0;
        }
        if self.failures.len() >= MAX_FAILURES {
            self.failures.clear();
        }
        let before = self.failures.entry(address).or_default();
        let ms = (1_u32 << (*before).min(16)) - 1;
        *before += 1;
        f64::from(ms.min(MAX_RETRY_MS))
    }

    /// How many of `mail` are answers from the network.
    pub fn answers(&self) -> usize {
        self.mail
            .values()
            .filter(|m| matches!(m, Mail::Answer(_)))
            .count()
    }

    /// The next task of one realm, and whether it is in `mail`.
    pub fn next_task_of(&self, realm: usize) -> Option<(Due, bool)> {
        let of = |m: &Mail| match m {
            Mail::Worker(crate::dom::workers::Mail::ToWorker { realm: r, .. })
            | Mail::Port { realm: r, .. }
            | Mail::Cast { realm: r, .. }
            | Mail::Idb { realm: r, .. }
            | Mail::News { realm: r, .. } => *r == realm,
            Mail::Answer(p) => p.realm == realm,
            Mail::Worker(_) | Mail::Frame(_) => false,
        };
        let mail = self.mail.iter().find(|(_, m)| of(m));
        let timer = self.timers.iter().find(|(_, t)| t.realm == realm);
        let (mail, timer) = (
            mail.map(|(k, _)| (*k, true)),
            timer.map(|(k, _)| (*k, false)),
        );
        mail.into_iter().chain(timer).min()
    }

    /// The next task, and whether it is in `mail`. An idle callback lets the other tasks due
    /// by then go first.
    pub fn next_task(&self) -> Option<(Due, bool)> {
        let mail = self.mail.keys().next().copied();
        let mut timer = self.timers.first_key_value().map(|(k, _)| *k);
        if let Some(first) = timer
            && self.timers.get(&first).is_some_and(|t| t.idle)
        {
            let by = first.0.max((self.now * 1000.0) as u64);
            if mail.is_some_and(|m| m.0 <= by) {
                timer = None;
            } else if let Some((k, _)) = self.timers.range(..=(by, u64::MAX)).find(|(_, t)| !t.idle)
            {
                timer = Some(*k);
            }
        }
        match (timer, mail) {
            (Some(t), Some(m)) if t < m => Some((t, false)),
            (_, Some(m)) => Some((m, true)),
            (Some(t), None) => Some((t, false)),
            (None, None) => None,
        }
    }

    /// The frame of the page's clock that holds `time`, counted from 1. Animation frames run as
    /// a frame starts, after the rendering update that waited for it. A task is due at a whole
    /// microsecond, so one for the start of a frame may be told a little earlier.
    pub fn frame_at(&self, time: f64) -> u64 {
        ((time - self.origin + 0.001) / FRAME_MS) as u64 + 1
    }

    /// When a frame starts.
    pub fn frame_start(&self, frame: u64) -> f64 {
        self.origin + (frame - 1) as f64 * FRAME_MS
    }

    /// Whether the next task is due.
    pub fn task_due(&self) -> bool {
        self.next_task()
            .is_some_and(|(k, _)| k.0 as f64 / 1000.0 <= self.now)
    }

    /// Moves the clock on by the least it moves: a message task takes time too, so a page
    /// that posts to itself without end still reaches its timers. Counted, not timed.
    pub fn tick(&mut self) {
        self.now += READ_STEP;
    }

    /// Cancels a timer.
    pub fn cancel(&mut self, id: u32) {
        self.timers.retain(|_, t| t.id != id);
        self.cancelled.insert(id);
    }

    /// Records a page error.
    pub fn error(
        &mut self,
        kind: PageErrorKind,
        message: impl Into<String>,
        source: impl Into<String>,
    ) {
        self.push_error(PageError {
            kind,
            inline_node: None,
            message: message.into(),
            source: source.into(),
            line: 0,
            column: 0,
        });
    }

    /// Records a page error; those past the thousandth are dropped.
    pub fn push_error(&mut self, error: PageError) {
        if self.errors.len() < 1000 {
            self.errors.push(error);
        }
    }
}

/// A document's realm.
pub struct Realm {
    /// Index of this realm in the engine.
    pub id: usize,
    /// The document.
    pub dom: Rc<RefCell<Dom>>,
    /// Script-side state.
    pub st: RefCell<State>,
    /// Interface templates (shared by every realm of the engine).
    pub templates: Rc<Vec<v8::Global<v8::FunctionTemplate>>>,
    /// Page-wide clock, timers and errors.
    pub shared: Rc<RefCell<Shared>>,
    /// The time origin (`performance.timeOrigin`): the navigation to the document began.
    pub origin: std::cell::Cell<f64>,
    /// How long the document took to arrive (ms).
    pub arrival: std::cell::Cell<f64>,
    /// The realm's contexts by world: the main world first, then isolated worlds by name.
    pub worlds: RefCell<Vec<World>>,
    /// A dedicated worker's global, linked to its `Worker` in the realm that created it.
    pub worker: Option<crate::dom::workers::Link>,
    /// What asked for styles and layouts, and what it got (a diagnostic).
    pub causes: RefCell<Vec<(&'static str, LayoutCause)>>,
    /// The entry of `causes` counted last.
    pub last_cause: std::cell::Cell<usize>,
}

/// One context of a realm.
pub struct World {
    /// The world's name (empty for the main world).
    pub name: String,
    /// The context.
    pub context: v8::Global<v8::Context>,
    /// The engine's index for the context (the realm id for the main world).
    pub index: usize,
}

impl std::fmt::Debug for Realm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Realm")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// A realm's styles computed on the document itself.
pub struct Styles {
    pub(crate) styler: pageon_style::Styler,
    viewport: Viewport,
    /// The author sheets in cascade order with their hashes, and how many loaded sheets they
    /// were built with.
    sheets: Vec<(u64, String, String)>,
    loaded: usize,
    /// What changed since the last layout (a new styler: unknown).
    damage: pageon_layout::Damage,
}

impl std::fmt::Debug for Styles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Styles").finish_non_exhaustive()
    }
}

impl Realm {
    /// The computed value of `property` (not a used value: see [`Layout::needs_boxes`])
    /// from styles computed on the document itself, brought up to date from its change log.
    pub fn computed(&self, id: NodeId, property: &str) -> Option<String> {
        let worked = self.current_styles()?;
        self.note(|c| {
            c.asks += 1;
            c.hits += u32::from(!worked);
        });
        let dom = self.dom.borrow();
        let st = self.st.borrow();
        st.styler.as_ref()?.styler.value(&dom, id, property)
    }

    /// What the pointer would show of `ids` ([`pageon_style::Styler::revealed`]).
    pub fn revealed(&self, ids: &[NodeId]) -> Vec<pageon_style::Revealed> {
        self.with_styles(|dom, styler| styler.revealed(dom, ids))
            .unwrap_or_default()
    }

    /// Reads the document with its current styles; `None` when it has none.
    pub(crate) fn with_styles<R>(
        &self,
        read: impl FnOnce(&pageon_dom::Dom, &pageon_style::Styler) -> R,
    ) -> Option<R> {
        self.current_styles()?;
        let dom = self.dom.borrow();
        let st = self.st.borrow();
        Some(read(&dom, &st.styler.as_ref()?.styler))
    }

    /// [`Self::computed`] of an element's `::before` or `::after`.
    pub fn computed_pseudo(
        &self,
        id: NodeId,
        pseudo: pageon_style::Pseudo,
        property: &str,
    ) -> Option<String> {
        self.current_styles()?;
        let dom = self.dom.borrow();
        let st = self.st.borrow();
        let styler = &st.styler.as_ref()?.styler;
        styler.pseudo_value(&dom, id, pseudo, property)
    }

    /// Counts for the current [`cause`].
    fn note(&self, f: impl FnOnce(&mut LayoutCause)) {
        let name = CAUSE.get();
        let mut causes = self.causes.borrow_mut();
        // Asks come in runs of one cause (an observer's targets): the last entry first.
        let last = self.last_cause.get();
        let at = if causes
            .get(last)
            .is_some_and(|(n, _)| std::ptr::eq(*n, name))
        {
            last
        } else {
            causes
                .iter()
                .position(|(n, _)| *n == name)
                .unwrap_or_else(|| {
                    causes.push((name, LayoutCause::default()));
                    causes.len() - 1
                })
        };
        self.last_cause.set(at);
        f(&mut causes[at].1);
    }

    /// Brings the styles computed on the document up to date with its changes (made on first
    /// use). Whether anything was restyled; `None` when the document has no styles (while it
    /// is borrowed for a change).
    pub(crate) fn sync_styles(&self) -> Option<bool> {
        let mut dom = self.dom.try_borrow_mut().ok()?;
        let changes = dom.take_style_changes();
        let mut st = self.st.borrow_mut();
        let st = &mut *st;
        let sheets_may_differ = changes.iter().any(|c| {
            matches!(
                c,
                pageon_dom::StyleChange::Sheets | pageon_dom::StyleChange::All
            )
        });
        let fresh = st.styler.as_ref().is_none_or(|s| s.viewport != st.viewport);
        if fresh {
            st.styler = Some(Styles {
                styler: pageon_style::Styler::with_metrics(
                    st.viewport.width as f32,
                    st.viewport.height as f32,
                    &st.url,
                    pageon_layout::font_metrics(),
                ),
                viewport: st.viewport,
                sheets: Vec::new(),
                loaded: usize::MAX,
                damage: pageon_layout::Damage::default(),
            });
        }
        let defined = st.custom.defined();
        let styles = st.styler.as_mut()?;
        if fresh || sheets_may_differ || styles.loaded != st.stylesheets.len() {
            styles.sheets = pageon_layout::author_sheets(&dom, &st.stylesheets, &st.url);
            styles.loaded = st.stylesheets.len();
        }
        let texts: Vec<(u64, &str, &str)> = styles
            .sheets
            .iter()
            .map(|(h, t, m)| (*h, t.as_str(), m.as_str()))
            .collect();
        let resheeted = styles.styler.set_sheets(&texts);
        // A styler made now restyles everything; the log before it is not needed.
        let changes = if fresh {
            vec![pageon_dom::StyleChange::All]
        } else {
            changes
        };
        let linked: Vec<(NodeId, &str)> =
            st.stylesheets.iter().map(|s| (s.link, s.css())).collect();
        styles.damage.record(&dom, &changes);
        let restyled = styles.styler.sync(
            &dom,
            &changes,
            pageon_style::Page {
                top_layer: &st.modals,
                defined: &defined,
                linked: &linked,
            },
        );
        styles.damage.record_restyle(&restyled.changed);
        st.animations.started.extend(restyled.started);
        st.reshaped += u64::from(restyled.changed.iter().any(|c| c.layout));
        let imports = dom.take_imports();
        if !imports.is_empty() {
            self.load_imports(imports);
        }
        let worked = restyled.full.is_some() || !changes.is_empty();
        if worked {
            self.note(|c| {
                match restyled.full {
                    Some(pageon_style::Full::New) => c.full[0] += 1,
                    Some(pageon_style::Full::TopLayer) => c.full[2] += 1,
                    Some(pageon_style::Full::Log) if fresh => c.full[0] += 1,
                    Some(pageon_style::Full::Log) => c.full[3] += 1,
                    None if resheeted => c.full[1] += 1,
                    None => c.restyles += 1,
                }
                c.styled += restyled.styled as u64;
            });
        }
        Some(worked)
    }

    /// Queues the loads of sheets named by `@import`.
    pub(crate) fn load_imports(&self, urls: Vec<String>) {
        self.shared
            .borrow_mut()
            .scripts
            .extend(
                urls.into_iter()
                    .map(|url| crate::modules::ScriptJob::Sheet {
                        realm: self.id,
                        url,
                    }),
            );
    }

    /// [`Self::sync_styles`], and a layout when rules ask for the size of containers that may
    /// have changed.
    fn current_styles(&self) -> Option<bool> {
        crate::dom::sheets::flush(self);
        let worked = self.sync_styles()?;
        if self.containers_unsettled() {
            self.laid_out();
        }
        Some(worked)
    }

    fn containers_unsettled(&self) -> bool {
        self.st
            .borrow()
            .styler
            .as_ref()
            .is_some_and(|s| s.styler.asks_containers() && !s.damage.is_empty())
    }

    /// Restyles the content of query containers `l` gave another size; whether there were any.
    fn resize_containers(&self, l: &Layout) -> bool {
        let dom = self.dom.borrow();
        let mut st = self.st.borrow_mut();
        let st = &mut *st;
        let Some(s) = st.styler.as_mut().filter(|s| s.styler.asks_containers()) else {
            return false;
        };
        let Some(r) = s.styler.resize_containers(&dom, |id| l.container_size(id)) else {
            return false;
        };
        s.damage.record_restyle(&r.changed);
        st.animations.started.extend(r.started);
        st.reshaped += u64::from(r.changed.iter().any(|c| c.layout));
        self.note(|c| {
            c.restyles += 1;
            c.styled += r.styled as u64;
        });
        true
    }

    /// The current layout of the document (rebuilt after mutations).
    pub fn layout(&self) -> Rc<Layout> {
        self.first_fit();
        self.laid_out()
    }

    /// The current layout for `snapshot`, a copy of the document, at `viewport`; `None` when the
    /// document changed since or is laid out at another size.
    pub fn layout_of(&self, snapshot: &Dom, viewport: Viewport) -> Option<Rc<Layout>> {
        if self.dom.try_borrow().ok()?.changes() != snapshot.changes()
            || self.st.try_borrow().ok()?.viewport != viewport
        {
            return None;
        }
        let _cause = cause("view");
        Some(self.laid_out())
    }

    /// Nothing is laid out before a frame's window has its size.
    fn first_fit(&self) {
        let unknown = {
            let st = self.st.borrow();
            st.window_seen.is_none() && st.frame.as_ref().is_some_and(|(_, own)| *own != 0)
        };
        if unknown {
            self.fit_window();
        }
    }

    fn laid_out(&self) -> Rc<Layout> {
        crate::dom::sheets::flush(self);
        let st = self.st.borrow();
        let key = (st.mutations, st.scroll.generation);
        let (vx, vy) = st.scroll.viewport;
        if let Some((k, l)) = &st.layout
            && *k == key
        {
            let l = l.clone();
            l.set_viewport_scroll(vx as f32, vy as f32);
            self.note(|c| {
                c.asks += 1;
                c.hits += 1;
            });
            return l;
        }
        // Styles first (they take the document's change log), then the layout with them.
        drop(st);
        let native = self.sync_styles().is_some();
        let mut l = self.lay_out(native, key);
        if native {
            for _ in 0..pageon_layout::CONTAINER_ROUNDS {
                if !self.resize_containers(&l) {
                    break;
                }
                drop(l);
                l = self.lay_out(true, key);
            }
        }
        l
    }

    /// The layout of the styles as they are.
    fn lay_out(&self, native: bool, key: (u64, u64)) -> Rc<Layout> {
        let mut st = self.st.borrow_mut();
        let (vx, vy) = st.scroll.viewport;
        // Nothing a layout reads changed (an attribute no selector or layout reads, a node
        // outside the rendered tree): the last layout stands.
        let unchanged = st.styler.as_ref().is_some_and(|s| s.damage.is_empty());
        if native
            && unchanged
            && let Some((k, l)) = &mut st.layout
            && k.1 == key.1
        {
            k.0 = key.0;
            let l = l.clone();
            drop(st);
            l.set_viewport_scroll(vx as f32, vy as f32);
            self.note(|c| {
                c.asks += 1;
                c.kept += 1;
            });
            return l;
        }
        self.note(|c| {
            c.asks += 1;
            c.layouts += 1;
        });
        let dom = self.dom.borrow();
        st.scroll.elements.retain(|&id, _| dom.get(id).is_some());
        let offsets: Vec<(NodeId, f64, f64)> = st
            .scroll
            .elements
            .iter()
            .map(|(&id, &(x, y))| (id, x, y))
            .collect();
        st.layouts = st.layouts.saturating_add(1);
        // The last layout, when nothing else holds it, is laid out again: its stylesheets stay
        // parsed (pages that change and measure themselves lay out many times).
        let prev = st.layout.take().and_then(|(_, l)| Rc::try_unwrap(l).ok());
        let defined = st.custom.defined();
        let st = &mut *st;
        let opts = pageon_layout::LayoutOptions {
            modals: &st.modals,
            defined: &defined,
            scroll: &offsets,
            styles: if native {
                st.styler.as_ref().map(|s| &s.styler)
            } else {
                None
            },
            damage: if native {
                st.styler.as_ref().map(|s| &s.damage)
            } else {
                None
            },
            ..pageon_layout::LayoutOptions::default()
        };
        let l = Rc::new(Layout::again(
            &dom,
            st.viewport,
            &st.stylesheets,
            Some(&st.url),
            &opts,
            prev,
        ));
        // Content can shrink: positions are clamped to what the new layout allows.
        let (x, y) = l.set_viewport_scroll(vx as f32, vy as f32);
        st.scroll.viewport = (f64::from(x), f64::from(y));
        for (id, _, _) in &offsets {
            let (x, y) = l.scroll_of(*id);
            st.scroll.elements.insert(*id, (f64::from(x), f64::from(y)));
        }
        if native && let Some(s) = st.styler.as_mut() {
            s.damage.reset();
        }
        st.layout = Some((key, l.clone()));
        l
    }
}

/// Most dialogs, popups (and, in the tab, downloads) one action reports: the rest are
/// answered as usual and counted.
pub const MAX_PER_ACTION: usize = 20;

impl State {
    /// Records a dialog (kept up to [`MAX_PER_ACTION`], then counted).
    pub fn push_dialog(&mut self, d: Dialog) {
        if self.dialogs.len() < MAX_PER_ACTION {
            self.dialogs.push(d);
        } else {
            self.dialogs_more += 1;
        }
    }

    /// A sandboxed document without `allow-scripts`: none of its own scripts, inline handlers
    /// or `javascript:` URLs run.
    pub fn scripting_disabled(&self) -> bool {
        self.client.sandbox.is_some_and(|s| !s.scripts)
    }

    /// Records a popup URL (kept up to [`MAX_PER_ACTION`], then counted).
    pub fn push_popup(&mut self, url: String) {
        if self.popups.len() < MAX_PER_ACTION {
            self.popups.push(url);
        } else {
            self.popups_more += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Shared;

    #[test]
    fn failures_in_a_row_come_later_each_time() {
        let req = |url: &str| {
            let url = url::Url::parse(url).unwrap_or_else(|e| panic!("{e}"));
            pageon_net::FetchRequest::navigate(url)
        };
        let mut s = Shared::default();
        let later: Vec<f64> = (0..11)
            .map(|i| s.failed(&req(&format!("https://a.test/list?try={i}")), true))
            .collect();
        let want = [0, 1, 3, 7, 15, 31, 63, 127, 255, 255, 255].map(f64::from);
        assert_eq!(later, want);
        assert_eq!(s.failed(&req("https://a.test/other"), true), 0.0);
        // It works again: the next failure is a first one.
        assert_eq!(s.failed(&req("https://a.test/list"), false), 0.0);
        assert_eq!(s.failed(&req("https://a.test/list"), true), 0.0);
        for i in 0..5000 {
            s.failed(&req(&format!("https://a.test/{i}")), true);
        }
        assert!(s.failures.len() <= super::MAX_FAILURES);
    }
}
