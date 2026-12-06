# Card pack opener (vendored)

The built web files of the 3D card pack engine (renderer B), copied from its own repo at
commit `b5307f4` (milestone 4 plus the Event, Season and Collection pack styles):

- `b/`: `open-pack.js` (the entry), `renderer.js`, `shaders/`, and `pkg/` (the wasm-bindgen
  glue and `pack_bridge_bg.wasm`);
- `shared/`: `art.js`, `styles.js`, `page.js`, `input.js`, `debug.js`;
- `vendor/three/`: Three.js 0.187.0 (core and the postprocessing addons used), MIT, with its
  `LICENSE`.

Served same-origin under `/pack/` (`src/routes/pack_assets.rs`); only the pack page loads them.
Line endings are LF. To update, copy the same files from the engine's `web/` and run
`crates/server/tests/cards.rs` and the view tests.

Local addition (not yet upstream): `shared/art.js` has a `moonwalk` layout (`drawFrontMoonwalk`,
the Moonwalk page's year pack: a moon disc, stars, the word and the year; all original). Carry it
over, or upstream it, when updating from the engine.

Local change (not yet upstream): `b/shaders/card.glsl.js`'s burst and reveal beams fade with
`1.0 - smoothstep(lo, hi, r)` instead of reversed-edge `smoothstep` (undefined in GLSL; some
drivers kept the rays at full strength to the plane's square edge), and the burst fades out before
its plane's edge, so the rare's flash is round, never clipped square. Carry it over, or upstream it.
The peel is untouched (it lives in the engine's wasm core).
