// Node check of the stats engine's page glue (assets/pages/engine.js) on the committed wasm:
// Engine.call, the worker pool, Blob (File) args, closing a pool, and what happens when a
// worker dies, a job throws or a job times out. Run by tests/engine_js.rs (`node tests/engine_js.mjs <server crate dir>`).
// Browser Workers are stood in for by worker_threads; blob: URLs by an in-memory map.
import { readFileSync } from "node:fs";
import { Worker as ThreadWorker } from "node:worker_threads";
import { Blob as NodeBlob } from "node:buffer";
import assert from "node:assert/strict";

const dir = process.argv[2];
const wasmBytes = readFileSync(dir + "/assets/stats_engine/stats_engine.wasm");
const danger = new Uint8Array(readFileSync(dir + "/../stats_engine/tests/fixtures/synthetic_danger.bin"));

// ---- browser stand-ins ---------------------------------------------------------------------
globalThis.fetch = async (url) => {
  if (url === "/assets/stats_engine.wasm") {
    return new Response(wasmBytes, { headers: { "content-type": "application/wasm" } });
  }
  return new Response("", { status: 404 });
};
const sources = new Map();
class FakeBlob {
  constructor(parts) { this.text = parts.join(""); }
}
globalThis.Blob = FakeBlob;
URL.createObjectURL = (b) => {
  const url = "blob:test/" + sources.size;
  sources.set(url, b.text);
  return url;
};
URL.revokeObjectURL = () => {};
const PRELUDE = `const { parentPort } = require("node:worker_threads");
globalThis.onmessage = null;
globalThis.postMessage = (m, moved) => parentPort.postMessage(m, moved);
parentPort.on("message", (data) => globalThis.onmessage && globalThis.onmessage({ data }));
`;
const live = [];
class FakeWorker {
  constructor(url) {
    this.onmessage = null;
    this.onerror = null;
    this.ended = false;
    this.t = new ThreadWorker(PRELUDE + sources.get(url), { eval: true });
    this.t.on("message", (data) => this.onmessage && this.onmessage({ data }));
    this.t.on("error", (e) => { if (process.env.EDEBUG) console.error("worker error", e); if (!this.ended && this.onerror) this.onerror({ message: String(e) }); });
    // A worker that stops without terminate() died: browsers fire `error`.
    this.t.on("exit", () => !this.ended && this.onerror && this.onerror({ message: "exited" }));
    live.push(this);
  }
  postMessage(m, moved) { this.t.postMessage(m, moved); }
  terminate() { this.ended = true; this.t.terminate(); }
  // Test only: the thread dies as an out-of-memory trap would kill it.
  kill() { this.t.terminate(); }
}
globalThis.Worker = FakeWorker;

const Engine = new Function(readFileSync(dir + "/assets/pages/engine.js", "utf8") + "\nreturn Engine;")();

// ---- a synthetic frames blob (SMFR), no real data -------------------------------------------
function blob(n) {
  const player = 60;
  const b = new Uint8Array(10 + n * (4 + 2 * player));
  const v = new DataView(b.buffer);
  b.set([0x53, 0x4d, 0x46, 0x52]);
  v.setUint32(4, n, true);
  v.setUint16(8, 31, true);
  for (let k = 0; k < n; k++) {
    const at = 10 + k * (4 + 2 * player);
    v.setInt32(at, k - 123, true);
    for (const [side, port] of [[0, 1], [1, 2]]) {
      const p = at + 4 + side * player;
      b[p] = port;
      b[p + 1] = side ? 18 : 1;
      v.setUint16(p + 2, 0x0e, true);
      v.setFloat32(p + 4, side ? 30 : -30, true);
      b[p + 32] = 4; // stocks
    }
  }
  return b;
}

const big = blob(20000);
const job = { fn: "sm_analyse_blob", args: [big] };
const init = [["sm_set_model", "danger", danger]];
// `p`, or a "hung" error after 20 s.
function within(p, what) {
  let timer;
  const hung = new Promise((_, reject) => {
    timer = setTimeout(() => reject(new Error("hung: " + what)), 20000);
  });
  return Promise.race([p, hung]).finally(() => clearTimeout(timer));
}

