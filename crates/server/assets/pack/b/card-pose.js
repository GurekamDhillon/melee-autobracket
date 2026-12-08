// The card page's one-card viewer: pose maths only (no imports, no DOM), so Node can test it.
// A pose is { yaw, pitch } in degrees, plus `t`, the seconds since the card was let go (the idle
// sway's clock; absent = just let go).

export const PITCH_MAX = 35;
// Idle sway: ±SWAY_DEG of yaw, one swing per SWAY_PERIOD seconds, fading out over SWAY_SECONDS.
export const SWAY_DEG = 8, SWAY_PERIOD = 6, SWAY_SECONDS = 9;
const EASE_PER_SEC = 3;   // pose → rest: ~95 % in one second
const REST_EPS = 0.05;    // degrees

const clamp = (v, lo, hi) => Math.min(hi, Math.max(lo, v));
// yaw into (-180, 180]: the same look, so a turned card settles the short way to its face
const wrap = (deg) => { const w = ((deg % 360) + 360) % 360; return w > 180 ? w - 360 : w; };

// A pointer drag of (dxPx, dyPx) over a canvas widthPx wide: a full-width drag turns the card half
// a turn; dragging up tips its top away. Pitch is clamped to ±PITCH_MAX.
export function dragPose(pose, dxPx, dyPx, widthPx) {
  if (!(widthPx > 0)) return { yaw: pose.yaw, pitch: pose.pitch };
  return {
    yaw: pose.yaw + (dxPx / widthPx) * 180,
    pitch: clamp(pose.pitch - (dyPx / widthPx) * 180, -PITCH_MAX, PITCH_MAX),
  };
}

// The sway's yaw at time t: a slow swing whose size fades to 0 by SWAY_SECONDS.
function sway(t) {
  const fade = clamp(1 - t / SWAY_SECONDS, 0, 1);
  return SWAY_DEG * fade * fade * Math.sin((t / SWAY_PERIOD) * 2 * Math.PI);
}

// One step of the idle motion after a drag: pitch eases to 0 and yaw to the sway (around the face).
// With `still` (reduced motion), the pose is returned unchanged.
export function settle(pose, dt, still) {
  if (still) return pose;
  const t = (pose.t || 0) + dt;
  const k = 1 - Math.exp(-EASE_PER_SEC * dt);
  const yaw = wrap(pose.yaw);
  return { yaw: yaw + (sway(t) - yaw) * k, pitch: pose.pitch * (1 - k), t };
}

// At rest: the sway is over and the card faces front, so nothing moves until the next drag.
export function settled(pose) {
  return (pose.t || 0) >= SWAY_SECONDS && Math.abs(wrap(pose.yaw)) < REST_EPS && Math.abs(pose.pitch) < REST_EPS;
}

// Draw frames only while something moves, and never while the page is hidden.
export function shouldRender({ dragging, settling, hidden }) {
  return !hidden && (!!dragging || !!settling);
}
