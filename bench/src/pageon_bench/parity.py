"""Compare pageon and Chromium screenshots using luminance SSIM."""

from __future__ import annotations

import io
import os
import subprocess
import sys
import tempfile
from pathlib import Path

import numpy as np

from .corpus import BENCH

ROOT = BENCH.parent
FONTS = ROOT / "crates" / "pageon-layout" / "fonts"
PAGES = BENCH / "fixtures" / "pages"
TARGET = 0.90


def _font_css() -> str:
    faces = []
    for family, file_prefix, aliases in (
        ("Liberation Serif", "LiberationSerif", ["Times New Roman", "Times"]),
        ("Liberation Sans", "LiberationSans", ["Arial", "Helvetica", "system-ui"]),
        ("Liberation Mono", "LiberationMono", ["Courier New", "Courier", "monospace"]),
    ):
        for name in [family, *aliases]:
            for weight, style, suffix in (
                ("normal", "normal", "Regular"),
                ("bold", "normal", "Bold"),
                ("normal", "italic", "Italic"),
                ("bold", "italic", "BoldItalic"),
            ):
                src = (FONTS / f"{file_prefix}-{suffix}.ttf").as_uri()
                faces.append(
                    f'@font-face{{font-family:"{name}";src:url("{src}");font-weight:{weight};font-style:{style}}}'
                )
    # The default family and form controls, as pageon's user-agent sheet sets them.
    faces.append('html{font-family:"Liberation Serif"}')
    faces.append('input,select,button{font-family:"Liberation Sans"}textarea{font-family:"Liberation Mono"}')
    return "".join(faces)


def _luma(png: bytes) -> np.ndarray:
    from PIL import Image

    img = Image.open(io.BytesIO(png)).convert("RGB")
    a = np.asarray(img, dtype=np.float64)
    return 0.299 * a[..., 0] + 0.587 * a[..., 1] + 0.114 * a[..., 2]


def _box(a: np.ndarray, k: int) -> np.ndarray:
    """Mean over k×k windows (valid region), by integral images."""
    s = np.cumsum(np.cumsum(np.pad(a, ((1, 0), (1, 0))), axis=0), axis=1)
    return (s[k:, k:] - s[:-k, k:] - s[k:, :-k] + s[:-k, :-k]) / (k * k)


def ssim(a: np.ndarray, b: np.ndarray, k: int = 7) -> float:
    h, w = min(a.shape[0], b.shape[0]), min(a.shape[1], b.shape[1])
    a, b = a[:h, :w], b[:h, :w]
    c1, c2 = (0.01 * 255) ** 2, (0.03 * 255) ** 2
    ma, mb = _box(a, k), _box(b, k)
    va = _box(a * a, k) - ma * ma
    vb = _box(b * b, k) - mb * mb
    cov = _box(a * b, k) - ma * mb
    m = ((2 * ma * mb + c1) * (2 * cov + c2)) / ((ma * ma + mb * mb + c1) * (va + vb + c2))
    return float(m.mean())


def _pageon(binary: str, page: Path) -> bytes:
    with tempfile.TemporaryDirectory() as d:
        out = Path(d) / "p.png"
        subprocess.run(
            [binary, "fetch", str(page), "--no-sandbox", "--screenshot", str(out)],
            check=True,
            capture_output=True,
        )
        return out.read_bytes()


def _measure() -> tuple[str, list[tuple[str, float]]]:
    from playwright.sync_api import sync_playwright

    binary = os.environ.get("PAGEON_BIN") or str(ROOT / "target" / "release" / "pageon")
    css = _font_css()
    rows = []
    with sync_playwright() as p:
        browser = p.chromium.launch()
        ctx = browser.new_context(viewport={"width": 1280, "height": 720}, device_scale_factor=1)
        for page_file in sorted(PAGES.glob("*.html")):
            page = ctx.new_page()
            page.goto(page_file.as_uri(), wait_until="load")
            page.add_style_tag(content=css)
            page.evaluate("document.fonts.ready")
            chromium = page.screenshot()
            page.close()
            score = ssim(_luma(chromium), _luma(_pageon(binary, page_file)))
            rows.append((page_file.stem, score))
            print(f"{page_file.stem:20} SSIM {score:.3f}", file=sys.stderr)
        version = browser.version
        browser.close()
    return version, rows


def main(args) -> int:
    version, rows = _measure()
    if not rows:
        print(f"No HTML fixtures in {PAGES}", file=sys.stderr)
        return 2
    mean = sum(s for _, s in rows) / len(rows)
    lines = [
        "# Visual parity with Chromium",
        "",
        f"Mean SSIM **{mean:.3f}** over {len(rows)} pages. Target ≥ {TARGET:.2f} "
        f"({'met' if mean >= TARGET else 'missed'}).",
        "",
        f"Chromium {version} and pageon rendered local files at 1280×720, scale 1, with bundled "
        "Liberation fonts. Cross-origin frames were unavailable. Scores use luminance SSIM "
        "with 7×7 uniform windows.",
        "",
        "| Page | SSIM |",
        "| --- | --- |",
        *[f"| {n} | {s:.3f}{'' if s >= TARGET else ' ⚠'} |" for n, s in rows],
        "",
    ]
    report = "\n".join(lines)
    if args.out is None:
        sys.stdout.write(report)
    else:
        try:
            args.out.write_text(report, encoding="utf-8")
        except OSError as error:
            print(f"Cannot write report: {error}", file=sys.stderr)
            return 2
    return 0
