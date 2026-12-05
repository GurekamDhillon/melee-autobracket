// Moonwalk: /moonwalk. A player's year from their own replay folder, read in this browser.
//
// Privacy: the only request this script makes is for the parser itself (/assets/moonwalk.wasm).
// Replays, codes and names stay in this tab: they are read with File.slice, parsed in wasm,
// and drawn. The server's test (`moonwalk_page_sends_nothing`) holds this file to that.
//
// Two passes: the fast pass reads each file's start and end (the year's counts); the frame
// pass then reads the player's games whole (stock times and, when the file carries win%
// weights, each game's win% line and the year's moments).
(function () {
  const { el } = AB;
  const $ = (id) => document.getElementById(id);

  // How much of each file the fast pass reads: Game Start sits in the first bytes; the last
  // frames, Game End and the metadata in the last. A file the wasm doubts is read whole.
  const HEAD = 64 * 1024;
  const TAIL = 128 * 1024;
  const READERS = 6;
  // The frame pass reads whole files in workers (each its own parser and model), so the page
  // stays live; without workers it falls back to this thread, a few files at a time.
  const FRAME_READERS = 3;
  const MAX_WORKERS = 4;
  const ADDED = 0, NEED_WHOLE = 1;
  const EMPTY = new Uint8Array(0);

  // Melee external character ids.
  const CHARACTERS = [
    "Captain Falcon", "Donkey Kong", "Fox", "Mr. Game & Watch", "Kirby", "Bowser", "Link",
    "Luigi", "Mario", "Marth", "Mewtwo", "Ness", "Peach", "Pikachu", "Ice Climbers",
    "Jigglypuff", "Samus", "Yoshi", "Zelda", "Sheik", "Falco", "Young Link", "Dr. Mario", "Roy",
    "Pichu", "Ganondorf",
  ];
  // Melee external stage ids.
  const STAGES = {
    2: "Fountain of Dreams", 3: "Pokémon Stadium", 4: "Princess Peach's Castle",
    5: "Kongo Jungle", 6: "Brinstar", 7: "Corneria", 8: "Yoshi's Story", 9: "Onett",
    10: "Mute City", 11: "Rainbow Cruise", 12: "Jungle Japes", 13: "Great Bay",
    14: "Hyrule Temple", 15: "Brinstar Depths", 16: "Yoshi's Island", 17: "Green Greens",
    18: "Fourside", 19: "Mushroom Kingdom I", 20: "Mushroom Kingdom II", 22: "Venom",
    23: "Poké Floats", 24: "Big Blue", 25: "Icicle Mountain", 27: "Flat Zone",
    28: "Dream Land N64", 29: "Yoshi's Island N64", 30: "Kongo Jungle N64", 31: "Battlefield",
    32: "Final Destination",
  };
  const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

  // Optional art, only in a single-file build made with `--art`: keyed `<internal id>/<costume>`,
  // a portrait ("css") and a stock icon ("stock") as data: URLs. Without it the page uses names
  // alone.
  const ART = (() => {
    const holder = $("mw-art");
    if (!holder) return null;
    try {
      return JSON.parse(holder.textContent);
    } catch (_) {
      return null;
    }
  })();
  // External character id (Game Start) to the internal id the art is keyed by.
  const INTERNAL = [2, 3, 1, 24, 4, 5, 6, 17, 0, 18, 16, 8, 9, 12, 10, 15, 13, 14, 19, 7, 22, 20, 21, 26, 23, 25];
  // The costume played, else the default costume.
  function art(id, kind, costume) {
    if (!ART) return null;
    const a = ART[INTERNAL[id] + "/" + (costume || 0)] || ART[INTERNAL[id] + "/0"];
    const url = a && a[kind];
    if (typeof url !== "string" || !/^data:image\/(png|webp);base64,/.test(url)) return null;
    const img = el("img", "mw-" + kind);
    img.alt = "";
    img.src = url;
    return img;
  }

  const charName = (id) => CHARACTERS[id] || "Character " + id;
  const stageName = (id) => STAGES[id] || "Stage " + id;
  const num = (n) => Number(n).toLocaleString("en-US");
  const decided = (r) => r.wins + r.losses;
  const rate = (r) => (decided(r) ? Math.round((100 * r.wins) / decided(r)) + "%" : "–");
  const hours = (s) => (s < 36000 ? (s / 3600).toFixed(1) : num(Math.round(s / 3600)));
  const clock = (s) => Math.floor(s / 60) + ":" + String(s % 60).padStart(2, "0");
  const day = (at) => (at ? at.slice(0, 10) : "–");
  const monthLabel = (m) => MONTHS[Number(m.slice(5, 7)) - 1] + " " + m.slice(0, 4);
  const result = (won) => (won === true ? "W" : won === false ? "L" : "–");
  // A win%: whole percents, but one decimal near the ends so 99.8% never reads as 100%.
  const pctOf = (p) => {
    const v = p * 100;
    if (v >= 1 && v <= 99) return Math.round(v) + "%";
    const r = v > 0 && v < 100 ? Math.min(99.9, Math.max(0.1, Math.round(v * 10) / 10)) : v;
    return r.toFixed(1).replace(/\.0$/, "") + "%";
  };
  // A game clock from a frame (frame 0 is the first frame of play).
  const frameClock = (f) => clock(Math.floor(Math.max(0, f) / 60));
  const stockClock = (frames) => (frames === null || frames === undefined ? "–" : clock(Math.round(frames / 60)));
  // The frame pass's numbers (stocks; `win` when the file carries the win% weights).
  const playOf = () => (view.data && view.data.play) || null;
  const winOf = () => { const p = playOf(); return (p && p.win) || null; };
  const stocksOf = () => { const p = playOf(); return p && p.games ? p : null; };

  // ---- the parser ---------------------------------------------------------------------------

  let wasm = null;
  let wasmModule = null; // compiled once; the frame pass's workers instantiate it
  async function loadWasm() {
    if (wasm) return wasm;
    // The single-file build (tools/moonwalk_standalone.py) carries the parser as base64 and
    // makes no request at all.
    const embedded = $("mw-wasm");
    if (embedded) {
      wasmModule = await WebAssembly.compile(base64Bytes(embedded));
      wasm = (await WebAssembly.instantiate(wasmModule, {})).exports;
      setModel();
      return wasm;
    }
    // The one request: the parser. Nothing is sent with it.
    const res = await fetch("/assets/moonwalk.wasm");
    if (!res.ok) throw new Error("wasm " + res.status);
    let module;
    try {
      module = await WebAssembly.instantiateStreaming(res.clone(), {});
    } catch (_) {
      module = await WebAssembly.instantiate(await res.arrayBuffer(), {});
    }
    wasm = module.instance.exports;
    wasmModule = module.module;
    setModel();
    return wasm;
  }

  function base64Bytes(holder) {
    const bin = atob(holder.textContent.trim());
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
    return bytes;
  }

  // Win% weights, only in a single-file build made with `--model`. Without them there is no
  // win% on the page.
  let modelOn = false;
  let modelBytes = null;
  function setModel() {
    const holder = $("mw-model");
    if (!holder || !wasm.mw_set_model) return;
    try {
      modelBytes = base64Bytes(holder);
      const [p, n] = put(modelBytes);
      modelOn = wasm.mw_set_model(p, n) === 1;
      wasm.mw_free(p, n);
    } catch (_) {
      modelOn = false;
    }
    if (!modelOn) modelBytes = null;
  }

  function put(bytes) {
    const n = bytes.byteLength;
    const p = wasm.mw_alloc(n) >>> 0;
    new Uint8Array(wasm.memory.buffer, p, n).set(bytes);
    return [p, n];
  }

  // The file behind each game the parser holds, by its index, for the frame pass.
  const files = [];

  function addGame(head, tail, size, file) {
    const [hp, hl] = put(head);
    const [tp, tl] = put(tail);
    const status = wasm.mw_add_game(hp, hl, tp, tl, size);
    wasm.mw_free(hp, hl);
    wasm.mw_free(tp, tl);
    if (status === ADDED && wasm.mw_game_count) files[wasm.mw_game_count() - 1] = file;
    return status;
  }

  function summary(code, year) {
    const [cp, cl] = put(new TextEncoder().encode(code));
    const p = wasm.mw_summary(cp, cl, year) >>> 0;
    wasm.mw_free(cp, cl);
    const n = wasm.mw_result_len() >>> 0;
    return JSON.parse(new TextDecoder().decode(new Uint8Array(wasm.memory.buffer, p, n)));
  }

  // The games of `code` the frame pass has yet to read.
  function frameTargets(code) {
    const [cp, cl] = put(new TextEncoder().encode(code));
    const p = wasm.mw_frame_targets(cp, cl) >>> 0;
    wasm.mw_free(cp, cl);
    const n = wasm.mw_result_len() >>> 0;
    return JSON.parse(new TextDecoder().decode(new Uint8Array(wasm.memory.buffer, p, n)));
  }

  function addFrames(i, bytes) {
    const [p, n] = put(bytes);
    const status = wasm.mw_add_frames(i, p, n);
    wasm.mw_free(p, n);
    return status;
  }

  // A worker's answer for game `i`: its frames as bytes (empty: unreadable).
  function putFrames(i, bytes) {
    const [p, n] = put(bytes || EMPTY);
    wasm.mw_put_frames(i, p, n);
    wasm.mw_free(p, n);
  }

  // The worker: its own parser instance (and model). For each game it is sent, it reads the
  // file whole and answers with the frames as bytes. It reads files and nothing else.
  const WORKER_SOURCE = `"use strict";
let w = null;
function put(bytes) {
  const n = bytes.byteLength;
  const p = w.mw_alloc(n) >>> 0;
  new Uint8Array(w.memory.buffer, p, n).set(bytes);
  return [p, n];
}
onmessage = async (e) => {
  const m = e.data;
  if (m.type === "init") {
    w = (await WebAssembly.instantiate(m.module, {})).exports;
    if (m.model) {
      const [p, n] = put(m.model);
      w.mw_set_model(p, n);
      w.mw_free(p, n);
    }
    postMessage({ type: "ready" });
    return;
  }
  let out = null;
  try {
    const [p, n] = put(new Uint8Array(await m.file.arrayBuffer()));
    const r = w.mw_analyse(p, n) >>> 0;
    w.mw_free(p, n);
    const len = w.mw_result_len() >>> 0;
    if (len) out = new Uint8Array(w.memory.buffer, r, len).slice();
  } catch (_) { out = null; }
  postMessage({ type: "game", index: m.index, bytes: out }, out ? [out.buffer] : []);
};`;

  // Every worker made (so a new run can stop them all), the ready ones, and their script's URL.
  const live = new Set();
  let pool = null;
  let workerUrl = null;

  function stopWorker(wk) {
    wk.onmessage = wk.onerror = wk.onmessageerror = null;
    try {
      wk.terminate();
    } catch (_) { /* already gone */ }
    live.delete(wk);
    if (pool) pool = pool.filter((x) => x !== wk);
  }

  // One ready worker, or null: no workers here, or it failed or took over 10 s to start (then
  // it is stopped).
  function startWorker() {
    return new Promise((resolve) => {
      let wk;
      try {
        if (!workerUrl) workerUrl = URL.createObjectURL(new Blob([WORKER_SOURCE], { type: "text/javascript" }));
        wk = new Worker(workerUrl);
      } catch (_) {
        resolve(null);
        return;
      }
      live.add(wk);
      const fail = () => {
        clearTimeout(timer);
        stopWorker(wk);
        resolve(null);
      };
      const timer = setTimeout(fail, 10000);
      wk.onerror = fail;
      wk.onmessageerror = fail;
      wk.onmessage = (e) => {
        if (e.data && e.data.type === "ready") {
          clearTimeout(timer);
          resolve(wk);
        }
      };
      wk.postMessage({ type: "init", module: wasmModule, model: modelBytes });
    });
  }

  // Up to MAX_WORKERS ready workers (none when workers are not available here).
  async function workers() {
    if (pool && pool.length) return pool;
    if (typeof Worker === "undefined" || !wasmModule || !wasm.mw_put_frames) return [];
    const n = Math.max(1, Math.min(MAX_WORKERS, (navigator.hardwareConcurrency || 2) - 1));
    const made = (await Promise.all(Array.from({ length: n }, startWorker))).filter(Boolean);
    pool = (pool || []).concat(made);
    return pool;
  }

  // A worker that has not answered a game in this long is taken for dead.
  const GAME_TIMEOUT = 120000;

  // Games `list` through the workers, one game per worker at a time. A worker that errors,
  // cannot pass a message or goes silent is stopped, its game counts as unreadable, and a new
  // worker takes over the queue (this thread, if none will start). Always settles; a new run
  // (`run.dead`) settles it at once.
  function viaWorkers(ws, list, step, run) {
    let next = 0;
    let left = list.length;
    return new Promise((resolve) => {
      run.cancel = resolve;
      const settle = (ok) => {
        if (run.dead) return;
        if (!ok) frameFailed += 1;
        step();
        left -= 1;
        if (left === 0) resolve();
      };
      const onThisThread = async () => {
        while (next < list.length && !run.dead) {
          const i = list[next++];
          let ok = false;
          try {
            const bytes = new Uint8Array(await files[i].arrayBuffer());
            if (!run.dead) ok = addFrames(i, bytes) === ADDED;
          } catch (_) { /* unreadable */ }
          settle(ok);
        }
      };
      const attach = (wk) => {
        let current = null;
        let timer = null;
        const died = async () => {
          clearTimeout(timer);
          const i = current;
          current = null;
          stopWorker(wk);
          if (i !== null) settle(false);
          if (run.dead || next >= list.length) return;
          const fresh = await startWorker();
          if (run.dead) {
            if (fresh) stopWorker(fresh);
          } else if (fresh) {
            pool = (pool || []).concat([fresh]);
            attach(fresh);
          } else if (!pool || !pool.length) {
            onThisThread();
          }
        };
        const feed = () => {
          if (run.dead || next >= list.length) return;
          current = list[next++];
          timer = setTimeout(died, GAME_TIMEOUT);
          wk.postMessage({ type: "game", index: current, file: files[current] });
        };
        wk.onerror = died;
        wk.onmessageerror = died;
        wk.onmessage = (e) => {
          const m = e.data;
          if (!m || m.type !== "game" || m.index !== current) return;
          clearTimeout(timer);
          current = null;
          if (!run.dead) putFrames(m.index, m.bytes);
          settle(!!m.bytes);
          feed();
        };
        feed();
      };
      if (!list.length) resolve();
      ws.forEach(attach);
    });
  }

  // The player's UTC offset for every day from 2018 to next year (06:00 UTC of each day), so
  // the parser puts games in the player's own months and years. Little-endian i16 minutes.
  let offsetsSet = false;
  function setOffsets() {
    if (offsetsSet || !wasm.mw_set_offsets) return;
    const DAY = 86400000;
    const first = Date.UTC(2018, 0, 1) / DAY;
    const last = Date.UTC(new Date().getFullYear() + 2, 0, 1) / DAY;
    const bytes = new Uint8Array(2 * (last - first));
    const dv = new DataView(bytes.buffer);
    for (let d = 0; d < last - first; d++) {
      dv.setInt16(2 * d, -new Date((first + d) * DAY + 6 * 3600000).getTimezoneOffset(), true);
    }
    const [p, n] = put(bytes);
    wasm.mw_set_offsets(p, n, first);
    wasm.mw_free(p, n);
    offsetsSet = true;
  }

  // One replay through the fast pass; nothing is added once a newer run (`gen`) has begun.
  async function readOne(file, gen) {
    const size = file.size;
    if (size > 0xffffffff) return -1;
    const add = (head, tail) => (gen === runGen ? addGame(head, tail, size, file) : ADDED);
    if (size <= HEAD + TAIL) return add(new Uint8Array(await file.arrayBuffer()), EMPTY);
    const [h, t] = await Promise.all([
      file.slice(0, HEAD).arrayBuffer(),
      file.slice(size - TAIL).arrayBuffer(),
    ]);
    const status = add(new Uint8Array(h), new Uint8Array(t));
    if (status !== NEED_WHOLE) return status;
    return add(new Uint8Array(await file.arrayBuffer()), EMPTY);
  }

  // ---- reading a folder -----------------------------------------------------------------------

  const seen = new Set();
  let failed = 0; // replays the fast pass could not read
  let frameFailed = 0; // games the frame pass could not read
  let busy = false;
  let ingesting = null;
  let runGen = 0; // a new folder starts a new run; work from an older one is dropped
  const queue = [];

  const isReplay = (f) => /\.slp$/i.test(f.name);
  const fileKey = (f) => (f.webkitRelativePath || f.name) + "|" + f.size + "|" + f.lastModified;

  function ingest(list) {
    for (const f of list) {
      const k = fileKey(f);
      if (isReplay(f) && !seen.has(k)) {
        seen.add(k);
        queue.push(f);
      }
    }
    if (busy || !queue.length) return ingesting;
    busy = true;
    ingesting = fastPass(runGen);
    return ingesting;
  }

  async function fastPass(gen) {
    const started = performance.now();
    try {
      await loadWasm();
      setOffsets();
    } catch (e) {
      busy = false;
      $("mw-count").textContent = "–";
      throw e;
    }
    const total = queue.length;
    let done = 0;
    let drawn = 0;
    $("mw-progress").hidden = false;
    const tick = () => {
      if (gen !== runGen) return;
      $("mw-fill").style.width = ((100 * done) / total).toFixed(1) + "%";
      $("mw-count").textContent = "Replays · " + num(done) + " / " + num(total);
      drawn = done;
    };
    tick();
    let next = 0;
    async function reader() {
      while (next < queue.length && gen === runGen) {
        const f = queue[next++];
        try {
          if ((await readOne(f, gen)) !== ADDED) failed += 1;
        } catch (_) {
          failed += 1;
        }
        done += 1;
        if (done - drawn >= 25 || done === total) tick();
      }
    }
    await Promise.all(Array.from({ length: READERS }, reader));
    queue.length = 0;
    busy = false;
    if (gen !== runGen) return;
    tick();
    // The frame pass may be showing its own progress.
    if (!framing) $("mw-progress").hidden = true;
    showResults(true);
    document.body.dataset.mwFiles = String(total);
    document.body.dataset.mwMs = String(Math.round(performance.now() - started));
    framePass();
  }

  // A new folder replaces the run: workers stopped, their script's URL revoked, the parser
  // reset, and everything read so far forgotten.
  async function newRun() {
    runGen += 1;
    if (currentRun) {
      currentRun.dead = true;
      if (currentRun.cancel) currentRun.cancel();
      currentRun = null;
    }
    for (const wk of Array.from(live)) stopWorker(wk);
    pool = null;
    if (workerUrl) {
      URL.revokeObjectURL(workerUrl);
      workerUrl = null;
    }
    queue.length = 0;
    if (ingesting) {
      try {
        await ingesting;
      } catch (_) { /* the old run's failure */ }
    }
    if (wasm) wasm.mw_reset();
    files.length = 0;
    seen.clear();
    failed = 0;
    frameFailed = 0;
    framing = false;
    frameAgain = false;
    view.data = null;
    view.code = "";
    view.year = 0;
    view.yearPicked = false;
    view.card = 0;
    $("mw-progress").hidden = true;
    for (const k of ["mwMs", "mwFiles", "mwFramesMs", "mwFrameGames", "mwWorkers", "mwModel"]) delete document.body.dataset[k];
  }

  // The frame pass for the code shown: its games read whole, then the page redrawn.
  let framing = false;
  let frameAgain = false;
  let currentRun = null;
  async function framePass() {
    if (!wasm || !wasm.mw_add_frames) return;
    if (framing) {
      frameAgain = true;
      return;
    }
    framing = true;
    const run = { dead: false, cancel: null };
    currentRun = run;
    const started = performance.now();
    const list = frameTargets(view.code).filter((i) => files[i]);
    const total = list.length;
    let done = 0;
    let drawn = 0;
    const tick = () => {
      if (run.dead) return;
      $("mw-fill").style.width = ((100 * done) / Math.max(1, total)).toFixed(1) + "%";
      $("mw-count").textContent = (modelOn ? "Moments " : "Stocks ") + num(done) + " / " + num(total);
      drawn = done;
    };
    const step = () => {
      done += 1;
      if (done - drawn >= 5 || done === total) tick();
    };
    let used = 0;
    if (total) {
      $("mw-progress").hidden = false;
      tick();
      const ws = await workers();
      if (run.dead) return;
      used = ws.length;
      if (ws.length) {
        await viaWorkers(ws, list, step, run);
      } else {
        let next = 0;
        async function reader() {
          while (next < list.length && !run.dead) {
            const i = list[next++];
            let ok = false;
            try {
              const bytes = new Uint8Array(await files[i].arrayBuffer());
              if (!run.dead) ok = addFrames(i, bytes) === ADDED;
            } catch (_) { /* a file that went away: no frame stats from it */ }
            if (!ok && !run.dead) frameFailed += 1;
            step();
          }
        }
        await Promise.all(Array.from({ length: FRAME_READERS }, reader));
      }
      if (run.dead) return;
      $("mw-progress").hidden = true;
    }
    currentRun = null;
    framing = false;
    document.body.dataset.mwWorkers = String(used);
    document.body.dataset.mwFrameGames = String(total);
    document.body.dataset.mwFrameFailed = String(frameFailed);
    document.body.dataset.mwFramesMs = String(Math.round(performance.now() - started));
    document.body.dataset.mwModel = String(modelOn);
    if (view.data) {
      view.data = summary(view.code, view.year);
      draw();
    }
    if (frameAgain) {
      frameAgain = false;
      framePass();
    }
  }

  // ---- what is shown --------------------------------------------------------------------------

  const view = { code: "", year: 0, data: null, card: 0 };

  function showResults(fresh) {
    const first = summary(view.code, view.year);
    const ov = first.overview;
    if (fresh) {
      if (!view.code && ov.codes.length) view.code = ov.codes[0].code;
      if (fresh === true && view.year === 0 && !view.yearPicked) {
        const now = new Date().getFullYear();
        view.year = ov.years.includes(now) ? now : ov.years[0] || 0;
      }
      fillSelects(ov);
    }
    view.data = summary(view.code, view.year);
    $("mw-drop").hidden = true;
    $("mw-controls").hidden = false;
    draw();
  }

  function option(value, text, selected) {
    const o = el("option", null, text);
    o.value = String(value);
    o.selected = selected;
    return o;
  }

  function fillSelects(ov) {
    const code = $("mw-code");
    code.replaceChildren();
    for (const c of ov.codes) code.append(option(c.code, c.code + " · " + num(c.games), c.code === view.code));
    if (!ov.codes.length) code.append(option("", "–", true));
    const year = $("mw-year");
    year.replaceChildren();
    for (const y of ov.years) year.append(option(y, String(y), y === view.year));
    year.append(option(0, "All time", view.year === 0));
  }

  const yearLabel = () => (view.year ? String(view.year) : "All time");

  function svg(tag, attrs) {
    const e = document.createElementNS("http://www.w3.org/2000/svg", tag);
    for (const k in attrs) e.setAttribute(k, attrs[k]);
    return e;
  }

  function big(text, cls) {
    return el("div", "mw-big" + (cls ? " " + cls : ""), text);
  }

  function stat(label, value, cls) {
    const d = el("div", "mw-stat");
    d.append(el("div", "mw-label", label), el("div", "mw-num" + (cls ? " " + cls : ""), value));
    return d;
  }

  function band(left, leftLabel, right) {
    const b = el("div", "mw-band");
    const l = el("div");
    l.append(el("div", "mw-band-label", leftLabel), el("div", "mw-band-num", left));
    b.append(l, el("div", "mw-band-right", right));
    return b;
  }

  function monthBars(months, h) {
    const w = 360;
    const s = svg("svg", { viewBox: "0 0 " + w + " " + h, class: "mw-chart", "aria-hidden": "true" });
    const list = months.slice(-24);
    const max = Math.max(1, ...list.map((m) => m.games));
    const b = view.data.summary.busiestMonth;
    const busiest = b && b.month;
    const gap = 4;
    const bw = (w - gap * (list.length - 1)) / Math.max(1, list.length);
    list.forEach((m, i) => {
      const bh = m.games ? Math.max(3, ((h - 4) * m.games) / max) : 2;
      s.append(svg("rect", {
        x: (i * (bw + gap)).toFixed(1), y: (h - bh).toFixed(1), width: bw.toFixed(1),
        height: bh.toFixed(1), rx: 2, fill: m.month === busiest ? "#ff5a36" : "#3a4250",
      }));
    });
    return s;
  }

  function rankRows(items, name, max, icon) {
    const box = el("div", "mw-rank");
    const top = Math.max(1, ...items.map((i) => i.games));
    for (const it of items.slice(0, max)) {
      const row = el("div", "mw-rank-row");
      const head = el("div", "mw-rank-head");
      const label = el("span", "mw-rank-name", name(it));
      const pic = icon && icon(it);
      if (pic) label.prepend(pic);
      head.append(label, el("span", "mw-mono", num(it.games)));
      const track = el("div", "mw-rank-track");
      const fill = el("div", "mw-rank-fill");
      fill.style.width = ((100 * it.games) / top).toFixed(1) + "%";
      track.append(fill);
      const sub = el("div", "mw-rank-sub mw-mono", it.wins + "–" + it.losses + " · " + rate(it));
      row.append(head, track, sub);
      box.append(row);
    }
    if (!items.length) box.append(big("–"));
    return box;
  }

  function table(head, rows, numeric) {
    const t = el("table", "mw-table");
    const tr = el("tr");
    head.forEach((h, i) => tr.append(el("th", numeric.includes(i) ? "n" : null, h)));
    const thead = el("thead");
    thead.append(tr);
    const tb = el("tbody");
    for (const r of rows) {
      const row = el("tr");
      r.forEach((c, i) => row.append(el("td", numeric.includes(i) ? "n" : null, c)));
      tb.append(row);
    }
    t.append(thead, tb);
    return t;
  }

  function sideHead(title, right) {
    const h = el("div", "mw-side-head");
    h.append(el("span", "mw-side-title", title), el("span", "mw-mono mw-t2", right || ""));
    return h;
  }

  const recordCols = (r) => [num(r.games), num(r.wins), num(r.losses), rate(r)];

  // Each panel: a label, the card and the table beside it.
  const PANELS = [
    {
      label: "Games",
      card(d) {
        const c = [el("div", "mw-label", d.code + " · " + yearLabel()),
          el("div", "mw-label mw-gap", "Games"), big(num(d.games))];
        const grid = el("div", "mw-grid");
        grid.append(stat("Hours", hours(d.seconds)), stat("Characters", num(d.characters.length)),
          stat("No result", num(d.noResult)), stat("Opponents", num(d.opponents.length)));
        c.push(grid);
        const foot = el("div", "mw-foot mw-foot-band");
        foot.append(el("div", "mw-label mw-sub", "Games · " + (view.year ? "Jan–Dec" : "Months")), monthBars(d.months, 56));
        c.push(foot, band(d.wins + "–" + d.losses, "Record", rate(d)));
        return c;
      },
      side(d, ov) {
        return [
          sideHead(d.code, yearLabel()),
          table(["", ""], [
            ["Games", num(d.games)], ["Wins", num(d.wins)], ["Losses", num(d.losses)],
            ["No result", num(d.noResult)], ["Win rate", rate(d)], ["Hours", hours(d.seconds)],
            ["Replays", num(ov.replays)], ["No code", num(ov.noCode)], ["Unreadable", num(failed + frameFailed)],
          ], [1]),
        ];
      },
    },
    {
      label: "Busiest month",
      card(d) {
        const b = d.busiestMonth;
        const c = [el("div", "mw-label", "Busiest month · " + yearLabel())];
        c.push(big(b ? MONTHS[Number(b.month.slice(5, 7)) - 1] : "–"));
        c.push(el("div", "mw-label mw-sub", b ? b.month.slice(0, 4) + " · " + num(b.games) + " games" : ""));
        const foot = el("div", "mw-foot");
        foot.append(monthBars(d.months, 200));
        if (view.year) {
          const axis = el("div", "mw-axis mw-label");
          axis.append(el("span", null, "Jan"), el("span", null, "Dec"));
          foot.append(axis);
        }
        c.push(foot);
        return c;
      },
      side(d) {
        const rows = d.months.map((m) => [monthLabel(m.month), num(m.games)]);
        return [sideHead("Months", yearLabel()), table(["Month", "Games"], rows, [1])];
      },
    },
    {
      label: "Top characters",
      card(d) {
        const c = [el("div", "mw-label", "Top characters · " + yearLabel()),
          rankRows(d.characters, (c) => charName(c.id), ART ? 3 : 5, (c) => art(c.id, "stock", c.costume))];
        const top = d.characters[0];
        const portrait = top && art(top.id, "css", top.costume);
        if (portrait) {
          const foot = el("div", "mw-foot mw-portrait");
          foot.append(portrait);
          c.push(foot);
        }
        return c;
      },
      side(d) {
        const rows = d.characters.map((c) => [charName(c.id), ...recordCols(c)]);
        const t = table(["Character", "Games", "W", "L", "Win rate"], rows, [1, 2, 3, 4]);
        t.querySelectorAll("tbody tr").forEach((tr, i) => {
          const pic = art(d.characters[i].id, "stock", d.characters[i].costume);
          if (pic) tr.firstChild.prepend(pic);
        });
        return [sideHead("Characters", num(d.characters.length)), t];
      },
    },
    {
      label: "Top stages",
      card(d) {
        return [el("div", "mw-label", "Top stages · " + yearLabel()),
          rankRows(d.stages, (s) => stageName(s.id), 5)];
      },
      side(d) {
        const rows = d.stages.map((s) => [stageName(s.id), ...recordCols(s)]);
        return [sideHead("Stages", num(d.stages.length)),
          table(["Stage", "Games", "W", "L", "Win rate"], rows, [1, 2, 3, 4])];
      },
    },
    {
      label: "Opponents",
      card(d) {
        const c = [el("div", "mw-label", "Opponents · " + yearLabel())];
        const top = d.opponents[0];
        c.push(big(num(d.opponents.length)));
        if (top) {
          const fav = el("div", "mw-fav");
          fav.append(el("div", "mw-label", "Most played"), el("div", "mw-fav-code", top.code || top.name),
            el("div", "mw-mono mw-t2", (top.name && top.code ? top.name + " · " : "") + num(top.games) + " · " + top.wins + "–" + top.losses));
          c.push(fav);
        }
        const list = el("div", "mw-opps");
        for (const o of d.opponents.slice(1, 5)) {
          const r = el("div", "mw-opp");
          r.append(el("span", null, o.code || o.name), el("span", "mw-mono mw-t2", num(o.games)));
          list.append(r);
        }
        c.push(list);
        return c;
      },
      side(d) {
        const rows = d.opponents.slice(0, 14).map((o) => [o.code || "–", o.name || "–", ...recordCols(o)]);
        return [sideHead("Opponents", num(d.opponents.length)),
          table(["Code", "Name", "Games", "W", "L", "Win rate"], rows, [2, 3, 4, 5])];
      },
    },
    {
      label: "Longest game",
      card(d) {
        const l = d.longest;
        const c = [el("div", "mw-label", "Longest game · " + yearLabel()), big(l ? clock(l.seconds) : "–")];
        if (l) {
          const grid = el("div", "mw-grid mw-small");
          const who = stat("Character", charName(l.character));
          const pic = art(l.character, "stock", l.costume);
          if (pic) who.lastChild.prepend(pic);
          grid.append(stat("Stage", stageName(l.stage)), who,
            stat("Opponent", l.opponent || "–"), stat("Result", result(l.won)), stat("Date", day(l.startAt)));
          c.push(grid);
        }
        return c;
      },
      side(d) {
        const l = d.longest;
        const rows = l ? [["Time", clock(l.seconds)], ["Stage", stageName(l.stage)],
          ["Character", charName(l.character)], ["Opponent", l.opponent || "–"],
          ["Date", day(l.startAt)], ["Result", result(l.won)]] : [];
        return [sideHead("Longest game", yearLabel()), table(["", ""], rows, [])];
      },
    },
    {
      label: "Best streak",
      card(d) {
        const s = d.bestStreak;
        const c = [el("div", "mw-label", "Best streak · " + yearLabel()), big(s ? num(s.wins) : "0", "mw-acc")];
        c.push(el("div", "mw-label mw-sub", "Wins"));
        if (s) {
          const grid = el("div", "mw-grid mw-small");
          grid.append(stat("From", day(s.from)), stat("To", day(s.to)));
          c.push(grid);
        }
        c.push(band(num(d.wins), "Wins", rate(d)));
        return c;
      },
      side(d) {
        const s = d.bestStreak;
        const rows = [["Best streak", s ? num(s.wins) : "0"], ["From", s ? day(s.from) : "–"],
          ["To", s ? day(s.to) : "–"], ["Wins", num(d.wins)], ["Losses", num(d.losses)],
          ["No result", num(d.noResult)]];
        return [sideHead("Best streak", yearLabel()), table(["", ""], rows, [1])];
      },
    },
    {
      label: "Stocks",
      when: stocksOf,
      card() {
        const p = stocksOf();
        const c = [el("div", "mw-label", "Stocks · " + yearLabel()), el("div", "mw-label mw-gap", "Avg stock"),
          big(stockClock(p.avgStock))];
        const grid = el("div", "mw-grid mw-small");
        const f = p.fastestTaken, l = p.longestSurvived;
        grid.append(stat("Fastest taken", f ? stockClock(f.frames) : "–"), stat("Date", f ? day(f.game.startAt) : "–"),
          stat("Longest stock", l ? stockClock(l.frames) : "–"), stat("Date", l ? day(l.game.startAt) : "–"));
        c.push(grid, band(num(p.stocksTaken), "Stocks taken", num(p.stocksLost)));
        return c;
      },
      side() {
        return [sideHead("Stocks", yearLabel()), table(["", ""], stockRows(stocksOf()), [1])];
      },
    },
    {
      label: "Moments",
      when: winOf,
      win: true,
      card() {
        const w = winOf();
        const m = w.comeback;
        const c = [el("div", "mw-label", "Biggest comeback · " + yearLabel()), big(m ? pctOf(m.p) : "–", "mw-acc")];
        if (m) c.push(el("div", "mw-label mw-sub", momentWhere(m)));
        const grid = el("div", "mw-grid mw-small");
        grid.append(stat("Biggest throw", w.throw ? pctOf(w.throw.p) : "–"),
          stat("Biggest swing", w.swing ? "+" + pctOf(w.swing.p) : "–"));
        c.push(grid);
        if (m) {
          const foot = el("div", "mw-foot");
          foot.append(winChart(m, 360, 150, "comeback"));
          c.push(foot);
        }
        return c;
      },
      side() {
        const w = winOf();
        const rows = MOMENTS.filter(([k]) => w[k]).map(([k, label]) => [label, (k === "swing" ? "+" : "") + pctOf(w[k].p),
          day(w[k].game.startAt), momentClock(w[k])]);
        return [sideHead("Moments", yearLabel()), table(["Moment", "Win%", "Date", "Clock"], rows, [1])];
      },
    },
  ];
  const panels = () => PANELS.filter((p) => !p.when || p.when());

  function draw() {
    const wide = WIDE.matches;
    $("mw-stage").hidden = wide;
    $("mw-desk").hidden = !wide;
    if (wide) {
      drawDesk();
      return;
    }
    const d = view.data.summary;
    const ov = view.data.overview;
    const list = panels();
    view.card = Math.max(0, Math.min(list.length - 1, view.card));
    const p = list[view.card];
    const card = $("mw-card");
    const bars = el("div", "mw-bars");
    list.forEach((panel, i) => {
      const b = el("button", i === view.card ? "on" : null);
      b.type = "button";
      b.setAttribute("aria-label", panel.label);
      b.addEventListener("click", () => go(i));
      bars.append(b);
    });
    const body = el("div", "mw-card-body");
    body.append(...p.card(d));
    card.replaceChildren(bars, body);
    card.dataset.panel = String(view.card);
    const side = $("mw-side");
    side.replaceChildren(...p.side(d, ov));
    if (card.querySelector("img") || side.querySelector("img")) side.append(credit());
    if (p.win) side.append(lunar());
    $("mw-prev").disabled = view.card === 0;
    $("mw-next").disabled = view.card === list.length - 1;
  }

  // The art's source, shown wherever its pictures are.
  const CREDIT = "Character renders and stock icons: Melee CSProject";
  function credit() {
    const p = el("p", "mw-label mw-credit");
    const a = el("a", null, CREDIT);
    a.href = "https://github.com/AeonSSB/Melee-CSProject";
    a.rel = "noreferrer";
    a.target = "_blank";
    p.append(a);
    return p;
  }

  // The win% model's source, shown wherever win% is.
  const LUNAR = "Data from Lunar Melee (lunarmelee.com)";
  function lunar() {
    return el("p", "mw-label mw-credit", LUNAR);
  }

  // ---- win% and stocks --------------------------------------------------------------------------

  // One game's win% line (the player's side) in the ladder recap's look: the 50% line, the
  // 100% / 0% marks, the line, the moment's point (or the swing's stretch) in the accent.
  const WC = { grid: "#22272e", text: "#e9edf5", muted: "#6b7480", accent: "#ff5a36" };
  function winChart(m, w, h, kind) {
    const pad = 14;
    const line = m.line;
    const s = svg("svg", { viewBox: "0 0 " + w + " " + h, class: "mw-win-chart", role: "img", "aria-label": "Win%" });
    s.append(svg("line", { x1: 0, y1: h / 2, x2: w, y2: h / 2, stroke: WC.grid, "stroke-dasharray": "5 5" }));
    const t1 = svg("text", { x: 8, y: pad + 8, fill: WC.muted });
    t1.textContent = "100%";
    const t0 = svg("text", { x: 8, y: h - pad + 2, fill: WC.muted });
    t0.textContent = "0%";
    s.append(t1, t0);
    if (!line || line.length < 2) return s;
    const f0 = line[0][0], span = Math.max(1, line[line.length - 1][0] - f0);
    const xy = (f, p) => [((f - f0) / span) * w, pad + (1 - p) * (h - 2 * pad)];
    const pts = (from, to) => line.filter(([f]) => (from === undefined || f >= from) && (to === undefined || f <= to))
      .map(([f, p]) => xy(f, p).map((v) => v.toFixed(1)).join(",")).join(" ");
    const poly = (points, stroke, width) => svg("polyline", { points, fill: "none", stroke, "stroke-width": width,
      "stroke-linejoin": "round", "stroke-linecap": "round" });
    s.append(poly(pts(), WC.text, 2.5));
    let at = m.frame, label = pctOf(m.p);
    if (kind === "swing" && m.toFrame !== null) {
      const part = pts(m.frame, m.toFrame);
      if (part.includes(" ")) s.append(poly(part, WC.accent, 3.5));
      at = m.toFrame;
      label = "+" + pctOf(m.p);
    }
    let v = line[0][1];
    for (const [f, p] of line) {
      if (f > at) break;
      v = p;
    }
    const [x, y] = xy(at, v);
    s.append(svg("circle", { cx: x.toFixed(1), cy: y.toFixed(1), r: 6, fill: WC.accent }));
    const right = x < w - 60;
    const t = svg("text", { x: (right ? x + 10 : x - 10).toFixed(1), y: (y < pad + 20 ? y + 18 : y - 8).toFixed(1),
      fill: WC.accent, class: "mw-win-dot", "text-anchor": right ? "start" : "end" });
    t.textContent = label;
    s.append(t);
    return s;
  }

  const momentWhere = (m) => day(m.game.startAt) + " · " + stageName(m.game.stage);
  const momentClock = (m) => {
    const a = frameClock(m.frame);
    const b = m.toFrame !== null && m.toFrame !== undefined ? frameClock(m.toFrame) : a;
    return a === b ? a : a + "–" + b;
  };

  // Who played: the player's character (and stock icon), then the opponent's.
  function matchup(g) {
    const row = el("div", "mw-moment-who");
    const mine = el("span", null, charName(g.character));
    const a = art(g.character, "stock", g.costume);
    if (a) mine.prepend(a);
    const theirs = el("span", null, charName(g.oppCharacter));
    const b = art(g.oppCharacter, "stock", g.oppCostume);
    if (b) theirs.prepend(b);
    row.append(mine, el("span", "mw-t2", "vs"), theirs);
    return row;
  }

  const MOMENTS = [
    ["comeback", "Biggest comeback"],
    ["throw", "Biggest throw"],
    ["swing", "Biggest swing"],
  ];

  function momentBox(key, label, m) {
    const b = el("div", "mw-moment" + (key === "comeback" ? " first" : ""));
    b.append(el("div", "mw-label", label));
    if (!m) {
      b.append(display("–", "mw-moment-num"));
      return b;
    }
    b.append(display((key === "swing" ? "+" : "") + pctOf(m.p), "mw-moment-num" + (key === "comeback" ? " mw-acc" : "")),
      winChart(m, 420, 150, key), matchup(m.game),
      el("div", "mw-label mw-fact-sub", momentWhere(m)),
      el("div", "mw-label mw-fact-sub", momentClock(m) + " · " + result(m.game.won) + (m.game.opponent ? " · " + m.game.opponent : "")));
    return b;
  }

  // The average low point per month, as bars (higher is better).
  function lowMonths(w) {
    const byMonth = new Map(w.months.map((m) => [m.month, m]));
    const list = view.year
      ? Array.from({ length: 12 }, (_, i) => {
        const k = view.year + "-" + String(i + 1).padStart(2, "0");
        return byMonth.get(k) || { month: k, games: 0, avgLow: 0 };
      })
      : w.months.slice(-24);
    const W = 900, H = 170, top = 24, base = H - 28;
    const s = svg("svg", { viewBox: "0 0 " + W + " " + H, class: "mw-wide-chart", "aria-hidden": "true" });
    s.append(svg("line", { x1: 0, y1: base + 0.5, x2: W, y2: base + 0.5, stroke: "#2a3038" }));
    const slot = W / Math.max(1, list.length), bw = Math.min(54, slot * 0.62);
    const max = Math.max(0.01, ...list.map((m) => m.avgLow));
    list.forEach((m, i) => {
      const x = i * slot + (slot - bw) / 2;
      if (m.games) {
        const hh = Math.max(3, ((base - top) * m.avgLow) / max);
        s.append(svg("rect", { x: x.toFixed(1), y: (base - hh).toFixed(1), width: bw.toFixed(1), height: hh.toFixed(1), rx: 3, fill: CHART }));
        s.append(svgText(x + bw / 2, base - hh - 7, pctOf(m.avgLow), { class: "mw-chart-n" }));
      }
      s.append(svgText(x + bw / 2, base + 19, MONTHS[Number(m.month.slice(5, 7)) - 1], { class: "mw-chart-x" }));
    });
    return s;
  }

  function momentsTable(w) {
    const rows = MOMENTS.filter(([k]) => w[k]).map(([k, label]) => {
      const m = w[k];
      return [label, (k === "swing" ? "+" : "") + pctOf(m.p), day(m.game.startAt), stageName(m.game.stage), charName(m.game.character),
        m.game.opponent || "–", charName(m.game.oppCharacter), momentClock(m), result(m.game.won)];
    });
    return table(["Moment", "Win%", "Date", "Stage", "Character", "Opponent", "Their character", "Clock", "Result"], rows, [1]);
  }

  function stockRows(p) {
    const f = p.fastestTaken, l = p.longestSurvived;
    return [["Games read", num(p.games)], ["Stocks taken", num(p.stocksTaken)], ["Stocks lost", num(p.stocksLost)],
      ["Avg stock", stockClock(p.avgStock)], ["Fastest taken", f ? stockClock(f.frames) : "–"], ["Date", f ? day(f.game.startAt) : "–"],
      ["Longest stock", l ? stockClock(l.frames) : "–"], ["Date", l ? day(l.game.startAt) : "–"]];
  }

  function go(i) {
    view.card = Math.max(0, Math.min(panels().length - 1, i));
    draw();
  }

  // ---- desktop (1024 px and wider): a title row with the big numbers, tabs, a wide panel, a
  // side column, and the current tab's full table below. Narrower screens keep the cards.

  const WIDE = window.matchMedia("(min-width: 1024px)");
  const ACCENT = "#ff5a36", CHART = "#3a4250";
  const TABS = [
    { id: "year", label: "Year" },
    { id: "characters", label: "Characters" },
    { id: "stages", label: "Stages" },
    { id: "opponents", label: "Opponents" },
    { id: "months", label: "Months" },
    { id: "moments", label: "Moments", when: winOf },
  ];
  const tabs = () => TABS.filter((t) => !t.when || t.when());
  // The tab lives in the address (#characters), so a reload or a shared link keeps it.
  view.tabId = (TABS.find((t) => "#" + t.id === location.hash) || TABS[0]).id;
  const tabIndex = () => Math.max(0, tabs().findIndex((t) => t.id === view.tabId));

  function goTab(i) {
    const list = tabs();
    const next = Math.max(0, Math.min(list.length - 1, i));
    if (list[next].id === view.tabId && location.hash === "#" + list[next].id) return;
    view.tabId = list[next].id;
    try {
      history.replaceState(null, "", "#" + list[next].id);
    } catch (_) { /* a file: page may refuse; the tab still changes */ }
    drawDesk();
    const on = document.getElementById("mw-tab-" + list[next].id);
    if (on && document.activeElement && document.activeElement.getAttribute("role") === "tab") on.focus();
  }

  function display(text, cls) {
    return el("div", "mw-display" + (cls ? " " + cls : ""), text);
  }

  function headNum(label, value, cls) {
    const d = el("div", "mw-head-num");
    d.append(el("div", "mw-label", label), display(value, cls));
    return d;
  }

  function svgText(x, y, text, attrs) {
    const t = svg("text", Object.assign({ x: x.toFixed(1), y: y.toFixed(1), "text-anchor": "middle" }, attrs || {}));
    t.textContent = text;
    return t;
  }

  // Games per month as a wide bar chart; `stacked` splits each bar into wins, losses and no
  // result. The busiest month is in the accent unless the bars are stacked.
  function wideMonths(months, stacked) {
    const W = 900, H = 300, top = 26, base = H - 40;
    const list = months.slice(-24);
    const s = svg("svg", { viewBox: "0 0 " + W + " " + H, class: "mw-wide-chart", "aria-hidden": "true" });
    const max = Math.max(1, ...list.map((m) => m.games));
    const b = view.data.summary.busiestMonth;
    const busiest = b && b.month;
    const slot = W / Math.max(1, list.length);
    const bw = Math.min(54, slot * 0.62);
    for (const f of [0.5, 1]) {
      const y = base - (base - top) * f;
      s.append(svg("line", { x1: 0, y1: y.toFixed(1), x2: W, y2: y.toFixed(1), stroke: "#1b1f24", "stroke-dasharray": "4 6" }));
    }
    s.append(svg("line", { x1: 0, y1: base + 0.5, x2: W, y2: base + 0.5, stroke: "#2a3038" }));
    list.forEach((m, i) => {
      const x = i * slot + (slot - bw) / 2;
      const scale = (n) => ((base - top) * n) / max;
      const h = m.games ? Math.max(3, scale(m.games)) : 0;
      const hot = m.month === busiest;
      if (stacked) {
        let y = base;
        for (const [n, fill] of [[m.wins, ACCENT], [m.losses, "#5d6676"], [m.games - m.wins - m.losses, "#262b33"]]) {
          if (!n) continue;
          const hh = Math.max(1.5, scale(n));
          y -= hh;
          s.append(svg("rect", { x: x.toFixed(1), y: y.toFixed(1), width: bw.toFixed(1), height: hh.toFixed(1), fill }));
        }
      } else if (h) {
        s.append(svg("rect", {
          x: x.toFixed(1), y: (base - h).toFixed(1), width: bw.toFixed(1), height: h.toFixed(1), rx: 3,
          fill: hot ? ACCENT : CHART,
        }));
      }
      if (m.games) {
        const label = stacked ? rate(m) : num(m.games);
        s.append(svgText(x + bw / 2, base - h - 8, label, { class: "mw-chart-n" + (hot && !stacked ? " hot" : "") }));
      }
      const mo = Number(m.month.slice(5, 7));
      s.append(svgText(x + bw / 2, base + 20, MONTHS[mo - 1], { class: "mw-chart-x" }));
      if (!view.year && (i === 0 || mo === 1)) {
        s.append(svgText(x + bw / 2, base + 36, m.month.slice(0, 4), { class: "mw-chart-x" }));
      }
    });
    return s;
  }

  // A ranked list across the panel: name (and stock icon), a bar for games, games, W–L, rate.
  function wideRank(items, name, icon, max, sub) {
    const box = el("div", "mw-wrank");
    const top = Math.max(1, ...items.map((i) => i.games));
    items.slice(0, max).forEach((it, i) => {
      const row = el("div", "mw-wrank-row" + (i === 0 ? " first" : ""));
      const who = el("div", "mw-wrank-name");
      const pic = icon && icon(it);
      if (pic) who.append(pic);
      const words = el("span", null, name(it));
      who.append(words);
      if (sub && sub(it)) who.append(el("span", "mw-wrank-sub", sub(it)));
      const track = el("div", "mw-wrank-track");
      const fill = el("div", "mw-wrank-fill");
      fill.style.width = ((100 * it.games) / top).toFixed(1) + "%";
      track.append(fill);
      row.append(who, track, el("span", "mw-mono mw-wrank-n", num(it.games)),
        el("span", "mw-mono mw-t2 mw-wrank-n", it.wins + "–" + it.losses), el("span", "mw-mono mw-wrank-n", rate(it)));
      box.append(row);
    });
    if (!items.length) box.append(display("–"));
    return box;
  }

  // A row of facts under a chart: big value, label line.
  function facts(list) {
    const row = el("div", "mw-facts");
    for (const [label, value, sub, cls] of list) {
      const f = el("div", "mw-fact");
      f.append(el("div", "mw-label", label), display(value, cls), el("div", "mw-label mw-fact-sub", sub || ""));
      row.append(f);
    }
    return row;
  }

  function panelHead(label, right) {
    const h = el("div", "mw-panel-head");
    h.append(el("div", "mw-label", label), right instanceof Node ? right : el("div", "mw-label", right || ""));
    return h;
  }

  // The streak's first and last days; `short` drops the year when one year is shown.
  const streakDays = (s, short) => {
    if (!s) return "";
    const f = (at) => (short && view.year && at ? at.slice(5, 10) : day(at));
    return day(s.from) === day(s.to) ? f(s.from) : f(s.from) + " – " + f(s.to);
  };
  const pct = (n, total) => (total ? Math.round((100 * n) / total) + "%" : "–");

  const DESK = {
    year: {
      panel(d) {
        const b = d.busiestMonth, s = d.bestStreak, l = d.longest;
        return [
          panelHead("Games per month · " + yearLabel(), num(d.games)),
          wideMonths(d.months, false),
          facts([
            ["Busiest month", b ? MONTHS[Number(b.month.slice(5, 7)) - 1] : "–", b ? b.month.slice(0, 4) + " · " + num(b.games) + " games" : "", "mw-acc"],
            ["Best streak", s ? num(s.wins) : "0", streakDays(s)],
            ["Longest game", l ? clock(l.seconds) : "–", l ? stageName(l.stage) + " · " + day(l.startAt) : ""],
          ]),
        ];
      },
      table(d, ov) {
        const t = table(["Games", "Wins", "Losses", "No result", "Win rate", "Hours", "Characters", "Stages", "Opponents", "Replays", "No code", "Unreadable"],
          [[num(d.games), num(d.wins), num(d.losses), num(d.noResult), rate(d), hours(d.seconds), num(d.characters.length),
            num(d.stages.length), num(d.opponents.length), num(ov.replays), num(ov.noCode), num(failed + frameFailed)]],
          [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]);
        const p = stocksOf();
        if (!p) return t;
        const rows = stockRows(p);
        return [t, table(rows.map((r) => r[0]), [rows.map((r) => r[1])], rows.map((_, i) => i))];
      },
    },
    characters: {
      panel(d) {
        const top = d.characters[0];
        const body = el("div", "mw-panel-split");
        body.append(wideRank(d.characters, (c) => charName(c.id), (c) => art(c.id, "stock", c.costume), 8));
        const portrait = top && art(top.id, "css", top.costume);
        if (portrait) {
          const fig = el("div", "mw-panel-portrait");
          fig.append(portrait);
          body.append(fig);
        } else body.classList.add("solo");
        return [panelHead("Characters · " + yearLabel(), num(d.characters.length)), body];
      },
      table(d) {
        const t = table(["Character", "Games", "Share", "W", "L", "Win rate"],
          d.characters.map((c) => [charName(c.id), num(c.games), pct(c.games, d.games), num(c.wins), num(c.losses), rate(c)]), [1, 2, 3, 4, 5]);
        t.querySelectorAll("tbody tr").forEach((tr, i) => {
          const pic = art(d.characters[i].id, "stock", d.characters[i].costume);
          if (pic) tr.firstChild.prepend(pic);
        });
        return t;
      },
    },
    stages: {
      panel(d) {
        return [panelHead("Stages · " + yearLabel(), num(d.stages.length)), wideRank(d.stages, (s) => stageName(s.id), null, 8)];
      },
      table(d) {
        return table(["Stage", "Games", "Share", "W", "L", "Win rate"],
          d.stages.map((s) => [stageName(s.id), num(s.games), pct(s.games, d.games), num(s.wins), num(s.losses), rate(s)]), [1, 2, 3, 4, 5]);
      },
    },
    opponents: {
      panel(d) {
        const top = d.opponents[0];
        const body = el("div", "mw-panel-opps");
        const fav = el("div", "mw-panel-fav");
        fav.append(el("div", "mw-label", "Most played"));
        if (top) {
          fav.append(display(top.code || top.name || "–", "mw-acc mw-fav-big"), el("div", "mw-t2", top.name && top.code ? top.name : ""),
            facts([["Games", num(top.games), ""], ["Record", top.wins + "–" + top.losses, rate(top)]]));
        } else fav.append(display("–"));
        body.append(fav, wideRank(d.opponents.slice(1), (o) => o.code || o.name || "–", null, 8, (o) => (o.code && o.name ? o.name : "")));
        return [panelHead("Opponents · " + yearLabel(), num(d.opponents.length)), body];
      },
      table(d) {
        return table(["Code", "Name", "Games", "W", "L", "Win rate"],
          d.opponents.map((o) => [o.code || "–", o.name || "–", num(o.games), num(o.wins), num(o.losses), rate(o)]), [2, 3, 4, 5]);
      },
    },
    months: {
      panel(d) {
        const played = d.months.filter((m) => m.games > 0);
        // The best win rate among months with at least ten decided games.
        const best = played.filter((m) => decided(m) >= 10).sort((a, b) => b.wins / decided(b) - a.wins / decided(a))[0];
        const legend = el("div", "mw-legend");
        for (const [label, cls] of [["W", "w"], ["L", "l"], ["No result", "n"]]) {
          const k = el("span", "mw-label mw-key " + cls, label);
          legend.append(k);
        }
        return [
          panelHead("Months · " + yearLabel(), legend),
          wideMonths(d.months, true),
          facts([
            ["Months played", num(played.length), ""],
            ["Best win rate", best ? rate(best) : "–", best ? monthLabel(best.month) + " · " + best.wins + "–" + best.losses : "", "mw-acc"],
            ["Busiest month", d.busiestMonth ? monthLabel(d.busiestMonth.month) : "–", d.busiestMonth ? num(d.busiestMonth.games) + " games" : ""],
          ]),
        ];
      },
      table(d) {
        const w = winOf();
        const low = new Map(w ? w.months.map((m) => [m.month, m]) : []);
        const head = ["Month", "Games", "W", "L", "No result", "Win rate"];
        if (w) head.push("Avg low");
        return table(head, d.months.map((m) => {
          const r = [monthLabel(m.month), num(m.games), num(m.wins), num(m.losses), num(m.games - m.wins - m.losses), rate(m)];
          if (w) r.push(low.has(m.month) ? pctOf(low.get(m.month).avgLow) : "–");
          return r;
        }), w ? [1, 2, 3, 4, 5, 6] : [1, 2, 3, 4, 5]);
      },
      win: () => !!winOf(),
    },
    moments: {
      panel() {
        const w = winOf();
        const grid = el("div", "mw-moments");
        for (const [k, label] of MOMENTS) grid.append(momentBox(k, label, w[k]));
        return [
          panelHead("Moments · " + yearLabel(), num(w.games) + " games"),
          grid,
          el("div", "mw-label mw-moments-sub", "Avg low by month"),
          lowMonths(w),
        ];
      },
      table() {
        const w = winOf();
        const months = table(["Month", "Games", "Avg low"], w.months.map((m) => [monthLabel(m.month), num(m.games), pctOf(m.avgLow)]), [1, 2]);
        return [momentsTable(w), months];
      },
      win: () => true,
    },
  };

  function sideBox(cls) {
    return el("div", "mw-box" + (cls ? " " + cls : ""));
  }

  function deskSide(d) {
    const out = [];
    const ch = d.characters[0];
    const c = sideBox("mw-side-char");
    const portrait = ch && art(ch.id, "css", ch.costume);
    const words = el("div", "mw-side-words");
    words.append(el("div", "mw-label", "Top character"));
    const name = display(ch ? charName(ch.id) : "–", "mw-side-name");
    const stock = ch && art(ch.id, "stock", ch.costume);
    if (stock) name.prepend(stock);
    words.append(name, el("div", "mw-label mw-fact-sub", ch ? num(ch.games) + " games · " + rate(ch) : ""));
    if (portrait) {
      const fig = el("div", "mw-side-portrait");
      fig.append(portrait);
      c.append(fig);
    }
    c.append(words);
    out.push(c);
    const st = d.stages[0];
    const s = sideBox();
    s.append(el("div", "mw-label", "Top stage"), display(st ? stageName(st.id) : "–", "mw-side-name"),
      el("div", "mw-label mw-fact-sub", st ? num(st.games) + " games · " + rate(st) : ""));
    out.push(s);
    const pair = sideBox("mw-side-pair");
    const bs = d.bestStreak, lg = d.longest;
    const a = el("div"), b = el("div");
    a.append(el("div", "mw-label", "Best streak"), display(bs ? num(bs.wins) : "0", "mw-acc mw-side-num"), el("div", "mw-label mw-fact-sub", streakDays(bs, true)));
    b.append(el("div", "mw-label", "Longest game"), display(lg ? clock(lg.seconds) : "–", "mw-side-num"),
      el("div", "mw-label mw-fact-sub", lg ? stageName(lg.stage) : ""));
    pair.append(a, b);
    out.push(pair);
    const p = stocksOf();
    if (p) {
      const trio = sideBox("mw-side-trio");
      const f = p.fastestTaken, l = p.longestSurvived;
      for (const [label, v, sub] of [["Avg stock", stockClock(p.avgStock), num(p.stocksLost) + " lost"],
        ["Fastest taken", f ? stockClock(f.frames) : "–", f ? day(f.game.startAt) : ""],
        ["Longest stock", l ? stockClock(l.frames) : "–", l ? day(l.game.startAt) : ""]]) {
        const c = el("div");
        c.append(el("div", "mw-label", label), display(v, "mw-side-num"), el("div", "mw-label mw-fact-sub", sub));
        trio.append(c);
      }
      out.push(trio);
    }
    return out;
  }

  function drawDesk() {
    const d = view.data.summary;
    const ov = view.data.overview;
    const list = tabs();
    const tab = list[tabIndex()];
    $("mw-head-label").textContent = "Moonwalk · " + (d.code || "–") + " · " + yearLabel();
    const title = $("mw-head-title");
    title.replaceChildren(display(num(d.games), "mw-head-big"), display("Games", "mw-head-unit mw-t2"));
    $("mw-head-nums").replaceChildren(headNum("Hours", hours(d.seconds)), headNum("Win rate", rate(d), "mw-acc"),
      headNum("Record", d.wins + "–" + d.losses));
    const tabBar = $("mw-tabs");
    tabBar.replaceChildren(...list.map((t, i) => {
      const on = t.id === tab.id;
      const b = el("button", on ? "on" : null, t.label);
      b.type = "button";
      b.id = "mw-tab-" + t.id;
      b.setAttribute("role", "tab");
      b.setAttribute("aria-selected", String(on));
      b.tabIndex = on ? 0 : -1;
      b.addEventListener("click", () => goTab(i));
      return b;
    }), el("span", "mw-tabs-keys mw-mono", "← →"));
    const panel = $("mw-panel");
    panel.dataset.tab = tab.id;
    panel.replaceChildren(...DESK[tab.id].panel(d));
    const side = $("mw-desk-side");
    side.replaceChildren(...deskSide(d));
    if (panel.querySelector("img") || side.querySelector("img")) side.append(credit());
    const winShown = DESK[tab.id].win && DESK[tab.id].win();
    if (winShown) side.append(lunar());
    const below = $("mw-desk-table");
    const t = DESK[tab.id].table(d, ov);
    below.replaceChildren(...(Array.isArray(t) ? t : [t]));
    if (below.querySelector("img")) below.append(credit());
    if (winShown) below.append(lunar());
  }

  WIDE.addEventListener("change", () => {
    if (view.data) draw();
  });

  // ---- share image ----------------------------------------------------------------------------

  async function share() {
    const d = view.data.summary;
    const W = 1080, H = 1350, X = 84;
    const cv = document.createElement("canvas");
    cv.width = W;
    cv.height = H;
    const g = cv.getContext("2d");
    const DISPLAY = '"Bricolage Grotesque", "Autobracket Text", system-ui, sans-serif';
    const TEXT = '"Autobracket Text", system-ui, sans-serif';
    try {
      await Promise.all([document.fonts.load('800 100px "Bricolage Grotesque"'), document.fonts.load('700 30px "Autobracket Text"')]);
    } catch (_) { /* system fonts then */ }
    g.fillStyle = "#0a0c0e";
    g.fillRect(0, 0, W, H);
    const label = (t, x, y, color, align) => {
      g.font = "700 26px " + TEXT;
      g.fillStyle = color || "#6b7480";
      g.textAlign = align || "left";
      if ("letterSpacing" in g) g.letterSpacing = "4px";
      g.fillText(t.toUpperCase(), x, y);
      if ("letterSpacing" in g) g.letterSpacing = "0px";
    };
    const value = (t, x, y, size, color, align) => {
      g.font = "800 " + size + "px " + DISPLAY;
      g.fillStyle = color || "#e9edf5";
      g.textAlign = align || "left";
      g.fillText(t, x, y);
    };
    const fit = (t, size, max) => {
      g.font = "800 " + size + "px " + DISPLAY;
      while (size > 20 && g.measureText(t).width > max) {
        size -= 2;
        g.font = "800 " + size + "px " + DISPLAY;
      }
      return size;
    };
    label("Moonwalk", X, 110, "#ff5a36");
    label(d.code + " · " + yearLabel(), W - X, 110, "#8a93a6", "right");
    const topChar = d.characters[0];
    const portrait = topChar && art(topChar.id, "css", topChar.costume);
    let room = W - 2 * X;
    if (portrait) {
      try {
        await portrait.decode();
        const h = 300, w = (portrait.naturalWidth / portrait.naturalHeight) * h;
        g.drawImage(portrait, W - X - w, 170, w, h);
        room -= w + 24;
        // The art's credit, under the portrait.
        g.font = "700 18px " + TEXT;
        g.fillStyle = "#6b7480";
        g.textAlign = "right";
        g.fillText(CREDIT, W - X, 498);
        g.textAlign = "left";
      } catch (_) { /* no portrait then */ }
    }
    label("Games", X, 240);
    value(num(d.games), X, 440, fit(num(d.games), 230, room));
    const third = (W - 2 * X) / 3;
    [["Hours", hours(d.seconds), "#e9edf5"], ["Win rate", rate(d), "#ff5a36"], ["Record", d.wins + "–" + d.losses, "#e9edf5"]]
      .forEach(([l, v, c], i) => {
        label(l, X + i * third, 540);
        value(v, X + i * third, 630, fit(v, 84, third - 24), c);
      });
    g.fillStyle = "#1b1f24";
    g.fillRect(X, 690, W - 2 * X, 2);
    const ch = d.characters[0], st = d.stages[0], bm = d.busiestMonth, ss = d.bestStreak, lg = d.longest;
    const rows = [
      ["Top character", ch ? charName(ch.id) : "–", ch ? num(ch.games) + " · " + rate(ch) : ""],
      ["Top stage", st ? stageName(st.id) : "–", st ? num(st.games) + " · " + rate(st) : ""],
      ["Busiest month", bm ? monthLabel(bm.month) : "–", bm ? num(bm.games) : ""],
      ["Best streak", ss ? num(ss.wins) : "0", ss ? day(ss.from) : ""],
      ["Longest game", lg ? clock(lg.seconds) : "–", lg ? stageName(lg.stage) : ""],
    ];
    rows.forEach(([l, v, r], i) => {
      const y = 760 + i * 74;
      label(l, X, y + 30);
      value(v, X + 330, y + 38, fit(v, 46, 420));
      g.font = "700 28px " + TEXT;
      g.fillStyle = "#8a93a6";
      g.textAlign = "right";
      g.fillText(r, W - X, y + 34);
    });
    // Months.
    const months = d.months.slice(-24);
    const max = Math.max(1, ...months.map((m) => m.games));
    const cw = W - 2 * X, gap = 8, top = 1150, ch2 = 90;
    const bw = (cw - gap * (months.length - 1)) / Math.max(1, months.length);
    months.forEach((m, i) => {
      const bh = m.games ? Math.max(4, (ch2 * m.games) / max) : 3;
      g.fillStyle = bm && m.month === bm.month ? "#ff5a36" : "#3a4250";
      g.fillRect(X + i * (bw + gap), top + ch2 - bh, bw, bh);
    });
    g.fillStyle = "#ff5a36";
    g.fillRect(0, H - 80, W, 80);
    g.textBaseline = "alphabetic";
    value("MOONWALK", X, H - 24, 44, "#0a0c0e");
    value("melee.rs", W - X, H - 24, 40, "#0a0c0e", "right");
    cv.toBlob((blob) => {
      if (!blob) return;
      const a = document.createElement("a");
      a.href = URL.createObjectURL(blob);
      a.download = "moonwalk-" + (d.code || "replays").replace(/[^A-Za-z0-9]+/g, "-") + "-" + (view.year || "all") + ".png";
      document.body.append(a);
      a.click();
      a.remove();
      setTimeout(() => URL.revokeObjectURL(a.href), 10000);
    }, "image/png");
  }

  // ---- inputs ---------------------------------------------------------------------------------

  // Dropped items (taken in the drop handler: entries, else files) as files, folders walked.
  async function filesFromEntries(items) {
    const out = [];
    const entries = [];
    for (const item of items) {
      if (!item) continue;
      if (typeof item.isFile === "boolean") entries.push(item);
      else out.push(item);
    }
    async function walk(entry) {
      if (entry.isFile) {
        try {
          out.push(await new Promise((res, rej) => entry.file(res, rej)));
        } catch (_) {
          failed += 1;
        }
      } else if (entry.isDirectory) {
        const reader = entry.createReader();
        for (;;) {
          const batch = await new Promise((res, rej) => reader.readEntries(res, rej)).catch(() => []);
          if (!batch.length) break;
          for (const e of batch) await walk(e);
        }
      }
    }
    for (const e of entries) await walk(e);
    return out;
  }

  const pickDir = () => $("mw-dir").click();
  $("mw-pick-dir").addEventListener("click", pickDir);
  $("mw-more").addEventListener("click", pickDir);
  $("mw-pick-files").addEventListener("click", () => $("mw-files").click());
  // Every pick replaces the run shown (a new folder is a new year, not more of the old one).
  async function pick(getList) {
    if (busy || view.data || files.length) await newRun();
    ingest(await getList());
  }
  for (const id of ["mw-dir", "mw-files"]) {
    $(id).addEventListener("change", (e) => {
      const list = Array.from(e.target.files || []);
      e.target.value = "";
      pick(() => list);
    });
  }
  document.addEventListener("dragover", (e) => {
    e.preventDefault();
    document.body.classList.add("mw-dragging");
  });
  document.addEventListener("dragleave", (e) => {
    if (!e.relatedTarget) document.body.classList.remove("mw-dragging");
  });
  document.addEventListener("drop", async (e) => {
    e.preventDefault();
    document.body.classList.remove("mw-dragging");
    if (e.dataTransfer) {
      const dt = e.dataTransfer;
      // The entries must be taken before this handler returns.
      const items = Array.from(dt.items || []).map((it) => (it.webkitGetAsEntry ? it.webkitGetAsEntry() : null) || it.getAsFile());
      pick(() => filesFromEntries(items));
    }
  });
  $("mw-code").addEventListener("change", (e) => {
    view.code = e.target.value;
    showResults(false);
    framePass();
  });
  $("mw-year").addEventListener("change", (e) => {
    view.year = Number(e.target.value);
    view.yearPicked = true;
    showResults(false);
  });
  $("mw-prev").addEventListener("click", () => go(view.card - 1));
  $("mw-next").addEventListener("click", () => go(view.card + 1));
  $("mw-share").addEventListener("click", share);
  document.addEventListener("keydown", (e) => {
    if (!view.data || e.altKey || e.ctrlKey || e.metaKey) return;
    if (e.target && /^(SELECT|INPUT|TEXTAREA)$/.test(e.target.tagName)) return;
    if (!view.data) return;
    const step = e.key === "ArrowLeft" ? -1 : e.key === "ArrowRight" ? 1 : 0;
    if (!step) return;
    if (WIDE.matches) goTab(tabIndex() + step);
    else go(view.card + step);
  });
})();
