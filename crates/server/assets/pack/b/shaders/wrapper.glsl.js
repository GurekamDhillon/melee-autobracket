import { COMMON } from './common.glsl.js';

// Vertex attributes from the Rust core: position, normal, ruv (rest u,v; u continuous along
// the strip), attrs (region, across a, detached 0|1, strip t).
export const WRAPPER_VERT = /* glsl */ `
attribute vec2 ruv;
attribute vec4 attrs;
varying vec2 vUv; varying vec4 vAttrs; varying vec3 vW; varying vec3 vN;
void main(){
  vUv = ruv; vAttrs = attrs;
  vec4 w = modelMatrix * vec4(position, 1.0);
  vW = w.xyz; vN = normalize(mat3(modelMatrix) * normal);
  gl_Position = projectionMatrix * viewMatrix * w;
}`;

// defines: CR (crimp v), TD (tooth depth / H), TEETH, ES (edge scale = 0.1 / strip width)
export const WRAPPER_FRAG = /* glsl */ `
uniform sampler2D uArt;   // rgb = art (sRGB), a = foil mask
uniform vec3 uLightDir; uniform float uTime, uOpacity;
// pack style: foil mask multiplier, sparkle density, foil metal tint
uniform float uFoilAmt, uSparkle, uHoloMix; uniform vec3 uTint;
#define HOLO_MIX uHoloMix
varying vec2 vUv; varying vec4 vAttrs; varying vec3 vW; varying vec3 vN;
${COMMON}
void main(){
  float u = fract(vUv.x), v = vUv.y;   // u for maths only (zigzag, fin)
  float xs = -cos(6.2831853 * u) * 0.5 + 0.5;
  float tri = 1.0 - abs(2.0 * fract(xs * TEETH) - 1.0);
  if (v > 1.0 - TD * tri || v < TD * tri) discard;
  float a = vAttrs.y, detached = vAttrs.z, t = vAttrs.w;
  float e = min(a, 1.0 - a);
  float jag = vnoise(vec2(t * 260.0, a * 3.0)) * 0.5 + vnoise(vec2(t * 900.0, 1.0)) * 0.5;
  if (detached > 0.5 && e < 0.03 * ES * jag) discard;
  vec3 V = normalize(cameraPosition - vW);
  vec3 N = normalize(vN);
  if (!gl_FrontFacing) N = -N;
  bool crimp = v < CR || v > 1.0 - CR;
  float h = 0.0;
  if (crimp) h += sin(xs * 1400.0) * 0.0006;
  float fin = smoothstep(0.012, 0.0, abs(u - 0.75));
  h += fin * 0.0015;
  N = perturb(vW, N, h);
  vec3 col;
  if (detached > 0.5 && e < 0.045 * ES * (0.6 + jag)) {
    col = vec3(0.85, 0.83, 0.80) * (envRadiance(N) * 0.4 + 0.6);
  } else if (gl_FrontFacing) {
    // unwrapped u + repeat sampler: fract(u) would jump 1→0 at the left seam and its screen
    // derivative would pick the smallest mip there (a visible line); fract only feeds the maths
    vec4 art = texture2D(uArt, vec2(vUv.x, 1.0 - v));
    float foil = clamp(art.a * uFoilAmt, 0.0, 1.0);
    if (crimp) foil = min(1.0, 0.4 + 0.6 * uFoilAmt);
    col = shadeFoil(art.rgb, foil, N, V, vW, vec2(u * 4.0, v * 3.2), uSparkle, uTint);
    col *= 1.0 - fin * 0.35;
  } else {
    vec3 R = reflect(-V, N);
    float brush = 0.85 + 0.15 * vnoise(vec2(v * 900.0, u * 8.0));
    col = vec3(0.78, 0.80, 0.86) * envRadiance(R) * 0.65 * brush + vec3(0.05);
  }
  gl_FragColor = vec4(col, uOpacity);
}`;

// Strip-geometry debug view: each turn its own hue, light/dark alternation per node
// interval is drawn by the overlay lines, back faces darker.
export const STRIP_FRAG = /* glsl */ `
uniform vec3 uLightDir; uniform float uTotal;
varying vec2 vUv; varying vec4 vAttrs; varying vec3 vW; varying vec3 vN;
vec3 hue(float h){ return clamp(abs(fract(h + vec3(0.0, 2.0/3.0, 1.0/3.0)) * 6.0 - 3.0) - 1.0, 0.0, 1.0); }
void main(){
  float t = vAttrs.w;
  vec3 N = normalize(vN); if (!gl_FrontFacing) N = -N;
  float turn = floor(t);
  vec3 base = mix(hue(turn / 5.0 + 0.05), vec3(1.0), 0.15) * (0.75 + 0.25 * fract(t));
  float diff = 0.35 + 0.65 * max(dot(N, normalize(uLightDir)), 0.0);
  vec3 col = base * diff * (gl_FrontFacing ? 1.0 : 0.45);
  gl_FragColor = vec4(col * 0.9, 1.0);
}`;
