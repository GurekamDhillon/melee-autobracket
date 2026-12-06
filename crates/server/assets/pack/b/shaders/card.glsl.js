import { COMMON } from './common.glsl.js';

// Cards: one instanced draw. Per-instance data comes straight from the core's CardInstance array
// (model matrix columns iM0..iM3, iInfo = atlas slot, rarity, opacity, flash).
// uFoil[slot] = 1 when the card's foil is on (openPack cards[].foil); off = matte everywhere.
export const CARD_VERT = /* glsl */ `
attribute vec2 ruv;
attribute vec4 iM0, iM1, iM2, iM3, iInfo;
uniform float uFoil[14];
varying vec2 vUv; varying vec3 vW; varying vec3 vN; varying vec4 vInfo; varying float vFoil;
void main(){
  mat4 m = mat4(iM0, iM1, iM2, iM3);
  vec4 w = m * vec4(position, 1.0);
  vW = w.xyz; vN = normalize(mat3(m) * normal);
  vUv = ruv; vInfo = iInfo;
  vFoil = uFoil[int(clamp(iInfo.x, 0.0, 13.0) + 0.5)];
  gl_Position = projectionMatrix * viewMatrix * w;
}`;

// defines: COLS, ROWS (atlas grid), BACK (back cell)
export const CARD_FRAG = /* glsl */ `
uniform sampler2D uAtlas;   // rgb = face (sRGB), a = foil mask
uniform vec3 uLightDir; uniform float uTime;
uniform float uGlint, uTopSlot;   // pack style: gold sweep over the top card (0 = off)
varying vec2 vUv; varying vec3 vW; varying vec3 vN; varying vec4 vInfo; varying float vFoil;
${COMMON}
vec2 cellUv(float cell, vec2 uv){
  float cx = mod(cell, COLS), cy = floor(cell / COLS);
  uv = clamp(uv, vec2(0.002), vec2(0.998));   // keep mips inside the cell
  return vec2((cx + uv.x) / COLS, (cy + 1.0 - uv.y) / ROWS);
}
void main(){
  vec3 V = normalize(cameraPosition - vW);
  vec3 N = normalize(vN); if (!gl_FrontFacing) N = -N;
  float rar = vInfo.y;
  vec3 col;
  if (gl_FrontFacing) {
    vec4 a = texture2D(uAtlas, cellUv(floor(vInfo.x + 0.5), vUv));
    float foil = a.a * vFoil;
    float emboss = (rar >= 2.0 ? (sin((vUv.x + vUv.y) * 220.0) * 0.5 + 0.5) * 0.0004 : 0.0) * vFoil;
    N = perturb(vW, N, emboss + foil * 0.0006);
    vec3 tint = rar >= 3.0 ? vec3(1.0, 0.8, 0.45) : vec3(1.0);
    float dens = (rar >= 3.0 ? 0.6 : rar >= 2.0 ? 0.4 : rar >= 1.0 ? 0.15 : 0.0) * vFoil;
    col = shadeFoil(a.rgb, foil, N, V, vW, vUv * vec2(2.0, 2.8), dens, tint);
  } else {
    vec2 buv = vec2(1.0 - vUv.x, vUv.y);
    vec4 b = texture2D(uAtlas, cellUv(BACK, buv));
    col = shadeFoil(b.rgb, b.a * 0.6, N, V, vW, buv * 2.0, 0.05, vec3(1.0));
  }
  col *= 1.0 + vInfo.w * 1.5;   // rarity glow on the top card
  if (uGlint > 0.0 && gl_FrontFacing && abs(vInfo.x - uTopSlot) < 0.5) {
    // a narrow gold band sweeps diagonally every 2.2 s
    float s = fract(uTime / 2.2) * 2.6 - 0.8;
    float d = (vUv.x * 0.6 + vUv.y) * 0.8 - s;
    col += vec3(1.0, 0.78, 0.35) * exp(-d * d * 900.0) * 2.2 * uGlint;
  }
  gl_FragColor = vec4(col, vInfo.z);
}`;

