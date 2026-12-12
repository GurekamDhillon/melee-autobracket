// The stream page: the organiser's stream in a frame (its origin alone is allowed by this
// page's CSP; the URL arrives as JSON, never in the HTML) or the off-air card; the sets being
// played (the server's live stats, /v1/live/stats, and the running brackets' ready sets) and
// what is up next; and the live desk: one game's win% bar and line with its swings, danger and
// openings, computed on the server from the live relay (/v1/live/{event}/{set}/stats). Numbers
// only come from the server's models; a model the server does not have shows as off.
(function () {
  const EVENTS_MS = 10000;
  const LIVE_MS = 1000;
  const SET_MS = 30000;
  const POP_MS = 6000;
  const POP_GAP_MS = 500;
  const MIN_SWING = 0.15;
  const { el, getJson, liveSetLines, knownTime, fmtWhen, stat, errorLabel, eventHref, art } = AB;
  const $ = (id) => document.getElementById(id);
  const dash = "–";
  const NS = $("chart").namespaceURI;
  const svgEl = (tag, attrs) => {
    const n = document.createElementNS(NS, tag);
    for (const [k, v] of Object.entries(attrs || {})) n.setAttribute(k, String(v));
    return n;
  };
  const pct = (p) => Math.round(p * 100) + "%";
  const clock = (frame) => {
    if (typeof frame !== "number" || frame < 0) return "0:00";
    const s = Math.floor(frame / 60);
    return Math.floor(s / 60) + ":" + String(s % 60).padStart(2, "0");
  };
  const keyOf = (e, s) => e + "/" + s;

  // ---- the screen: the stream when a set is live (or asked for), else the off-air card ----

  const player = $("player");
  const cover = $("cover");
  let sources = [];
  let source = 0;
  let onAir = false;
  let forced = false;
  player.addEventListener("load", () => {
    if (player.hasAttribute("src")) cover.hidden = true;
  });

  const streamUrl = () => (sources[source] ? sources[source].url : null);

  function showFrame() {
    const url = streamUrl();
    const show = url !== null && (onAir || forced);
    if (show && player.getAttribute("src") !== url) {
      player.src = url;
      cover.hidden = false;
    }
    if (!show) {
      player.removeAttribute("src");
      cover.hidden = true;
    }
    player.hidden = !show;
    $("offair").hidden = show;
    $("try").hidden = url === null || show;
    const live = onAir && url !== null;
    $("air").textContent = live ? "On air" : "Off air";
    $("air").classList.toggle("ld-acc", live);
  }

  // A source's label from its host: the switch is for a Twitch and a YouTube source side by side.
  function labelOf(url) {
    try {
      const h = new URL(url).hostname.replace(/^www\./, "");
      if (/(^|\.)twitch\.tv$/.test(h)) return "Twitch";
      if (/(^|\.)(youtube\.com|youtu\.be)$/.test(h)) return "YouTube";
      return h;
    } catch (_) {
      return "Stream";
    }
  }

  // The source switch: drawn only when the server lists more than one source (`sources`, a later
  // addition to /v1/stream; today it sends one `url`, so the switch stays hidden).
  function drawSources() {
    const box = $("sources");
    box.replaceChildren(...sources.map((s, i) => {
      const b = el("button");
      b.type = "button";
      b.append(el("i", null, s.label));
      b.setAttribute("aria-pressed", String(i === source));
      b.addEventListener("click", () => {
        source = i;
        drawSources();
        showFrame();
      });
      return b;
    }));
    box.hidden = sources.length < 2;
  }

  function showStream(info) {
    const list = info && Array.isArray(info.sources) ? info.sources : info && info.url ? [{ url: info.url }] : [];
    sources = list.filter((s) => s && typeof s.url === "string")
      .map((s) => ({ url: s.url, label: typeof s.label === "string" ? s.label : labelOf(s.url) }));
    if (!sources.length) {
      $("no-stream").textContent = "No stream";
      $("no-stream").hidden = false;
    } else {
      $("open-link").href = sources[0].url;
      $("open-link").hidden = false;
    }
    drawSources();
    showFrame();
  }

  $("try").addEventListener("click", () => {
    forced = true;
    showFrame();
    player.focus();
  });

  getJson("/v1/stream").then(showStream, (err) => {
    $("no-stream").textContent = errorLabel(err);
    $("no-stream").hidden = false;
  });

  // The off-air card's clock: the viewer's time.
  function tickClock() {
    const d = new Date();
    $("clock").textContent = [d.getHours(), d.getMinutes(), d.getSeconds()].map((n) => String(n).padStart(2, "0")).join(":");
  }
  tickClock();
  setInterval(tickClock, 1000);

  // ---- who is playing: names per relay set ----------------------------------------------

  // Bracket sets from the running events (by "event/set"): names, round, score, link.
  let bracket = new Map();
  // Ladder sets (the ladder's live sets and the demo's replays), by set id: the set's JSON.
  const ladderSets = new Map();

  async function ladderSet(id) {
    const c = ladderSets.get(id);
    if (c && (c.pending || Date.now() - c.at < SET_MS)) return c.set;
    ladderSets.set(id, { pending: true, set: c ? c.set : null, at: 0 });
    try {
      const set = await getJson("/ladder/api/sets/" + encodeURIComponent(id));
      ladderSets.set(id, { set, at: Date.now() });
      return set;
    } catch (_) {
      ladderSets.set(id, { set: null, at: Date.now() });
      return null;
    }
  }

  // A relay line's names, by port order (the stats' players are lower port first), its score,
  // its labels and its link.
  function meta(line) {
    const key = keyOf(line.event_id, line.set_id);
    const chars = line.players.map((p) => p.char);
    if (line.ladder) {
      const c = ladderSets.get(line.set_id);
      if (!c || (!c.pending && Date.now() - c.at >= SET_MS)) ladderSet(line.set_id).then(() => { drawn = ""; });
      const set = c && c.set;
      const names = ["P" + line.players[0].port, "P" + line.players[1].port];
      let wins = [0, 0];
      let flip = false;
      if (set) {
        const games = Array.isArray(set.games) ? set.games : [];
        const g = games.find((x) => x.game_no === line.game_no) || games[0];
        if (g && g.char_a !== g.char_b && chars[0] === g.char_b && chars[1] === g.char_a) flip = true;
        const sides = [set.a, set.b];
        if (flip) sides.reverse();
        sides.forEach((s, i) => { if (s && s.name) names[i] = s.name; });
        // A replay counts the games before the one being shown; a live set has its own score.
        if (line.replay) {
          for (const x of games) {
            if (x.state === "counted" && x.game_no < line.game_no && (x.winner === 0 || x.winner === 1)) wins[x.winner] += 1;
          }
        } else if (Array.isArray(set.wins)) {
          wins = set.wins.slice();
        }
        if (flip) wins.reverse();
      }
      return { key, names, wins, label: "Ladder #" + line.set_id, href: "/ladder/sets/" + encodeURIComponent(line.set_id),
        hrefs: set ? (flip ? [set.b, set.a] : [set.a, set.b]).map((s) => s ? "/ladder/players/" + encodeURIComponent(s.account_id) : null) : [null, null] };
    }
    const b = bracket.get(key);
    if (b) {
      return { key, names: [b.line.a, b.line.b], wins: b.line.score.slice(), label: b.ev.name + " · " + b.line.round,
        href: eventHref(b.ev.id) + "#set-" + b.line.id, hrefs: [AB.playerHref(b.line.a), AB.playerHref(b.line.b)] };
    }
    return { key, names: ["P" + line.players[0].port, "P" + line.players[1].port], wins: [0, 0], label: "Set " + line.set_id,
      href: "/live/" + line.event_id + "/" + line.set_id, hrefs: [null, null] };
  }

  // Stocks: the pack's icon for each one left, faded for each one lost (four to a game).
  function stocks(p, host) {
    const n = Math.max(0, Math.min(4, p.stocks | 0));
    const max = Math.max(4, n);
    const out = [];
    for (let i = 0; i < max; i++) {
      const icon = art([p.char, p.costume], "stock");
      const node = icon || el("i", "bc-pip");
      if (icon) icon.addEventListener("error", () => icon.replaceWith(el("i", "bc-pip" + (i >= n ? " gone" : ""))));
      if (i >= n) node.classList.add("gone");
      out.push(node);
    }
    host.replaceChildren(...out);
    host.setAttribute("role", "img");
    host.setAttribute("aria-label", AB.charName(p.char) + " · " + n);
  }

  // ---- the rail ------------------------------------------------------------------------------

  let lines = [];
  let readySets = [];
  let queue = [];
  let featured = null;
  let picked = location.hash.match(/^#(-?\d+)\/(\d+)$/) ? location.hash.slice(1) : null;
  let drawn = "";

  function pick(key) {
    picked = key;
    history.replaceState(null, "", "#" + key);
    drawn = "";
    drawRail();
    pollSet();
  }

  function liveCard(line) {
    const m = meta(line);
    const li = el("li", "sd-card");
    li.tabIndex = 0;
    li.setAttribute("aria-current", String(featured === m.key));
    li.setAttribute("aria-label", m.names.join(", "));
    li.addEventListener("click", (e) => { if (!e.target.closest("a")) pick(m.key); });
    li.addEventListener("keydown", (e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); pick(m.key); } });
    const top = el("div", "sd-card-top");
    const tag = el("span", "sd-live" + (line.replay ? " rp" : ""));
    tag.append(el("i", null, line.replay ? "Replay" : line.ended ? "Ended" : "Live"));
    const go = el("a", "sd-card-go", "Set ▸");
    go.href = m.href;
    top.append(tag, el("span", "t-label", m.label + " · G" + line.game_no), go);
    li.append(top);
    const p0 = typeof line.win_now === "number" ? line.win_now : null;
    line.players.forEach((p, i) => {
      const row = el("div", "sd-card-row" + (p0 !== null && (i === 0 ? p0 > 0.5 : p0 < 0.5) ? " lead" : ""));
      const who = el("span", "who");
      who.append(el("b", null, String(m.wins[i])), m.names[i]);
      const st = el("span", "sd-stocks");
      stocks(p, st);
      row.append(who, st, el("span", "pct", Math.floor(p.percent) + "%"));
      li.append(row);
    });
    const bar = el("div", "sd-card-bar");
    const fill = el("i");
    fill.style.width = (p0 === null ? 50 : p0 * 100).toFixed(1) + "%";
    if (p0 === null) bar.style.opacity = "0.35";
    bar.append(fill);
    li.append(bar);
    return li;
  }

  // A bracket set being played with no game on the relay: names and games won.
  function readyCard(r) {
    const li = el("li", "sd-card");
    const top = el("div", "sd-card-top");
    const tag = el("span", "sd-live");
    tag.append(el("i", null, "Live"));
    const go = el("a", "sd-card-go", "Set ▸");
    go.href = eventHref(r.ev.id) + "#set-" + r.line.id;
    top.append(tag, el("span", "t-label", r.ev.name + " · " + r.line.round), go);
    li.append(top);
    [r.line.a, r.line.b].forEach((name, i) => {
      const row = el("div", "sd-card-row");
      const who = el("span", "who");
      who.append(el("b", null, String(r.line.score[i])), name);
      row.append(who, el("span"), el("span", "pct", dash));
      li.append(row);
    });
    li.setAttribute("aria-label", r.line.words);
    li.addEventListener("click", (e) => { if (!e.target.closest("a")) location.href = go.href; });
    return li;
  }

  function drawRail() {
    const keys = new Set(lines.map((l) => keyOf(l.event_id, l.set_id)));
    // The featured game: the one picked while it is on the relay, else the first live one.
    const pickedOn = picked && keys.has(picked) ? picked : null;
    const first = lines.find((l) => !l.ended) || lines[0] || null;
    featured = pickedOn || (first ? keyOf(first.event_id, first.set_id) : null);
    const ready = readySets.filter((r) => !keys.has(keyOf(r.ev.id, r.line.id)));
    const cards = lines.map(liveCard).concat(ready.map(readyCard));
    const now = $("now");
    now.replaceChildren(...(cards.length ? cards : [el("li", "sd-empty", dash)]));
    $("now-n").textContent = String(cards.length);
    $("queue").replaceChildren(...(queue.length ? queue.map((ev, i) => {
      const li = el("li");
      const who = el("a", "who", ev.name);
      who.href = eventHref(ev.id);
      li.append(el("span", "n", String(i + 1)), who,
        el("span", "when", (knownTime(ev.starts_at) ? fmtWhen(ev.starts_at).rel : dash) + " · " + (ev.entrants || 0)));
      return li;
    }) : [el("li", "sd-empty", dash)]));
    $("next-n").textContent = String(queue.length);
    const liveCount = lines.filter((l) => !l.ended).length + ready.length;
    onAir = liveCount > 0;
    showFrame();
    $("ld-stats").replaceChildren(stat("Live sets", String(liveCount), liveCount ? "ld-acc" : null), stat("Up next", String(queue.length)));
    const firstEv = readySets[0] && readySets[0].ev;
    const target = firstEv ? firstEv.id : queue.length ? queue[0].id : null;
    $("bracket-link").hidden = target === null;
    if (target !== null) $("bracket-link").href = eventHref(target);
  }

  // ---- the desk: the featured game ----------------------------------------------------------

  let full = null;
  let fullKey = null;
  const seenSwings = new Set();
  let swingsPrimed = null;
  const popQueue = [];
  let popBusy = false;
  let lastOpenings = new Set();

  function popNext() {
    const s = popQueue.shift();
    const pop = $("pop");
    if (!s) {
      popBusy = false;
      return;
    }
    popBusy = true;
    $("pop-delta").textContent = "+" + Math.round(s.delta * 100) + "%";
    $("pop-who").textContent = s.name;
    $("pop-kind").textContent = s.kind === "stock" ? "Stock" : "Hit";
    $("pop-move").textContent = typeof s.from === "number" && typeof s.to === "number" ? pct(s.from) + " → " + pct(s.to) : "";
    pop.classList.toggle("a", s.by === 0);
    pop.hidden = false;
    void pop.offsetWidth;
    pop.classList.remove("off");
    setTimeout(() => {
      pop.classList.add("off");
      setTimeout(() => {
        pop.hidden = true;
        setTimeout(popNext, POP_GAP_MS);
      }, 320);
    }, POP_MS);
  }

  function drawChart(d, names) {
    const svg = $("chart");
    const W = 800, H = 180;
    const pts = d.win && Array.isArray(d.win.points) ? d.win.points : [];
    const last = typeof d.frame === "number" ? d.frame : pts.length ? pts[pts.length - 1][0] : 0;
    // The x axis grows with the game: two minutes at least, then a little past the last frame.
    const span = Math.max(7200, Math.ceil((last + 900) / 3600) * 3600);
    const x = (f) => (Math.max(0, f) / span) * W;
    const y = (p) => H - p * H;
    const nodes = [];
    const defs = svgEl("defs");
    const grad = svgEl("linearGradient", { id: "sd-fill", x1: 0, y1: 0, x2: 0, y2: 1 });
    grad.append(svgEl("stop", { offset: "0", "stop-color": "#ff5a36", "stop-opacity": "0.28" }),
      svgEl("stop", { offset: "0.5", "stop-color": "#ff5a36", "stop-opacity": "0.04" }),
      svgEl("stop", { offset: "1", "stop-color": "#ff5a36", "stop-opacity": "0" }));
    defs.append(grad);
    nodes.push(defs);
    for (const g of [0.25, 0.75]) nodes.push(svgEl("line", { class: "grid", x1: 0, x2: W, y1: y(g), y2: y(g) }));
    nodes.push(svgEl("line", { class: "mid", x1: 0, x2: W, y1: y(0.5), y2: y(0.5) }));
    if (pts.length > 1) {
      const line = pts.map(([f, p]) => x(f).toFixed(1) + "," + y(p).toFixed(1)).join(" ");
      nodes.push(svgEl("polygon", { class: "area", points: x(pts[0][0]).toFixed(1) + "," + H + " " + line + " " + x(pts[pts.length - 1][0]).toFixed(1) + "," + H }));
      nodes.push(svgEl("polyline", { class: "line", points: line }));
      // Each swing: its stretch of the line, thick, in its maker's colour.
      for (const s of d.swings || []) {
        const seg = pts.filter(([f]) => f >= s.from_frame && f <= s.to_frame);
        if (seg.length < 2) continue;
        nodes.push(svgEl("polyline", { class: "swing " + (s.by === 0 ? "a" : "b"), fill: "none",
          points: seg.map(([f, p]) => x(f).toFixed(1) + "," + y(p).toFixed(1)).join(" ") }));
      }
      const [lf, lp] = pts[pts.length - 1];
      nodes.push(svgEl("circle", { class: "now", cx: x(lf).toFixed(1), cy: y(lp).toFixed(1), r: 4 }));
    }
    svg.replaceChildren(...nodes);
    svg.setAttribute("aria-label", "Win % · " + names[0] + (pts.length ? " " + pct(pts[pts.length - 1][1]) : ""));
    const axis = $("chart-axis");
    const ticks = [];
    for (let f = 0; f <= span; f += 3600) {
      const s = el("span", null, clock(f));
      s.style.left = ((f / span) * 100).toFixed(2) + "%";
      ticks.push(s);
    }
    axis.replaceChildren(...ticks);
  }

  function drawDanger(d, names) {
    const box = d.danger;
    $("danger-off").hidden = !!box;
    $("danger-model").textContent = box && box.model ? box.model.slice(0, 8) : "";
    const now = box && Array.isArray(box.now) ? box.now : null;
    ["a", "b"].forEach((s, i) => {
      const m = $("danger-" + s);
      m.querySelector(".sd-meter-who").textContent = names[i];
      const v = now ? now[i] : null;
      m.querySelector(".sd-meter-bar i").style.width = v === null ? "0" : (v * 100).toFixed(1) + "%";
      m.querySelector(".sd-meter-n").textContent = v === null ? dash : pct(v);
      m.classList.toggle("hot", v !== null && v >= 0.5);
    });
    const sp = $("danger-spark");
    const pts = box && Array.isArray(box.points) ? box.points : [];
    const nodes = [svgEl("line", { class: "line50", x1: 0, x2: 300, y1: 20, y2: 20 })];
    if (pts.length > 1) {
      const f0 = pts[0][0], f1 = pts[pts.length - 1][0] || f0 + 1;
      const x = (f) => (((f - f0) / Math.max(1, f1 - f0)) * 300).toFixed(1);
      for (const k of [1, 2]) {
        nodes.push(svgEl("polyline", { class: k === 1 ? "a" : "b", points: pts.map((p) => x(p[0]) + "," + (40 - p[k] * 40).toFixed(1)).join(" ") }));
      }
    }
    sp.replaceChildren(...nodes);
  }

  function drawPunish(d, names) {
    const box = d.punish;
    $("punish-off").hidden = !!box;
    $("punish-model").textContent = box && box.model ? box.model.slice(0, 8) : "";
    const sides = box && Array.isArray(box.sides) ? box.sides : [];
    $("punish-rows").replaceChildren(...[0, 1].map((i) => {
      const s = sides[i] || { n: 0, damage: 0, expected: 0 };
      const tr = el("tr");
      const over = s.expected >= 5 ? s.damage / s.expected - 1 : null;
      tr.append(el("td", null, names[i]), el("td", "r", String(s.n)), el("td", "r", String(Math.round(s.damage))),
        el("td", "r", String(Math.round(s.expected))),
        el("td", "r" + (over !== null && over > 0 ? " up" : ""), over === null ? dash : AB.signed(Math.round(over * 100)) + "%"));
      return tr;
    }));
    const recent = box && Array.isArray(box.recent) ? box.recent : [];
    const seen = new Set();
    $("punish-last").replaceChildren(...recent.slice(0, 3).map((o) => {
      const id = o.by + ":" + o.frame;
      seen.add(id);
      const li = el("li", lastOpenings.has(id) ? null : "new");
      const val = el("span", null, Math.round(o.damage) + " / " + Math.round(o.expected));
      li.append(el("span", "who", names[o.by] + " · " + clock(o.frame)), val, el("span", o.kill ? "k" : null, o.kill ? "KO" : pct(o.p_kill)));
      return li;
    }));
    lastOpenings = seen;
  }

  // The rail's swings: this game's, newest first.
  let shownSwings = new Set();
  function drawSwings(d, names) {
    const list = (d.swings || []).slice().reverse();
    $("swings-n").textContent = String(list.length);
    const next = new Set();
    $("swings").replaceChildren(...(list.length ? list.slice(0, 8).map((s) => {
      next.add(s.id);
      const li = el("li", (s.by === 0 ? "a" : "b") + (shownSwings.has(s.id) ? "" : " new"));
      const who = el("span", "who", names[s.by]);
      who.append(el("span", null, s.kind === "stock" ? "Stock" : "Hit"));
      li.append(el("span", "d", "+" + Math.round(s.delta * 100) + "%"), who, el("span", "at", clock(s.from_frame)));
      return li;
    }) : [el("li", "sd-empty", dash)]));
    shownSwings = next;
  }

  function drawDesk() {
    const desk = $("desk");
    const line = featured ? lines.find((l) => keyOf(l.event_id, l.set_id) === featured) : null;
    const d = full && fullKey === featured ? full : null;
    desk.classList.toggle("idle", !line || !d);
    if (!line || !d) {
      $("ld-where").textContent = "Stream";
      $("swings").replaceChildren(el("li", "sd-empty", dash));
      $("swings-n").textContent = "0";
      return;
    }
    const m = meta(line);
    const names = m.names;
    desk.classList.toggle("ended", !!d.ended);
    $("desk-where").textContent = m.label;
    $("ld-where").textContent = "Stream · " + m.label;
    $("desk-replay").hidden = !d.replay;
    $("desk-ended").hidden = !d.ended;
    $("desk-clock").textContent = clock(d.frame) + " · " + AB.stageName(d.stage);
    $("desk-go").href = m.href;
    $("desk-go").hidden = false;
    const p0 = typeof d.win_now === "number" ? d.win_now : null;
    d.players.forEach((p, i) => {
      const s = i === 0 ? "a" : "b";
      const name = $("name-" + s);
      name.firstElementChild.textContent = names[i];
      if (m.hrefs[i]) name.href = m.hrefs[i];
      else name.removeAttribute("href");
      stocks(p, $("stocks-" + s));
      const pc = $("pct-" + s);
      pc.replaceChildren(String(Math.floor(p.percent)), el("small", null, "%"));
      $("side-" + s).classList.toggle("lead", p0 !== null && (i === 0 ? p0 > 0.5 : p0 < 0.5));
    });
    $("wins-a").textContent = String(m.wins[0]);
    $("wins-b").textContent = String(m.wins[1]);
    $("wins-a").className = m.wins[0] > m.wins[1] ? "w" : "";
    $("wins-b").className = m.wins[1] > m.wins[0] ? "w" : "";
    $("game-no").textContent = "G" + d.game_no;

    // Win%: the bar, the line, the swings popping in.
    const win = d.win;
    $("win-off").hidden = !!win;
    $("win-model").textContent = win && win.model ? win.model.slice(0, 8) : "";
    $("win-a").textContent = p0 === null ? dash : pct(p0);
    $("win-b").textContent = p0 === null ? dash : pct(1 - p0);
    $("bar-a").style.width = (p0 === null ? 50 : p0 * 100).toFixed(1) + "%";
    $("win-bar").setAttribute("aria-label", "Win % · " + names[0] + " " + (p0 === null ? dash : pct(p0)) + " · " + names[1] + " " + (p0 === null ? dash : pct(1 - p0)));
    const late = typeof d.from_frame === "number" && d.from_frame > 60;
    $("win-from").hidden = !late;
    if (late) $("win-from").textContent = "From " + clock(d.from_frame);
    drawChart(d, names);
    // Swings already there when a game is first shown are old news; later ones pop in.
    const gameKey = featured + ":" + d.game_no;
    for (const s of d.swings || []) {
      if (seenSwings.has(s.id)) continue;
      seenSwings.add(s.id);
      if (swingsPrimed === gameKey && s.delta >= MIN_SWING) popQueue.push(Object.assign({ name: names[s.by] }, s));
    }
    swingsPrimed = gameKey;
    if (!popBusy) popNext();
    drawSwings(d, names);

    drawDanger(d, names);
    drawPunish(d, names);
  }

  async function pollSet() {
    if (!featured) {
      full = null;
      drawDesk();
      return;
    }
    const [e, s] = featured.split("/");
    try {
      full = await getJson("/v1/live/" + e + "/" + s + "/stats");
      fullKey = featured;
    } catch (_) {
      full = null;
    }
    drawDesk();
  }

  // ---- polling ------------------------------------------------------------------------------

  async function refreshLive() {
    try {
      const got = await getJson("/v1/live/stats");
      lines = Array.isArray(got) ? got.filter((l) => l && Array.isArray(l.players) && l.players.length === 2) : [];
    } catch (_) {
      lines = [];
    }
    const key = JSON.stringify([lines, featured, picked, [...ladderSets.keys()].length, bracket.size]);
    if (key !== drawn) {
      drawn = key;
      drawRail();
    }
    await pollSet();
  }

  // The sign-up events in the order they will run: by start time (unannounced last), then id.
  function queueOf(events) {
    const open = events.filter((e) => e.state === "signup");
    open.sort((a, b) => {
      const ta = knownTime(a.starts_at) ? a.starts_at : Infinity;
      const tb = knownTime(b.starts_at) ? b.starts_at : Infinity;
      return ta - tb || a.id - b.id;
    });
    return open;
  }

  let failed = false;
  async function refreshEvents() {
    try {
      const list = await getJson("/v1/events");
      const all = Array.isArray(list) ? list : [];
      const running = all.filter((ev) => ev.state === "running");
      const views = await Promise.all(running.map((ev) =>
        // An event gone between the two requests (404) is no longer live; the rest still show.
        getJson("/v1/events/" + encodeURIComponent(ev.id)).catch((err) => {
          if (err && err.status === 404) return null;
          throw err;
        })));
      const map = new Map();
      const ready = [];
      running.forEach((ev, i) => {
        if (!views[i]) return;
        for (const line of liveSetLines(views[i])) {
          map.set(keyOf(ev.id, line.id), { ev, line });
          ready.push({ ev, line });
        }
      });
      bracket = map;
      readySets = ready;
      queue = queueOf(all);
      drawn = "";
      drawRail();
      $("status").hidden = true;
      failed = false;
    } catch (err) {
      if (!failed) AB.setNotice("status", errorLabel(err));
      failed = true;
    }
  }

  AB.poll(refreshEvents, EVENTS_MS);
  AB.poll(refreshLive, LIVE_MS);
  AB.highlightStrip(document.getElementById("hl-strip"), "");
})();
