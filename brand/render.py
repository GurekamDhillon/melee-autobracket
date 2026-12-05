"""Render the melee.rs brand kit into brand/dist/.

usage: python brand/render.py

Needs: Python 3, fontTools, Pillow, Playwright for Python, and Microsoft Edge installed
(Playwright drives it with channel="msedge"; no browser download).

Steps:
  1. Outline the wordmark from the repo's Barlow Condensed 700 TTF into
     brand/src/wordmark.svg and brand/src/lockup.svg (paths, no font needed to view them).
  2. Compose every kit file as an SVG and screenshot it in Edge at its exact pixel size.
  3. Build the .ico (Pillow) and the contact sheet.
"""
import io
import os
import re
import shutil
from pathlib import Path

from fontTools.pens.boundsPen import BoundsPen
from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.ttLib import TTFont
from PIL import Image, ImageDraw, ImageFont

BRAND = Path(__file__).resolve().parent
REPO = BRAND.parent
SRC = BRAND / "src"
DIST = BRAND / "dist"
FONTS = REPO / "crates/server/assets/fonts/raster"
SCRATCH = REPO / ".superpowers/brand-tmp"

# Palette: crates/server/assets/style.css (--c-*).
PALETTE = [
    ("bg", "#0a0c0e", "page background"),
    ("raised", "#12161b", "panels, icon tile"),
    ("rule", "#1b1f24", "rules and panel edges"),
    ("text", "#e9edf5", "text, the mark's line"),
    ("text-2", "#8a93a6", "secondary text"),
    ("muted", "#6b7480", "labels"),
    ("chart", "#3a4250", "chart lines"),
    ("accent", "#ff5a36", "the one accent: the winner dot, the wordmark's full stop"),
]
C = {name: hexv for name, hexv, _ in PALETTE}
FONT_LINES = [
    ("display", "Barlow Condensed 700", "barlow-condensed-700.ttf", "barlow-condensed-OFL.txt", "wordmark, uppercase, letter-spacing 0.02em"),
    ("mono", "Hasklig 400 / 500", "hasklig-400.ttf, hasklig-500.ttf", "hasklig-OFL.txt", "numbers, codes, labels"),
    ("text", "Inter 400 / 600", "inter-400.ttf, inter-600.ttf", "inter-OFL.txt", "body text"),
]

# ---------------------------------------------------------------- geometry
# Lockup units are the site header's CSS pixels: the mark in a 30 px box, the wordmark
# at 24 px with letter-spacing 0.02em. The wordmark's cap height is centred on the mark's
# centre line (y = 15).
# GAP_CAPS is the one place the lockup gap is set: the ink gap from the winner dot's right
# edge to the M's left edge, as a fraction of the wordmark's cap height. (The site header's
# 10 px CSS gap gives 0.799; the owner asked for a third tighter on Dec 4.)
GAP_CAPS = 0.53
MARK_BOX = 30.0
MARK_K = MARK_BOX / 32.0
WM_SIZE = 24.0
MARK_INK = (3.2, 6.2, 29.4, 25.8)  # the mark's ink in its own 32-unit box (square caps, dot)


def svg_inner(path):
    text = path.read_text(encoding="utf-8")
    text = re.sub(r"<!--.*?-->", "", text, flags=re.S)
    return re.search(r"<svg[^>]*>(.*)</svg>", text, flags=re.S).group(1).strip()


def svg_doc(w, h, body, vb=None):
    vb = vb or f"0 0 {w} {h}"
    return (f'<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="{vb}">'
            f"{body}</svg>")


def num(v):
    s = f"{v:.3f}".rstrip("0").rstrip(".")
    return "0" if s == "-0" else s


def build_wordmark():
    """Outline MELEE.RS; returns (letters path d, dot path d, ink box) in lockup units."""
    font = TTFont(FONTS / "barlow-condensed-700.ttf")
    upm = font["head"].unitsPerEm
    cap = font["OS/2"].sCapHeight
    gs = font.getGlyphSet()
    cmap = font.getBestCmap()
    s = WM_SIZE / upm
    baseline = MARK_BOX / 2 + cap * s / 2
    first = cmap[ord("M")]
    wm_x = MARK_INK[2] * MARK_K + GAP_CAPS * cap * s - font["hmtx"][first][1] * s
    spacing = 0.02 * upm
    letters, dot = SVGPathPen(gs, ntos=num), SVGPathPen(gs, ntos=num)
    bounds = BoundsPen(gs)
    x = 0.0
    for ch in "MELEE.RS":
        name = cmap[ord(ch)]
        t = (s, 0, 0, -s, wm_x + x * s, baseline)
        gs[name].draw(TransformPen(dot if ch == "." else letters, t))
        gs[name].draw(TransformPen(bounds, t))
        x += font["hmtx"][name][0] + spacing
    return letters.getCommands(), dot.getCommands(), bounds.bounds


