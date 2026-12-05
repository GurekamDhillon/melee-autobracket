// C · swing pop-up: a new swing of at least 15% in the player's current set (its game's analysis
// just landed) shows for 8 s, then hides. Each swing shows once per page load; the swing already
// there when the page loads is old news and does not show.
(function () {
  const $ = (id) => document.getElementById(id);
  const MIN = 0.15;
  const SHOW_MS = 8000;
  const KIND = { hit: "Hit", stock: "Stock" };
  const seen = new Set();
  let first = true;
  let timer = null;

  function pop(w) {
    $("delta").textContent = "+" + Math.round(w.delta * 100) + "%";
    $("delta").classList.toggle("ov-acc", w.by_me);
    $("who").textContent = w.name;
    $("kind").textContent = KIND[w.kind] || w.kind;
    const move = typeof w.from === "number" && typeof w.to === "number";
    $("move").hidden = !move;
    if (move) $("move").textContent = OV.pct(w.from) + " → " + OV.pct(w.to);
    $("game").textContent = "G" + w.game_no;
    const pop = $("pop");
    OV.show(pop, true);
    clearTimeout(timer);
    timer = setTimeout(() => OV.show(pop, false), SHOW_MS);
  }

  OV.poll((d) => {
    const w = d.swing;
    const fresh = w && w.delta >= MIN && !seen.has(w.id);
    if (w) seen.add(w.id);
    if (fresh && !first) pop(w);
    first = false;
  });
})();
