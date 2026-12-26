// Every drawing call with numbers no page means: `step()` makes one call and gives its name.
const big = [0, -0, 1, -1, .1, 1e-320, 1e-9, 1e5, -1e5, 1e9, -1e9, 1e30, -1e30, 1e38, 3.5e38, 1e200, -1e200, 1.7e308, 7, 45, .5, 3];
let seed = 1;
const rnd = () => { seed ^= seed << 13; seed ^= seed >>> 17; seed ^= seed << 5; return (seed >>> 0) / 2 ** 32; };
const n = () => rnd() < .6 ? big[rnd() * big.length | 0] : rnd() * 300 - 50;
const p = () => Math.abs(n());
const list = (k, f = n) => Array.from({ length: k }, f);
const pick = a => a[rnd() * a.length | 0];
const source = Object.assign(document.createElement('canvas'), { width: 7, height: 5 });
source.getContext('2d').fillRect(0, 0, 3, 3);
const stops = l => { l.addColorStop(rnd(), 'red'); l.addColorStop(rnd(), 'rgba(0,0,255,.5)'); return l; };
const matrix = () => ({ a: n(), b: n(), c: n(), d: n(), e: n(), f: n() });
const ops = {
  save: g => g.save(), restore: g => g.restore(),
  scale: g => g.scale(n(), n()), rotate: g => g.rotate(n()), translate: g => g.translate(n(), n()),
  transform: g => g.transform(...list(6)), setTransform: g => g.setTransform(...list(6)), resetTransform: g => g.resetTransform(),
  moveTo: g => g.moveTo(n(), n()), lineTo: g => g.lineTo(n(), n()), quadratic: g => g.quadraticCurveTo(...list(4)), cubic: g => g.bezierCurveTo(...list(6)),
  arc: g => g.arc(n(), n(), p(), n(), n(), rnd() < .5), arcTo: g => g.arcTo(...list(4), p()), ellipse: g => g.ellipse(n(), n(), p(), p(), ...list(3), rnd() < .5),
  rect: g => g.rect(...list(4)), roundRect: g => g.roundRect(...list(4), list(2, p)), closePath: g => g.closePath(), beginPath: g => g.beginPath(),
  fill: g => g.fill(pick(['nonzero', 'evenodd'])), stroke: g => g.stroke(), clip: g => g.clip(),
  fillRect: g => g.fillRect(...list(4)), strokeRect: g => g.strokeRect(...list(4)), clearRect: g => g.clearRect(...list(4)),
  isPointInPath: g => g.isPointInPath(n(), n()), isPointInStroke: g => g.isPointInStroke(n(), n()),
  setLineDash: g => g.setLineDash(pick([[], list(2, p), [1e-6, 1e-6], [0, 0], [1, 1], [p()], [1e30, 1]])), lineDashOffset: g => { g.lineDashOffset = n(); },
  lineWidth: g => { g.lineWidth = p(); }, miterLimit: g => { g.miterLimit = p(); }, lineCap: g => { g.lineCap = pick(['butt', 'round', 'square']); }, lineJoin: g => { g.lineJoin = pick(['miter', 'round', 'bevel']); },
  alpha: g => { g.globalAlpha = pick([1, .5, 0]); }, composite: g => { g.globalCompositeOperation = pick(['source-over', 'copy', 'source-in', 'destination-out', 'hue', 'source-over']); },
  shadow: g => { g.shadowColor = pick(['red', 'rgba(0,255,0,.5)', 'transparent']); g.shadowBlur = p(); g.shadowOffsetX = n(); g.shadowOffsetY = n(); }, near: g => { g.shadowBlur = rnd() * 40; g.shadowOffsetX = g.shadowOffsetY = rnd() * 40; },
  linear: g => { g.fillStyle = g.strokeStyle = stops(g.createLinearGradient(...list(4))); }, radial: g => { g.fillStyle = stops(g.createRadialGradient(n(), n(), p(), n(), n(), p())); }, conic: g => { g.fillStyle = stops(g.createConicGradient(...list(3))); },
  pattern: g => { const l = g.createPattern(source, pick(['repeat', 'repeat-x', 'repeat-y', 'no-repeat'])); l.setTransform(matrix()); g.fillStyle = l; }, color: g => { g.fillStyle = 'red'; g.strokeStyle = 'rgba(0,0,255,.5)'; },
  image: g => g.drawImage(source, n(), n()), image5: g => g.drawImage(source, ...list(4)), image9: g => g.drawImage(source, ...list(8)), itself: g => g.drawImage(g.canvas, ...list(8)),
  font: g => { g.font = pick(['10px serif', '1e30px serif', '1e5px sans-serif', '0px serif']); }, fillText: g => g.fillText('Hallo', n(), n(), rnd() < .5 ? undefined : p()), strokeText: g => g.strokeText('Hj', n(), n()),
  path2D: g => { const q = new Path2D(`M${n()} ${n()}A${p()} ${p()} ${n()} 1 ${rnd() < .5 ? 1 : 0} ${n()} ${n()}T${n()} ${n()}S1 2 ${n()} ${n()}z`), r = new Path2D(); r.addPath(q, matrix()); g.fill(q); g.stroke(r); },
};
const context = Object.assign(document.createElement('canvas'), { width: 800, height: 600 }).getContext('2d');
globalThis.step = () => {
  if (rnd() < .004) context.reset();
  if (rnd() < .02) context.setTransform(1, 0, 0, 1, 0, 0);
  const name = pick(Object.keys(ops)), before = seed;
  try { ops[name](context); } catch (e) { return `${name} threw ${e} (seed ${before})`; }
  return name;
};
