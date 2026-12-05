// C · swing pop-up: each new swing of at least 15% in the player's current set (its game's
// analysis just landed) shows for 8 s, then hides; several wait their turn, one at a time. Each
// swing shows once per page load; the swings already there when the page loads are old news.
(function () {
  const $ = (id) => document.getElementById(id);
  const MIN = 0.15;
  const SHOW_MS = 8000;
  const GAP_MS = 600;
  const KIND = { hit: "Hit", stock: "Stock" };
  const seen = new Set();
  const queue = [];
  let first = true;
  let busy = false;

  function fill(w) {
    $("delta").textContent = "+" + Math.round(w.delta * 100) + "%";
    $("delta").classList.toggle("ov-acc", w.by_me);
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
    for (const w of d.swings || []) {
      if (seen.has(w.id)) continue;
      seen.add(w.id);
      if (!first && w.delta >= MIN) queue.push(w);
    }
    first = false;
    if (!busy) next();
  });
})();
