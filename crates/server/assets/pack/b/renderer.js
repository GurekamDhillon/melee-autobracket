// Renderer B: Three.js over zero-copy views of the Rust core's buffers.
// The wrapper comes from the core in world space (the ribbon sim owns it); the bottom cup is
// pack-local and follows uniforms.pack_model (pose + reveal drop); the cards are one instanced
// draw straight off the core's CardInstance array.
import * as THREE from '../vendor/three/build/three.module.js';
import { EffectComposer } from '../vendor/three/examples/jsm/postprocessing/EffectComposer.js';
import { RenderPass } from '../vendor/three/examples/jsm/postprocessing/RenderPass.js';
import { UnrealBloomPass } from '../vendor/three/examples/jsm/postprocessing/UnrealBloomPass.js';
import { OutputPass } from '../vendor/three/examples/jsm/postprocessing/OutputPass.js';
import { WRAPPER_VERT, WRAPPER_FRAG, STRIP_FRAG } from './shaders/wrapper.glsl.js';
import { CARD_VERT, CARD_FRAG, BURST_VERT, BURST_FRAG } from './shaders/card.glsl.js';

const MESH = { wrapper: 0, cup: 1, card: 2 };
const LIGHT_DIR = new THREE.Vector3(-0.4, 0.8, 0.6).normalize();
export const MAX_CARDS = 14, INSTANCE_FLOATS = 20;
// FrameUniforms float offsets
const U = { packModel: 16, tiltBurst: 40, misc: 44 };
const BURST_COLOR = [null, [0.35, 0.65, 1.0], [0.8, 0.45, 1.0], [1.0, 0.78, 0.35]];

// Zero-copy typed-array views on wasm memory. When the memory grows, its old ArrayBuffer is
// detached: every bound attribute gets a fresh view on the new buffer (same pointer, same
// length, because the core never reallocates) and is re-uploaded. Other packs on the same page
// share the memory, so growth can come from anywhere.
class Views {
  constructor(bridge, memory) { this.bridge = bridge; this.memory = memory; this.bound = []; this.byteLength = memory.buffer.byteLength; }
  make(T, mesh, attr) { return new T(this.memory.buffer, this.bridge.mesh_ptr(mesh, attr), this.bridge.mesh_len(mesh, attr)); }
  attribute(T, mesh, attr, itemSize) {
    return this.bind(new THREE.BufferAttribute(this.make(T, mesh, attr), itemSize), () => this.make(T, mesh, attr));
  }
  // any object with .array and .needsUpdate (BufferAttribute, InterleavedBuffer)
  bind(target, make) { this.bound.push({ target, make }); return target; }
  // returns true if views were rebuilt
  refresh() {
    if (this.memory.buffer.byteLength === this.byteLength) return false;
    for (const b of this.bound) { b.target.array = b.make(); b.target.needsUpdate = true; }
    this.byteLength = this.memory.buffer.byteLength;
    return true;
  }
}

function meshGeometry(views, mesh) {
  const g = new THREE.BufferGeometry();
  g.setAttribute('position', views.attribute(Float32Array, mesh, 0, 3));
  g.setAttribute('normal', views.attribute(Float32Array, mesh, 1, 3));
  g.setAttribute('ruv', views.attribute(Float32Array, mesh, 2, 2));
  g.setAttribute('attrs', views.attribute(Float32Array, mesh, 3, 4));
  g.setIndex(views.attribute(Uint32Array, mesh, 4, 1));
  return g;
}

// The core's card mesh (MESH.card) as an instanced geometry, without the per-instance
// attributes (see cardInstances). With `views`, the attributes are zero-copy views kept fresh
// across memory growth (the opener); without, they are copies, so the bridge can be freed.
export function cardGeometry(bridge, memory, views = null) {
  const g = new THREE.InstancedBufferGeometry();
  const attr = (T, a, n) => views ? views.attribute(T, MESH.card, a, n)
    : new THREE.BufferAttribute(new T(memory.buffer, bridge.mesh_ptr(MESH.card, a), bridge.mesh_len(MESH.card, a)).slice(), n);
  g.setAttribute('position', attr(Float32Array, 0, 3));
  g.setAttribute('normal', attr(Float32Array, 1, 3));
  g.setAttribute('ruv', attr(Float32Array, 2, 2));
  g.setIndex(attr(Uint32Array, 4, 1));
  return g;
}

// Per-instance attributes off a CardInstance array (INSTANCE_FLOATS each: model matrix columns
// iM0..iM3, then iInfo = atlas slot, rarity, opacity, flash).
export function cardInstances(geometry, inst) {
  ['iM0', 'iM1', 'iM2', 'iM3', 'iInfo'].forEach((k, i) => geometry.setAttribute(k, new THREE.InterleavedBufferAttribute(inst, 4, i * 4)));
  return geometry;
}

