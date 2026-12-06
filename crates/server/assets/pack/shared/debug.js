// FPS overlay + debug panel + flight recorder, shared by renderers A and B.
// createDebug(container, {label, backend, show}) -> { frame(dt, stats), toggle(), report(), dispose() }
// stats: { phase, mode, auto, progress, total, spin, spinMax, yawDeg, free, nodes, lengthRatio,
//          worst (units), worstNode, nan, vAvg, vMax (units/s), vMaxNode, steps, simMs, rigidity, down }
// Keys (when keys: true): D toggles the panel, L copies the last 5 s to the clipboard (and logs
// '[pack] recorder' to the console). 1 world unit = 10 cm.
// Styles are set through CSSOM only (allowed under a strict style-src).
const FLAIL = 3.0;      // m/s
const STRETCH = 1.03;
const PHASES = ['idle', 'twisting', 'revealing', 'browsing', 'done'];

function box(container, css) {
  const el = document.createElement('pre');
  Object.assign(el.style, {
    position: 'absolute', margin: '0', padding: '6px 9px', background: 'rgba(10,8,20,.8)', border: '1px solid #3a3360',
    borderRadius: '6px', font: '12px ui-monospace, Consolas, monospace', color: '#cfc8ff', pointerEvents: 'none', zIndex: '2', ...css,
  });
  container.appendChild(el);
  return el;
}

// wasm and JS transferred so far (decoded sizes from Resource Timing), e.g. ' · wasm 104 KB · JS 2.3 MB'
function payloadKb() {
  let wasm = 0, js = 0;
  for (const e of performance.getEntriesByType('resource')) {
    if (/\.wasm(\?|$)/.test(e.name)) wasm += e.decodedBodySize;
    else if (/\.m?js(\?|$)/.test(e.name)) js += e.decodedBodySize;
  }
  const f = (b) => (b > 1e6 ? `${(b / 1e6).toFixed(1)} MB` : `${Math.round(b / 1e3)} KB`);
  return wasm || js ? ` · wasm ${f(wasm)} · JS ${f(js)}` : '';
}

export function createDebug(container, { label = '', backend = '', show = false, keys = true, config = {} } = {}) {
  if (getComputedStyle(container).position === 'static') container.style.position = 'relative';
  const fpsEl = box(container, { right: '10px', top: '10px', opacity: '0.8' });
  const panel = box(container, { right: '10px', top: '38px', display: show ? 'block' : 'none' });
  const st = { on: show, fpsAcc: 0, fpsN: 0, fps: 0, frameMs: 0, logT: 0, time: 0, last: null };
  const rec = [];

  const report = () => {
    const frames = rec.filter((_, i) => i % 4 === 0);
    const peak = rec.reduce((m, f) => (f[6] > m[6] ? f : m), rec[0] || []);
    return JSON.stringify({
      note: 'pack flight recorder (last 5 s)', label, backend, ua: navigator.userAgent, frames5s: rec.length, config,
      columns: ['t', 'dt', 'phase', 'progress', 'yawDeg', 'vAvg_mps', 'vMax_mps', 'vMaxNode', 'lengthPct', 'free', 'pointerDown', 'worstMm', 'simMs', 'fps'],
      peakFrame: peak, frames,
    });
  };
  const onKey = (e) => {
    if (e.key === 'd' || e.key === 'D') toggle();
    if (e.key === 'l' || e.key === 'L') {
      const r = report();
      console.log('[pack] recorder', r);
      navigator.clipboard?.writeText(r).catch(() => {});
    }
  };
  if (keys) addEventListener('keydown', onKey);
  function toggle() { st.on = !st.on; panel.style.display = st.on ? 'block' : 'none'; }

  function frame(dt, s) {
    st.time += dt;
    st.fpsAcc += dt; st.fpsN++;
    if (st.fpsAcc >= 1) { st.fps = st.fpsN / st.fpsAcc; st.frameMs = 1000 * st.fpsAcc / st.fpsN; st.fpsAcc = 0; st.fpsN = 0; }
    if (!st.kb && st.time > 0.5) st.kb = payloadKb();
    fpsEl.textContent = `${label}${backend ? ' · ' + backend : ''} · ${st.fps.toFixed(0)} fps · ${st.frameMs.toFixed(1)} ms${st.kb || ''}`;
    const r3 = (x) => +x.toFixed(3);
    const vAvg = s.vAvg / 10, vMax = s.vMax / 10, worstMm = s.worst * 100;
    rec.push([r3(st.time), r3(dt), PHASES[s.phase] ?? s.phase, r3(s.progress), +s.yawDeg.toFixed(1), r3(vAvg), r3(vMax), s.vMaxNode,
      +(s.lengthRatio * 100).toFixed(2), s.free, s.down, r3(worstMm), +s.simMs.toFixed(2), +st.fps.toFixed(0)]);
    while (rec.length && st.time - rec[0][0] > 5) rec.shift();
    const stretched = s.lengthRatio > STRETCH, flailing = vMax > FLAIL;
    st.logT += dt;
    if ((s.nan || stretched || flailing) && st.logT > 1) {
      st.logT = 0;
      console.warn('[pack] strip', s.nan ? 'NaN' : stretched ? 'stretched' : 'flailing', { progress: s.progress, lengthRatio: s.lengthRatio, vMax_mps: vMax });
    }
    if (!st.on) return;
    panel.textContent =
`phase        ${PHASES[s.phase] ?? s.phase}  (mode ${s.mode}${s.auto ? ', auto' : ''})
progress     ${s.progress.toFixed(3)} / ${s.total.toFixed(2)} turns (${(100 * s.progress / s.total).toFixed(0)}%)
spin / max   ${s.spin.toFixed(3)} / ${s.spinMax.toFixed(3)}
pack yaw     ${s.yawDeg.toFixed(1)}°
free nodes   ${s.free} / ${s.nodes}
strip length ${(s.lengthRatio * 100).toFixed(2)}% of rest${stretched ? '  <-- STRETCHED' : ''}
worst link   +${worstMm.toFixed(2)} mm @ node ${s.worstNode}${s.nan ? '  NaN!' : ''}
strip speed  avg ${vAvg.toFixed(2)} m/s, max ${vMax.toFixed(2)} m/s @ node ${s.vMaxNode}${flailing ? '  <-- FLAILING' : ''}
sim          t = ${s.simTime.toFixed(2)} s · ${s.steps} steps last frame, ${s.simMs.toFixed(2)} ms
rigidity     ${s.rigidity.toFixed(2)}   ([ / ] to change)
L = copy last 5 s to clipboard`;
  }
  return {
    frame, toggle, report,
    get visible() { return st.on; },
    dispose() { removeEventListener('keydown', onKey); fpsEl.remove(); panel.remove(); },
  };
}
