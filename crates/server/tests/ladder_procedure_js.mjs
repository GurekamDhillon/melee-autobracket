// The set page's procedure panel's pure parts (`SetProcedure` in assets/pages/ladder-procedure.js),
// under Node: the stage cards' classes and names, the turn line, the notes and the clock. Run by
// tests/ladder_procedure_js.rs (`node tests/ladder_procedure_js.mjs <server crate dir>`).
import { readFileSync } from "node:fs";
import { join } from "node:path";

const dir = process.argv[2];
const src = readFileSync(join(dir, "assets/pages/ladder-procedure.js"), "utf8");
const P = new Function(src + "\nreturn SetProcedure;")();
const check = (name, got, want) => {
  const g = JSON.stringify(got), w = JSON.stringify(want);
  if (g !== w) throw new Error(name + ": " + g + " != " + w);
};

const base = {
  set_id: 812, rev: 3, game_no: 1, score: [0, 0], phase: "procedure", paused: null,
  step: { kind: "strike", who: "me", left: 1, deadline: 1000, timer_s: 20 },
  first_mover: "me", last_auto: null, by_organiser: false,
};
const open = { id: 32, state: "open" };

check("my strike: open is clickable", P.cellClass(open, base), "sp-cell sp-open sp-act");
check("their strike: not", P.cellClass(open, { ...base, step: { ...base.step, who: "opponent" } }), "sp-cell sp-open");
check("struck", P.cellClass({ id: 31, state: "struck", by: "opponent" }, base), "sp-cell sp-struck");
check("out of pool", P.cellClass({ id: 3, state: "out_of_pool" }, base), "sp-cell sp-out");
check("won here, my pick", P.cellClass({ id: 8, state: "won_here", by: "me" }, { ...base, step: { ...base.step, kind: "pick" } }), "sp-cell sp-won");
check("chosen by the organiser", P.cellClass({ id: 2, state: "chosen", by: "organiser" }, base), "sp-cell sp-chosen sp-org");
check("character step: no card clicks", P.cellClass(open, { ...base, step: { ...base.step, kind: "character" } }), "sp-cell sp-open");
check("paused: no clicks", P.cellClass(open, { ...base, paused: { by: "organiser" } }), "sp-cell sp-open");
check("ready: no clicks", P.cellClass(open, { ...base, phase: "ready" }), "sp-cell sp-open");
check("unknown state reads as out", P.cellClass({ id: 9, state: "variant" }, base), "sp-cell sp-out");

check("by me", P.cellBy({ state: "struck", by: "me" }, "Maple"), "You");
check("by them", P.cellBy({ state: "banned", by: "opponent" }, "Maple"), "Maple");
check("won here", P.cellBy({ state: "won_here", by: "opponent" }, "Maple"), "Won here");
check("open", P.cellBy(open, "Maple"), "");
check("organiser", P.cellBy({ state: "chosen", by: "organiser" }, "Maple"), "Organiser");

check("my strike", P.turnLine(base, "Maple"), "Your turn · Strike");
check("my ban", P.turnLine({ ...base, step: { ...base.step, kind: "ban" } }, "Maple"), "Your turn · Ban");
check("both declare", P.turnLine({ ...base, step: { ...base.step, kind: "character", who: "both" } }, "Maple"), "Your turn");
check("their pick", P.turnLine({ ...base, step: { ...base.step, kind: "pick", who: "opponent" } }, "Maple"), "Maple is picking");
check("their strike", P.turnLine({ ...base, step: { ...base.step, who: "opponent" } }, "Maple"), "Maple is striking");
check("the site moves", P.turnLine({ ...base, step: { ...base.step, kind: "coin", who: "site" } }, "Maple"), "");
check("organiser pause", P.turnLine({ ...base, paused: { by: "organiser" } }, "Maple"), "Paused by organiser");
check("rejoin wait", P.turnLine({ ...base, phase: "rejoin_wait", paused: { by: "rejoin" } }, "Maple"), "Paused");
check("ready", P.turnLine({ ...base, phase: "ready", step: null }, "Maple"), "");
check("review", P.turnLine({ ...base, phase: "review" }, "Maple"), "Review");
check("no state", P.turnLine(null, "Maple"), "");

check("coin: me", P.notes(base, "Maple"), ["Coin toss: you strike first"]);
check("coin: them", P.notes({ ...base, first_mover: "opponent" }, "Maple"), ["Maple strikes first"]);
check("game 2: no coin", P.notes({ ...base, game_no: 2 }, "Maple"), []);
check("time's up", P.notes({ ...base, game_no: 2, last_auto: { kind: "ban", who: "opponent" } }, "Maple"), ["Time's up: random ban"]);
check("character timeout: no line", P.notes({ ...base, game_no: 2, last_auto: { kind: "character", who: "me" } }, "Maple"), []);
check("organiser", P.notes({ ...base, game_no: 2, by_organiser: true }, "Maple"), ["Changed by organiser"]);

const offering = { ...base, agreements: { stage: true, waive_clause: true }, chosen_stage: null,
  offers: [{ n: 4, by: "opponent", stage: 31, waive: false }, { n: 5, by: "me", stage: null, waive: true }] };
check("offers on game 1", P.canOffer(offering), { stage: true, waive: false });
check("waive from game 2", P.canOffer({ ...offering, game_no: 2 }), { stage: true, waive: true });
check("no offers once chosen", P.canOffer({ ...offering, chosen_stage: 31 }), { stage: false, waive: false });
check("no offers while paused", P.canOffer({ ...offering, paused: { by: "organiser" } }), { stage: false, waive: false });
check("no offers without agreements", P.canOffer(base), { stage: false, waive: false });
check("offer sides", [P.offerSides(offering).mine.map((o) => o.n), P.offerSides(offering).theirs.map((o) => o.n)], [[5], [4]]);
check("offer list: open stages only", P.offerable({ stages: [{ id: 31, state: "struck", by: "me" }, { id: 8, state: "open" },
  { id: 28, state: "banned", by: "opponent" }, { id: 3, state: "out_of_pool" }, { id: 32, state: "won_here" }, { id: 2, state: "open" }] }), [8, 2]);
check("offer list: no state", P.offerable(null), []);
check("clock", [P.clock(17.9), P.clock(60), P.clock(125), P.clock(-3)], ["0:17", "1:00", "2:05", "0:00"]);

// A ladder set's stage rule: the picker's last win is crossed out like a struck stage, and
// there is no coin line.
const ladderPick = { ...base, game_no: 3, stage_rule: "random_then_loser_picks", first_mover: "me",
  step: { ...base.step, kind: "pick", who: "me" } };
const lastWin = { id: 32, state: "won_here" };
check("ladder rule", [P.ladderRule(ladderPick), P.ladderRule(base), P.ladderRule(null)], [true, false, false]);
check("ladder: last win crossed", [P.crossed(lastWin, ladderPick), P.crossed(lastWin, base)], [true, false]);
check("ladder: last win looks struck", P.cellClass(lastWin, ladderPick), "sp-cell sp-struck");
check("ladder: open stage clickable", P.cellClass({ id: 31, state: "open" }, ladderPick), "sp-cell sp-open sp-act");
check("ladder: no coin line", P.notes({ ...ladderPick, game_no: 1 }, "Maple"), []);
check("ladder: my pick", P.turnLine(ladderPick, "Maple"), "Your turn · Pick");
console.log("set procedure js ok");
