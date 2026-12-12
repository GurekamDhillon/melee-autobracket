// Public entry for embedding (e.g. on the ladder site):
//
//   const pack = await openPack(container, cards, { seed, onDone, ... });
//   pack.destroy();
//
// cards: optional array, one entry per card (empty or omitted = procedural NOVA DRIFT cards):
//   { face: <image URL | ImageBitmap | HTMLImageElement | HTMLCanvasElement> | null,
//     rarity: 'common' | 'rare' | 'ultra' | 'secret' | 0..3,
//     foil: boolean,                    // whether the holo foil shader runs on this card
//     foilMask?: <same types as face>,  // optional: where the foil goes (white = full foil);
//                                       // without one, foil is a light layer over the whole face
//   }
// Faces are only loaded from what the caller passes; nothing is fetched from elsewhere. URL faces
// must be same-origin or served with CORS (they are read into the card atlas); a face that fails
// to load falls back to a procedural card of the same rarity, with a console warning.
// At most 14 cards; they are revealed in ascending rarity (stable), the rarest last.
//
// Sequence: twist (drag sideways) or auto-peel → the cards rise out of the pack → click / Space /
// → (or pack.next()) shows the next card → after the last card the cards fan out and
// options.onDone(pack) fires once.
// options.debug: true shows the debug panel (D toggles it, L copies the last 5 s, [ ] rigidity,
// P auto-peel, R replay). options.keys: false leaves the keyboard alone (embedding).
import * as defaultGlue from './pkg/pack_bridge.js';
import { packArt, cardAtlas, packFontsReady } from '../shared/art.js';
import { resolveStyle } from '../shared/styles.js';
import { runLoop } from '../shared/page.js';
import { createRenderer } from './renderer.js';
import { createInput } from '../shared/input.js';
import { createDebug } from '../shared/debug.js';

const RARITY = { common: 0, rare: 1, ultra: 2, secret: 3 };

export function normalizeCards(cards = []) {
  if (!Array.isArray(cards)) throw new TypeError('cards must be an array');
  return cards.map((c, i) => {
    const rarity = typeof c.rarity === 'number' ? c.rarity : RARITY[String(c.rarity ?? 'common').toLowerCase()];
    if (!(rarity >= 0 && rarity <= 3)) throw new RangeError(`card ${i}: unknown rarity ${c.rarity}`);
    return { face: c.face ?? null, foilMask: c.foilMask ?? null, rarity, foil: c.foil ?? rarity >= 1 };
  });
}

// URL / image / bitmap / canvas -> something drawImage can draw (decoded), or null on failure.
async function loadDrawable(src, what) {
  if (!src) return null;
  try {
    if (typeof src === 'string' || src instanceof URL) {
      const url = new URL(src, location.href);
      const img = new Image();
      if (url.origin !== location.origin) img.crossOrigin = 'anonymous';
      img.src = url.href;
      await img.decode();
      return img;
    }
    if (typeof HTMLImageElement !== 'undefined' && src instanceof HTMLImageElement && !src.complete) await src.decode();
    return src;
  } catch (e) {
    console.warn(`[pack] ${what} could not be loaded; using a procedural card`, e);
    return null;
  }
}

// One wasm-bindgen glue instance per wasm URL. The glue is a module singleton: the first URL used
// on the page (default or custom) takes the statically imported glue, so a single-URL page needs
// no dynamic import (bundle-safe). A further, different URL gets its own copy of the glue module
// (same file, distinct specifier) and its own memory. A failed load is not cached.
const glues = new Map();
let staticKey = null;
function loadWasm(url) {
  const key = url ? new URL(url, location.href).href : '';
  if (!glues.has(key)) {
    const useStatic = staticKey === null || staticKey === key;
    if (useStatic) staticKey = key;
    const p = (async () => {
      const glue = useStatic ? defaultGlue : await import(new URL(`./pkg/pack_bridge.js?wasm=${encodeURIComponent(key)}`, import.meta.url).href);
      const wasm = await glue.default(key ? { module_or_path: key } : undefined);
      return { glue, wasm };
    })();
    p.catch(() => { glues.delete(key); if (useStatic) staticKey = null; });
    glues.set(key, p);
  }
  return glues.get(key);
}

