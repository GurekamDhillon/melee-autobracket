// The stats engine's page glue (crates/stats_engine, built to /assets/stats_engine.wasm), shared
// by the pages that run models in the browser. Pages keep only their own rendering.
//
//   Engine.load()             -> Promise<{wasm, module}>: the exports and the compiled module, fetched once
//   Engine.pool(n, init)      -> Promise<pool>: up to n workers (at most hardwareConcurrency - 1),
//                                each with its own instance; init is a list of calls run first in
//                                every instance, e.g. [["sm_set_model", "danger", bytes]]
//   Engine.run(pool, jobs, onResult) -> Promise: jobs [{fn, args, out}] through the workers, one
//                                job per worker at a time; onResult(index, result). Without
//                                workers they run on the main thread.
//   Engine.models()           -> Promise<{kind: bytes}>: the servable model files
//   Engine.call(wasm, fn, args, out) -> string (out "text", the default) | Uint8Array ("bytes")
//                                | number ("int"): args are Uint8Arrays and strings (each passed
//                                as ptr, len) and numbers; a "text" or "bytes" result is the
//                                returned pointer read for <prefix>_result_len() bytes.
const Engine = (() => {
  "use strict";

  // Calls export `fn` of `w`. Also the workers' copy (by its source text), so it uses nothing
  // from outside itself.
  function invoke(w, fn, args, out) {
    const pre = fn.slice(0, fn.indexOf("_") + 1);
    const list = args === undefined ? [] : Array.isArray(args) ? args : [args];
    const flat = [];
    const held = [];
    try {
      for (let a of list) {
        if (typeof a === "number") {
          flat.push(a);
          continue;
        }
        if (typeof a === "string") a = new TextEncoder().encode(a);
        else if (a instanceof ArrayBuffer) a = new Uint8Array(a);
        const n = a.byteLength;
        const p = w[pre + "alloc"](n) >>> 0;
        held.push([p, n]);
        new Uint8Array(w.memory.buffer, p, n).set(a);
        flat.push(p, n);
      }
      const r = w[fn](...flat);
      if (out === "int") return r;
      const len = w[pre + "result_len"]() >>> 0;
      const bytes = new Uint8Array(w.memory.buffer, r >>> 0, len).slice();
      return out === "bytes" ? bytes : new TextDecoder().decode(bytes);
    } finally {
      for (const [p, n] of held) w[pre + "free"](p, n);
    }
  }

  let loading = null;
  function load() {
    if (!loading) {
      loading = (async () => {
        const res = await fetch("/assets/stats_engine.wasm");
        if (!res.ok) throw new Error("wasm " + res.status);
        let m;
        try {
          m = await WebAssembly.instantiateStreaming(res.clone(), {});
        } catch (_) {
          m = await WebAssembly.instantiate(await res.arrayBuffer(), {});
        }
        return { wasm: m.instance.exports, module: m.module };
      })();
      loading.catch(() => { loading = null; });
    }
    return loading;
  }

  // The worker: its own instance; runs the init calls, then each job it is sent.
  const WORKER_SOURCE = `"use strict";
const invoke = ${invoke.toString()};
let w = null;
onmessage = async (e) => {
  const m = e.data;
  if (m.type === "init") {
    w = (await WebAssembly.instantiate(m.module, {})).exports;
    for (const [fn, ...args] of m.init || []) invoke(w, fn, args, "int");
    postMessage({ type: "ready" });
    return;
  }
  let result = null;
  try {
    result = invoke(w, m.job.fn, m.job.args, m.job.out);
  } catch (_) { result = null; }
  const moved = result instanceof Uint8Array ? [result.buffer] : [];
  postMessage({ type: "job", index: m.index, result }, moved);
};`;

  // A pool of up to n ready workers; with none (no Worker here, or none got ready within
  // 10 s) jobs run on the main thread's instance.
  async function pool(n, init) {
    const { wasm, module } = await load();
    for (const [fn, ...args] of init || []) invoke(wasm, fn, args, "int");
    const p = { wasm, workers: [] };
    if (typeof Worker === "undefined") return p;
    let url;
    try {
      url = URL.createObjectURL(new Blob([WORKER_SOURCE], { type: "text/javascript" }));
    } catch (_) {
      return p;
    }
    const k = Math.max(1, Math.min(n || 1, (navigator.hardwareConcurrency || 2) - 1));
    const made = await Promise.all(Array.from({ length: k }, () => new Promise((resolve) => {
      let wk;
      try {
        wk = new Worker(url);
      } catch (_) {
        resolve(null);
        return;
      }
      const timer = setTimeout(() => { wk.terminate(); resolve(null); }, 10000);
      wk.onerror = () => {
        clearTimeout(timer);
        resolve(null);
      };
      wk.onmessage = (e) => {
        if (e.data && e.data.type === "ready") {
          clearTimeout(timer);
          resolve(wk);
        }
      };
      wk.postMessage({ type: "init", module, init: init || [] });
    })));
    URL.revokeObjectURL(url);
    p.workers = made.filter(Boolean);
    return p;
  }

  // Jobs through the pool's workers, one job per worker at a time (or on the main thread).
  function run(p, jobs, onResult) {
    if (!p.workers.length) {
      jobs.forEach((j, i) => {
        let r = null;
        try { r = invoke(p.wasm, j.fn, j.args, j.out); } catch (_) { r = null; }
        onResult(i, r);
      });
      return Promise.resolve();
    }
    let next = 0;
    let left = jobs.length;
    if (!left) return Promise.resolve();
    return new Promise((resolve) => {
      const feed = (wk) => {
        if (next >= jobs.length) return;
        const i = next++;
        wk.postMessage({ type: "job", index: i, job: jobs[i] });
      };
      for (const wk of p.workers) {
        wk.onerror = null;
        wk.onmessage = (e) => {
          const m = e.data;
          if (!m || m.type !== "job") return;
          onResult(m.index, m.result);
          left -= 1;
          if (left === 0) resolve();
          else feed(wk);
        };
        feed(wk);
      }
    });
  }

  // The model files the server may serve: {danger, punish, habits} -> bytes, for those it has.
  const MODEL_FILES = { danger: "danger.bin", punish: "punish.bin", habits: "habits_pop.json" };
  async function models() {
    const got = {};
    let ids;
    try {
      const res = await fetch("/ladder/api/models");
      if (!res.ok) return got;
      ids = await res.json();
    } catch (_) {
      return got;
    }
    await Promise.all(Object.keys(MODEL_FILES).map(async (kind) => {
      const id = ids && ids[kind];
      if (!id) return;
      try {
        const res = await fetch("/models/" + MODEL_FILES[kind] + "?v=" + encodeURIComponent(id));
        if (res.ok) got[kind] = new Uint8Array(await res.arrayBuffer());
      } catch (_) { /* that model stays off */ }
    }));
    return got;
  }

  return { load, pool, run, models, call: invoke };
})();
