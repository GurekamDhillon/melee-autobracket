// A ladder player: /ladder/players/{id}. Rating, history, recent sets.
(function () {
  const { el, getJson, setNotice } = AB;
  const id = location.pathname.split("/").pop();
  getJson("/ladder/api/players/" + encodeURIComponent(id)).then((p) => {
    document.getElementById("name").textContent = p.name;
    document.getElementById("rating").textContent =
      Math.round(p.rating) + " ± " + Math.round(2 * p.rd) + " · " + p.wins + "–" + p.losses +
      (p.provisional ? " · provisional" : "") + " · " + p.season;
    const h = document.getElementById("history");
    for (const r of p.history) {
      const d = r.rating_after - r.rating_before;
      h.append(el("li", "row-line", "Set " + r.set_id + ": " + Math.round(r.rating_before) + " → " +
        Math.round(r.rating_after) + " (" + (d >= 0 ? "+" : "") + Math.round(d) + ")"));
    }
    const s = document.getElementById("sets");
    for (const x of p.sets) {
      const li = el("li", "row-line");
      const a = el("a", null, "Set " + x.id + " vs " + x.opponent + ": " + x.score + " (" + x.result + ")");
      a.href = "/ladder/sets/" + x.id;
      li.append(a);
      s.append(li);
    }
  }).catch((e) => setNotice("status", "Could not load the player (" + e.message + ")."));
})();
