// Node check of the recap's model tabs logic (assets/pages/recap-models.js): which tabs a recap
// gets, which games the worker analyses, and the numbers the Danger, Openings and Habits tabs
// show. Run by tests/view.rs (`node tests/recap_models.mjs <server crate dir> <case>`).
// Synthetic values only.
import { readFileSync } from "node:fs";
import assert from "node:assert/strict";

const dir = process.argv[2];
const which = process.argv[3] || "all";
const src = readFileSync(dir + "/assets/pages/recap-models.js", "utf8");
const RecapModels = new Function(src + "\nreturn RecapModels;")();

// A Game card (viewer-first), and one game's GameModels as sm_analyse_blob writes it.
const card = (no, chars) => ({ type: "game", game_no: no, chars: chars || [2, 9], state: "counted" });
function gm(lower, opts) {
  const o = opts || {};
  return {
    lower_port: lower,
    danger: o.danger === undefined ? [[[0, 0.1], [10, 0.6], [20, 0.7], [30, 0.2]], [[0, 0.3], [10, 0.2], [20, 0.1], [30, 0.9]]] : o.danger,
    danger_time: o.danger === null ? null : [0.5, 0.25],
    danger_peak: o.danger === null ? null : [[20, 0.7], [30, 0.9]],
    openings: o.openings || [],
    habits: o.habits || [
      { tech: [1, 0, 2, 1], oos: [0, 0, 0, 0, 0, 0, 0], ledge: [0, 0, 0, 0, 0], getup: [0, 0, 0, 0] },
      { tech: [0, 0, 0, 0], oos: [3, 0, 0, 0, 0, 0, 0], ledge: [0, 0, 0, 0, 0], getup: [0, 0, 0, 0] },
    ],
    ids: {},
  };
}
const conv = (attacker, start, from, to, kill, expected) => ({
  conv: { attacker, victim: 1 - attacker, start_frame: start, end_frame: start + 60, start_percent: from,
    end_percent: to, did_kill: kill, moves: 2, opening: "neutral_win" },
  expected, p_kill: null,
});
const MODELS = { danger: "d0d0d0d0d0d0d0d0", punish: "p0p0p0p0p0p0p0p0", habits: "h0h0h0h0h0h0" };

function noModels() {
  const R = { models: { danger: null, punish: null, habits: null }, frames: ["/f/1"], ports: [1], cards: [card(1)] };
  const M = RecapModels.state();
  RecapModels.add(M, R, 0, gm(1, { openings: [conv(0, 100, 0, 30, false, 20)] }));
  M.habits = { splits: { tech: [0.25, 0, 0.5, 0.25], oos: null, ledge: null, getup: null }, pop: null };
  const keys = RecapModels.tabs(R, M);
  assert.ok(!keys.includes("danger"), "no danger tab without a danger model: " + keys);
  assert.ok(!keys.includes("openings"), "no openings tab without a punish model: " + keys);
  assert.deepEqual(keys, [], "no habits tab without the habits table");
  // A recap from before the models pass has no `models` at all.
  const old = { frames: ["/f/1"], ports: [1], cards: [card(1)] };
  assert.deepEqual(RecapModels.tabs(old, M), []);
  // No Population column until the habits table has loaded (an id alone is not enough).
  assert.equal(RecapModels.hasPop(M), false);
  // With the models, all three, in order.
  const withM = { ...R, models: MODELS };
  assert.deepEqual(RecapModels.tabs(withM, M), ["danger", "openings"]);
  assert.equal(RecapModels.hasPop(M), false, "the id is there, the table failed to load");
  M.pop = { version: "t", bands: [1, 2, 3], min_n: 10, cells: {} };
  assert.equal(RecapModels.hasPop(M), true);
  assert.deepEqual(RecapModels.tabs(withM, M), ["danger", "openings", "habits"]);
  // Nothing analysed yet: no model tab.
  assert.deepEqual(RecapModels.tabs(withM, RecapModels.state()), []);
}

