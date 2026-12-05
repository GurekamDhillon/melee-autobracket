# Fonts for the site and the share images

Three typefaces, self-hosted so the pages make no external requests: Barlow Condensed 700
(display), Hasklig 400 and 500 (data labels) and Inter 400 and 600 (text). All three are
licensed under the SIL Open Font License 1.1. Barlow and Inter declare no Reserved Font Name;
Hasklig's licence reserves "Source" (it is built on Adobe's Source Code Pro), a word none of its
names use, so every subset file keeps its own names. Each family's licence text is beside its files, here and in
`raster/`. The WOFF2 files are served at `/assets/fonts/<file>` (see
`crates/server/src/routes/view.rs`); the TTFs in `raster/` are compiled into the share-image
rasteriser (`crates/server/src/recap/image.rs`).

| File | Face | Licence | Bytes | SHA-256 |
|---|---|---|---|---|
| `barlow-condensed-700.woff2` | Barlow Condensed Bold, subset | `barlow-condensed-OFL.txt` | 26880 | `992125e653f0116e476290d4311ea46504f4cdbb0e6a1c4f83fcf75d8e4226a7` |
| `hasklig-400.woff2` | Hasklig Regular, subset | `hasklig-OFL.txt` | 14676 | `16c28c2435a5b7a0f111e80f7b0a70da97973c5cc1c196418f7a9c18428830f9` |
| `hasklig-500.woff2` | Hasklig Medium, subset | `hasklig-OFL.txt` | 14628 | `c4e1f28903975eee920a4b7384053a57a4c2e9d71330b7c417d52909e5e1e9fa` |
| `inter-400.woff2` | Inter Regular, subset | `inter-OFL.txt` | 26736 | `2cbefd053f403df8d0f55f822e85bff6d895055ea4d07766661b4039adf55dad` |
| `inter-600.woff2` | Inter SemiBold, subset | `inter-OFL.txt` | 27776 | `23d7bd63e63db17303691e25d1a184e9cfc31a6e1f0adc009ef34ba9581b8a48` |
| `raster/barlow-condensed-700.ttf` | the same, TrueType | `raster/barlow-condensed-OFL.txt` | 77876 | `d3b51b19989d39405cadbf79c1561f2eb690f900c483dbc69c10e2f0546d7909` |
| `raster/hasklig-400.ttf` | the same, TrueType | `raster/hasklig-OFL.txt` | 35644 | `d0192427550db17ed168a2393599ac14781c2aa85576fb0229bf9a8321077649` |
| `raster/hasklig-500.ttf` | the same, TrueType | `raster/hasklig-OFL.txt` | 35536 | `d6c3556be1d33eea9235e9ec2cfc76c32b40279fb0adf583fd75772251364f6e` |
| `raster/inter-400.ttf` | the same, TrueType | `raster/inter-OFL.txt` | 74720 | `8a731490c626ba9376037162bdef9bf0f76d0e4afbe376eca94a3f038d79cec5` |
| `raster/inter-600.ttf` | the same, TrueType | `raster/inter-OFL.txt` | 76644 | `abe8ee08a63950d7c928063cf5c3094ba479dc53bad7ffd4bff4fb9a7e1c83b0` |

## Sources

Each original comes from its family's own upstream, downloaded 2026-12-04.

