// The card page's one-card 3D viewer, built from the pack opener's own pieces: the core's card
// mesh (wasm, MESH.card), the opener's card material and shaders (renderer.js) and its card atlas
// (shared/art.js), so a card looks the same here as when it came out of a pack.
//
//   const v = await viewCard(container, { face, foil, rarity }, { packStyle, wasmUrl });
//   v.setPose(yawDeg, pitchDeg);   // hold a pose (until the next drag)
//   v.dispose();
//
// card: one entry as openPack takes it ({ face: URL | drawable | null, rarity, foil, foilMask? }).
// opts.requireFace: true makes viewCard throw when the card has no face or its face does not load,
// instead of showing the opener's procedural stand-in card (the card page then shows its plain
// picture, or none).
// Drag turns the card (a full-width drag = half a turn; past ±90° its back shows). The light
// stays fixed in the world, so the foil moves under the drag. Frames are drawn only while the
// card moves (drag, then the settle and idle sway), never while the page or the card is out of
// sight; reduced motion skips the sway. Pixel ratio ≤ 2.
import * as THREE from '../vendor/three/build/three.module.js';
import { cardAtlas } from '../shared/art.js';
import { resolveStyle } from '../shared/styles.js';
import { cardMaterial, cardGeometry, cardInstances, INSTANCE_FLOATS } from './renderer.js';
import { loadWasm, loadDrawable, normalizeCards } from './open-pack.js';
import { dragPose, settle, settled, shouldRender, SWAY_SECONDS } from './card-pose.js';

const CARD_HALF = [0.315, 0.44];   // the core's card mesh, half width/height (world units)
const FOV = 35, MARGIN = 1.12;

