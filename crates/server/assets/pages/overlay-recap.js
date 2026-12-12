// D · recap between sets: once a set of the player's finishes, their recap's panels advance
// every 6 s for two cycles, then hide until the next set. The recap already there when the page
// loads is old news and does not show. A rebuilt recap (its win% landed) refreshes in place.
// On the channel, between games of the on-air set the card shows that set's score so far.
(function () {
  const $ = (id) => document.getElementById(id);
  const STEP_MS = 6000;
  const CYCLES = 2;
  const P = RecapPanels.make({});
  let R = null;
  let shownSet = null;
  let version = null;
  let first = true;
  let step = 0;
  let timer = null;

  async function load() {
    R = await AB.getJson(OV.recapApi);
    version = R.version;
    P.set(R);
  }

  function render() {
    const at = step % R.panels.length;
    const p = R.panels[at];
    const bars = $("bars");
    bars.textContent = "";
    R.panels.forEach((_, i) => bars.append(AB.el("span", i <= at ? "on" : null)));
    $("seg").textContent = P.segLabel(p);
    const host = $("panel");
    host.textContent = "";
    host.dataset.kind = p.kind;
    for (const n of P.panelNodes(p)) host.append(n);
    host.classList.remove("in-next");
    void host.offsetWidth;
    if (step > 0) host.classList.add("in-next");
    $("credit").hidden = !P.hasWinProb();
    heroes();
  }

  // Both players' portraits over the panel (viewer first) and the art's credit, with a pack only.
  function heroes() {
    const old = $("ov-hero");
    if (old) old.remove();
    const oldCredit = $("art-credit");
    if (oldCredit) oldCredit.remove();
    const m = Array.isArray(R.mains) ? R.mains : [];
    const pics = [AB.art(m[0], "css", "ov-pic"), AB.art(m[1], "css", "ov-pic")].filter(Boolean);
    if (!pics.length) return;
    const hero = AB.el("div", "ov-hero");
    hero.id = "ov-hero";
    hero.append(...pics);
    $("bars").after(hero);
    const c = AB.artCredit("ov-credit ov-art-credit");
    c.id = "art-credit";
    $("card").append(c);
  }

  function stop() {
    clearInterval(timer);
    timer = null;
    OV.show($("card"), false);
    $("credit").hidden = true;
  }

  async function start() {
    stop();
    try {
      await load();
    } catch (_) {
      return;
    }
    if (!R.panels.length) return;
    step = 0;
    render();
    OV.show($("card"), true);
    timer = setInterval(() => {
      step += 1;
      if (step >= R.panels.length * CYCLES) stop();
      else render();
    }, STEP_MS);
  }

  // The channel's between-games card (onair.json `between`): the on-air set's score so far and
  // each counted game (stage, characters, stocks left), from recap.json `mode: "between"`. It
  // shows while the set is between games and goes when the next game starts.
  let betweenKey = null;
  async function showBetween() {
    let b = null;
    try {
      b = await AB.getJson(OV.recapApi);
    } catch (_) {
      return;
    }
    if (!b || b.mode !== "between") return;
    stop();
    $("bars").textContent = "";
    $("seg").textContent = "Set · Bo" + b.best_of;
    const host = $("panel");
    host.textContent = "";
    host.dataset.kind = "between";
    const [pa, pb] = b.players;
    const score = AB.el("div", "ov-between-score");
    score.append(AB.el("span", null, pa.name), AB.el("b", null, pa.wins + " – " + pb.wins), AB.el("span", null, pb.name));
    host.append(score);
    for (const g of b.games) {
      const row = AB.el("div", "ov-between-game" + (g.winner ? " won-" + g.winner : ""));
      const stocks = (n) => (n === null || n === undefined ? "–" : String(n));
      row.append(
        AB.el("span", "ov-between-no", "G" + g.game_no),
        AB.el("span", "ov-between-side", AB.charName(g.chars[0]) + " " + stocks(g.stocks[0])),
        AB.el("span", "ov-between-stage", AB.stageName(g.stage)),
        AB.el("span", "ov-between-side", stocks(g.stocks[1]) + " " + AB.charName(g.chars[1])));
      host.append(row);
    }
    host.classList.remove("in-next");
    $("credit").hidden = true;
    OV.show($("card"), true);
  }

  OV.poll(async (d) => {
    if (OV.channel) {
      const bw = d.between;
      const k = bw ? bw.set_id + ":" + bw.games : null;
      if (k !== betweenKey) {
        betweenKey = k;
        if (k) await showBetween();
        else if (!timer) stop();
      }
    }
    const r = d.recap;
    const was = first;
    first = false;
    if (!r) return;
    if (was) {
      shownSet = r.set_id;
      return;
    }
    if (r.set_id !== shownSet) {
      shownSet = r.set_id;
      await start();
    } else if (timer && r.version !== version) {
      await load();
    }
  });
})();
