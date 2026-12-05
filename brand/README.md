# melee.rs brand kit

Sources and render script are in git; the rendered kit goes to `brand/dist/` (git-ignored).

## Re-render

```
python brand/render.py
```

Needs Python 3 with fontTools, Pillow and Playwright, and Microsoft Edge installed
(Playwright drives it with `channel="msedge"`). Nothing is fetched from the web: the wordmark
is outlined from the repo's TTF. Browser temp files go to `.superpowers/brand-tmp/`.
The script deletes and rebuilds `brand/dist/`, and rewrites `src/wordmark.svg` and `src/lockup.svg`.

## Sources (`brand/src/`)

| file | content |
|---|---|
| `mark.svg` | bracket mark, 32-unit box (same as `#i-mark` in `crates/server/assets/shell.html`) |
| `mark-tile.svg` | mark on a `#12161b` tile, rx 7 (the site favicon); icons 64 px and up |
| `mark-tile-48.svg`, `mark-tile-32.svg`, `mark-tile-24.svg`, `mark-tile-16.svg` | pixel-fitted tiles for the small `.ico` sizes (lines on whole pixels, 2 px at 16) |
| `wordmark.svg` | MELEE.RS outlined, generated |
| `lockup.svg` | mark + wordmark as in the site header, generated |

Lockup geometry: mark in a 30 px box, wordmark 24 px, letter-spacing 0.02em, gap = `GAP_CAPS`
(in `render.py`) x cap height from the dot's right edge to the M's left edge,
cap height centred on the mark's centre line.

Light version (`-light-` files): mark and wordmark #0a0c0e, dot and full stop #ff5a36
(3.1:1 on white). Set by `LIGHT_INK` / `LIGHT_ACCENT` in `render.py`.

## Rendered files (`brand/dist/`)

| file | size |
|---|---|
| `COLORS.txt` | palette (name, hex, rgb) and fonts |
| `contact-sheet.png` | 2400 wide, every file below |
| `logo/lockup-bg-512.png`, `-1024`, `-2048` | 512x203, 1024x407, 2048x813 |
| `logo/lockup-transparent-512.png`, `-1024`, `-2048` | 512x113, 1024x225, 2048x451 |
| `logo/monogram-transparent-1024.png` | 1024x1024 |
| `logo/lockup-light-bg-512.png`, `-1024`, `-2048` | 512x203, 1024x407, 2048x813 (on #ffffff) |
| `logo/lockup-light-transparent-512.png`, `-1024`, `-2048` | 512x113, 1024x225, 2048x451 |
| `logo/monogram-light-transparent-1024.png` | 1024x1024 |
| `avatar/avatar-400.png`, `-800`, `-1024` | 400x400, 800x800, 1024x1024 (mark on `#12161b`) |
| `avatar/monogram-avatar-1024.png` | 1024x1024 (mark on `#0a0c0e`) |
| `banner/discord-profile-680x240.png` | 680x240 |
| `banner/discord-server-960x540.png` | 960x540 |
| `banner/social-share-1200x630.png` | 1200x630 |
| `banner/thumbnail-1280x720.png` | 1280x720 |
| `banner/title-card-1920x1080.png` | 1920x1080 |
| `banner/title-card-3840x2160.png` | 3840x2160 |
| `banner/twitch-1920x480.png` | 1920x480 |
| `banner/wide-header-1584x396.png` | 1584x396 |
| `banner/x-header-1500x500.png` | 1500x500 |
| `banner/youtube-channel-2560x1440.png` | 2560x1440 (logo inside the 1546x423 centre safe area) |
| `icon/app-icon-256.png` | 256x256 |
| `icon/melee-rs.ico` | 16, 24, 32, 48, 64, 128, 256 |

## Fonts

From `crates/server/assets/fonts/raster/`, all SIL Open Font License 1.1 (licence text next to each font).

| font | files | licence |
|---|---|---|
| Barlow Condensed 700 | `barlow-condensed-700.ttf` | `barlow-condensed-OFL.txt` |
| Hasklig 400, 500 | `hasklig-400.ttf`, `hasklig-500.ttf` | `hasklig-OFL.txt` |
| Inter 400, 600 | `inter-400.ttf`, `inter-600.ttf` | `inter-OFL.txt` |

The wordmark in the PNGs and in `wordmark.svg` / `lockup.svg` is Barlow Condensed 700 outlines.
