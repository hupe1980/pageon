// The Cache API and service workers: their classes and promises. The host
// (`dom/service_workers`) keeps caches, registrations and the life of a worker. Evaluated on
// first use, in documents and in workers; `own`: this is a service worker's realm.
((host, fetch, own) => {
  const key = Symbol();
  const inner = new WeakMap();
  const guard = (k) => { if (k !== key) throw new TypeError('Illegal constructor'); };
  const of = (o) => {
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
  const usv = (v) => String(v).toWellFormed();
  const dict = (v, what) => {
    if (v == null) return {};
    if (typeof v !== 'object' && typeof v !== 'function') throw new TypeError(`${what} is not an object.`);
    return v;
  };
  const dom = (name, text) => new DOMException(text, name);
  // `onX` attributes: one listener, at the place where it was first set.
  const handlers = new WeakMap();
  const handled = (target, types, changed) => {
    for (const type of types) {
      Object.defineProperty(target, `on${type}`, {
        get() { return handlers.get(this ?? globalThis)?.[type]?.f ?? null; },
        set(f) {
          const on = this ?? globalThis;
          if (!handlers.has(on)) handlers.set(on, {});
          const all = handlers.get(on);
          f = typeof f === 'function' || (typeof f === 'object' && f) ? f : null;
          if (all[type]) all[type].f = f;
          else if (f) {
            const h = all[type] = { f };
            on.addEventListener(type, (e) => {
              if (typeof h.f === 'function' && h.f.call(on, e) === false) e.preventDefault();
            });
          }
          changed?.(on, type);
        },
        enumerable: true,
        configurable: true,
      });
    }
  };
  const made = {};

  // ----- Caches -----
  {
    const fail = (what, why) => new TypeError(`Failed to execute '${what}': ${why}`);
    const need = (args, n, what) => {
      if (args.length < n) throw fail(what, `${n} argument${n > 1 ? 's' : ''} required, but only ${args.length} present.`);
    };
    // Whether the answer kept for `a` is one for `b` too.
    const same = ([a, answer], [b]) => bare(a.url) === bare(b.url) && (answer.headers.get('vary') || '').split(',')
      .every((n) => !(n = n.trim()) || a.headers.get(n) === b.headers.get(n));
    const bare = (url) => url.split('#')[0];
    const request = (r) => (r instanceof Request ? r : new Request(r));
    const ask = (r, { ignoreSearch, ignoreMethod, ignoreVary } = {}) => {
      r = request(r);
      return r.method !== 'GET' && !ignoreMethod ? null : [r.url, [...r.headers].flat(), !!ignoreSearch, !!ignoreVary];
    };
    const all = [undefined, [], false, false];
    const check = (asked, response, what) => {
      if (!/^https?:/.test(asked.url)) throw fail(what, 'Request scheme is unsupported');
      if (asked.method !== 'GET') throw fail(what, 'Request method is unsupported');
      if (!response) return;
      if (response.status === 206) throw fail(what, 'Partial response (status code 206) is unsupported');
      if ((response.headers.get('vary') || '').split(',').some((n) => n.trim() === '*')) throw fail(what, 'Vary header contains *');
      if (response.bodyUsed || response.body?.locked) throw fail(what, 'Response body is already used');
    };
    const store = async (id, asked, response, what) => {
      const bytes = host.whole(response) ? undefined : new Uint8Array(await response.arrayBuffer());
      if (!host.put(id, asked.url, [...asked.headers].flat(), response, bytes)) {
        throw new QuotaExceededError(`Failed to execute '${what}': Quota exceeded.`);
      }
    };
    made.Cache = finish(class Cache {
      constructor(k, id) { guard(k); inner.set(this, id); }
      async match(r, options) {
        need(arguments, 1, "match' on 'Cache");
        return (await this.matchAll(request(r), options))[0];
      }
      async matchAll(r, options) {
        const id = of(this), q = r === undefined ? all : ask(r, options);
        return q ? host.kept(id, ...q) : [];
      }
      async add(r) {
        need(arguments, 1, "add' on 'Cache");
        await this.addAll([r]);
      }
      async addAll(rs) {
        const id = of(this), what = "addAll' on 'Cache";
        need(arguments, 1, what);
        const asked = Array.from(rs, request);
        for (const r of asked) check(r, null, what);
        const got = await Promise.all(asked.map((r) => fetch(r.clone())));
        for (const [i, r] of got.entries()) {
          if (!r.ok) throw fail(what, 'Request failed');
          check(asked[i], r, what);
        }
        const pairs = asked.map((r, i) => [r, got[i]]);
        if (pairs.some((p, i) => pairs.some((q, j) => i !== j && same(p, q)))) {
          throw dom('InvalidStateError', `Failed to execute '${what}': duplicate requests`);
        }
        for (const [r, answer] of pairs) await store(id, r, answer, what);
      }
      async put(r, response) {
        const id = of(this), what = "put' on 'Cache";
        need(arguments, 2, what);
        if (!(response instanceof Response)) throw fail(what, "parameter 2 is not of type 'Response'.");
        r = request(r);
        check(r, response, what);
        await store(id, r, response, what);
      }
      async delete(r, options) {
        need(arguments, 1, "delete' on 'Cache");
        const id = of(this), q = ask(r, options);
        return q ? host.remove(id, ...q) : false;
      }
      async keys(r, options) {
        const id = of(this), q = r === undefined ? all : ask(r, options);
        return q ? host.keys(id, ...q).map(([url, h]) => {
          const headers = new Headers();
          for (let i = 0; i < h.length; i += 2) headers.append(h[i], h[i + 1]);
          return new Request(url, { headers });
        }) : [];
      }
    });
    made.CacheStorage = finish(class CacheStorage {
      constructor(k) { guard(k); inner.set(this, true); }
      async open(name) {
        of(this);
        need(arguments, 1, "open' on 'CacheStorage");
        const id = host.open(usv(name));
        if (!id) throw new QuotaExceededError("Failed to execute 'open' on 'CacheStorage': Quota exceeded.");
        return new made.Cache(key, id);
      }
      async has(name) { of(this); need(arguments, 1, "has' on 'CacheStorage"); return host.names().includes(usv(name)); }
      async delete(name) { of(this); need(arguments, 1, "delete' on 'CacheStorage"); return host.drop(usv(name)); }
      async keys() { of(this); return host.names(); }
      async match(r, options) {
        of(this);
        need(arguments, 1, "match' on 'CacheStorage");
        const q = ask(r, options), name = options?.cacheName;
        return q ? host.find(name === undefined ? undefined : usv(name), ...q) : undefined;
      }
    });
    made.caches = new made.CacheStorage(key);
  }

  // ----- Workers and registrations, as pages and workers see them -----
  const transferred = (args) => (Array.isArray(args) ? args : Array.from(dict(args, 'The options').transfer ?? []));
  made.ServiceWorker = finish(class ServiceWorker extends EventTarget {
    constructor(k, info) { guard(k); super(); inner.set(this, { id: info[0], url: info[1], state: info[2] }); }
    get scriptURL() { return of(this).url; }
    get state() { return of(this).state; }
    postMessage(message, transfer) {
      const w = of(this);
      if (!arguments.length) throw new TypeError("Failed to execute 'postMessage' on 'ServiceWorker': 1 argument required, but only 0 present.");
      if (w.state === 'redundant') throw dom('InvalidStateError', "Failed to execute 'postMessage' on 'ServiceWorker': The service worker is redundant.");
      host.post(w.id, message, transferred(transfer));
    }
  });
  handled(made.ServiceWorker.prototype, ['statechange', 'error']);
  const workers = new Map();
  // `fresh`: what the host says now; news bring the states one by one.
  const worker = (info, fresh) => {
    if (!info) return null;
    let w = workers.get(info[0]);
    if (!w) workers.set(info[0], w = new made.ServiceWorker(key, info));
    else if (fresh) inner.get(w).state = info[2];
    return w;
  };

  // What a person was asked and did not allow.
  const denied = (what) => dom('NotAllowedError', `${what}: permission denied`);
  const refusing = (name, members) => {
    const c = { [name]: class { constructor(k) { guard(k); inner.set(this, true); } } }[name];
    for (const [n, f] of Object.entries(members)) {
      Object.defineProperty(c.prototype, n, { value: { async [n]() { of(this); return f(); } }[n], writable: true, configurable: true });
    }
    return made[name] = finish(c);
  };
  refusing('PushManager', {
    subscribe() { throw denied('Registration failed'); }, getSubscription: () => null, permissionState: () => 'denied',
  });
  Object.defineProperty(made.PushManager, 'supportedContentEncodings', { value: Object.freeze(['aes128gcm', 'aesgcm']), enumerable: true });
  refusing('SyncManager', { register() { throw denied('Attempted to register a sync event'); }, getTags: () => [] });
  refusing('PeriodicSyncManager', { register() { throw denied('Attempted to register a periodic sync event'); }, unregister() {}, getTags: () => [] });

  const jobs = new Map();
  const job = (start) => new Promise((resolve, reject) => jobs.set(start(), { resolve, reject }));
  made.ServiceWorkerRegistration = finish(class ServiceWorkerRegistration extends EventTarget {
    constructor(k, info) { guard(k); super(); inner.set(this, { id: info[0], scope: info[1], via: info[2] }); }
    get installing() { return of(this).installing; }
    get waiting() { return of(this).waiting; }
    get active() { return of(this).active; }
    get scope() { return of(this).scope; }
    get updateViaCache() { return of(this).via; }
    async update() { const r = of(this); return job(() => host.update(r.id)); }
    async unregister() { return host.unregister(of(this).id); }
    get pushManager() { return of(this).push ??= new made.PushManager(key); }
    get sync() { return of(this).sync ??= new made.SyncManager(key); }
    get periodicSync() { return of(this).periodic ??= new made.PeriodicSyncManager(key); }
    async showNotification() {
      of(this);
      throw new TypeError("Failed to execute 'showNotification' on 'ServiceWorkerRegistration': No notification permission has been granted for this origin.");
    }
    async getNotifications() { of(this); return []; }
  });
  handled(made.ServiceWorkerRegistration.prototype, ['updatefound']);
  const registrations = new Map();
  const registration = (info, fresh = true) => {
    if (!info) return undefined;
    let r = registrations.get(info[0]);
    if (!r) registrations.set(info[0], r = new made.ServiceWorkerRegistration(key, info));
    const p = inner.get(r);
    p.via = info[2];
    [p.installing, p.waiting, p.active] = info.slice(3).map((w) => worker(w, fresh));
    return r;
  };
  const common = {
    job(id, info, name, text) {
      const j = jobs.get(id);
      jobs.delete(id);
      if (info) j?.resolve(registration(info));
      else j?.reject(name === 'TypeError' ? new TypeError(text) : dom(name, text));
    },
    registration(info, found) {
      const r = registration(info, false);
      if (found) r.dispatchEvent(new Event('updatefound'));
    },
    state(info) {
      const w = worker(info);
      inner.get(w).state = info[2];
      w.dispatchEvent(new Event('statechange'));
    },
  };
  if (!own && !globalThis.Document) return made;

  if (!own) {
    // ----- A document's side -----
    const queue = [];
    let open = document.readyState !== 'loading';
    let ready = null, tellReady = null;
    const isReady = () => {
      const info = tellReady && host.ready();
      if (info) { tellReady(registration(info)); tellReady = null; }
    };
    const begin = () => {
      open = true;
      for (const e of queue.splice(0)) container.dispatchEvent(e);
    };
    made.ServiceWorkerContainer = finish(class ServiceWorkerContainer extends EventTarget {
      constructor(k) { guard(k); super(); inner.set(this, { controller: worker(host.controller(), true) }); }
      get controller() { return of(this).controller; }
      get ready() {
        of(this);
        if (!ready) { ready = new Promise((resolve) => { tellReady = resolve; }); isReady(); }
        return ready;
      }
      async register(url, options) {
        of(this);
        const why = "Failed to execute 'register' on 'ServiceWorkerContainer': ";
        if (!arguments.length) throw new TypeError(`${why}1 argument required, but only 0 present.`);
        const o = dict(options, 'The options');
        const one = (v, names, type) => {
          v = v === undefined ? names[0] : String(v);
          if (!names.includes(v)) throw new TypeError(`${why}Failed to read the '${type}' property from 'RegistrationOptions': The provided value '${v}' is not a valid enum value.`);
          return v;
        };
        const scope = o.scope === undefined ? undefined : usv(o.scope);
        const type = one(o.type, ['classic', 'module'], 'type');
        const via = one(o.updateViaCache, ['imports', 'all', 'none'], 'updateViaCache');
        return job(() => host.register(usv(url), scope, type === 'module', via));
      }
      async getRegistration(url = '') { of(this); return registration(host.registration(usv(url))); }
      async getRegistrations() { of(this); return host.registrations().map((r) => registration(r)); }
      startMessages() { of(this); begin(); }
    });
    handled(made.ServiceWorkerContainer.prototype, ['controllerchange', 'message', 'messageerror'], (_, type) => {
      if (type === 'message') begin();
    });
    const container = new made.ServiceWorkerContainer(key);
    if (!open) document.addEventListener('DOMContentLoaded', begin, { once: true });
    const news = {
      ...common,
      registration(info, found) { common.registration(info, found); isReady(); },
      controller(info, tell) {
        inner.get(container).controller = worker(info, true);
        if (tell) container.dispatchEvent(new Event('controllerchange'));
      },
      message(data, ports, from) {
        const e = new MessageEvent('message', { data, ports, origin: globalThis.origin });
        Object.defineProperty(e, 'source', { value: worker(from), configurable: true });
        if (open) container.dispatchEvent(e); else queue.push(e);
      },
    };
    host.news((kind, ...args) => news[kind](...args));
    made.serviceWorker = container;
    if (globalThis.origin === 'null' && location.protocol !== 'about:') {
      const why = location.protocol === 'data:' ? "inside 'data:' URLs."
        : "because the context is sandboxed and lacks the 'allow-same-origin' flag.";
      Object.defineProperty(made, 'serviceWorker', {
        get() { throw dom('SecurityError', `Failed to read the 'serviceWorker' property from 'Navigator': Service worker is disabled ${why}`); },
      });
    }
    return made;
  }

  // ----- The worker's side -----
  const extended = new WeakMap();
  made.ExtendableEvent = finish(class ExtendableEvent extends Event {
    constructor(type, init) { super(type, init); extended.set(this, { active: false, waits: [], left: 0 }); }
    waitUntil(p) {
      const x = extended.get(this);
      if (!x.active && !x.left) throw dom('InvalidStateError', "Failed to execute 'waitUntil' on 'ExtendableEvent': The event handler is already finished and no extend lifetime promises are outstanding.");
      p = Promise.resolve(p);
      x.left += 1;
      x.waits.push(p);
      const done = () => { queueMicrotask(() => { x.left -= 1; }); };
      p.then(done, done);
    }
  });
  const extend = made.ExtendableEvent.prototype.waitUntil;
  // Sends the event; the promise of whether all it waits for went well.
  const send = (event) => {
    const x = extended.get(event);
    x.active = true;
    globalThis.dispatchEvent(event);
    x.active = false;
    return (async () => {
      let ok = true;
      for (let i = 0; i < x.waits.length; i++) {
        try { await x.waits[i]; } catch (e) { ok = false; x.why ??= e; }
      }
      return ok;
    })();
  };
  made.InstallEvent = finish(class InstallEvent extends made.ExtendableEvent {});
  made.FetchEvent = finish(class FetchEvent extends made.ExtendableEvent {
    constructor(type, init) {
      if (!(init?.request instanceof Request)) throw new TypeError("Failed to construct 'FetchEvent': Required member request is undefined.");
      super(type, init);
      let handled;
      const p = { request: init.request, client: String(init.clientId ?? ''), next: String(init.resultingClientId ?? ''), preload: init.preloadResponse ?? Promise.resolve(undefined) };
      p.handled = new Promise((resolve, reject) => { handled = { resolve, reject }; });
      p.handled.catch(() => {});
      inner.set(this, Object.assign(p, { end: handled }));
    }
    get request() { return of(this).request; }
    get clientId() { return of(this).client; }
    get resultingClientId() { return of(this).next; }
    get replacesClientId() { of(this); return ''; }
    get preloadResponse() { return of(this).preload; }
    get handled() { return of(this).handled; }
    respondWith(r) {
      const p = of(this);
      const why = "Failed to execute 'respondWith' on 'FetchEvent': ";
      if (!extended.get(this).active) throw dom('InvalidStateError', `${why}The event handler is already finished.`);
      if (p.response) throw dom('InvalidStateError', `${why}The event has already been responded to.`);
      p.response = Promise.resolve(r);
      this.stopImmediatePropagation();
      extend.call(this, p.response);
    }
  });
  made.ExtendableMessageEvent = finish(class ExtendableMessageEvent extends made.ExtendableEvent {
    constructor(type, init = {}) {
      super(type, init);
      inner.set(this, { data: init.data ?? null, origin: String(init.origin ?? ''), last: String(init.lastEventId ?? ''), source: init.source ?? null, ports: Object.freeze([...(init.ports ?? [])]) });
    }
    get data() { return of(this).data; }
    get origin() { return of(this).origin; }
    get lastEventId() { return of(this).last; }
    get source() { return of(this).source; }
    get ports() { return of(this).ports; }
  });

  made.Client = finish(class Client {
    constructor(k, info) { guard(k); inner.set(this, info); }
    get id() { return of(this)[0]; }
    get url() { return of(this)[1]; }
    get type() { of(this); return 'window'; }
    get frameType() { return of(this)[2]; }
    postMessage(message, transfer) { host.tell(of(this)[0], message, transferred(transfer)); }
  });
  made.WindowClient = finish(class WindowClient extends made.Client {
    get visibilityState() { of(this); return 'visible'; }
    get focused() { return of(this)[3]; }
    get ancestorOrigins() { of(this); return Object.freeze([]); }
    async focus() { of(this); throw dom('InvalidAccessError', 'Not allowed to focus a window.'); }
    async navigate(url) {
      const [id] = of(this);
      const to = new URL(usv(url), location.href).href;
      if (!host.navigate(id, to)) throw new TypeError('This service worker is not the client\'s active service worker.');
      return null;
    }
  });
  const client = (info) => new made.WindowClient(key, info);
  made.Clients = finish(class Clients {
    constructor(k) { guard(k); inner.set(this, true); }
    async get(id) { of(this); const c = host.clients().find((c) => c[0] === String(id)); return c && client(c); }
    async matchAll(options) {
      of(this);
      const { includeUncontrolled = false, type = 'window' } = dict(options, 'The options');
      if (type !== 'window' && type !== 'all') return [];
      return host.clients().filter((c) => includeUncontrolled || c[4]).map(client);
    }
    async openWindow() { of(this); throw dom('InvalidAccessError', 'Not allowed to open a window.'); }
    async claim() {
      of(this);
      if (!host.claim()) throw dom('InvalidStateError', 'Only the active worker can claim clients.');
    }
  });

  // The global: a dedicated worker's, with this worker's own interface in its place.
  const proto = DedicatedWorkerGlobalScope.prototype;
  for (const n of ['postMessage', 'name', 'close', 'onmessage', 'onmessageerror', 'requestAnimationFrame', 'cancelAnimationFrame', 'onrtctransform']) {
    delete proto[n];
    delete globalThis[n];
  }
  for (const n of ['DedicatedWorkerGlobalScope', 'XMLHttpRequest', 'XMLHttpRequestUpload', 'XMLHttpRequestEventTarget', 'Worker']) delete globalThis[n];
  const ServiceWorkerGlobalScope = { ServiceWorkerGlobalScope: function () { throw new TypeError('Illegal constructor'); } }.ServiceWorkerGlobalScope;
  Object.defineProperty(ServiceWorkerGlobalScope, 'prototype', { value: proto, writable: false });
  Object.defineProperty(proto, 'constructor', { value: ServiceWorkerGlobalScope, writable: true, configurable: true });
  Object.defineProperty(proto, Symbol.toStringTag, { value: 'ServiceWorkerGlobalScope', configurable: true });
  made.ServiceWorkerGlobalScope = ServiceWorkerGlobalScope;
  handled(globalThis, ['install', 'activate', 'fetch', 'message', 'messageerror', 'push', 'pushsubscriptionchange',
    'notificationclick', 'notificationclose', 'sync', 'periodicsync']);
  const [me, mine] = host.self();
  const fixed = (n, value) => Object.defineProperty(globalThis, n, { value, enumerable: true, configurable: true, writable: n === 'skipWaiting' });
  fixed('clients', new made.Clients(key));
  fixed('registration', registration(mine));
  fixed('serviceWorker', worker(me, true));
  fixed('skipWaiting', async function skipWaiting() { await job(() => host.skip()); });

  const answer = async (id, event) => {
    const p = inner.get(event);
    const fail = (why) => { p.end.reject(why); host.respond(id, 2, undefined, undefined, String(why?.message ?? why)); };
    let r;
    try { r = await p.response; } catch (e) { return fail(e); }
    if (!(r instanceof Response)) return fail(new TypeError("an object that was not a Response was passed to respondWith()"));
    if (r.bodyUsed || (!host.whole(r) && r.body.locked)) return fail(new TypeError('a Response whose body is already used cannot be used to respond to a request'));
    let bytes;
    try { if (!host.whole(r)) bytes = new Uint8Array(await r.arrayBuffer()); } catch (e) { return fail(e); }
    p.end.resolve(undefined);
    host.respond(id, 1, r, bytes);
  };
  const news = {
    ...common,
    async install(id) { host.done(id, 'install', await send(new made.InstallEvent('install'))); },
    async activate(id) { host.done(id, 'activate', await send(new made.ExtendableEvent('activate'))); },
    fetch(id, request, clientId, resultingClientId) {
      const event = new made.FetchEvent('fetch', { cancelable: true, request, clientId, resultingClientId });
      send(event);
      const p = inner.get(event);
      if (p.response) answer(id, event);
      else if (event.defaultPrevented) host.respond(id, 2, undefined, undefined, 'the event was cancelled');
      else { p.end.resolve(undefined); host.respond(id, 0); }
    },
    message(data, ports, from) {
      send(new made.ExtendableMessageEvent('message', { data, ports, origin: globalThis.origin, source: from && client(from) }));
    },
  };
  host.news((kind, ...args) => news[kind](...args));
  return made;
})
