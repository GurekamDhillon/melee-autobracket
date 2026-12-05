// The stats engine's page glue (crates/stats_engine, built to /assets/stats_engine.wasm), shared
// by the pages that run models in the browser. Pages keep only their own rendering.
//
//   Engine.load()             -> Promise<{wasm, module}>: the exports and the compiled module, fetched once
//                                (a single-file page carries it as base64 in #engine-wasm instead)
//   Engine.pool(n, init, opts) -> Promise<pool>: up to n workers (at most hardwareConcurrency - 1),
//                                each with its own instance; init is a list of calls run first in
//                                every instance, e.g. [["sm_set_model", "danger", bytes]];
//                                opts.jobTimeoutMs (default 60 s) bounds one job; with opts.noMain
//                                a pool without workers rejects jobs ("no workers") instead of
//                                running them on the main thread
//   Engine.submit(pool, job)  -> Promise<result>: one job {fn, args, out}, queued for the next free
//                                worker. It rejects when the job throws, its worker dies or the
//                                job times out; that worker is then replaced. Without workers it
//                                runs on the main thread. A Blob (File) arg is read where the job
//                                runs, so a worker reads it off the main thread.
//   Engine.close(pool)        -> its workers stopped; its queued and running jobs reject. A pool
//                                is closable once Engine.pool has resolved; a page that may drop
//                                one sooner closes it when it arrives (moonwalk.js: runGen).
//   Engine.run(pool, jobs, onResult) -> Promise<[{ok, result|error}]>: every job through submit;
//                                onResult(index, result, error) as each settles. It never rejects
//                                and settles once every job has. Calls may overlap on one pool.
//   Engine.models(ids?)       -> Promise<{kind: bytes}>: the servable model files (of `ids`,
//                                {kind: id|null}, when the page has them)
//   Engine.call(wasm, fn, args, out) -> string (out "text", the default) | Uint8Array ("bytes")
//                                | number ("int"): args are Uint8Arrays and strings (each passed
//                                as ptr, len) and numbers; a "text" or "bytes" result is the
//                                returned pointer read for <prefix>_result_len() bytes.
const Engine = (() => {
  "use strict";

  // The wasm's address. The server pins its current version here (`?v=` its hash) when it
  // assembles an engine page, so a page never runs with an older cached wasm.
  const WASM_URL = "/assets/stats_engine.wasm";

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

  // Blob (File) args read into bytes, for invoke. Also the workers' copy (by its source text).
  async function read(args) {
    const list = args === undefined ? [] : Array.isArray(args) ? args : [args];
    return Promise.all(list.map((a) => (a && typeof a.arrayBuffer === "function" ? a.arrayBuffer() : a)));
  }

  function embedded() {
    const holder = typeof document === "undefined" ? null : document.getElementById("engine-wasm");
    if (!holder) return null;
    const bin = atob(holder.textContent.trim());
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
    return bytes;
  }

  let loading = null;
  function load() {
    if (!loading) {
      loading = (async () => {
        // A single-file page (no server; browsers do not fetch wasm from file://).
        const bytes = embedded();
        if (bytes) {
          const module = await WebAssembly.compile(bytes);
          return { wasm: (await WebAssembly.instantiate(module, {})).exports, module };
        }
        const res = await fetch(WASM_URL);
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

  // The worker: its own instance; runs the init calls, then each job it is sent. A job that
  // throws answers with its error.
  function workerMain(invoke, read) {
    let w = null;
    onmessage = async (e) => {
      const m = e.data;
      if (m.type === "init") {
        w = (await WebAssembly.instantiate(m.module, {})).exports;
        for (const [fn, ...args] of m.init || []) invoke(w, fn, args, "int");
        postMessage({ type: "ready" });
        return;
      }
      let result;
      try {
        result = invoke(w, m.job.fn, await read(m.job.args), m.job.out);
      } catch (err) {
        postMessage({ type: "job", error: String(err && err.message || err) });
        return;
      }
      const moved = result instanceof Uint8Array ? [result.buffer] : [];
      postMessage({ type: "job", result }, moved);
    };
  }
  // Built from function sources (as Moonwalk does), so no page string holds the worker's code.
  const WORKER_SOURCE = "\"use strict\";(" + workerMain.toString() + ")(" + invoke.toString() + ", " +
    read.toString() + ");";

  const READY_MS = 10000;

  // One ready worker in a slot {wk, task, timer, dead}, or null (none within READY_MS).
  function spawn(p) {
    return new Promise((resolve) => {
      let wk;
      try {
        wk = new Worker(p.src);
      } catch (_) {
        resolve(null);
        return;
      }
      const s = { wk, task: null, timer: 0, dead: false };
      const timer = setTimeout(() => {
        try { wk.terminate(); } catch (_) { /* gone */ }
        resolve(null);
      }, READY_MS);
      wk.onerror = () => {
        clearTimeout(timer);
        try { wk.terminate(); } catch (_) { /* gone */ }
        resolve(null);
      };
      wk.onmessage = (e) => {
        if (!e.data || e.data.type !== "ready") return;
        clearTimeout(timer);
        wk.onmessage = (ev) => done(p, s, ev.data);
        wk.onerror = (ev) => {
          if (ev && ev.preventDefault) ev.preventDefault();
          fail(p, s, new Error("worker died" + (ev && ev.message ? ": " + ev.message : "")));
        };
        wk.onmessageerror = () => fail(p, s, new Error("worker messageerror"));
        resolve(s);
      };
      wk.postMessage({ type: "init", module: p.module, init: p.init });
    });
  }

  // A pool of up to n ready workers; with none (no Worker here, or none got ready within
  // READY_MS) jobs run on the main thread's instance.
  async function pool(n, init, opts) {
    const { wasm, module } = await load();
    init = init || [];
    for (const [fn, ...args] of init) invoke(wasm, fn, args, "int");
    const p = {
      wasm, module, init, workers: [], queue: [], spawning: 0, src: null,
      jobMs: (opts && opts.jobTimeoutMs) || 60000,
      noMain: !!(opts && opts.noMain),
    };
    if (typeof Worker === "undefined") return p;
    try {
      // Kept for the life of the pool: a dead worker's replacement is made from it.
      p.src = URL.createObjectURL(new Blob([WORKER_SOURCE], { type: "text/javascript" }));
    } catch (_) {
      return p;
    }
    const k = Math.max(1, Math.min(n || 1, (navigator.hardwareConcurrency || 2) - 1));
    p.workers = (await Promise.all(Array.from({ length: k }, () => spawn(p)))).filter(Boolean);
    return p;
  }

  async function onMain(p, job) {
    return invoke(p.wasm, job.fn, await read(job.args), job.out);
  }

  function submit(p, job) {
    if (p.closed) return Promise.reject(new Error("pool closed"));
    if (!p.workers.length && !p.spawning) {
      return p.noMain ? Promise.reject(new Error("no workers")) : onMain(p, job);
    }
    return new Promise((resolve, reject) => {
      p.queue.push({ job, resolve, reject });
      pump(p);
    });
  }

  // Hands queued jobs to free workers, each under the job timeout.
  function pump(p) {
    for (const s of p.workers) {
      if (s.task || s.dead || !p.queue.length) continue;
      const t = p.queue.shift();
      s.task = t;
      s.timer = setTimeout(() => fail(p, s, new Error("job timeout")), p.jobMs);
      s.wk.postMessage({ type: "job", job: t.job });
    }
  }

  function done(p, s, m) {
    if (s.dead || !m || m.type !== "job" || !s.task) return;
    const t = s.task;
    s.task = null;
    clearTimeout(s.timer);
    if (m.error !== undefined) {
      t.reject(new Error(m.error));
      replace(p, s); // a trap may have left the instance broken
    } else {
      t.resolve(m.result);
      pump(p);
    }
  }

  // The slot's job (if any) fails with `err`; the worker is replaced.
  function fail(p, s, err) {
    if (s.dead) return;
    const t = s.task;
    s.task = null;
    clearTimeout(s.timer);
    if (t) t.reject(err);
    replace(p, s);
  }

  function replace(p, s) {
    s.dead = true;
    try { s.wk.terminate(); } catch (_) { /* gone */ }
    p.workers = p.workers.filter((x) => x !== s);
    if (p.closed) return;
    p.spawning += 1;
    spawn(p).then((fresh) => {
      p.spawning -= 1;
      if (p.closed) {
        if (fresh) {
          try { fresh.wk.terminate(); } catch (_) { /* gone */ }
        }
        return;
      }
      if (fresh) p.workers.push(fresh);
      if (!p.workers.length && !p.spawning) {
        // No worker could be made: the rest run on the main thread.
        for (const t of p.queue.splice(0)) {
          if (p.noMain) t.reject(new Error("no workers"));
          else onMain(p, t.job).then(t.resolve, t.reject);
        }
        return;
      }
      pump(p);
    });
  }

  // Stops the pool: its workers end, its jobs reject, and nothing new starts.
  function close(p) {
    if (!p || p.closed) return;
    p.closed = true;
    for (const s of p.workers.slice()) fail(p, s, new Error("pool closed"));
    for (const t of p.queue.splice(0)) t.reject(new Error("pool closed"));
    if (p.src) {
      try { URL.revokeObjectURL(p.src); } catch (_) { /* gone */ }
    }
  }

  // Every job through submit; settles (never rejects) once all have.
  function run(p, jobs, onResult) {
    return Promise.all(jobs.map((j, i) => submit(p, j).then(
      (result) => {
        if (onResult) onResult(i, result, null);
        return { ok: true, result };
      },
      (error) => {
        if (onResult) onResult(i, null, error);
        return { ok: false, error };
      },
    )));
  }

  // The model files the server may serve: {danger, punish, habits} -> bytes, for those it has.
  // `known` is the ids a page already has ({kind: id|null}, as the recap API's `models`);
  // without it they are asked of /ladder/api/models.
  const MODEL_FILES = { danger: "danger.bin", punish: "punish.bin", habits: "habits_pop.json" };
  async function models(known) {
    const got = {};
    let ids = known;
    if (!ids) {
      try {
        const res = await fetch("/ladder/api/models");
        if (!res.ok) return got;
        ids = await res.json();
      } catch (_) {
        return got;
      }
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

  return { load, pool, submit, run, close, models, call: invoke };
})();
