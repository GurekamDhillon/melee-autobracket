// A recap: /r/{share_id}. One panel at a time (arrows, ←/→, tap or swipe), the Table beside it
// on wide screens and behind the Story/Table switch on narrow ones (?view=table). Cards are
// viewer-first: pairs are [viewer, opponent], and winner_side 0 means the viewer won.
(function () {
  const { el, getJson, setNotice } = AB;
  const $ = (id) => document.getElementById(id);
  const NS = "http://www.w3.org/2000/svg";
  const share = location.pathname.split("/").filter(Boolean).pop();

  // External character ids as Game Start records them.
  const CHARS = ["Captain Falcon", "Donkey Kong", "Fox", "Mr. Game & Watch", "Kirby", "Bowser", "Link",
    "Luigi", "Mario", "Marth", "Mewtwo", "Ness", "Peach", "Pikachu", "Ice Climbers", "Jigglypuff", "Samus",
    "Yoshi", "Zelda", "Sheik", "Falco", "Young Link", "Dr. Mario", "Roy", "Pichu", "Ganondorf"];
  const STAGES = { 2: "Fountain of Dreams", 3: "Pokémon Stadium", 8: "Yoshi's Story", 28: "Dream Land",
    31: "Battlefield", 32: "Final Destination" };
  const STAGE_SHORT = { 2: "FoD", 3: "PS", 8: "YS", 28: "DL", 31: "BF", 32: "FD" };
  const KIND = { hit: "Hit", stock: "Stock" };
  // The facts' labels as the summary grid shows them (the cards keep the long ones).
  const FACT_SHORT = { "Longest game": "Longest", "Most damage taken in a win": "Dmg taken · win" };
  const C = { rule: "#1b1f24", grid: "#22272e", chart: "#3a4250", text: "#e9edf5", accent: "#ff5a36" };

  const dash = "–";
  const minus = "−";
  const stage = (id) => STAGES[id] || "Stage " + id;
  const stageShort = (id) => STAGE_SHORT[id] || String(id);
  const char = (id) => CHARS[id] || "Character " + id;
  const pct = (p) => Math.round(p * 100) + "%";
  const signed = (n, unit) => (n > 0 ? "+" : n < 0 ? minus : "") + Math.abs(n) + (unit || "");
  const clock = (frame) => {
    const s = Math.floor(Math.max(0, frame) / 60);
    return Math.floor(s / 60) + ":" + String(s % 60).padStart(2, "0");
  };

  // ---- inline SVG ---------------------------------------------------------------------------

  function svg(tag, attrs) {
    const e = document.createElementNS(NS, tag);
    for (const k in attrs) e.setAttribute(k, attrs[k]);
    return e;
  }

  function chart(w, h, label) {
    const s = svg("svg", { viewBox: "0 0 " + w + " " + h, class: "rc-chart", role: "img", "aria-label": label });
    return s;
  }

  // The series' points scaled into the box (x0..x0+w, pad..h-pad); y is the viewer's win%.
  function points(series, x0, w, h, pad, from, to) {
    const f0 = series[0][0];
    const f1 = series[series.length - 1][0];
    const span = Math.max(1, f1 - f0);
    return series
      .filter(([f]) => (from === undefined || f >= from) && (to === undefined || f <= to))
      .map(([f, p]) => (x0 + ((f - f0) / span) * w).toFixed(1) + "," + (pad + (1 - p) * (h - 2 * pad)).toFixed(1))
      .join(" ");
  }

  function pointAt(series, frame, x0, w, h, pad) {
    const f0 = series[0][0];
    const span = Math.max(1, series[series.length - 1][0] - f0);
    const p = valueAt(series, frame);
    return [x0 + ((frame - f0) / span) * w, pad + (1 - p) * (h - 2 * pad)];
  }

  // The viewer's win% at `frame`: the last point at or before it.
  function valueAt(series, frame) {
    let v = series[0][1];
    for (const [f, p] of series) {
      if (f > frame) break;
      v = p;
    }
    return v;
  }

  function polyline(pts, stroke, width) {
    return svg("polyline", { points: pts, fill: "none", stroke, "stroke-width": width,
      "stroke-linejoin": "round", "stroke-linecap": "round" });
  }

  function midline(s, w, h) {
    s.append(svg("line", { x1: 0, y1: h / 2, x2: w, y2: h / 2, stroke: C.grid, "stroke-dasharray": "4 4" }));
  }

  // ---- the recap ----------------------------------------------------------------------------

  let R = null; // the API's answer
  let at = 0; // the panel shown
  let me = null; // the signed-in account id, if any
  const reported = new Set();

  const card = (i) => R.cards[i];
  const name = (id) => R.names[String(id)] || "player " + id;
  const result = () => R.cards.find((c) => c.type === "result");
  const summary = () => R.cards.find((c) => c.type === "summary");
  const games = () => R.cards.filter((c) => c.type === "game");
  const gameOf = (no) => games().find((g) => g.game_no === no);
  const turning = () => R.cards.find((c) => c.type === "turning");
  const hasWinProb = () => R.cards.some((c) => c.type === "turning" || c.type === "swing" ||
    (c.type === "game" && c.series && c.series.length));
  const canReport = () => me !== null && Array.isArray(R.players) && R.players.includes(me);
  const where = () => (R.season ? "Ladder · " + R.season : "Ladder");
  const scoreText = (s) => s[0] + dash + s[1];
  const lowOf = (g) => (g.series && g.series.length ? Math.min(...g.series.map((x) => x[1])) : null);

  function label(text, cls) {
    return el("div", "rc-label" + (cls ? " " + cls : ""), text);
  }

  function display(text, cls) {
    return el("div", "rc-display" + (cls ? " " + cls : ""), text);
  }

  function chip(text) {
    return el("span", "rc-chip", text);
  }

  function reportLink(gameIndex) {
    const id = R.game_ids[gameIndex];
    if (!canReport() || id === undefined) return null;
    const b = el("button", "rc-report", reported.has(id) ? "Reported" : "Report");
    b.type = "button";
    b.disabled = reported.has(id);
    b.addEventListener("click", async (e) => {
      e.stopPropagation();
      b.disabled = true;
      try {
        const res = await fetch("/ladder/api/recap/" + encodeURIComponent(share) + "/report", {
          method: "POST",
          headers: { "content-type": "application/json", "x-ab-csrf": "1", accept: "application/json" },
          body: JSON.stringify({ game_id: id }),
        });
        if (!res.ok) throw new Error(String(res.status));
        reported.add(id);
        renderAll();
      } catch (_) {
        b.textContent = "Failed";
        b.disabled = false;
      }
    });
    return b;
  }

  // Result: the score, every charted game's line side by side, the rating band.
  function resultPanel(c) {
    const body = el("div", "rc-body");
    body.append(label("vs " + name(c.opponent)), display((c.won ? "Won" : "Lost") + "\n" + scoreText(c.score), "rc-huge"));
    const gs = games();
    if (gs.some((g) => g.series && g.series.length)) {
      const w = 350, h = 90, pad = 4, seg = w / gs.length;
      const s = chart(w, h, "Win% by game");
      const t = turning();
      gs.forEach((g, i) => {
        if (i > 0) s.append(svg("line", { x1: i * seg, y1: 2, x2: i * seg, y2: h - 2, stroke: C.rule }));
        if (!g.series || !g.series.length) return;
        s.append(polyline(points(g.series, i * seg + 2, seg - 4, h, pad), C.chart, 2.5));
        if (t && t.game_no === g.game_no) {
          const [x, y] = pointAt(g.series, t.frame, i * seg + 2, seg - 4, h, pad);
          s.append(svg("circle", { cx: x.toFixed(1), cy: y.toFixed(1), r: 5, fill: C.accent }));
        }
      });
      const marks = el("div", "rc-marks");
      gs.forEach((g) => marks.append(label("G" + g.game_no)));
      const box = el("div", "rc-setchart");
      box.append(s, marks);
      body.append(box);
    }
    const band = el("div", "rc-band");
    const left = el("div");
    left.append(el("div", "rc-band-label", "Rating"), display(String(Math.round(c.rating_after)), "rc-band-num"));
    band.append(left, display(signed(Math.round(c.rating_after - c.rating_before)), "rc-band-delta"));
    return [body, band];
  }

  // Turning point: the game's line with the low marked, the low, stocks behind and the clock.
  function turningPanel(c) {
    const body = el("div", "rc-body");
    body.append(label("Win probability"));
    const g = gameOf(c.game_no);
    if (g && g.series && g.series.length) {
      const w = 260, h = 170, pad = 8;
      const s = chart(w, h, "Win% in game " + c.game_no);
      midline(s, w, h);
      s.append(polyline(points(g.series, 0, w, h, pad), C.text, 2.5));
      const [x, y] = pointAt(g.series, c.frame, 0, w, h, pad);
      s.append(svg("circle", { cx: x.toFixed(1), cy: y.toFixed(1), r: 6, fill: C.accent }));
      body.append(s);
    }
    body.append(display(pct(c.p_winner), "rc-big rc-acc"));
    const chips = el("div", "rc-chips");
    if (c.stocks_behind > 0) chips.append(chip(minus + c.stocks_behind + (c.stocks_behind === 1 ? " stock" : " stocks")));
    chips.append(chip(clock(c.frame)));
    body.append(chips);
    return [body];
  }

  // Swings: the viewer's biggest gain and the opponent's, each as the viewer's change.
  function swingsPanel(cs) {
    const body = el("div", "rc-body");
    body.append(label("Biggest swings"));
    cs.forEach((c, i) => {
      if (i > 0) body.append(el("div", "rc-rule"));
      const who = c.by_viewer ? R.viewer : result().opponent;
      const block = el("div", "rc-swing");
      block.append(label(name(who) + " · G" + c.game_no + " · " + clock(c.from_frame)));
      const d = Math.round(c.delta * 100);
      block.append(display(c.by_viewer ? signed(d, "%") : signed(-d, "%"), "rc-big" + (c.by_viewer ? " rc-acc" : "")));
      const chips = el("div", "rc-chips");
      chips.append(chip(KIND[c.kind] || c.kind));
      const g = gameOf(c.game_no);
      if (g && g.series && g.series.length) {
        chips.append(chip(pct(valueAt(g.series, c.from_frame)) + " → " + pct(valueAt(g.series, c.to_frame))));
        const w = 260, h = 48, pad = 4;
        const s = chart(w, h, "Win% in game " + c.game_no);
        s.append(polyline(points(g.series, 0, w, h, pad), C.chart, 2));
        const part = points(g.series, 0, w, h, pad, c.from_frame, c.to_frame);
        if (part.includes(" ")) s.append(polyline(part, c.by_viewer ? C.accent : C.text, 3));
        block.append(chips, s);
      } else {
        block.append(chips);
      }
      body.append(block);
    });
    return [body];
  }

  function gameResult(g) {
    if (g.state !== "counted") return g.state;
    return g.winner_side === 0 ? "W" : g.winner_side === 1 ? "L" : dash;
  }

  const pair = (xs, f) => (xs[0] === null || xs[1] === null ? dash : f(xs[0]) + dash + f(xs[1]));

  // Games: one row per game, with its line when it has one.
  function gamesPanel(cs) {
    const body = el("div", "rc-body rc-games");
    body.append(label("Games"));
    const t = turning();
    cs.forEach((i) => {
      const g = card(i);
      const row = el("div", "rc-game");
      const head = el("div", "rc-game-head");
      head.append(display("G" + g.game_no + " · " + gameResult(g), "rc-mid"), label(stageShort(g.stage)));
      row.append(head);
      if (g.series && g.series.length) {
        const w = 260, h = 36, pad = 3;
        const s = chart(w, h, "Win% in game " + g.game_no);
        midline(s, w, h);
        s.append(polyline(points(g.series, 0, w, h, pad), C.text, 2));
        if (t && t.game_no === g.game_no) {
          const [x, y] = pointAt(g.series, t.frame, 0, w, h, pad);
          s.append(svg("circle", { cx: x.toFixed(1), cy: y.toFixed(1), r: 3.5, fill: C.accent }));
        }
        row.append(s);
      }
      const foot = el("div", "rc-game-foot");
      foot.append(el("span", "rc-mono rc-t2", pair(g.stocks, String) + " stocks · " +
        pair(g.damage, (d) => Math.round(d) + "%")));
      const rep = reportLink(games().indexOf(g));
      if (rep) foot.append(rep);
      row.append(foot);
      body.append(row);
    });
    return [body];
  }

  // Summary: the score, rating and change, the low and the facts; then Share and Queue again.
  function summaryPanel(cs) {
    const body = el("div", "rc-body");
    const s = card(cs[0]);
    const r = result();
    body.append(label(name(R.viewer) + " · vs " + name(r.opponent)),
      display((s.won ? "W " : "L ") + scoreText(s.score), "rc-large"));
    const grid = el("div", "rc-grid");
    const stat = (k, v, acc) => {
      const d = el("div");
      d.append(label(k), display(v, "rc-stat" + (acc ? " rc-acc" : "")));
      grid.append(d);
    };
    stat("Rating", String(Math.round(s.rating_after)));
    stat("Change", signed(Math.round(s.delta)), true);
    if (r.set_series && r.set_series.length) stat("Low", pct(Math.min(...r.set_series)));
    cs.slice(1).forEach((i) => stat(FACT_SHORT[card(i).label] || card(i).label, card(i).value));
    body.append(grid);
    const foot = el("div", "rc-card-actions");
    const sh = el("button", "rc-btn rc-btn-acc", "Share");
    sh.type = "button";
    sh.addEventListener("click", (e) => {
      e.stopPropagation();
      doShare(sh);
    });
    const q = el("a", "rc-btn", "Queue again");
    q.href = "/ladder/queue";
    foot.append(sh, q);
    return [body, foot];
  }

  function panelNodes(p) {
    switch (p.kind) {
      case "result": return resultPanel(card(p.cards[0]));
      case "turning": return turningPanel(card(p.cards[0]));
      case "swings": return swingsPanel(p.cards.map(card));
      case "games": return gamesPanel(p.cards);
      case "summary": return summaryPanel(p.cards);
      default: return [];
    }
  }

  function segLabel(p) {
    switch (p.kind) {
      case "turning": return "Game " + card(p.cards[0]).game_no;
      default: return where();
    }
  }

  // ---- the Table ----------------------------------------------------------------------------

  function row(cells, tag) {
    const tr = el("tr");
    for (const c of cells) {
      const td = el(tag || "td", c && c.cls ? c.cls : null);
      if (c && c.node) td.append(c.node);
      else td.textContent = c && typeof c === "object" ? c.text : c;
      tr.append(td);
    }
    return tr;
  }

  // A long form for wide screens and a short one for narrow ones (CSS shows one).
  function both(wide, narrow) {
    const f = document.createDocumentFragment();
    f.append(el("span", "rc-wide", wide), el("span", "rc-narrow", narrow));
    return f;
  }

  const stageCell = (id) => both(stage(id), stageShort(id));

  function charsCell(chars) {
    const f = document.createDocumentFragment();
    f.append(el("span", "rc-char", char(chars[0])), el("span", "rc-sep", " · "), el("span", "rc-char", char(chars[1])));
    return f;
  }

  function renderTable() {
    const r = result();
    const s = summary();
    $("rc-side-label").textContent = where();
    $("rc-t-score").textContent = (r.won ? "W " : "L ") + scoreText(r.score);
    const rat = $("rc-t-rating");
    rat.textContent = Math.round(r.rating_before) + " → " + Math.round(r.rating_after) + " ";
    rat.append(el("span", "rc-acc", signed(Math.round(r.rating_after - r.rating_before))));

    const t = $("rc-games");
    t.textContent = "";
    const gs = games();
    const anyLow = gs.some((g) => lowOf(g) !== null);
    const head = ["#", "Stage", { node: both("Characters", "Chars") }, { text: "Result", cls: "rc-res" },
      { node: both("Stocks", "Stk") }, { node: both("Damage", "Dmg") }];
    if (anyLow) head.push("Low");
    if (canReport()) head.push("");
    const thead = el("thead");
    thead.append(row(head, "th"));
    const tbody = el("tbody");
    const tg = turning();
    gs.forEach((g, i) => {
      const cells = [
        { node: both(String(g.game_no), g.game_no + " " + gameResult(g)), cls: "n" },
        { node: stageCell(g.stage) },
        { node: charsCell(g.chars) },
        { text: gameResult(g), cls: "rc-res" },
        { text: pair(g.stocks, String), cls: "n" },
        { text: pair(g.damage, (d) => Math.round(d) + "%"), cls: "n" },
      ];
      if (anyLow) {
        const low = lowOf(g);
        cells.push({ text: low === null ? dash : pct(low), cls: "n" + (low !== null && tg && tg.game_no === g.game_no ? " rc-acc" : "") });
      }
      if (canReport()) cells.push({ node: reportLink(i) || el("span") });
      tbody.append(row(cells));
    });
    const tfoot = el("tfoot");
    const cells = [{ text: "Rating" }, { text: Math.round(r.rating_before) + " → " + Math.round((s || r).rating_after), cls: "n" },
      { text: signed(Math.round(r.rating_after - r.rating_before)), cls: "n rc-acc" }];
    const tr = row(cells);
    tr.lastChild.colSpan = head.length - 2;
    tfoot.append(tr);
    t.append(thead, tbody, tfoot);

    const sw = R.cards.filter((c) => c.type === "swing");
    const st = $("rc-swings");
    st.textContent = "";
    st.hidden = sw.length === 0;
    if (sw.length) {
      const h2 = el("thead");
      h2.append(row(["Swing", "Game", "Clock", "Kind", "Win%"], "th"));
      const b2 = el("tbody");
      for (const c of sw) {
        const d = Math.round(c.delta * 100);
        b2.append(row([
          { text: name(c.by_viewer ? R.viewer : r.opponent) },
          { text: String(c.game_no), cls: "n" },
          { text: clock(c.from_frame), cls: "n" },
          { text: KIND[c.kind] || c.kind },
          { text: c.by_viewer ? signed(d, "%") : signed(-d, "%"), cls: "n" + (c.by_viewer ? " rc-acc" : "") },
        ]));
      }
      st.append(h2, b2);
    }
    const credit = hasWinProb();
    $("rc-credit").hidden = !credit;
    $("rc-credit-story").hidden = !credit;
  }

  // ---- the viewer ---------------------------------------------------------------------------

  const reduce = window.matchMedia("(prefers-reduced-motion: reduce)");

  function renderPanel(dir) {
    const p = R.panels[at];
    const bars = $("rc-bars");
    bars.textContent = "";
    R.panels.forEach((_, i) => bars.append(el("span", i <= at ? "on" : null)));
    $("rc-seg-label").textContent = segLabel(p);
    const host = $("rc-panel");
    host.textContent = "";
    host.dataset.kind = p.kind;
    for (const n of panelNodes(p)) host.append(n);
    if (dir && !reduce.matches) {
      host.classList.remove("in-next", "in-prev");
      void host.offsetWidth;
      host.classList.add(dir > 0 ? "in-next" : "in-prev");
    }
    $("rc-prev").disabled = at === 0;
    $("rc-next").disabled = at === R.panels.length - 1;
    $("rc-card").setAttribute("aria-label", (at + 1) + " / " + R.panels.length);
    const png = $("rc-png");
    png.href = "/r/" + encodeURIComponent(share) + "/" + at + ".png?v=" + R.version;
  }

  function renderAll() {
    renderPanel(0);
    renderTable();
  }

  function go(d) {
    const next = Math.min(R.panels.length - 1, Math.max(0, at + d));
    if (next === at) return;
    at = next;
    renderPanel(d);
  }

  function setView(v) {
    const main = $("main");
    main.dataset.view = v;
    for (const b of document.querySelectorAll(".rc-tog button")) {
      b.setAttribute("aria-pressed", String(b.dataset.view === v));
    }
    const url = new URL(location.href);
    if (v === "table") url.searchParams.set("view", "table");
    else url.searchParams.delete("view");
    history.replaceState(null, "", url.pathname + url.search + url.hash);
  }

  async function doShare(btn) {
    const url = location.origin + "/r/" + share;
    const was = btn.textContent;
    try {
      await navigator.clipboard.writeText(url);
      btn.textContent = "Copied";
    } catch (_) {
      window.prompt("", url);
    }
    $("rc-png").hidden = false;
    setTimeout(() => { btn.textContent = was; }, 1600);
  }

  function wire() {
    $("rc-prev").addEventListener("click", () => go(-1));
    $("rc-next").addEventListener("click", () => go(1));
    $("rc-share").addEventListener("click", () => doShare($("rc-share")));
    for (const b of document.querySelectorAll(".rc-tog button")) {
      b.addEventListener("click", (e) => {
        e.stopPropagation();
        setView(b.dataset.view);
      });
    }
    document.addEventListener("keydown", (e) => {
      if (e.altKey || e.ctrlKey || e.metaKey) return;
      if (e.key === "ArrowLeft") go(-1);
      else if (e.key === "ArrowRight") go(1);
    });
    // Tap: the left third goes back, the rest goes on. Swipe: either way.
    const panel = $("rc-card");
    let x0 = null, y0 = 0, swiped = false;
    panel.addEventListener("pointerdown", (e) => { x0 = e.clientX; y0 = e.clientY; swiped = false; });
    panel.addEventListener("pointerup", (e) => {
      if (x0 === null) return;
      const dx = e.clientX - x0, dy = e.clientY - y0;
      x0 = null;
      if (Math.abs(dx) > 40 && Math.abs(dx) > Math.abs(dy)) {
        swiped = true;
        go(dx < 0 ? 1 : -1);
      }
    });
    panel.addEventListener("click", (e) => {
      if (swiped || e.target.closest("button, a, .rc-seg")) return;
      const box = panel.getBoundingClientRect();
      go(e.clientX - box.left < box.width / 3 ? -1 : 1);
    });
  }

  getJson("/ladder/api/recaps/" + encodeURIComponent(share)).then((data) => {
    R = data;
    const t = result();
    if (t) {
      const title = name(R.viewer) + (t.won ? " beat " : " lost to ") + name(t.opponent) + " " + scoreText(t.score);
      document.title = title;
      $("title").textContent = title;
    }
    $("rc-png").hidden = true;
    $("main").hidden = false;
    wire();
    setView(new URLSearchParams(location.search).get("view") === "table" ? "table" : "story");
    renderAll();
    getJson("/ladder/api/me").then((m) => {
      me = m.account_id;
      if (canReport()) renderAll();
    }).catch(() => {});
  }).catch((e) => setNotice("status", e.status === 404 ? "Not found" : "Error " + (e.status || "")));
})();
