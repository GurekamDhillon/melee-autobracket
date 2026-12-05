// A · scorebug: the player's current or last ladder set, from their seat: names, ratings, score.
(function () {
  const $ = (id) => document.getElementById(id);
  const dash = "–";
  const STATE = { done: "Final", disputed: "Disputed", void: "Void" };

  OV.poll((d) => {
    const s = d.set;
    $("bug").hidden = !s;
    if (!s) return;
    $("name-me").textContent = s.me.name;
    $("name-opp").textContent = s.opponent.name;
    $("rating-me").textContent = OV.rating(s.me.rating);
    $("rating-opp").textContent = OV.rating(s.opponent.rating);
    $("score").textContent = s.wins[0] + " " + dash + " " + s.wins[1];
    const now = s.state === "active" ? "Game " + (s.wins[0] + s.wins[1] + 1) : STATE[s.state] || s.state;
    $("sub").textContent = [now, "Bo" + s.best_of, s.season].filter(Boolean).join(" · ");
  });
})();