// The cards' shader material over a card atlas (cardAtlas()); foil: per atlas slot, true = holo
// foil on. The light is fixed in world space. Disposing the material leaves the atlas texture
// (uniforms.uAtlas.value) to the caller.
export function cardMaterial(atlas, foil = []) {
  const on = new Float32Array(MAX_CARDS);
  (foil || []).forEach((f, i) => { if (i < MAX_CARDS) on[i] = f ? 1 : 0; });
  return new THREE.ShaderMaterial({
    vertexShader: CARD_VERT, fragmentShader: CARD_FRAG, side: THREE.DoubleSide,
    defines: { COLS: atlas.cols.toFixed(1), ROWS: atlas.rows.toFixed(1), BACK: '14.0' },
    uniforms: { uAtlas: { value: atlasTexture(atlas) }, uLightDir: { value: LIGHT_DIR.clone() }, uTime: { value: 0 }, uFoil: { value: Array.from(on) },
      uGlint: { value: 0 }, uTopSlot: { value: -1 } },
  });
}

function artTexture(art) {
  const t = new THREE.DataTexture(art.data, art.width, art.height, THREE.RGBAFormat);
  t.colorSpace = THREE.SRGBColorSpace;   // alpha (foil mask) stays linear
  t.wrapS = THREE.RepeatWrapping;
  t.magFilter = THREE.LinearFilter;
  t.minFilter = THREE.LinearMipmapLinearFilter;
  t.generateMipmaps = true;
  t.anisotropy = 8;
  t.needsUpdate = true;
  return t;
}

function atlasTexture(atlas) {
  const t = artTexture(atlas);
  t.wrapS = THREE.ClampToEdgeWrapping;
  return t;
}

// art: packArt(); atlas: cardAtlas(); foil: per atlas slot, true = holo foil on
export function createRenderer(canvas, bridge, memory, art, opts = {}) {
  const renderer = new THREE.WebGLRenderer({ canvas, antialias: true, preserveDrawingBuffer: !!opts.preserveDrawingBuffer });
  try {
    return build(renderer, canvas, bridge, memory, art, opts);
  } catch (e) {
    renderer.dispose(); renderer.forceContextLoss();
    throw e;
  }
}

