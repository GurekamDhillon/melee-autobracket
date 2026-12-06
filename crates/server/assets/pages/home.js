// The landing: /. Signed out, the pitch first (the three things the site does, the latest set,
// the queue); signed in, the hub (your last set, what is live, the ladder's top five, the
// brackets). Labels and numbers only. Polls every ten seconds.
(function () {
  // Old bookmarks of the form /#N land on that event's page before anything is drawn or fetched.
  const m = /^#(\d+)$/.exec(location.hash);
  if (m) {
    location.replace("/events/" + m[1]);
    return;
  }
  const POLL_MS = 10000;
  const { el, getJson, setNotice, liveSetLines, nextUp, knownTime, eventHref, stat, signed, errorLabel,
    shortWhen, statusTag, creditIfArt } = AB;
  const $ = (id) => document.getElementById(id);
  const dash = "–";
  let drawnKey = "";

  // A route that may be missing (no ladder on this server, signed out): null instead.
  const maybe = (path) => getJson(path).catch(() => null);

  function link(text, href, cls) {
    const a = el("a", cls || null, text);
    a.href = href;
    return a;
  }

  function playerLink(p, text) {
    return link(text === undefined ? p.name : text, "/ladder/players/" + encodeURIComponent(p.account_id));
  }

  // ---- data -----------------------------------------------------------------------------------

  async function load() {
    const [list, me, board, live] = await Promise.all([
      getJson("/v1/events"),
      maybe("/ladder/api/me"),
      maybe("/ladder/api/leaderboard"),
      maybe("/v1/live"),
    ]);
    const events = (Array.isArray(list) ? list : []).slice().sort((a, b) => a.id - b.id);
    const running = [];
    for (const ev of events.filter((e) => e.state === "running")) {
      const view = await maybe("/v1/events/" + ev.id);
      if (view) running.push({ ev, lines: liveSetLines(view) });
    }
    const meId = me && typeof me.account_id === "number" ? me.account_id : null;
    const mine = meId !== null && board ? await maybe("/ladder/api/players/" + meId) : null;
    const streamed = new Set((Array.isArray(live) ? live : []).filter((g) => !g.ended).map((g) => g.event_id + "/" + g.set_id));
    const latest = meId === null ? await latestDetail(board) : null;
    return { events, running, board, meId, mine, streamed, latest };
  }

  // ---- shared pieces --------------------------------------------------------------------------

  // Every live bracket set as a card: both names with their games won (the leader in full
  // text), the round, and Watch ▸ when its game is streamed, else Bracket ▸.
  function liveCard(ev, line, streamed) {
    const card = el("article", "ld-live");
    const lead = line.score[0] === line.score[1] ? -1 : line.score[0] > line.score[1] ? 0 : 1;
    [line.a, line.b].forEach((name, i) => {
      const row = el("div", "ld-row" + (lead === -1 || lead === i ? "" : " ld-lose"));
      row.append(el("span", "ld-who", name), el("span", "ld-num ld-live-n", String(line.score[i])));
      card.append(row);
    });
    const foot = el("div", "ld-row ld-live-foot");
    foot.append(el("span", "t-label", ev.name + " · " + line.round));
    const key = ev.id + "/" + line.id;
    foot.append(streamed.has(key)
      ? link("Watch ▸", "/live/" + key, "ld-go")
      : link("Bracket ▸", eventHref(ev.id) + "#set-" + line.id, "ld-go"));
    card.append(foot);
    return card;
  }

  function liveCount(running) {
    return running.reduce((n, r) => n + r.lines.length, 0);
  }

  // The bracket being played now (the first running one), with its count of live sets.
  function liveBracket(events, running) {
    const ev = events.find((e) => e.state === "running");
    if (!ev) return null;
    const r = running.find((x) => x.ev.id === ev.id);
    return { ev, sets: r ? r.lines.length : 0 };
  }

  // A live bracket, in the hub's side column ahead of the next one.
  function liveBox(live) {
    const b = el("div", "ld-box");
    b.append(el("div", "t-label", "Live now"));
    const name = el("div", "ld-box-name");
    name.append(link(live.ev.name, eventHref(live.ev.id)));
    b.append(name);
    const facts = el("dl", "ld-facts");
    facts.append(stat("Sets", String(live.sets)), stat("Entrants", String(live.ev.entrants || 0)));
    b.append(facts);
    const go = el("div", "ld-actions");
    go.append(link("Bracket ▸", eventHref(live.ev.id), "btn btn-accent"));
    b.append(go);
    return b;
  }

  // The next bracket's start, short; a dash when none is open or it has no time yet.
  function nextWhen(next) {
    return next && knownTime(next.starts_at) ? shortWhen(next.starts_at) : dash;
  }

  // ---- signed out: the pitch ------------------------------------------------------------------

  // The latest set as a broadcast card: the winner's portrait bleeding off the left, the loser
  // greyed on the right past a glowing cut, the score between them, slanted name plates and the
  // games. Portraits and stock icons come from the art pack; without one (or for a picture that
  // fails), the characters' names stand in as type. Drawn again only when the set changes, so the
  // entrance plays once.
  let heroKey = "";
  let setCache = null;

  // The set's detail (games, ratings), fetched once per set: a finished set does not change.
  async function latestDetail(board) {
    const recent = board && Array.isArray(board.recent) ? board.recent[0] : null;
    if (!recent) return null;
    if (!setCache || setCache.id !== recent.id) {
      const detail = await maybe("/ladder/api/sets/" + encodeURIComponent(recent.id));
      setCache = { id: recent.id, detail };
    }
    return setCache.detail;
  }

  function heroCard(board, detail) {
    const card = $("hero-card");
    const recent = board && Array.isArray(board.recent) ? board.recent[0] : null;
    const key = JSON.stringify([recent, detail, !!AB.ART]);
    if (key === heroKey) return;
    heroKey = key;
    if (!recent) {
      card.replaceChildren(el("div", "t-label", "Latest set"), el("div", "ld-num ld-n52", dash));
      card.className = "ld-box ld-hero-card";
      return;
    }
    card.className = "ld-hero-card bc-host";
    const bc = AB.broadcast(recent, detail, { label: "Latest set " });
    card.replaceChildren(bc);
    creditIfArt(card);
  }

  function tile(label, value, go, href) {
    const a = link("", href, "ld-tile");
    a.append(el("span", "t-label", label), el("span", "ld-num ld-tile-n", value), el("span", "ld-go", go));
    return a;
  }

  function renderOut(d) {
    const { board, running, events } = d;
    $("hero-where").textContent = board ? "Season · " + board.season : "melee.rs";
    const actions = $("hero-actions");
    actions.replaceChildren();
    if (board) {
      const q = link("QUEUE", "/ladder/queue", "btn btn-accent");
      q.append(el("span", "ld-btn-n", "· " + board.queued));
      actions.append(q, link("Ladder ▸", "/ladder", "btn"));
    } else {
      actions.append(link("Brackets ▸", "/schedule", "btn btn-accent"));
    }
    heroCard(board, d.latest);
    const next = nextUp(events);
    // A live bracket leads: its name, its live sets, its page. The next bracket follows.
    const live = liveBracket(events, running);
    const tiles = [live
      ? tile("Live now", live.ev.name, live.sets + (live.sets === 1 ? " set ▸" : " sets ▸"), eventHref(live.ev.id))
      : tile("Live now", liveCount(running) + (liveCount(running) === 1 ? " set" : " sets"), "Watch ▸", "/stream")];
    if (board) tiles.push(tile("Ladder · " + board.season, board.total + " players", "Rankings ▸", "/ladder"));
    tiles.push(tile("Next bracket", nextWhen(next), next ? "Sign up ▸" : "Brackets ▸", next ? eventHref(next.id) : "/schedule"));
    $("tiles").replaceChildren(...tiles);
  }

  // ---- signed in: the hub ---------------------------------------------------------------------

  function lastSet(mine) {
    const strip = $("last-set");
    const s = mine && Array.isArray(mine.sets) ? mine.sets.find((x) => x.result === "won" || x.result === "lost") : null;
    strip.hidden = !s;
    if (!s) return;
    const won = s.result === "won";
    const parts = [el("span", "t-label", "Last set"), el("span", won ? "badge-w" : "badge-l", (won ? "W " : "L ") + s.wins[0] + "–" + s.wins[1])];
    const vs = el("span");
    vs.append("vs ", link(s.opponent, "/ladder/players/" + encodeURIComponent(s.opponent_id)));
    parts.push(vs);
    if (typeof s.delta === "number") {
      const n = Math.round(s.delta);
      const after = mine.sets[0] === s ? " → " + Math.round(mine.rating) : "";
      parts.push(el("span", n > 0 ? "delta-up" : "delta-down", signed(n) + after));
    }
    parts.push(s.share_id
      ? link("Recap ▸", "/r/" + encodeURIComponent(s.share_id), "ld-go ld-strip-go")
      : link("Set ▸", "/ladder/sets/" + encodeURIComponent(s.id), "ld-go ld-strip-go"));
    strip.replaceChildren(...parts);
  }

  function topFive(board, meId) {
    const b = el("div", "ld-box");
    const head = el("div", "ld-panel-head");
    head.append(el("span", "t-label", "Ladder · top 5"), link("All ▸", "/ladder", "ld-go"));
    b.append(head);
    const t = el("table", "ld-table");
    const body = el("tbody");
    for (const p of (board.players || []).slice(0, 5)) {
      const tr = el("tr", p.account_id === meId ? "me" : null);
      const who = el("td", "ld-who");
      who.append(playerLink(p, p.account_id === meId ? "You" : p.name));
      tr.append(el("td", "n ld-rank", String(p.rank)), who, el("td", "n r ld-rating", String(Math.round(p.rating))));
      body.append(tr);
    }
    if (!body.firstChild) {
      const tr = el("tr");
      tr.append(el("td", "n ld-rank", dash), el("td", "q", dash));
      body.append(tr);
    }
    t.append(body);
    b.append(t);
    return b;
  }

  function nextBox(next) {
    const b = el("div", "ld-box");
    b.append(el("div", "t-label", "Next bracket"));
    if (!next) {
      b.append(el("div", "ld-num ld-n52", dash));
      return b;
    }
    const name = el("div", "ld-box-name");
    name.append(link(next.name, eventHref(next.id)));
    const when = knownTime(next.starts_at) ? new Date(next.starts_at * 1000) : null;
    b.append(name, el("div", "ld-num ld-n52",
      when ? when.toLocaleDateString(undefined, { weekday: "short", month: "short", day: "numeric" }) : dash));
    const facts = el("dl", "ld-facts");
    facts.append(stat("Entrants", String(next.entrants || 0)),
      stat("Time", when ? when.toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" }) : dash));
    b.append(facts);
    const go = el("div", "ld-actions");
    go.append(link("Bracket ▸", eventHref(next.id), "btn"));
    b.append(go);
    return b;
  }

  function bracketRow(ev) {
    const tr = el("tr");
    const name = el("td", "ld-who");
    name.append(link(ev.name, eventHref(ev.id)));
    const st = el("td");
    st.append(statusTag(ev.state));
    tr.append(name, st, el("td", "n r", String(ev.entrants || 0)),
      el("td", "n q wide", knownTime(ev.starts_at) ? shortWhen(ev.starts_at) : dash));
    const go = el("td", "r");
    go.append(link(ev.state === "complete" ? "Results ▸" : "Bracket ▸", eventHref(ev.id), "ld-go"));
    tr.append(go);
    return tr;
  }

  function renderIn(d) {
    const { board, running, events, meId, mine, streamed } = d;
    lastSet(mine);
    const n = liveCount(running);
    $("live-count").textContent = String(n);
    $("live-unit").textContent = n === 1 ? "Set" : "Sets";
    const stats = [];
    if (board) stats.push(stat("In queue", String(board.queued)), stat("Players", String(board.total)));
    if (mine && typeof mine.rank === "number") stats.push(stat("You", "#" + mine.rank, "ld-acc"));
    $("hub-stats").replaceChildren(...stats);
    const cards = [];
    for (const r of running) for (const line of r.lines) cards.push(liveCard(r.ev, line, streamed));
    $("live-grid").replaceChildren(...(cards.length ? cards : [el("div", "ld-num ld-n52 t-2", dash)]));
    const side = [];
    const live = liveBracket(events, running);
    if (live) side.push(liveBox(live));
    if (board) side.push(topFive(board, meId));
    side.push(nextBox(nextUp(events)));
    $("hub-side").replaceChildren(...side);
    // Live first, then what is open, then the latest finished.
    const order = { running: 0, signup: 1, complete: 2 };
    const shown = events.slice().sort((a, b) => (order[a.state] ?? 3) - (order[b.state] ?? 3) || b.id - a.id).slice(0, 8);
    const rows = shown.map(bracketRow);
    if (!rows.length) {
      const tr = el("tr");
      tr.append(el("td", "q", dash));
      rows.push(tr);
    }
    $("brackets").replaceChildren(...rows);
  }

  // ---- the page -------------------------------------------------------------------------------

  async function refresh() {
    try {
      const d = await load();
      // Nothing new since the last drawing (within the minute, so relative times keep up).
      const key = JSON.stringify([d.events, d.running, d.board, d.meId, d.mine, d.latest, [...d.streamed], Math.floor(Date.now() / 60000)]);
      if (key === drawnKey) return;
      drawnKey = key;
      setNotice("status", "");
      const signedIn = d.meId !== null;
      $("home-out").hidden = signedIn;
      $("home-in").hidden = !signedIn;
      if (signedIn) renderIn(d);
      else renderOut(d);
      $("main").removeAttribute("aria-busy");
    } catch (err) {
      if (!drawnKey) setNotice("status", errorLabel(err));
    }
  }

  AB.poll(refresh, POLL_MS);
})();