LETTERS_D, DOT_D, WM_INK = build_wordmark()


# Light version (for white or light backgrounds): ink and accent. #ff5a36 on white is 3.1:1,
# above the 3:1 minimum for graphics, so the accent is kept as is.
LIGHT_INK = C["bg"]
LIGHT_ACCENT = C["accent"]


def wordmark_body(color=None, accent=None):
    return (f'<path d="{LETTERS_D}" fill="{color or C["text"]}"/>'
            f'<path d="{DOT_D}" fill="{accent or C["accent"]}"/>')


def mark_inner(ink=None, accent=None):
    """mark.svg's content, with its line (and dot) recoloured if asked."""
    return (svg_inner(SRC / "mark.svg").replace(C["text"], ink or C["text"])
            .replace(C["accent"], accent or C["accent"]))


def mark_body(ink=None, accent=None):
    return f'<g transform="scale({MARK_K:g})">{mark_inner(ink, accent)}</g>'


LOCKUP_INK = (MARK_INK[0] * MARK_K, min(MARK_INK[1] * MARK_K, WM_INK[1]),
              WM_INK[2], max(MARK_INK[3] * MARK_K, WM_INK[3]))
MARK_INK_32 = MARK_INK


def placed(body, ink, cx, cy, width):
    """Scale body so its ink box is `width` wide and centre the ink on (cx, cy)."""
    k = width / (ink[2] - ink[0])
    tx = cx - k * (ink[0] + ink[2]) / 2
    ty = cy - k * (ink[1] + ink[3]) / 2
    return f'<g transform="translate({num(tx)} {num(ty)}) scale({k:.6f})">{body}</g>'


def ink_h_over_w(ink):
    return (ink[3] - ink[1]) / (ink[2] - ink[0])


def lockup_body(ink=None, accent=None):
    return mark_body(ink, accent) + wordmark_body(ink, accent)


def write_sources():
    x0, y0, x1, y1 = WM_INK
    pad = 2
    SRC.joinpath("wordmark.svg").write_text(
        "<!-- Generated by brand/render.py from crates/server/assets/fonts/raster/barlow-condensed-700.ttf -->\n"
        + svg_doc(round(x1 - x0 + 2 * pad), round(y1 - y0 + 2 * pad), wordmark_body(),
                  f"{num(x0 - pad)} {num(y0 - pad)} {num(x1 - x0 + 2 * pad)} {num(y1 - y0 + 2 * pad)}") + "\n",
        encoding="utf-8", newline="\n")
    x0, y0, x1, y1 = LOCKUP_INK
    SRC.joinpath("lockup.svg").write_text(
        "<!-- Generated by brand/render.py: mark.svg + the outlined wordmark, as in the site header. -->\n"
        + svg_doc(round(x1 - x0 + 2 * pad), round(y1 - y0 + 2 * pad), lockup_body(),
                  f"{num(x0 - pad)} {num(y0 - pad)} {num(x1 - x0 + 2 * pad)} {num(y1 - y0 + 2 * pad)}") + "\n",
        encoding="utf-8", newline="\n")


# ---------------------------------------------------------------- compositions
def grid(w, h):
    """A faint square grid in the raised colour, centred on the canvas."""
    cell = h / 6
    lw = max(1, round(h / 540))
    lines = []
    x = w / 2 - cell * int((w / 2) / cell)
    while x <= w:
        lines.append(f"M{num(x)} 0V{h}")
        x += cell
    y = h / 2 - cell * int((h / 2) / cell)
    while y <= h:
        lines.append(f"M0 {num(y)}H{w}")
        y += cell
    return f'<path d="{"".join(lines)}" stroke="{C["raised"]}" stroke-width="{lw}" fill="none"/>'


def bg_rect(w, h, color):
    return f'<rect width="{w}" height="{h}" fill="{color}"/>'


