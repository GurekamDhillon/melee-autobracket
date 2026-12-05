#!/usr/bin/env python3
"""Writes Moonwalk as one HTML file a player opens from disk: no server, no install, no requests.

    python tools/moonwalk_standalone.py <out.html> [--art <dir>] [--costumes all|0] [--raw-art]
                                       [--model <evalbar.bin>] [--danger <danger.bin>]
                                       [--punish <punish.bin>] [--habits <habits_pop.json>]

The file carries, inline:
- the page's CSS (crates/server/assets/site.css) with both fonts as data: URLs (34 KB);
- the page's markup and script (crates/server/assets/pages/moonwalk.{html,js}) and the stats
  engine's glue (crates/server/assets/pages/engine.js), as the server's page has them;
- the committed engine (crates/server/assets/stats_engine/stats_engine.wasm, which carries
  Moonwalk's parser) as base64 in #engine-wasm. Browsers do not fetch wasm from file://, so
  engine.js decodes it and calls WebAssembly.instantiate.

The shared site script is replaced by the one helper the page uses (`AB.el`), so the file holds no
request code beyond engine.js's own fetches (the wasm, models), which never run here. A CSP meta
tag allows the inline code, data: images and fonts, and the frame pass's blob: workers, and
forbids every connection (`connect-src 'none'`).

`--art <dir>` embeds an art pack (`manifest.json`, `<internal id>/<costume>/{css,stock}.png`) as
data: URLs, every costume by default, so panels show the costume actually played (portraits
scaled and stored as WebP unless `--raw-art`; needs Pillow). The page then shows the pack's
credit wherever its pictures are. Art packs are private: never commit one, and write the output
outside the repository (the script refuses an art build inside it).

`--model <file>` embeds win% weights (`GMEVAL01`, e.g. evalbar-noskill.bin) as base64, so the frame
pass draws each game's win% line and the page shows the Moments tab, with the Lunar Melee credit.
Weights are never committed either; the script refuses a model build inside the repository too.

`--danger`, `--punish` (`GMSITE01` weights) and `--habits` (the habits population table, JSON)
embed the site models the same way (as base64 in #mw-site-<kind>), so the frame pass also reads
each game's danger, openings and habits, and the page shows its Danger, Openings and Habits tabs,
with the Lunar Melee credit. The server's page gets them from the server instead; this file makes
no request. They are refused inside the repository too.
"""

import argparse
import base64
import json
import os
import re
import sys

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), ".."))
ASSETS = os.path.join(ROOT, "crates", "server", "assets")


def read(*parts):
    with open(os.path.join(ASSETS, *parts), encoding="utf-8") as f:
        return f.read()


def b64(path):
    with open(path, "rb") as f:
        return base64.b64encode(f.read()).decode("ascii")


def data_url(path, mime):
    return "data:%s;base64,%s" % (mime, b64(path))


def encode_image(path, kind, raw):
    """A data: URL for one picture. Unless `raw`, portraits are scaled to at most 360 px high
    and stored as WebP (quality 82, alpha kept), stock icons scaled to 64 px PNG: what the page
    and the share image draw, at a fraction of the bytes. Needs Pillow; without it, as is."""
    if raw:
        return data_url(path, "image/png")
    try:
        from PIL import Image
    except ImportError:
        return data_url(path, "image/png")
    import io

    im = Image.open(path).convert("RGBA")
    limit = 360 if kind == "css" else 64
    if max(im.size) > limit:
        scale = limit / (im.size[1] if kind == "css" else max(im.size))
        im = im.resize((max(1, round(im.size[0] * scale)), max(1, round(im.size[1] * scale))), Image.LANCZOS)
    buf = io.BytesIO()
    if kind == "css":
        im.save(buf, "WEBP", quality=82, method=6)
        mime = "image/webp"
    else:
        im.save(buf, "PNG", optimize=True)
        mime = "image/png"
    return "data:%s;base64,%s" % (mime, base64.b64encode(buf.getvalue()).decode("ascii"))


def art_json(art_dir, costumes, raw):
    """`{"<internal id>/<costume>": {"css": url, "stock": url}}` for the pack's characters."""
    with open(os.path.join(art_dir, "manifest.json"), encoding="utf-8") as f:
        manifest = json.load(f)
    out = {}
    for cid, info in manifest.get("chars", {}).items():
        if not cid.isdigit():
            continue
        picks = info.get("costumes", [])
        if costumes == "0":
            picks = picks[:1]
        for costume in picks:
            base = os.path.join(art_dir, cid, str(int(costume)))
            entry = {}
            for kind in ("css", "stock"):
                path = os.path.join(base, kind + ".png")
                if os.path.isfile(path):
                    entry[kind] = encode_image(path, kind, raw)
            if entry:
                out["%s/%d" % (cid, int(costume))] = entry
    # `</` never occurs in base64 or the keys, so the JSON is safe inside a <script> block.
    return json.dumps(out, separators=(",", ":"))


