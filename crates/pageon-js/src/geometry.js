// Geometry Interfaces: points, quads and matrices, evaluated on first use. A matrix keeps its
// 16 numbers in column order (m11, m12, …, m44), as `toFloat64Array()` returns them.
(() => {
  const NAMES = [1, 2, 3, 4].flatMap((c) => [1, 2, 3, 4].map((r) => `m${c}${r}`));
  const FLAT = { a: 'm11', b: 'm12', c: 'm21', d: 'm22', e: 'm41', f: 'm42' };
  const IDENTITY = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1];
  // Off these, a matrix is not 2D.
  const DEEP = [2, 3, 6, 7, 8, 9, 10, 11, 14, 15];
  const flat = (m) => DEEP.every((i) => m[i] === IDENTITY[i]);
  const num = (v, or) => (v === undefined ? or : Number(v));
  const rad = (deg) => (deg * Math.PI) / 180;
  const product = (a, b) => {
    const r = new Array(16);
    for (let c = 0; c < 4; c++) {
      for (let i = 0; i < 4; i++) {
        r[c * 4 + i] = a[i] * b[c * 4] + a[4 + i] * b[c * 4 + 1] + a[8 + i] * b[c * 4 + 2] + a[12 + i] * b[c * 4 + 3];
      }
    }
    return r;
  };
  const planar = (a, b, c, d, e, f) => [a, b, 0, 0, c, d, 0, 0, 0, 0, 1, 0, e, f, 0, 1];
  const moved = (x, y, z) => [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, x, y, z, 1];
  const scaled = (x, y, z) => [x, 0, 0, 0, 0, y, 0, 0, 0, 0, z, 0, 0, 0, 0, 1];
  const turned = (x, y, z, deg) => {
    const n = Math.hypot(x, y, z);
    if (!n) return IDENTITY;
    [x, y, z] = [x / n, y / n, z / n];
    const s = Math.sin(rad(deg));
    const c = Math.cos(rad(deg));
    const t = 1 - c;
    return [t * x * x + c, t * x * y + s * z, t * x * z - s * y, 0,
      t * x * y - s * z, t * y * y + c, t * y * z + s * x, 0,
      t * x * z + s * y, t * y * z - s * x, t * z * z + c, 0, 0, 0, 0, 1];
  };
  // Gauss-Jordan with partial pivoting; `null` for a singular matrix.
  const inverted = (m) => {
    const rows = [0, 1, 2, 3].map((r) => [0, 1, 2, 3].map((c) => m[c * 4 + r]).concat([0, 1, 2, 3].map((c) => +(c === r))));
    for (let c = 0; c < 4; c++) {
      let p = c;
      for (let r = c + 1; r < 4; r++) if (Math.abs(rows[r][c]) > Math.abs(rows[p][c])) p = r;
      const d = rows[p][c];
      if (!d || !Number.isFinite(d)) return null;
      [rows[c], rows[p]] = [rows[p], rows[c]];
      rows[c] = rows[c].map((v) => v / d);
      for (let r = 0; r < 4; r++) {
        const k = rows[r][c];
        if (r !== c && k) rows[r] = rows[r].map((v, i) => v - k * rows[c][i]);
      }
    }
    return NAMES.map((_, i) => rows[i % 4][4 + (i >> 2)]);
  };

  // ----- CSS transform lists, in absolute units -----
  const LENGTH = { px: 1, in: 96, cm: 96 / 2.54, mm: 9.6 / 2.54, q: 2.4 / 2.54, pt: 4 / 3, pc: 16 };
  const ANGLE = { deg: 1, grad: 0.9, rad: 180 / Math.PI, turn: 360 };
  const bad = (text) => { throw new DOMException(`Failed to parse '${text}'.`, 'SyntaxError'); };
  const parsed = (text) => {
    const list = text.trim();
    let m = IDENTITY;
    let deep = false;
    if (list === '' || list.toLowerCase() === 'none') return [m, true];
    let rest = list;
    while (rest) {
      const call = /^([a-z]+(?:3d)?)\(([^()]*)\)\s*/i.exec(rest);
      if (!call) bad(text);
      rest = rest.slice(call[0].length);
      const name = call[1].toLowerCase();
      const args = call[2].split(',').map((a) => {
        const v = /^\s*([-+]?(?:\d+\.?\d*|\.\d+)(?:e[-+]?\d+)?)([a-z%]*)\s*$/i.exec(a);
        return v ? [Number(v[1]), v[2].toLowerCase()] : bad(text);
      });
      const n = (i, or) => (i >= args.length ? or : args[i][1] ? bad(text) : args[i][0]);
      const len = (i, or) => {
        if (i >= args.length) return or;
        const [v, unit] = args[i];
        return unit in LENGTH ? v * LENGTH[unit] : v === 0 && !unit ? 0 : bad(text);
      };
      const deg = (i, or) => {
        if (i >= args.length) return or;
        const [v, unit] = args[i];
        return unit in ANGLE ? v * ANGLE[unit] : v === 0 && !unit ? 0 : bad(text);
      };
      const takes = (low, high = low) => { if (args.length < low || args.length > high) bad(text); };
      const skew = (x, y) => planar(1, Math.tan(rad(y)), Math.tan(rad(x)), 1, 0, 0);
      const f = {
        matrix: () => (takes(6), planar(...args.map((_, i) => n(i)))),
        matrix3d: () => (takes(16), args.map((_, i) => n(i))),
        translate: () => (takes(1, 2), moved(len(0), len(1, 0), 0)),
        translatex: () => (takes(1), moved(len(0), 0, 0)),
        translatey: () => (takes(1), moved(0, len(0), 0)),
        translatez: () => (takes(1), moved(0, 0, len(0))),
        translate3d: () => (takes(3), moved(len(0), len(1), len(2))),
        scale: () => (takes(1, 2), scaled(n(0), n(1, n(0)), 1)),
        scalex: () => (takes(1), scaled(n(0), 1, 1)),
        scaley: () => (takes(1), scaled(1, n(0), 1)),
        scalez: () => (takes(1), scaled(1, 1, n(0))),
        scale3d: () => (takes(3), scaled(n(0), n(1), n(2))),
        rotate: () => (takes(1), turned(0, 0, 1, deg(0))),
        rotatex: () => (takes(1), turned(1, 0, 0, deg(0))),
        rotatey: () => (takes(1), turned(0, 1, 0, deg(0))),
        rotatez: () => (takes(1), turned(0, 0, 1, deg(0))),
        rotate3d: () => (takes(4), turned(n(0), n(1), n(2), deg(3))),
        skew: () => (takes(1, 2), skew(deg(0), deg(1, 0))),
        skewx: () => (takes(1), skew(deg(0), 0)),
        skewy: () => (takes(1), skew(0, deg(0))),
        perspective: () => (takes(1), Object.assign([...IDENTITY], { 11: -1 / Math.max(len(0), 1) })),
      };
      if (!Object.hasOwn(f, name)) bad(text);
      m = product(m, f[name]());
      deep ||= /3d$|z$|^rotate[xy]$|^perspective$/.test(name);
    }
    return [m, !deep];
  };

  // ----- Points -----
  const tag = (C) => Object.defineProperty(C.prototype, Symbol.toStringTag, { value: C.name, configurable: true });
  const point = (p) => [num(p.x, 0), num(p.y, 0), num(p.z, 0), num(p.w, 1)];
  class DOMPointReadOnly {
    #v;
    constructor(x, y, z, w) { this.#v = point({ x, y, z, w }); }
    static fromPoint(p) { return new this(...point(p ?? {})); }
    get x() { return this.#v[0]; }
    get y() { return this.#v[1]; }
    get z() { return this.#v[2]; }
    get w() { return this.#v[3]; }
    matrixTransform(m) { return DOMMatrixReadOnly.fromMatrix(m).transformPoint(this); }
    toJSON() { return { x: this.x, y: this.y, z: this.z, w: this.w }; }
    static set(p, i, v) { p.#v[i] = Number(v); }
  }
  const setPoint = DOMPointReadOnly.set;
  delete DOMPointReadOnly.set;
  class DOMPoint extends DOMPointReadOnly {}
  ['x', 'y', 'z', 'w'].forEach((k, i) => {
    const { get } = Object.getOwnPropertyDescriptor(DOMPointReadOnly.prototype, k);
    Object.defineProperty(DOMPoint.prototype, k, { get, set(v) { setPoint(this, i, v); }, configurable: true, enumerable: true });
  });
  class DOMQuad {
    #p;
    constructor(...p) { this.#p = [0, 1, 2, 3].map((i) => DOMPoint.fromPoint(p[i])); }
    static fromRect(r = {}) {
      const [x, y, w, h] = [num(r.x, 0), num(r.y, 0), num(r.width, 0), num(r.height, 0)];
      return new DOMQuad({ x, y }, { x: x + w, y }, { x: x + w, y: y + h }, { x, y: y + h });
    }
    static fromQuad(q = {}) { return new DOMQuad(q.p1, q.p2, q.p3, q.p4); }
    get p1() { return this.#p[0]; }
    get p2() { return this.#p[1]; }
    get p3() { return this.#p[2]; }
    get p4() { return this.#p[3]; }
    getBounds() {
      const [xs, ys] = [this.#p.map((p) => p.x), this.#p.map((p) => p.y)];
      const [x, y] = [Math.min(...xs), Math.min(...ys)];
      return new DOMRect(x, y, Math.max(...xs) - x, Math.max(...ys) - y);
    }
    toJSON() { return { p1: this.p1, p2: this.p2, p3: this.p3, p4: this.p4 }; }
  }

  // ----- Matrices -----
  const fromInit = (o) => {
    o = o ?? {};
    const m = NAMES.map((k, i) => num(o[k], IDENTITY[i]));
    for (const [short, long] of Object.entries(FLAT)) {
      if (o[short] === undefined) continue;
      const v = Number(o[short]);
      if (o[long] !== undefined && !Object.is(Number(o[long]), v) && !(v === 0 && Number(o[long]) === 0)) {
        throw new TypeError(`The '${short}' property should equal the '${long}' property.`);
      }
      m[NAMES.indexOf(long)] = v;
    }
    if (o.is2D === true && !flat(m)) throw new TypeError('The is2D member is set to true but the matrix is a 3D matrix.');
    return [m, o.is2D === undefined ? flat(m) : !!o.is2D];
  };
  const fromNumbers = (list) => {
    const m = Array.from(list, Number);
    if (m.length === 6) return [planar(...m), true];
    if (m.length === 16) return [m, false];
    throw new TypeError("The sequence must contain 6 elements for a 2D matrix or 16 elements for a 3D matrix.");
  };
  let read;
  let write;
  const make = (C, [m, two]) => write(new C(), m, two);
  class DOMMatrixReadOnly {
    #m = IDENTITY;
    #two = true;
    constructor(init) {
      if (init === undefined) return;
      [this.#m, this.#two] = typeof init === 'object' && init !== null && Symbol.iterator in init
        ? fromNumbers(init)
        : parsed(String(init));
    }
    static {
      read = (o) => [o.#m, o.#two];
      write = (o, m, two) => { o.#m = m; o.#two = two; return o; };
    }
    static fromMatrix(o) { return make(this, fromInit(o)); }
    static fromFloat32Array(a) { return make(this, fromNumbers(a)); }
    static fromFloat64Array(a) { return make(this, fromNumbers(a)); }
    get is2D() { return this.#two; }
    get isIdentity() { return this.#m.every((v, i) => v === IDENTITY[i]); }
    translate(...a) { return DOMMatrix.fromMatrix(this).translateSelf(...a); }
    scale(...a) { return DOMMatrix.fromMatrix(this).scaleSelf(...a); }
    scaleNonUniform(x = 1, y = 1) { return DOMMatrix.fromMatrix(this).scaleSelf(x, y); }
    scale3d(...a) { return DOMMatrix.fromMatrix(this).scale3dSelf(...a); }
    rotate(...a) { return DOMMatrix.fromMatrix(this).rotateSelf(...a); }
    rotateFromVector(...a) { return DOMMatrix.fromMatrix(this).rotateFromVectorSelf(...a); }
    rotateAxisAngle(...a) { return DOMMatrix.fromMatrix(this).rotateAxisAngleSelf(...a); }
    skewX(...a) { return DOMMatrix.fromMatrix(this).skewXSelf(...a); }
    skewY(...a) { return DOMMatrix.fromMatrix(this).skewYSelf(...a); }
    multiply(o) { return DOMMatrix.fromMatrix(this).multiplySelf(o); }
    flipX() { return make(DOMMatrix, [product(this.#m, scaled(-1, 1, 1)), this.#two]); }
    flipY() { return make(DOMMatrix, [product(this.#m, scaled(1, -1, 1)), this.#two]); }
    inverse() { return DOMMatrix.fromMatrix(this).invertSelf(); }
    transformPoint(p) {
      const v = point(p ?? {});
      const m = this.#m;
      return new DOMPoint(...[0, 1, 2, 3].map((r) => m[r] * v[0] + m[4 + r] * v[1] + m[8 + r] * v[2] + m[12 + r] * v[3]));
    }
    toFloat32Array() { return new Float32Array(this.#m); }
    toFloat64Array() { return new Float64Array(this.#m); }
    toString() {
      if (!this.#m.every(Number.isFinite)) throw new DOMException('The matrix has non-finite values.', 'InvalidStateError');
      return this.#two
        ? `matrix(${Object.keys(FLAT).map((k) => this[k]).join(', ')})`
        : `matrix3d(${this.#m.join(', ')})`;
    }
    toJSON() {
      const o = {};
      for (const k of [...Object.keys(FLAT), ...NAMES, 'is2D', 'isIdentity']) o[k] = this[k];
      return o;
    }
  }
  const by = (o, m, two = true) => { const [a, t] = read(o); return write(o, product(a, m), t && two); };
  class DOMMatrix extends DOMMatrixReadOnly {
    multiplySelf(o) { const [m, two] = fromInit(o); return by(this, m, two); }
    preMultiplySelf(o) { const [m, two] = fromInit(o); const [a, t] = read(this); return write(this, product(m, a), t && two); }
    translateSelf(x, y, z) { z = num(z, 0); return by(this, moved(num(x, 0), num(y, 0), z), z === 0); }
    scaleSelf(x, y, z, ox, oy, oz) {
      x = num(x, 1); z = num(z, 1); oz = num(oz, 0);
      this.translateSelf(ox, oy, oz);
      by(this, scaled(x, num(y, x), z), z === 1);
      return this.translateSelf(-num(ox, 0), -num(oy, 0), -oz);
    }
    scale3dSelf(s, ox, oy, oz) { s = num(s, 1); return this.scaleSelf(s, s, s, ox, oy, oz); }
    rotateSelf(x, y, z) {
      x = num(x, 0);
      if (y === undefined && z === undefined) [x, y, z] = [0, 0, x];
      y = num(y, 0); z = num(z, 0);
      const two = x === 0 && y === 0;
      return by(by(by(this, turned(0, 0, 1, z)), turned(0, 1, 0, y), two), turned(1, 0, 0, x), two);
    }
    rotateFromVectorSelf(x, y) { return by(this, turned(0, 0, 1, (Math.atan2(num(y, 0), num(x, 0)) * 180) / Math.PI)); }
    rotateAxisAngleSelf(x, y, z, deg) { x = num(x, 0); y = num(y, 0); return by(this, turned(x, y, num(z, 0), num(deg, 0)), x === 0 && y === 0); }
    skewXSelf(deg) { return by(this, planar(1, 0, Math.tan(rad(num(deg, 0))), 1, 0, 0)); }
    skewYSelf(deg) { return by(this, planar(1, Math.tan(rad(num(deg, 0))), 0, 1, 0, 0)); }
    invertSelf() {
      const [a, two] = read(this);
      const m = inverted(a);
      return m ? write(this, m, two) : write(this, new Array(16).fill(NaN), false);
    }
    setMatrixValue(text) { return write(this, ...parsed(String(text))); }
  }
  const alias = (k, i) => {
    const get = function () { return read(this)[0][i]; };
    const deep = DEEP.includes(i);
    const set = function (v) {
      const [a, two] = read(this);
      const m = [...a];
      m[i] = Number(v);
      write(this, m, two && !(deep && m[i] !== IDENTITY[i]));
    };
    Object.defineProperty(DOMMatrixReadOnly.prototype, k, { get, configurable: true, enumerable: true });
    Object.defineProperty(DOMMatrix.prototype, k, { get, set, configurable: true, enumerable: true });
  };
  NAMES.forEach(alias);
  for (const [short, long] of Object.entries(FLAT)) alias(short, NAMES.indexOf(long));

  const all = { DOMPointReadOnly, DOMPoint, DOMQuad, DOMMatrixReadOnly, DOMMatrix };
  for (const C of Object.values(all)) tag(C);
  return { ...all, WebKitCSSMatrix: DOMMatrix, SVGMatrix: DOMMatrix, SVGPoint: DOMPoint };
})()