def lockup_canvas(width, pad_frac, background, light=False):
    """Lockup with padding pad_frac x ink height on every side."""
    iw = LOCKUP_INK[2] - LOCKUP_INK[0]
    ih = LOCKUP_INK[3] - LOCKUP_INK[1]
    pad = pad_frac * ih
    k = width / (iw + 2 * pad)
    height = round((ih + 2 * pad) * k)
    ink, accent = (LIGHT_INK, LIGHT_ACCENT) if light else (None, None)
    body = (bg_rect(width, height, "#ffffff" if light else C["bg"]) if background else "")
    body += placed(lockup_body(ink, accent), LOCKUP_INK, width / 2, height / 2, iw * k)
    return width, height, body


def mark_square(size, tile, mark_frac, light=False):
    body = bg_rect(size, size, tile) if tile else ""
    ink, accent = (LIGHT_INK, LIGHT_ACCENT) if light else (None, None)
    body += placed(mark_inner(ink, accent), MARK_INK_32, size / 2, size / 2, size * mark_frac)
    return size, size, body


def banner(w, h, lockup_w, safe=None):
    body = bg_rect(w, h, C["bg"]) + grid(w, h)
    body += placed(lockup_body(), LOCKUP_INK, w / 2, h / 2, lockup_w)
    return w, h, body


def tile_icon(size, src="mark-tile.svg"):
    vb = re.search(r'viewBox="([^"]+)"', (SRC / src).read_text()).group(1)
    return size, size, None, svg_doc(size, size, svg_inner(SRC / src), vb)


JOBS = {}


def job(path, spec):
    JOBS[path] = spec


for wd in (512, 1024, 2048):
    job(f"logo/lockup-bg-{wd}.png", lockup_canvas(wd, 1.25, True))
    job(f"logo/lockup-transparent-{wd}.png", lockup_canvas(wd, 0.25, False))
job("logo/monogram-transparent-1024.png", mark_square(1024, None, 0.80))
for wd in (512, 1024, 2048):
    job(f"logo/lockup-light-bg-{wd}.png", lockup_canvas(wd, 1.25, True, light=True))
    job(f"logo/lockup-light-transparent-{wd}.png", lockup_canvas(wd, 0.25, False, light=True))
job("logo/monogram-light-transparent-1024.png", mark_square(1024, None, 0.80, light=True))
for sz in (400, 800, 1024):
    job(f"avatar/avatar-{sz}.png", mark_square(sz, C["raised"], 0.56))
job("avatar/monogram-avatar-1024.png", mark_square(1024, C["bg"], 0.56))
BANNERS = [
    ("discord-profile", 680, 240, 0.50),
    ("discord-server", 960, 540, 0.56),
    ("social-share", 1200, 630, 0.56),
    ("thumbnail", 1280, 720, 0.56),
    ("title-card", 1920, 1080, 0.50),
    ("title-card", 3840, 2160, 0.50),
    ("twitch", 1920, 480, 0.40),
    ("wide-header", 1584, 396, 0.40),
    ("x-header", 1500, 500, 0.40),
    ("youtube-channel", 2560, 1440, 1100 / 2560),  # inside the 1546x423 centre safe area
]
for name, w, h, frac in BANNERS:
    job(f"banner/{name}-{w}x{h}.png", banner(w, h, w * frac))
job("icon/app-icon-256.png", tile_icon(256))
ICO_SIZES = {16: "mark-tile-16.svg", 24: "mark-tile-24.svg", 32: "mark-tile-32.svg", 48: "mark-tile-48.svg"}
ICO_ALL = (16, 24, 32, 48, 64, 128, 256)


def render_all():
    from playwright.sync_api import sync_playwright

    pngs = {}
    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel="msedge")
        page = browser.new_page(device_scale_factor=1)

        def shot(w, h, doc, transparent):
            page.set_viewport_size({"width": w, "height": h})
            page.set_content(f'<html><body style="margin:0;background:transparent">{doc}</body></html>')
            return page.screenshot(omit_background=transparent, clip={"x": 0, "y": 0, "width": w, "height": h})

        for rel, spec in JOBS.items():
            w, h, body = spec[:3]
            doc = spec[3] if len(spec) > 3 else svg_doc(w, h, body)
            out = DIST / rel
            out.parent.mkdir(parents=True, exist_ok=True)
            out.write_bytes(shot(w, h, doc, True))
            pngs[rel] = out
        ico_imgs = []
        for sz in ICO_ALL:
            w, h, _, doc = tile_icon(sz, ICO_SIZES.get(sz, "mark-tile.svg"))
            img = Image.open(io.BytesIO(shot(w, h, doc, True))).convert("RGBA")
            img.save(SCRATCH / f"ico-{sz}.png")
            ico_imgs.append(img)
        browser.close()
    ico = DIST / "icon/melee-rs.ico"
    ico_imgs[-1].save(ico, format="ICO", sizes=[(s, s) for s in ICO_ALL], append_images=ico_imgs[:-1])
    return pngs


