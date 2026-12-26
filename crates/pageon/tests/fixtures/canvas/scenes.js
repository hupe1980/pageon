// Scenes of 60×60 pixels over white. `chromium.txt` holds what Chromium 160 draws, as PNG `data:` URLs.
const canvas = (w, h) => Object.assign(document.createElement('canvas'), { width: w, height: h });
const checker = () => {
  const k = canvas(8, 8), g = k.getContext('2d');
  g.fillStyle = '#c00'; g.fillRect(0, 0, 4, 4); g.fillStyle = '#06c'; g.fillRect(4, 4, 4, 4);
  g.fillStyle = 'rgba(0,160,0,.5)'; g.fillRect(4, 0, 4, 4);
  return k;
};
const star = g => { g.beginPath(); for (let i = 0; i < 5; i++) g.lineTo(30 + 26 * Math.sin(i * 4 * Math.PI / 5), 30 - 26 * Math.cos(i * 4 * Math.PI / 5)); g.closePath(); };
const both = (g, mode) => { g.clearRect(0, 0, 60, 60); g.fillStyle = 'rgba(200,40,40,.8)'; g.fillRect(8, 8, 30, 30); g.globalCompositeOperation = mode; g.fillStyle = 'rgba(40,60,220,.7)'; g.beginPath(); g.rect(22, 22, 30, 30); g.fill(); };
const scenes = {
  rects(g) { g.fillStyle = 'teal'; g.fillRect(5, 5, 20, 12); g.fillStyle = 'rgb(200 100 50 / 50%)'; g.fillRect(50, 50, -30, -20); g.strokeRect(10.5, 30.5, 20, 20); g.clearRect(8, 8, 6, 6); },
  fraction(g) { g.fillRect(5.25, 5.5, 20.5, 10.25); g.fillStyle = 'hsl(300 80% 40%)'; g.fillRect(30.3, 30.7, 11.1, 12.9); },
  star_nonzero(g) { star(g); g.fillStyle = '#a40'; g.fill(); },
  star_evenodd(g) { star(g); g.fillStyle = '#04a'; g.fill('evenodd'); },
  transform(g) { g.translate(30, 30); g.rotate(.5); g.scale(2, 1); g.lineWidth = 4; g.strokeRect(-10, -10, 20, 20); g.fillStyle = 'gold'; g.fillRect(-4, -4, 8, 8); },
  pen(g) { g.setTransform(1, .3, -.2, 3, 10, 2); g.lineWidth = 5; g.beginPath(); g.moveTo(5, 3); g.lineTo(35, 3); g.lineTo(35, 14); g.stroke(); },
  joins(g) { g.lineWidth = 9; let x = 0; for (const j of ['miter', 'round', 'bevel']) { g.lineJoin = j; g.beginPath(); g.moveTo(5 + x, 50); g.lineTo(11 + x, 20); g.lineTo(17 + x, 50); g.stroke(); x += 19; } },
  miter(g) { g.lineWidth = 6; g.miterLimit = 2; g.beginPath(); g.moveTo(5, 50); g.lineTo(15, 10); g.lineTo(25, 50); g.stroke(); g.miterLimit = 20; g.beginPath(); g.moveTo(35, 50); g.lineTo(45, 20); g.lineTo(55, 50); g.stroke(); },
  caps(g) { g.lineWidth = 10; let y = 10; for (const c of ['butt', 'round', 'square']) { g.lineCap = c; g.beginPath(); g.moveTo(12, y); g.lineTo(48, y); g.stroke(); y += 19; } },
  dash(g) { g.lineWidth = 4; g.setLineDash([8, 4, 2]); g.lineDashOffset = 3; g.beginPath(); g.moveTo(2, 10); g.lineTo(58, 10); g.stroke(); g.setLineDash([5, 5]); g.strokeRect(10, 20, 40, 30); },
  dash_round(g) { g.lineWidth = 5; g.lineCap = 'round'; g.setLineDash([0, 9]); g.beginPath(); g.moveTo(5, 10); g.lineTo(52, 50); g.stroke(); },
  hair(g) { g.lineWidth = .5; g.beginPath(); g.moveTo(3, 3); g.lineTo(57, 40); g.moveTo(5.5, 5); g.lineTo(5.5, 55); g.stroke(); g.lineWidth = 1; g.beginPath(); g.moveTo(3, 57); g.lineTo(57, 45); g.stroke(); },
  arcs(g) { g.beginPath(); g.arc(20, 20, 15, .5, 4); g.fill(); g.beginPath(); g.arc(42, 20, 12, 0, 4, true); g.lineWidth = 3; g.stroke(); g.beginPath(); g.arc(30, 45, 10, 5, 1); g.stroke(); },
  ellipse(g) { g.fillStyle = 'purple'; g.beginPath(); g.ellipse(30, 30, 26, 12, .7, 0, 2 * Math.PI); g.fill(); g.lineWidth = 2; g.strokeStyle = 'orange'; g.beginPath(); g.ellipse(30, 30, 10, 20, -.4, 1, 5, true); g.stroke(); },
  arc_to(g) { g.lineWidth = 3; g.beginPath(); g.moveTo(5, 5); g.arcTo(50, 5, 50, 50, 20); g.arcTo(50, 55, 5, 55, 12); g.arcTo(5, 55, 5, 5, 5); g.lineTo(5, 20); g.stroke(); },
  round_rect(g) { g.fillStyle = '#393'; g.beginPath(); g.roundRect(4, 4, 30, 24, 8); g.fill(); g.lineWidth = 2; g.beginPath(); g.roundRect(56, 56, -30, -26, [2, 6, 10, 14]); g.stroke(); g.beginPath(); g.roundRect(4, 34, 18, 20, [{ x: 9, y: 4 }, 3]); g.fill(); },
  curves(g) { g.lineWidth = 3; g.beginPath(); g.moveTo(5, 50); g.quadraticCurveTo(20, -10, 30, 30); g.bezierCurveTo(35, 60, 55, 60, 55, 5); g.stroke(); },
  path2d(g) { const p = new Path2D('M5 5h20v20h-20z M30 10a12 8 30 1 1 5 20 m-20 5 q10 20 20 0 t20 0'); g.lineWidth = 2; g.stroke(p); g.fillStyle = 'rgba(255,0,0,.3)'; g.fill(p, 'evenodd'); },
  path2d_add(g) { const a = new Path2D(); a.rect(0, 0, 10, 10); const b = new Path2D(a); b.addPath(a, { a: 1.5, b: .4, c: -.4, d: 1.5, e: 25, f: 25 }); b.addPath(a, new DOMMatrix().translate(40, 5)); g.fill(b); },
  clip_rect(g) { g.beginPath(); g.rect(10, 10, 30, 30); g.clip(); g.fillStyle = 'navy'; g.fillRect(0, 0, 60, 25); g.beginPath(); g.arc(35, 35, 15, 0, 7); g.fill(); },
  clip_shape(g) { g.beginPath(); g.arc(30, 30, 22, 0, 7); g.clip(); g.fillStyle = 'crimson'; g.fillRect(0, 0, 60, 60); g.beginPath(); g.rect(20.5, 0, 20, 60); g.clip(); g.fillStyle = '#fff'; g.fillRect(0, 25, 60, 10); g.fillStyle = 'black'; g.fillRect(0, 40, 60, 30); },
  clip_save(g) { g.save(); g.beginPath(); g.rect(0, 0, 30, 60); g.clip(); g.beginPath(); star(g); g.clip('evenodd'); g.fillRect(0, 0, 60, 60); g.restore(); g.fillStyle = 'green'; g.fillRect(40, 40, 15, 15); },
  linear(g) { const l = g.createLinearGradient(10, 10, 50, 40); l.addColorStop(0, 'red'); l.addColorStop(.5, 'rgba(0,255,0,.5)'); l.addColorStop(1, 'blue'); g.fillStyle = l; g.fillRect(0, 0, 60, 60); },
  linear_hard(g) { const l = g.createLinearGradient(0, 0, 60, 0); l.addColorStop(.3, 'red'); l.addColorStop(.3, 'blue'); l.addColorStop(.7, 'yellow'); g.fillStyle = l; g.fillRect(0, 0, 60, 60); },
  radial(g) { const l = g.createRadialGradient(30, 30, 5, 30, 30, 28); l.addColorStop(0, '#fff'); l.addColorStop(1, '#036'); g.fillStyle = l; g.fillRect(0, 0, 60, 60); },
  radial_two(g) { const l = g.createRadialGradient(20, 25, 4, 35, 35, 24); l.addColorStop(0, 'yellow'); l.addColorStop(1, 'red'); g.fillStyle = l; g.fillRect(0, 0, 60, 60); },
  radial_cone(g) { const l = g.createRadialGradient(15, 30, 4, 45, 30, 12); l.addColorStop(0, 'yellow'); l.addColorStop(1, 'red'); g.fillStyle = l; g.fillRect(0, 0, 60, 60); },
  conic(g) { const l = g.createConicGradient(.6, 30, 30); l.addColorStop(0, 'red'); l.addColorStop(.4, 'lime'); l.addColorStop(1, 'blue'); g.fillStyle = l; g.fillRect(0, 0, 60, 60); },
  gradient_stroke(g) { g.scale(2, 2); const l = g.createLinearGradient(0, 0, 30, 30); l.addColorStop(0, 'red'); l.addColorStop(1, 'blue'); g.strokeStyle = l; g.lineWidth = 6; g.strokeRect(6, 6, 18, 18); },
  pattern(g) { g.fillStyle = g.createPattern(checker(), 'repeat'); g.fillRect(3, 3, 50, 50); },
  pattern_x(g) { g.translate(5, 10); g.fillStyle = g.createPattern(checker(), 'repeat-x'); g.fillRect(-5, -10, 60, 60); },
  pattern_none(g) { g.fillStyle = g.createPattern(checker(), 'no-repeat'); g.translate(20, 20); g.scale(3, 3); g.fillRect(-10, -10, 60, 60); },
  pattern_transform(g) { const p = g.createPattern(checker(), ''); p.setTransform(new DOMMatrix([2, 1, -1, 2, 5, 5])); g.imageSmoothingEnabled = false; g.fillStyle = p; g.beginPath(); g.arc(30, 30, 25, 0, 7); g.fill(); },
  image(g) { g.drawImage(checker(), 5, 5); g.drawImage(checker(), 20, 5, 32, 24); g.drawImage(checker(), 2, 2, 4, 4, 5, 35, 20, 20); g.imageSmoothingEnabled = false; g.drawImage(checker(), 32, 32, 24, 24); },
  image_outside(g) { g.imageSmoothingEnabled = false; g.drawImage(checker(), -4, -4, 12, 12, 10, 10, 36, 36); g.globalAlpha = .4; g.drawImage(checker(), 0, 0, 8, 8, 59, 59, -30, -30); },
  image_turned(g) { g.imageSmoothingEnabled = false; g.translate(30, 5); g.rotate(Math.PI / 4); g.drawImage(checker(), 0, 0, 32, 32); },
  image_self(g) { g.fillStyle = 'red'; g.fillRect(0, 0, 15, 15); g.drawImage(g.canvas, 0, 0, 30, 30, 20, 20, 30, 30); },
  alpha(g) { g.globalAlpha = .3; g.fillRect(5, 5, 30, 30); g.fillStyle = 'rgba(255,0,0,.5)'; g.fillRect(20, 20, 30, 30); },
  reset_state(g) { g.scale(3, 3); g.fillStyle = 'red'; g.save(); g.reset(); g.restore(); g.fillRect(0, 0, 10, 10); },
  zero(g) { g.lineWidth = 4; g.strokeRect(10, 10, 0, 30); g.strokeRect(20, 10, 30, 0); g.strokeRect(40, 40, 0, 0); g.lineCap = 'round'; g.beginPath(); g.moveTo(30, 30); g.lineTo(30, 30); g.stroke(); g.scale(0, 1); g.fillRect(0, 0, 9, 9); g.strokeRect(0, 0, 9, 9); },
  after_close(g) { g.beginPath(); g.moveTo(10, 10); g.lineTo(30, 10); g.lineTo(30, 30); g.closePath(); g.lineTo(10, 50); g.lineWidth = 3; g.stroke(); },
  shadow(g) { g.shadowColor = 'black'; g.shadowBlur = 10; g.shadowOffsetX = 5; g.shadowOffsetY = 8; g.fillStyle = 'red'; g.fillRect(12, 10, 25, 25); },
  shadow_sharp(g) { g.shadowColor = 'rgba(0,0,255,.5)'; g.shadowOffsetX = 10; g.shadowOffsetY = 10; g.fillStyle = 'red'; g.fillRect(5, 5, 20, 20); g.beginPath(); g.arc(40, 20, 9, 0, 7); g.fill(); },
  shadow_faint(g) { g.shadowColor = 'green'; g.shadowBlur = 4; g.shadowOffsetX = 12; g.globalAlpha = .5; g.fillStyle = 'rgba(255,0,0,.5)'; g.fillRect(10, 10, 20, 30); },
  shadow_wide(g) { g.shadowColor = 'black'; g.shadowBlur = 60; g.fillRect(20, 20, 20, 20); },
  shadow_line(g) { g.shadowColor = 'red'; g.shadowBlur = 3; g.shadowOffsetY = 10; g.lineWidth = 4; g.beginPath(); g.moveTo(5, 10); g.lineTo(30, 40); g.lineTo(55, 10); g.stroke(); },
  shadow_turned(g) { g.shadowColor = 'red'; g.shadowBlur = 5; g.shadowOffsetX = 12; g.translate(25, 10); g.rotate(.7); g.scale(1, 2); g.fillRect(0, 0, 15, 10); },
  shadow_clipped(g) { g.beginPath(); g.arc(30, 30, 20, 0, 7); g.clip(); g.shadowColor = 'red'; g.shadowBlur = 6; g.shadowOffsetX = 15; g.fillRect(5, 15, 25, 25); },
  shadow_from_outside(g) { g.shadowColor = 'red'; g.shadowBlur = 8; g.shadowOffsetX = 1030; g.fillRect(-1015, 15, 25, 25); },
  shadow_of_image(g) { g.shadowColor = 'blue'; g.shadowBlur = 4; g.shadowOffsetX = g.shadowOffsetY = 12; g.imageSmoothingEnabled = false; g.drawImage(checker(), 5, 5, 32, 32); },
  shadow_of_gradient(g) { const l = g.createLinearGradient(5, 0, 45, 0); l.addColorStop(0, 'red'); l.addColorStop(1, 'transparent'); g.fillStyle = l; g.shadowColor = 'black'; g.shadowOffsetY = 25; g.shadowBlur = 2; g.fillRect(5, 5, 40, 20); },
  shadow_below(g) { g.fillStyle = 'yellow'; g.clearRect(0, 0, 60, 60); g.fillRect(0, 0, 30, 60); g.globalCompositeOperation = 'destination-over'; g.shadowColor = 'black'; g.shadowBlur = 4; g.shadowOffsetY = 10; g.fillStyle = 'red'; g.fillRect(15, 15, 30, 20); },
  two_transforms(g) { g.beginPath(); g.moveTo(10, 10); g.translate(20, 20); g.lineTo(20, 0); g.rotate(.4); g.lineTo(5, 25); g.fill(); g.lineWidth = 3; g.strokeStyle = 'red'; g.stroke(); },
};
for (const m of ['source-over', 'source-in', 'source-out', 'source-atop', 'destination-over', 'destination-in', 'destination-out', 'destination-atop', 'lighter', 'copy', 'xor', 'multiply', 'screen', 'overlay', 'darken', 'lighten', 'color-dodge', 'color-burn', 'hard-light', 'soft-light', 'difference', 'exclusion', 'hue', 'saturation', 'color', 'luminosity'])
  scenes[m] = g => both(g, m);
scenes.copy_clipped = g => { g.beginPath(); g.rect(0, 0, 30, 60); g.clip(); g.globalCompositeOperation = 'copy'; g.fillStyle = 'green'; g.fillRect(10, 10, 30, 30); };
const run = n => { const g = canvas(60, 60).getContext('2d', { willReadFrequently: true }); g.fillStyle = '#fff'; g.fillRect(0, 0, 60, 60); g.fillStyle = '#000'; scenes[n](g); return g; };
