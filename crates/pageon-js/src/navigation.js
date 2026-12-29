// The Navigation API (https://html.spec.whatwg.org/multipage/nav-history-apis.html#navigation-api):
// its classes, and the course of a navigation that a page takes over. The host
// (`dom/navigation.rs`) keeps the entries and moves the document. Evaluated on first use.
((host) => {
  const made = Symbol();
  const {
    AbortController, AbortSignal, DOMException, Element, ErrorEvent, Event, EventTarget, FormData,
    Map, Object, Promise, String, TypeError, document,
  } = globalThis;
  const inner = new WeakMap();
  const guard = (k) => { if (k !== made) throw new TypeError('Illegal constructor'); };
  const own = (o) => {
    const v = o == null ? undefined : inner.get(o);
    if (v === undefined) throw new TypeError('Illegal invocation');
    return v;
  };
  // As WebIDL has them: enumerable members, and the class's name as its tag.
  const finish = (c) => {
    for (const n of Object.getOwnPropertyNames(c.prototype)) {
      if (n !== 'constructor') Object.defineProperty(c.prototype, n, { enumerable: true });
    }
    Object.defineProperty(c.prototype, Symbol.toStringTag, { value: c.name, configurable: true });
    return c;
  };
  // `onnavigate` and the like: a listener whose place is where it is first set.
  const handlers = (c, types) => {
    for (const type of types) {
      Object.defineProperty(c.prototype, `on${type}`, {
        get() { return own(this).on?.[type]?.f ?? null; },
        set(f) {
          const on = (own(this).on ??= {});
          f = typeof f === 'function' || (typeof f === 'object' && f) ? f : null;
          if (on[type]) { on[type].f = f; return; }
          if (!f) return;
          on[type] = { f };
          this.addEventListener(type, (e) => {
            const g = on[type].f;
            if (typeof g === 'function' && g.call(this, e) === false) e.preventDefault();
          });
        },
        enumerable: true,
        configurable: true,
      });
    }
  };
  const need = (n, args, what) => {
    if (args.length < n) throw new TypeError(`Failed to execute ${what}: ${n} argument${n > 1 ? 's' : ''} required, but only ${args.length} present.`);
  };
  const dict = (v) => {
    if (v == null) return {};
    if (typeof v !== 'object' && typeof v !== 'function') throw new TypeError('The options are not an object.');
    return v;
  };
  const word = (v, words, otherwise) => {
    if (v === undefined) return otherwise;
    v = String(v);
    if (!words.includes(v)) throw new TypeError(`The provided value '${v}' is not one of ${words.join(', ')}.`);
    return v;
  };
  const callback = (v) => {
    if (v !== undefined && typeof v !== 'function') throw new TypeError('The handler is not a function.');
    return v;
  };
  const fail = (name, text) => new DOMException(text, name);
  const promised = () => {
    const p = Promise.withResolvers();
    p.promise.catch(() => {});
    return p;
  };
  // Once all have resolved, at the next microtask, or one has not.
  const settle = (list, well, badly) => {
    let left = list.length;
    let over = false;
    for (const p of list) {
      p.then(() => { if (!--left && !over) well(); }, (e) => {
        if (!over) { over = true; badly(e); }
      });
    }
  };
  const called = (f, ...args) => {
    try { return Promise.resolve(f.call(undefined, ...args)); } catch (e) { return Promise.reject(e); }
  };
  const leaving = () => fail('InvalidStateError', 'The document is not fully active, or it is being left.');
  const aborted = () => fail('AbortError', 'The navigation was aborted.');
  const KINDS = ['push', 'replace', 'reload', 'traverse'];

  // ----- Entries -----
  // Those the page may know, in order, and which is current (-1: none).
  let entries = [];
  let at = -1;
  const known = new Map();
  const entryOf = ([id, name, url, same], index) => {
    let e = known.get(id);
    if (!e) {
      e = new NavigationHistoryEntry(made, { id, key: name });
      known.set(id, e);
    }
    Object.assign(inner.get(e), { url, same, index });
    return e;
  };
  // Reads them again; returns those that are gone.
  const read = () => {
    const [index, ...all] = host.entries();
    entries = all.map(entryOf);
    at = entries.length ? index : -1;
    const gone = [];
    for (const [id, e] of known) {
      if (!entries.includes(e)) {
        known.delete(id);
        inner.get(e).index = -1;
        gone.push(e);
      }
    }
    return gone;
  };
  const current = () => entries[at] ?? null;

  class NavigationHistoryEntry extends EventTarget {
    constructor(k, s) {
      guard(k);
      super();
      Object.setPrototypeOf(this, new.target.prototype);
      inner.set(this, s);
    }
    get url() { const s = own(this); return host.active() ? s.url : ''; }
    get key() { const s = own(this); return host.active() ? s.key : ''; }
    get id() { const s = own(this); return host.active() ? s.id : ''; }
    get index() { const s = own(this); return host.active() ? s.index : -1; }
    get sameDocument() { const s = own(this); return host.active() && s.same; }
    getState() { const s = own(this); return host.active() ? host.state(s.id) : undefined; }
  }

  class NavigationDestination {
    constructor(k, s) { guard(k); inner.set(this, s); }
    get url() { return own(this).url; }
    get key() { return own(this).entry?.key ?? ''; }
    get id() { return own(this).entry?.id ?? ''; }
    get index() { return own(this).entry?.index ?? -1; }
    get sameDocument() { return own(this).same; }
    getState() {
      const s = own(this);
      return s.entry ? s.entry.getState() : host.clone(s.state);
    }
  }

  class NavigationTransition {
    constructor(k, s) { guard(k); inner.set(this, s); }
    get navigationType() { return own(this).kind; }
    get from() { return own(this).from; }
    get to() { return own(this).to; }
    get committed() { return own(this).committed.promise; }
    get finished() { return own(this).finished.promise; }
  }

  class NavigationActivation {
    constructor(k, s) { guard(k); inner.set(this, s); }
    get from() { return own(this).from; }
    get entry() { return own(this).entry; }
    get navigationType() { return own(this).kind; }
  }

  // ----- Events -----
  class NavigateEvent extends Event {
    constructor(type, init) {
      need(2, arguments, "'NavigateEvent'");
      const o = dict(init);
      if (!(o.destination instanceof NavigationDestination)) throw new TypeError("Failed to construct 'NavigateEvent': 'destination' is not of type 'NavigationDestination'.");
      if (!(o.signal instanceof AbortSignal)) throw new TypeError("Failed to construct 'NavigateEvent': 'signal' is not of type 'AbortSignal'.");
      if (o.formData != null && !(o.formData instanceof FormData)) throw new TypeError("Failed to construct 'NavigateEvent': 'formData' is not of type 'FormData'.");
      if (o.sourceElement != null && !(o.sourceElement instanceof Element)) throw new TypeError("Failed to construct 'NavigateEvent': 'sourceElement' is not of type 'Element'.");
      const kind = word(o.navigationType, KINDS, 'push');
      super(type, o);
      Object.setPrototypeOf(this, new.target.prototype);
      inner.set(this, {
        kind,
        destination: o.destination,
        signal: o.signal,
        canIntercept: !!o.canIntercept,
        userInitiated: !!o.userInitiated,
        hashChange: !!o.hashChange,
        formData: o.formData ?? null,
        download: o.downloadRequest == null ? null : String(o.downloadRequest),
        info: o.info,
        source: o.sourceElement ?? null,
        visual: !!o.hasUAVisualTransition,
      });
    }
    get navigationType() { return own(this).kind; }
    get destination() { return own(this).destination; }
    get canIntercept() { return own(this).canIntercept; }
    get userInitiated() { return own(this).userInitiated; }
    get hashChange() { return own(this).hashChange; }
    get signal() { return own(this).signal; }
    get formData() { return own(this).formData; }
    get downloadRequest() { return own(this).download; }
    get info() { return own(this).info; }
    get hasUAVisualTransition() { return own(this).visual; }
    get sourceElement() { return own(this).source; }
    intercept(options) {
      const s = own(this);
      const o = dict(options);
      const focus = word(o.focusReset, ['after-transition', 'manual']);
      const handler = callback(o.handler);
      const precommit = callback(o.precommitHandler);
      const scroll = word(o.scroll, ['after-transition', 'manual']);
      shared(s);
      if (!s.canIntercept) throw fail('SecurityError', 'This navigation cannot be intercepted.');
      if (!s.dispatching) throw fail('InvalidStateError', 'The event is not being dispatched.');
      if (precommit && !this.cancelable) throw fail('InvalidStateError', 'A navigation that cannot be cancelled has no precommit handler.');
      if (precommit) s.precommit.push(precommit);
      s.phase ||= 'intercepted';
      if (handler) s.handlers.push(handler);
      if (focus) s.focus = focus;
      if (scroll) s.scroll = scroll;
    }
    scroll() {
      const s = own(this);
      shared(s);
      if (s.phase !== 'committed') throw fail('InvalidStateError', 'The navigation is not committed, or it scrolled before.');
      scroll(s);
    }
  }
  // What intercept() and scroll() ask of an event first.
  const shared = (s) => {
    if (!host.active()) throw fail('InvalidStateError', 'The document is not fully active.');
    if (!s.event) throw fail('SecurityError', 'The browser did not make this event.');
    if (s.event.defaultPrevented) throw fail('InvalidStateError', 'The event was cancelled.');
  };

  class NavigationCurrentEntryChangeEvent extends Event {
    constructor(type, init) {
      need(2, arguments, "'NavigationCurrentEntryChangeEvent'");
      const o = dict(init);
      if (!(o.from instanceof NavigationHistoryEntry)) throw new TypeError("Failed to construct 'NavigationCurrentEntryChangeEvent': 'from' is not of type 'NavigationHistoryEntry'.");
      const kind = o.navigationType === null ? null : word(o.navigationType, KINDS, null);
      super(type, o);
      Object.setPrototypeOf(this, new.target.prototype);
      inner.set(this, { from: o.from, kind });
    }
    get navigationType() { return own(this).kind; }
    get from() { return own(this).from; }
  }

  class NavigationPrecommitController {
    constructor(k, s) { guard(k); inner.set(this, s); }
    redirect(url, options) {
      const s = own(this);
      need(1, arguments, "'redirect' on 'NavigationPrecommitController'");
      const o = dict(options);
      const history = word(o.history, ['auto', 'push', 'replace'], 'auto');
      shared(s);
      if (s.phase !== 'intercepted') throw fail('InvalidStateError', 'The navigation is committed.');
      if (s.kind !== 'push' && s.kind !== 'replace') throw fail('InvalidStateError', 'Only a new navigation can be redirected.');
      const to = host.resolve(String(url).toWellFormed());
      if (to === null) throw fail('SyntaxError', `'${url}' is not a valid URL.`);
      if (!host.rewritable(to)) throw fail('SecurityError', `The document cannot have the URL '${to}'.`);
      if (history !== 'auto') s.kind = inner.get(s.transition).kind = history;
      const d = inner.get(s.destination);
      // Only a call of `navigation.navigate()` gives an entry a state.
      if (o.state !== undefined && s.tracker) d.state = host.clone(o.state);
      if (o.info !== undefined) s.info = o.info;
      d.url = to;
    }
    addHandler(handler) {
      const s = own(this);
      need(1, arguments, "'addHandler' on 'NavigationPrecommitController'");
      if (typeof handler !== 'function') throw new TypeError('The handler is not a function.');
      shared(s);
      if (s.phase !== 'intercepted') throw fail('InvalidStateError', 'The navigation is committed.');
      s.handlers.push(handler);
    }
  }

  // ----- The course of a navigation -----
  // What a method call waits for: its promises, `info` and the entry it got to.
  let upcoming = null;
  const moves = new Map();
  let ongoing = null;
  let transition = null;

  const track = (info, state) => ({ info, state, entry: null, committed: promised(), finished: promised() });
  const result = (t) => ({ committed: t.committed.promise, finished: t.finished.promise });
  const refused = (e) => {
    const t = { committed: Promise.reject(e), finished: Promise.reject(e) };
    t.finished.catch(() => {});
    return t;
  };

  const abort = (s, reason) => {
    if (ongoing === s) ongoing = null;
    if (s.dispatching) s.event.preventDefault();
    s.waits = false;
    s.watch?.abort();
    s.controller.abort(reason);
    settled(s, false);
    const [message, filename, lineno, colno] = host.where(reason);
    host.fire(navigation, new ErrorEvent('navigateerror', { error: reason, message, filename, lineno, colno }));
    s.tracker?.committed.reject(reason);
    s.tracker?.finished.reject(reason);
    if (s.transition) {
      const t = inner.get(s.transition);
      if (transition === s.transition) transition = null;
      t.committed.reject(reason);
      t.finished.reject(reason);
    }
  };

  // The handlers are done: focus and scrolling follow, unless the page sees to them.
  const settled = (s, well) => {
    if (s.phase !== 'committed' && s.phase !== 'scrolled') return;
    if (s.focus !== 'manual' && !s.moved) {
      const next = document.querySelector('[autofocus]:not(:disabled)');
      document.activeElement?.blur?.();
      next?.focus();
    }
    if (well && s.scroll !== 'manual' && s.phase === 'committed' && (s.kind !== 'traverse' || host.at() === s.scrolled)) scroll(s);
    s.phase = 'finished';
  };
  const scroll = (s) => {
    s.phase = 'scrolled';
    host.scroll(s.kind === 'traverse' ? null : s.destination.url);
  };

  const run = (s) => {
    const all = s.handlers.map((h) => called(h));
    settle(all.length ? all : [Promise.resolve()], () => {
      if (s.controller.signal.aborted) return;
      if (ongoing === s) ongoing = null;
      s.watch?.abort();
      settled(s, true);
      host.fire(navigation, new Event('navigatesuccess'));
      s.tracker?.finished.resolve(s.tracker.entry);
      if (s.transition) {
        if (transition === s.transition) transition = null;
        inner.get(s.transition).finished.resolve();
      }
    }, (e) => { if (!s.controller.signal.aborted) abort(s, e); });
  };

  const commit = (s) => {
    s.waits = true;
    if (s.kind === 'traverse') {
      const to = s.destination.index;
      if (to < 0) abort(s, aborted()); else host.go(s.destination.id, true);
    } else if (s.kind === 'reload') {
      if (s.tracker?.state !== undefined) host.setState(s.tracker.state);
      told.moved('reload');
    } else {
      host.commit(s.destination.url, s.kind === 'replace', inner.get(s.destination).state);
    }
  };

  // The document is where the navigation leads.
  const arrived = (s) => {
    s.waits = false;
    if (s.phase === 'intercepted') {
      s.phase = 'committed';
      s.scrolled = host.at();
      s.watch = new AbortController();
      document.addEventListener('focusin', () => { s.moved = true; }, { capture: true, signal: s.watch.signal });
    }
    if (s.tracker) {
      s.tracker.entry = current();
      s.tracker.committed.resolve(current());
    }
    if (s.transition) inner.get(s.transition).committed.resolve();
  };

  // Entries are gone, and so is what goes to them.
  const dispose = (gone) => {
    for (const e of gone) {
      const { key } = inner.get(e);
      const t = moves.get(key);
      if (t && !entries.some((x) => inner.get(x).key === key)) {
        moves.delete(key);
        t.committed.reject(aborted());
        t.finished.reject(aborted());
      }
      host.fire(e, new Event('dispose'));
    }
  };

  const told = {
    // Fires `navigate`; whether the host goes on with it.
    ask(kind, url, same, hashChange, id, cancelable, userInitiated, source, formData, download) {
      const entry = id === null ? null : known.get(id) ?? null;
      let tracker = null;
      if (kind === 'traverse') {
        tracker = moves.get(entry?.key) ?? null;
        moves.delete(entry?.key);
      } else {
        tracker = upcoming;
        upcoming = null;
      }
      if (!entries.length) return true;
      while (ongoing) abort(ongoing, aborted());
      const controller = new AbortController();
      const destination = new NavigationDestination(made, {
        url,
        same,
        entry,
        // A reload and a move to a fragment keep the state, unless a call gives another.
        state: tracker && (kind !== 'reload' || tracker.state !== undefined)
          ? tracker.state
          : (kind === 'reload' || hashChange ? current()?.getState() : undefined),
      });
      const event = new NavigateEvent('navigate', {
        cancelable,
        navigationType: kind,
        destination,
        canIntercept: host.rewritable(url) && (same || kind !== 'traverse'),
        userInitiated,
        hashChange,
        signal: controller.signal,
        formData,
        downloadRequest: download,
        info: tracker?.info,
        sourceElement: source,
      });
      const s = inner.get(event);
      Object.assign(s, { event, controller, tracker, handlers: [], precommit: [], phase: '', dispatching: true });
      ongoing = s;
      const kept = host.fire(navigation, event);
      s.dispatching = false;
      if (controller.signal.aborted) return false;
      if (!kept) { abort(s, aborted()); return false; }
      if (s.phase) {
        s.transition = transition = new NavigationTransition(made, {
          kind, from: current(), to: destination, committed: promised(), finished: promised(),
        });
        if (s.precommit.length) {
          const control = new NavigationPrecommitController(made, s);
          settle(s.precommit.map((h) => called(h, control)), () => { if (!controller.signal.aborted) commit(s); },
            (e) => { if (!controller.signal.aborted) abort(s, e); });
          return false;
        }
        if (kind !== 'traverse') {
          commit(s);
          return false;
        }
      }
      // The host tells when the document is there.
      s.waits = same;
      return true;
    },
    moved(kind) {
      const before = current();
      const gone = read();
      const s = ongoing?.waits ? ongoing : null;
      if (s) arrived(s);
      if (before) host.fire(navigation, new NavigationCurrentEntryChangeEvent('currententrychange', { navigationType: kind, from: before }));
      dispose(gone);
      if (s && !s.controller.signal.aborted) run(s);
    },
    // Another document of the tab moved.
    cut() { dispose(read()); },
    // Whether an interception scrolls once it is over.
    scrolls() { return ongoing?.kind === 'traverse' && ongoing.phase === 'committed'; },
    stop() { if (ongoing) abort(ongoing, aborted()); },
    // The tab does not go to the entry `id`; without one, the window is gone.
    refuse(id) {
      const { key } = id === null ? {} : inner.get(known.get(id)) ?? {};
      const why = id === null ? aborted() : fail('SecurityError', 'A sandboxed frame may not move the tab.');
      if (id === null) this.stop();
      for (const [k, t] of [...moves]) {
        if (id !== null && k !== key) continue;
        moves.delete(k);
        t.committed.reject(why);
        t.finished.reject(why);
      }
    },
  };

  // ----- navigation -----
  class Navigation extends EventTarget {
    constructor(k) {
      guard(k);
      super();
      Object.setPrototypeOf(this, new.target.prototype);
      inner.set(this, {});
    }
    entries() { own(this); return host.active() ? [...entries] : []; }
    get currentEntry() { own(this); return host.active() ? current() : null; }
    updateCurrentEntry(options) {
      own(this);
      need(1, arguments, "'updateCurrentEntry' on 'Navigation'");
      const o = dict(options);
      if (o.state === undefined) throw new TypeError("Failed to execute 'updateCurrentEntry' on 'Navigation': 'state' is missing.");
      const entry = this.currentEntry;
      if (!entry) throw fail('InvalidStateError', 'There is no current entry.');
      host.setState(o.state);
      host.fire(this, new NavigationCurrentEntryChangeEvent('currententrychange', { from: entry }));
    }
    get transition() { own(this); return transition; }
    get activation() { own(this); return activation; }
    get canGoBack() { own(this); return host.active() && at > 0; }
    get canGoForward() { own(this); return host.active() && at >= 0 && at < entries.length - 1; }
    navigate(url, options) {
      own(this);
      need(1, arguments, "'navigate' on 'Navigation'");
      url = String(url).toWellFormed();
      const o = dict(options);
      const info = o.info;
      const history = word(o.history, ['auto', 'push', 'replace'], 'auto');
      let state = o.state;
      const to = host.resolve(url);
      if (to === null) return refused(fail('SyntaxError', `'${url}' is not a valid URL.`));
      if (to.startsWith('javascript:')) return refused(fail('NotSupportedError', 'A script is no address to navigate to.'));
      if (history === 'push' && document.URL === 'about:blank') return refused(fail('NotSupportedError', 'The first document is always replaced.'));
      try { state = host.clone(state); } catch (e) { return refused(e); }
      if (!host.stays()) return refused(leaving());
      const t = track(info, state);
      upcoming = t;
      host.navigate(to, history === 'replace' || (history === 'auto' && to === document.URL), history === 'push', state);
      if (upcoming === t) {
        upcoming = null;
        t.committed.reject(aborted());
        t.finished.reject(aborted());
      }
      return result(t);
    }
    reload(options) {
      own(this);
      const o = dict(options);
      const info = o.info;
      let state = o.state;
      try { state = host.clone(state); } catch (e) { return refused(e); }
      if (!host.stays()) return refused(leaving());
      const t = track(info, state);
      upcoming = t;
      host.reload(state);
      if (upcoming === t) upcoming = null;
      return result(t);
    }
    traverseTo(key, options) {
      own(this);
      need(1, arguments, "'traverseTo' on 'Navigation'");
      key = String(key);
      const o = dict(options);
      if (!current()) return refused(fail('InvalidStateError', 'There is no current entry.'));
      const to = entries.findIndex((e) => inner.get(e).key === key);
      if (to < 0) return refused(fail('InvalidStateError', 'There is no entry with this key.'));
      return move(to, o.info);
    }
    back(options) {
      own(this);
      const o = dict(options);
      if (!this.canGoBack) return refused(fail('InvalidStateError', 'There is no entry before this one.'));
      return move(at - 1, o.info);
    }
    forward(options) {
      own(this);
      const o = dict(options);
      if (!this.canGoForward) return refused(fail('InvalidStateError', 'There is no entry after this one.'));
      return move(at + 1, o.info);
    }
  }
  const move = (to, info) => {
    if (!host.stays()) return refused(leaving());
    if (to === at) return { committed: Promise.resolve(current()), finished: Promise.resolve(current()) };
    const key = inner.get(entries[to]).key;
    let t = moves.get(key);
    if (!t) {
      t = track(info, undefined);
      moves.set(key, t);
      host.go(inner.get(entries[to]).id, false);
    }
    return result(t);
  };

  const classes = {
    Navigation, NavigationHistoryEntry, NavigationTransition, NavigationActivation, NavigateEvent,
    NavigationPrecommitController, NavigationDestination, NavigationCurrentEntryChangeEvent,
  };
  Object.values(classes).forEach(finish);
  handlers(Navigation, ['navigate', 'navigatesuccess', 'navigateerror', 'currententrychange']);
  handlers(NavigationHistoryEntry, ['dispose']);

  const navigation = new Navigation(made);
  read();
  const arrival = host.arrival();
  let activation = null;
  if (current()) {
    const [kind, from] = arrival;
    let before = null;
    if (from) {
      before = known.get(from[0]);
      if (!before) {
        before = new NavigationHistoryEntry(made, { id: from[0], key: from[1], url: from[2], same: false, index: -1 });
      }
    }
    activation = new NavigationActivation(made, { from: before, entry: current(), kind });
  }
  host.script((what, ...args) => told[what](...args));
  return { ...classes, navigation };
})
