// Pointer/keyboard → the one small input struct both renderers pass to the core each frame.
// createInput(canvas, {autoPeel}) -> { sample(), setAutoPeel(bool), autoPeel, dispose() }
//   sample() -> { px, py (NDC, +y up), down, flags }  flags: 1 = NEXT (edge, consumed once), 2 = AUTO_PEEL
// Space / → / a click released without dragging give NEXT; P toggles auto-peel.
// With the pointer up, deviceorientation (phones) drives px/py: ±30° → ±1.
export const FLAG_NEXT = 1, FLAG_AUTO_PEEL = 2;

export function createInput(canvas, { autoPeel = true, keys = true } = {}) {
  const s = { px: 0, py: 0, down: false, next: false, moved: 0, auto: autoPeel, tilt: null };
  canvas.style.touchAction = 'none';
  const ndc = (e) => {
    const r = canvas.getBoundingClientRect();
    return [((e.clientX - r.left) / r.width) * 2 - 1, -(((e.clientY - r.top) / r.height) * 2 - 1)];
  };
  const onDown = (e) => { canvas.setPointerCapture?.(e.pointerId); [s.px, s.py] = ndc(e); s.down = true; s.moved = 0; s.tilt = null; };
  const onMove = (e) => { const [x, y] = ndc(e); if (s.down) s.moved += Math.hypot(x - s.px, y - s.py); s.px = x; s.py = y; s.tilt = null; };
  const onUp = () => { if (s.down && s.moved < 0.01) s.next = true; s.down = false; };
  const onKey = (e) => {
    if (e.key === ' ' || e.key === 'ArrowRight') s.next = true;
    if (e.key === 'p' || e.key === 'P') s.auto = !s.auto;
  };
  const onOrient = (e) => {
    if (s.down || e.gamma == null || e.beta == null) return;
    s.tilt = [Math.max(-1, Math.min(1, e.gamma / 30)), Math.max(-1, Math.min(1, -(e.beta - 45) / 30))];
  };
  canvas.addEventListener('pointerdown', onDown);
  canvas.addEventListener('pointermove', onMove);
  canvas.addEventListener('pointerup', onUp);
  canvas.addEventListener('pointercancel', onUp);
  if (keys) addEventListener('keydown', onKey);
  addEventListener('deviceorientation', onOrient);
  return {
    sample() {
      const [px, py] = s.tilt ?? [s.px, s.py];
      const flags = (s.next ? FLAG_NEXT : 0) | (s.auto ? FLAG_AUTO_PEEL : 0);
      s.next = false;
      return { px, py, down: s.down, flags };
    },
    setAutoPeel(on) { s.auto = !!on; },
    next() { s.next = true; },   // same as a click: next card
    get autoPeel() { return s.auto; },
    dispose() {
      canvas.removeEventListener('pointerdown', onDown);
      canvas.removeEventListener('pointermove', onMove);
      canvas.removeEventListener('pointerup', onUp);
      canvas.removeEventListener('pointercancel', onUp);
      removeEventListener('keydown', onKey);
      removeEventListener('deviceorientation', onOrient);
    },
  };
}
