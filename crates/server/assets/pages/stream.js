// The stream page: the organiser's stream in a frame (its origin alone is allowed by this
// page's CSP; the URL arrives as JSON, never in the HTML), and what is being played right now.
// While no set is live the frame stays empty behind the Off air panel, so a stream server's own
// "not found" page never shows; Load ▸ loads it regardless.
(function () {
  const POLL_MS = 10000;
  const { el, getJson, liveSetLines, knownTime, fmtWhen, stat, errorLabel, eventHref } = AB;
  const $ = (id) => document.getElementById(id);
  const dash = "–";
  const player = $("player");
  const cover = $("cover");
  let drawnKey = "";
  let streamUrl = null;
  let onAir = false;
  let forced = false;

  // The cover sits over the frame until the stream page has loaded inside it.
  player.addEventListener("load", () => {
    if (player.hasAttribute("src")) cover.hidden = true;
  });

  function link(text, href, cls) {
    const a = el("a", cls || null, text);
    a.href = href;
    return a;
  }

  // ---- the frame: shown while a set is live or when asked for -----------------------------

  function showFrame() {
    const show = streamUrl !== null && (onAir || forced);
    if (show && player.getAttribute("src") !== streamUrl) {
      player.src = streamUrl;
      cover.hidden = false;
    }
    if (!show) {
      player.removeAttribute("src");
      cover.hidden = true;
    }
    player.hidden = !show;
    $("offair").hidden = show;
    $("try").hidden = streamUrl === null || show;
    const air = $("air");
    // On air only when a set is live and there is a stream to show it on.
    const live = onAir && streamUrl !== null;
    air.textContent = live ? "On air" : "Off air";
    air.classList.toggle("ld-acc", live);
  }

  function showStream(info) {
    const url = info && typeof info.url === "string" ? info.url : null;
    if (!url) {
      const none = $("no-stream");
      none.textContent = "No stream";
      none.hidden = false;
      showFrame();
      return;
    }
    streamUrl = url;
    $("open-link").href = url;
    $("open-link").hidden = false;
    showFrame();
  }

  $("try").addEventListener("click", () => {
    forced = true;
    showFrame();
    player.focus();
  });

  getJson("/v1/stream").then(showStream, (err) => {
    const none = $("no-stream");
    none.textContent = errorLabel(err);
    none.hidden = false;
  });

  // ---- the side column: the live sets, then the open brackets in run order ------------------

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

  function emptyRow() {
    const tr = el("tr");
    tr.append(el("td", "q", dash));
    return tr;
  }

  // One live set: both names (the leader in full text), the games won, the round.
  function nowRow(ev, line) {
    const tr = el("tr");
    const lead = line.score[0] === line.score[1] ? -1 : line.score[0] > line.score[1] ? 0 : 1;
    const a = el("td", lead === 1 ? "ld-lose" : "ld-win");
    a.append(link(line.a, eventHref(ev.id) + "#set-" + line.id));
    const b = el("td", lead === 0 ? "ld-lose" : "ld-win");
    b.append(link(line.b, eventHref(ev.id) + "#set-" + line.id));
    tr.setAttribute("aria-label", line.words);
    tr.append(a, el("td", "n r", line.score[0] + "–" + line.score[1]), b, el("td", "t-label r wide", line.round));
    return tr;
  }

  function queueRow(ev, n) {
    const tr = el("tr");
    const name = el("td", "ld-who");
    name.append(link(ev.name, eventHref(ev.id)));
    tr.append(el("td", "n ld-rank", String(n)), name,
      el("td", "n r q", knownTime(ev.starts_at) ? fmtWhen(ev.starts_at).rel : dash), el("td", "n r", String(ev.entrants || 0)));
    return tr;
  }

  function render(shown, queue) {
    const key = JSON.stringify([shown, queue.map((e) => [e.id, e.name, e.starts_at, e.entrants])]);
    if (key === drawnKey) return;
    drawnKey = key;
    const rows = [];
    for (const ev of shown) for (const line of ev.sets) rows.push(nowRow(ev, line));
    onAir = rows.length > 0;
    showFrame();
    $("now").replaceChildren(...(rows.length ? rows : [emptyRow()]));
    $("queue").replaceChildren(...(queue.length ? queue.map((ev, i) => queueRow(ev, i + 1)) : [emptyRow()]));
    const sets = rows.length;
    $("ld-stats").replaceChildren(stat("Live sets", String(sets), sets ? "ld-acc" : null), stat("Up next", String(queue.length)));
    const first = shown.find((ev) => ev.sets.length) || null;
    const target = first ? first.id : queue.length ? queue[0].id : null;
    const bracket = $("bracket-link");
    bracket.hidden = target === null;
    if (target !== null) bracket.href = eventHref(target);
    $("ld-where").textContent = first ? "Stream · " + first.name : "Stream";
  }

  async function refresh() {
    try {
      const list = await getJson("/v1/events");
      const all = Array.isArray(list) ? list : [];
      const running = all.filter((ev) => ev.state === "running");
      // An event gone between the two requests (404) is no longer live; the rest still show.
      const views = await Promise.all(running.map((ev) =>
        getJson("/v1/events/" + encodeURIComponent(ev.id)).catch((err) => {
          if (err && err.status === 404) return null;
          throw err;
        })));
      const shown = [];
      running.forEach((ev, i) => {
        if (views[i]) shown.push({ id: ev.id, name: ev.name, sets: liveSetLines(views[i]) });
      });
      render(shown, queueOf(all));
    } catch (err) {
      if (!drawnKey) AB.setNotice("status", errorLabel(err));
    }
  }

  AB.poll(refresh, POLL_MS);
})();
