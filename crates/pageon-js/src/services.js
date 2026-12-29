// `navigator.locks`, `cookieStore` and `navigator.storage`: their classes and promises. The
// host (`dom/services.rs`) keeps the locks and the cookies. Evaluated on first use.
((host) => {
  const key = Symbol();
  const inner = new WeakMap();
  const guard = (k) => { if (k !== key) throw new TypeError('Illegal constructor'); };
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
  const usv = (v) => String(v).toWellFormed();
  const dict = (v, what) => {
    if (v == null) return {};
    if (typeof v !== 'object' && typeof v !== 'function') throw new TypeError(`${what} is not an object.`);
    return v;
  };

  // ----- Web Locks -----
  // The requests of this realm, by the host's number.
  const waiting = new Map();
  const news = {
    lock(id, what) {
      const r = waiting.get(id);
      if (!r) return;
      if (what === 'stolen') {
        waiting.delete(id);
        r.reject(new DOMException("Lock broken by another request with the 'steal' option.", 'AbortError'));
        return;
      }
      if (r.signal) r.signal.removeEventListener('abort', r.abort);
      if (what === 'busy') waiting.delete(id);
      const lock = what === 'granted' ? new Lock(key, r.name, r.mode) : null;
      const done = (settle) => (v) => {
        waiting.delete(id);
        if (lock) host.unlock(id);
        settle(v);
      };
      new Promise((resolve) => resolve(r.callback.call(undefined, lock))).then(done(r.resolve), done(r.reject));
    },
    cookies() {},
  };
  host.news((a, b) => (typeof a === 'number' ? news.lock(a, b) : news.cookies(a, b)));

  const Lock = finish(class Lock {
    constructor(k, name, mode) { guard(k); inner.set(this, { name, mode }); }
    get name() { return own(this).name; }
    get mode() { return own(this).mode; }
  });
  const refuse = (text) => new DOMException(`Failed to execute 'request' on 'LockManager': ${text}`, 'NotSupportedError');
  const usable = () => {
    if (!host.active()) throw new DOMException('The document is not fully active.', 'InvalidStateError');
    if (globalThis.origin === 'null') throw new DOMException('Access to the Locks API is denied in this context.', 'SecurityError');
  };
  const LockManager = finish(class LockManager {
    constructor(k) { guard(k); inner.set(this, true); }
    async request(name, options, callback) {
      own(this);
      if (arguments.length < 2) throw new TypeError(`Failed to execute 'request' on 'LockManager': 2 arguments required, but only ${arguments.length} present.`);
      if (arguments.length === 2) { callback = options; options = undefined; }
      name = String(name);
      const o = dict(options, 'The options');
      const ifAvailable = !!o.ifAvailable;
      const mode = o.mode === undefined ? 'exclusive' : String(o.mode);
      if (mode !== 'exclusive' && mode !== 'shared') throw new TypeError(`Failed to execute 'request' on 'LockManager': The provided value '${mode}' is not a valid enum value of type LockMode.`);
      const signal = o.signal;
      if (signal !== undefined && !(signal instanceof AbortSignal)) throw new TypeError("Failed to execute 'request' on 'LockManager': member signal is not of type AbortSignal.");
      const steal = !!o.steal;
      if (typeof callback !== 'function') throw new TypeError("Failed to execute 'request' on 'LockManager': The callback is not a function.");
      usable();
      if (name.startsWith('-')) throw refuse("Names cannot start with '-'.");
      if (steal && ifAvailable) throw refuse("The 'steal' and 'ifAvailable' options cannot be used together.");
      if (steal && mode !== 'exclusive') throw refuse("The 'steal' option may only be used with 'exclusive' locks.");
      if (signal && (steal || ifAvailable)) throw refuse("The 'signal' option cannot be used with 'steal' or 'ifAvailable'.");
      if (signal) signal.throwIfAborted();
      const id = host.lock(name, mode === 'shared', ifAvailable, steal);
      if (!id) throw new QuotaExceededError('Too many locks are held or asked for.');
      return new Promise((resolve, reject) => {
        const abort = () => {
          waiting.delete(id);
          host.unlock(id);
          reject(signal.reason);
        };
        waiting.set(id, { name, mode, callback, signal, abort, resolve, reject });
        if (signal) signal.addEventListener('abort', abort, { once: true });
      });
    }
    async query() {
      own(this);
      usable();
      const all = host.locks();
      const list = (held) => all.filter((l) => l[0] === held)
        .map(([, name, shared, clientId]) => ({ name, mode: shared ? 'shared' : 'exclusive', clientId }));
      return { held: list(true), pending: list(false) };
    }
  });

  // ----- Storage -----
  const allowed = async (f) => {
    try { return f(); } catch { throw new TypeError('Storage is not available in this context.'); }
  };
  const StorageManager = finish(class StorageManager {
    constructor(k) { guard(k); inner.set(this, true); }
    async estimate() {
      own(this);
      // Databases are kept by a task after their transactions.
      await new Promise((resolve) => setTimeout(resolve, 0));
      const [indexedDB, databases] = await allowed(host.usage);
      const caches = host.caches.bytes;
      const usageDetails = {};
      if (indexedDB) usageDetails.indexedDB = indexedDB;
      if (caches) usageDetails.caches = caches;
      return { quota: databases + host.caches.most, usage: indexedDB + caches, usageDetails };
    }
    // What a site stores ends with the session: nothing is persistent.
    async persisted() {
      own(this);
      await allowed(host.usage);
      return false;
    }
    async persist() { return this.persisted(); }
  });
  // Only a document can ask.
  if (!globalThis.Document) delete StorageManager.prototype.persist;

  // ----- Cookie Store -----
  const cookies = () => {
    const [name, all] = [[], host.cookies()];
    for (let i = 0; i < all.length; i += 2) name.push({ name: all[i], value: all[i + 1] });
    return name;
  };
  const trim = (s) => s.replace(/^[\t ]+|[\t ]+$/g, '');
  const bytes = (s) => new TextEncoder().encode(s).length;
  const bad = (method, text) => new TypeError(`Failed to execute '${method}' on 'CookieStore': ${text}`);
  // The query of `get` and `getAll`: a name, or options.
  const query = (method, args) => {
    const [q] = args;
    if (args.length && typeof q !== 'object' && q != null) return trim(usv(q));
    const o = dict(q, 'The options');
    const name = o.name === undefined ? undefined : trim(usv(o.name));
    if (method === 'get' && name === undefined && o.url === undefined) throw bad(method, 'CookieStoreGetOptions must not be empty');
    if (o.url !== undefined) {
      const url = new URL(usv(o.url), document.baseURI);
      const here = new URL(location.href);
      url.hash = here.hash = '';
      if (url.href !== here.href) throw bad(method, 'URL must match the document URL');
    }
    return name;
  };
  // Cookie Store, "set a cookie": what is not a cookie of this page, or more than one
  // attribute, is refused before the cookie's text is made.
  const write = (method, c) => {
    const fail = (text) => { throw bad(method, text); };
    const part = (v, what) => {
      if (/[;\x00-\x08\x0a-\x1f\x7f]/.test(v)) fail(`Cookie ${what} contains a character that is not allowed`);
      return v;
    };
    const name = trim(part(c.name, 'name'));
    const value = trim(part(c.value, 'value'));
    if (name.includes('=')) fail("Cookie name cannot contain '='");
    if (!name) {
      if (value.includes('=')) fail("Cookie value cannot contain '=' if the name is empty");
      if (!value) fail('Cookie name and value both cannot be empty');
      if (/^__(host|secure|http|host-http)-/i.test(value)) fail('Cookie value cannot start with a reserved prefix if the name is empty');
    }
    if (/^__(host-)?http-/i.test(name)) fail('Cookie name has a prefix that scripts cannot use');
    if (bytes(name) + bytes(value) > 4096) fail('Cookie name and value are too long');
    const host_ = /^__host-/i.test(name);
    let text = `${name}=${value}`;
    if (c.domain != null) {
      const domain = part(c.domain, 'domain').toLowerCase();
      if (domain.startsWith('.')) fail("Cookie domain cannot start with '.'");
      if (host_) fail("Cookies with the '__Host-' prefix cannot have a domain");
      const here = location.hostname;
      if (domain !== here && !here.endsWith(`.${domain}`)) fail('Cookie domain must domain-match current host');
      if (!domain.includes('.') && domain !== here) fail('Cookie domain cannot be a public suffix');
      if (bytes(domain) > 1024) fail('Cookie domain is too long');
      text += `; Domain=${domain}`;
    }
    if (c.expires != null && c.maxAge != null) fail('expires and maxAge cannot both be given');
    if (c.expires != null) {
      const at = new Date(Math.min(c.expires, 8.64e15));
      text += `; Expires=${Number.isNaN(at.getTime()) || at.getTime() < 0 ? 'Thu, 01 Jan 1970 00:00:00 GMT' : at.toUTCString()}`;
    }
    if (c.maxAge != null) text += `; Max-Age=${Math.trunc(c.maxAge)}`;
    const path = part(c.path, 'path') || location.pathname.replace(/\/[^/]*$/, '') || '/';
    if (!path.startsWith('/')) fail("Cookie path must start with '/'");
    if (host_ && path !== '/') fail("Cookies with the '__Host-' prefix cannot have a non-'/' path");
    if (bytes(path) > 1024) fail('Cookie path is too long');
    text += `; Path=${path}; Secure; SameSite=${c.sameSite}`;
    if (c.partitioned) text += '; Partitioned';
    host.setCookie(text);
  };
  const number = (v, what) => {
    if (v == null) return null;
    v = Number(v);
    if (!Number.isFinite(v)) throw new TypeError(`The provided ${what} is not finite.`);
    return v;
  };
  const init = (method, args, needs) => {
    const o = args.length === 1 && needs.length > 0 && typeof args[0] !== 'string' ? dict(args[0], 'The cookie') : null;
    const given = o || Object.fromEntries(needs.map((n, i) => [n, args[i]]));
    if (!o && args.length < needs.length) throw bad(method, `${needs.length} arguments required, but only ${args.length} present.`);
    for (const n of needs) if (o && given[n] === undefined) throw bad(method, `required member ${n} is undefined.`);
    const sameSite = given.sameSite === undefined ? 'strict' : String(given.sameSite);
    if (!['strict', 'lax', 'none'].includes(sameSite)) throw bad(method, `The provided value '${sameSite}' is not a valid enum value of type CookieSameSite.`);
    return {
      name: usv(given.name),
      value: needs.includes('value') ? usv(given.value) : '',
      domain: given.domain == null ? null : usv(given.domain),
      path: given.path === undefined ? '/' : usv(given.path),
      expires: number(given.expires, 'expires'),
      maxAge: number(given.maxAge, 'maxAge'),
      sameSite,
      partitioned: !!given.partitioned,
    };
  };
  const denied = () => {
    if (globalThis.origin === 'null') throw new DOMException('Access to the CookieStore API is denied in this context.', 'SecurityError');
  };
  const services = { Lock, LockManager, locks: new LockManager(key), StorageManager, storage: new StorageManager(key) };
  if (!globalThis.Document) return services;

  const CookieStore = finish(class CookieStore extends EventTarget {
    constructor(k) { guard(k); super(); inner.set(this, { onchange: null, runs: null }); }
    async get(...args) {
      own(this);
      denied();
      if (!args.length) throw bad('get', '1 argument required, but only 0 present.');
      const name = query('get', args);
      return cookies().find((c) => name === undefined || c.name === name) ?? null;
    }
    async getAll(...args) {
      own(this);
      denied();
      const name = query('getAll', args);
      return cookies().filter((c) => name === undefined || c.name === name);
    }
    async set(...args) {
      own(this);
      denied();
      write('set', init('set', args, ['name', 'value']));
    }
    async delete(...args) {
      own(this);
      denied();
      const c = init('delete', args, ['name']);
      // A cookie without a name needs a value to be one.
      write('delete', { ...c, value: trim(c.name) ? '' : 'x', expires: null, maxAge: 0 });
    }
    addEventListener(type, ...rest) {
      if (type === 'change') host.watchCookies();
      super.addEventListener(type, ...rest);
    }
    get onchange() { return own(this).onchange; }
    set onchange(f) {
      const o = own(this);
      o.onchange = typeof f === 'function' || (typeof f === 'object' && f) ? f : null;
      // Its place among the listeners is where it is first set.
      if (o.onchange && !o.runs) {
        o.runs = (e) => (typeof o.onchange === 'function' ? o.onchange.call(this, e) : undefined);
        this.addEventListener('change', o.runs);
      }
    }
  });
  const CookieChangeEvent = finish(class CookieChangeEvent extends Event {
    constructor(type, init = {}) {
      super(type, init);
      Object.setPrototypeOf(this, new.target.prototype);
      const list = (l) => Object.freeze(Array.from(l || [], (c) => ({ name: c.name, value: c.value })));
      inner.set(this, { changed: list(init.changed), deleted: list(init.deleted) });
    }
    get changed() { return own(this).changed; }
    get deleted() { return own(this).deleted; }
  });
  const cookieStore = new CookieStore(key);
  news.cookies = (set, gone) => {
    const changed = [];
    for (let i = 0; i < set.length; i += 2) changed.push({ name: set[i], value: set[i + 1] });
    const deleted = gone.map((name) => ({ name, value: undefined }));
    cookieStore.dispatchEvent(new CookieChangeEvent('change', { changed, deleted }));
  };
  return { ...services, CookieStore, CookieChangeEvent, cookieStore };
})