function framesGate() {
  const R = {
    models: MODELS,
    frames: ["/ladder/api/sets/7/frames/1", null, "/ladder/api/sets/7/frames/3"],
    ports: [1, 2, 4],
    cards: [card(1), card(2), card(3)],
  };
  assert.deepEqual(RecapModels.jobs(R).map((j) => [j.index, j.url]),
    [[0, "/ladder/api/sets/7/frames/1"], [2, "/ladder/api/sets/7/frames/3"]]);
  // A recap with no frames list (older server): nothing to analyse.
  assert.deepEqual(RecapModels.jobs({ cards: [card(1)] }), []);
  assert.deepEqual(RecapModels.jobs({ frames: [null, null], cards: [card(1), card(2)] }), []);
  // Only analysed games reach the tabs: game 2 never does.
  const M = RecapModels.state();
  RecapModels.add(M, R, 2, gm(1));
  RecapModels.add(M, R, 0, gm(1));
  assert.deepEqual(RecapModels.danger(M).rows.map((r) => r.game_no), [1, 3]);
  // A game whose viewer port is unknown is left out (its sides cannot be told apart).
  const R2 = { ...R, ports: [null, null, null] };
  const M2 = RecapModels.state();
  RecapModels.add(M2, R2, 0, gm(1));
  assert.deepEqual(RecapModels.danger(M2).rows, []);
  assert.deepEqual(RecapModels.tabs(R2, M2), []);
}

function numbers() {
  const R = { models: MODELS, frames: ["/f/1", "/f/2"], ports: [1, 4], cards: [card(1, [2, 9]), card(2, [2, 9])] };
  const M = RecapModels.state();
  // Game 1: the viewer is port 1, the lower port (side 0). Game 2: port 4, the higher (side 1).
  RecapModels.add(M, R, 0, gm(1, { openings: [conv(0, 120, 0, 40, false, 20), conv(1, 300, 0, 50, true, 30)] }));
  RecapModels.add(M, R, 1, gm(1, { openings: [conv(1, 600, 10, 15, false, 25), conv(1, 900, 20, 80, true, 30)] }));
  const d = RecapModels.danger(M);
  assert.deepEqual(d.rows[0].time, [0.5, 0.25]);
  assert.deepEqual(d.rows[1].time, [0.25, 0.5], "viewer first in game 2");
  assert.deepEqual(d.rows[1].peak, [[30, 0.9], [20, 0.7]]);
  assert.deepEqual(d.rows[1].series[0], [[0, 0.3], [10, 0.2], [20, 0.1], [30, 0.9]]);
  // The set: time weighted by points, the first highest peak.
  assert.deepEqual(d.set.time, [0.375, 0.375]);
  assert.deepEqual(d.set.peak, [{ game_no: 2, frame: 30, p: 0.9 }, { game_no: 1, frame: 30, p: 0.9 }]);

  const o = RecapModels.openings(M);
  // The viewer's conversions as the attacker only: side 0 in game 1, side 1 in game 2.
  assert.deepEqual(o.rows.map((r) => [r.game_no, r.frame, r.damage, r.expected, r.kill, r.mark]), [
    [1, 120, 40, 20, false, null],
    [2, 600, 5, 25, false, "worst"],
    [2, 900, 60, 30, true, "best"],
  ]);
  assert.equal(o.n, 3);
  assert.equal(o.actual, 105);
  assert.equal(o.expected, 75);
  assert.ok(Math.abs(o.over - 0.4) < 1e-9);
  // No expected values (no punish model): no rows, no ratio.
  const M0 = RecapModels.state();
  RecapModels.add(M0, R, 0, gm(1, { openings: [conv(0, 120, 0, 40, false, null)] }));
  assert.equal(RecapModels.openings(M0).rows.length, 0);
  assert.equal(RecapModels.openings(M0).over, null);

  // Habits: the viewer's counts summed over games, and the character pair (internal ids).
  const h = RecapModels.habitCounts(M);
  assert.deepEqual(h.counts.tech, [1, 0, 2, 1], "game 1 side 0 + game 2 side 1 (all zero)");
  assert.deepEqual(h.counts.oos, [3, 0, 0, 0, 0, 0, 0]);
  assert.deepEqual(h.pair, [1, 18], "Fox (2) and Marth (9) as internal ids");
  assert.deepEqual(RecapModels.GROUPS.map((g) => [g.key, g.label, g.options.length]),
    [["tech", "Tech", 4], ["oos", "Out of shield", 7], ["ledge", "Ledge", 5], ["getup", "Getup", 4]]);
  // Each group's rows: the shrunk %, the raw n, the population % (null when the cell is missing).
  const rows = RecapModels.habitRows(h.counts, { tech: [0.3, 0.1, 0.4, 0.2], oos: null, ledge: null, getup: null },
    { tech: [0.5, 0.2, 0.2, 0.1], oos: null, ledge: null, getup: null });
  assert.deepEqual(rows.tech[2], { option: "Away", p: 0.4, n: 2, pop: 0.2 });
  assert.deepEqual(rows.oos[0], { option: "Jump", p: null, n: 3, pop: null });
  // The band sm_shrink takes: 0..3, else 255.
  assert.equal(RecapModels.band({ band: 2 }), 2);
  assert.equal(RecapModels.band({ band: null }), 255);
  assert.equal(RecapModels.band({}), 255);
}

