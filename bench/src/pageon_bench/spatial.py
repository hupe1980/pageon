"""Experimental, shared viewport targets for local BrowserGym comparisons."""

from __future__ import annotations

import json
from itertools import product

import pageon
from playwright.sync_api import Error as PlaywrightError

from .agent import Action, InvalidAction

GUIDE = """
When Chart axes appear, answer graph coordinates directly with the requested axis values:
  plot X Y
For pixel centers you may use:
  point X Y
  drag X1 Y1 X2 Y2
Each line of Centers is a horizontal row, ordered left to right. Rows go from top to bottom.
For point and drag copy pixel centers. For plot use axis values.
X increases rightward, Y downward. The rightmost cell has the largest X.
To reorder, drag the named item to the item occupying the desired position."""

# Retain node identity only for the lifetime of one turn. Never use DOM IDs,
# data attributes or script state as labels (they can contain the answer).
_COLLECT = """() => {
  const read = el => {
    if (!el.isConnected || el.closest('[hidden],[inert],[aria-hidden=true],:disabled') ||
        !el.checkVisibility({opacityProperty:true,visibilityProperty:true})) return null;
    const r = el.getBoundingClientRect();
    const x = Math.floor(r.x + r.width/2), y = Math.floor(r.y + r.height/2);
    if (!r.width || !r.height || x<0 || y<0 || x>=innerWidth || y>=innerHeight) return null;
    const hit = document.elementFromPoint(x,y);
    if (!hit || !el.contains(hit) || hit.closest('input,textarea,select,[contenteditable]')) return null;
    // A tile can have a short label above its center. Only read an exposed text leaf.
    const leaf = hit.childElementCount === 1 ? hit.firstElementChild : hit;
    let label = '';
    if (leaf instanceof HTMLElement && !leaf.childElementCount &&
        !leaf.closest('[aria-hidden=true],input,textarea,select,[contenteditable]') &&
        leaf.checkVisibility({opacityProperty:true,visibilityProperty:true})) {
      const box = leaf.getBoundingClientRect();
      if (document.elementFromPoint(box.x+box.width/2, box.y+box.height/2) === leaf)
        label = leaf.innerText.trim().replace(/\\s+/g,' ').slice(0,48);
    }
    return {hit,x,y,label,tag:el.localName};
  };
  const rows = [], seen = new Set();
  for (const el of document.querySelectorAll('li,[role=listitem],[draggable=true],svg circle,svg rect,svg ellipse')) {
    const row = read(el);
    if (!row || seen.has(row.hit)) continue;
    seen.add(row.hit);
    rows.push({...row,el});
    if (rows.length === 49) break;
  }
  const truncated = rows.length > 48;
  if (truncated) rows.pop();
  rows.sort((a,b) => a.y-b.y || a.x-b.x);
  // A point grid needs one explicit integer label for every row and column.
  // Read rendered text only. Never infer an omitted origin or interpolate.
  const scales = () => {
    const svg = rows[0]?.el.ownerSVGElement;
    if (truncated || !svg || rows.length < 9 || rows.some(r => r.el.ownerSVGElement !== svg)) return null;
    const positions = dim => [...new Set(rows.map(r => r[dim]))].sort((a,b) => a-b);
    const xs = positions('x'), ys = positions('y');
    if (xs.length < 3 || ys.length < 3 || xs.length*ys.length !== rows.length) return null;
    const ticks = [], bounds = svg.getBoundingClientRect();
    const scope = svg.parentElement;
    if (!scope) return null;
    const nodes = scope.querySelectorAll('text,div,span');
    if (nodes.length > 512) return null;
    for (const el of nodes) {
      if (el.childElementCount || el.closest('[hidden],[aria-hidden=true],[inert],[contenteditable]') ||
          !el.checkVisibility({opacityProperty:true,visibilityProperty:true})) continue;
      const style = getComputedStyle(el);
      const svgText = el instanceof SVGElement;
      const ink = svgText ? style.fill : style.webkitTextFillColor;
      if (ink==='none' || ink==='transparent' || (ink.startsWith('rgba(') && ink.endsWith(', 0)')) ||
          (svgText && Number(style.fillOpacity)===0)) continue;
      const text = el.textContent.trim().replace('−','-');
      if (!/^-?[0-9]{1,6}$/.test(text)) continue;
      const range = document.createRange();
      range.selectNodeContents(el);
      const box = range.getBoundingClientRect();
      const x = box.x+box.width/2, y = box.y+box.height/2;
      if (!box.width || !box.height || x<bounds.left-36 || x>bounds.right+36 ||
          y<bounds.top-36 || y>bounds.bottom+36 || document.elementFromPoint(x,y)!==el) continue;
      ticks.push({x,y,value:Number(text)});
      if (ticks.length > 64) return null;
    }
    const axis = (coords, dim, cross) => {
      const spacing = coords[1]-coords[0];
      if (spacing < 12 || coords.some((c,i) => Math.abs(c-coords[0]-i*spacing)>1)) return null;
      const candidates = new Set();
      for (const tick of ticks) {
        const line = ticks.filter(t => Math.abs(t[cross]-tick[cross])<=4);
        if (line.length!==coords.length) continue;
        line.sort((a,b)=>a[dim]-b[dim]);
        if (line.some((t,i)=>Math.abs(t[dim]-coords[i])>spacing*0.4)) continue;
        const values = line.map(t=>t.value), step = values[1]-values[0];
        if (step && values.every((v,i)=>v===values[0]+step*i)) candidates.add(values.join(' '));
      }
      return candidates.size===1 ? [...candidates][0] : null;
    };
    const x = axis(xs,'x','y'), y = axis(ys,'y','x');
    return x && y ? [x,y] : null;
  };
  const axes = scales();
  return {
    items: rows.map(({x,y,label,tag})=>[x,y,tag,label]),
    axes,
    sameScale: () => JSON.stringify(axes)===JSON.stringify(scales()),
    valid: indices => indices.every(i => {
      const was = rows[i], now = read(was.el);
      return now && now.hit===was.hit && now.x===was.x && now.y===was.y && now.label===was.label;
    })
  };
}"""


