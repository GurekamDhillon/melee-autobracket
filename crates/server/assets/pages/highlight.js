// One highlight (/highlights/{share_id}): the clip with sound, both players with their
// characters, the stage, a link to the set and a download (from /v1/highlights/{share_id}).
(function () {
  const { el, getJson, setNotice, charName, stageName, art, creditIfArt } = AB;
  const $ = (id) => document.getElementById(id);
  const share = location.pathname.split("/")[2] || "";

  getJson("/v1/highlights/" + encodeURIComponent(share)).then((c) => {
    const [a, b] = c.players;
    $("hl-title").textContent = a.name + " vs " + b.name;
    document.getElementById("title").textContent = a.name + " vs " + b.name;
    $("hl-where").textContent = "Highlights · Game " + (c.game_no || "–") + " · " + stageName(c.stage);
    const v = $("hl-video");
    if (c.poster) v.poster = c.poster;
    v.src = c.media;
    $("hl-download").href = c.media + "?download=1";
    $("hl-set").href = "/ladder/sets/" + encodeURIComponent(c.set_id);
    const sides = $("hl-sides");
    c.players.forEach((p, i) => {
      const box = el("div", "ld-box hl-side" + (c.subject === i ? " hl-subject" : ""));
      const who = el("a", "ld-who");
      who.href = "/ladder/players/" + encodeURIComponent(p.id);
      const icon = art([p.char, p.costume || 0], "stock");
      if (icon) who.append(icon);
      who.append(p.name);
      box.append(who, el("span", "t-label", charName(p.char)));
      sides.append(box);
    });
    creditIfArt($("main"));
    $("main").removeAttribute("aria-busy");
  }).catch((e) => setNotice("status", "Error " + (e.status || "–")));
})();