function build(renderer, canvas, bridge, memory, art, opts) {
  // pack style effects (web/shared/styles.js); defaults = the nova look
  const fx = { burst: { kind: 'ring', scale: 1 }, wrapper: { foil: 1, sparkle: 0.35, tint: [1, 1, 1], holo: 0.6 }, glint: 0, revealBeams: false, ...(opts.effects || {}) };
  renderer.setPixelRatio(Math.min(devicePixelRatio, 2));
  renderer.toneMapping = THREE.ACESFilmicToneMapping;
  renderer.toneMappingExposure = 1.0;
  const scene = new THREE.Scene();
  scene.background = new THREE.Color(0x07060d);
  const camera = new THREE.PerspectiveCamera(35, 1, 0.05, 50);
  const composer = new EffectComposer(renderer);   // HalfFloat targets
  composer.addPass(new RenderPass(scene, camera));
  const bl = opts.bloom || { strength: 0.35, radius: 0.35, threshold: 1.4 };   // spike tuning by default
  const bloom = new UnrealBloomPass(new THREE.Vector2(1, 1), bl.strength, bl.radius, bl.threshold);
  composer.addPass(bloom);
  composer.addPass(new OutputPass());

  const [W, H, CRIMP, TEETH, TOOTH, SW] = bridge.pack_dims();
  const defines = {
    CR: (CRIMP / H).toFixed(6), TD: (TOOTH / H).toFixed(6), TEETH: TEETH.toFixed(1), ES: (0.1 / SW).toFixed(4),
  };
  const views = new Views(bridge, memory);
  const tex = artTexture(art);
  const wrapMat = new THREE.ShaderMaterial({
    vertexShader: WRAPPER_VERT, fragmentShader: WRAPPER_FRAG, side: THREE.DoubleSide, transparent: true, defines,
    uniforms: { uArt: { value: tex }, uLightDir: { value: LIGHT_DIR }, uTime: { value: 0 }, uOpacity: { value: 1 },
      // pack style (effects.wrapper)
      uFoilAmt: { value: fx.wrapper.foil }, uSparkle: { value: fx.wrapper.sparkle }, uHoloMix: { value: fx.wrapper.holo ?? 0.6 }, uTint: { value: new THREE.Vector3(...fx.wrapper.tint) } },
  });
  const stripMat = new THREE.ShaderMaterial({
    vertexShader: WRAPPER_VERT, fragmentShader: STRIP_FRAG, side: THREE.DoubleSide,
    polygonOffset: true, polygonOffsetFactor: 1, polygonOffsetUnits: 2,   // overlay lines/points win the depth test
    uniforms: { uLightDir: { value: LIGHT_DIR }, uTotal: { value: bridge.total_turns() } },
  });

  const cupMat = wrapMat.clone();   // shares the texture; keeps full opacity while the strip fades
  cupMat.uniforms.uArt.value = tex;
  cupMat.transparent = false;
  const pack = new THREE.Group();   // pack pose = the core's pack model (column-major, wasm memory)
  pack.matrixAutoUpdate = false;
  scene.add(pack);
  const wGeo = meshGeometry(views, MESH.wrapper);
  const wrapper = new THREE.Mesh(wGeo, wrapMat);   // world space
  wrapper.frustumCulled = false;
  scene.add(wrapper);
  const cup = new THREE.Mesh(meshGeometry(views, MESH.cup), cupMat);
  pack.add(cup);

  // strip overlay: rungs + both edges as lines, edge nodes as points (shares the position view)
  const nodes = bridge.wrapper_nodes(), across = bridge.wrapper_across();
  const lineIdx = [], pointIdx = [];
  for (let i = 0; i < nodes; i++) {
    const a = i * across, b = a + across - 1;
    lineIdx.push(a, b);
    if (i + 1 < nodes) lineIdx.push(a, a + across, b, b + across);
    pointIdx.push(a, b);
  }
  const lineGeo = new THREE.BufferGeometry();
  lineGeo.setAttribute('position', wGeo.getAttribute('position'));
  lineGeo.setIndex(lineIdx);
  const lines = new THREE.LineSegments(lineGeo, new THREE.LineBasicMaterial({ color: 0x0b0a14, transparent: true, opacity: 0.6 }));
  const ptGeo = new THREE.BufferGeometry();
  ptGeo.setAttribute('position', wGeo.getAttribute('position'));
  ptGeo.setIndex(pointIdx);
  const points = new THREE.Points(ptGeo, new THREE.PointsMaterial({ color: 0xffffff, size: 3.0, sizeAttenuation: false }));
  lines.frustumCulled = points.frustumCulled = false;
  scene.add(lines, points);   // world space, like the wrapper

  // cards: the core's mesh + per-instance (model, info) read in place from wasm memory
  const cardMat = cardMaterial(opts.atlas, opts.foil);
  const atlasTex = cardMat.uniforms.uAtlas.value;
  const cGeo = cardGeometry(bridge, memory, views);
  const instView = () => new Float32Array(memory.buffer, bridge.cards_ptr(), MAX_CARDS * INSTANCE_FLOATS);
  const inst = views.bind(new THREE.InstancedInterleavedBuffer(instView(), INSTANCE_FLOATS), instView);
  inst.setUsage(THREE.DynamicDrawUsage);
  cardInstances(cGeo, inst);
  cGeo.instanceCount = bridge.cards_len();
  const cards = new THREE.Mesh(cGeo, cardMat);
  cards.frustumCulled = false;
  scene.add(cards);

  // burst behind the top card when a Rare or better comes up
  const BURST_KIND = { ring: 0, confetti: 1, beams: 2 };
  const burstMat = new THREE.ShaderMaterial({
    vertexShader: BURST_VERT, fragmentShader: BURST_FRAG, transparent: true, depthWrite: false, blending: THREE.AdditiveBlending,
    uniforms: { uAge: { value: 0 }, uRarity: { value: 0 }, uKind: { value: BURST_KIND[fx.burst.kind] ?? 0 }, uColor: { value: new THREE.Color() } },
  });
  const burst = new THREE.Mesh(new THREE.PlaneGeometry(2.2, 2.2), burstMat);
  burst.frustumCulled = false;
  burst.visible = false;
  scene.add(burst);
  // light beams while the cards rise (effects.revealBeams)
  const beamMat = burstMat.clone();
  beamMat.uniforms.uKind.value = 2;
  beamMat.uniforms.uColor.value.setRGB(1.0, 0.85, 0.55);
  const beams = new THREE.Mesh(new THREE.PlaneGeometry(3.2, 3.2), beamMat);
  beams.frustumCulled = false;
  beams.visible = false;
  scene.add(beams);

  const state = { view: 'pack', zoom: 1, time: 0, viewRebuilds: 0, orbit: [0, 0], dist: 3.2, burstScale: fx.burst.scale, revealT: -1 };
  function setView(view) {
    state.view = view;
    const strip = view === 'strip';
    wrapper.material = strip ? stripMat : wrapMat;
    cup.visible = !strip;
    lines.visible = points.visible = strip;
    bloom.enabled = !strip;
  }
  // Camera orbit for inspection views (the pack pose itself comes from the core).
  function setPose(yawDeg, pitchDeg) { state.orbit = [THREE.MathUtils.degToRad(yawDeg), THREE.MathUtils.degToRad(pitchDeg)]; placeCamera(); }
  function placeCamera() {
    const [yaw, pitch] = state.orbit;
    const d = state.dist / state.zoom;
    camera.position.set(-Math.sin(yaw) * Math.cos(pitch) * d, -Math.sin(pitch) * d, Math.cos(yaw) * Math.cos(pitch) * d);
    camera.lookAt(0, 0, 0);
  }
  function resize(w, h) {
    renderer.setSize(w, h, false);   // never touches canvas.style (CSP: no inline styles)
    composer.setSize(w, h);
    bridge_set_viewport(w, h);
    camera.aspect = w / h;
    state.dist = w / h < 0.8 ? 3.2 / (w / h / 0.8) : 3.2;   // keep the pack framed on portrait screens
    placeCamera();
    camera.updateProjectionMatrix();
  }
  function bridge_set_viewport(w, h) { if (bridge.set_viewport) bridge.set_viewport(w, h); }
  function setZoom(z) { state.zoom = z; placeCamera(); }
  function frame(dt) {
    state.time += dt;
    if (views.refresh()) state.viewRebuilds++;
    if (bridge.wrapper_dirty()) {
      for (const k of ['position', 'normal', 'attrs']) wGeo.getAttribute(k).needsUpdate = true;
    }
    const u = new Float32Array(memory.buffer, bridge.uniforms_ptr(), 48);
    pack.matrix.fromArray(u, U.packModel);
    pack.matrixWorldNeedsUpdate = true;
    const packOp = u[U.misc];
    cupMat.uniforms.uOpacity.value = packOp;
    cupMat.transparent = packOp < 0.999;
    cupMat.depthWrite = packOp > 0.999;
    cup.visible = state.view !== 'strip' && packOp > 0.001;
    // The light stays fixed in world space (spike look): uniforms.light_dir turns with the tilt,
    // which would cancel most of the foil shift when the pointer moves.
    cGeo.instanceCount = bridge.cards_len();
    inst.needsUpdate = true;
    cards.visible = state.view !== 'strip';
    // burst: behind the top card, facing the camera
    const age = u[U.tiltBurst + 2], rar = u[U.tiltBurst + 3];
    const phase = u[39];
    // reveal beams: from the start of Revealing, over the reveal plus 0.8 s
    state.revealT = phase >= 2 && phase < 4 ? (state.revealT < 0 ? 0 : state.revealT + dt) : -1;
    const beamAge = state.revealT / ((opts.revealSeconds ?? 1.2) + 0.8);
    beams.visible = fx.revealBeams && state.revealT >= 0 && beamAge < 1 && cards.visible;
    if (beams.visible) { beamMat.uniforms.uAge.value = beamAge; beams.position.set(0, 0.2, 0.3); }
    cardMat.uniforms.uTopSlot.value = inst.array[bridge.top_card() * INSTANCE_FLOATS + 16];
    cardMat.uniforms.uGlint.value = phase >= 3 && phase < 4 ? fx.glint : 0;
    burst.visible = age >= 0 && age < 1 && rar >= 1 && cards.visible && state.burstScale > 0;
    if (burst.visible) {
      const top = bridge.top_card(), a = inst.array, o = top * INSTANCE_FLOATS;
      burst.position.set(a[o + 12], a[o + 13], a[o + 14] - 0.05);
      burstMat.uniforms.uAge.value = age;
      burstMat.uniforms.uRarity.value = rar;
      burstMat.uniforms.uColor.value.setRGB(...BURST_COLOR[Math.min(3, rar)]).multiplyScalar(state.burstScale);
    }
    const op = bridge.strip_opacity();
    wrapMat.uniforms.uOpacity.value = op;
    wrapper.visible = op > 0.001;
    wrapMat.depthWrite = op > 0.999;
    wrapMat.uniforms.uTime.value = cupMat.uniforms.uTime.value = cardMat.uniforms.uTime.value = state.time;
    composer.render();
  }
  function dispose() {
    for (const g of [wGeo, cup.geometry, lineGeo, ptGeo, cGeo, burst.geometry]) g.dispose();
    wrapMat.dispose(); cupMat.dispose(); stripMat.dispose(); cardMat.dispose(); burstMat.dispose(); beamMat.dispose(); beams.geometry.dispose(); atlasTex.dispose(); tex.dispose(); composer.dispose(); renderer.dispose();
    renderer.forceContextLoss();   // give the GL context back now, not at GC
  }
  setView('pack');
  return { setView, setPose, setZoom, resize, frame, dispose, stats: () => ({ viewRebuilds: state.viewRebuilds, vertices: { wrapper: wGeo.getAttribute('position').count, cup: cup.geometry.getAttribute('position').count }, triangles: { wrapper: wGeo.index.count / 3, cup: cup.geometry.index.count / 3 } }) };
}
