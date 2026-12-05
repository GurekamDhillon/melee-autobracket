#!/bin/bash
# usage: build-fonts.sh <python> <srcdir> <outdir>
# <srcdir> holds the upstream files under their upstream names (fonts/README.md, "Sources").
# Writes the subset WOFF2 files to <outdir> and the subset TTFs to <outdir>/raster.
set -euo pipefail
PY="$1"; SRC="$2"; O="$3"
mkdir -p "$O/raster"
# Basic Latin, Latin-1, Latin Extended-A and -B, Latin Extended Additional, general punctuation,
# the euro and trade marks, arrows, the minus sign and the small right-pointing triangle.
U="U+0020-007E,U+00A0-024F,U+1E00-1EFF,U+2010-2027,U+2030,U+2039,U+203A,U+20AC,U+2122,U+2190-2193,U+2212,U+25B4,U+25B8,U+25BE,U+25C2"
for pair in \
  "BarlowCondensed-Bold.ttf:barlow-condensed-700" \
  "Hasklig-Regular.ttf:hasklig-400" \
  "Hasklig-Medium.ttf:hasklig-500" \
  "Inter-Regular.ttf:inter-400" \
  "Inter-SemiBold.ttf:inter-600"; do
  in="$SRC/${pair%%:*}"; out="${pair##*:}"
  for flavor in woff2 ttf; do
    if [ "$flavor" = woff2 ]; then dest="$O/$out.woff2"; extra="--flavor=woff2"; else dest="$O/raster/$out.ttf"; extra=""; fi
    "$PY" -I -m fontTools subset "$in" --unicodes="$U" \
      --layout-features=kern,mark,mkmk,ccmp,locl,tnum,lnum --no-hinting --desubroutinize \
      --notdef-outline --name-IDs=0,1,2,3,4,5,6,13,14,16,17 $extra \
      --output-file="$dest"
  done
done