// Burst behind a newly revealed Rare+, scaled by rarity; uAge runs 0 → 1 over the style's burst
// length. uKind: 0 ring and rays, 1 confetti, 2 slow light beams (also used while the cards rise).
export const BURST_VERT = /* glsl */ `
varying vec2 vP;
void main(){ vP = position.xy; gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0); }`;

export const BURST_FRAG = /* glsl */ `
uniform float uAge, uRarity, uKind; uniform vec3 uColor;
varying vec2 vP;
float hash11(float p){ p = fract(p * .1031); p *= p + 33.33; p *= p + p; return fract(p); }
vec3 confetti(float t){
  vec3 c = vec3(0.0);
  for (int i = 0; i < 70; i++) {
    float fi = float(i);
    float a = hash11(fi * 1.7 + 3.0) * 6.28318, sp = 0.5 + 0.8 * hash11(fi * 2.3 + 1.0);
    // burst outward, then fall
    vec2 p = vec2(cos(a), sin(a) * 0.8 + 0.35) * sp * (1.0 - pow(1.0 - t, 2.0)) - vec2(0.0, 0.7 * t * t);
    float rot = fi + t * 9.0 * (hash11(fi) - 0.5);
    vec2 q = vP - p; q = mat2(cos(rot), -sin(rot), sin(rot), cos(rot)) * q;
    float r = step(abs(q.x), 0.022) * step(abs(q.y), 0.010 + 0.008 * abs(sin(t * 20.0 + fi)));
    vec3 col = mod(fi, 4.0) < 1.0 ? vec3(1.0, 0.85, 0.3) : mod(fi, 4.0) < 2.0 ? vec3(0.1, 0.9, 0.8) : mod(fi, 4.0) < 3.0 ? vec3(1.0, 0.25, 0.5) : vec3(1.0);
    c += col * r;
  }
  return c * 1.6 * (1.0 - smoothstep(0.75, 1.0, t));
}
vec3 beams(float t){
  float ang = atan(vP.y, vP.x), r = length(vP);
  float b = 0.0;
  for (int i = 0; i < 5; i++) {
    float fi = float(i);
    float a0 = -1.9 + fi * 0.95 + 0.25 * sin(uAge * 2.0 + fi * 1.3);
    b += exp(-pow((ang - a0) * 7.0, 2.0));
  }
  float env = smoothstep(0.0, 0.15, t) * (1.0 - smoothstep(0.6, 1.0, t));
  // (1 - smoothstep, not reversed edges: those are undefined in GLSL and some drivers keep the
  // rays at full strength to the plane's square edge)
  return uColor * b * (1.0 - smoothstep(0.15, 1.05, r)) * env * 1.1;
}
void main(){
  float t = clamp(uAge, 0.0, 1.0);
  if (uKind > 1.5) { gl_FragColor = vec4(beams(t), 1.0); return; }
  if (uKind > 0.5) { gl_FragColor = vec4(confetti(t), 1.0); return; }
  float r = length(vP), ang = atan(vP.y, vP.x);
  float radius = mix(0.2, 0.95, 1.0 - pow(1.0 - t, 3.0));
  float ring = exp(-pow((r - radius) / (0.03 + 0.05 * t), 2.0));
  float n = 12.0 + 6.0 * uRarity;
  float k = floor((ang + 3.14159) / 6.28318 * n);
  float ray = smoothstep(0.9, 1.0, cos((ang * n) * 0.5) * cos((ang * n) * 0.5)) * hash11(k + 7.0);
  ray *= (1.0 - smoothstep(0.25, max(radius * 1.1, 0.26), r)) * smoothstep(0.1, 0.3, r);
  float fade = 1.0 - t;
  // everything gone before the plane's edge (half size 1.1): a round burst, never a square
  float edge = 1.0 - smoothstep(0.8, 1.08, r);
  vec3 c = uColor * (ring * 1.4 + ray * 0.9) * fade * edge * (0.5 + 0.2 * uRarity);
  gl_FragColor = vec4(c, 1.0);
}`;
