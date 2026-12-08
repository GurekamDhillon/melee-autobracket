// The card page's 3D viewer, under Node: the pure pose maths in `card-pose.js` (drag, settle,
// when to render), and the shared pieces the viewer takes from the pack opener's renderer
// (`cardMaterial`, `cardGeometry` off the wasm card mesh, `loadWasm`/`loadDrawable`), and
// `viewCard`'s refusal of a missing face under `requireFace`.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const dir = process.argv[2];
const mod = (p) => import(pathToFileURL(join(dir, "assets/pack", p)).href);
const { PITCH_MAX, dragPose, settle, shouldRender } = await mod("b/card-pose.js");

const check = (name, got, want) => {
  if (got !== want) throw new Error(name + ": " + got + " != " + want);
};
check("a full-width drag turns half a turn", dragPose({ yaw: 0, pitch: 0 }, 800, 0, 800).yaw, 180);
check("pitch is clamped", dragPose({ yaw: 0, pitch: 30 }, 0, -800, 800).pitch, PITCH_MAX);
check("pitch is clamped below", dragPose({ yaw: 0, pitch: -30 }, 0, 800, 800).pitch, -PITCH_MAX);
check("a zero-width canvas does not turn", dragPose({ yaw: 10, pitch: 0 }, 50, 0, 0).yaw, 10);
check("still holds the pose", JSON.stringify(settle({ yaw: 40, pitch: 20 }, 0.016, true)), JSON.stringify({ yaw: 40, pitch: 20 }));
check("idle eases pitch toward 0", Math.abs(settle({ yaw: 0, pitch: 20 }, 0.5, false).pitch) < 20, true);
check("idle sway stays within 8 degrees", Math.abs(settle({ yaw: 0, pitch: 0, t: 3.9 }, 0.5, false).yaw) <= 8, true);
check("idle settles a turned card toward the sway", Math.abs(settle({ yaw: 120, pitch: 0 }, 0.5, false).yaw) < 120, true);
check("hidden never renders", shouldRender({ dragging: true, settling: true, hidden: true }), false);
check("idle and settled does not render", shouldRender({ dragging: false, settling: false, hidden: false }), false);
check("dragging renders", shouldRender({ dragging: true, settling: false, hidden: false }), true);
check("settling renders", shouldRender({ dragging: false, settling: true, hidden: false }), true);

// The renderer's shared card pieces: the opener's card material and the core's card mesh.
const { cardMaterial, cardGeometry } = await mod("b/renderer.js");
const atlas = { width: 10, height: 6, data: new Uint8Array(10 * 6 * 4), cols: 5, rows: 3 };
const mat = cardMaterial(atlas, [true, false]);
check("card material: foil slot 0", mat.uniforms.uFoil.value[0], 1);
check("card material: foil slot 1", mat.uniforms.uFoil.value[1], 0);
check("card material: 14 foil slots", mat.uniforms.uFoil.value.length, 14);
check("card material: back cell", mat.defines.BACK, "14.0");
check("card material: atlas grid", mat.defines.COLS + "x" + mat.defines.ROWS, "5.0x3.0");
const glue = await mod("b/pkg/pack_bridge.js");
const wasm = glue.initSync({ module: readFileSync(join(dir, "assets/pack/b/pkg/pack_bridge_bg.wasm")) });
const bridge = new glue.Bridge(1);
const geo = cardGeometry(bridge, wasm.memory);
check("card mesh: the core's card", geo.getAttribute("position").count, bridge.mesh_len(2, 0) / 3);
check("card mesh: indexed", geo.getIndex().count, bridge.mesh_len(2, 4));
check("card mesh: instanced", geo.isInstancedBufferGeometry, true);
check("card mesh: survives memory growth", (wasm.memory.grow(1), geo.getAttribute("position").array.length > 0), true);
bridge.free();

// The opener's loaders, shared with the viewer.
const open = await mod("b/open-pack.js");
check("open-pack exports loadWasm", typeof open.loadWasm, "function");
check("open-pack exports loadDrawable", typeof open.loadDrawable, "function");
check("open-pack still exports openPack", typeof open.openPack, "function");
const view = await mod("b/card-view.js");
check("card-view exports viewCard", typeof view.viewCard, "function");
// requireFace: no face, or one that does not load, is an error (never the opener's procedural
// stand-in card), before any GL or DOM work. Under Node an image URL never loads.
const rejects = async (p) => { try { await p; return "resolved"; } catch (e) { return String(e.message); } };
check("requireFace: no face", await rejects(view.viewCard(null, { face: null, rarity: "rare" }, { requireFace: true })), "card-view: the card has no face");
check("requireFace: a face that does not load",
  await rejects(view.viewCard(null, { face: "/cards/moment/17.png", rarity: "secret" }, { requireFace: true })),
  "card-view: the card face did not load");
console.log("card view js ok");
