// The recap's story panels and their drawing helpers, shared by the recap page (/r/{share_id})
// and the recap stream overlay. Cards are viewer-first: pairs are [viewer, opponent], and
// winner_side 0 means the viewer won. `RecapPanels.make(hooks)` gives the panels of one recap;
// its `set(data)` takes the recap API's answer. `hooks.report(gameIndex)` makes a game's Report
// link and `hooks.actions()` the Summary card's buttons; the overlay passes neither.
const RecapPanels = (function () {
  const { el } = AB;
  const NS = "http://www.w3.org/2000/svg";

  const STAGE_SHORT = { 2: "FoD", 3: "PS", 8: "YS", 28: "DL", 31: "BF", 32: "FD" };
  const KIND = { hit: "Hit", stock: "Stock" };
  // The facts' labels as the summary grid shows them (the cards keep the long ones).
  const FACT_SHORT = { "Longest game": "Longest" };
  const C = { rule: "#1b1f24", grid: "#22272e", chart: "#3a4250", text: "#e9edf5", text2: "#8a93a6",
    muted: "#6b7480", divider: "#1f242b", accent: "#ff5a36" };

  const dash = "–";
  const minus = "−";
  const stage = AB.stageName;
  const stageShort = (id) => STAGE_SHORT[id] || String(id);
  const char = AB.charName;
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

  // ---- words and numbers --------------------------------------------------------------------

  function label(text, cls) {
    return el("div", "rc-label" + (cls ? " " + cls : ""), text);
  }

  function display(text, cls) {
    return el("div", "rc-display" + (cls ? " " + cls : ""), text);
  }

  function chip(text) {
    return el("span", "rc-chip", text);
  }

  function gameResult(g) {
    if (g.state !== "counted") return g.state;
    return g.winner_side === 0 ? "W" : g.winner_side === 1 ? "L" : dash;
  }

  const pair = (xs, f) => (xs[0] === null || xs[1] === null ? dash : f(xs[0]) + dash + f(xs[1]));

  // ---- one recap's panels -------------------------------------------------------------------

  function make(hooks) {
    const h = hooks || {};
    let R = null; // the API's answer
    const card = (i) => R.cards[i];
    const name = (id) => R.names[String(id)] || "player " + id;
    const result = () => R.cards.find((c) => c.type === "result");
    const summary = () => R.cards.find((c) => c.type === "summary");
    const games = () => R.cards.filter((c) => c.type === "game");
    const gameOf = (no) => games().find((g) => g.game_no === no);
    const turning = () => R.cards.find((c) => c.type === "turning");
    const hasWinProb = () => R.cards.some((c) => c.type === "turning" || c.type === "swing" ||
      (c.type === "game" && c.series && c.series.length));
    const where = () => (R.season ? "Ladder · " + R.season : "Ladder");
    const scoreText = (s) => s[0] + dash + s[1];
    // A game's number as the pages write it: G3.
    const gameNo = (n) => "G" + n;
    const lowOf = (g) => (g.series && g.series.length ? Math.min(...g.series.map((x) => x[1])) : null);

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
        const rep = h.report ? h.report(games().indexOf(g)) : null;
        if (rep) foot.append(rep);
        row.append(foot);
        body.append(row);
      });
      return [body];
    }

    // Summary: the score, rating and change, the low and the facts; then the hooks' buttons.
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
      if (!h.actions) return [body];
      const foot = el("div", "rc-card-actions");
      foot.append(...h.actions());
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

    return {
      set(data) { R = data; },
      panelNodes, segLabel, card, name, result, summary, games, gameOf, turning, hasWinProb, where,
      scoreText, gameNo, lowOf,
    };
  }

  return {
    make, STAGE_SHORT, KIND, FACT_SHORT, C, dash, minus, stage, stageShort, char, pct, signed, clock,
    svg, chart, points, pointAt, valueAt, polyline, midline, label, display, chip, gameResult, pair,
  };
})();
