// A · scorebug: the player's current or last ladder set, from their seat: names, ratings, score.
(function () {
  const $ = (id) => document.getElementById(id);
  const dash = "–";
  const STATE = { done: "Final", disputed: "Disputed", void: "Void" };

  OV.poll((d) => {
    const s = d.set;
    $("bug").hidden = !s;
    if ($("art-credit")) $("art-credit").hidden = !s;
    if (!s) return;
    $("name-me").textContent = s.me.name;
    $("name-opp").textContent = s.opponent.name;
    $("rating-me").textContent = OV.rating(s.me.rating);
    $("rating-opp").textContent = OV.rating(s.opponent.rating);
    $("score").textContent = s.wins[0] + " " + dash + " " + s.wins[1];
    const now = s.state === "active" ? "Game " + (s.wins[0] + s.wins[1] + 1) : STATE[s.state] || s.state;
    $("sub").textContent = [now, "Bo" + s.best_of, s.season].filter(Boolean).join(" · ");
    // Portraits beside the names, with a pack only. The art's credit sits in the stage's bottom-left
    // corner, far from the bug, so a stream can crop it out.
    portrait("pic-me", s.me.main, true);
    portrait("pic-opp", s.opponent.main, false);
    const shown = !!document.querySelector("#bug img.ab-css");
    const credit = $("art-credit");
    if (shown && !credit) {
      const c = AB.artCredit("ov-credit ov-art-credit ov-corner");
      c.id = "art-credit";
      $("bug").parentElement.append(c);
    } else if (!shown && credit) credit.remove();
  });

  // The portrait slot `id` (made on first use, at the side's outer end) shows `main`'s.
  function portrait(id, main, first) {
    const img = AB.art(main, "css", "ov-pic");
    const old = $(id);
    if (!img) {
      if (old) old.remove();
      return;
    }
    if (old && old.getAttribute("src") === img.getAttribute("src")) return;
    img.id = id;
    if (old) old.replaceWith(img);
    else {
      const side = $(first ? "name-me" : "name-opp").parentElement;
      if (first) side.prepend(img);
      else side.append(img);
    }
  }
})();