// The Population column: the viewer's exact (pair, band) cell or a dash, never the "all" cell.
function population() {
  const cell = (n) => ({ tech: [n, n, n, n], oos: [n, 0, 0, 0, 0, 0, 0], ledge: [0, 0, 0, 0, 0], getup: [n, n, 0, 0] });
  const table = { version: "t", bands: [1, 2, 3], min_n: 200,
    cells: { "1-18-all": cell(1000), "1-18-2": cell(40), "1-18-3": cell(100) } };
  const P = RecapModels.popShares;
  // Band 2's cell is under min_n in every group (160, 40, 0, 80): all dashes, though "all" is full.
  assert.deepEqual(P(table, [1, 18], 2), { tech: null, oos: null, ledge: null, getup: null });
  // Band 3: tech has 400 (shown), oos 100 and getup 200 (200 is enough), ledge none.
  const b3 = P(table, [1, 18], 3);
  assert.deepEqual(b3.tech, [0.25, 0.25, 0.25, 0.25]);
  assert.equal(b3.oos, null);
  assert.equal(b3.ledge, null);
  assert.deepEqual(b3.getup, [0.5, 0.5, 0, 0]);
  // No band (unrated), a band with no cell, another pair, no table: dashes, never "all".
  for (const [pair, b] of [[[1, 18], 255], [[1, 18], null], [[1, 18], 0], [[18, 1], 3]]) {
    assert.deepEqual(P(table, pair, b), { tech: null, oos: null, ledge: null, getup: null }, JSON.stringify([pair, b]));
  }
  assert.deepEqual(P(null, [1, 18], 3), { tech: null, oos: null, ledge: null, getup: null });
  // Into the rows: the dash where the cell is missing.
  const rows = RecapModels.habitRows({ tech: [1, 0, 0, 0], oos: [0, 0, 0, 0, 0, 0, 0], ledge: [0, 0, 0, 0, 0], getup: [0, 0, 0, 0] },
    { tech: [0.4, 0.2, 0.2, 0.2], oos: null, ledge: null, getup: null }, P(table, [1, 18], 2));
  assert.equal(rows.tech[0].pop, null);
}

const CASES = { noModels, framesGate, numbers, population };
for (const [name, f] of Object.entries(CASES)) {
  if (which === "all" || which === name) f();
}
console.log("recap models ok: " + which);
