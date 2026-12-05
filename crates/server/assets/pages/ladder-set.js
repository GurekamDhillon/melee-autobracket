// A ladder set: /ladder/sets/{id}. Every game with whether it counted and why.
(function () {
  const { el, getJson, setNotice } = AB;
  const id = location.pathname.split("/").pop();
  getJson("/ladder/api/sets/" + encodeURIComponent(id)).then((s) => {
    document.getElementById("title").textContent = s.a.name + " vs " + s.b.name;
    document.getElementById("summary").textContent =
      s.state + " · " + s.wins[0] + "–" + s.wins[1] + " · best of " + s.best_of + (s.reason ? " · " + s.reason : "");
    const g = document.getElementById("games");
    for (const x of s.games) {
      const who = x.winner === 0 ? s.a.name : x.winner === 1 ? s.b.name : "no winner";
      const seen = [x.seen_a ? s.a.name : null, x.seen_b ? s.b.name : null].filter(Boolean).join(" + ") || "unknown stream";
      g.append(el("li", "row-line",
        (x.game_no ? "Game " + x.game_no : "Not counted") + ": stage " + x.stage + ", " + who +
        " · " + x.state + (x.reason ? " (" + x.reason + ")" : "") + " · seen by " + seen));
    }
  }).catch((e) => setNotice("status", "Could not load the set (" + e.message + ")."));
})();
