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
