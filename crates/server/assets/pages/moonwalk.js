// Moonwalk: /moonwalk. A player's year from their own replay folder, read in this browser.
//
// Privacy: the page's requests are for the parser itself, the stats engine's wasm (Engine.load,
// /assets/stats_engine.wasm), and the site models' files the server serves (the engine's
// models(): the same files for everyone, asked with nothing of the visitor's).
// Replays, codes and names stay in this tab: they are read with File.slice, parsed in wasm,
// and drawn. The server's test (`moonwalk_page_sends_nothing`) holds this file to that.
//
// Two passes: the fast pass reads each file's start and end (the year's counts); the frame
// pass then reads the player's games whole (stock times and, when the file carries win%
// weights, each game's win% line and the year's moments; with the site models, each game's
// danger, openings and habits, and the year's Danger, Openings and Habits tabs).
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

  const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

  // Art: in a single-file build made with `--art`, keyed `<internal id>/<costume>`, a portrait
  // ("css") and a stock icon ("stock") as data: URLs; on the site, the server's art pack
  // (`AB.art`, its `/art/` route, when the server has one). Without either the page uses names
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
  // Whether the page has art at all (the single-file build's, or the server's pack).
  const HAS_ART = !!ART || !!$("ab-art");
  // Sheik's portrait in the pack is upside down: she is shown by her stock icon alone.
  const SHEIK = 19;
  // The costume played, else the default costume.
  function art(id, kind, costume) {
    if (kind === "css" && id === SHEIK) return null;
    if (!ART) {
      const img = AB.art ? AB.art([id, costume || 0], kind) : null;
      if (img) img.classList.add("mw-" + kind);
      return img;
    }
    const a = ART[INTERNAL[id] + "/" + (costume || 0)] || ART[INTERNAL[id] + "/0"];
    const url = a && a[kind];
    if (typeof url !== "string" || !/^data:image\/(png|webp);base64,/.test(url)) return null;
    const img = el("img", "mw-" + kind);
    img.alt = "";
    img.src = url;
    return img;
  }

  // A stage's picture (`kind` "card" or "full", by external stage id): the single-file build's
  // (keyed `stage/<id>`), else the server's pack (`AB.stageArt`); null without one.
  function stageArt(id, kind) {
    if (!ART) return AB.stageArt ? AB.stageArt(id, kind, "mw-stage") : null;
    const a = ART["stage/" + Number(id)];
    const url = a && a[kind === "full" ? kind : "card"];
    if (typeof url !== "string" || !/^data:image\/(png|webp|jpeg);base64,/.test(url)) return null;
    const img = el("img", "mw-stage");
    img.alt = "";
    img.src = url;
    return img;
  }

  // Melee's names, from site.js (one table for the site).
  const { charName, stageName } = AB;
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
  // The site models' year (`play.models`: absent without them).
  const modelsOf = () => { const p = playOf(); return (p && p.models) || null; };
  const dangerOf = () => { const m = modelsOf(); return m && m.danger_by_month && m.danger_by_month.length ? m : null; };
  const openingsOf = () => { const m = modelsOf(); return m && m.openings && m.openings.n ? m.openings : null; };
  const habitsOf = () => {
    const m = modelsOf();
    const s = m && m.habits && m.habits.splits;
    // Only with the habits table: its population, for the pair named above the column.
    return s && m.habits.pop && m.habits.pair && HABITS.some((g) => Array.isArray(s[g.key])) ? m.habits : null;
  };

  // ---- the parser ---------------------------------------------------------------------------

  // The stats engine (engine.js, `Engine`): its wasm carries Moonwalk's `mw_*` exports. The
  // single-file build (tools/moonwalk_standalone.py) carries the wasm as base64 and makes no
  // request at all.
  let wasm = null;
  async function loadWasm() {
    if (wasm) return wasm;
    wasm = (await Engine.load()).wasm;
    setModel();
    // Asked now, so the files arrive while the fast pass runs.
    siteModels();
    return wasm;
  }
  const call = (fn, args, out) => Engine.call(wasm, fn, args, out);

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
    if (!holder) return;
    try {
      modelBytes = base64Bytes(holder);
      modelOn = call("mw_set_model", [modelBytes], "int") === 1;
    } catch (_) {
      modelOn = false;
    }
    if (!modelOn) modelBytes = null;
  }

  // The site models (danger, punish, the habits table): the server's (the engine's models()), or a
  // single-file build's embeds (made with --danger, --punish, --habits; that file makes no
  // request). Loaded once, into every instance through the pool's init.
  const SITE_KINDS = ["danger", "punish", "habits"];
  let siteLoading = null;
  function siteModels() {
    if (!siteLoading) {
      siteLoading = (async () => {
        let got = {};
        if ($("engine-wasm")) {
          for (const kind of SITE_KINDS) {
            const holder = $("mw-site-" + kind);
            if (holder) {
              try {
                got[kind] = base64Bytes(holder);
              } catch (_) { /* that model stays off */ }
            }
          }
        } else {
          try {
            got = await Engine.models();
          } catch (_) {
            got = {};
          }
        }
        // Only the kinds this page's instance took (a corrupt file loads nothing).
        return SITE_KINDS.filter((k) => got[k] && got[k].length && call("mw_set_site_model", [k, got[k]], "int") === 1)
          .map((k) => ["mw_set_site_model", k, got[k]]);
      })();
    }
    return siteLoading;
  }

  // The file behind each game the parser holds, by its index, for the frame pass.
  const files = [];

  function addGame(head, tail, size, file) {
    const status = call("mw_add_game", [head, tail, size], "int");
    if (status === ADDED) files[call("mw_game_count", [], "int") - 1] = file;
    return status;
  }

  const summary = (code, year) => JSON.parse(call("mw_summary", [code, year]));

  // The games of `code` the frame pass has yet to read.
  const frameTargets = (code) => JSON.parse(call("mw_frame_targets", [code]));

  // A worker's answer for game `i`: its frames as bytes (empty: unreadable).
  function putFrames(i, bytes) {
    call("mw_put_frames", [i, bytes || EMPTY], "int");
  }

  // A worker's moments for game `i` (JSON bytes), and the best of each kind for `code`.
  function putMoments(i, bytes) {
    call("mw_put_moments", [i, bytes], "int");
  }
  const bestMoments = (code) => JSON.parse(call("mw_moments", [code]));
  // Game `i`'s identity key for the replay collection and the shared filter's answer.
  const corpusKey = (i) => JSON.parse(call("mw_corpus_key", [i]));

  // The frame pass's workers: an engine pool, each worker its own instance (and model). A job
  // hands a worker one game's File; it reads the file whole and answers with the frames as
  // bytes. Made once per run and closed by a new one.
  let pool = null;
  async function workers() {
    if (pool) return pool;
    const gen = runGen;
    const site = await siteModels();
    const init = (modelBytes ? [["mw_set_model", modelBytes]] : []).concat(site);
    // noMain: a pool without workers never reads games on this thread (the page stays responsive).
    const made = await Engine.pool(MAX_WORKERS, init, { jobTimeoutMs: GAME_TIMEOUT, noMain: true });
    document.body.dataset.mwSite = site.map((c) => c[1]).join(",");
    // A new run began while the workers started: they are not its pool.
    if (gen !== runGen) Engine.close(made);
    else pool = made;
    return made;
  }

  // A worker that has not answered a game in this long is taken for dead (and replaced).
  const GAME_TIMEOUT = 120000;

  // Games `list` through the pool, `lanes` at a time (one per worker; FRAME_READERS on this
  // thread when there are none), so only that many files are read at once. A game whose worker
  // errors, dies or goes silent counts as unreadable; the pool replaces the worker. A new run
  // (`run.dead`) closes the pool, which settles it at once.
  async function viaPool(p, list, step, run) {
    let next = 0;
    const lanes = p.workers.length || FRAME_READERS;
    async function lane() {
      while (next < list.length && !run.dead) {
        const i = list[next++];
        let bytes = null;
        try {
          bytes = await Engine.submit(p, { fn: "mw_analyse_moments", args: [files[i]], out: "bytes" });
        } catch (_) { /* unreadable, or the run was replaced */ }
        if (run.dead) return;
        // A little-endian length, the frames, then the game's moments as JSON.
        if (bytes && bytes.length >= 4) {
          const n = new DataView(bytes.buffer, bytes.byteOffset, 4).getUint32(0, true);
          bytes = bytes.subarray(4, 4 + n).length === n ? (putMoments(i, bytes.subarray(4 + n)), bytes.subarray(4, 4 + n)) : null;
        } else bytes = null;
        if (bytes) putFrames(i, bytes);
        if (!bytes || !bytes.length) frameFailed += 1;
        step();
      }
    }
    await Promise.all(Array.from({ length: lanes }, lane));
  }

  // The player's UTC offset for every day from 2018 to next year (06:00 UTC of each day), so
  // the parser puts games in the player's own months and years. Little-endian i16 minutes.
  let offsetsSet = false;
  function setOffsets() {
    if (offsetsSet) return;
    const DAY = 86400000;
    const first = Date.UTC(2018, 0, 1) / DAY;
    const last = Date.UTC(new Date().getFullYear() + 2, 0, 1) / DAY;
    const bytes = new Uint8Array(2 * (last - first));
    const dv = new DataView(bytes.buffer);
    for (let d = 0; d < last - first; d++) {
      dv.setInt16(2 * d, -new Date((first + d) * DAY + 6 * 3600000).getTimezoneOffset(), true);
    }
    call("mw_set_offsets", [bytes, first], "int");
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
    // the sealed pack opens, or (no game read) goes
    const after = CARDS ? CARDS.afterRead(reveal.stage, view.data && view.data.summary ? view.data.summary.games : 0) : "";
    if (after === "open") openReveal();
    else if (after === "end") endReveal();
    document.body.dataset.mwFiles = String(total);
    document.body.dataset.mwMs = String(Math.round(performance.now() - started));
    framePass();
    upload(gen);
  }

  // A new folder replaces the run: the pool closed (its workers stopped, their script's URL
  // revoked), the parser reset, and everything read so far forgotten.
  async function newRun() {
    runGen += 1;
    if (currentRun) {
      currentRun.dead = true;
      currentRun = null;
    }
    Engine.close(pool);
    pool = null;
    queue.length = 0;
    if (ingesting) {
      try {
        await ingesting;
      } catch (_) { /* the old run's failure */ }
    }
    if (wasm) call("mw_reset", [], "int");
    files.length = 0;
    seen.clear();
    failed = 0;
    frameFailed = 0;
    framing = false;
    frameAgain = false;
    view.data = null;
    view.moments = null;
    view.code = "";
    view.year = 0;
    view.yearPicked = false;
    view.card = 0;
    $("mw-progress").hidden = true;
    for (const k of ["mwMs", "mwFiles", "mwFramesMs", "mwFrameGames", "mwWorkers", "mwModel", "mwSite", "mwNotLoaded"]) delete document.body.dataset[k];
  }

  // The frame pass for the code shown: its games read whole, then the page redrawn.
  let framing = false;
  let frameAgain = false;
  let currentRun = null;
  async function framePass() {
    if (!wasm) return;
    if (framing) {
      frameAgain = true;
      return;
    }
    framing = true;
    const run = { dead: false };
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
      const p = await workers();
      if (run.dead) return;
      used = p.workers.length;
      if (used) {
        await viaPool(p, list, step, run);
        if (run.dead) return;
        $("mw-progress").hidden = true;
      } else {
        // No worker got ready: the frame pass stays off, said in place of the count.
        $("mw-fill").style.width = "0%";
        $("mw-count").textContent = "Not loaded";
        document.body.dataset.mwNotLoaded = "1";
      }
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
      view.moments = bestMoments(view.code);
      draw();
    }
    if (frameAgain) {
      frameAgain = false;
      framePass();
    }
  }

  // ---- the replay collection ------------------------------------------------------------------

  // The box "Analyse only, don't upload": a signed-in player's "Save my replays" sets its first
  // state; signed out, this browser's own last choice. Uploads go only to this site's own
  // routes, and never from the single-file build (no server to send to).
  const ANALYSE_ONLY = $("mw-analyse-only");
  // moonwalk-upload.js rides with the page; the single-file build carries neither it nor a server.
  const UP = typeof MoonwalkUpload === "undefined" ? null : MoonwalkUpload;
  const ONLINE = !!UP && /^https?:$/.test(location.protocol);
  const storage = (() => { try { return window.localStorage; } catch (_) { return null; } })();
  async function fetchAccount() {
    const r = await fetch("/ladder/api/me/save-replays", { credentials: "same-origin", cache: "no-store" });
    return { status: r.status, body: r.ok ? await r.json() : null };
  }
  // Ticked and fixed until the account answers (MoonwalkUpload.initBox).
  const accountReady = ONLINE && ANALYSE_ONLY ? UP.initBox(ANALYSE_ONLY, storage, fetchAccount) : Promise.resolve(null);
  if (ANALYSE_ONLY && !ONLINE) $("mw-notice").hidden = true;

  async function sendJson(path, body) {
    const res = await fetch(path, {
      method: "POST", credentials: "same-origin", headers: { "content-type": "application/json", "x-ab-csrf": "1" },
      body: JSON.stringify(body),
    });
    return res.ok ? res.json() : null;
  }
  const corpusApi = {
    keys: (keys) => sendJson("/v1/corpus/keys", { keys }),
    game: async (key, body) => (await fetch("/v1/corpus/games", {
      method: "POST", credentials: "same-origin", headers: { "x-corpus-key": key, "x-ab-csrf": "1" }, body,
    })).status,
  };

  // The run's eligible games the server does not have yet, one at a time, after the fast pass.
  async function upload(gen) {
    if (!ONLINE || !ANALYSE_ONLY) return;
    await accountReady;
    const stop = () => gen !== runGen || ANALYSE_ONLY.checked;
    if (stop()) return;
    const games = [];
    for (let i = 0; i < files.length; i++) {
      const k = files[i] ? corpusKey(i) : null;
      if (k) games.push({ key: k.key, eligible: k.eligible, body: async () => files[i] });
    }
    const r = await UP.run(games, corpusApi, stop);
    document.body.dataset.mwUploaded = String(r.sent);
    document.body.dataset.mwUploadStop = r.stopped || "";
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
          rankRows(d.characters, (c) => charName(c.id), HAS_ART ? 3 : 5, (c) => art(c.id, "stock", c.costume))];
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
      when: () => !!winOf() || (Array.isArray(view.moments) && view.moments.length > 0),
      win: true,
      card() {
        const ms = Array.isArray(view.moments) ? view.moments : [];
        const w = winOf();
        if (w) {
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
        }
        const top = ms[0];
        const total = ms.reduce((n, x) => n + (x.count || 1), 0);
        const c = [el("div", "mw-label", "Moments · " + yearLabel()), big(num(total), "mw-acc")];
        if (top) c.push(el("div", "mw-label mw-sub", top.label + " · " + day(top.start_at) + " · " + stageName(top.stage)));
        const grid = el("div", "mw-grid mw-small");
        for (const x of ms.slice(1, 5)) grid.append(stat(x.label, day(x.start_at)));
        c.push(grid);
        return c;
      },
      side() {
        const ms = Array.isArray(view.moments) ? view.moments : [];
        if (ms.length) {
          const rows = ms.map((m) => [m.label, num(m.count || 1), day(m.start_at), momentWindow(m)]);
          return [sideHead("Moments", yearLabel()), table(["Moment", "Found", "Date", "Clock"], rows, [1])];
        }
        const w = winOf();
        const rows = MOMENTS.filter(([k]) => w[k]).map(([k, label]) => [label, (k === "swing" ? "+" : "") + pctOf(w[k].p),
          day(w[k].game.startAt), momentClock(w[k])]);
        return [sideHead("Moments", yearLabel()), table(["Moment", "Win%", "Date", "Clock"], rows, [1])];
      },
    },
    {
      label: "Danger",
      when: dangerOf,
      win: true,
      card() {
        const m = dangerOf();
        const c = [el("div", "mw-label", DANGER + " · " + yearLabel()), big(pctOf0(m.danger_time))];
        const grid = el("div", "mw-grid mw-small");
        grid.append(stat("Games", num(m.danger_by_month.reduce((n, r) => n + r.games, 0))),
          stat("Months", num(m.danger_by_month.length)));
        const foot = el("div", "mw-foot");
        foot.append(dangerChart(m.danger_by_month, 360, 170, "mw-danger-side"));
        c.push(grid, foot);
        return c;
      },
      side() {
        return [sideHead("Time in danger", yearLabel()), dangerTable(dangerOf(), "mw-danger-side")];
      },
    },
    {
      label: "Openings",
      when: openingsOf,
      win: true,
      card() {
        const o = openingsOf();
        const c = [el("div", "mw-label", "Openings · " + yearLabel()), big(num(o.n))];
        const grid = el("div", "mw-grid mw-small");
        grid.append(stat("vs expected", overOf(o), "mw-acc"), stat("Avg actual", avgOf(o.actual, o)),
          stat("Avg expected", avgOf(o.expected, o)));
        const foot = el("div", "mw-foot");
        foot.append(openingsBars(o, "mw-openings-side"));
        c.push(grid, foot);
        return c;
      },
      side() {
        return [sideHead("Openings", yearLabel()), openingsTable(openingsOf(), "mw-openings-side")];
      },
    },
    {
      label: "Habits",
      when: habitsOf,
      win: true,
      card() {
        const h = habitsOf();
        const c = [el("div", "mw-label", "Habits · " + yearLabel())];
        const grid = el("div", "mw-grid mw-small mw-grid-3");
        for (const g of HABITS) {
          const top = topHabit(habitRows(h, g));
          grid.append(stat(g.label, top ? top.option : "–"), stat("%", top ? pctOf0(top.p) : "–"),
            stat("Population", top ? pctOf0(top.pop) : "–", "mw-t2"));
        }
        const foot = el("div", "mw-foot");
        foot.append(el("div", "mw-label", pairHead(h)));
        c.push(grid, foot);
        return c;
      },
      side() {
        return [sideHead("Habits", yearLabel()), habitTables(habitsOf(), "mw-habits mw-habits-side")];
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
  const momentWindow = (m) => {
    const a = frameClock(m.from);
    const b = m.to !== null && m.to !== undefined ? frameClock(m.to) : a;
    return a === b ? a : a + "–" + b;
  };
  const momentMatchup = (m) => ({
    character: m.character, costume: m.costume, oppCharacter: m.opp_character, oppCostume: m.opp_costume,
  });
  function connectedMomentBox(m, i) {
    const b = el("div", "mw-moment" + (i === 0 ? " first" : ""));
    const head = el("div", "mw-cm-head");
    const count = m.count || 1;
    head.append(el("span", "mw-label", m.label), el("span", "mw-mono mw-cm-pill", num(count) + " found"));
    b.append(head, display(momentWindow(m), "mw-moment-num" + (i === 0 ? " mw-acc" : "")));
    if (typeof m.character === "number" && typeof m.opp_character === "number") b.append(matchup(momentMatchup(m)));
    const place = [day(m.start_at), typeof m.stage === "number" ? stageName(m.stage) : ""].filter(Boolean).join(" · ");
    const who = [result(m.won), m.opp_code || ""].filter((x) => x && x !== "–").join(" · ");
    b.append(el("div", "mw-label mw-fact-sub", place));
    if (who) b.append(el("div", "mw-label mw-fact-sub", who));
    return b;
  }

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

  const momentClock = (m) => {
    const a = frameClock(m.frame);
    const b = m.toFrame !== null && m.toFrame !== undefined ? frameClock(m.toFrame) : a;
    return a === b ? a : a + "–" + b;
  };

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

  // ---- the site models' year: labelled numbers, labelled bars and tables ----------------------

  // The habit groups in HabitCounts order (crates/stats_engine/src/habits.rs), with the
  // recap's labels.
  const HABITS = [
    { key: "tech", label: "Tech", options: ["In place", "Toward", "Away", "Missed"] },
    { key: "oos", label: "Out of shield", options: ["Jump", "Grab", "Up-B", "Up smash", "Roll", "Spot dodge", "Wavedash"] },
    { key: "ledge", label: "Ledge", options: ["Getup", "Roll", "Jump", "Attack", "Drop"] },
    { key: "getup", label: "Getup", options: ["Stand", "Roll toward", "Roll away", "Attack"] },
  ];
  // The openings ratio needs this much expected damage in all (as the recap's).
  const MIN_EXPECTED = 5;
  const MINUS = "−";
  // The recap's label, joined to the year where a head shows both.
  const DANGER = "Time in danger";
  // A share as whole percents ("–" when missing).
  const pctOf0 = (p) => (typeof p === "number" ? Math.round(p * 100) + "%" : "–");
  const dmg = (d) => num(Math.round(d)) + "%";
  const overOf = (o) => {
    if (!(o.expected >= MIN_EXPECTED)) return "–";
    const v = Math.round((o.actual / o.expected - 1) * 100);
    return (v > 0 ? "+" : v < 0 ? MINUS : "") + Math.abs(v) + "%";
  };

  // The danger chart's bars. A year: its twelve months (an empty month has no bar). All time:
  // every month from the first to the last, or quarters past 24 months, so nothing is dropped;
  // a quarter pools its months by their danger points (as the year's own share).
  function dangerBars(rows) {
    const byMonth = new Map(rows.map((m) => [m.month, m]));
    const bar = (m) => ({ year: m.month.slice(0, 4), label: MONTHS[Number(m.month.slice(5, 7)) - 1], games: m.games, share: m.time_share });
    const empty = (k) => ({ month: k, games: 0, points: 0, time_share: 0 });
    if (view.year) {
      return Array.from({ length: 12 }, (_, i) => {
        const k = view.year + "-" + String(i + 1).padStart(2, "0");
        return bar(byMonth.get(k) || empty(k));
      });
    }
    if (!rows.length) return [];
    const months = [];
    let y = Number(rows[0].month.slice(0, 4)), mo = Number(rows[0].month.slice(5, 7));
    const last = rows[rows.length - 1].month;
    for (let k = rows[0].month; k <= last; k = y + "-" + String(mo).padStart(2, "0")) {
      months.push(byMonth.get(k) || empty(k));
      mo += 1;
      if (mo > 12) {
        mo = 1;
        y += 1;
      }
    }
    if (months.length <= 24) return months.map(bar);
    const quarters = new Map();
    for (const m of months) {
      const k = m.month.slice(0, 4) + "-Q" + (Math.floor((Number(m.month.slice(5, 7)) - 1) / 3) + 1);
      const q = quarters.get(k) || { year: k.slice(0, 4), label: k.slice(5), games: 0, w: 0, over: 0 };
      const w = typeof m.points === "number" ? m.points : m.games;
      q.games += m.games;
      q.w += w;
      q.over += w * m.time_share;
      quarters.set(k, q);
    }
    return [...quarters.values()].map((q) => ({ year: q.year, label: q.label, games: q.games, share: q.w ? q.over / q.w : 0 }));
  }

  // Time in danger as labelled bars: each bar's percent above it, its month (or quarter) below,
  // and in All time the year under the first label of each year. The scale runs to the highest
  // bar rounded up to the next 10%, labelled on the left. Labels are thinned to every n-th bar
  // where they would overlap (every bar's value is in the table, `tableId`).
  function dangerChart(rows, W, H, tableId) {
    const list = dangerBars(rows);
    const left = 34, top = 26, base = H - (view.year ? 28 : 44);
    const attrs = { viewBox: "0 0 " + W + " " + H, class: "mw-wide-chart", role: "img", "aria-label": DANGER };
    if (tableId) attrs["aria-describedby"] = tableId;
    const s = svg("svg", attrs);
    const highest = Math.max(0, ...list.map((b) => (b.games ? b.share : 0)));
    const max = Math.min(1, Math.max(1, Math.ceil(highest * 10 - 1e-6)) / 10);
    for (const f of [0, 0.5, 1]) {
      const y = base - (base - top) * f;
      if (f) s.append(svg("line", { x1: left, y1: y.toFixed(1), x2: W, y2: y.toFixed(1), stroke: "#1b1f24", "stroke-dasharray": "4 6" }));
      s.append(svgText(0, y + 4, pctOf0(max * f), { class: "mw-chart-x", "text-anchor": "start" }));
    }
    s.append(svg("line", { x1: left, y1: base + 0.5, x2: W, y2: base + 0.5, stroke: "#2a3038" }));
    const slot = (W - left) / Math.max(1, list.length), bw = Math.min(54, slot * 0.62);
    // 13px mono text in the chart's units: about 7.8 a character, and a little air.
    const chars = Math.max(4, ...list.map((b) => b.label.length));
    const every = Math.max(1, Math.ceil((chars * 7.8 + 3) / slot));
    let yearShown = "";
    list.forEach((b, i) => {
      const x = left + i * slot + (slot - bw) / 2;
      const hh = b.games ? Math.max(3, ((base - top) * Math.min(b.share, max)) / max) : 0;
      if (hh) s.append(svg("rect", { x: x.toFixed(1), y: (base - hh).toFixed(1), width: bw.toFixed(1), height: hh.toFixed(1), rx: 3, fill: CHART }));
      if (i % every) return;
      if (b.games) s.append(svgText(x + bw / 2, base - hh - 7, pctOf0(b.share), { class: "mw-chart-n" }));
      s.append(svgText(x + bw / 2, base + 19, b.label, { class: "mw-chart-x" }));
      if (!view.year && b.year !== yearShown) {
        s.append(svgText(x + bw / 2, base + 35, b.year, { class: "mw-chart-x" }));
        yearShown = b.year;
      }
    });
    return s;
  }

  function dangerTable(m, id) {
    const t = table(["Month", "Games", "Time in danger"],
      m.danger_by_month.map((r) => [monthLabel(r.month), num(r.games), pctOf0(r.time_share)]), [1, 2]);
    if (id) t.id = id;
    return t;
  }

  // A table too wide for a phone scrolls sideways in a box a keyboard can reach.
  function scrollBox(t, label) {
    const box = el("div", "mw-scroll");
    box.tabIndex = 0;
    box.setAttribute("role", "region");
    box.setAttribute("aria-label", label);
    box.append(t);
    return box;
  }

  // Per opening: the year's sums over its openings.
  const avgOf = (sum, o) => (o.n ? (sum / o.n).toFixed(1) + "%" : "–");

  function openingsTable(o, id) {
    const t = table(["Openings", "vs expected", "Avg actual", "Avg expected", "Actual", "Expected"],
      [[num(o.n), overOf(o), avgOf(o.actual, o), avgOf(o.expected, o), dmg(o.actual), dmg(o.expected)]], [0, 1, 2, 3, 4, 5]);
    if (id) t.id = id;
    return scrollBox(t, "Openings");
  }

  // Actual against expected damage per opening as two labelled bars (name and value in text;
  // the tracks are drawing only, the numbers also in the table `tableId`).
  function openingsBars(o, tableId) {
    const box = el("div", "mw-wrank mw-obars");
    if (tableId) box.setAttribute("aria-describedby", tableId);
    const top = Math.max(o.actual, o.expected, 1e-9);
    [["Avg actual", o.actual, true], ["Avg expected", o.expected, false]].forEach(([label, v, hot]) => {
      const row = el("div", "mw-wrank-row" + (hot ? " first" : ""));
      const track = el("div", "mw-wrank-track");
      track.setAttribute("aria-hidden", "true");
      const fill = el("div", "mw-wrank-fill" + (hot ? "" : " mw-fill-exp"));
      fill.style.width = ((100 * Math.max(0, v)) / top).toFixed(1) + "%";
      track.append(fill);
      row.append(el("div", "mw-wrank-name", label), track, el("span", "mw-mono mw-wrank-n", avgOf(v, o)));
      box.append(row);
    });
    return box;
  }

  // The pair the population is of, as characters: "Population · Fox vs Marth".
  function pairHead(h) {
    const a = INTERNAL.indexOf(h.pair[0]), b = INTERNAL.indexOf(h.pair[1]);
    return "Population · " + (a >= 0 && b >= 0 ? charName(a) + " vs " + charName(b) : "–");
  }

  // A group's most chosen option.
  const topHabit = (rows) => rows.reduce((b, r) => (r.p !== null && (!b || r.p > b.p) ? r : b), null);

  // One group's rows: the option, its share pulled towards the population (the year's), its
  // count, and the population's own share (null without the habits table).
  function habitRows(h, g) {
    const s = h.splits && h.splits[g.key];
    const q = h.pop && h.pop[g.key];
    const c = (h.counts && h.counts[g.key]) || [];
    return g.options.map((option, i) => ({
      option,
      p: Array.isArray(s) && typeof s[i] === "number" ? s[i] : null,
      n: typeof c[i] === "number" ? c[i] : 0,
      pop: Array.isArray(q) && typeof q[i] === "number" ? q[i] : null,
    }));
  }

  // The four groups' tables: option, %, n and, with the habits table, Population.
  function habitTables(h, cls) {
    const grid = el("div", cls);
    const withPop = !!h.pop;
    if (withPop) grid.append(el("div", "mw-label mw-hpair", pairHead(h)));
    for (const g of HABITS) {
      const rows = habitRows(h, g);
      const top = topHabit(rows);
      const t = el("table", "mw-table mw-htable");
      const tr = el("tr");
      const head = [g.label, "%", "n"];
      if (withPop) head.push("Population");
      head.forEach((x, i) => tr.append(el("th", i ? "n" : null, x)));
      const thead = el("thead");
      thead.append(tr);
      const tb = el("tbody");
      for (const r of rows) {
        // The top option: accent colour and bold (a second cue besides colour).
        const row = el("tr", r === top ? "mw-top" : null);
        row.append(el("td", null, r.option), el("td", "n" + (r === top ? " mw-acc" : ""), r.p === null ? "–" : pctOf0(r.p)),
          el("td", "n", num(r.n)));
        if (withPop) row.append(el("td", "n mw-t2", r.pop === null ? "–" : pctOf0(r.pop)));
        tb.append(row);
      }
      t.append(thead, tb);
      const box = scrollBox(t, g.label);
      box.classList.add("mw-hgroup");
      grid.append(box);
    }
    return grid;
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
    { id: "moments", label: "Moments", when: () => !!winOf() || (Array.isArray(view.moments) && view.moments.length > 0) },
    { id: "danger", label: "Danger", when: dangerOf },
    { id: "openings", label: "Openings", when: openingsOf },
    { id: "habits", label: "Habits", when: habitsOf },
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
  function facts(list, cls) {
    const row = el("div", "mw-facts" + (cls ? " " + cls : ""));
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
          panelHead("Monthly games · " + yearLabel(), num(d.games)),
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
            ["Best month", best ? rate(best) : "–", best ? monthLabel(best.month) + " · " + best.wins + "–" + best.losses : "", "mw-acc"],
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
        const ms = Array.isArray(view.moments) ? view.moments : [];
        const w = winOf();
        const out = [];
        if (ms.length) {
          const total = ms.reduce((n, m) => n + (m.count || 1), 0);
          const grid = el("div", "mw-moments");
          ms.forEach((m, i) => grid.append(connectedMomentBox(m, i)));
          out.push(panelHead("Moments · " + yearLabel(), num(total) + " found"), grid);
        }
        if (w) {
          const grid = el("div", "mw-moments");
          for (const [k, label] of MOMENTS) grid.append(momentBox(k, label, w[k]));
          if (!ms.length) out.push(panelHead("Moments · " + yearLabel(), num(w.games) + " games"));
          out.push(grid, el("div", "mw-label mw-moments-sub", "Avg low"), lowMonths(w));
        }
        return out;
      },
      table() {
        const ms = Array.isArray(view.moments) ? view.moments : [];
        const w = winOf();
        const out = [];
        if (ms.length) {
          const t = table(["Moment", "Found", "Character", "Vs", "Opponent", "Stage", "Clock", "Date", "Result"],
            ms.map((m) => [
              m.label,
              num(m.count || 1),
              typeof m.character === "number" ? charName(m.character) : "–",
              typeof m.opp_character === "number" ? charName(m.opp_character) : "–",
              m.opp_code || "–",
              typeof m.stage === "number" ? stageName(m.stage) : "–",
              momentWindow(m),
              day(m.start_at),
              result(m.won),
            ]), [1]);
          t.querySelectorAll("tbody tr").forEach((tr, i) => {
            const m = ms[i];
            if (typeof m.character === "number") {
              const pic = art(m.character, "stock", m.costume || 0);
              if (pic) tr.children[2].prepend(pic);
            }
            if (typeof m.opp_character === "number") {
              const pic = art(m.opp_character, "stock", m.opp_costume || 0);
              if (pic) tr.children[3].prepend(pic);
            }
          });
          out.push(t);
        }
        if (w) {
          const months = table(["Month", "Games", "Avg low"], w.months.map((m) => [monthLabel(m.month), num(m.games), pctOf(m.avgLow)]), [1, 2]);
          out.push(momentsTable(w), months);
        }
        return out;
      },
      win: () => true,
    },
    danger: {
      panel() {
        const m = dangerOf();
        const rows = m.danger_by_month;
        const most = rows.reduce((b, r) => (!b || r.time_share > b.time_share ? r : b), null);
        const least = rows.reduce((b, r) => (!b || r.time_share < b.time_share ? r : b), null);
        return [
          panelHead(DANGER + " · " + yearLabel(), num(rows.reduce((n, r) => n + r.games, 0)) + " games"),
          dangerChart(rows, 900, 300, "mw-danger-desk"),
          facts([
            ["Time in danger", pctOf0(m.danger_time), yearLabel(), "mw-acc"],
            ["Highest", most ? pctOf0(most.time_share) : "–", most ? monthLabel(most.month) : ""],
            ["Lowest", least ? pctOf0(least.time_share) : "–", least ? monthLabel(least.month) : ""],
          ]),
        ];
      },
      table() {
        return dangerTable(dangerOf(), "mw-danger-desk");
      },
      win: () => true,
    },
    openings: {
      panel() {
        const o = openingsOf();
        return [
          panelHead("Openings · " + yearLabel(), num(o.n)),
          openingsBars(o, "mw-openings-desk"),
          facts([
            ["Openings", num(o.n), ""],
            ["vs expected", overOf(o), "", "mw-acc"],
            ["Avg actual", avgOf(o.actual, o), dmg(o.actual)],
            ["Avg expected", avgOf(o.expected, o), dmg(o.expected)],
          ], "mw-facts-4"),
        ];
      },
      table() {
        return openingsTable(openingsOf(), "mw-openings-desk");
      },
      win: () => true,
    },
    habits: {
      panel() {
        return [panelHead("Habits · " + yearLabel()), habitTables(habitsOf(), "mw-habits")];
      },
      table() {
        const h = habitsOf();
        const sum = (g) => num(((h.counts && h.counts[g.key]) || []).reduce((a, x) => a + x, 0));
        return table(HABITS.map((g) => g.label), [HABITS.map(sum)], HABITS.map((_, i) => i));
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
    const ms = view.moments || [];
    if (ms.length) {
      const box = sideBox("mw-side-moments");
      const head = el("div", "mw-side-moments-head");
      const openTab = () => {
        const idx = tabs().findIndex((t) => t.id === "moments");
        if (idx >= 0) goTab(idx);
      };
      const more = el("button", "mw-link-btn", "Open tab ▸");
      more.type = "button";
      more.addEventListener("click", openTab);
      head.append(el("div", "mw-label", "Moments"), more);
      box.append(head);
      for (const m of ms) {
        const row = el("button", "mw-side-moment");
        row.type = "button";
        row.addEventListener("click", openTab);
        row.append(el("span", null, m.label), el("span", "mw-mono mw-t2", momentWindow(m) + " · " + day(m.start_at)));
        box.append(row);
      }
      out.push(box);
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
    // The site's faces: Barlow Condensed 700 for values, Hasklig 500 for labels, Inter 600.
    const face = (token) => getComputedStyle(document.body).getPropertyValue(token).trim();
    const DISPLAY = face("--f-display"), MONO = face("--f-mono"), TEXT = face("--f-sans");
    try {
      await Promise.all([
        document.fonts.load('700 100px "Barlow Condensed"'),
        document.fonts.load("500 26px Hasklig"),
        document.fonts.load("600 28px Inter"),
      ]);
    } catch (_) { /* system fonts then */ }
    g.fillStyle = "#0a0c0e";
    g.fillRect(0, 0, W, H);
    const label = (t, x, y, color, align) => {
      g.font = "500 26px " + MONO;
      g.fillStyle = color || "#6b7480";
      g.textAlign = align || "left";
      if ("letterSpacing" in g) g.letterSpacing = "4px";
      g.fillText(t.toUpperCase(), x, y);
      if ("letterSpacing" in g) g.letterSpacing = "0px";
    };
    const value = (t, x, y, size, color, align) => {
      g.font = "700 " + size + "px " + DISPLAY;
      g.fillStyle = color || "#e9edf5";
      g.textAlign = align || "left";
      g.fillText(t.toUpperCase(), x, y);
    };
    const fit = (t, size, max) => {
      g.font = "700 " + size + "px " + DISPLAY;
      t = t.toUpperCase();
      while (size > 20 && g.measureText(t).width > max) {
        size -= 2;
        g.font = "700 " + size + "px " + DISPLAY;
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
        g.font = "500 18px " + MONO;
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
      g.font = "600 28px " + TEXT;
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

  // ---- the Moonwalk pack -----------------------------------------------------------------------

  // moonwalk-cards.js (`MoonwalkCards`): on the site, ahead of this script. The single-file build
  // has no pack and no cards: its Share draws the plain image above.
  const CARDS = typeof MoonwalkCards === "undefined" ? null : MoonwalkCards;
  // stage: "" (off), "sealed" (the folder is being read), "opening", "open" (cards peeling),
  // "studio" (the cover and its styles).
  const reveal = { stage: "", sealed: null, sealing: null, pack: null, vm: null, pics: null, covers: {}, drawing: {}, style: "a", hand: [], gen: 0 };
  const still = () => matchMedia("(prefers-reduced-motion: reduce)").matches;
  // The year the pack names before the folder is read: the newest year among the files' dates,
  // the current one when it has any (the year the page then opens on, but for odd clocks).
  function guessYear(list) {
    const now = new Date().getFullYear();
    let best = 0;
    for (const f of list) {
      const y = f.lastModified ? new Date(f.lastModified).getFullYear() : 0;
      if (y === now) return now;
      if (y > best && y < now) best = y;
    }
    return best || now;
  }

  function flatPack(year) {
    const w = el("div", "mw-pack-flat");
    w.append(el("b", null, "MOONWALK"), el("b", null, String(year)));
    $("mw-pack").append(w);
  }

  // The sealed pack goes up as soon as a folder is picked; the folder is read meanwhile.
  function startReveal(year) {
    if (!CARDS) return;
    const gen = ++reveal.gen;
    reveal.stage = "sealed";
    reveal.year = year;
    document.body.classList.add("mw-revealing");
    $("mw-reveal").hidden = false;
    $("mw-pack").hidden = false;
    $("mw-studio").hidden = true;
    $("mw-picks").hidden = true;
    $("mw-cover-share").hidden = true;
    $("mw-cover-download").hidden = true;
    $("mw-pack-guard").hidden = false;
    $("mw-skip").textContent = "Skip ▸";
    if (still()) {
      flatPack(year);
      return;
    }
    // (kept while it loads: a folder read before it is up still opens through it)
    reveal.sealing = CARDS.sealed($("mw-pack"), year).then((h) => {
      if (gen !== reveal.gen || (reveal.stage !== "sealed" && reveal.stage !== "opening")) h.destroy();
      else reveal.sealed = h;
    }, () => {
      if (gen === reveal.gen && (reveal.stage === "sealed" || reveal.stage === "opening")) flatPack(year);
    }).finally(() => {
      if (gen === reveal.gen) reveal.sealing = null;
    });
  }

  // The picture of a character for the cards (an image of the page's, or null).
  const cardArt = (id, costume, kind) => art(id, kind, costume);

  // The fast pass is done: the faces drawn, then the pack opens (the frame pass runs on in its
  // workers meanwhile).
  async function openReveal() {
    if (reveal.stage !== "sealed" || !view.data) return;
    const gen = reveal.gen;
    reveal.stage = "opening";
    let faces;
    try {
      reveal.vm = CARDS.model(view.data.summary, view.year, charName, stageName);
      reveal.pics = await CARDS.pictures(reveal.vm, cardArt, stageArt);
      reveal.covers = {};
      reveal.drawing = {};
      reveal.style = "a";
      const coverA = await CARDS.cover("a", reveal.vm, reveal.pics);
      reveal.covers.a = coverA;
      reveal.hand = await CARDS.faces(reveal.vm, reveal.pics);
      faces = reveal.hand.map((h) => h.canvas).concat(CARDS.coverFace(coverA, reveal.vm));
    } catch (_) {
      if (gen === reveal.gen) endReveal();
      return;
    }
    if (gen !== reveal.gen) return;
    const old = await CARDS.sealedNow(reveal);
    if (gen !== reveal.gen) return;
    if (!old) {
      studio();
      return;
    }
    let pack = null;
    try {
      pack = await CARDS.open($("mw-pack"), faces, String(view.year || reveal.vm.year), () => {
        // the opened pack draws: the sealed one goes
        if (reveal.sealed) {
          reveal.sealed.destroy();
          reveal.sealed = null;
        }
        if (pack) pack.canvas.classList.remove("mw-under");
      }, () => {
        if (gen === reveal.gen && reveal.stage === "open") studio();
      });
    } catch (_) {
      if (gen === reveal.gen) studio();
      return;
    }
    if (gen !== reveal.gen) {
      pack.destroy();
      return;
    }
    reveal.pack = pack;
    reveal.stage = "open";
    $("mw-pack-guard").hidden = true;
  }

  function stopPacks() {
    for (const k of ["sealed", "pack"]) {
      const h = reveal[k];
      reveal[k] = null;
      // a pack's onDone fires inside its own frame: freed once that frame has returned
      if (h) setTimeout(() => h.destroy(), 0);
    }
    $("mw-pack").replaceChildren($("mw-pack-guard"));
  }

  // The cover studio: the cover in its style, A–D, Share and Download, the highlights beside it.
  async function studio() {
    stopPacks();
    reveal.stage = "studio";
    $("mw-pack").hidden = true;
    $("mw-studio").hidden = false;
    $("mw-skip").textContent = "Close";
    $("mw-cover-share").hidden = false;
    $("mw-cover-download").hidden = false;
    const picks = $("mw-picks");
    picks.replaceChildren(...CARDS.STYLES.map((k) => {
      const b = el("button", "mw-btn");
      const sw = el("span", "mw-swatch");
      sw.dataset.style = k;
      sw.setAttribute("aria-hidden", "true");
      b.append(sw, k.toUpperCase());
      b.type = "button";
      b.dataset.style = k;
      b.setAttribute("aria-pressed", String(k === reveal.style));
      b.addEventListener("click", () => pickStyle(k));
      return b;
    }));
    picks.hidden = false;
    $("mw-hand").replaceChildren(...reveal.hand.map((h) => h.canvas));
    await pickStyle(reveal.style);
  }

  // A style's cover: drawn once, and a drawing under way is shared (never drawn twice at once).
  function coverOf(style) {
    if (reveal.covers[style]) return Promise.resolve(reveal.covers[style]);
    if (!reveal.drawing[style]) {
      const gen = reveal.gen, vm = reveal.vm, pics = reveal.pics, drawing = reveal.drawing;
      drawing[style] = CARDS.cover(style, vm, pics).then((cv) => {
        if (gen === reveal.gen) reveal.covers[style] = cv;
        return cv;
      }).finally(() => {
        delete drawing[style];
      });
    }
    return reveal.drawing[style];
  }

  const pressed = (style) => {
    for (const b of $("mw-picks").children) b.setAttribute("aria-pressed", String(b.dataset.style === style));
  };
  async function pickStyle(style) {
    const gen = reveal.gen, was = reveal.style;
    reveal.style = style;
    pressed(style);
    let cv;
    try {
      cv = await coverOf(style);
    } catch (_) {
      // not drawn: the cover shown stays, and so does its button
      if (gen === reveal.gen && reveal.style === style) {
        reveal.style = was;
        pressed(was);
      }
      return;
    }
    if (gen !== reveal.gen || reveal.style !== style) return;
    $("mw-cover").replaceChildren(cv);
    // the other styles drawn once the page is idle, one at a time, until the studio closes
    later(gen);
  }
  const idle = (f) => (window.requestIdleCallback ? requestIdleCallback(f, { timeout: 2000 }) : setTimeout(f, 200));
  function later(gen) {
    idle(async () => {
      if (gen !== reveal.gen || reveal.stage !== "studio") return;
      const k = CARDS.STYLES.find((s) => !reveal.covers[s] && !reveal.drawing[s]);
      if (!k) return;
      await coverOf(k).catch(() => null);
      later(gen);
    });
  }

  // Back to the year's screens (Skip, Close, or a new folder).
  function endReveal() {
    reveal.gen += 1;
    reveal.stage = "";
    stopPacks();
    $("mw-reveal").hidden = true;
    $("mw-pack").replaceChildren($("mw-pack-guard"));
    document.body.classList.remove("mw-revealing");
    // the cards' canvases and pictures let go (megabytes each)
    reveal.sealing = null;
    reveal.vm = null;
    reveal.pics = null;
    reveal.covers = {};
    reveal.drawing = {};
    reveal.hand = [];
    $("mw-cover").replaceChildren();
    $("mw-hand").replaceChildren();
    if (view.data) draw();
    else if (!busy && !files.length) $("mw-drop").hidden = false;
  }

  // The stats screens' Share: the studio for the code and year shown, without the pack.
  async function openStudio() {
    if (!view.data) return;
    if (reveal.stage) endReveal();
    const gen = ++reveal.gen;
    // "opening" while the cards are drawn: Escape closes, and nothing of a last studio shows
    reveal.stage = "opening";
    document.body.classList.add("mw-revealing");
    $("mw-reveal").hidden = false;
    $("mw-pack").hidden = true;
    $("mw-studio").hidden = true;
    $("mw-picks").hidden = true;
    $("mw-cover-share").hidden = true;
    $("mw-cover-download").hidden = true;
    $("mw-skip").textContent = "Close";
    try {
      reveal.vm = CARDS.model(view.data.summary, view.year, charName, stageName);
      reveal.covers = {};
      reveal.drawing = {};
      reveal.style = "a";
      reveal.pics = await CARDS.pictures(reveal.vm, cardArt, stageArt);
      if (gen !== reveal.gen) return;
      reveal.hand = await CARDS.faces(reveal.vm, reveal.pics);
      if (gen !== reveal.gen) return;
      await studio();
    } catch (_) {
      if (gen === reveal.gen) endReveal();
    }
  }

  const coverShown = () => reveal.covers[reveal.style];
  $("mw-cover-share").addEventListener("click", () => coverShown() && CARDS.share(coverShown(), reveal.vm, reveal.style));
  $("mw-cover-download").addEventListener("click", () => coverShown() && CARDS.download(coverShown(), reveal.vm, reveal.style));
  $("mw-skip").addEventListener("click", endReveal);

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
    if (reveal.stage) endReveal();
    if (busy || view.data || files.length) await newRun();
    const list = (await getList()).filter(isReplay);
    if (list.length) startReveal(guessYear(list));
    ingest(list);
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
  $("mw-share").addEventListener("click", () => (CARDS ? openStudio() : share()));
  document.addEventListener("keydown", (e) => {
    if (reveal.stage) {
      // Space, → and Enter show the next card (the opener's own keys are off on this page).
      if (reveal.pack && reveal.stage === "open" && !e.target.closest("a,button,input,select") &&
        (e.key === " " || e.key === "ArrowRight" || e.key === "Enter")) {
        e.preventDefault();
        reveal.pack.next();
      } else if (e.key === "Escape") endReveal();
      return;
    }
    if (!view.data || e.altKey || e.ctrlKey || e.metaKey) return;
    if (e.target && /^(SELECT|INPUT|TEXTAREA)$/.test(e.target.tagName)) return;
    if (!view.data) return;
    const step = e.key === "ArrowLeft" ? -1 : e.key === "ArrowRight" ? 1 : 0;
    if (!step) return;
    if (WIDE.matches) goTab(tabIndex() + step);
    else go(view.card + step);
  });
})();