class Targets:
    def __init__(self, page):
        self.handle = page.evaluate_handle(_COLLECT)
        self.centers: dict[str, int] = {}
        self.plots: dict[str, str] = {}
        self.supplement = ""

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.handle.dispose()

    def prepare(self, budget: int) -> str:
        # Keep whole target rows. Reserve at least half the budget for the original format.
        items, axes = self.handle.evaluate("map => [map.items,map.axes]")
        self.plots.clear()
        self.centers.clear()
        if axes:
            x, y = axes
            cols = " ".join(dict.fromkeys(str(item[0]) for item in items))
            rows_y = " ".join(dict.fromkeys(str(item[1]) for item in items))
            chart = (
                f"Chart — reply plot X Y for graph coordinates.\nX left to right: {x}\nY top to bottom: {y}\n"
                f"Pixel centers for point and drag (any combination)\nX: {cols}\nY: {rows_y}\n"
            )
            if pageon.count_tokens(chart) <= budget // 2:
                self.centers = {f"{cx} {cy}": i for i, (cx, cy, *_) in enumerate(items)}
                self.plots = {
                    f"{col} {row}": pair
                    for (row, col), pair in zip(product(y.split(), x.split()), self.centers, strict=True)
                }
                self.supplement = chart
                return chart
        rows = ["Centers (X Y in CSS pixels, one row per line)"]
        last_y = None
        cost = pageon.count_tokens(rows[0])
        for i, (x, y, tag, label) in enumerate(items):
            pair = f"{x} {y}"
            row = f"{pair} {tag}" + (" " + json.dumps(label, ensure_ascii=False) if label else "")
            sep = " | " if y == last_y else "\n"
            cost += pageon.count_tokens(sep + row)
            if cost > budget // 2:
                break
            self.centers[pair] = i
            if y == last_y:
                rows[-1] += sep + row
            else:
                rows.append(row)
            last_y = y
        self.supplement = "\n".join(rows) + "\n" if self.centers else ""
        if pageon.count_tokens(self.supplement) > budget // 2:
            self.centers.clear()
            self.supplement = ""
        return self.supplement

    def observe(self, text: str, budget: int) -> str:
        remaining = budget - pageon.count_tokens(self.supplement)
        body = text if pageon.count_tokens(text) <= remaining else pageon.cut_head_tail(text, remaining)
        result = self.supplement + body
        return result if pageon.count_tokens(result) <= budget else self.supplement

    def command(self, action: Action) -> str:
        try:
            if action.verb == "plot":
                pairs = [self.plots[action.ident]]
            else:
                pairs = [action.ident] if action.verb == "point" else [action.ident, action.arg]
            indices = [self.centers[pair] for pair in pairs]
            if self.handle.evaluate(
                "(map, arg) => (!arg.plot || map.sameScale()) && map.valid(arg.indices)",
                dict(plot=action.verb == "plot", indices=indices),
            ):
                args = ", ".join(str(int(v)) for pair in pairs for v in pair.split())
                return f"mouse_click({args})" if action.verb != "drag" else f"mouse_drag_and_drop({args})"
        except (KeyError, PlaywrightError):
            pass
        raise InvalidAction("Target unavailable. Use listed centers or chart values from the next observation.")
