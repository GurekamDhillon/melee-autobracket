// The ladder leaderboard: /ladder. Rated players by conservative rating; provisional ones marked.
(function () {
  const { el, getJson, setNotice } = AB;
  const board = document.getElementById("board");
  getJson("/ladder/api/leaderboard").then((data) => {
    document.getElementById("season").textContent = "Ladder: " + data.season;
    board.removeAttribute("aria-busy");
    if (!data.players.length) board.append(el("li", null, "No rated sets yet."));
    data.players.forEach((p, i) => {
      const li = el("li", "row-line");
      li.append(el("span", "num", String(i + 1)));
      const a = el("a", null, p.name);
      a.href = "/ladder/players/" + p.account_id;
      li.append(a);
      li.append(el("span", "num", Math.round(p.rating) + " ± " + Math.round(2 * p.rd)));
      li.append(el("span", "num", p.wins + "–" + p.losses));
      if (p.provisional) li.append(el("span", "chip", "provisional"));
      board.append(li);
    });
  }).catch((e) => setNotice("status", "Could not load the ladder (" + e.message + ")."));
})();
