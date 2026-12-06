// Shared GLSL (ported line for line to WGSL in Task 12). Ported from the approved spike.
// Requires `uniform vec3 uLightDir;` declared before inclusion.
export const COMMON = /* glsl */ `
// HOLO_MIX: rainbow film vs plain metal in foil (0.6 = the approved look); a shader may define it
// (the wrapper maps it to the pack style's uHoloMix)
#ifndef HOLO_MIX
#define HOLO_MIX 0.6
#endif
float hash12(vec2 p){ vec3 p3 = fract(vec3(p.xyx) * .1031); p3 += dot(p3, p3.yzx + 33.33); return fract((p3.x + p3.y) * p3.z); }
float vnoise(vec2 p){ vec2 i=floor(p), f=fract(p); f=f*f*(3.-2.*f);
  return mix(mix(hash12(i),hash12(i+vec2(1,0)),f.x), mix(hash12(i+vec2(0,1)),hash12(i+vec2(1,1)),f.x), f.y); }
vec3 envRadiance(vec3 d){
  vec3 col = mix(vec3(0.03,0.03,0.08), vec3(0.55,0.45,0.60), smoothstep(-0.4, 0.9, d.y));
  col += vec3(2.6,2.4,2.2) * smoothstep(0.93, 0.985, dot(d, normalize(vec3(-0.5,0.7,0.5))));
  col += vec3(1.0,1.6,3.2) * smoothstep(0.90, 0.98, dot(d, normalize(vec3(0.8,0.2,0.4))));
  col += vec3(3.0,1.2,2.2) * smoothstep(0.92, 0.99, dot(d, normalize(vec3(-0.2,-0.3,0.9))));
  col += vec3(0.5) * smoothstep(0.6, 1.0, d.z) * 0.3;
  return col;
}
vec3 thinFilm(float cosT, float thick){
  float ph = thick * 2.2 / (cosT + 0.25);
  return 0.5 + 0.5 * cos(6.2832 * (ph + vec3(0.0, 0.33, 0.67)));
}
vec3 perturb(vec3 p, vec3 N, float h){
  vec3 dpx = dFdx(p), dpy = dFdy(p);
  vec3 r1 = cross(dpy, N), r2 = cross(N, dpx);
  float det = dot(dpx, r1);
  vec3 grad = sign(det) * (dFdx(h) * r1 + dFdy(h) * r2);
  return normalize(abs(det) * N - grad);
}
float sparkle(vec2 p, vec3 N, vec3 V, float density){
  vec2 cell = floor(p); vec2 f = fract(p) - 0.5;
  if (hash12(cell) > density) return 0.0;
  vec3 jit = vec3(hash12(cell + 1.7), hash12(cell + 3.1), hash12(cell + 5.3)) - 0.5;
  vec3 nf = normalize(N + jit * 1.1);
  vec3 R = reflect(-V, nf);
  float g = pow(max(dot(R, normalize(vec3(-0.5,0.7,0.5))), 0.0), 220.0)
          + pow(max(dot(R, normalize(vec3(0.8,0.2,0.4))), 0.0), 220.0);
  return g * smoothstep(0.32, 0.0, length(f)) * 30.0;
}
vec3 shadeFoil(vec3 art, float foil, vec3 N, vec3 V, vec3 P, vec2 pat, float sparkleDensity, vec3 tint){
  vec3 L = normalize(uLightDir);
  vec3 R = reflect(-V, N);
  float ndv = clamp(dot(N, V), 0.0, 1.0);
  float diff = max(dot(N, L), 0.0);
  vec3 matte = art * (envRadiance(N) * 0.55 + diff * vec3(1.05, 1.0, 0.95) * 0.9);
  matte += vec3(0.04) * pow(max(dot(R, L), 0.0), 24.0);
  float thick = 0.55 + 0.35 * sin(pat.x * 9.0 + pat.y * 5.0) + 0.25 * vnoise(pat * 6.0);
  vec3 film = thinFilm(ndv, thick);
  vec3 env = envRadiance(R);
  vec3 metal = mix(vec3(0.95), art * 1.6 + 0.1, 0.55) * tint;
  vec3 holo = film * (0.35 + 0.65 * env);
  vec3 f = metal * env * (1.0 - HOLO_MIX) + holo * HOLO_MIX * (0.6 + 0.4 * (1.0 - ndv));
  f += sparkle(pat * 70.0, N, V, sparkleDensity) * vec3(1.0, 0.95, 0.9);
  f += vec3(1.6) * pow(max(dot(R, L), 0.0), 90.0);
  return mix(matte, f, foil);
}
`;
