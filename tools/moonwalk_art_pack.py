#!/usr/bin/env python3
"""Build a Moonwalk art pack from a local copy of the Melee CSProject's "Renders and Cosmetics" folder.

The art is not part of this repo. Point this at a folder the owner downloaded and write the pack
somewhere outside the repo:

    python tools/moonwalk_art_pack.py "<csproject>/Renders and Cosmetics" <out dir> [--pose melee|csproject]

Output layout (see docs/superpowers/specs/2026-12-04-moonwalk-design.md, "Character art slots"):
    <out>/art/<internal char id>/<costume index>/css.png    (HD CSP)
    <out>/art/<internal char id>/<costume index>/stock.png  (HD stock icon)
    <out>/art/manifest.json
    <out>/art/CREDITS.txt
Costume index = CSProject's number minus one (assumed to follow the game's costume order).
"""
import json
import re
import shutil
import sys
from pathlib import Path

# CSProject file prefix -> (internal character id(s), display name). Ice Climbers fill Popo and Nana.
PREFIX = {
    "Mario": ([0], "Mario"), "Fox": ([1], "Fox"), "Captain_Falcon": ([2], "Captain Falcon"),
    "Donkey_Kong": ([3], "Donkey Kong"), "Kirby": ([4], "Kirby"), "Bowser": ([5], "Bowser"),
    "Link": ([6], "Link"), "Sheik": ([7], "Sheik"), "Ness": ([8], "Ness"), "Peach": ([9], "Peach"),
    "Ice_Climbers": ([10, 11], "Ice Climbers"), "Pikachu": ([12], "Pikachu"), "Samus": ([13], "Samus"),
    "Yoshi": ([14], "Yoshi"), "Jigglypuff": ([15], "Jigglypuff"), "Mewtwo": ([16], "Mewtwo"),
    "Luigi": ([17], "Luigi"), "Marth": ([18], "Marth"), "Zelda": ([19], "Zelda"),
    "Young_Link": ([20], "Young Link"), "Dr._Mario": ([21], "Dr. Mario"), "Falco": ([22], "Falco"),
    "Pichu": ([23], "Pichu"), "Mr._Game_and_Watch": ([24], "Mr. Game & Watch"),
    "Ganondorf": ([25], "Ganondorf"), "Roy": ([26], "Roy"),
}
CSP = re.compile(r"^(?P<p>.+)_Standard_(?P<n>\d+)_CSP_HD\.png$")


def main() -> int:
    if len(sys.argv) < 3:
        print(__doc__)
        return 2
    src, out = Path(sys.argv[1]), Path(sys.argv[2]) / "art"
    pose = "CSProject pose" if "--pose" in sys.argv and sys.argv[sys.argv.index("--pose") + 1] == "csproject" else "Melee pose"
    if not src.is_dir():
        print(f"not a folder: {src}")
        return 2
    manifest, copied, missing = {"version": 1, "source": "Melee CSProject", "pose": pose, "chars": {}}, 0, []
    for char_dir in sorted(p for p in src.iterdir() if p.is_dir()):
        base = char_dir / pose
        for csp in sorted((base / "CSPs" / "HD").glob("*_CSP_HD.png")):
            m = CSP.match(csp.name)
            if not m or m["p"] not in PREFIX:
                continue  # variants such as Peach_Daisy are skipped
            ids, name = PREFIX[m["p"]]
            costume = int(m["n"]) - 1
            stock = base / "STCs" / "HD" / f"{m['p']}_Standard_{m['n']}_STC_HD.png"
            for cid in ids:
                dst = out / str(cid) / str(costume)
                dst.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(csp, dst / "css.png")
                copied += 1
                if stock.is_file():
                    shutil.copyfile(stock, dst / "stock.png")
                else:
                    missing.append(str(stock.relative_to(src)))
                entry = manifest["chars"].setdefault(str(cid), {"name": name, "costumes": []})
                if costume not in entry["costumes"]:
                    entry["costumes"].append(costume)
    for entry in manifest["chars"].values():
        entry["costumes"].sort()
    (out / "manifest.json").write_text(json.dumps(manifest, indent=1, sort_keys=True) + "\n", encoding="utf-8")
    (out / "CREDITS.txt").write_text(
        "Character renders and stock icons: Melee CSProject (Cosmetic Standardization Project),\n"
        "https://github.com/AeonSSB/Melee-CSProject\n", encoding="utf-8")
    print(f"{len(manifest['chars'])} characters, {copied} costumes, {len(missing)} missing stock icons")
    for m in missing:
        print("  missing:", m)
    return 0


if __name__ == "__main__":
    sys.exit(main())
