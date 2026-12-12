// Channel scorebug: the on-air set, neutral (lower port on the left): names, ratings, set score,
// game number, best of, season. Hidden while nothing is on air.
(function () {
  const $ = (id) => document.getElementById(id);
  const dash = "–";

  OV.poll((d) => {
    const s = d.set;
    $("bug").hidden = !s;
    if (!s) return;
    const [p0, p1] = s.players;
    const name = (p) => p.name || (typeof p.port === "number" ? "P" + p.port : dash);
    $("name-me").textContent = name(p0);
    $("name-opp").textContent = name(p1);
    $("rating-me").textContent = OV.rating(p0.rating);
    $("rating-opp").textContent = OV.rating(p1.rating);
    const scored = typeof p0.wins === "number" && typeof p1.wins === "number";
    $("score").textContent = scored ? p0.wins + " " + dash + " " + p1.wins : dash;
    const game = typeof s.game_no === "number" ? "Game " + s.game_no : null;
    const bo = typeof s.best_of === "number" ? "Bo" + s.best_of : null;
    $("sub").textContent = [game, bo, s.season].filter(Boolean).join(" · ");
    $("sub").hidden = !$("sub").textContent;
  });
})();