export async function viewCard(container, card, opts = {}) {
  const o = { seed: 1, packStyle: 'nova', wasmUrl: undefined, yaw: 0, pitch: 0, background: null, requireFace: false, ...opts };
  const style = resolveStyle(o.packStyle);
  const [c] = normalizeCards([card]);
  if (o.requireFace && !c.face) throw new Error('card-view: the card has no face');
  const wasmP = loadWasm(o.wasmUrl);
  wasmP.catch(() => {});   // awaited below; never an unhandled rejection if the face fails first
  const [face, mask] = await Promise.all([loadDrawable(c.face, 'card face'), loadDrawable(c.foilMask, 'card foil mask')]);
  if (o.requireFace && !face) throw new Error('card-view: the card face did not load');
  const { glue, wasm } = await wasmP;

  // The mesh is copied out of the core, so the bridge is only needed for this.
  const bridge = new glue.Bridge(o.seed >>> 0);
  let geo;
  try { geo = cardGeometry(bridge, wasm.memory); } finally { bridge.free(); }
  const atlas = cardAtlas([{ rarity: c.rarity, face, foilMask: mask, foil: c.foil }], o.seed, { ...style.art });
  const mat = cardMaterial(atlas, [c.foil]);

  // One instance: model matrix (columns), then slot 0, rarity, opacity 1, no flash.
  const inst = new THREE.InstancedInterleavedBuffer(new Float32Array(INSTANCE_FLOATS), INSTANCE_FLOATS);
  inst.setUsage(THREE.DynamicDrawUsage);
  inst.array.set([0, c.rarity, 1, 0], 16);
  cardInstances(geo, inst);
  geo.instanceCount = 1;

  const canvas = document.createElement('canvas');
  canvas.className = 'card-view-canvas';
  Object.assign(canvas.style, { display: 'block', width: '100%', height: '100%', touchAction: 'none', cursor: 'grab' });
  let renderer;
  try {
    renderer = new THREE.WebGLRenderer({ canvas, antialias: true, alpha: o.background == null });
  } catch (e) {
    geo.dispose(); mat.uniforms.uAtlas.value.dispose(); mat.dispose();
    throw e;
  }
  container.appendChild(canvas);
  renderer.setPixelRatio(Math.min(globalThis.devicePixelRatio || 1, 2));
  renderer.toneMapping = THREE.ACESFilmicToneMapping;   // as the opener
  renderer.toneMappingExposure = 1.0;
  if (o.background == null) renderer.setClearColor(0x000000, 0);
  const scene = new THREE.Scene();
  if (o.background != null) scene.background = new THREE.Color(o.background);
  const camera = new THREE.PerspectiveCamera(FOV, 1, 0.05, 50);
  const mesh = new THREE.Mesh(geo, mat);
  mesh.frustumCulled = false;
  scene.add(mesh);

  // The matrix maths reuses these every frame (the pose itself is a small new object per step).
  // XYZ: yaw about the card's own axis, then pitch about the world's, so dragging up always tips
  // the top away, face or back.
  const euler = new THREE.Euler(0, 0, 0, 'XYZ'), quat = new THREE.Quaternion(), m4 = new THREE.Matrix4();
  const ORIGIN = new THREE.Vector3(), ONE = new THREE.Vector3(1, 1, 1);
  const still = !!globalThis.matchMedia?.('(prefers-reduced-motion: reduce)').matches;
  let pose = { yaw: o.yaw, pitch: o.pitch, t: 0 };
  let free = true;          // settle after a drag (false while a setPose holds the card)
  let dragging = false, pointer = null, last = null, onScreen = true, raf = 0, prev = 0, time = 0, disposed = false;

  function place() {
    euler.set(THREE.MathUtils.degToRad(-pose.pitch), THREE.MathUtils.degToRad(pose.yaw), 0);
    m4.compose(ORIGIN, quat.setFromEuler(euler), ONE);
    m4.toArray(inst.array, 0);
    inst.needsUpdate = true;
  }
  function draw() {
    place();
    mat.uniforms.uTime.value = time;
    renderer.render(scene, camera);
  }
  const settling = () => free && !still && !settled(pose);
  const active = () => shouldRender({ dragging, settling: settling(), hidden: document.hidden || !onScreen });
  function tick(now) {
    raf = 0;
    if (disposed) return;
    const dt = Math.min((now - prev) / 1000, 0.1);
    prev = now;
    time += dt;
    if (!dragging && settling()) pose = settle(pose, dt, still);
    draw();
    if (active()) raf = requestAnimationFrame(tick);
  }
  // Start the loop if it should run and is not running; else draw the one frame asked for.
  function kick(drawNow = false) {
    if (disposed || raf) return;
    if (active()) { prev = performance.now(); raf = requestAnimationFrame(tick); }
    else if (drawNow && !document.hidden) draw();
  }

  function resize() {
    const w = Math.max(1, container.clientWidth || 1), h = Math.max(1, container.clientHeight || 1);
    renderer.setSize(w, h, false);   // leaves canvas.style alone: the stylesheet sizes the canvas
    camera.aspect = w / h;
    const tan = Math.tan(THREE.MathUtils.degToRad(FOV / 2));
    camera.position.set(0, 0, MARGIN * Math.max(CARD_HALF[1] / tan, CARD_HALF[0] / (tan * camera.aspect)));
    camera.lookAt(0, 0, 0);
    camera.updateProjectionMatrix();
    kick(true);
  }

  // One pointer drags at a time: a second finger is ignored until the first lets go.
  const onDown = (e) => {
    if (dragging || (e.button !== 0 && e.pointerType === 'mouse')) return;
    dragging = true; free = true; pointer = e.pointerId; last = [e.clientX, e.clientY];
    canvas.setPointerCapture?.(e.pointerId);
    canvas.style.cursor = 'grabbing';
    kick();
  };
  const onMove = (e) => {
    if (!dragging || e.pointerId !== pointer) return;
    const p = dragPose(pose, e.clientX - last[0], e.clientY - last[1], canvas.clientWidth);
    pose = { ...p, t: 0 };
    last = [e.clientX, e.clientY];
  };
  const onUp = (e) => {
    if (!dragging || e.pointerId !== pointer) return;
    dragging = false; pointer = null; pose.t = 0;
    canvas.releasePointerCapture?.(e.pointerId);
    canvas.style.cursor = 'grab';
    kick();
  };
  const onVisible = () => kick(true);
  canvas.addEventListener('pointerdown', onDown);
  canvas.addEventListener('pointermove', onMove);
  canvas.addEventListener('pointerup', onUp);
  canvas.addEventListener('pointercancel', onUp);
  document.addEventListener('visibilitychange', onVisible);
  const ro = new ResizeObserver(resize);
  ro.observe(container);
  const io = typeof IntersectionObserver === 'function'
    ? new IntersectionObserver((es) => { onScreen = es.some((x) => x.isIntersecting); kick(true); })
    : null;
  io?.observe(canvas);

  function teardown() {
    if (disposed) return;
    disposed = true;
    if (raf) cancelAnimationFrame(raf);
    ro.disconnect(); io?.disconnect();
    document.removeEventListener('visibilitychange', onVisible);
    canvas.removeEventListener('pointerdown', onDown);
    canvas.removeEventListener('pointermove', onMove);
    canvas.removeEventListener('pointerup', onUp);
    canvas.removeEventListener('pointercancel', onUp);
    geo.dispose(); mat.uniforms.uAtlas.value.dispose(); mat.dispose(); renderer.dispose();
    renderer.forceContextLoss();   // give the GL context back now, not at GC
    canvas.remove();
  }

  try {
    renderer.compile(scene, camera);   // shader compile up front, not on the first turn
    resize();
  } catch (e) {
    teardown();   // nothing left listening or holding the GL context
    throw e;
  }

  return {
    canvas,
    // Hold the card at a pose (degrees) until the next drag.
    setPose(yaw, pitch) {
      pose = { yaw, pitch, t: SWAY_SECONDS };
      free = false;
      kick(true);
    },
    dispose: teardown,
  };
}