export async function openPack(container, cards = [], options = {}) {
  const opts = { seed: 1, view: 'pack', yaw: 0, pitch: 0, zoom: 1, wasmUrl: undefined, onDone: null, onReady: null,
    autoPeel: true, debug: false, keys: true, spikeBehaviour: false, packStyle: 'nova', ...options };
  const style = resolveStyle(opts.packStyle);
  const deck = normalizeCards(cards).slice(0, 14);
  const [{ glue, wasm }, faces] = await Promise.all([
    loadWasm(opts.wasmUrl),
    Promise.all(deck.map(async (c, i) => ({ face: await loadDrawable(c.face, `card ${i} face`), mask: await loadDrawable(c.foilMask, `card ${i} foil mask`) }))),
    packFontsReady(),   // the wrapper's words are measured and drawn once, in the loaded fonts
  ]);
  let bridge, canvas, r, ro, stop, input, debug, onKey;
  try {
    bridge = new glue.Bridge(opts.seed >>> 0);
    const pc = style.pacing;
    bridge.set_pacing(pc.peelTurnsPerSec, pc.reveal, pc.slide, pc.finalSlide ?? pc.slide, pc.fan, pc.flash, pc.burst);
    if (deck.length) bridge.set_cards(Uint32Array.from(deck.map((c) => c.rarity)));
    // atlas entries per slot: supplied cards in the caller's order, else the rolled pack
    const rarities = Array.from(bridge.card_rarities());
    const entries = rarities.map((rarity, i) => deck.length
      ? { rarity, face: faces[i].face, foilMask: faces[i].mask, foil: deck[i].foil }
      : { rarity, face: null, foil: rarity >= 1 });
    canvas = document.createElement('canvas');
    canvas.className = 'pack-canvas';
    // CSSOM writes are allowed under a strict style-src (only inline style attributes are not)
    Object.assign(canvas.style, { display: 'block', width: '100%', height: '100%', touchAction: 'none' });
    container.appendChild(canvas);
    r = createRenderer(canvas, bridge, wasm.memory, packArt(opts.seed, style.art), {
      preserveDrawingBuffer: !!opts.preserveDrawingBuffer, bloom: style.effects.bloom, effects: style.effects, revealSeconds: style.pacing.reveal, atlas: cardAtlas(entries, opts.seed, { ...style.art }), foil: entries.map((e) => e.foil) });
    r.setView(opts.view);
    r.setPose(opts.yaw, opts.pitch);
    r.setZoom(opts.zoom);
    const fit = () => r.resize(Math.max(1, container.clientWidth || 1), Math.max(1, container.clientHeight || 1));
    ro = new ResizeObserver(fit);
    ro.observe(container);
    fit();
    if (opts.spikeBehaviour) bridge.set_spike_behaviour(true);
    input = createInput(canvas, { autoPeel: opts.autoPeel, keys: opts.keys });
    debug = createDebug(container, { label: 'B', backend: 'Three.js', show: !!opts.debug, keys: opts.keys,
      config: { seed: opts.seed, spikeBehaviour: !!opts.spikeBehaviour } });
    let seed = opts.seed >>> 0;
    onKey = (e) => {
      if (e.key === '[') bridge.set_rigidity(Math.max(0, +(bridge.rigidity() - 0.1).toFixed(2)));
      if (e.key === ']') bridge.set_rigidity(Math.min(1, +(bridge.rigidity() + 0.1).toFixed(2)));
      if (e.key === 'r' || e.key === 'R') api.replay();
    };
    const t0Mount = performance.now();
    let lastPhase = -1;
    if (opts.keys) addEventListener('keydown', onKey);
    stop = runLoop((dt) => {
      dt = Math.min(dt, 0.1);
      const i = input.sample();
      const t0 = performance.now();
      bridge.step(dt, i.px, i.py, i.down, i.flags);
      const now = performance.now(), simMs = now - t0;
      const ph = bridge.phase();
      if (ph !== lastPhase) { api.timing.phases.push([ph, +((now - t0Mount) / 1000).toFixed(3)]); lastPhase = ph; }
      r.frame(dt);
      if (!api.doneFired && bridge.finished()) {
        api.doneFired = true;
        api.timing.onDone = +((performance.now() - t0Mount) / 1000).toFixed(3);
        opts.onDone?.(api);
      }
      const d = bridge.debug_stats();
      api.last = { phase: ph, mode: bridge.twist_mode() ? 'drag' : 'spin', auto: input.autoPeel, progress: bridge.progress(), total: bridge.total_turns(),
        spin: bridge.spin(), spinMax: bridge.spin_max(), yawDeg: bridge.yaw() * 180 / Math.PI, free: d[0], nodes: bridge.wrapper_nodes(),
        lengthRatio: d[1], worst: d[2], worstNode: d[3], nan: d[4] > 0, vAvg: d[5], vMax: d[6], vMaxNode: d[7], steps: d[8],
        simMs, simTime: bridge.sim_time(), rigidity: bridge.rigidity(), down: i.down };
      debug.frame(dt, api.last);
      if (++api.frames === 3) opts.onReady?.(api);
    });
  } catch (e) {
    stop?.(); ro?.disconnect(); input?.dispose(); debug?.dispose(); if (onKey) removeEventListener('keydown', onKey);
    r?.dispose(); bridge?.free(); canvas?.remove();
    throw e;
  }
  let destroyed = false;
  const api = {
    frames: 0,
    memory: wasm.memory,
    canvas,
    cards: deck,
    renderer: r,
    bridge,
    input,
    debug,
    last: null,
    doneFired: false,
    // seconds since mount: [phase, t] at each change, and when onDone fired
    timing: { phases: [], onDone: null },
    style,
    next() { input.next(); },
    debugTangent() { return Array.from(bridge.tear_tangent()); },
    replay() { bridge.reset(opts.seed >>> 0); api.doneFired = false; },
    destroy() {
      if (destroyed) return;
      destroyed = true;
      stop(); ro.disconnect(); input.dispose(); debug.dispose(); removeEventListener('keydown', onKey);
      r.dispose(); bridge.free(); canvas.remove();
    },
  };
  return api;
}

export { openPack as open_pack };
// Shared with the card page's one-card viewer (card-view.js).
export { loadWasm, loadDrawable };
