// Channel swing pop-up: each new swing of at least 15% in the on-air game, live from the relay's
// stats, shows for 6 s, then hides; several wait their turn, one at a time. A swing shows once;
// the swings already there when a game is first seen are old news. A swing that grows past 15%
// later still pops (its id stays the same).
(function () {
  const $ = (id) => document.getElementById(id);
  const MIN = 0.15;
  const SHOW_MS = 6000;
  const GAP_MS = 500;
  const KIND = { hit: "Hit", stock: "Stock" };
  const old = new Set();
  const popped = new Set();
  let queue = [];
  let busy = false;
  let game = null;
  let onAir = null;

  function fill(w) {
    $("delta").textContent = "+" + Math.round(w.delta * 100) + "%";
    $("delta").classList.toggle("ov-acc", w.by === 0);
    $("who").textContent = w.name;
    $("kind").textContent = KIND[w.kind] || w.kind;
    const move = typeof w.from === "number" && typeof w.to === "number";
    $("move").hidden = !move;
    if (move) $("move").textContent = OV.pct(w.from) + " → " + OV.pct(w.to);
    $("game").textContent = "G" + w.game_no;
  }

  function next() {
    const w = queue.shift();
    if (!w) {
      busy = false;
      return;
    }
    busy = true;
    fill(w);
    const pop = $("pop");
    OV.show(pop, true);
    setTimeout(() => {
      OV.show(pop, false);
      setTimeout(next, GAP_MS);
    }, SHOW_MS);
  }

  OV.poll((d) => {
    const s = d.set;
    const air = s ? s.event + "/" + s.set : null;
    if (air !== onAir) {
      onAir = air;
      queue = [];
    }
    const st = d.stats;
    if (!s || !st || !Array.isArray(st.swings)) return;
    const key = air + ":" + st.game_no;
    const first = key !== game;
    game = key;
    for (const w of st.swings) {
      if (first) {
        if (!popped.has(w.id)) old.add(w.id);
        continue;
      }
      if (old.has(w.id) || popped.has(w.id) || !(w.delta >= MIN)) continue;
      popped.add(w.id);
      const p = s.players[w.by === 1 ? 1 : 0];
      const name = p.name || (typeof p.port === "number" ? "P" + p.port : "");
      queue.push(Object.assign({ name, game_no: st.game_no }, w));
    }
    if (!busy) next();
  });
})();
