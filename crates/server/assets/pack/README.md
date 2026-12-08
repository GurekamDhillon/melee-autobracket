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

Local addition (not yet upstream): the card page's one-card viewer. `b/card-view.js`
(`viewCard`: one card in the opener's card material over the core's card mesh, turned by drag) and
`b/card-pose.js` (its pose maths, no imports) are new files. To share the opener's pieces,
`b/renderer.js` exports `cardMaterial`, `cardGeometry` and `cardInstances` (factored out of
`build`, which calls them; the opener draws as before) and `b/open-pack.js` exports `loadWasm` and
`loadDrawable`. Carry these over, or upstream them, when updating from the engine;
`tests/card_view_js.rs` checks them.
