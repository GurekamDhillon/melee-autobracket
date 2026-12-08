#!/usr/bin/env python3
"""Write the six legal stages' stage-select-screen icons into a private art pack.

The icons are read from MnSlMap.usd on the owner's own disc image and written beside the pack's
other stage pictures; nothing this tool writes is ever committed:

    python tools/sss_icons.py <pack dir> [--iso <disc image>] [--scale 4]

    <pack>/stages/<external stage id>/icon.png

`<pack dir>` is the folder holding `stages/` (the art pack, as `[art] dir` serves it). The disc
image comes from `--iso`, else `GW_ISO_VANILLA` (the environment, then the workspace's `.env`); its
path is never printed.

HOW THE ICONS ARE FOUND (melee/src/melee/mn/mnstagesel.c, the retail icon loop): the archive's
`MnSelectStageDataTable` holds twelve static models (mnstagesel.h, `MnSelectStageModels`). Most
stages are an `icon_stacked` model, a pair of icons: row `2i` is the root's `child->next`, row
`2i+1` its `child`, each set to matanim frame `x9 / 2 + 2`. Battlefield, Final Destination and
Dream Land are `icon_special` models at frame `x9 - 0x16`. A frame is the index into the icon's
TexAnim image table (the tables have exactly one image per frame). The joint tree and the
matanim-joint tree are walked side by side, so each icon's own TexAnim is the one used.

The archive reader and the GX texture decoder are the workspace's (`tools/mex_port/mex_hsd.py`,
`dump_menu_assets.py`), found by walking up from this file or through `GW_MEX_PORT`.
"""
from __future__ import annotations

import argparse
import os
import sys
from pathlib import Path

