// Platform APIs that are script on the virtual clock: Web Animations (timing, events and
// promises; styles show where an animation ends, as those of style sheets do), media text tracks, the Prioritized
// Task Scheduling API, the animated attributes of SVG elements (never animated), Cache Storage, and navigator.sendBeacon (a POST through the page's own fetch, so the egress policy,
// guard and recording see it like any write), clipboard items, and names that scripts use without
// asking (touch events, `MediaError`). Evaluated on first use: the prelude installs
// stubs that call it with the page's original fetch.
((fetch, svg, cached, animated, beacon, clip) => {
  const define = (o, name, value) =>
    Object.defineProperty(o, name, { value, writable: true, configurable: true, enumerable: false });
  const hidden = (o, values) => {
    for (const [k, v] of Object.entries(values)) define(o, k, v);
  };

  // A listener list for objects that are not native event targets.
  const listening = {
    addEventListener(type, cb, opts) {
      if (!cb) return;
      const once = typeof opts === 'object' && opts !== null && !!opts.once;
      const list = this.__listeners.get(type) || [];
      if (!list.some((l) => l.cb === cb)) list.push({ cb, once });
      this.__listeners.set(type, list);
    },
    removeEventListener(type, cb) {
      const list = this.__listeners.get(type);
      if (list) this.__listeners.set(type, list.filter((l) => l.cb !== cb));
    },
    dispatchEvent(event) {
      Object.defineProperty(event, 'target', { value: this, configurable: true });
      Object.defineProperty(event, 'currentTarget', { value: this, configurable: true });
      const handler = this['on' + event.type];
      const list = [...(this.__listeners.get(event.type) || [])];
      if (typeof handler === 'function') list.unshift({ cb: handler, once: false });
      for (const l of list) {
        if (l.once) this.removeEventListener(event.type, l.cb);
        try {
          if (typeof l.cb === 'function') l.cb.call(this, event);
          else if (l.cb && typeof l.cb.handleEvent === 'function') l.cb.handleEvent(event);
        } catch (e) {
          queueMicrotask(() => { throw e; });
        }
      }
      return !event.defaultPrevented;
    },
  };

  const later = (f) => setTimeout(f, 0);
  const illegal = () => { throw new TypeError('Illegal constructor'); };

  // ----- Web Animations -----
  if (globalThis.Element && globalThis.Document && globalThis.performance) {
    const timing = (t) => {
      if (typeof t === 'number') t = { duration: t };
      t = t || {};
      const r = {
        delay: Number(t.delay) || 0,
        endDelay: Number(t.endDelay) || 0,
        fill: t.fill || 'auto',
        iterationStart: Number(t.iterationStart) || 0,
        iterations: t.iterations === undefined ? 1 : Number(t.iterations),
        duration: t.duration === undefined || t.duration === 'auto' ? 'auto' : Number(t.duration),
        direction: t.direction || 'normal',
        easing: t.easing || 'linear',
      };
      if (!(r.iterations >= 0)) throw new TypeError('iterationCount must be non-negative.');
      if (r.duration !== 'auto' && !(r.duration >= 0)) throw new TypeError('duration must be non-negative or auto.');
      return r;
    };
    const active = (t) => (t.duration === 'auto' ? 0 : t.duration) * t.iterations || 0;
    const endOf = (t) => Math.max(t.delay + active(t) + t.endDelay, 0);
    const frames = (k) => {
      if (k == null) return [];
      if (Array.isArray(k)) return k.map((f) => ({ offset: null, easing: 'linear', composite: 'auto', ...f }));
      if (typeof k !== 'object') throw new TypeError('Keyframes must be an object or an array.');
      const props = Object.keys(k).filter((p) => !['offset', 'easing', 'composite'].includes(p));
      const n = Math.max(1, ...props.map((p) => (Array.isArray(k[p]) ? k[p].length : 1)));
      return Array.from({ length: n }, (_, i) => {
        const f = { offset: null, easing: 'linear', composite: 'auto' };
        for (const p of props) {
          const v = Array.isArray(k[p]) ? k[p][i] : i === n - 1 ? k[p] : undefined;
          if (v !== undefined) f[p] = String(v);
        }
        return f;
      });
    };

    class AnimationTimeline {
      get currentTime() { return performance.now(); }
    }
    class DocumentTimeline extends AnimationTimeline {
      constructor(options = {}) { super(); define(this, '__origin', Number(options.originTime) || 0); }
      get currentTime() { return performance.now() - this.__origin; }
    }
    const timeline = new DocumentTimeline();
    const live = new Set();

    const css = (k) => k === 'cssFloat' ? 'float' : k === 'cssOffset' ? 'offset'
      : k.startsWith('--') ? k : k.replace(/[A-Z]/g, (c) => '-' + c.toLowerCase());
    // What a keyframe declares; the first or last of several, only when it is at the very start
    // or end: what a frame leaves out is the element's own style.
    const declares = (fs, last) => {
      const f = fs[last ? fs.length - 1 : 0];
      if (!f || (last ? (f.offset ?? 1) < 1 : fs.length < 2 || (f.offset ?? 0) > 0)) return '';
      let out = '';
      for (const [k, v] of Object.entries(f)) {
        if (!['offset', 'computedOffset', 'easing', 'composite'].includes(k)) out += `${css(k)}:${v};`;
      }
      return out;
    };
    // What an animation gives its element: where it ends if it stays there, or where it is
    // paused.
    const gives = (a) => {
      const e = a.__effect;
      if (!e || e.pseudoElement) return '';
      const t = e.__timing;
      const length = active(t);
      const back = t.fill === 'backwards' || t.fill === 'both';
      const on = t.fill === 'forwards' || t.fill === 'both';
      let end = a.__rate >= 0;
      if (a.__state === 'paused') {
        const at = a.currentTime - t.delay;
        if (at < 0 ? !back : at >= length && !on) return '';
        end = at >= length || at * 2 >= length;
      } else if (end ? !on || length === Infinity : !back) {
        return '';
      }
      const turn = end ? Math.max(Math.ceil(t.iterations) - 1, 0) : 0;
      const reversed = t.direction === 'reverse' || (t.direction === 'alternate' && turn % 2 === 1)
        || (t.direction === 'alternate-reverse' && turn % 2 === 0);
      return declares(e.__frames, end !== reversed);
    };
    // The animations of each element, and what it was given.
    const on = new WeakMap();
    const show = (target) => {
      const o = on.get(target);
      const text = [...o.all].map(gives).join('');
      if (text !== o.text) animated(target, o.text = text);
    };

    class AnimationEffect {
      constructor(t) { define(this, '__timing', timing(t)); define(this, '__animation', null); }
      getTiming() { return { ...this.__timing }; }
      updateTiming(t = {}) {
        define(this, '__timing', timing({ ...this.__timing, ...t }));
        if (this.__animation) this.__animation.__update();
      }
      getComputedTiming() {
        const t = this.__timing;
        const a = this.__animation;
        const local = a ? a.currentTime : null;
        const d = t.duration === 'auto' ? 0 : t.duration;
        let progress = null;
        let iteration = null;
        if (local !== null && local >= t.delay && local <= t.delay + active(t) && d > 0) {
          const p = (local - t.delay) / d + t.iterationStart;
          iteration = Math.min(Math.floor(p), t.iterations - 1);
          progress = Math.min(p - iteration, 1);
        }
        return { ...t, duration: d, activeDuration: active(t), endTime: endOf(t), localTime: local, progress, currentIteration: iteration };
      }
    }
    class KeyframeEffect extends AnimationEffect {
      constructor(target, keyframes, options) {
        super(options);
        this.target = target || null;
        this.pseudoElement = (options && options.pseudoElement) || null;
        this.composite = (options && options.composite) || 'replace';
        define(this, '__frames', frames(keyframes));
      }
      getKeyframes() { return this.__frames.map((f) => ({ ...f })); }
      setKeyframes(k) {
        define(this, '__frames', frames(k));
        if (this.__animation) this.__animation.__show();
      }
    }

    class AnimationPlaybackEvent extends Event {
      constructor(type, init = {}) {
        super(type, init);
        Object.setPrototypeOf(this, new.target.prototype);
        define(this, '__current', init.currentTime ?? null);
        define(this, '__timeline', init.timelineTime ?? null);
      }
      get currentTime() { return this.__current; }
      get timelineTime() { return this.__timeline; }
    }

    class Animation {
      constructor(effect = null, tl = timeline) {
        hidden(this, {
          __listeners: new Map(), __effect: null, __timeline: tl, __rate: 1, __hold: null,
          __start: null, __state: 'idle', __timer: null, __on: null,
        });
        this.id = '';
        this.onfinish = null;
        this.oncancel = null;
        this.onremove = null;
        this.replaceState = 'active';
        this.effect = effect;
        this.__promises();
      }
      __promises() {
        let resolve, reject;
        const p = new Promise((res, rej) => { resolve = res; reject = rej; });
        p.catch(() => {});
        hidden(this, { __finished: p, __resolve: resolve, __reject: reject });
      }
      get effect() { return this.__effect; }
      set effect(e) {
        define(this, '__effect', e || null);
        if (e) define(e, '__animation', this);
        this.__show();
      }
      // Gives the element what its animations give it now.
      __show() {
        const to = live.has(this) && this.__effect ? this.__effect.target : null;
        const from = this.__on;
        if (from && from !== to) {
          on.get(from).all.delete(this);
          show(from);
        }
        define(this, '__on', to);
        if (!to) return;
        if (!on.has(to)) on.set(to, { all: new Set(), text: '' });
        on.get(to).all.add(this);
        show(to);
      }
      get timeline() { return this.__timeline; }
      set timeline(t) {
        // No timeline holds the animation where it is.
        if (t == null) {
          if (this.__state === 'running') this.pause();
          return;
        }
        if (!(t instanceof AnimationTimeline)) throw new TypeError('timeline must be an AnimationTimeline.');
        define(this, '__timeline', t);
        this.__update();
      }
      get playState() { return this.__state; }
      get pending() { return false; }
      get ready() { return Promise.resolve(this); }
      get finished() { return this.__finished; }
      get playbackRate() { return this.__rate; }
      set playbackRate(r) { this.updatePlaybackRate(r); }
      get startTime() { return this.__state === 'running' || this.__state === 'finished' ? this.__start : null; }
      set startTime(t) {
        // Web Animations, "setting the start time of an animation": libraries re-time
        // a batch of animations to one shared instant this way.
        const prev = this.currentTime;
        if (t == null) {
          this.__clear();
          if (this.__state === 'running' || this.__state === 'finished') {
            if (this.__state === 'finished') this.__promises();
            define(this, '__hold', prev);
            define(this, '__state', prev === null ? 'idle' : 'paused');
          }
          return;
        }
        t = Number(t);
        if (!Number.isFinite(t)) throw new TypeError('startTime must be a finite number.');
        if (this.__state === 'finished') {
          // Still past its end: it stays finished, with the same promise and no second event.
          const cur = (this.__timeline.currentTime - t) * this.__rate;
          if (this.__rate > 0 ? cur >= this.__end() : this.__rate < 0 && cur <= 0) {
            define(this, '__start', t);
            return;
          }
          this.__promises();
        }
        define(this, '__start', t);
        define(this, '__hold', this.__rate ? null : prev);
        define(this, '__state', 'running');
        live.add(this);
        this.__update();
      }
      get currentTime() {
        if (this.__state === 'idle') return null;
        if (this.__hold !== null) return this.__hold;
        return (this.__timeline.currentTime - this.__start) * this.__rate;
      }
      set currentTime(t) {
        if (t === null) throw new TypeError('currentTime cannot be null.');
        t = Number(t);
        if (this.__state === 'running') define(this, '__start', this.__timeline.currentTime - t / this.__rate);
        else define(this, '__hold', t);
        if (this.__state === 'idle' || this.__state === 'finished') {
          define(this, '__state', 'paused');
          define(this, '__hold', t);
        }
        this.__update();
      }
      __end() { return this.__effect ? endOf(this.__effect.__timing) : 0; }
      __clear() {
        if (this.__timer !== null) clearTimeout(this.__timer);
        define(this, '__timer', null);
      }
      __update() {
        this.__show();
        this.__clear();
        if (this.__state !== 'running') return;
        const end = this.__end();
        const t = this.currentTime;
        if (this.__rate === 0 || (this.__rate > 0 && end === Infinity)) return;
        const left = this.__rate > 0 ? (end - t) / this.__rate : t / -this.__rate;
        define(this, '__timer', setTimeout(() => this.__finish(), Math.max(0, left)));
      }
      __finish() {
        this.__clear();
        const end = this.__end();
        define(this, '__hold', this.__rate >= 0 ? end : 0);
        if (this.__rate) define(this, '__start', this.__timeline.currentTime - this.__hold / this.__rate);
        define(this, '__state', 'finished');
        const fill = this.__effect ? this.__effect.__timing.fill : 'none';
        if (fill !== 'forwards' && fill !== 'both') live.delete(this);
        this.__show();
        this.__resolve(this);
        later(() => {
          if (this.__state !== 'finished') return;
          this.dispatchEvent(new AnimationPlaybackEvent('finish', {
            currentTime: this.currentTime, timelineTime: this.__timeline.currentTime,
          }));
        });
      }
      play() {
        const end = this.__end();
        let t = this.currentTime;
        if (this.__rate > 0 && (t === null || t >= end || t < 0)) t = 0;
        if (this.__rate < 0 && (t === null || t <= 0 || t > end)) {
          if (end === Infinity) throw new DOMException('Cannot play reversed Animation with infinite target effect end.', 'InvalidStateError');
          t = end;
        }
        if (this.__state === 'finished') this.__promises();
        define(this, '__start', this.__timeline.currentTime - (this.__rate ? t / this.__rate : 0));
        define(this, '__hold', this.__rate ? null : t);
        define(this, '__state', 'running');
        live.add(this);
        this.__update();
      }
      pause() {
        if (this.__state === 'paused') return;
        const t = this.currentTime ?? (this.__rate < 0 ? this.__end() : 0);
        this.__clear();
        if (this.__state === 'finished') this.__promises();
        define(this, '__hold', t);
        define(this, '__state', 'paused');
        live.add(this);
        this.__show();
      }
      finish() {
        const end = this.__end();
        if (this.__rate === 0 || (this.__rate > 0 && end === Infinity)) {
          throw new DOMException('Cannot finish Animation with a playbackRate of 0 or an infinite target effect end.', 'InvalidStateError');
        }
        this.__finish();
      }
      cancel() {
        if (this.__state === 'idle') return;
        this.__clear();
        define(this, '__state', 'idle');
        define(this, '__hold', null);
        define(this, '__start', null);
        live.delete(this);
        this.__show();
        this.__reject(new DOMException('The user aborted a request.', 'AbortError'));
        this.__promises();
        later(() => this.dispatchEvent(new AnimationPlaybackEvent('cancel', {
          currentTime: null, timelineTime: this.__timeline.currentTime,
        })));
      }
      reverse() {
        define(this, '__rate', -this.__rate);
        if (this.__state === 'running' && this.currentTime !== null) {
          this.updatePlaybackRate(this.__rate);
        } else {
          this.play();
        }
      }
      updatePlaybackRate(r) {
        const t = this.currentTime;
        define(this, '__rate', Number(r));
        if (this.__state === 'running' && t !== null) {
          define(this, '__start', this.__timeline.currentTime - (this.__rate ? t / this.__rate : 0));
          define(this, '__hold', this.__rate ? null : t);
        }
        this.__update();
      }
      persist() { this.replaceState = 'persisted'; }
      commitStyles() {
        const target = this.__effect && this.__effect.target;
        if (!target || !target.style) return;
        const given = document.createElement('i');
        given.style.cssText = gives(this) || declares(this.__effect.__frames, true);
        for (const k of given.style) target.style.setProperty(k, given.style.getPropertyValue(k));
      }
    }
    Object.assign(Animation.prototype, listening);

    const relevant = (a) => a.__state !== 'idle' && live.has(a);
    hidden(Element.prototype, {
      animate(keyframes, options) {
        const a = new Animation(new KeyframeEffect(this, keyframes, options), timeline);
        if (options && typeof options === 'object' && options.id) a.id = String(options.id);
        a.play();
        return a;
      },
      getAnimations(options) {
        const deep = !!(options && options.subtree);
        return [...live].filter((a) => {
          const t = a.__effect && a.__effect.target;
          return relevant(a) && t && (t === this || (deep && this.contains(t)));
        });
      },
    });
    hidden(Document.prototype, {
      getAnimations() { return [...live].filter(relevant); },
    });
    Object.defineProperty(Document.prototype, 'timeline', {
      get() { return timeline; }, configurable: true, enumerable: true,
    });
    // Animations of style sheets are not listed, so no object is one of these.
    class CSSAnimation extends Animation { constructor() { illegal(); } }
    class CSSTransition extends Animation { constructor() { illegal(); } }
    for (const C of [Animation, AnimationEffect, KeyframeEffect, AnimationTimeline, DocumentTimeline,
      AnimationPlaybackEvent, CSSAnimation, CSSTransition]) {
      define(globalThis, C.name, C);
    }
  }

  // ----- Clipboard items -----
  if (globalThis.Clipboard && globalThis.Blob) {
    const types = ['text/plain', 'text/html'];
    const items = new WeakMap();
    const refused = (message) => new DOMException(message, 'NotAllowedError');
    class ClipboardItem {
      constructor(data, options = {}) {
        if (data === null || typeof data !== 'object') {
          throw new TypeError("Failed to construct 'ClipboardItem': The provided value is not of type 'record'.");
        }
        const given = new Map(Object.entries(data));
        if (!given.size) throw new TypeError("Failed to construct 'ClipboardItem': Empty dictionary argument");
        for (const [type, value] of given) given.set(type, Promise.resolve(value));
        const style = options?.presentationStyle ?? 'unspecified';
        items.set(this, { given, types: Object.freeze([...given.keys()]), style: String(style) });
      }
      get types() { return items.get(this).types; }
      get presentationStyle() { return items.get(this).style; }
      async getType(type) {
        const value = items.get(this).given.get(String(type));
        if (!value) throw new DOMException('The type was not found', 'NotFoundError');
        const v = await value;
        return v instanceof Blob ? v : new Blob([String(v)], { type });
      }
      static supports(type) { return types.includes(String(type)); }
    }
    Object.defineProperty(ClipboardItem.prototype, Symbol.toStringTag, { value: 'ClipboardItem', configurable: true });
    define(globalThis, 'ClipboardItem', ClipboardItem);
    hidden(Clipboard.prototype, {
      async read() {
        const [text, html] = clip('read');
        const of = (type, s) => ({ [type]: new Blob([s], { type }) });
        return [new ClipboardItem({ ...of(types[0], text), ...(html === null ? {} : of(types[1], html)) })];
      },
      async write(data) {
        const list = [...data];
        if (!list.every((i) => items.has(i))) {
          throw new TypeError("Failed to execute 'write' on 'Clipboard': Failed to convert value to 'ClipboardItem'.");
        }
        clip('ask');
        if (!list.length) return;
        if (list.length > 1) throw refused('Support for multiple ClipboardItems is not implemented.');
        const [item] = list;
        const other = item.types.find((t) => !types.includes(t));
        if (other !== undefined) throw refused(`Type ${other} not supported on write.`);
        const [text, html] = await Promise.all(types.map(async (type) => {
          if (!item.types.includes(type)) return undefined;
          const blob = await item.getType(type);
          const is = blob.type.split(';')[0].trim();
          if (is !== type) throw refused(`Type ${type} does not match the blob's type ${is}`);
          return blob.text();
        }));
        // HTML alone: its text is what a plain field gets.
        clip('write', text ?? new DOMParser().parseFromString(html, 'text/html').body.textContent, html);
      },
    });
    for (const n of ['read', 'write']) Object.defineProperty(Clipboard.prototype, n, { enumerable: true });
  }

  // ----- Touch events -----
  // No input makes one, as on a desktop without a touch screen.
  if (globalThis.UIEvent) {
    const key = Symbol();
    class Touch {
      constructor(init) {
        if (!init || init.identifier === undefined || !(init.target instanceof EventTarget)) {
          throw new TypeError("Failed to construct 'Touch': 'identifier' and 'target' are required members of 'TouchInit'.");
        }
        this.identifier = Number(init.identifier) | 0;
        this.target = init.target;
        for (const k of ['screenX', 'screenY', 'clientX', 'clientY', 'pageX', 'pageY', 'radiusX', 'radiusY', 'rotationAngle', 'force']) {
          this[k] = Number(init[k]) || 0;
        }
      }
    }
    class TouchList {
      constructor(k, touches) {
        if (k !== key) illegal();
        touches.forEach((t, i) => { this[i] = t; });
        define(this, 'length', touches.length);
      }
      item(i) { return this[i] ?? null; }
    }
    define(TouchList.prototype, Symbol.iterator, Array.prototype[Symbol.iterator]);
    class TouchEvent extends UIEvent {
      constructor(type, init = {}) {
        super(type, init);
        Object.setPrototypeOf(this, new.target.prototype);
        for (const k of ['touches', 'targetTouches', 'changedTouches']) define(this, k, new TouchList(key, [...(init[k] || [])]));
        for (const k of ['altKey', 'metaKey', 'ctrlKey', 'shiftKey']) define(this, k, !!init[k]);
      }
    }
    for (const C of [Touch, TouchList, TouchEvent]) {
      Object.defineProperty(C.prototype, Symbol.toStringTag, { value: C.name, configurable: true });
      define(globalThis, C.name, C);
    }
  }

  // ----- Text tracks -----
  // A media element has no pipeline here, so a track only holds what script puts in it: players
  // add their caption tracks and listen for `change` while they set up.
  if (globalThis.HTMLMediaElement) {
    class MediaError { constructor() { illegal(); } }
    ['MEDIA_ERR_ABORTED', 'MEDIA_ERR_NETWORK', 'MEDIA_ERR_DECODE', 'MEDIA_ERR_SRC_NOT_SUPPORTED'].forEach((n, i) => {
      for (const o of [MediaError, MediaError.prototype]) Object.defineProperty(o, n, { value: i + 1, enumerable: true });
    });
    define(globalThis, 'MediaError', MediaError);
    const KINDS = ['subtitles', 'captions', 'descriptions', 'chapters', 'metadata'];
    const MODES = ['disabled', 'hidden', 'showing'];
    // An array-like, read-only view of `items`: indexed, iterable, with `length`.
    const view = (o, items) => new Proxy(o, {
      get(t, k) {
        if (k === 'length') return items.length;
        if (k === Symbol.iterator) return () => items[Symbol.iterator]();
        if (typeof k === 'string' && /^\d+$/.test(k)) return items[k];
        return Reflect.get(t, k);
      },
      has: (t, k) => k === 'length' || (typeof k === 'string' && /^\d+$/.test(k) ? k < items.length : k in t),
    });
    const fire = (list, type, track) => setTimeout(() => {
      const e = new Event(type);
      if (track) Object.defineProperty(e, 'track', { value: track, enumerable: true });
      list.dispatchEvent(e);
    }, 0);

    class TextTrackCue {
      constructor() { throw new TypeError('Illegal constructor'); }
    }
    Object.assign(TextTrackCue.prototype, listening);
    class VTTCue extends TextTrackCue {
      constructor(startTime, endTime, text) {
        if (arguments.length < 3) throw new TypeError('VTTCue needs a start time, an end time and a text.');
        const cue = Object.create(new.target.prototype);
        hidden(cue, { __listeners: new Map(), __track: null });
        Object.assign(cue, {
          id: '', startTime: Number(startTime), endTime: Number(endTime), text: String(text),
          pauseOnExit: false, onenter: null, onexit: null,
        });
        return cue;
      }
      get track() { return this.__track; }
    }
    class TextTrackCueList {
      constructor() { throw new TypeError('Illegal constructor'); }
      getCueById(id) { return [...this].find((c) => id !== '' && c.id === String(id)) || null; }
    }
    const cueList = (items) => view(Object.create(TextTrackCueList.prototype), items);

    class TextTrack {
      constructor() { throw new TypeError('Illegal constructor'); }
      get kind() { return this.__kind; }
      get label() { return this.__label; }
      get language() { return this.__language; }
      get id() { return ''; }
      get inBandMetadataTrackDispatchType() { return ''; }
      get mode() { return this.__mode; }
      set mode(m) {
        if (!MODES.includes(m) || m === this.__mode) return;
        define(this, '__mode', m);
        if (this.__list) fire(this.__list, 'change');
      }
      get cues() { return this.__mode === 'disabled' ? null : this.__view; }
      // Nothing plays, so no cue is ever active.
      get activeCues() { return this.__mode === 'disabled' ? null : this.__active; }
      addCue(cue) {
        if (!(cue instanceof TextTrackCue)) throw new TypeError('addCue needs a TextTrackCue.');
        if (cue.__track) cue.__track.removeCue(cue);
        const at = this.__cues.findIndex((c) => c.startTime > cue.startTime);
        this.__cues.splice(at < 0 ? this.__cues.length : at, 0, cue);
        define(cue, '__track', this);
      }
      removeCue(cue) {
        const at = this.__cues.indexOf(cue);
        if (at < 0) throw new DOMException('The cue is not in this track.', 'NotFoundError');
        this.__cues.splice(at, 1);
        define(cue, '__track', null);
      }
    }
    Object.assign(TextTrack.prototype, listening);
    TextTrack.prototype.oncuechange = null;

    class TextTrackList {
      constructor() { throw new TypeError('Illegal constructor'); }
      getTrackById() { return null; }
    }
    Object.assign(TextTrackList.prototype, listening);
    Object.assign(TextTrackList.prototype, { onchange: null, onaddtrack: null, onremovetrack: null });

    const make = (kind, label, language, mode, list) => {
      const cues = [];
      const t = Object.create(TextTrack.prototype);
      hidden(t, {
        __listeners: new Map(), __kind: kind, __label: String(label), __language: String(language),
        __mode: mode, __cues: cues, __view: cueList(cues), __active: cueList([]), __list: list,
      });
      return t;
    };
    const lists = new WeakMap();
    const listOf = (el) => {
      let l = lists.get(el);
      if (!l) {
        const o = Object.create(TextTrackList.prototype);
        hidden(o, { __listeners: new Map(), __tracks: [], __added: [] });
        l = view(o, o.__tracks);
        lists.set(el, l);
      }
      // A `<track>` child has a track too: listed first, never loaded.
      const marked = [...el.children].filter((c) => c.localName === 'track').map((c) => {
        const t = c.track;
        define(t, '__list', l);
        return t;
      });
      l.__tracks.splice(0, l.__tracks.length, ...marked, ...l.__added);
      return l;
    };
    Object.defineProperty(HTMLMediaElement.prototype, 'textTracks', {
      get() { return listOf(this); }, configurable: true, enumerable: true,
    });
    hidden(HTMLMediaElement.prototype, {
      addTextTrack(kind, label = '', language = '') {
        if (!KINDS.includes(kind)) {
          throw new TypeError(`The provided value '${kind}' is not a valid enum value of type TextTrackKind.`);
        }
        const list = listOf(this);
        const t = make(kind, label, language, 'hidden', list);
        list.__added.push(t);
        list.__tracks.push(t);
        fire(list, 'addtrack', t);
        return t;
      },
    });
    if (globalThis.HTMLTrackElement) {
      const kindOf = (el) => {
        const k = el.getAttribute('kind');
        return k === null || k === '' ? 'subtitles' : KINDS.includes(k.toLowerCase()) ? k.toLowerCase() : 'metadata';
      };
      const trackOf = new WeakMap();
      const accessor = (name, get, set) => Object.defineProperty(HTMLTrackElement.prototype, name, {
        get, set, configurable: true, enumerable: true,
      });
      accessor('track', function () {
        let t = trackOf.get(this);
        if (!t) {
          t = make(kindOf(this), this.getAttribute('label') || '', this.getAttribute('srclang') || '', 'disabled', null);
          trackOf.set(this, t);
        }
        return t;
      });
      accessor('kind', function () { return kindOf(this); }, function (v) { this.setAttribute('kind', v); });
      accessor('readyState', () => 0);
    }
    for (const C of [TextTrack, TextTrackList, TextTrackCue, TextTrackCueList, VTTCue]) {
      define(globalThis, C.name, C);
    }
  }

  // ----- Prioritized Task Scheduling -----
  if (globalThis.setTimeout && globalThis.AbortController) {
    const RANK = { 'user-blocking': 0, 'user-visible': 2, background: 4 };
    // Continuations of `yield` run before tasks of their priority.
    const queues = [[], [], [], [], [], []];
    let posted = false;
    const run = () => {
      posted = false;
      const q = queues.find((x) => x.length);
      if (q) q.shift()();
      if (queues.some((x) => x.length)) post();
    };
    let post;
    if (globalThis.MessageChannel) {
      const mc = new MessageChannel();
      mc.port1.onmessage = run;
      post = () => { if (!posted) { posted = true; mc.port2.postMessage(0); } };
    } else {
      post = () => { if (!posted) { posted = true; setTimeout(run, 0); } };
    }
    const check = (p) => {
      if (!(p in RANK)) throw new TypeError(`The provided value '${p}' is not a valid enum value of type TaskPriority.`);
      return p;
    };

    const TaskSignal = function TaskSignal() { throw new TypeError('Illegal constructor'); };
    TaskSignal.prototype = Object.create(AbortSignal.prototype, {
      constructor: { value: TaskSignal, writable: true, configurable: true },
      priority: { get() { return this.__priority; }, configurable: true, enumerable: true },
      onprioritychange: {
        get() { return this.__onchange || null; },
        set(f) {
          if (this.__onchange) this.removeEventListener('prioritychange', this.__onchange);
          define(this, '__onchange', typeof f === 'function' ? f : null);
          if (this.__onchange) this.addEventListener('prioritychange', this.__onchange);
        },
        configurable: true, enumerable: true,
      },
    });
    Object.setPrototypeOf(TaskSignal, AbortSignal);

    class TaskPriorityChangeEvent extends Event {
      constructor(type, init = {}) {
        super(type, init);
        Object.setPrototypeOf(this, new.target.prototype);
        define(this, '__previous', check(init.previousPriority));
      }
      get previousPriority() { return this.__previous; }
    }

    class TaskController extends AbortController {
      constructor(init = {}) {
        super();
        Object.setPrototypeOf(this, new.target.prototype);
        const s = this.signal;
        Object.setPrototypeOf(s, TaskSignal.prototype);
        define(s, '__priority', check((init && init.priority) || 'user-visible'));
        define(this, '__changing', false);
      }
      setPriority(p) {
        check(p);
        if (this.__changing) throw new DOMException('Priority change in progress.', 'NotAllowedError');
        const s = this.signal;
        if (s.__priority === p) return;
        const previous = s.__priority;
        define(s, '__priority', p);
        define(this, '__changing', true);
        try {
          s.dispatchEvent(new TaskPriorityChangeEvent('prioritychange', { previousPriority: previous }));
        } finally {
          define(this, '__changing', false);
        }
      }
    }

    class Scheduler {
      postTask(callback, options = {}) {
        if (typeof callback !== 'function') {
          return Promise.reject(new TypeError("Failed to execute 'postTask' on 'Scheduler': parameter 1 is not of type 'Function'."));
        }
        const signal = options.signal || null;
        let fixed;
        try {
          fixed = options.priority !== undefined ? check(options.priority) : null;
        } catch (e) {
          return Promise.reject(e);
        }
        if (signal && signal.aborted) return Promise.reject(signal.reason);
        return new Promise((resolve, reject) => {
          let done = false;
          let q = null;
          const onAbort = () => {
            if (done) return;
            done = true;
            if (q) q.splice(q.indexOf(task), 1);
            reject(signal.reason);
          };
          const task = () => {
            if (done) return;
            done = true;
            if (signal) signal.removeEventListener('abort', onAbort);
            try { resolve(callback()); } catch (e) { reject(e); }
          };
          if (signal) signal.addEventListener('abort', onAbort);
          const enqueue = () => {
            if (done) return;
            const p = fixed || (signal && signal.__priority) || 'user-visible';
            q = queues[RANK[p] + 1];
            q.push(task);
            post();
          };
          const delay = Math.max(0, Number(options.delay) || 0);
          if (delay > 0) setTimeout(enqueue, delay); else enqueue();
        });
      }
      yield() {
        return new Promise((resolve) => {
          queues[RANK['user-visible']].push(resolve);
          post();
        });
      }
    }
    const scheduler = new Scheduler();
    Object.defineProperty(globalThis, 'scheduler', { value: scheduler, writable: true, configurable: true, enumerable: true });
    for (const C of [Scheduler, TaskController, TaskSignal, TaskPriorityChangeEvent]) define(globalThis, C.name, C);
  }

  // ----- SVG -----
  if (globalThis.SVGSVGElement) {
    const UNITS = ['', '', '%', 'em', 'ex', 'px', 'cm', 'mm', 'in', 'pt', 'pc'];
    const PX = { '': 1, px: 1, cm: 96 / 2.54, mm: 9.6 / 2.54, in: 96, pt: 4 / 3, pc: 16 };
    const numbers = (text) => (text.match(/[-+]?(?:\d+\.?\d*|\.\d+)(?:e[-+]?\d+)?/gi) || []).map(Number);
    const animated = (baseVal) => ({ baseVal, animVal: baseVal });
    const text = (el, name) => ({
      get baseVal() { return el.getAttribute(name) ?? (name === 'href' && el.getAttributeNS('http://www.w3.org/1999/xlink', 'href')) ?? ''; },
      set baseVal(v) { el.setAttribute(name, v); },
      get animVal() { return this.baseVal; },
    });
    // The width and height that percentages of an element refer to.
    const around = (el) => {
      const svg = el.ownerSVGElement;
      if (!svg) { const p = el.parentElement; return p ? [p.clientWidth, p.clientHeight] : [0, 0]; }
      const box = numbers(svg.getAttribute('viewBox') || '');
      return box.length === 4 ? box.slice(2) : [svg.width.baseVal.value, svg.height.baseVal.value];
    };
    const length = (el, name) => {
      const root = el instanceof SVGSVGElement;
      const size = root && (name === 'width' || name === 'height');
      const read = () => {
        const m = /^\s*([-+]?(?:\d+\.?\d*|\.\d+)(?:e[-+]?\d+)?)([a-z%]*)\s*$/i.exec(el.getAttribute(name) ?? '');
        const unit = m ? m[2].toLowerCase() : '';
        return m && UNITS.includes(unit) ? [Number(m[1]), unit] : size ? [100, '%'] : [0, ''];
      };
      const per = (unit) => {
        if (unit in PX) return PX[unit];
        if (unit !== '%') return parseFloat(getComputedStyle(el).fontSize) * (unit === 'ex' ? 0.5 : 1);
        const [w, h] = around(el);
        return (/^(r|rx|ry)$/.test(name) ? Math.hypot(w, h) / Math.SQRT2 : /^(y|cy|y1|y2|height)$/.test(name) ? h : w) / 100;
      };
      return {
        get unitType() { const u = read()[1]; return u ? UNITS.indexOf(u) : 1; },
        get value() { const [n, u] = read(); return n * per(u); },
        set value(v) { const u = read()[1]; el.setAttribute(name, Number(v) / per(u) + u); },
        get valueInSpecifiedUnits() { return read()[0]; },
        set valueInSpecifiedUnits(v) { el.setAttribute(name, Number(v) + read()[1]); },
        get valueAsString() { return read().join(''); },
        set valueAsString(v) { el.setAttribute(name, v); },
        newValueSpecifiedUnits(type, v) { el.setAttribute(name, Number(v) + UNITS[type]); },
        convertToSpecifiedUnits(type) { el.setAttribute(name, this.value / per(UNITS[type]) + UNITS[type]); },
      };
    };
    // A list as SVG has it, over an array that is read when asked for; it does not write back.
    const list = (items) => {
      define(items, 'getItem', (i) => {
        if (i >= items.length) throw new DOMException('The index provided is greater than the maximum bound.', 'IndexSizeError');
        return items[i];
      });
      return Object.defineProperty(items, 'numberOfItems', { get: () => items.length });
    };
    const TRANSFORMS = {
      matrix: (n) => new DOMMatrix(n),
      translate: ([x, y = 0]) => new DOMMatrix().translate(x, y),
      scale: ([x, y = x]) => new DOMMatrix().scale(x, y),
      rotate: ([deg, x = 0, y = 0]) => new DOMMatrix().translate(x, y).rotate(deg).translate(-x, -y),
      skewX: ([deg]) => new DOMMatrix().skewX(deg),
      skewY: ([deg]) => new DOMMatrix().skewY(deg),
    };
    const KINDS = ['', 'matrix', 'translate', 'scale', 'rotate', 'skewX', 'skewY'];
    const transforms = (el) => {
      const out = list([...(el.getAttribute('transform') || '').matchAll(/(\w+)\s*\(([^)]*)\)/g)]
        .filter(([, name]) => Object.hasOwn(TRANSFORMS, name))
        .map(([, name, args]) => {
          const n = numbers(args);
          return { type: KINDS.indexOf(name), matrix: TRANSFORMS[name](n), angle: /^(rotate|skew)/.test(name) ? n[0] : 0 };
        }));
      out.consolidate = () => {
        if (!out.length) return null;
        const matrix = out.reduce((m, t) => m.multiply(t.matrix), new DOMMatrix());
        out.splice(0, out.length, { type: 1, matrix, angle: 0 });
        const { a, b, c, d, e, f } = matrix;
        el.setAttribute('transform', `matrix(${[a, b, c, d, e, f].join(' ')})`);
        return out[0];
      };
      return out;
    };
    const points = (el) => {
      const n = numbers(el.getAttribute('points') || '');
      return list(Array.from({ length: n.length >> 1 }, (_, i) => new DOMPoint(n[2 * i], n[2 * i + 1])));
    };
    // Zeros without one.
    const viewBox = (el) => { const [x, y, w, h] = numbers(el.getAttribute('viewBox') || ''); return new DOMRect(x || 0, y || 0, w || 0, h || 0); };
    const reads = {
      className: (el) => text(el, 'class'),
      href: (el) => text(el, 'href'),
      transform: (el) => animated(transforms(el)),
      viewBox: (el) => animated(viewBox(el)),
    };
    for (const [iface, names] of Object.entries(svg)) {
      for (const name of names) {
        if (name === 'getComputedTextLength') continue;
        const read = reads[name] ?? ((el) => animated(length(el, name)));
        const of = name === 'points' ? points : read;
        Object.defineProperty(globalThis[iface].prototype, name, { get() { return of(this); }, set: undefined, configurable: true, enumerable: true });
      }
    }
    // The width of a text in its own font: attributes give one only where no style does.
    const pen = new OffscreenCanvas(1, 1).getContext('2d');
    define(SVGTextContentElement.prototype, 'getComputedTextLength', function getComputedTextLength() {
      const computed = getComputedStyle(this);
      const font = (name) => {
        for (let el = this; el instanceof SVGElement; el = el.parentElement) {
          if (el.style.getPropertyValue(name)) break;
          if (el.hasAttribute(name)) return el.getAttribute(name);
        }
        return computed.getPropertyValue(name);
      };
      const size = font('font-size');
      pen.font = `${font('font-style')} ${font('font-weight')} ${/[a-z%]$/i.test(size) ? size : `${size}px`} ${font('font-family')}`;
      return pen.measureText(this.textContent.replace(/\s+/g, ' ').trim()).width;
    });
  }

  // ----- Cache Storage -----
  // In memory, for as long as the document or worker lives: a browser may empty a cache at any
  // time too, so pages ask before they rely on it.
  if (fetch && globalThis.Response) {
    const inner = new WeakMap();
    const key = Symbol();
    const fail = (what, why) => new TypeError(`Failed to execute '${what}': ${why}`);
    const request = (r) => (r instanceof Request ? r : new Request(r));
    const bare = (url, search) => {
      const u = new URL(url);
      u.hash = '';
      if (search) u.search = '';
      return u.href;
    };
    const varying = (response) => (response.headers.get('vary') || '').split(',').map((n) => n.trim()).filter(Boolean);
    const matches = (asked, entry, { ignoreSearch, ignoreMethod, ignoreVary } = {}) =>
      (ignoreMethod || asked.method === 'GET')
      && bare(asked.url, ignoreSearch) === bare(entry.request.url, ignoreSearch)
      && (ignoreVary || varying(entry.response).every((n) => asked.headers.get(n) === entry.request.headers.get(n)));
    const drop = (list, entry) => {
      list.splice(list.indexOf(entry), 1);
      cached.bytes -= entry.size;
    };
    const store = async (list, asked, response, what) => {
      if (!/^https?:/.test(asked.url)) throw fail(what, 'Request scheme is unsupported');
      if (asked.method !== 'GET') throw fail(what, 'Request method is unsupported');
      if (response.status === 206) throw fail(what, 'Partial response (status code 206) is unsupported');
      if (varying(response).includes('*')) throw fail(what, 'Vary header contains *');
      if (response.bodyUsed) throw fail(what, 'Response body is already used');
      const entry = { request: asked.clone(), response: response.clone(), size: 0 };
      entry.size = (await response.arrayBuffer()).byteLength + asked.url.length;
      const old = list.filter((e) => matches(asked, e));
      if (cached.bytes + entry.size - old.reduce((n, e) => n + e.size, 0) > cached.most) {
        throw new QuotaExceededError(`Failed to execute '${what}': Quota exceeded.`);
      }
      for (const e of old) drop(list, e);
      cached.bytes += entry.size;
      list.push(entry);
    };
    const Cache = class Cache {
      constructor(k, list) {
        if (k !== key) throw new TypeError('Illegal constructor');
        inner.set(this, list);
      }
      async match(r, options) { return (await this.matchAll(r, options))[0]; }
      async matchAll(r, options) {
        const list = inner.get(this);
        const found = r === undefined ? list : (r = request(r), list.filter((e) => matches(r, e, options)));
        return found.map((e) => e.response.clone());
      }
      async add(r) { await this.addAll([r]); }
      async addAll(rs) {
        const asked = Array.from(rs, request);
        const got = await Promise.all(asked.map((r) => fetch(r.clone())));
        if (got.some((r) => !r.ok)) throw fail("addAll' on 'Cache", 'Request failed');
        for (const [i, r] of got.entries()) await store(inner.get(this), asked[i], r, "addAll' on 'Cache");
      }
      async put(r, response) {
        if (!(response instanceof Response)) throw fail("put' on 'Cache", "parameter 2 is not of type 'Response'.");
        await store(inner.get(this), request(r), response, "put' on 'Cache");
      }
      async delete(r, options) {
        const list = inner.get(this);
        r = request(r);
        const found = list.filter((e) => matches(r, e, options));
        for (const e of found) drop(list, e);
        return found.length > 0;
      }
      async keys(r, options) {
        const list = inner.get(this);
        const found = r === undefined ? list : (r = request(r), list.filter((e) => matches(r, e, options)));
        return found.map((e) => e.request.clone());
      }
    };
    const CacheStorage = class CacheStorage {
      constructor(k) {
        if (k !== key) throw new TypeError('Illegal constructor');
        inner.set(this, new Map());
      }
      async open(name) {
        const all = inner.get(this);
        name = String(name);
        if (!all.has(name)) all.set(name, []);
        return new Cache(key, all.get(name));
      }
      async has(name) { return inner.get(this).has(String(name)); }
      async delete(name) {
        const all = inner.get(this);
        for (const e of all.get(String(name)) || []) cached.bytes -= e.size;
        return all.delete(String(name));
      }
      async keys() { return [...inner.get(this).keys()]; }
      async match(r, options = {}) {
        r = request(r);
        for (const [name, list] of inner.get(this)) {
          if (options.cacheName !== undefined && String(options.cacheName) !== name) continue;
          const e = list.find((e) => matches(r, e, options));
          if (e) return e.response.clone();
        }
        return undefined;
      }
    };
    for (const c of [Cache, CacheStorage]) {
      Object.defineProperty(c.prototype, Symbol.toStringTag, { value: c.name, configurable: true });
    }
    hidden(globalThis, { Cache, CacheStorage, caches: new CacheStorage(key) });
  }

  // ----- Beacons -----
  if (globalThis.Navigator && fetch) {
    const size = (d) => {
      if (d == null) return 0;
      if (typeof d === 'string') return new TextEncoder().encode(d).length;
      if (d instanceof Blob) return d.size;
      if (d instanceof ArrayBuffer || ArrayBuffer.isView(d)) return d.byteLength;
      if (d instanceof URLSearchParams) return new TextEncoder().encode(String(d)).length;
      return 0;
    };
    define(Navigator.prototype, 'sendBeacon', function sendBeacon(url, data = null) {
      if (arguments.length < 1) throw new TypeError("Failed to execute 'sendBeacon' on 'Navigator': 1 argument required, but only 0 present.");
      const u = new URL(String(url), document.baseURI);
      if (u.protocol !== 'http:' && u.protocol !== 'https:') {
        throw new TypeError("Failed to execute 'sendBeacon' on 'Navigator': Beacons are only supported over HTTP(S).");
      }
      if (size(data) > 65536) return false;
      // A type that no form can send needs the server's consent.
      const type = data instanceof Blob ? data.type : '';
      const simple = !type || /^(text\/plain|multipart\/form-data|application\/x-www-form-urlencoded)\s*(;|$)/i.test(type);
      beacon(true);
      try {
        fetch(u.href, { method: 'POST', body: data, keepalive: true, credentials: 'include', mode: simple ? 'no-cors' : 'cors' }).catch(() => {});
      } finally {
        beacon(false);
      }
      return true;
    });
    Object.defineProperty(Navigator.prototype, 'sendBeacon', { enumerable: true });
  }
})
