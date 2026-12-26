// Writes a line for each scene whose pixels are not Chromium's: each channel (premultiplied) within 3
// inside a shape (5 in a shadow, which Chromium blurs with averages), within 64 next to an edge; a pixel or two may differ more, where a corner is.
const pixels = g => { const d = g.getImageData(0, 0, 60, 60).data; return Array.from(d, (v, i) => i % 4 === 3 ? v : v * d[i | 3] / 255); };
const apart = (a, i, b, j) => Math.max(...[0, 1, 2, 3].map(k => Math.abs(a[i + k] - b[j + k])));
const compare = async line => {
  const [name, url] = line.split(' ');
  const bytes = Uint8Array.from(atob(url.split(',')[1]), c => c.charCodeAt(0));
  const g = canvas(60, 60).getContext('2d');
  g.drawImage(await createImageBitmap(new Blob([bytes])), 0, 0);
  const want = pixels(g), got = pixels(run(name));
  let wrong = 0, worst = '';
  for (let y = 0; y < 60; y++) for (let x = 0; x < 60; x++) {
    const i = (y * 60 + x) * 4;
    let edge = false;
    for (let v = Math.max(0, y - 1); v <= Math.min(59, y + 1); v++) for (let u = Math.max(0, x - 1); u <= Math.min(59, x + 1); u++) edge ||= apart(want, i, want, (v * 60 + u) * 4) > 12;
    if (apart(want, i, got, i) > (edge ? 64 : name.startsWith('shadow') ? 5 : 3.5)) { wrong++; worst ||= `at ${x},${y} Chromium ${want.slice(i, i + 4).map(Math.round)}, here ${got.slice(i, i + 4).map(Math.round)}`; }
  }
  return wrong > 2 ? `${name}: ${wrong} pixels, ${worst}` : '';
};
Promise.all(chromium.map(compare)).then(
  all => { document.getElementById('o').textContent = `${all.length} scenes\n${all.filter(Boolean).join('\n')}`; },
  e => { document.getElementById('o').textContent = `failed: ${e.stack}`; });
