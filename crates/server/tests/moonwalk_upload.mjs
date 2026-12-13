// Moonwalk's uploads (`MoonwalkUpload`, moonwalk-upload.js) under Node: the box's first state,
// a signed-out choice kept in this browser, known keys never sent, and quiet stops.
import { readFileSync } from "node:fs";
import { join } from "node:path";

const dir = process.argv[2];
const src = readFileSync(join(dir, "assets/pages/moonwalk-upload.js"), "utf8");
const Up = new Function(src + "\nreturn MoonwalkUpload;")();
const check = (name, got, want) => {
  const g = JSON.stringify(got), w = JSON.stringify(want);
  if (g !== w) throw new Error(name + ": " + g + " != " + w);
};
const store = () => {
  const m = new Map();
  return { getItem: (k) => (m.has(k) ? m.get(k) : null), setItem: (k, v) => m.set(k, String(v)), m };
};
const games = (n, extra) => Array.from({ length: n }, (_, i) => ({ key: "k" + i, eligible: true, body: async () => "b" + i, ...(extra || {}) }));
function server({ have = [], full = false, upload = true, status = () => 201 } = {}) {
  const calls = { keys: [], games: [] };
  return {
    calls,
    api: {
      keys: async (ks) => { calls.keys.push(ks); return { have: ks.filter((k) => have.includes(k)), full, upload }; },
      game: async (k, body) => { calls.games.push([k, body]); return status(k); },
    },
  };
}

// checkbox_skips_upload: ticked, nothing is asked or sent; ticked mid-way, it stops there.
{
  const s = server();
  check("ticked", await Up.run(games(3), s.api, () => true), { sent: 0, known: 0, stopped: "analyse_only" });
  check("ticked: no request", s.calls, { keys: [], games: [] });
  const t = server();
  let n = 0;
  const r = await Up.run(games(5), { ...t.api, game: async (k, b) => { n += 1; return t.api.game(k, b); } }, () => n >= 2);
  check("ticked mid-way", r, { sent: 2, known: 0, stopped: "analyse_only" });
}

// known_keys_not_sent: the server's keys and ineligible games stay home; a key repeated once.
{
  const s = server({ have: ["k1"] });
  const list = games(3).concat([{ key: "k0", eligible: true, body: async () => "dup" }, { key: "k9", eligible: false, body: async () => "x" }]);
  const r = await Up.run(list, s.api, () => false);
  check("known", r, { sent: 2, known: 1, stopped: null });
  check("sent", s.calls.games.map((g) => g[0]), ["k0", "k2"]);
  check("asked once, eligible only", s.calls.keys, [["k0", "k1", "k2"]]);
}

// Batches of 500 keys.
{
  const s = server();
  await Up.run(games(1201), s.api, () => false);
  check("batches", s.calls.keys.map((b) => b.length), [500, 500, 201]);
}

// full_stops_quietly: full on the key check sends nothing; a 503 mid-way stops; no throw.
{
  const s = server({ full: true });
  check("full at once", await Up.run(games(2), s.api, () => false), { sent: 0, known: 0, stopped: "full" });
  check("full: nothing sent", s.calls.games.length, 0);
  const t = server({ status: (k) => (k === "k1" ? 503 : 201) });
  check("full mid-way", await Up.run(games(4), t.api, () => false), { sent: 1, known: 0, stopped: "full" });
  const u = server({ status: (k) => (k === "k0" ? 400 : 201) });
  check("one refused game", await Up.run(games(3), u.api, () => false), { sent: 2, known: 0, stopped: null });
  const v = server({ status: () => 429 });
  check("slow down", await Up.run(games(3), v.api, () => false), { sent: 0, known: 0, stopped: "rate" });
  const w = { keys: async () => null, game: async () => 201 };
  check("no answer", await Up.run(games(1), w, () => false), { sent: 0, known: 0, stopped: "error" });
}

// opted_out_account_prefills_analyse_only: "Save my replays" off ticks the box and the server's
// answer stops any upload.
{
  const st = store();
  st.setItem(Up.KEY, "0");
  check("signed in, off", Up.initialAnalyseOnly({ save_replays: false }, st), true);
  check("signed in, on", Up.initialAnalyseOnly({ save_replays: true }, st), false);
  const s = server({ upload: false });
  check("opted out", await Up.run(games(2), s.api, () => false), { sent: 0, known: 0, stopped: "opted_out" });
  check("opted out: nothing sent", s.calls.games.length, 0);
}

// signed_out_choice_in_local_storage: kept for the signed-out, never for an account.
{
  const st = store();
  check("default: upload", Up.initialAnalyseOnly(null, st), false);
  Up.remember(true, false, st);
  check("kept", st.getItem(Up.KEY), "1");
  check("read back", Up.initialAnalyseOnly(null, st), true);
  Up.remember(false, false, st);
  check("unticked", Up.initialAnalyseOnly(null, st), false);
  const acct = store();
  Up.remember(true, true, acct);
  check("signed in: not stored", acct.m.size, 0);
  const broken = { getItem: () => { throw new Error("off"); }, setItem: () => { throw new Error("off"); } };
  check("storage off", Up.initialAnalyseOnly(null, broken), false);
  Up.remember(true, false, broken);
}

// account_fetch_failure_means_analyse_only (review H2): only a clean "not signed in" reads
// this browser's choice; an error, a bad answer or no answer starts at "Analyse only".
{
  const st = store();
  check("on", Up.fromAccount({ status: 200, body: { save_replays: true } }, st), { account: { save_replays: true }, analyseOnly: false });
  check("off", Up.fromAccount({ status: 200, body: { save_replays: false } }, st).analyseOnly, true);
  check("signed out", Up.fromAccount({ status: 401, body: null }, st), { account: null, analyseOnly: false });
  check("no sign-in here", Up.fromAccount({ status: 404, body: null }, st).analyseOnly, false);
  st.setItem(Up.KEY, "1");
  check("signed out, kept choice", Up.fromAccount({ status: 401, body: null }, st).analyseOnly, true);
  const fresh = store();
  for (const res of [null, { status: 500, body: null }, { status: 503, body: null }, { status: 403, body: null }, { status: 200, body: {} }, { status: 200, body: null }]) {
    check("failure " + JSON.stringify(res), Up.fromAccount(res, fresh), { account: null, analyseOnly: true });
  }
}

console.log("moonwalk upload js ok");
