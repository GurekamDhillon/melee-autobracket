// A recap: /r/{share_id}. Wide screens (≥ 1024 px) get the recap as a page: a title row, tabs
// (?tab=, ←/→), a wide panel beside a side column, and the game table below. Narrow ones get one
// story card at a time (arrows, ←/→, tap or swipe) and the Table behind a switch (?view=table).
// Cards are viewer-first: pairs are [viewer, opponent], and winner_side 0 means the viewer won.
(function () {
  const { el, getJson, setNotice } = AB;
  const $ = (id) => document.getElementById(id);
  const share = location.pathname.split("/").filter(Boolean).pop();
  const { KIND, C, dash, minus, stage, stageShort, char, pct, signed, clock, svg, chart, points, pointAt,
    valueAt, polyline, label, display, chip, gameResult, pair } = RecapPanels;

  // ---- the recap ----------------------------------------------------------------------------

  let R = null; // the API's answer
  let at = 0; // the panel shown
  let me = null; // the signed-in account id, if any
  const reported = new Set();

  // The story panels (recap-panels.js): Report links and the Summary card's buttons are this page's.
  const P = RecapPanels.make({ report: reportLink, actions: summaryActions });
  const { panelNodes, segLabel, card, name, result, summary, games, gameOf, turning, hasWinProb, where,
    scoreText, gameNo, lowOf } = P;
  const canReport = () => me !== null && Array.isArray(R.players) && R.players.includes(me);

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

  // The Summary card's buttons: Share and Queue again.
  function summaryActions() {
    const sh = el("button", "rc-btn rc-btn-acc", "Share");
    sh.type = "button";
    sh.addEventListener("click", (e) => {
      e.stopPropagation();
      doShare(sh);
    });
    const q = el("a", "rc-btn", "Queue again");
    q.href = "/ladder/queue";
    return [sh, q];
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
    $("rc-credit").hidden = !hasWinProb();
  }

  // ---- the wide view (≥ 1024 px): title row, tabs, a wide panel, the side column, the table ----

  const wide = window.matchMedia("(min-width: 1024px)");
  let tabs = []; // [{ key, label }], empty when no game has a chart
  let tab = null; // the shown tab's key
  const W = 900; // the wide charts' width in viewBox units

  const charted = (g) => !!(g && g.series && g.series.length);
  const isMe = () => me !== null && me === R.viewer;
  // "You" / "Your" for the viewer's own visit, the name for anyone else's.
  const who = (id) => (id === R.viewer && isMe() ? "You" : name(id));
  const lowLabel = () => (isMe() ? "Your low" : name(R.viewer) + " low");
  const viewerSwing = () => R.cards.find((c) => c.type === "swing" && c.by_viewer);
  const swingWho = (c) => (c.by_viewer ? R.viewer : result().opponent);
  const swingPct = (c) => {
    const d = Math.round(c.delta * 100);
    return c.by_viewer ? signed(d, "%") : signed(-d, "%");
  };
  const gameLen = (i) => {
    const f = Array.isArray(R.game_frames) ? R.game_frames[i] : undefined;
    return typeof f === "number" ? clock(f) : dash;
  };

  function tabList() {
    const gs = games();
    if (!gs.some(charted)) return [];
    const t = [{ key: "set", label: "Set" }];
    if (turning()) t.push({ key: "turning", label: "Turning point" });
    if (R.cards.some((c) => c.type === "swing")) t.push({ key: "swings", label: "Swings" });
    gs.forEach((g) => t.push({ key: "game-" + g.game_no, label: "Game " + g.game_no }));
    t.push({ key: "table", label: "Table" });
    return t;
  }

  // The viewer's lowest charted win% across the set: the point the Set chart marks and the
  // "low" the title row shows, so the two always agree.
  function lowPoint() {
    let best = null;
    for (const g of games()) {
      if (!charted(g)) continue;
      for (const [f, p] of g.series) if (!best || p < best.p) best = { game_no: g.game_no, frame: f, p };
    }
    return best;
  }

  function wideChart(h, label) {
    const s = chart(W, h, label);
    s.classList.add("rd-chart");
    return s;
  }

  // The 50% line and the 100% / 0% marks.
  function axes(s, h, pad) {
    s.append(svg("line", { x1: 0, y1: h / 2, x2: W, y2: h / 2, stroke: C.grid, "stroke-dasharray": "5 5" }));
    const t1 = svg("text", { x: 8, y: pad + 8, fill: C.muted });
    t1.textContent = "100%";
    const t0 = svg("text", { x: 8, y: h - pad + 2, fill: C.muted });
    t0.textContent = "0%";
    s.append(t1, t0);
  }

  function dot(s, x, y, r, text) {
    s.append(svg("circle", { cx: x.toFixed(1), cy: y.toFixed(1), r, fill: C.accent }));
    if (text) {
      const right = x < W - 60;
      const t = svg("text", { x: (right ? x + 10 : x - 10).toFixed(1), y: (y - 6).toFixed(1), fill: C.accent,
        class: "rd-dot", "text-anchor": right ? "start" : "end" });
      t.textContent = text;
      s.append(t);
    }
  }

  // One game's line across the whole width: the turning point and the viewer's swing marked.
  function gameChart(g, h, opts) {
    const pad = 14;
    const s = wideChart(h, "Win% in game " + g.game_no);
    axes(s, h, pad);
    s.append(polyline(points(g.series, 0, W, h, pad), opts.stroke || C.text, 3));
    if (opts.stretch) {
      const part = points(g.series, 0, W, h, pad, opts.stretch.from_frame, opts.stretch.to_frame);
      if (part.includes(" ")) s.append(polyline(part, opts.stretchColor || C.accent, 4));
    }
    if (opts.moment) {
      const [x, y] = pointAt(g.series, opts.moment.frame, 0, W, h, pad);
      dot(s, x, y, 7, pct(opts.moment.p));
    }
    return s;
  }

  function panelHead(text, aside) {
    const d = el("div", "rd-panel-head");
    d.append(label(text));
    if (aside) d.append(el("span", "rc-mono rc-t2 rd-hint", aside));
    return d;
  }

  // Set: every charted game's line side by side; the low marked, the viewer's swing in accent.
  function setTab() {
    const gs = games();
    const h = 300, pad = 14, seg = W / gs.length;
    const s = wideChart(h, "Win% by game");
    axes(s, h, pad);
    for (let i = 1; i < gs.length; i++) {
      s.append(svg("line", { x1: i * seg, y1: 10, x2: i * seg, y2: h - 10, stroke: C.divider }));
    }
    const low = lowPoint();
    const focus = low ? low.game_no : null;
    gs.forEach((g, i) => {
      if (!charted(g)) return;
      const on = g.game_no === focus;
      s.append(polyline(points(g.series, i * seg, seg, h, pad), on ? C.text : C.text2, on ? 3 : 2.5));
    });
    const sw = viewerSwing();
    const si = sw ? gs.findIndex((g) => g.game_no === sw.game_no) : -1;
    if (si >= 0 && charted(gs[si])) {
      const part = points(gs[si].series, si * seg, seg, h, pad, sw.from_frame, sw.to_frame);
      if (part.includes(" ")) s.append(polyline(part, C.accent, 4));
    }
    if (low) {
      const i = gs.findIndex((g) => g.game_no === low.game_no);
      const [x, y] = pointAt(gs[i].series, low.frame, i * seg, seg, h, pad);
      dot(s, x, y, 7, pct(low.p));
    }
    const row = el("div", "rd-games-row");
    row.style.gridTemplateColumns = "repeat(" + gs.length + ", minmax(0, 1fr))";
    gs.forEach((g) => {
      const d = el("div");
      d.append(el("span", "rc-display rd-g", "G" + g.game_no + " · " + gameResult(g)), document.createTextNode(" "),
        el("span", "rc-label", stage(g.stage) + " · " + pair(g.stocks, String)));
      row.append(d);
    });
    return [panelHead((isMe() ? "" : name(R.viewer) + " · ") + "Win% · all games", "← →"), s, row];
  }

  function turningChips(c) {
    const chips = el("div", "rc-chips rd-chips");
    if (c.stocks_behind > 0) chips.append(chip(minus + c.stocks_behind + (c.stocks_behind === 1 ? " stock" : " stocks")));
    chips.append(chip(clock(c.frame)));
    return chips;
  }

  // Turning point: that game's line, large, with the moment marked; the low and chips.
  function turningTab() {
    const c = turning();
    const g = gameOf(c.game_no);
    const out = [panelHead("Turning point · " + gameNo(c.game_no) + " " + clock(c.frame), "← →")];
    if (charted(g)) out.push(gameChart(g, 300, { moment: { frame: c.frame, p: c.p_winner } }));
    const foot = el("div", "rd-foot");
    const big = el("div", "rd-foot-num");
    big.append(display(pct(c.p_winner), "rd-n56 rc-acc"), turningChips(c));
    foot.append(big);
    out.push(foot);
    return out;
  }

  // Swings: both, each with its game's line and the stretch highlighted.
  function swingsTab() {
    const out = [panelHead("Biggest swings", "← →")];
    R.cards.filter((c) => c.type === "swing").forEach((c) => {
      const box = el("div", "rd-swing");
      const head = el("div", "rd-row");
      const left = el("div");
      left.append(el("div", c.by_viewer ? "rd-who" : "rd-who rc-t2", who(swingWho(c)) + " · G" + c.game_no + " · " + (KIND[c.kind] || c.kind)));
      const chips = el("div", "rc-chips");
      chips.append(chip(clock(c.from_frame)));
      const g = gameOf(c.game_no);
      if (charted(g)) chips.append(chip(pct(valueAt(g.series, c.from_frame)) + " → " + pct(valueAt(g.series, c.to_frame))));
      left.append(chips);
      head.append(left, display(swingPct(c), "rd-n52" + (c.by_viewer ? " rc-acc" : "")));
      box.append(head);
      if (charted(g)) {
        box.append(gameChart(g, 130, { stroke: C.text2, stretch: c, stretchColor: c.by_viewer ? C.accent : C.text }));
      }
      out.push(box);
    });
    return out;
  }

  function statList(pairs, cls) {
    const dl = el("dl", cls);
    for (const [k, v, acc, cls] of pairs) {
      const d = el("div", cls || null);
      const dt = el("dt", "rc-label", k);
      const dd = el("dd", "rc-display" + (acc ? " rc-acc" : ""), v);
      d.append(dt, dd);
      dl.append(d);
    }
    return dl;
  }

  // Game N: its line, large, and its numbers.
  function gameTab(no) {
    const g = gameOf(no);
    const i = games().indexOf(g);
    const out = [panelHead("Game " + no + " · " + stage(g.stage), "← →")];
    const t = turning();
    const sw = viewerSwing();
    if (charted(g)) {
      out.push(gameChart(g, 300, {
        moment: t && t.game_no === no ? { frame: t.frame, p: t.p_winner } : null,
        stretch: sw && sw.game_no === no ? sw : null,
      }));
    }
    const low = lowOf(g);
    const stats = [["Result", gameResult(g)], ["Stocks", pair(g.stocks, String)],
      ["Damage", pair(g.damage, (d) => Math.round(d) + "%")], ["Time", gameLen(i)]];
    if (low !== null) stats.push([lowLabel(), pct(low), !!(t && t.game_no === no)]);
    stats.push(["Characters", char(g.chars[0]) + " · " + char(g.chars[1]), false, "rd-gtext"]);
    out.push(statList(stats, "rd-gstats"));
    return out;
  }

  // The full game table: Game, Stage, Characters, Result, Stocks, Damage, Time, low, Report.
  function fillGames(t, withRating) {
    t.textContent = "";
    const gs = games();
    const anyLow = gs.some((g) => lowOf(g) !== null);
    const head = ["Game", "Stage", "Characters", "Result", "Stocks", "Damage", "Time"];
    if (anyLow) head.push(lowLabel());
    if (canReport()) head.push("");
    const thead = el("thead");
    thead.append(row(head, "th"));
    const tbody = el("tbody");
    const tg = turning();
    gs.forEach((g, i) => {
      const cells = [
        { text: String(g.game_no), cls: "n" },
        { text: stage(g.stage) },
        { text: char(g.chars[0]) + " · " + char(g.chars[1]) },
        { text: gameResult(g) },
        { text: pair(g.stocks, String), cls: "n" },
        { text: pair(g.damage, (d) => Math.round(d) + "%"), cls: "n" },
        { text: gameLen(i), cls: "n" },
      ];
      if (anyLow) {
        const low = lowOf(g);
        cells.push({ text: low === null ? dash : pct(low), cls: "n" + (low !== null && tg && tg.game_no === g.game_no ? " rc-acc" : "") });
      }
      if (canReport()) cells.push({ node: reportLink(i) || el("span") });
      tbody.append(row(cells));
    });
    t.append(thead, tbody);
    if (withRating) {
      const r = result();
      const tfoot = el("tfoot");
      const tr = row([{ text: "Rating" }, { text: Math.round(r.rating_before) + " → " + Math.round(r.rating_after), cls: "n" },
        { text: signed(Math.round(r.rating_after - r.rating_before)), cls: "n rc-acc" }]);
      tr.lastChild.colSpan = head.length - 2;
      tfoot.append(tr);
      t.append(tfoot);
    }
  }

  // Table: the full table, widened, with the rating and the swings.
  function tableTab() {
    const out = [panelHead("Table")];
    const t = el("table", "rc-table rd-table");
    fillGames(t, true);
    const wrap = el("div", "rc-scroll");
    wrap.append(t);
    out.push(wrap);
    const sw = R.cards.filter((c) => c.type === "swing");
    if (sw.length) {
      const st = el("table", "rc-table rd-table");
      const h = el("thead");
      h.append(row(["Swing", "Game", "Clock", "Kind", "Win%"], "th"));
      const b = el("tbody");
      for (const c of sw) {
        b.append(row([{ text: who(swingWho(c)) }, { text: String(c.game_no), cls: "n" }, { text: clock(c.from_frame), cls: "n" },
          { text: KIND[c.kind] || c.kind }, { text: swingPct(c), cls: "n" + (c.by_viewer ? " rc-acc" : "") }]));
      }
      st.append(h, b);
      const w2 = el("div", "rc-scroll");
      w2.append(st);
      out.push(w2);
    }
    return out;
  }

  // The side column: turning point, biggest swings, stats. Boxes without data are left out.
  function renderSide() {
    const side = $("rd-side");
    side.textContent = "";
    const t = turning();
    if (t) {
      const b = el("div", "rd-box");
      const line = el("div", "rd-foot-num");
      line.append(display(pct(t.p_winner), "rd-n56 rc-acc"));
      if (t.stocks_behind > 0) line.append(chip(minus + t.stocks_behind + (t.stocks_behind === 1 ? " stock" : " stocks")));
      b.append(label("Turning point · " + gameNo(t.game_no) + " " + clock(t.frame)), line);
      side.append(b);
    }
    const sw = R.cards.filter((c) => c.type === "swing");
    if (sw.length) {
      const b = el("div", "rd-box");
      b.append(label("Biggest swings"));
      for (const c of sw) {
        const r = el("div", "rd-row rd-swing-row");
        r.append(el("span", c.by_viewer ? null : "rc-t2", who(swingWho(c)) + " · G" + c.game_no + " · " + (KIND[c.kind] || c.kind)),
          display(swingPct(c), "rd-n34" + (c.by_viewer ? " rc-acc" : "")));
        b.append(r);
      }
      side.append(b);
    }
    const facts = R.cards.filter((c) => c.type === "fact");
    if (facts.length) {
      const b = el("div", "rd-box");
      b.append(statList(facts.map((f) => [f.label, f.value]), "rd-facts"));
      side.append(b);
    }
    side.hidden = !side.firstChild;
  }

  function renderHead() {
    const r = result();
    $("rd-where").textContent = where() + " · Set recap";
    $("rd-score").textContent = (r.won ? "Won " : "Lost ") + scoreText(r.score);
    $("rd-vs").textContent = "vs " + name(r.opponent);
    const stats = [["Rating", String(Math.round(r.rating_after))],
      ["Change", signed(Math.round(r.rating_after - r.rating_before)), true]];
    const low = lowPoint();
    if (low) stats.push([lowLabel(), pct(low.p)]);
    else if (r.set_series && r.set_series.length) stats.push([lowLabel(), pct(Math.min(...r.set_series))]);
    const dl = statList(stats, "rd-stats");
    dl.id = "rd-stats";
    $("rd-stats").replaceWith(dl);
  }

  function tabNodes(key) {
    if (key === "set") return setTab();
    if (key === "turning") return turningTab();
    if (key === "swings") return swingsTab();
    if (key === "table") return tableTab();
    if (key.startsWith("game-")) return gameTab(Number(key.slice(5)));
    return [];
  }

  // The share image for what the wide view shows: the panel of the same kind.
  function pngIndex() {
    if (!wide.matches) return at;
    const kind = tab === "turning" ? "turning" : tab === "swings" ? "swings" : tab && tab.startsWith("game-") ? "games"
      : tab === "table" ? "summary" : "result";
    const i = R.panels.findIndex((p) => p.kind === kind);
    return i < 0 ? 0 : i;
  }

  function setPng() {
    $("rc-png").href = "/r/" + encodeURIComponent(share) + "/" + pngIndex() + ".png?v=" + R.version;
  }

  function showTab(key, animate, focus) {
    tab = key;
    const bar = $("rd-tabs");
    for (const b of bar.children) {
      const on = b.dataset.tab === key;
      b.setAttribute("aria-selected", String(on));
      b.tabIndex = on ? 0 : -1;
      if (on && focus) b.focus();
    }
    const panel = $("rd-panel");
    panel.textContent = "";
    panel.dataset.tab = key;
    panel.setAttribute("aria-labelledby", "rd-tab-" + key);
    for (const n of tabNodes(key)) panel.append(n);
    const full = key === "table";
    $("rd-stage").classList.toggle("rd-full", full || !$("rd-side").firstChild);
    $("rd-below").hidden = full;
    if (animate && !reduce.matches) {
      panel.classList.remove("rd-in");
      void panel.offsetWidth;
      panel.classList.add("rd-in");
      // Drop the class once it has played, so nothing (a relayout, a capture) replays it.
      panel.addEventListener("animationend", () => panel.classList.remove("rd-in"), { once: true });
    }
    const url = new URL(location.href);
    url.searchParams.set("tab", key);
    history.replaceState(null, "", url.pathname + url.search + url.hash);
    setPng();
  }

  function stepTab(d) {
    if (!tabs.length) return;
    const i = tabs.findIndex((t) => t.key === tab);
    const next = Math.min(tabs.length - 1, Math.max(0, i + d));
    if (next !== i) showTab(tabs[next].key, true, document.activeElement && document.activeElement.closest("#rd-tabs"));
  }

  function renderWide() {
    renderHead();
    tabs = tabList();
    const bar = $("rd-tabs");
    bar.textContent = "";
    for (const t of tabs) {
      const b = el("button", "rd-tab", t.label);
      b.type = "button";
      b.id = "rd-tab-" + t.key;
      b.dataset.tab = t.key;
      b.setAttribute("role", "tab");
      b.setAttribute("aria-controls", "rd-panel");
      b.addEventListener("click", () => showTab(t.key, true));
      bar.append(b);
    }
    bar.hidden = !tabs.length;
    $("rd-stage").hidden = !tabs.length;
    renderSide();
    if (tabs.length) {
      const want = tab || new URLSearchParams(location.search).get("tab");
      showTab(tabs.some((t) => t.key === want) ? want : tabs[0].key, false);
    } else {
      $("rd-below").hidden = false;
    }
    fillGames($("rd-games"), false);
    $("rd-credit").hidden = !hasWinProb();
    $("rc-queue").hidden = me === null;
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
    $("rc-card").setAttribute("aria-label", (at + 1) + " / " + R.panels.length);
    setPng();
  }

  function renderAll() {
    renderPanel(0);
    renderTable();
    renderWide();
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
    $("rc-share").addEventListener("click", () => doShare($("rc-share")));
    for (const b of document.querySelectorAll(".rc-tog button")) {
      b.addEventListener("click", (e) => {
        e.stopPropagation();
        setView(b.dataset.view);
      });
    }
    document.addEventListener("keydown", (e) => {
      if (e.altKey || e.ctrlKey || e.metaKey) return;
      if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
      const d = e.key === "ArrowLeft" ? -1 : 1;
      if (wide.matches) stepTab(d);
      else go(d);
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
    P.set(data);
    const t = result();
    if (t) {
      // A label: the winner, the score, the loser ("A 2–1 B").
      const [w, l] = t.won ? [R.viewer, t.opponent] : [t.opponent, R.viewer];
      const s = t.won ? t.score : [t.score[1], t.score[0]];
      const title = name(w) + " " + scoreText(s) + " " + name(l);
      document.title = title;
      $("title").textContent = title;
    }
    // The hero: both players' portraits, viewer first, with a pack only.
    const mains = Array.isArray(R.mains) ? R.mains : [];
    const opp = t ? t.opponent : null;
    const pics = [AB.art(mains[0], "css"), AB.art(mains[1], "css")];
    if (pics[0] || pics[1]) {
      const hero = el("div", "ab-hero ab-hero-recap");
      [[pics[0], R.viewer, t && t.won], [pics[1], opp, t && !t.won]].forEach(([pic, who, won]) => {
        const fig = el("div", "ab-hero-side" + (won ? " ab-won" : ""));
        if (pic) fig.append(pic);
        if (who !== null) fig.append(el("span", "rc-label", name(who)));
        hero.append(fig);
      });
      $("main").prepend(hero);
      AB.creditIfArt($("main"));
    }
    $("rc-png").hidden = true;
    // Share, PNG and Queue again sit in the top bar, in place of its QUEUE.
    $("bar-end").prepend($("rc-head-actions"));
    $("main").hidden = false;
    wire();
    setView(new URLSearchParams(location.search).get("view") === "table" ? "table" : "story");
    renderAll();
    getJson("/ladder/api/me").then((m) => {
      me = m.account_id;
      if (me !== null) renderAll();
    }).catch(() => {});
  }).catch((e) => setNotice("status", e.status === 404 ? "Not found" : "Error " + (e.status || "")));
})();
