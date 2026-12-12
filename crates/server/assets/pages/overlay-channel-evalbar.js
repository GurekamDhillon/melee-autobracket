// Channel win% bar: the on-air game's live win% (the relay's stats, as the stream page's desk
// has it), lower port on the left in the accent. The bar glides between the 1 s samples. Hidden
// while nothing is on air; at 50% and dimmed while the server has no win% for the game.
(function () {
  const $ = (id) => document.getElementById(id);
  const dash = "–";

  OV.poll((d) => {
    const s = d.set;
    $("eval").hidden = !s;
    if (!s) return;
    const [p0, p1] = s.players;
    const name = (p) => p.name || (typeof p.port === "number" ? "P" + p.port : dash);
    $("name-a").textContent = name(p0);
    $("name-b").textContent = name(p1);
    const w = d.stats && typeof d.stats.win_now === "number" ? d.stats.win_now : null;
    $("win-a").textContent = w === null ? dash : OV.pct(w);
    $("win-b").textContent = w === null ? dash : OV.pct(1 - w);
    $("bar-a").style.width = (w === null ? 50 : w * 100).toFixed(1) + "%";
    $("bar").classList.toggle("ov-eval-off", w === null);
  });
})();
