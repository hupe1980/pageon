(() => {
  const host = globalThis.__pageon;
  delete globalThis.__pageon;
  const NativeDate = globalThis.Date;
  const Date = function Date(...a) {
    if (!new.target) return new NativeDate(host.now()).toString();
    return Reflect.construct(NativeDate, a.length ? a : [host.now()], new.target === Date ? NativeDate : new.target);
  };
  Object.setPrototypeOf(Date, NativeDate);
  Date.prototype = NativeDate.prototype;
  Object.defineProperty(NativeDate.prototype, 'constructor', { value: Date, writable: true, configurable: true });
  Date.now = () => Math.floor(host.now());
  Date.parse = NativeDate.parse;
  Date.UTC = NativeDate.UTC;
  Object.defineProperty(globalThis, 'Date', { value: Date, writable: true, configurable: true });
  // Every clock of the page tells its time, also after it moved on without the machine's.
  const redefine = (o, k, f) => {
    const d = Object.getOwnPropertyDescriptor(o, k);
    if (d) Object.defineProperty(o, k, { ...d, [d.get ? 'get' : 'value']: f });
  };
  {
    const P = Intl.DateTimeFormat.prototype;
    const get = Object.getOwnPropertyDescriptor(P, 'format').get;
    const parts = P.formatToParts;
    const bound = new WeakMap();
    redefine(P, 'format', Object.getOwnPropertyDescriptor({
      get format() {
        const native = Reflect.apply(get, this, []);
        let f = bound.get(native);
        if (!f) bound.set(native, f = Object.defineProperty((date) => native(date === undefined ? host.now() : date), 'name', { value: '' }));
        return f;
      },
    }, 'format').get);
    redefine(P, 'formatToParts', ({
      formatToParts(date) { return Reflect.apply(parts, this, [date === undefined ? host.now() : date]); },
    }).formatToParts);
  }
  Object.defineProperty(Math, 'random', { value: host.random, writable: true, configurable: true });
  // WebIDL: DOMException's prototype inherits Error.prototype (`instanceof Error`, `toString`).
  if (globalThis.DOMException) Object.setPrototypeOf(DOMException.prototype, Error.prototype);
  // WebAuthn: options become JSON for the host (buffers as base64url); the answers are the
  // engine's own objects. Secure pages only (the classes are gone elsewhere).
  if (globalThis.CredentialsContainer) {
    const b64u = (v, what) => {
      if (!(v instanceof ArrayBuffer || ArrayBuffer.isView(v))) {
        throw new TypeError(`${what} must be a BufferSource`);
      }
      const u = v instanceof ArrayBuffer ? new Uint8Array(v) : new Uint8Array(v.buffer, v.byteOffset, v.byteLength);
      let s = '';
      for (const x of u) s += String.fromCharCode(x);
      return btoa(s).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
    };
    const unb64u = (s) => {
      const t = String(s).replace(/-/g, '+').replace(/_/g, '/');
      const bin = atob(t + '==='.slice((t.length + 3) % 4));
      const u = new Uint8Array(bin.length);
      for (let i = 0; i < bin.length; i++) u[i] = bin.charCodeAt(i);
      return u.buffer;
    };
    const descriptors = (list, what) => Array.from(list || [], (d) => ({ type: d.type, id: b64u(d.id, what) }));
    const passkey = host.passkey;
    const containerMethods = {
      create(options = {}) {
        if (!(this instanceof CredentialsContainer)) throw new TypeError('Illegal invocation');
        const pk = options && options.publicKey;
        if (!pk) return Promise.reject(new DOMException('Only public key credentials are supported.', 'NotSupportedError'));
        let json;
        try {
          json = JSON.stringify({
            rp: { id: pk.rp && pk.rp.id, name: pk.rp && pk.rp.name },
            user: { id: b64u(pk.user.id, 'user.id'), name: pk.user.name, displayName: pk.user.displayName },
            challenge: b64u(pk.challenge, 'challenge'),
            pubKeyCredParams: Array.from(pk.pubKeyCredParams || [], (p) => ({ type: p.type, alg: p.alg })),
            excludeCredentials: descriptors(pk.excludeCredentials, 'excludeCredentials id'),
          });
        } catch (e) {
          return Promise.reject(e);
        }
        return passkey('create', json);
      },
      get(options = {}) {
        if (!(this instanceof CredentialsContainer)) throw new TypeError('Illegal invocation');
        const pk = options && options.publicKey;
        if (!pk) return Promise.reject(new DOMException('Only public key credentials are supported.', 'NotSupportedError'));
        let json;
        try {
          json = JSON.stringify({
            challenge: b64u(pk.challenge, 'challenge'),
            rpId: pk.rpId,
            allowCredentials: descriptors(pk.allowCredentials, 'allowCredentials id'),
            mediation: options.mediation,
          });
        } catch (e) {
          return Promise.reject(e);
        }
        return passkey('get', json);
      },
    };
    for (const name of ['create', 'get']) {
      Object.defineProperty(CredentialsContainer.prototype, name, { value: containerMethods[name], writable: true, configurable: true });
    }
    const enc = (b) => b64u(b, 'buffer');
    const credentialMethods = {
      getClientExtensionResults() { return {}; },
      toJSON() {
        const r = this.response;
        const response = { clientDataJSON: enc(r.clientDataJSON) };
        if (r instanceof AuthenticatorAttestationResponse) {
          Object.assign(response, {
            attestationObject: enc(r.attestationObject),
            authenticatorData: enc(r.getAuthenticatorData()),
            transports: r.getTransports(),
            publicKeyAlgorithm: r.getPublicKeyAlgorithm(),
            publicKey: enc(r.getPublicKey()),
          });
        } else {
          Object.assign(response, {
            authenticatorData: enc(r.authenticatorData),
            signature: enc(r.signature),
            userHandle: r.userHandle ? enc(r.userHandle) : undefined,
          });
        }
        return { id: this.id, rawId: enc(this.rawId), response, authenticatorAttachment: this.authenticatorAttachment, clientExtensionResults: {}, type: this.type };
      },
    };
    for (const name of ['getClientExtensionResults', 'toJSON']) {
      Object.defineProperty(PublicKeyCredential.prototype, name, { value: credentialMethods[name], writable: true, configurable: true });
    }
    const statics = {
      parseCreationOptionsFromJSON(o) {
        return { ...o, challenge: unb64u(o.challenge), user: { ...o.user, id: unb64u(o.user.id) },
          excludeCredentials: Array.from(o.excludeCredentials || [], (d) => ({ ...d, id: unb64u(d.id) })) };
      },
      parseRequestOptionsFromJSON(o) {
        return { ...o, challenge: unb64u(o.challenge),
          allowCredentials: Array.from(o.allowCredentials || [], (d) => ({ ...d, id: unb64u(d.id) })) };
      },
    };
    for (const name of Object.keys(statics)) {
      Object.defineProperty(PublicKeyCredential, name, { value: statics[name], writable: true, configurable: true });
    }
  }
  // Web Animations, text tracks, the scheduler and sendBeacon: loaded on first use (see platform.js).
  {
    const fetch0 = globalThis.fetch;
    let loaded = false;
    const load = () => { if (!loaded) { loaded = true; host.platform()(fetch0, svg, host.animated, host.beacon, host.clip); } };
    const box = ['x', 'y', 'width', 'height'];
    // The animated attributes of SVG elements.
    const svg = {
      SVGElement: ['className'],
      SVGGraphicsElement: ['transform'],
      SVGSVGElement: [...box, 'viewBox'],
      SVGRectElement: [...box, 'rx', 'ry'],
      SVGCircleElement: ['cx', 'cy', 'r'],
      SVGEllipseElement: ['cx', 'cy', 'rx', 'ry'],
      SVGLineElement: ['x1', 'y1', 'x2', 'y2'],
      SVGUseElement: [...box, 'href'],
      SVGImageElement: [...box, 'href'],
      SVGForeignObjectElement: box,
      SVGSymbolElement: ['viewBox'],
      SVGAElement: ['href'],
      SVGPolylineElement: ['points'],
      SVGPolygonElement: ['points'],
      SVGTextContentElement: ['getComputedTextLength'],
    };
    const lazy = (o, names, fixed) => {
      for (const n of names) {
        Object.defineProperty(o, n, {
          configurable: true,
          enumerable: o !== globalThis,
          get() { load(); return Reflect.get(o, n, this); },
          // A read-only attribute has no setter: frameworks ask before they assign.
          set: fixed ? undefined : function (v) { load(); Reflect.set(o, n, v, this); },
        });
      }
    };
    if (globalThis.Element && globalThis.Document && 'performance' in globalThis) {
      lazy(globalThis, ['Animation', 'AnimationEffect', 'KeyframeEffect', 'AnimationTimeline',
        'DocumentTimeline', 'AnimationPlaybackEvent', 'CSSAnimation', 'CSSTransition']);
      lazy(Element.prototype, ['animate', 'getAnimations']);
      lazy(Document.prototype, ['getAnimations', 'timeline']);
    }
    if (globalThis.SVGSVGElement) {
      for (const [name, attrs] of Object.entries(svg)) lazy(globalThis[name].prototype, attrs, true);
      Object.defineProperty(globalThis, 'SVGRect', { value: DOMRect, writable: true, configurable: true });
    }
    if (globalThis.Clipboard) {
      lazy(globalThis, ['ClipboardItem']);
      lazy(Clipboard.prototype, ['read', 'write']);
    }
    if (globalThis.UIEvent) lazy(globalThis, ['Touch', 'TouchList', 'TouchEvent']);
    if (globalThis.HTMLMediaElement) {
      lazy(globalThis, ['MediaError', 'TextTrack', 'TextTrackList', 'TextTrackCue', 'TextTrackCueList', 'VTTCue']);
      lazy(HTMLMediaElement.prototype, ['textTracks', 'addTextTrack']);
      if (globalThis.HTMLTrackElement) lazy(HTMLTrackElement.prototype, ['track', 'kind', 'readyState']);
    }
    if (globalThis.setTimeout && globalThis.AbortController) {
      lazy(globalThis, ['scheduler', 'Scheduler', 'TaskController', 'TaskSignal', 'TaskPriorityChangeEvent']);
    }
    if (globalThis.Navigator && fetch0) lazy(Navigator.prototype, ['sendBeacon']);
  }
  // Web Locks, Cookie Store and the storage manager: loaded on first use (see dom/services.rs).
  // [SecureContext]: other contexts lose them after this ran.
  {
    const names = ['Lock', 'LockManager', 'StorageManager',
      ...(globalThis.Document ? ['CookieStore', 'CookieChangeEvent', 'cookieStore'] : [])];
    const nav = (globalThis.Navigator || globalThis.WorkerNavigator).prototype;
    let all = null;
    const load = () => {
      if (all) return all;
      all = host.services();
      for (const n of names) keep(n, all[n]);
      return all;
    };
    const keep = (n, value) => Object.defineProperty(globalThis, n, n === 'cookieStore'
      ? { get: () => value, set: (v) => Object.defineProperty(globalThis, n, { value: v, writable: true, configurable: true }), enumerable: true, configurable: true }
      : { value, writable: true, configurable: true });
    for (const n of names) {
      Object.defineProperty(globalThis, n, { get: () => load()[n], set: (v) => { load(); globalThis[n] = v; }, configurable: true });
    }
    for (const n of ['locks', 'storage']) {
      Object.defineProperty(nav, n, { get() { return load()[n]; }, enumerable: true, configurable: true });
    }
  }
  // Caches and service workers: loaded on first use (see dom/service_workers).
  // [SecureContext]: other contexts lose them after this ran.
  if (globalThis.Response && globalThis.fetch) {
    const fetch0 = globalThis.fetch;
    const names = ['caches', 'Cache', 'CacheStorage', 'ServiceWorker', 'ServiceWorkerRegistration', 'PushManager',
      'SyncManager', 'PeriodicSyncManager', ...(globalThis.Document ? ['ServiceWorkerContainer'] : [])];
    const keep = (n, value) => Object.defineProperty(globalThis, n, n === 'caches'
      ? { get: () => value, set: undefined, enumerable: true, configurable: true }
      : { value, writable: true, configurable: true });
    let all = null;
    const load = () => {
      if (all) return all;
      all = host.workers(fetch0);
      for (const n of Object.keys(all)) if (n !== 'serviceWorker') keep(n, all[n]);
      return all;
    };
    for (const n of names) {
      Object.defineProperty(globalThis, n, { get: () => load()[n], set: n === 'caches' ? undefined : (v) => { load(); globalThis[n] = v; }, configurable: true });
    }
    if (globalThis.Navigator) {
      Object.defineProperty(Navigator.prototype, 'serviceWorker', { get() { return load().serviceWorker; }, enumerable: true, configurable: true });
    }
  }
  // The Navigation API: loaded on first use (see dom/navigation.rs).
  if (globalThis.Document) {
    const names = ['Navigation', 'NavigationHistoryEntry', 'NavigationTransition', 'NavigationActivation',
      'NavigateEvent', 'NavigationPrecommitController', 'NavigationDestination',
      'NavigationCurrentEntryChangeEvent', 'navigation'];
    const keep = (n, value) => Object.defineProperty(globalThis, n, n === 'navigation'
      ? { get: () => value, set: (v) => Object.defineProperty(globalThis, n, { value: v, writable: true, enumerable: true, configurable: true }), enumerable: true, configurable: true }
      : { value, writable: true, configurable: true });
    const load = () => {
      const all = host.navigation();
      for (const n of names) keep(n, all[n]);
      return all;
    };
    for (const n of names) {
      Object.defineProperty(globalThis, n, { get: () => load()[n], set: (v) => { load(); globalThis[n] = v; }, enumerable: n === 'navigation', configurable: true });
    }
  }
  // IndexedDB: loaded on first use (see indexeddb.rs).
  {
    let idb = null;
    const idbNames = ['indexedDB', 'IDBCursor', 'IDBCursorWithValue', 'IDBDatabase', 'IDBFactory',
      'IDBIndex', 'IDBKeyRange', 'IDBObjectStore', 'IDBOpenDBRequest', 'IDBRecord', 'IDBRequest',
      'IDBTransaction', 'IDBVersionChangeEvent', 'DOMStringList'];
    const keep = (n, v) => Object.defineProperty(globalThis, n, { value: v, writable: true, configurable: true });
    for (const n of idbNames) {
      Object.defineProperty(globalThis, n, {
        configurable: true,
        get() {
          if (!idb) { idb = host.idb(); for (const k of idbNames) keep(k, idb[k]); }
          return idb[n];
        },
        set(v) { keep(n, v); },
      });
    }
  }
  // Geometry interfaces: loaded on first use (see geometry.js).
  {
    const names = ['DOMPointReadOnly', 'DOMPoint', 'DOMQuad', 'DOMMatrixReadOnly', 'DOMMatrix',
      ...(globalThis.Element ? ['WebKitCSSMatrix', 'SVGMatrix', 'SVGPoint'] : [])];
    const settle = (n, v) => Object.defineProperty(globalThis, n, { value: v, writable: true, configurable: true });
    let all = null;
    for (const n of names) {
      Object.defineProperty(globalThis, n, {
        configurable: true,
        get() { if (!all) { all = host.geometry(); for (const k of names) settle(k, all[k]); } return all[n]; },
        set(v) { settle(n, v); },
      });
    }
  }
  // Streams: loaded on first use (see streams.rs).
  let streams = null;
  const loadStreams = () => {
    if (streams) return streams;
    const m = host.streams();
    const decode = Symbol(), encode = Symbol();
    class TextDecoderStream extends m.TransformStream {
      constructor(label = 'utf-8', options = {}) {
        const decoder = new TextDecoder(label, options);
        super({
          transform(chunk, c) { const s = decoder.decode(chunk, { stream: true }); if (s) c.enqueue(s); },
          flush(c) { const s = decoder.decode(); if (s) c.enqueue(s); },
        });
        this[decode] = decoder;
      }
      get encoding() { return this[decode].encoding; }
      get fatal() { return this[decode].fatal; }
      get ignoreBOM() { return this[decode].ignoreBOM; }
    }
    class TextEncoderStream extends m.TransformStream {
      constructor() {
        const encoder = new TextEncoder();
        super({ transform(chunk, c) { const b = encoder.encode(String(chunk)); if (b.length) c.enqueue(b); } });
        this[encode] = encoder;
      }
      get encoding() { return 'utf-8'; }
    }
    // A stream whose native coder ends with the data, or with the first error.
    const pair = Symbol();
    const coding = (format, unpack, name) => {
      const id = host.coder(`${format}`, unpack);
      if (id === undefined) throw new TypeError(`Failed to construct '${name}': Unsupported compression format: '${format}'`);
      const give = (c, [bytes, error]) => {
        if (bytes) c.enqueue(bytes);
        if (error) throw new TypeError(error);
      };
      return new m.TransformStream({
        transform(chunk, c) { give(c, host.code(id, chunk)); },
        flush(c) { give(c, host.code(id)); },
      });
    };
    class CompressionStream {
      constructor(format) { this[pair] = coding(format, false, 'CompressionStream'); }
      get readable() { return this[pair].readable; }
      get writable() { return this[pair].writable; }
    }
    class DecompressionStream {
      constructor(format) { this[pair] = coding(format, true, 'DecompressionStream'); }
      get readable() { return this[pair].readable; }
      get writable() { return this[pair].writable; }
    }
    for (const c of [CompressionStream, DecompressionStream]) {
      Object.defineProperty(c.prototype, Symbol.toStringTag, { value: c.name, configurable: true });
      for (const k of ['readable', 'writable']) {
        Object.defineProperty(c.prototype, k, { enumerable: true });
      }
    }
    streams = { ...m, TextDecoderStream, TextEncoderStream, CompressionStream, DecompressionStream };
    return streams;
  };
  const names = ['ReadableStream', 'ReadableStreamDefaultReader', 'ReadableStreamBYOBReader',
    'ReadableStreamDefaultController', 'ReadableByteStreamController', 'ReadableStreamBYOBRequest',
    'WritableStream', 'WritableStreamDefaultWriter', 'WritableStreamDefaultController',
    'TransformStream', 'TransformStreamDefaultController', 'ByteLengthQueuingStrategy',
    'CountQueuingStrategy', 'TextDecoderStream', 'TextEncoderStream', 'CompressionStream',
    'DecompressionStream'];
  const settle = (n, v) => Object.defineProperty(globalThis, n, { value: v, writable: true, configurable: true });
  for (const n of names) {
    Object.defineProperty(globalThis, n, {
      configurable: true,
      get() { const m = loadStreams(); for (const k of names) settle(k, m[k]); return m[n]; },
      set(v) { settle(n, v); },
    });
  }
  const Registry = FinalizationRegistry;
  const Links = WeakMap;
  const { set: link } = Links.prototype;
  const Ref = WeakRef;
  const { deref } = Ref.prototype;
  const { apply } = Reflect;
  // Those of the page never call back, which the language allows: when memory is collected
  // differs from run to run, and a replay must not.
  {
    const FinalizationRegistry = function FinalizationRegistry(cleanupCallback) {
      if (!new.target) throw new TypeError("Constructor FinalizationRegistry requires 'new'");
      if (typeof cleanupCallback !== 'function') throw new TypeError('FinalizationRegistry: cleanup must be callable');
      return Reflect.construct(Registry, [() => {}], new.target === FinalizationRegistry ? Registry : new.target);
    };
    Object.defineProperty(FinalizationRegistry, 'prototype', { value: Registry.prototype, writable: false });
    Object.defineProperty(Registry.prototype, 'constructor', { value: FinalizationRegistry, writable: true, configurable: true });
    Object.defineProperty(globalThis, 'FinalizationRegistry', { value: FinalizationRegistry, writable: true, configurable: true });
  }
  // Helpers for the bindings. Bodies as streams (see dom/bodies.rs): a body is one chunk,
  // responses arrive whole.
  host.helpers({
    is: (v) => streams !== null && v instanceof streams.ReadableStream,
    make: (bytes, spent) => {
      const s = new (loadStreams().ReadableStream)({
        type: 'bytes',
        start(c) { if (bytes.byteLength) c.enqueue(bytes); c.close(); },
      });
      if (spent) s.getReader().read();
      return s;
    },
    usable: (s) => !s.locked && !s._disturbed,
    disturbed: (s) => s._disturbed,
    tee: (s) => s.tee(),
    drain: async (s) => {
      const reader = s.getReader();
      const parts = [];
      let n = 0;
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        if (!(value instanceof Uint8Array)) throw new TypeError('Received non-Uint8Array chunk');
        parts.push(value);
        n += value.byteLength;
      }
      if (parts.length === 1) return parts[0];
      const all = new Uint8Array(n);
      n = 0;
      for (const p of parts) { all.set(p, n); n += p.byteLength; }
      return all;
    },
    // The two steps of dom/reclaim.rs. `flat` holds the objects of all groups, each with what
    // listens on them; `sizes`, for each group, how many there are and how many are objects.
    // One object that is reachable keeps its whole group.
    lend: (flat, sizes) => {
      const links = new Links();
      const refs = [];
      let at = 0;
      for (let i = 0; i < sizes.length; i += 2) {
        const list = [];
        for (let n = 0; n < sizes[i]; n++) list[n] = flat[at + n];
        if (list.length === 1) refs[i / 2] = new Ref(list[0]);
        else if (list.length) {
          for (let n = 0; n < sizes[i + 1]; n++) apply(link, links, [list[n], list]);
          refs[i / 2] = new Ref(list);
        } else refs[i / 2] = null;
        at += sizes[i];
      }
      return { links, refs, sizes };
    },
    left: ({ refs, sizes }) => {
      const out = [];
      for (let i = 0; i < refs.length; i++) {
        const left = refs[i] && apply(deref, refs[i], []);
        out[i] = left && sizes[2 * i] === 1 ? [left] : left;
      }
      return out;
    },
  });
  if (globalThis.PerformanceObserver) {
    const types = Object.freeze(['mark', 'measure', 'navigation']);
    Object.defineProperty(PerformanceObserver, 'supportedEntryTypes', { get() { return types; }, configurable: true, enumerable: true });
  }
})();