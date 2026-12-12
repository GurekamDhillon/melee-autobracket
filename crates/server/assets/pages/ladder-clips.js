// "Clip this" on the set page (/ladder/sets/{id}): for one of the set's two players, a panel
// under the games table with the game's win% line, a start and a length, and the player's own
// clips of the set. Reads and posts /ladder/api/sets/{id}/games/{n}/clips. The pure parts
// (clipWindow, linePath, stateLabel, refusal) are tested by tests/ladder_clips_js.mjs.
const SetClips = (function () {
  const FPS = 60;
  const LENGTHS = [4, 5, 6, 7, 8];
  const dash = "–";

  // The window a start frame and a length in seconds give, kept inside the game
  // (first ..= last): [from, to]. A game shorter than the length gives the whole game.
  function clipWindow(start, seconds, first, last) {
    const len = Math.round(seconds * FPS);
    let from = Math.max(first, Math.min(Math.round(start), last - len));
    const to = Math.min(last, from + len);
    from = Math.max(first, to - len);
    return [from, to];
  }

  // The SVG path of the viewer's win chance over the game, in a w×h box: x is the frame
  // (first ..= last), y the chance (top 100%). `p` in the series is the lower port's chance.
  function linePath(series, mineIsLower, first, last, w, h) {
    if (!Array.isArray(series) || !series.length || last <= first) return "";
    const x = (f) => ((f - first) / (last - first)) * w;
    const y = (p) => (1 - p) * h;
    return series
      .map(([f, p], i) => (i ? "L" : "M") + x(f).toFixed(1) + " " + y(mineIsLower ? p : 1 - p).toFixed(1))
      .join(" ");
  }

  const STATE = { queued: "Queued", rendering: "Queued", ready: "Ready", none: "Failed" };
  function stateLabel(state) {
    return STATE[state] || dash;
  }

  // The refusals by code (the pages never show a server message).
  const REFUSAL = { limit: "Limit", closed: "Closed", opp_clip_off: "Not allowed", bad_window: "Bad window", no_game: "Not found" };
  function refusal(code, status) {
    return REFUSAL[code] || "Error " + (status || dash);
  }

  const secs = (frames) => (frames / FPS).toFixed(1).replace(/\.0$/, "") + " s";

  // The panel for game `gameNo` of set `setId`, into `box` (emptied first).
  function mount(box, setId, gameNo) {
    const { el } = AB;
    const path = "/ladder/api/sets/" + encodeURIComponent(setId) + "/games/" + gameNo + "/clips";
    box.replaceChildren(el("span", "t-label", "Game " + gameNo + " · " + dash));
    box.hidden = false;

    function draw(t) {
      const first = t.first_frame, last = t.last_frame;
      const mineIsLower = t.side === 0 ? t.side_a_port === t.lower_port : t.side_a_port !== t.lower_port;
      const W = 600, H = 120;
      const head = el("div", "lc-head");
      head.append(el("span", "t-label", "Game " + gameNo), el("span", "t-label lc-used", "Limit " + t.used + "/" + t.limit));

      const SVG = "http://www.w3.org/2000/svg";
      const svg = document.createElementNS(SVG, "svg");
      svg.setAttribute("viewBox", "0 0 " + W + " " + H);
      svg.setAttribute("class", "lc-line");
      svg.setAttribute("aria-hidden", "true");
      const mid = document.createElementNS(SVG, "line");
      mid.setAttribute("x1", "0"); mid.setAttribute("x2", String(W));
      mid.setAttribute("y1", String(H / 2)); mid.setAttribute("y2", String(H / 2));
      mid.setAttribute("class", "lc-mid");
      const win = document.createElementNS(SVG, "rect");
      win.setAttribute("class", "lc-win");
      win.setAttribute("y", "0"); win.setAttribute("height", String(H));
      svg.append(mid, win);
      const d = linePath(t.series, mineIsLower, first, last, W, H);
      if (d) {
        const p = document.createElementNS(SVG, "path");
        p.setAttribute("d", d);
        p.setAttribute("class", "lc-path");
        svg.append(p);
      }

      const ctl = el("div", "lc-ctl");
      const startLabel = el("label", "lc-field");
      const start = el("input");
      start.type = "range";
      start.min = String(first);
      start.max = String(last);
      start.step = "1";
      start.value = String(Math.max(first, Math.round((first + last) / 2) - 180));
      startLabel.append(el("span", "t-label", "Start"), start);
      const lenLabel = el("label", "lc-field");
      const len = el("select");
      for (const s of LENGTHS) {
        const o = el("option", null, s + " s");
        o.value = String(s);
        if (s === 6) o.selected = true;
        len.append(o);
      }
      lenLabel.append(el("span", "t-label", "Length"), len);
      const at = el("span", "t-label lc-at");
      const go = el("button", "btn btn-accent", "Clip");
      go.type = "button";
      const said = el("span", "t-2 lc-said");
      said.setAttribute("role", "status");
      ctl.append(startLabel, lenLabel, at, go, said);

      function update() {
        const [from, to] = clipWindow(Number(start.value), Number(len.value), first, last);
        const x = ((from - first) / (last - first)) * W;
        win.setAttribute("x", x.toFixed(1));
        win.setAttribute("width", Math.max(1, ((to - from) / (last - first)) * W).toFixed(1));
        at.textContent = secs(Math.max(0, from)) + " · " + secs(to - from);
      }
      start.addEventListener("input", update);
      len.addEventListener("change", update);
      update();

      const closed = Date.now() / 1000 > t.open_until;
      const full = t.used >= t.limit;
      if (closed || full) {
        go.disabled = true;
        said.textContent = closed ? "Closed" : "Limit";
      }
      go.addEventListener("click", async () => {
        const [from, to] = clipWindow(Number(start.value), Number(len.value), first, last);
        go.disabled = true;
        said.textContent = "";
        const r = await fetch(path, {
          method: "POST",
          headers: { "content-type": "application/json", "x-ab-csrf": "1", accept: "application/json" },
          body: JSON.stringify({ from, to }),
        }).catch(() => null);
        if (r && r.status === 201) { load(); return; }
        const j = r ? await r.json().catch(() => null) : null;
        said.textContent = refusal(j && j.code, r && r.status);
        go.disabled = false;
      });

      const list = el("ul", "lc-mine");
      for (const c of t.mine) {
        const li = el("li");
        li.append(el("span", "ld-num", secs(c.to - c.from)), " ", el("span", "ld-chip", stateLabel(c.state)));
        if (c.state === "ready") {
          const a = el("a", null, "▸");
          a.href = "/highlights/" + encodeURIComponent(c.share_id);
          li.append(" ", a);
        }
        list.append(li);
      }
      box.replaceChildren(head, svg, ctl);
      if (t.mine.length) box.append(list);
    }

    let timer = 0;
    async function load() {
      clearTimeout(timer);
      const r = await fetch(path, { headers: { accept: "application/json" } }).catch(() => null);
      if (r && r.status === 202) {
        // The win% line is still being worked out: ask again shortly.
        box.replaceChildren(el("span", "t-label", "Game " + gameNo + " · …"));
        timer = setTimeout(load, 10000);
        return;
      }
      const j = r && r.ok ? await r.json().catch(() => null) : null;
      if (!j) {
        box.replaceChildren(el("span", "ld-chip ld-err", refusal(null, r && r.status)));
        return;
      }
      draw(j);
    }
    load();
  }

  return { clipWindow, linePath, stateLabel, refusal, mount };
})();