def model_b64(path):
    with open(path, "rb") as f:
        data = f.read()
    if data[:8] != b"GMEVAL01":
        sys.exit("not GMEVAL01 weights: " + path)
    return base64.b64encode(data).decode("ascii")


def site_b64(path, kind):
    with open(path, "rb") as f:
        data = f.read()
    if kind == "habits":
        try:
            table = json.loads(data.decode("utf-8"))
        except ValueError:
            sys.exit("not a habits population table (JSON): " + path)
        if not isinstance(table, dict) or "cells" not in table:
            sys.exit("not a habits population table: " + path)
    elif data[:8] != b"GMSITE01":
        sys.exit("not GMSITE01 weights: " + path)
    return base64.b64encode(data).decode("ascii")


def build(art_dir=None, costumes="all", raw=False, model=None, site=None):
    # The site's styles and Moonwalk's own, as the server serves the page.
    css = read("site.css") + "\n" + read("pages", "moonwalk.css")
    names = sorted(set(re.findall(r'"/assets/fonts/([a-z0-9-]+\.woff2)"', css)))
    assert names, "site.css names no fonts"
    for name in names:
        url = '"/assets/fonts/%s"' % name
        css = css.replace(url, '"%s"' % data_url(os.path.join(ASSETS, "fonts", name), "font/woff2"))
    body = read("pages", "moonwalk.html")
    script = read("pages", "engine.js") + "\n" + read("pages", "moonwalk.js")
    wasm = b64(os.path.join(ASSETS, "stats_engine", "stats_engine.wasm"))
    art = art_json(art_dir, costumes, raw) if art_dir else None
    csp = ("default-src 'none'; script-src 'unsafe-inline' 'wasm-unsafe-eval'; "
           "style-src 'unsafe-inline'; img-src data: blob:; font-src data:; connect-src 'none'; "
           "worker-src blob:; base-uri 'none'; form-action 'none'")
    # site.js's Melee names (its CHARS and STAGES tables and their lookups), copied as they are.
    site_js = read("site.js")
    names = site_js[site_js.index("const CHARS = ["):]
    names = names[:names.index("\n", names.index("const stageName = "))]
    shim = ("const AB = (() => {\n%s\nreturn { charName, stageName, el(tag, cls, text) { "
            "const e = document.createElement(tag); "
            "if (cls) e.className = cls; if (text !== undefined && text !== null) "
            "e.textContent = String(text); return e; } };\n})();" % names)
    parts = [
        "<!doctype html>",
        '<html lang="en">',
        "<head>",
        '<meta charset="utf-8">',
        '<meta http-equiv="Content-Security-Policy" content="%s">' % csp,
        '<meta name="viewport" content="width=device-width, initial-scale=1">',
        '<meta name="color-scheme" content="dark">',
        "<title>Moonwalk</title>",
        '<link rel="icon" href="data:,">',
        "<style>\n%s\n</style>" % css,
        "</head>",
        '<body data-page="moonwalk">',
        '<div class="wrap page">',
        body,
        "</div>",
        '<script type="application/octet-stream" id="engine-wasm">%s</script>' % wasm,
    ]
    if art:
        parts.append('<script type="application/json" id="mw-art">%s</script>' % art)
    if model:
        parts.append('<script type="application/octet-stream" id="mw-model">%s</script>' % model_b64(model))
    for kind, path in sorted((site or {}).items()):
        if path:
            parts.append('<script type="application/octet-stream" id="mw-site-%s">%s</script>' % (kind, site_b64(path, kind)))
    parts.append('<script>\n"use strict";\n%s\n%s\n</script>' % (shim, script))
    parts += ["</body>", "</html>", ""]
    return "\n".join(parts)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("out", help="the HTML file to write (keep it outside the repository)")
    ap.add_argument("--art", help="an art pack directory (manifest.json at its top)")
    ap.add_argument("--costumes", choices=["0", "all"], default="all",
                    help="with --art: every costume (default; the page shows the one played) or 0 only")
    ap.add_argument("--raw-art", action="store_true",
                    help="with --art: embed the pack's PNGs unchanged (no scaling, no WebP)")
    ap.add_argument("--model", help="win%% weights (GMEVAL01) to embed; the page then shows win%% moments")
    ap.add_argument("--danger", help="danger weights (GMSITE01) to embed; the page then shows Danger")
    ap.add_argument("--punish", help="punish weights (GMSITE01) to embed; the page then shows Openings")
    ap.add_argument("--habits", help="the habits population table (JSON) to embed")
    a = ap.parse_args()
    out = os.path.abspath(a.out)
    site = {"danger": a.danger, "punish": a.punish, "habits": a.habits}
    if (a.art or a.model or any(site.values())) and out.startswith(ROOT + os.sep):
        sys.exit("refusing to write an art or model build inside the repository: " + out)
    html = build(a.art, a.costumes, a.raw_art, a.model, site)
    os.makedirs(os.path.dirname(out), exist_ok=True)
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write(html)
    print("%s: %d bytes" % (out, len(html.encode("utf-8"))))


if __name__ == "__main__":
    main()
