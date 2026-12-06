// Common boot helpers shared by pages A and B.

export function params(search = location.search) {
  const q = new URLSearchParams(search);
  const num = (k, d) => (q.has(k) && Number.isFinite(+q.get(k)) ? +q.get(k) : d);
  return {
    seed: num('seed', 1) >>> 0,
    twist: q.get('twist') === 'drag' ? 'drag' : 'spin',
    view: q.get('view') === 'strip' ? 'strip' : 'pack',
    yaw: num('yaw', 0),     // degrees, dev/screenshot pose
    pitch: num('pitch', 0), // degrees
    zoom: num('zoom', 1),
    debug: q.has('debug'),
    manual: q.has('manual'),  // no auto-peel
    spike: q.has('spike'),    // the spike's tear-front behaviour, for comparison
  };
}

// rAF loop passing dt seconds; paused while the document is hidden or when the embedding page
// posts {pause: true}. Only the parent frame on the same origin is obeyed (`pauseFrom`, default
// window.parent when framed, otherwise nobody); each loop has its own listener, removed by stop().
// Returns stop().
export function runLoop(frameFn, { pauseFrom = window.parent !== window ? window.parent : null, origin = location.origin } = {}) {
  let last = performance.now(), paused = false, id = 0, running = true;
  const onMsg = (e) => {
    if (!pauseFrom || e.source !== pauseFrom || e.origin !== origin) return;
    if (e.data && typeof e.data.pause === 'boolean') paused = e.data.pause;
  };
  addEventListener('message', onMsg);
  const tick = (now) => {
    if (!running) return;
    const dt = (now - last) / 1000; last = now;
    if (!paused && !document.hidden) frameFn(dt);
    id = requestAnimationFrame(tick);
  };
  id = requestAnimationFrame(tick);
  return () => { running = false; cancelAnimationFrame(id); removeEventListener('message', onMsg); };
}