| Original | Version | Where | Bytes | SHA-256 |
|---|---|---|---|---|
| `fonts/ttf/BarlowCondensed-Bold.ttf` | 1.422 | `https://raw.githubusercontent.com/jpt/barlow/697600fcece1685b0ba409eb82868546def9a84e/fonts/ttf/BarlowCondensed-Bold.ttf` (repo `github.com/jpt/barlow`, tag `1.422`) | 166928 | `e4fd0ebbc8b4346229f5c409f34e052b5e0d7fbcb7a7c4c30f7c5d334b4953b2` |
| `OFL.txt` (Barlow) | 1.422 | `https://raw.githubusercontent.com/jpt/barlow/697600fcece1685b0ba409eb82868546def9a84e/OFL.txt` | 4377 | `186d750eb496a4c17a76385f82be6aea2ac1cf2de074a811d63786cf374ea73f` |
| `Hasklig-1.2.zip` | 1.2 | `https://github.com/i-tu/Hasklig/releases/download/v1.2/Hasklig-1.2.zip` | 2242002 | `9cd35a7449b220dc84f9516c57817e147003fc905a477f1ec727816d9d8a81d4` |
| ↳ `TTF/Hasklig-Regular.ttf` | | in that zip | 148832 | `c067947861e55f014dcbf2916a414f3928bd0f1e78926cba39195310fa74273a` |
| ↳ `TTF/Hasklig-Medium.ttf` | | in that zip | 148336 | `db40a7e1d34ed3aff4357fd9bc8ed33ce123e059a9aa59e6a85d0d742d73064d` |
| `LICENSE.md` (Hasklig) | 1.2 | `https://raw.githubusercontent.com/i-tu/Hasklig/a947db2f338fee488e0cc9f61a38fafd62640756/LICENSE.md` (repo `github.com/i-tu/Hasklig`, tag `v1.2`; the release zip has no licence file) | 4578 | `b4c7aedade9a89833c14e1ec8eb5bd7e9ffece58eae0d5b800e00ca42abd418b` |
| `Inter-4.1.zip` | 4.1 | `https://github.com/rsms/inter/releases/download/v4.1/Inter-4.1.zip` | 33707794 | `9883fdd4a49d4fb66bd8177ba6625ef9a64aa45899767dde3d36aa425756b11e` |
| ↳ `extras/ttf/Inter-Regular.ttf` | | in that zip | 411640 | `40d692fce188e4471e2b3cba937be967878f631ad3ebbbdcd587687c7ebe0c82` |
| ↳ `extras/ttf/Inter-SemiBold.ttf` | | in that zip | 419744 | `78a843fade9d4612a5567302fb595b56976eb5fcebf4fea5a5912d638bafcde3` |
| ↳ `LICENSE.txt` | | in that zip | 4380 | `262481e844521b326f5ecd053e59b98c8b2da78c8ee1bdbb6e8174305e54935a` |

The licence files here are those three files under new names (`barlow-condensed-OFL.txt`,
`hasklig-OFL.txt`, `inter-OFL.txt`): Barlow's and Inter's byte for byte; Hasklig's with its CRLF
line ends made LF, as every file under `assets/` is (`.gitattributes`), and otherwise unchanged
(4485 bytes, SHA-256 `2e14ee65e55dbcc7d66347cd7c76a10a1a18ac49dd7989a2b3838b479676f746`).

## How the files were produced

With Python 3, `fonttools==4.63.0` and `brotli` installed, the five TTFs above saved under their
upstream names in one directory:

    bash tools/build-fonts.sh python <dir with the originals> <output dir>

For each face it runs `fontTools subset` twice, once with `--flavor=woff2` (the page font) and
once without (the `raster/` TTF), with:

    --unicodes=U+0020-007E,U+00A0-024F,U+1E00-1EFF,U+2010-2027,U+2030,U+2039,U+203A,U+20AC,
               U+2122,U+2190-2193,U+2212,U+25B4,U+25B8,U+25BE,U+25C2
    --layout-features=kern,mark,mkmk,ccmp,locl,tnum,lnum --no-hinting --desubroutinize
    --notdef-outline --name-IDs=0,1,2,3,4,5,6,13,14,16,17

The subset covers Basic Latin, Latin-1 Supplement, Latin Extended-A and -B and Latin Extended
Additional, general punctuation, the euro and trade mark signs, the four arrows, the minus sign
and the small triangles (where a face has them). Text in other scripts falls back to system
fonts. Name IDs 16 and 17 are kept so the rasteriser finds each face by its family ("Barlow
Condensed", "Hasklig", "Inter") and weight.

`fonttools` stamps the build time into each file, so a rebuild matches these hashes in glyphs
and tables but not always byte for byte.

Hasklig's code ligatures (`->`, `>=` and the like) live in its `calt` feature, which the subset
leaves out, so they cannot fire; the stylesheet also sets `font-variant-ligatures: none` on mono
text.
