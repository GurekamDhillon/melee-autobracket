// The recap's model tabs (Danger, Openings, Habits): which of them a recap gets, which games
// the engine worker analyses, and the numbers the tabs show, from each game's GameModels
// (`sm_analyse_blob`). No drawing here: recap.js draws. Pairs are [viewer, opponent].
// tests/recap_models.mjs checks it under Node.
const RecapModels = (function () {
  // External character id (as the recap's cards carry them) to the internal id the habits
  // population table is keyed by.
  const INTERNAL = [2, 3, 1, 24, 4, 5, 6, 17, 0, 18, 16, 8, 9, 12, 10, 15, 13, 14, 19, 7, 22, 20, 21, 26, 23, 25];
  // The habit groups in HabitCounts order (crates/stats_engine/src/habits.rs).
  const GROUPS = [
    { key: "tech", label: "Tech", options: ["In place", "Toward", "Away", "Missed"] },
    { key: "oos", label: "Out of shield", options: ["Jump", "Grab", "Up-B", "Up smash", "Roll", "Spot dodge", "Wavedash"] },
    { key: "ledge", label: "Ledge", options: ["Getup", "Roll", "Jump", "Attack", "Drop"] },
    { key: "getup", label: "Getup", options: ["Stand", "Roll toward", "Roll away", "Attack"] },
  ];
  // The openings ratio needs this much expected damage in all (the server's MIN_EXPECTED_SUM).
  const MIN_EXPECTED = 5;
  // A missing rating band for sm_shrink: the "all" prior.
  const NO_BAND = 255;

  const ids = (R) => R.models || {};
  const gameCards = (R) => (R.cards || []).filter((c) => c.type === "game");

  // The games to analyse: those with a frames address, in game order ({index, url}).
  function jobs(R) {
    const fr = Array.isArray(R.frames) ? R.frames : [];
    const out = [];
    fr.forEach((url, index) => {
      if (typeof url === "string" && url) out.push({ index, url });
    });
    return out;
  }

  // What the worker has given so far: one entry per analysed game, in game order.
  const state = () => ({ games: [], habits: null, pop: null });

  // Game `index`'s GameModels; left out when the viewer's port (and so their side) is unknown.
  function add(M, R, index, gm) {
    const port = Array.isArray(R.ports) ? R.ports[index] : null;
    if (typeof port !== "number" || !gm || typeof gm.lower_port !== "number") return;
    const card = gameCards(R)[index];
    const side = gm.lower_port === port ? 0 : 1;
    M.games = M.games.filter((g) => g.index !== index);
    M.games.push({ index, game_no: card ? card.game_no : index + 1, chars: card ? card.chars : null, side, gm });
    M.games.sort((a, b) => a.index - b.index);
  }

  // [viewer, opponent] of a per-side pair.
  const mine = (pair, side) => [pair[side], pair[1 - side]];

  // Danger: per game, both lines, time in danger and the peak; for the set, the time weighted
  // by points and each player's first highest peak.
  function danger(M) {
    const rows = [];
    for (const g of M.games) {
      const d = g.gm.danger;
      if (!d || !g.gm.danger_time || !g.gm.danger_peak) continue;
      rows.push({ game_no: g.game_no, series: mine(d, g.side), time: mine(g.gm.danger_time, g.side),
        peak: mine(g.gm.danger_peak, g.side) });
    }
    const set = { time: [null, null], peak: [null, null] };
    for (const k of [0, 1]) {
      let pts = 0, over = 0;
      for (const r of rows) {
        const n = r.series[k].length;
        pts += n;
        over += r.time[k] * n;
        const [frame, p] = r.peak[k];
        if (!set.peak[k] || p > set.peak[k].p) set.peak[k] = { game_no: r.game_no, frame, p };
      }
      set.time[k] = pts ? over / pts : null;
    }
    return { rows, set };
  }

  // Openings: the viewer's conversions as the attacker that the punish model valued, in game
  // order, with the best and the worst by damage − expected marked; and the totals.
  function openings(M) {
    const rows = [];
    for (const g of M.games) {
      for (const o of g.gm.openings || []) {
        const c = o.conv;
        if (!c || c.attacker !== g.side || typeof o.expected !== "number") continue;
        const damage = c.end_percent - c.start_percent;
        if (!Number.isFinite(damage) || !Number.isFinite(o.expected)) continue;
        rows.push({ game_no: g.game_no, frame: c.start_frame, damage, expected: o.expected, kill: !!c.did_kill, mark: null });
      }
    }
    const gap = (r) => r.damage - r.expected;
    let best = null, worst = null;
    for (const r of rows) {
      if (!best || gap(r) > gap(best)) best = r;
      if (!worst || gap(r) < gap(worst)) worst = r;
    }
    if (best) best.mark = "best";
    if (worst && gap(worst) < gap(best)) worst.mark = "worst";
    const actual = rows.reduce((s, r) => s + r.damage, 0);
    const expected = rows.reduce((s, r) => s + r.expected, 0);
    return { rows, n: rows.length, actual, expected, over: expected >= MIN_EXPECTED ? actual / expected - 1 : null };
  }

  // Habits: the viewer's counts summed over the analysed games, and the character pair
  // (internal ids) they played most.
  function habitCounts(M) {
    const counts = {};
    for (const grp of GROUPS) counts[grp.key] = grp.options.map(() => 0);
    const pairs = new Map();
    for (const g of M.games) {
      const h = g.gm.habits && g.gm.habits[g.side];
      if (h) {
        for (const grp of GROUPS) {
          (h[grp.key] || []).forEach((n, i) => {
            if (i < counts[grp.key].length) counts[grp.key][i] += n;
          });
        }
      }
      if (g.chars && INTERNAL[g.chars[0]] !== undefined && INTERNAL[g.chars[1]] !== undefined) {
        const k = INTERNAL[g.chars[0]] + "-" + INTERNAL[g.chars[1]];
        pairs.set(k, (pairs.get(k) || 0) + 1);
      }
    }
    let pair = null, most = 0;
    for (const [k, n] of pairs) {
      if (n > most) {
        most = n;
        pair = k.split("-").map(Number);
      }
    }
    return { counts, pair };
  }

  // Per group, its rows: the option, the shrunk share (sm_shrink), the raw n, the population
  // share (null when the population cell is missing).
  function habitRows(counts, splits, pop) {
    const out = {};
    for (const grp of GROUPS) {
      const s = splits && splits[grp.key];
      const q = pop && pop[grp.key];
      out[grp.key] = grp.options.map((option, i) => ({
        option,
        p: Array.isArray(s) && typeof s[i] === "number" ? s[i] : null,
        n: counts[grp.key][i],
        pop: Array.isArray(q) && typeof q[i] === "number" ? q[i] : null,
      }));
    }
    return out;
  }

  // The rating band sm_shrink takes.
  const band = (R) => (typeof R.band === "number" && R.band >= 0 && R.band <= 3 ? R.band : NO_BAND);
  // Whether the Habits tab has population numbers: only once the habits table has loaded.
  const hasPop = (M) => !!(M.pop && typeof M.pop === "object" && M.pop.cells);

  // The population's split per group for the viewer's own cell: their pair (internal ids) and
  // their rating band, exactly. A group whose cell is missing or under the table's min_n is
  // null (a dash); there is no fallback to the all-ratings cell, nor for an unrated viewer.
  function popShares(table, pair, b) {
    const out = {};
    for (const grp of GROUPS) out[grp.key] = null;
    if (!table || !table.cells || !pair || typeof b !== "number" || b < 0 || b > 3) return out;
    const cell = table.cells[pair[0] + "-" + pair[1] + "-" + b];
    if (!cell) return out;
    const min = typeof table.min_n === "number" ? table.min_n : 0;
    for (const grp of GROUPS) {
      const c = cell[grp.key];
      if (!Array.isArray(c) || c.length !== grp.options.length) continue;
      const n = c.reduce((a, x) => a + x, 0);
      if (n > 0 && n >= min) out[grp.key] = c.map((x) => x / n);
    }
    return out;
  }

  // The model tabs this recap has now, in order. Danger and Openings need their model's id;
  // Habits needs the habits table (a danger-only load has no Habits tab).
  function tabs(R, M) {
    const out = [];
    if (ids(R).danger && danger(M).rows.length) out.push("danger");
    if (ids(R).punish && openings(M).rows.length) out.push("openings");
    const s = M.habits && M.habits.splits;
    if (hasPop(M) && s && GROUPS.some((g) => Array.isArray(s[g.key]))) out.push("habits");
    return out;
  }

  return { GROUPS, NO_BAND, jobs, state, add, danger, openings, habitCounts, habitRows, band, hasPop, popShares, tabs };
})();