async function main() {
  // Engine.call on the main thread.
  const { wasm } = await Engine.load();
  assert.equal(Engine.call(wasm, "sm_set_model", ["danger", danger], "int"), 1);
  const g = JSON.parse(Engine.call(wasm, "sm_analyse_blob", blob(300)));
  assert.equal(g.lower_port, 1);
  assert.equal(g.danger[0].length, 19);
  assert.ok(JSON.parse(Engine.call(wasm, "sm_analyse_blob", new Uint8Array([1, 2]))).error);

  // A worker killed mid-job: that job rejects, the worker is replaced, later jobs run.
  const p = await Engine.pool(1, init);
  assert.equal(p.workers.length, 1);
  const first = p.workers[0];
  const pending = Engine.submit(p, job);
  first.wk.kill();
  await assert.rejects(within(pending, "killed job"), /worker died/);
  const after = JSON.parse(await within(Engine.submit(p, job), "job after replacement"));
  assert.equal(after.lower_port, 1);
  assert.equal(p.workers.length, 1);
  assert.notEqual(p.workers[0], first);

  // run() settles even when a worker dies under one of its jobs.
  const seen = [];
  const running = Engine.run(p, [job, job, job], (i, r, e) => seen.push([i, !!r, !!e]));
  p.workers[0].wk.kill();
  const out = await within(running, "run with a dead worker");
  assert.equal(out.length, 3);
  assert.equal(out.filter((o) => !o.ok).length, 1);
  assert.ok(out[0].error instanceof Error);
  assert.equal(seen.length, 3);

  // A job that throws (no such export) rejects; the next job runs.
  await assert.rejects(within(Engine.submit(p, { fn: "sm_nope", args: [] }), "throwing job"));
  assert.ok(JSON.parse(await within(Engine.submit(p, job), "job after a throw")).danger);

  // A Blob (a page's File) is read where the job runs: in a worker, and on the main thread.
  const file = new NodeBlob([blob(300)]);
  assert.equal(JSON.parse(await within(Engine.submit(p, { fn: "sm_analyse_blob", args: [file] }), "blob job")).lower_port, 1);

  // Moonwalk's exports are in the same wasm.
  assert.equal(Engine.call(wasm, "mw_game_count", [], "int"), 0);
  assert.deepEqual(JSON.parse(Engine.call(wasm, "mw_frame_targets", [""])), []);

  // A closed pool stops its workers; its running and later jobs reject.
  const closing = await Engine.pool(1, init);
  const inFlight = Engine.submit(closing, job);
  Engine.close(closing);
  await assert.rejects(within(inFlight, "job on a closed pool"), /closed/);
  await assert.rejects(within(Engine.submit(closing, job), "job after close"), /closed/);
  assert.equal(closing.workers.length, 0);

  // The per-job timeout is the backstop for a worker that hangs.
  const slow = await Engine.pool(1, init, { jobTimeoutMs: 1 });
  await assert.rejects(within(Engine.submit(slow, job), "timed-out job"), /timeout/);

  // No Worker at all: the main thread runs the jobs.
  const saved = globalThis.Worker;
  delete globalThis.Worker;
  const bare = await Engine.pool(2, init);
  assert.equal(bare.workers.length, 0);
  const res = await within(Engine.run(bare, [job, { fn: "sm_analyse_blob", args: [file] }], null), "main-thread run");
  assert.ok(res[0].ok && JSON.parse(res[0].result).danger);
  assert.ok(res[1].ok && JSON.parse(res[1].result).lower_port === 1);
  // With noMain, a pool without workers never runs a job on the main thread: it rejects.
  const strict = await Engine.pool(2, init, { noMain: true });
  assert.equal(strict.workers.length, 0);
  await assert.rejects(within(Engine.submit(strict, job), "noMain job"), /no workers/);
  globalThis.Worker = saved;

  for (const w of live) w.terminate();
  console.log("engine.js ok");
  // Replacements still starting up hold their ready timers; nothing is left to check.
  process.exit(0);
}

main().catch((e) => {
  console.error(e);
  for (const w of live) w.terminate();
  process.exit(1);
});
