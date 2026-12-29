// Values of IndexedDB as Playwright writes them into a storage state
// (`utilityScriptSerializers.ts`): plain JSON where that says it all, else tagged. Runs in a
// context of its own, which no page can reach.
(() => {
  const { toString } = Object.prototype;
  const KINDS = {
    Int8Array: 'i8', Uint8Array: 'ui8', Uint8ClampedArray: 'ui8c', Int16Array: 'i16', Uint16Array: 'ui16', Int32Array: 'i32', Uint32Array: 'ui32',
    Float16Array: 'f16', Float32Array: 'f32', Float64Array: 'f64', BigInt64Array: 'bi64', BigUint64Array: 'bui64',
  };
  const ARRAYS = Object.setPrototypeOf(Object.fromEntries(Object.entries(KINDS).map(([name, kind]) => [kind, globalThis[name]])), null);
  const base64 = (buffer, from, length) => new Uint8Array(buffer, from, length).toBase64();
  // JSON says it all: also that no object is there twice.
  const plain = (v, seen) => {
    if (v === null || typeof v === 'string' || typeof v === 'boolean') return true;
    if (typeof v === 'number') return Number.isFinite(v) && !Object.is(v, -0);
    if (typeof v !== 'object' || seen.has(v)) return false;
    seen.add(v);
    if (Array.isArray(v)) {
      const names = Object.keys(v);
      return names.length === v.length && v.every((x) => plain(x, seen));
    }
    return Object.getPrototypeOf(v) === Object.prototype && toString.call(v) === '[object Object]' && !Object.hasOwn(v, 'toJSON') && Object.values(v).every((x) => plain(x, seen));
  };
  const tagged = (v, seen) => {
    if (v === undefined || v === null) return { v: String(v) };
    if (typeof v === 'number') return Number.isFinite(v) && !Object.is(v, -0) ? v : { v: Object.is(v, -0) ? '-0' : String(v) };
    if (typeof v === 'bigint') return { bi: String(v) };
    if (typeof v !== 'object') return v;
    if (seen.has(v)) return { ref: seen.get(v) };
    if (v instanceof Date) return { d: v.toJSON() };
    if (v instanceof RegExp) return { r: { p: v.source, f: v.flags } };
    if (v instanceof Error) return { e: { n: v.name, m: v.message, s: v.stack ?? '' } };
    if (v instanceof ArrayBuffer) return { ab: { b: base64(v) } };
    if (ArrayBuffer.isView(v)) {
      const k = KINDS[v.constructor.name];
      if (!k) throw new TypeError('no place in the format');
      return { ta: { b: base64(v.buffer, v.byteOffset, v.byteLength), k } };
    }
    seen.set(v, seen.size + 1);
    if (v instanceof Map) return ['m', ...[...v].flatMap(([k, x]) => [tagged(k, seen), tagged(x, seen)])];
    if (v instanceof Set) return ['s', ...[...v].map((x) => tagged(x, seen))];
    if (Array.isArray(v)) return ['a', ...Array.from(v, (x) => tagged(x, seen))];
    if (toString.call(v) !== '[object Object]') throw new TypeError('no place in the format');
    return ['o', ...Object.entries(v).flatMap(([k, x]) => [k, tagged(x, seen)])];
  };
  const MAKE = { __proto__: null, a: () => [], o: () => ({}), m: () => new Map(), s: () => new Set() };
  const set = (o, k, value) => Object.defineProperty(o, k, { value, writable: true, enumerable: true, configurable: true });
  const read = (v, seen) => {
    if (Array.isArray(v)) {
      const [tag, ...all] = v;
      const made = MAKE[tag]?.();
      if (!made) throw new TypeError('unknown tag');
      seen.set(seen.size + 1, made);
      if (tag === 'a') for (const x of all) made.push(read(x, seen));
      if (tag === 's') for (const x of all) made.add(read(x, seen));
      for (let i = 0; tag === 'o' && i < all.length; i += 2) set(made, String(all[i]), read(all[i + 1], seen));
      for (let i = 0; tag === 'm' && i < all.length; i += 2) made.set(read(all[i], seen), read(all[i + 1], seen));
      return made;
    }
    if (v === null || typeof v !== 'object') return v;
    // As Playwright wrote them before 1.66.
    if ('a' in v) {
      const made = [];
      seen.set(v.id, made);
      for (const x of v.a) made.push(read(x, seen));
      return made;
    }
    if ('o' in v) {
      const made = {};
      seen.set(v.id, made);
      for (const { k, v: x } of v.o) set(made, k, read(x, seen));
      return made;
    }
    if ('ref' in v) return seen.get(v.ref);
    if ('v' in v) return { undefined: undefined, null: null, NaN: NaN, Infinity: Infinity, '-Infinity': -Infinity, '-0': -0 }[v.v];
    if ('d' in v) return new Date(v.d);
    if ('u' in v) return v.u;
    if ('bi' in v) return BigInt(v.bi);
    if ('r' in v) return new RegExp(v.r.p, v.r.f);
    if ('e' in v) return Object.assign(new Error(v.e.m), { name: v.e.n, stack: v.e.s });
    if ('ab' in v) return Uint8Array.fromBase64(v.ab.b).buffer;
    if ('ta' in v) return new ARRAYS[v.ta.k](Uint8Array.fromBase64(v.ta.b).buffer);
    throw new TypeError('unknown value');
  };
  return {
    // `p…` plain JSON, `t…` tagged.
    pack: (v) => (plain(v, new Set()) ? `p${JSON.stringify(v)}` : `t${JSON.stringify(tagged(v, new Map()))}`),
    unpack: (text) => (text[0] === 'p' ? JSON.parse(text.slice(1)) : read(JSON.parse(text.slice(1)), new Map())),
  };
})()