# external stage id -> (model, which icon of it, matanim frame); from mnStageSel_803F06D0's rows
# (stkind, x9): Yoshi's Story row 6 (0x08), Fountain of Dreams row 8 (0x0A), Pokemon Stadium
# row 18 (0x0E) are stacked; Battlefield (0x18), Final Destination (0x19), Dream Land (0x1A) special.
ICON_LARGE, ICON_RANDOM, ICON_SPECIAL, STAGE_NAME, ICON_STACKED = range(5)
STAGES = {
    8: (ICON_STACKED, "next", 0x08 // 2 + 2),
    2: (ICON_STACKED, "next", 0x0A // 2 + 2),
    3: (ICON_STACKED, "next", 0x0E // 2 + 2),
    31: (ICON_SPECIAL, "root", 0x18 - 0x16),
    32: (ICON_SPECIAL, "root", 0x19 - 0x16),
    28: (ICON_SPECIAL, "root", 0x1A - 0x16),
}
COLOUR = {4, 5, 6, 8, 9, 10, 14}  # RGB565, RGB5A3, RGBA8, CI4, CI8, CI14X2, CMPR


def find_mex_port() -> Path:
    env = os.environ.get("GW_MEX_PORT")
    if env:
        return Path(env)
    for p in Path(__file__).resolve().parents:
        if (p / "tools" / "mex_port" / "mex_hsd.py").is_file():
            return p / "tools" / "mex_port"
    sys.exit("tools/mex_port (mex_hsd.py) not found; set GW_MEX_PORT")


def find_iso(arg: str | None) -> str:
    if arg:
        return arg
    if os.environ.get("GW_ISO_VANILLA"):
        return os.environ["GW_ISO_VANILLA"]
    for p in Path(__file__).resolve().parents:
        env = p / ".env"
        if env.is_file():
            for line in env.read_text(encoding="utf-8", errors="replace").splitlines():
                k, _, v = line.partition("=")
                if k.strip().removeprefix("export ").strip() == "GW_ISO_VANILLA" and v.strip():
                    return v.strip().strip('"').strip("'")
    sys.exit("no disc image: pass --iso or set GW_ISO_VANILLA")


class Icons:
    def __init__(self, w, dma):
        self.w, self.dma = w, dma

    def texanims(self, mj):
        """The TexAnims of matanim joint `mj`'s own matanims."""
        out, ma = [], self.w.ptr(mj + 8)
        while ma:
            ta = self.w.ptr(ma + 8)
            while ta:
                out.append(ta)
                ta = self.w.ptr(ta)
            ma = self.w.ptr(ma)
        return out

    def subtree(self, mj, with_next=False):
        """The TexAnims of `mj` and its descendants (and its later siblings', with `with_next`)."""
        out = []
        while mj:
            out += self.texanims(mj)
            child = self.w.ptr(mj)
            if child:
                out += self.subtree(child, True)
            if not with_next:
                break
            mj = self.w.ptr(mj + 4)
        return out

    def image(self, ta, frame):
        """Frame `frame` of TexAnim `ta` as RGBA, or None when it has no such colour frame."""
        w = self.w
        imgtbl, tlttbl = w.ptr(ta + 0xC), w.ptr(ta + 0x10)
        nimg, ntlt = w.u16(ta + 0x14), w.u16(ta + 0x16)
        if not imgtbl or frame >= nimg:
            return None
        im = w.ptr(imgtbl + 4 * frame, allow_null=False)
        wd, ht, fmt = w.u16(im + 4), w.u16(im + 6), w.u32(im + 8)
        if fmt not in COLOUR:
            return None
        pal = None
        if fmt in (8, 9, 10):
            if not tlttbl or not ntlt:
                return None
            tl = w.ptr(tlttbl + 4 * (frame if ntlt == nimg else 0), allow_null=False)
            lut, tfmt, n = w.ptr(tl, allow_null=False), w.u32(tl + 4), w.u16(tl + 0xC)
            pal = self.dma.decode_palette(bytes(w.d[lut:lut + 2 * n]), tfmt, n)
        data = w.ptr(im, allow_null=False)
        return self.dma.decode_texture(bytes(w.d[data:]), wd, ht, fmt, pal), nimg


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("pack", type=Path, help="the art pack (the folder holding stages/)")
    ap.add_argument("--iso", help="the disc image (default GW_ISO_VANILLA)")
    ap.add_argument("--scale", type=int, default=4, help="upscale factor (Lanczos), 1 keeps 64x56")
    a = ap.parse_args()

    sys.path.insert(0, str(find_mex_port()))
    import dump_menu_assets as dma  # noqa: E402
    import mex_hsd  # noqa: E402
    from PIL import Image  # noqa: E402

    try:
        raw = mex_hsd.Gcm(find_iso(a.iso)).read("MnSlMap.usd")
    except (OSError, KeyError) as e:
        sys.exit(f"could not read MnSlMap.usd from the disc image ({type(e).__name__})")
    ar = mex_hsd.Archive(raw)
    w = dma.Walker(ar)
    icons = Icons(w, dma)
    table = ar.public("MnSelectStageDataTable")

    out_dir = a.pack / "stages"
    written = 0
    for stage, (model, which, frame) in sorted(STAGES.items()):
        desc = table + 0x10 + 0x10 * model
        joint, matanim = w.ptr(desc), w.ptr(desc + 8)
        if which == "root":
            mj = matanim
        else:  # the icon joints are the root's children; the matanim tree mirrors the joint tree
            first = w.ptr(matanim)
            mj = w.ptr(first + 4) if which == "next" else first
        assert joint and mj, f"stage {stage}: no icon joint"
        found = [(r[1], r[0]) for ta in icons.subtree(mj) if (r := icons.image(ta, frame))]
        if not found:
            print(f"stage {stage}: no colour TexAnim frame {frame}", file=sys.stderr)
            continue
        found.sort(key=lambda f: -f[0])  # the icon's art: the TexAnim with the most frames
        px = found[0][1]
        img = Image.fromarray(px, "RGBA")
        if a.scale > 1:
            img = img.resize((img.width * a.scale, img.height * a.scale), Image.LANCZOS)
        dst = out_dir / str(stage)
        dst.mkdir(parents=True, exist_ok=True)
        img.save(dst / "icon.png", optimize=True)
        written += 1
        print(f"stage {stage}: {px.shape[1]}x{px.shape[0]} -> stages/{stage}/icon.png")
    print(f"{written} of {len(STAGES)} icons written")
    return 0 if written == len(STAGES) else 1


if __name__ == "__main__":
    sys.exit(main())
