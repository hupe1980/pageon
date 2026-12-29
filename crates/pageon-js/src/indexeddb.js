// IndexedDB (https://w3c.github.io/IndexedDB/): its classes, events and the order in which a
// transaction works. The host (`indexeddb.rs`) keeps the records, for every document of the
// site, and says whose turn it is. Evaluated on first use.
//
// Objects here are script, so that those a page drops are freed with their listeners. A key is
// a string of bytes that compares as the key does (`<`, `===`); so is a value's clone.
((host) => {
  const made = Symbol();
  const { DOMException, Event, EventTarget, QuotaExceededError, TypeError, Map, Set, Promise, Object, Array, String, Number, Math } = globalThis;
  const { defineProperty, defineProperties, getOwnPropertyNames, setPrototypeOf, hasOwn } = Object;

  // What an object is inside, where no page can see it.
  class Inside extends (function (o) { return o; }) {
    #s;
    constructor(o, s) { super(o); this.#s = s; }
    static of(o) { return o !== null && typeof o === 'object' && #s in o ? o.#s : undefined; }
  }
  const put = (o, s) => { new Inside(o, s); return o; };
  const own = (o, kind) => {
    const s = Inside.of(o);
    if (s === undefined || !s.is.includes(kind)) throw new TypeError('Illegal invocation');
    return s;
  };
  const guard = (k) => { if (k !== made) throw new TypeError('Illegal constructor'); };
  const fail = (name, text) => (name === 'QuotaExceededError' ? new QuotaExceededError(text) : new DOMException(text, name));
  const need = (n, args, what) => {
    if (args.length < n) throw new TypeError(`Failed to execute ${what}: ${n} argument${n > 1 ? 's' : ''} required, but only ${args.length} present.`);
  };
  const inactive = () => fail('TransactionInactiveError', 'The transaction is not active.');
  const long = (v, least, most) => {
    const n = Number(v);
    if (!Number.isFinite(n) || Math.trunc(n) < least || Math.trunc(n) > most) throw new TypeError('The value is outside the range of an unsigned integer.');
    return Math.trunc(n);
  };
  const U32 = 2 ** 32 - 1;
  const SAFE = 2 ** 53;
  // The generated key after `n`; past SAFE there is none.
  const after = (n) => (n >= SAFE ? SAFE + 2 : Math.floor(n) + 1);

  // ----- Tasks -----
  const jobs = new Map();
  let last = 0;
  const later = (f) => { jobs.set(++last, f); host.task(last); };

  // ----- Events -----
  // A listener list is an array of {type, callback, capture, once, handler}.
  const listenable = (C) => {
    const methods = {
      addEventListener(type, callback, options) {
        const s = Inside.of(this);
        if (!s) throw new TypeError('Illegal invocation');
        need(2, arguments, "'addEventListener' on 'EventTarget'");
        const o = options !== null && typeof options === 'object' ? options : { capture: options };
        type = String(type);
        const capture = !!o.capture, once = !!o.once, signal = o.signal;
        if (callback == null || signal?.aborted) return;
        if (s.listeners.some((l) => l.type === type && l.callback === callback && l.capture === capture)) return;
        s.listeners = [...s.listeners, { type, callback, capture, once }];
        if (signal) signal.addEventListener('abort', () => this.removeEventListener(type, callback, capture), { once: true });
      },
      removeEventListener(type, callback, options) {
        const s = Inside.of(this);
        if (!s) throw new TypeError('Illegal invocation');
        type = String(type);
        const capture = !!(options !== null && typeof options === 'object' ? options.capture : options);
        for (const l of s.listeners) {
          if (l.type === type && l.callback === callback && l.capture === capture && !l.handler) l.removed = true;
        }
        s.listeners = s.listeners.filter((l) => !l.removed);
      },
      dispatchEvent(event) {
        const s = Inside.of(this);
        if (!s) throw new TypeError('Illegal invocation');
        if (!(event instanceof Event)) throw new TypeError("Failed to execute 'dispatchEvent' on 'EventTarget': parameter 1 is not of type 'Event'.");
        if (dispatching.has(event)) throw fail('InvalidStateError', 'The event is already being dispatched.');
        dispatch(event, path(this));
        return !event.defaultPrevented;
      },
    };
    for (const [n, f] of Object.entries(methods)) {
      defineProperty(C.prototype, n, { value: f, writable: true, enumerable: true, configurable: true });
    }
    setPrototypeOf(C.prototype, EventTarget.prototype);
    setPrototypeOf(C, EventTarget);
  };
  const handlers = (C, types) => {
    for (const type of types) {
      const name = `on${type}`;
      const accessor = {
        get [name]() {
          const l = own(this, C.name).listeners.find((x) => x.handler && x.type === type);
          return l ? l.callback : null;
        },
        set [name](f) {
          const s = own(this, C.name);
          const value = typeof f === 'function' || (f !== null && typeof f === 'object') ? f : null;
          const l = s.listeners.find((x) => x.handler && x.type === type);
          if (l && value) l.callback = value;
          else if (l) { l.removed = true; s.listeners = s.listeners.filter((x) => x !== l); }
          else if (value) s.listeners = [...s.listeners, { type, callback: value, capture: false, handler: true }];
        },
      };
      defineProperty(C.prototype, name, Object.getOwnPropertyDescriptor(accessor, name));
    }
  };
  const path = (o) => {
    const all = [];
    for (; o; o = Inside.of(o).parent) all.push(o);
    return all;
  };
  const dispatching = new WeakSet();
  // Whether a listener threw. Between listeners the microtasks run, as for every event of the
  // engine: `await` in one goes on while the transaction is active.
  const dispatch = (event, all) => {
    const target = all[0];
    let current = null, phase = 0, threw = false;
    defineProperties(event, {
      target: { get: () => target, configurable: true },
      srcElement: { get: () => target, configurable: true },
      currentTarget: { get: () => current, configurable: true },
      eventPhase: { get: () => phase, configurable: true },
      composedPath: { value: () => (phase ? [...all] : []), configurable: true, writable: true },
    });
    dispatching.add(event);
    const { type, bubbles } = event;
    const visit = (o, capture) => {
      const s = Inside.of(o);
      current = o;
      for (const l of s.listeners) {
        if (l.type !== type || l.capture !== capture || l.removed) continue;
        if (l.once) { l.removed = true; s.listeners = s.listeners.filter((x) => x !== l); }
        const said = host.listen(l.callback, o, event, !!l.handler);
        if (said === 1) threw = true;
        if (said === 2) event.preventDefault();
        if (host.stopped(event)) break;
      }
    };
    for (let i = all.length - 1; i >= 0 && !event.cancelBubble; i--) {
      phase = i ? 1 : 2;
      visit(all[i], true);
    }
    for (let i = 0; i < all.length && !event.cancelBubble; i++) {
      if (i && !bubbles) break;
      phase = i ? 3 : 2;
      visit(all[i], false);
    }
    phase = 0;
    current = null;
    dispatching.delete(event);
    return threw;
  };
  const fire = (o, type, bubbles = false, cancelable = false) => {
    const event = new Event(type, { bubbles, cancelable });
    host.trust(event);
    const threw = dispatch(event, path(o));
    return { threw, canceled: event.defaultPrevented };
  };

  // ----- Keys, key paths and ranges -----
  const toKey = (v) => {
    const k = host.key(v);
    if (k === undefined) throw fail('DataError', 'The parameter is not a valid key.');
    return k;
  };
  const IDENTIFIER = /^[$_\p{ID_Start}][$\u200c\u200d\p{ID_Continue}]*$/u;
  const validPath = (p) => (Array.isArray(p)
    ? p.length > 0 && p.every((x) => typeof x === 'string' && validPath(x))
    : p === '' || p.split('.').every((x) => IDENTIFIER.test(x)));
  const toPath = (p) => (Array.isArray(p) ? Array.from(p, String) : String(p));
  const NONE = Symbol();
  const at = host.at(NONE);
  const canInject = (value, p) => {
    const names = p.split('.');
    names.pop();
    for (const name of names) {
      if (value === null || typeof value !== 'object') return false;
      if (!hasOwn(value, name)) return true;
      value = value[name];
    }
    return value !== null && typeof value === 'object';
  };
  const set = (o, name, value) => defineProperty(o, name, { value, writable: true, enumerable: true, configurable: true });
  const inject = (value, p, key) => {
    const names = p.split('.');
    const leaf = names.pop();
    for (const name of names) {
      if (!hasOwn(value, name)) set(value, name, {});
      value = value[name];
    }
    set(value, leaf, key);
  };
  // The keys of a value in an index; none if what is there is no key.
  const indexKeys = (clone, index) => {
    const v = at(clone, index.path);
    if (v === NONE) return [];
    if (index.multi && Array.isArray(v)) return [...new Set(v.map((x) => host.key(x)).filter((k) => k !== undefined))];
    const k = host.key(v);
    return k === undefined ? [] : [k];
  };

  class IDBKeyRange {
    constructor(k, lower, upper, lowerOpen, upperOpen) {
      guard(k);
      put(this, { is: 'IDBKeyRange', lower, upper, lowerOpen, upperOpen });
    }
    get lower() { return bound(own(this, 'IDBKeyRange'), 'lower'); }
    get upper() { return bound(own(this, 'IDBKeyRange'), 'upper'); }
    get lowerOpen() { return own(this, 'IDBKeyRange').lowerOpen; }
    get upperOpen() { return own(this, 'IDBKeyRange').upperOpen; }
    includes(key) {
      const s = own(this, 'IDBKeyRange');
      need(1, arguments, "'includes' on 'IDBKeyRange'");
      const k = toKey(key);
      return (s.lower === undefined || (s.lowerOpen ? s.lower < k : s.lower <= k))
        && (s.upper === undefined || (s.upperOpen ? k < s.upper : k <= s.upper));
    }
    static only(value) {
      need(1, arguments, "'only' on 'IDBKeyRange'");
      const k = toKey(value);
      return new IDBKeyRange(made, k, k, false, false);
    }
    static lowerBound(lower, open = false) {
      need(1, arguments, "'lowerBound' on 'IDBKeyRange'");
      return new IDBKeyRange(made, toKey(lower), undefined, !!open, true);
    }
    static upperBound(upper, open = false) {
      need(1, arguments, "'upperBound' on 'IDBKeyRange'");
      return new IDBKeyRange(made, undefined, toKey(upper), true, !!open);
    }
    static bound(lower, upper, lowerOpen = false, upperOpen = false) {
      need(2, arguments, "'bound' on 'IDBKeyRange'");
      const [a, b] = [toKey(lower), toKey(upper)];
      if (a > b || (a === b && (lowerOpen || upperOpen))) throw fail('DataError', 'The lower key is greater than the upper key, or no key is between them.');
      return new IDBKeyRange(made, a, b, !!lowerOpen, !!upperOpen);
    }
  }
  const bound = (s, which) => {
    const kept = `${which}Value`;
    if (!(kept in s)) s[kept] = s[which] === undefined ? undefined : host.unkey(s[which]);
    return s[kept];
  };
  const ALL = { lower: undefined, upper: undefined, lowerOpen: true, upperOpen: true };
  const toRange = (v, required) => {
    if (v == null) {
      if (required) throw fail('DataError', 'No key or key range specified.');
      return ALL;
    }
    const s = Inside.of(v);
    if (s && s.is === 'IDBKeyRange') return s;
    const k = toKey(v);
    return { lower: k, upper: k, lowerOpen: false, upperOpen: false };
  };
  const OPEN_LOWER = 1, OPEN_UPPER = 2, BACK = 4, UNIQUE = 8;
  const flags = (r) => (r.lowerOpen ? OPEN_LOWER : 0) | (r.upperOpen ? OPEN_UPPER : 0);
  const DIRECTIONS = { next: 0, nextunique: UNIQUE, prev: BACK, prevunique: BACK | UNIQUE };
  const toDirection = (d) => {
    d = String(d);
    if (!hasOwn(DIRECTIONS, d)) throw new TypeError(`The provided value '${d}' is not a valid enum value of type IDBCursorDirection.`);
    return d;
  };

  class DOMStringList {
    constructor(k, all) {
      guard(k);
      put(this, { is: 'DOMStringList', all });
      all.forEach((v, i) => defineProperty(this, i, { value: v, enumerable: true, configurable: true }));
    }
    get length() { return own(this, 'DOMStringList').all.length; }
    item(i) { need(1, arguments, "'item' on 'DOMStringList'"); return own(this, 'DOMStringList').all[i >>> 0] ?? null; }
    contains(v) { need(1, arguments, "'contains' on 'DOMStringList'"); return own(this, 'DOMStringList').all.includes(String(v)); }
  }
  defineProperty(DOMStringList.prototype, Symbol.iterator, { value: Array.prototype.values, writable: true, configurable: true });
  const names = (all) => new DOMStringList(made, [...all].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0)));

  // ----- Requests -----
  class IDBRequest {
    constructor(k, source, tx) {
      guard(k);
      put(this, { is: 'IDBRequest', listeners: [], parent: tx, source, tx, done: false, result: undefined, error: null });
    }
    get result() {
      const s = own(this, 'IDBRequest');
      if (!s.done) throw fail('InvalidStateError', "Failed to read the 'result' property from 'IDBRequest': The request has not finished.");
      return s.result;
    }
    get error() {
      const s = own(this, 'IDBRequest');
      if (!s.done) throw fail('InvalidStateError', "Failed to read the 'error' property from 'IDBRequest': The request has not finished.");
      return s.error;
    }
    get source() { return own(this, 'IDBRequest').source; }
    get transaction() { return own(this, 'IDBRequest').tx; }
    get readyState() { return own(this, 'IDBRequest').done ? 'done' : 'pending'; }
  }
  class IDBOpenDBRequest extends IDBRequest {
    constructor(k) { super(k, null, null); Inside.of(this).is = 'IDBRequest IDBOpenDBRequest'; }
  }
  const settle = (request, result, error) => {
    const s = Inside.of(request);
    s.done = true;
    s.result = error ? undefined : result;
    s.error = error ?? null;
  };

  // ----- Transactions -----
  // Those made in the script that runs now; they stop being active when it is over.
  const fresh = new Set();
  const activate = (tx, on) => {
    const s = Inside.of(tx);
    if (on && s.state === 'inactive') s.state = 'active';
    else if (!on && s.state === 'active') s.state = 'inactive';
  };
  const running = new Map();
  const REFUSED = {
    ConstraintError: 'A key that must be the only one is there already.',
    QuotaExceededError: 'The databases of this site have reached their limit.',
    InvalidStateError: 'The object store or index is gone.',
  };
  const check = (said) => { if (typeof said === 'string') throw fail(said, REFUSED[said]); return said; };

  // Work of a transaction, in the order it was asked for: with a request, or (changes of the
  // schema) without.
  const ask = (source, tx, work, request = new IDBRequest(made, source, tx)) => {
    const s = Inside.of(tx);
    s.queue.push({ request, work });
    wake(tx);
    return request;
  };
  const wake = (tx) => {
    const s = Inside.of(tx);
    if (!s.started || s.busy) return;
    s.busy = true;
    later(() => { s.busy = false; work(tx); });
  };
  // The queue from its head on: `shift()` moves all of a long array.
  const waits = (s) => s.head < s.queue.length;
  const take = (s) => {
    if (!waits(s)) return undefined;
    const next = s.queue[s.head];
    s.queue[s.head++] = undefined;
    if (!waits(s)) { s.queue = []; s.head = 0; }
    return next;
  };
  // Nobody hears the success of a request: many puts in a row are one task.
  const unheard = (request) => path(request).every((o) => !Inside.of(o).listeners.some((l) => l.type === 'success'));
  const BATCH = 1000;
  const work = (tx) => {
    const s = Inside.of(tx);
    for (let n = 1; s.state !== 'finished'; n++) {
      const next = take(s);
      if (!next) { commit(tx); return; }
      const { request } = next;
      let result, error = null;
      try {
        result = next.work(s.id);
      } catch (e) {
        error = e;
      }
      if (!request) {
        if (error) abort(tx, error);
        continue;
      }
      settle(request, result, error);
      if (!error && waits(s) && n < BATCH && unheard(request)) continue;
      // A failed request takes back what it did (host) and may abort the rest.
      activate(tx, true);
      const { threw, canceled } = error ? fire(request, 'error', true, true) : fire(request, 'success');
      activate(tx, false);
      if (s.state === 'finished') return;
      if (threw && s.state !== 'committing') abort(tx, fail('AbortError', 'A listener of a request threw.'));
      else if (error && !canceled) abort(tx, error);
      else if (waits(s)) wake(tx);
      else commit(tx);
      return;
    }
  };
  const commit = (tx) => {
    const s = Inside.of(tx);
    if (s.state === 'finished') return;
    s.state = 'finished';
    // The task of `complete` goes before those of whom the commit lets start.
    later(() => {
      const db = Inside.of(s.parent);
      const open = s.open;
      if (open) db.upgrade = null;
      fire(tx, 'complete');
      running.delete(s.id);
      if (!open) return;
      Inside.of(open).tx = null;
      Inside.of(open).parent = null;
      if (db.closing) {
        settle(open, undefined, fail('AbortError', 'The connection was closed.'));
        fire(open, 'error', true, true);
      } else {
        fire(open, 'success');
      }
    });
    host.end(s.id, true);
  };
  const abort = (tx, error, undone = false) => {
    const s = Inside.of(tx);
    if (s.state === 'finished') return;
    s.state = 'finished';
    s.error = error;
    for (const f of s.undo.reverse()) f();
    const pending = s.queue.slice(s.head).filter((x) => x.request).map((x) => x.request);
    s.queue = [];
    s.head = 0;
    const { open } = s;
    const db = Inside.of(s.parent);
    if (open) db.closing = true;
    later(() => {
      for (const r of pending) {
        settle(r, undefined, fail('AbortError', 'The transaction was aborted.'));
        fire(r, 'error', true, true);
      }
      if (open) db.upgrade = null;
      fire(tx, 'abort', true);
      running.delete(s.id);
      if (!open) return;
      Inside.of(open).tx = null;
      Inside.of(open).parent = null;
      settle(open, undefined, fail('AbortError', 'The upgrade was aborted.'));
      fire(open, 'error', true, true);
    });
    if (!undone) host.end(s.id, false);
  };

  class IDBTransaction {
    constructor(k, db, scope, mode, durability) {
      guard(k);
      put(this, {
        is: 'IDBTransaction', listeners: [], parent: db, scope, mode, durability, error: null, id: 0,
        state: 'active', started: false, busy: false, queue: [], head: 0, stores: new Map(), undo: [], open: null,
      });
    }
    get objectStoreNames() {
      const s = own(this, 'IDBTransaction');
      return names(s.mode === 'versionchange' ? Inside.of(s.parent).stores.keys() : s.scope.keys());
    }
    get mode() { return own(this, 'IDBTransaction').mode; }
    get durability() { return own(this, 'IDBTransaction').durability; }
    get db() { return own(this, 'IDBTransaction').parent; }
    get error() { return own(this, 'IDBTransaction').error; }
    objectStore(name) {
      const s = own(this, 'IDBTransaction');
      need(1, arguments, "'objectStore' on 'IDBTransaction'");
      name = String(name);
      if (s.state === 'finished') throw fail('InvalidStateError', 'The transaction has finished.');
      const meta = (s.mode === 'versionchange' ? Inside.of(s.parent).stores : s.scope).get(name);
      if (!meta) throw fail('NotFoundError', `Failed to execute 'objectStore' on 'IDBTransaction': The specified object store '${name}' was not found.`);
      return storeOf(this, meta);
    }
    commit() {
      const s = own(this, 'IDBTransaction');
      if (s.state !== 'active') throw fail('InvalidStateError', 'The transaction is not active.');
      s.state = 'committing';
      wake(this);
    }
    abort() {
      const s = own(this, 'IDBTransaction');
      if (s.state === 'finished' || s.state === 'committing') throw fail('InvalidStateError', 'The transaction has finished.');
      abort(this, null);
    }
  }
  const storeOf = (tx, meta) => {
    const s = Inside.of(tx);
    if (!s.stores.has(meta)) s.stores.set(meta, new IDBObjectStore(made, tx, meta));
    return s.stores.get(meta);
  };
  // Throws unless the transaction takes requests now.
  const alive = (tx, writes) => {
    const s = Inside.of(tx);
    if (s.state !== 'active') throw inactive();
    if (writes && s.mode === 'readonly') throw fail('ReadOnlyError', 'The transaction is read-only.');
  };
  // Throws unless the schema may change now.
  const upgrading = (tx) => {
    const s = tx && Inside.of(tx);
    if (!s || s.mode !== 'versionchange') throw fail('InvalidStateError', 'The database is not running a version change transaction.');
    return s;
  };
  const undoable = (tx, run, back) => { run(); Inside.of(tx).undo.push(back); };

  // ----- Stores and indexes -----
  // Reads of either: `s` has the transaction, the store's meta and the index's, if any.
  const gone = (s) => {
    if (s.meta.deleted || s.index?.deleted) throw fail('InvalidStateError', 'The object store or index has been deleted.');
  };
  const reading = (o, s, query, required, run) => {
    gone(s);
    alive(s.tx);
    const r = toRange(query, required);
    return ask(o, s.tx, (id) => run(id, s.meta.id, s.index ? s.index.id : 0, r));
  };
  const many = (o, s, what, query, count) => {
    gone(s);
    alive(s.tx);
    let direction = 'next', options = null;
    // A dictionary, unless it is a key or a range.
    if (query !== null && typeof query === 'object' && !Inside.of(query) && host.key(query) === undefined
      && !Array.isArray(query) && !ArrayBuffer.isView(query) && !['[object Date]', '[object ArrayBuffer]'].includes(Object.prototype.toString.call(query))) options = query;
    if (what === 'record') options = query ?? {};
    if (options) {
      ({ count } = options);
      if (options.direction !== undefined) direction = toDirection(options.direction);
      query = options.query;
    }
    count = count === undefined ? 0 : long(count, 0, U32);
    const r = toRange(query, false);
    return ask(o, s.tx, (id) => {
      const all = host.all(id, s.meta.id, s.index ? s.index.id : 0, r.lower, r.upper, flags(r) | DIRECTIONS[direction], count, what);
      if (what !== 'record') return all;
      const out = [];
      for (let i = 0; i < all.length; i += 3) out.push(new IDBRecord(made, all[i], all[i + 1], all[i + 2]));
      return out;
    });
  };
  const cursor = (o, s, query, direction, values) => {
    gone(s);
    alive(s.tx);
    direction = toDirection(direction);
    const r = toRange(query, false);
    const c = new (values ? IDBCursorWithValue : IDBCursor)(made, o, s, r, direction, values);
    const request = ask(o, s.tx, () => step(c, 1));
    Inside.of(c).request = request;
    return request;
  };

  class IDBObjectStore {
    constructor(k, tx, meta) {
      guard(k);
      put(this, { is: 'IDBObjectStore', tx, meta, indexes: new Map() });
    }
    get name() { return own(this, 'IDBObjectStore').meta.name; }
    set name(name) {
      const { tx, meta } = own(this, 'IDBObjectStore');
      name = String(name);
      gone({ meta });
      const { parent } = upgrading(tx);
      alive(tx);
      if (name === meta.name) return;
      const { stores } = Inside.of(parent);
      if (stores.has(name)) throw fail('ConstraintError', 'An object store with this name exists.');
      const old = meta.name;
      const move = (a, b) => { stores.delete(a); meta.name = b; stores.set(b, meta); };
      undoable(tx, () => move(old, name), () => meta.made || move(name, old));
      ask(null, tx, (id) => check(host.nameStore(id, meta.id, name)), null);
    }
    get keyPath() {
      const s = own(this, 'IDBObjectStore');
      return s.path ??= Array.isArray(s.meta.path) ? [...s.meta.path] : s.meta.path;
    }
    get indexNames() { return names(own(this, 'IDBObjectStore').meta.indexes.keys()); }
    get transaction() { return own(this, 'IDBObjectStore').tx; }
    get autoIncrement() { return own(this, 'IDBObjectStore').meta.auto; }
    put(value, key) { need(1, arguments, "'put' on 'IDBObjectStore'"); return store(this, value, key, false); }
    add(value, key) { need(1, arguments, "'add' on 'IDBObjectStore'"); return store(this, value, key, true); }
    delete(query) {
      const s = own(this, 'IDBObjectStore');
      need(1, arguments, "'delete' on 'IDBObjectStore'");
      gone(s);
      alive(s.tx, true);
      const r = toRange(query, true);
      return ask(this, s.tx, (id) => { check(host.delete(id, s.meta.id, r.lower, r.upper, flags(r))); });
    }
    clear() {
      const s = own(this, 'IDBObjectStore');
      gone(s);
      alive(s.tx, true);
      return ask(this, s.tx, (id) => { check(host.delete(id, s.meta.id, undefined, undefined, 0)); });
    }
    get(query) { need(1, arguments, "'get' on 'IDBObjectStore'"); return one(this, own(this, 'IDBObjectStore'), query, 'value'); }
    getKey(query) { need(1, arguments, "'getKey' on 'IDBObjectStore'"); return one(this, own(this, 'IDBObjectStore'), query, 'key'); }
    getAll(query, count) { return many(this, own(this, 'IDBObjectStore'), 'value', query, count); }
    getAllKeys(query, count) { return many(this, own(this, 'IDBObjectStore'), 'key', query, count); }
    getAllRecords(options) { return many(this, own(this, 'IDBObjectStore'), 'record', options); }
    count(query) { return counted(this, own(this, 'IDBObjectStore'), query); }
    openCursor(query, direction = 'next') { return cursor(this, own(this, 'IDBObjectStore'), query, direction, true); }
    openKeyCursor(query, direction = 'next') { return cursor(this, own(this, 'IDBObjectStore'), query, direction, false); }
    index(name) {
      const s = own(this, 'IDBObjectStore');
      need(1, arguments, "'index' on 'IDBObjectStore'");
      name = String(name);
      gone(s);
      if (Inside.of(s.tx).state === 'finished') throw fail('InvalidStateError', 'The transaction has finished.');
      const index = s.meta.indexes.get(name);
      if (!index) throw fail('NotFoundError', `Failed to execute 'index' on 'IDBObjectStore': The specified index '${name}' was not found.`);
      return indexOf(this, index);
    }
    createIndex(name, keyPath, options) {
      const { tx, meta } = own(this, 'IDBObjectStore');
      need(2, arguments, "'createIndex' on 'IDBObjectStore'");
      name = String(name);
      keyPath = toPath(keyPath);
      const { unique, multiEntry } = options ?? {};
      upgrading(tx);
      gone({ meta });
      alive(tx);
      if (meta.indexes.has(name)) throw fail('ConstraintError', 'An index with this name exists.');
      if (!validPath(keyPath)) throw fail('SyntaxError', 'The key path is not valid.');
      if (Array.isArray(keyPath) && multiEntry) throw fail('InvalidAccessError', 'An index with an array of key paths cannot be multi-entry.');
      const index = { id: 0, name, path: keyPath, unique: !!unique, multi: !!multiEntry, deleted: false, made: true };
      undoable(tx, () => meta.indexes.set(name, index), () => { meta.indexes.delete(index.name); index.deleted = true; });
      ask(null, tx, (id) => {
        index.id = check(host.makeIndex(id, meta.id, name, keyPath, index.unique, index.multi));
        const all = host.all(id, meta.id, 0, undefined, undefined, 0, 0, 'pair');
        for (let i = 0; i < all.length; i += 2) {
          const keys = indexKeys(all[i + 1], index);
          if (keys.length) check(host.enter(id, meta.id, index.id, all[i], keys));
        }
        meta.live.add(index);
      }, null);
      return indexOf(this, index);
    }
    deleteIndex(name) {
      const { tx, meta } = own(this, 'IDBObjectStore');
      need(1, arguments, "'deleteIndex' on 'IDBObjectStore'");
      name = String(name);
      upgrading(tx);
      gone({ meta });
      alive(tx);
      const index = meta.indexes.get(name);
      if (!index) throw fail('NotFoundError', 'The index was not found.');
      undoable(tx, () => { meta.indexes.delete(name); index.deleted = true; },
        () => { meta.indexes.set(name, index); index.deleted = false; });
      ask(null, tx, (id) => { meta.live.delete(index); host.dropIndex(id, meta.id, index.id); }, null);
    }
  }
  const one = (o, s, query, what) => reading(o, s, query, true, (id, store, index, r) => host.all(id, store, index, r.lower, r.upper, flags(r), 1, what)[0]);
  const counted = (o, s, query) => reading(o, s, query, false, (id, store, index, r) => host.count(id, store, index, r.lower, r.upper, flags(r)));
  const indexOf = (o, index) => {
    const s = Inside.of(o);
    if (!s.indexes.has(index)) s.indexes.set(index, new IDBIndex(made, o, index));
    return s.indexes.get(index);
  };
  const store = (o, value, key, add) => {
    const s = own(o, 'IDBObjectStore');
    gone(s);
    alive(s.tx, true);
    const { path: p, auto } = s.meta;
    if (p !== null && key !== undefined) throw fail('DataError', 'The object store uses in-line keys and the key parameter was provided.');
    if (p === null && !auto && key === undefined) throw fail('DataError', 'The object store uses out-of-line keys and has no key generator and the key parameter was not provided.');
    return write(o, s, value, key === undefined ? undefined : toKey(key), add);
  };
  // `own`: the key must be this one (a cursor's update).
  const write = (o, s, value, k, add, must) => {
    const { tx, meta } = s;
    // A getter of the value must not use the transaction.
    const t = Inside.of(tx);
    t.state = 'inactive';
    let bytes;
    try {
      bytes = host.clone(value);
    } finally {
      if (t.state === 'inactive') t.state = 'active';
    }
    if (t.state !== 'active') throw inactive();
    let clone;
    const read = () => clone ??= [host.read(bytes)];
    let generate = false;
    if (meta.path !== null) {
      const v = at(read()[0], meta.path);
      if (v !== NONE) k = toKey(v);
      else if (!meta.auto || must !== undefined) throw fail('DataError', "Evaluating the object store's key path did not yield a value.");
      else if (!canInject(read()[0], meta.path)) throw fail('DataError', 'A generated key could not be put into the value.');
      else generate = true;
    }
    if (must !== undefined) {
      if (meta.path !== null && k !== must) throw fail('DataError', "The effective object store of this cursor uses in-line keys and evaluating the key path of the value parameter results in a different value than the cursor's effective key.");
      k = must;
    }
    return ask(o, tx, (id) => {
      let kept = k, next = 0;
      if (meta.auto) {
        if (kept === undefined) {
          const n = host.nextKey(id, meta.id);
          if (n > SAFE) throw fail('ConstraintError', 'The key generator has reached its limit.');
          kept = host.key(n);
          next = after(n);
          if (generate) {
            inject(read()[0], meta.path, n);
            bytes = host.clone(clone[0]);
          }
        } else {
          const n = host.unkey(kept);
          if (typeof n === 'number' && n >= host.nextKey(id, meta.id)) next = after(n);
        }
      }
      const keys = [];
      for (const index of meta.live) {
        for (const x of indexKeys(read()[0], index)) keys.push(index.id, x);
      }
      check(host.put(id, meta.id, kept, bytes, keys, add));
      if (next) host.setNextKey(id, meta.id, next);
      return host.unkey(kept);
    });
  };

  class IDBIndex {
    constructor(k, store, index) {
      guard(k);
      const { tx, meta } = Inside.of(store);
      put(this, { is: 'IDBIndex', store, tx, meta, index });
    }
    get name() { return own(this, 'IDBIndex').index.name; }
    set name(name) {
      const s = own(this, 'IDBIndex');
      const { tx, meta, index } = s;
      name = String(name);
      upgrading(tx);
      alive(tx);
      gone(s);
      if (name === index.name) return;
      if (meta.indexes.has(name)) throw fail('ConstraintError', 'An index with this name exists.');
      const old = index.name;
      const move = (a, b) => { meta.indexes.delete(a); index.name = b; meta.indexes.set(b, index); };
      undoable(tx, () => move(old, name), () => index.made || move(name, old));
      ask(null, tx, (id) => check(host.nameIndex(id, meta.id, index.id, name)), null);
    }
    get objectStore() { return own(this, 'IDBIndex').store; }
    get keyPath() {
      const s = own(this, 'IDBIndex');
      return s.path ??= Array.isArray(s.index.path) ? [...s.index.path] : s.index.path;
    }
    get multiEntry() { return own(this, 'IDBIndex').index.multi; }
    get unique() { return own(this, 'IDBIndex').index.unique; }
    get(query) { need(1, arguments, "'get' on 'IDBIndex'"); return one(this, own(this, 'IDBIndex'), query, 'value'); }
    getKey(query) { need(1, arguments, "'getKey' on 'IDBIndex'"); return one(this, own(this, 'IDBIndex'), query, 'key'); }
    getAll(query, count) { return many(this, own(this, 'IDBIndex'), 'value', query, count); }
    getAllKeys(query, count) { return many(this, own(this, 'IDBIndex'), 'key', query, count); }
    getAllRecords(options) { return many(this, own(this, 'IDBIndex'), 'record', options); }
    count(query) { return counted(this, own(this, 'IDBIndex'), query); }
    openCursor(query, direction = 'next') { return cursor(this, own(this, 'IDBIndex'), query, direction, true); }
    openKeyCursor(query, direction = 'next') { return cursor(this, own(this, 'IDBIndex'), query, direction, false); }
  }

  class IDBRecord {
    constructor(k, key, primaryKey, value) { guard(k); put(this, { is: 'IDBRecord', key, primaryKey, value }); }
    get key() { return own(this, 'IDBRecord').key; }
    get primaryKey() { return own(this, 'IDBRecord').primaryKey; }
    get value() { return own(this, 'IDBRecord').value; }
  }

  // ----- Cursors -----
  class IDBCursor {
    constructor(k, source, s, range, direction, values) {
      guard(k);
      put(this, {
        is: values ? 'IDBCursor IDBCursorWithValue' : 'IDBCursor', source, tx: s.tx, meta: s.meta, index: s.index, range, direction, values,
        request: null, at: null, got: false, key: undefined, primary: undefined, value: undefined,
      });
    }
    get source() { return own(this, 'IDBCursor').source; }
    get direction() { return own(this, 'IDBCursor').direction; }
    get key() { return own(this, 'IDBCursor').key; }
    get primaryKey() { return own(this, 'IDBCursor').primary; }
    get request() { return own(this, 'IDBCursor').request; }
    advance(count) {
      const s = own(this, 'IDBCursor');
      need(1, arguments, "'advance' on 'IDBCursor'");
      const n = long(count, 1, U32);
      ready(s);
      go(this, s, () => step(this, n));
    }
    continue(key) {
      const s = own(this, 'IDBCursor');
      ready(s);
      const back = DIRECTIONS[s.direction] & BACK;
      let k;
      if (key !== undefined) {
        k = toKey(key);
        if (back ? k >= s.at[0] : k <= s.at[0]) throw fail('DataError', "The parameter is not past the cursor's position.");
      }
      go(this, s, () => step(this, 1, k));
    }
    continuePrimaryKey(key, primaryKey) {
      const s = own(this, 'IDBCursor');
      need(2, arguments, "'continuePrimaryKey' on 'IDBCursor'");
      alive(s.tx);
      gone(s);
      if (!s.index || DIRECTIONS[s.direction] & UNIQUE) throw fail('InvalidAccessError', "The cursor's source is not an index, or its direction is not 'next' or 'prev'.");
      if (!s.got) throw notReady();
      const [k, p] = [toKey(key), toKey(primaryKey)];
      const back = DIRECTIONS[s.direction] & BACK;
      const before = (a, b) => (back ? a > b : a < b);
      if (before(k, s.at[0]) || (k === s.at[0] && !before(s.at[1], p))) throw fail('DataError', "The parameters are not past the cursor's position.");
      go(this, s, () => step(this, 1, k, p));
    }
    update(value) {
      const s = own(this, 'IDBCursor');
      need(1, arguments, "'update' on 'IDBCursor'");
      alive(s.tx, true);
      gone(s);
      if (!s.got || !s.values) throw notReady();
      return write(this, s, value, undefined, false, s.at[1]);
    }
    delete() {
      const s = own(this, 'IDBCursor');
      alive(s.tx, true);
      gone(s);
      if (!s.got || !s.values) throw notReady();
      const [, p] = s.at;
      return ask(this, s.tx, (id) => { check(host.delete(id, s.meta.id, p, p, 0)); });
    }
  }
  class IDBCursorWithValue extends IDBCursor {
    get value() { return own(this, 'IDBCursorWithValue').value; }
  }
  const notReady = () => fail('InvalidStateError', 'The cursor is being iterated or has iterated past its end.');
  const ready = (s) => {
    alive(s.tx);
    gone(s);
    if (!s.got) throw notReady();
  };
  const go = (c, s, run) => {
    s.got = false;
    Inside.of(s.request).done = false;
    ask(s.source, s.tx, run, s.request);
  };
  // Moves the cursor on by `n` records, or to the first at or past `key` (and `primary`).
  const step = (c, n, key, primary) => {
    const s = Inside.of(c);
    let { range } = s;
    let from = s.at;
    const back = DIRECTIONS[s.direction] & BACK;
    if (key !== undefined && primary === undefined) {
      // Start over at the key: the range has what is past it.
      from = null;
      if (back) { if (range.upper === undefined || key < range.upper) range = { ...range, upper: key, upperOpen: false }; }
      else if (range.lower === undefined || key > range.lower) range = { ...range, lower: key, lowerOpen: false };
    }
    let found = null;
    for (let i = 0; i < n; i++) {
      for (;;) {
        const wanted = s.values && i === n - 1;
        found = host.next(Inside.of(s.tx).id, s.meta.id, s.index ? s.index.id : 0, range.lower, range.upper, flags(range) | DIRECTIONS[s.direction], from?.[0], from?.[1], wanted);
        if (!found) break;
        from = found;
        if (primary === undefined) break;
        const [k, p] = found;
        if (back ? k < key || (k === key && p <= primary) : k > key || (k === key && p >= primary)) break;
      }
      if (!found) break;
    }
    if (!found) {
      s.key = s.primary = s.value = undefined;
      return null;
    }
    [, , s.key, s.primary, s.value] = found;
    s.at = found;
    s.got = true;
    return c;
  };

  // ----- Databases -----
  const connections = new Map();
  const TRANSACTION_MODES = ['readonly', 'readwrite'];
  const DURABILITIES = ['default', 'strict', 'relaxed'];
  class IDBDatabase {
    constructor(k, name, id, version) {
      guard(k);
      const stores = new Map();
      for (const [sid, sname, path, auto, indexes] of host.schema(name)) {
        const all = indexes.map(([iid, iname, ipath, unique, multi]) => ({ id: iid, name: iname, path: ipath, unique, multi, deleted: false, made: false }));
        stores.set(sname, {
          id: sid, name: sname, path, auto, deleted: false, made: false,
          indexes: new Map(all.map((i) => [i.name, i])), live: new Set(all),
        });
      }
      put(this, { is: 'IDBDatabase', listeners: [], parent: null, name, id, version, stores, closing: false, upgrade: null });
    }
    get name() { return own(this, 'IDBDatabase').name; }
    get version() { return own(this, 'IDBDatabase').version; }
    get objectStoreNames() { return names(own(this, 'IDBDatabase').stores.keys()); }
    transaction(storeNames, mode = 'readonly', options) {
      const s = own(this, 'IDBDatabase');
      need(1, arguments, "'transaction' on 'IDBDatabase'");
      const list = storeNames !== null && typeof storeNames === 'object' && typeof storeNames[Symbol.iterator] === 'function'
        ? Array.from(storeNames, String) : [String(storeNames)];
      mode = String(mode);
      if (![...TRANSACTION_MODES, 'versionchange'].includes(mode)) throw new TypeError(`The provided value '${mode}' is not a valid enum value of type IDBTransactionMode.`);
      const durability = String(options?.durability ?? 'default');
      if (!DURABILITIES.includes(durability)) throw new TypeError(`The provided value '${durability}' is not a valid enum value of type IDBTransactionDurability.`);
      if (s.upgrade) throw fail('InvalidStateError', 'A version change transaction is running.');
      if (s.closing) throw fail('InvalidStateError', 'The database connection is closing.');
      const scope = new Map();
      for (const n of list) {
        const meta = s.stores.get(n);
        if (!meta) throw fail('NotFoundError', 'One of the specified object stores was not found.');
        scope.set(n, meta);
      }
      if (!scope.size) throw fail('InvalidAccessError', 'The storeNames parameter was empty.');
      if (!TRANSACTION_MODES.includes(mode)) throw new TypeError("The mode provided ('versionchange') is not one of 'readonly' or 'readwrite'.");
      const tx = new IDBTransaction(made, this, scope, mode, durability);
      const id = host.begin(s.id, [...scope.values()].map((m) => m.id), mode === 'readwrite');
      if (!id) throw fail('QuotaExceededError', 'Too many transactions wait.');
      Inside.of(tx).id = id;
      running.set(id, tx);
      fresh.add(tx);
      return tx;
    }
    close() {
      const s = own(this, 'IDBDatabase');
      if (s.closing) return;
      s.closing = true;
      connections.delete(s.id);
      host.close(s.id);
    }
    createObjectStore(name, options) {
      const s = own(this, 'IDBDatabase');
      need(1, arguments, "'createObjectStore' on 'IDBDatabase'");
      name = String(name);
      const o = options ?? {};
      const path = o.keyPath == null ? null : toPath(o.keyPath);
      const auto = !!o.autoIncrement;
      const tx = s.upgrade;
      upgrading(tx);
      alive(tx);
      if (path !== null && !validPath(path)) throw fail('SyntaxError', "The keyPath option is not a valid key path.");
      if (s.stores.has(name)) throw fail('ConstraintError', 'An object store with this name exists.');
      if (auto && (path === '' || Array.isArray(path))) throw fail('InvalidAccessError', 'The autoIncrement option was set but the keyPath option was empty or an array.');
      const meta = { id: 0, name, path, auto, indexes: new Map(), live: new Set(), deleted: false, made: true };
      undoable(tx, () => s.stores.set(name, meta), () => { s.stores.delete(meta.name); meta.deleted = true; meta.indexes = new Map(); });
      ask(null, tx, (id) => { meta.id = check(host.makeStore(id, name, path, auto)); }, null);
      return storeOf(tx, meta);
    }
    deleteObjectStore(name) {
      const s = own(this, 'IDBDatabase');
      need(1, arguments, "'deleteObjectStore' on 'IDBDatabase'");
      name = String(name);
      const tx = s.upgrade;
      upgrading(tx);
      alive(tx);
      const meta = s.stores.get(name);
      if (!meta) throw fail('NotFoundError', 'The object store was not found.');
      const { indexes } = meta;
      undoable(tx, () => { s.stores.delete(name); meta.deleted = true; meta.indexes = new Map(); },
        () => { s.stores.set(name, meta); meta.deleted = false; meta.indexes = indexes; });
      ask(null, tx, (id) => host.dropStore(id, meta.id), null);
    }
  }

  // ----- The factory -----
  const opening = new Map();
  const usable = (what) => {
    if (globalThis.origin === 'null') throw fail('SecurityError', `Failed to execute '${what}' on 'IDBFactory': access to the Indexed Database API is denied in this context.`);
  };
  const request = (name, open, version) => {
    const r = new IDBOpenDBRequest(made);
    const id = host.request(name, open, version);
    if (id) opening.set(id, { request: r, name });
    else later(() => failed(r, 'QuotaExceededError', 'Too many requests wait or connections are open.'));
    return r;
  };
  const failed = (r, name, text) => { settle(r, undefined, fail(name, text)); fire(r, 'error', true, true); };
  class IDBFactory {
    constructor(k) { guard(k); put(this, { is: 'IDBFactory' }); }
    open(name, version) {
      own(this, 'IDBFactory');
      need(1, arguments, "'open' on 'IDBFactory'");
      name = String(name);
      if (version !== undefined) {
        version = long(version, 0, SAFE - 1);
        if (!version) throw new TypeError("Failed to execute 'open' on 'IDBFactory': The version provided must not be 0.");
      }
      usable('open');
      return request(name, true, version ?? 0);
    }
    deleteDatabase(name) {
      own(this, 'IDBFactory');
      need(1, arguments, "'deleteDatabase' on 'IDBFactory'");
      name = String(name);
      usable('deleteDatabase');
      return request(name, false, 0);
    }
    async databases() {
      own(this, 'IDBFactory');
      usable('databases');
      const all = host.list();
      const out = [];
      for (let i = 0; i < all.length; i += 2) out.push({ name: all[i], version: all[i + 1] });
      return out;
    }
    cmp(first, second) {
      own(this, 'IDBFactory');
      need(2, arguments, "'cmp' on 'IDBFactory'");
      const [a, b] = [toKey(first), toKey(second)];
      return a < b ? -1 : a > b ? 1 : 0;
    }
  }
  class IDBVersionChangeEvent extends Event {
    #old; #new;
    constructor(type, init = undefined) {
      if (!arguments.length) throw new TypeError("Failed to construct 'IDBVersionChangeEvent': 1 argument required, but only 0 present.");
      super(type, init);
      this.#old = Number(init?.oldVersion ?? 0);
      this.#new = init?.newVersion == null ? null : Number(init.newVersion);
    }
    get oldVersion() { return this.#old; }
    get newVersion() { return this.#new; }
  }
  const changes = (o, type, oldVersion, newVersion) => {
    const event = new IDBVersionChangeEvent(type, { oldVersion, newVersion: newVersion || null });
    host.trust(event);
    return dispatch(event, path(o));
  };
  const connected = (id, connection, version) => {
    const { request: r, name } = opening.get(id);
    const db = new IDBDatabase(made, name, connection, version);
    connections.set(connection, db);
    settle(r, db);
    return [r, db];
  };

  // What the host tells: `id` is a request to open, a connection or a transaction.
  const news = {
    task(id) { const f = jobs.get(id); jobs.delete(id); f(); },
    opened(id, connection, version) {
      const [r] = connected(id, connection, version);
      opening.delete(id);
      fire(r, 'success');
    },
    upgrade(id, connection, transaction, older, newer) {
      const [r, db] = connected(id, connection, newer);
      opening.delete(id);
      const tx = new IDBTransaction(made, db, new Map(), 'versionchange', 'default');
      const [t, d] = [Inside.of(tx), Inside.of(db)];
      Object.assign(t, { id: transaction, started: true, busy: true, open: r });
      t.undo.push(() => { d.version = older; });
      d.upgrade = tx;
      Object.assign(Inside.of(r), { tx });
      running.set(transaction, tx);
      const threw = changes(r, 'upgradeneeded', older, newer);
      activate(tx, false);
      if (t.state === 'finished') return;
      if (threw) abort(tx, fail('AbortError', 'A listener of upgradeneeded threw.'));
      else if (waits(t)) { t.busy = false; wake(tx); }
      else commit(tx);
    },
    older(id) { const { request: r } = opening.get(id); opening.delete(id); failed(r, 'VersionError', 'The requested version is less than the existing version.'); },
    full(id) { const { request: r } = opening.get(id); opening.delete(id); failed(r, 'QuotaExceededError', 'This site has too many databases.'); },
    blocked(id, older, newer) { changes(opening.get(id).request, 'blocked', older, newer); },
    deleted(id, older) {
      const { request: r } = opening.get(id);
      opening.delete(id);
      settle(r, undefined);
      changes(r, 'success', older, null);
    },
    changing(id, older, newer) {
      const db = connections.get(id);
      if (db) changes(db, 'versionchange', older, newer);
      host.heard(id);
    },
    start(id) {
      const tx = running.get(id);
      if (!tx) return;
      Inside.of(tx).started = true;
      work(tx);
    },
    undone(id) {
      const tx = running.get(id);
      if (tx) abort(tx, fail('AbortError', 'Another tab waited for this transaction while its own tab was not in use.'), true);
    },
    // The script that ran is over, and its microtasks.
    settle() { for (const tx of fresh) activate(tx, false); fresh.clear(); },
  };
  host.news((what, ...args) => news[what](...args));

  // As WebIDL has them: enumerable members, and the class's name as its tag.
  const all = {
    IDBCursor, IDBCursorWithValue, IDBDatabase, IDBFactory, IDBIndex, IDBKeyRange, IDBObjectStore,
    IDBOpenDBRequest, IDBRecord, IDBRequest, IDBTransaction, IDBVersionChangeEvent, DOMStringList,
  };
  for (const c of Object.values(all)) {
    for (const o of [c.prototype, c]) {
      for (const n of getOwnPropertyNames(o)) {
        if (!['constructor', 'prototype', 'length', 'name'].includes(n) || (o === c.prototype && ['length', 'name'].includes(n))) defineProperty(o, n, { enumerable: true });
      }
    }
    defineProperty(c.prototype, Symbol.toStringTag, { value: c.name, configurable: true });
    if (c !== IDBVersionChangeEvent) defineProperty(c, 'length', { value: 0, configurable: true });
  }
  listenable(IDBRequest);
  listenable(IDBTransaction);
  listenable(IDBDatabase);
  handlers(IDBRequest, ['success', 'error']);
  handlers(IDBOpenDBRequest, ['blocked', 'upgradeneeded']);
  handlers(IDBTransaction, ['abort', 'complete', 'error']);
  handlers(IDBDatabase, ['abort', 'close', 'error', 'versionchange']);
  return { ...all, indexedDB: new IDBFactory(made) };
})