def write_colors():
    lines = ["melee.rs palette", ""]
    for name, hexv, use in PALETTE:
        r, g, b = (int(hexv[i:i + 2], 16) for i in (1, 3, 5))
        lines.append(f"{name:<8} {hexv}  rgb({r}, {g}, {b})  {use}")
    lines += ["", "fonts (crates/server/assets/fonts/raster/, SIL Open Font License 1.1)", ""]
    for role, fam, files, lic, use in FONT_LINES:
        lines.append(f"{role:<8} {fam:<22} {files:<34} {lic:<26} {use}")
    (DIST / "COLORS.txt").write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")


def contact_sheet(pngs):
    mono = ImageFont.truetype(str(FONTS / "hasklig-400.ttf"), 18)
    W, margin, gap, row_h = 2400, 48, 32, 300
    dark = [(r, p) for r, p in pngs.items() if "-light-" not in r]
    light = [(r, p) for r, p in pngs.items() if "-light-" in r]
    items = dark + [("icon/melee-rs.ico (16 24 32 48 64 128 256)", None), ("BREAK", None)] + light
    rows, row, x = [], [], margin
    for rel, p in items:
        if rel == "BREAK":
            rows.append(row)
            row, x = [], margin
            continue
        if p is None:
            im = Image.new("RGBA", (sum(ICO_ALL) + 12 * len(ICO_ALL), 256), (0, 0, 0, 0))
            xx = 0
            for sz in ICO_ALL:
                im.alpha_composite(Image.open(SCRATCH / f"ico-{sz}.png"), (xx, 256 - sz))
                xx += sz + 12
        else:
            im = Image.open(p).convert("RGBA")
        k = min(row_h / im.height, (W - 2 * margin) / im.width, 1.0)
        th = im.resize((max(1, round(im.width * k)), max(1, round(im.height * k))), Image.LANCZOS)
        slot = max(th.width, round(mono.getlength(rel)))
        if x + slot > W - margin and row:
            rows.append(row)
            row, x = [], margin
        if "-light-" in rel:
            back = "white"
        elif p is None or "transparent" in rel or "icon/" in rel:
            back = "checker"
        else:
            back = None
        row.append((rel, th, back))
        x += slot + gap
    rows.append(row)
    H = margin + sum(max(t.height for _, t, _ in r) + 40 + gap + 32 for r in rows) + margin
    sheet = Image.new("RGBA", (W, H), C["bg"])
    draw = ImageDraw.Draw(sheet)
    y = margin
    for r in rows:
        rh = max(t.height for _, t, _ in r)
        x = margin
        for rel, th, checker in r:
            ty = y + rh - th.height
            if checker == "white":
                pad = 0
                draw.rectangle([x - pad, ty - pad, x + th.width + pad - 1, ty + th.height + pad - 1], fill="#ffffff")
            elif checker:
                cb = Image.new("RGBA", th.size, "#2a3038")
                cd = ImageDraw.Draw(cb)
                for cy in range(0, th.height, 12):
                    for cx in range(0, th.width, 12):
                        if (cx // 12 + cy // 12) % 2:
                            cd.rectangle([cx, cy, cx + 11, cy + 11], fill="#3a4250")
                sheet.alpha_composite(cb, (x, ty))
            sheet.alpha_composite(th, (x, ty))
            draw.text((x, y + rh + 10), rel, font=mono, fill=C["text-2"])
            x += max(th.width, round(mono.getlength(rel))) + gap
        y += rh + 40 + gap + 32
    sheet.convert("RGB").save(DIST / "contact-sheet.png")


def main():
    os.environ["TEMP"] = os.environ["TMP"] = str(SCRATCH)
    if DIST.exists():
        shutil.rmtree(DIST)
    DIST.mkdir(parents=True)
    SCRATCH.mkdir(parents=True, exist_ok=True)
    write_sources()
    pngs = render_all()
    write_colors()
    contact_sheet(pngs)
    for p in sorted(DIST.rglob("*")):
        if p.is_file():
            extra = ""
            if p.suffix == ".png":
                extra = "%dx%d" % Image.open(p).size
            print(f"{p.relative_to(DIST).as_posix():<44} {extra}")


if __name__ == "__main__":
    main()
