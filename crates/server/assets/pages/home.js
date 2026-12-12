// The landing: /. Two states. Something live (a bracket set or a ladder set being played): match
// day, every block a broadcast graphic (the live set big with the rest on a rail, the doors in,
// the next bracket on the split-flap board, the latest set and result, the top three as trading
// cards, the day's movers). Nothing live: the poster, the latest result as the cover, then the
// same doors, the next bracket, the ladder and the movers on paper. Labels and numbers only.
// Polls every ten seconds; each part is drawn again only when its data changes.
(function () {
  // Old bookmarks of the form /#N land on that event's page before anything is drawn or fetched.
  const m = /^#(\d+)$/.exec(location.hash);
  if (m) {
    location.replace("/events/" + m[1]);
    return;
  }
  const POLL_MS = 10000;
  const { el, getJson, setNotice, liveSetLines, nextUp, knownTime, eventHref, playerHref, stat, errorLabel,
    art, charName, signed, creditIfArt } = AB;
  const $ = (id) => document.getElementById(id);
  const dash = "–";
  const maybe = (path) => getJson(path).catch(() => null);
  const profile = (id) => "/ladder/players/" + encodeURIComponent(id);
  const FORMAT = { single_elim: "Single elim", double_elim: "Double elim" };
  const drawn = {};
  // Stops the countdown a part started, before the part is drawn again.
  const stops = {};

  // Draws a part only when its data changed since the last drawing.
  function once(part, data, draw) {
    const key = JSON.stringify([data, !!AB.ART]);
    if (drawn[part] === key) return;
    drawn[part] = key;
    if (stops[part]) stops[part]();
    stops[part] = null;
    draw();
  }

  function link(text, href, cls) {
    const a = el("a", cls || null, text);
    a.href = href;
    return a;
  }

  function stockOf(main, cls) {
    const icon = art(main, "stock", cls);
    if (icon) icon.addEventListener("error", () => icon.remove());
    return icon;
  }

  function cssOf(main, cls) {
    const pic = art(main, "css", cls);
    if (pic) pic.addEventListener("error", () => pic.remove());
    return pic;
  }

  const day = (t) => new Date(t * 1000).toLocaleDateString(undefined, { weekday: "short", day: "numeric", month: "short" }).replace(/[,.]/g, "");
  const clock = (t) => new Date(t * 1000).toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });

  // ---- data -----------------------------------------------------------------------------------

  const views = new Map();
  // A finished event's view does not change: fetched once.
  async function doneView(id) {
    if (!views.has(id)) views.set(id, await maybe("/v1/events/" + id));
    return views.get(id);
  }
  let setCache = null;
  async function setDetail(recent) {
    if (!recent) return null;
    if (!setCache || setCache.id !== recent.id) setCache = { id: recent.id, detail: await maybe("/ladder/api/sets/" + encodeURIComponent(recent.id)) };
    return setCache.detail;
  }

  async function load() {
    const midnight = new Date();
    midnight.setHours(0, 0, 0, 0);
    const [list, me, board, live, home, history] = await Promise.all([
      getJson("/v1/events"),
      maybe("/ladder/api/me"),
      maybe("/ladder/api/leaderboard"),
      maybe("/v1/live"),
      maybe("/v1/home?since=" + Math.floor(midnight / 1000)),
      maybe("/v1/history"),
    ]);
    const events = (Array.isArray(list) ? list : []).slice().sort((a, b) => a.id - b.id);
    const streamed = new Set((Array.isArray(live) ? live : []).filter((g) => !g.ended).map((g) => g.event_id + "/" + g.set_id));
    const running = [];
    for (const ev of events.filter((e) => e.state === "running")) {
      const view = await maybe("/v1/events/" + ev.id);
      if (!view) continue;
      const bestOf = (view.ruleset && view.ruleset.best_of) || 3;
      for (const line of liveSetLines(view)) running.push({ ev, view, line, bestOf, streamed: streamed.has(ev.id + "/" + line.id) });
    }
    const ladderLive = board && Array.isArray(board.live) ? board.live : [];
    // The latest finished bracket, with its view (the final's score).
    const done = (Array.isArray(history) ? history : []).filter((h) => h && h.summary)
      .sort((a, b) => (b.summary.starts_at || 0) - (a.summary.starts_at || 0) || b.summary.id - a.summary.id);
    const last = done[0] || null;
    const lastView = last ? await doneView(last.summary.id) : null;
    const recent = board && Array.isArray(board.recent) ? board.recent[0] || null : null;
    return {
      events, board, running, ladderLive, home, last, lastView, recent, detail: await setDetail(recent),
      signedIn: !!(me && typeof me.account_id === "number"),
    };
  }

  // A placing's ladder row (portrait, rating) by the account its player belongs to, never by
  // its name (`account_id` on `/v1/history` placings).
  function ladderOf(board) {
    const by = AB.ladderRows(board);
    return (placing) => (placing && placing.account_id != null ? by.get(placing.account_id) || null : null);
  }

  function formatOf(d, id) {
    const f = d.home && d.home.formats ? d.home.formats[String(id)] : null;
    return FORMAT[f] || null;
  }

  // ---- the doors: join the queue, enter the next bracket, sign up ----------------------------

  function door(label, sub, href, cls) {
    const a = link("", href, "door" + (cls ? " " + cls : ""));
    a.append(el("b", null, label), el("small", "num", sub), el("span", "go", "▸"));
    a.lastChild.setAttribute("aria-hidden", "true");
    return a;
  }

  function drawDoors(host, d, next) {
    const out = [];
    if (d.board) out.push(door("Join queue", d.board.queued + " in queue", "/ladder/queue", "hot"));
    if (next) out.push(door("Enter " + next.name, (next.entrants || 0) + " entrants", eventHref(next.id) + "#ev-client"));
    if (!d.signedIn) {
      out.push(door("Sign up", d.board ? d.board.total + " players" : dash, "/oauth2/sign_in?rd=" + encodeURIComponent("/"), "ink"));
    }
    host.replaceChildren(...out);
    host.dataset.n = String(out.length);
  }

  // ---- A: match day ---------------------------------------------------------------------------

  function liveOf(d, item, mini) {
    return item.ev
      ? AB.bracketLive(item.ev, item.line, item.bestOf, item.streamed, AB.entrantLadder(item.view, AB.ladderRows(d.board)), { mini })
      : AB.ladderLive(item, { mini });
  }

  function drawLiveA(d) {
    const all = [...d.running, ...d.ladderLive];
    $("a-count-n").textContent = String(all.length);
    $("a-count").setAttribute("aria-label", String(all.length));
    const stats = [];
    if (d.board) stats.push(stat("In queue", String(d.board.queued)));
    if (d.home && typeof d.home.sets_since === "number") stats.push(stat("Sets today", String(d.home.sets_since)));
    if (d.board) stats.push(stat("Players", String(d.board.total)));
    $("a-stats").replaceChildren(...stats);
    $("a-hero").replaceChildren(liveOf(d, all[0], false));
    // The rail: the next two, under what they are.
    const rail = all.slice(1, 3);
    $("a-rail").hidden = !rail.length;
    $("a-live").classList.toggle("a-solo", !rail.length);
    const onlyLadder = all.slice(1).every((x) => !x.ev);
    $("a-rail-k").textContent = onlyLadder ? "Ladder" : "Live";
    $("a-rail-n").textContent = all.length - 1 + " live";
    $("a-rail-track").replaceChildren(...rail.map((x) => liveOf(d, x, true)));
  }

  // The next bracket on the split-flap board: its day and time, its name, the countdown, its
  // entrants and format, Bracket ▸ and Enter ▸.
  function drawNextA(d, next) {
    const host = $("a-next-box");
    if (!next) {
      host.replaceChildren(el("div", "ld-num ld-n52 t-2", dash));
      return;
    }
    const t = knownTime(next.starts_at) ? next.starts_at : null;
    const sf = el("article", "sf sf-solo");
    sf.setAttribute("aria-label", next.name);
    const rail = el("div", "sf-rail");
    rail.append(el("span", null, t ? day(t) : dash), el("span", "num", t ? clock(t) : dash));
    const name = el("span", "flaps sf-title");
    sf.append(rail, name);
    let cd = null;
    if (t) {
      cd = el("div", "cd");
      cd.setAttribute("role", "timer");
      [["d", "Days"], ["h", "Hours"], ["m", "Min"], ["s", "Sec"]].forEach(([k, label], i) => {
        if (i) {
          const sep = el("div", "cd-sep");
          sep.setAttribute("aria-hidden", "true");
          sep.append(el("i"), el("i"));
          cd.append(sep);
        }
        const g = el("div", "cd-g");
        const f = el("span", "flaps");
        f.dataset.k = k;
        g.append(f, el("span", null, label));
        cd.append(g);
      });
      sf.append(cd);
    }
    const foot = el("div", "sf-foot");
    const facts = el("dl");
    const ent = el("div");
    ent.append(el("dt", null, "Entrants"), el("dd", "acc", String(next.entrants || 0)));
    facts.append(ent);
    const f = formatOf(d, next.id);
    if (f) {
      const fm = el("div");
      fm.append(el("dt", null, "Format"), el("dd", null, f));
      facts.append(fm);
    }
    const go = el("span", "sf-go");
    go.append(link("Bracket ▸", eventHref(next.id), "btn"), link("Enter ▸", eventHref(next.id) + "#ev-client", "btn btn-accent"));
    foot.append(facts, go);
    sf.append(foot);
    host.replaceChildren(sf);
    AB.flapBoard(name, next.name.slice(0, 24));
    if (cd) stops.nextA = AB.countdown(cd, t);
  }

  // The latest result as a small poster: its date and format, its name, the top three, the
  // champion's portrait in duotone with the entrants.
  function placings(last) {
    return (last.placings || []).slice().sort((a, b) => a.place - b.place).slice(0, 3);
  }

  function posterA(d) {
    const ev = d.last.summary;
    const who = ladderOf(d.board);
    const a = link("", eventHref(ev.id), "ev-po paper");
    const body = el("div", "body");
    const meta = el("div", "p-meta");
    meta.append(el("b", null, knownTime(ev.starts_at) ? day(ev.starts_at) : dash), el("span", null, formatOf(d, ev.id) || ""));
    const top = el("ol");
    top.setAttribute("aria-label", "Top 3");
    for (const p of placings(d.last)) {
      const li = el("li");
      const row = who(p);
      li.append(el("span", "p", String(p.place)));
      const icon = row ? stockOf(row.main) : null;
      li.append(icon || el("span"));
      li.append(el("b", null, p.tag));
      top.append(li);
    }
    body.append(meta, el("h3", null, ev.name), top);
    a.append(body, duo(d, "art", "n"));
    return a;
  }

  // The champion's portrait as a duotone with the entrants over it.
  function duo(d, cls, ncls) {
    const ev = d.last.summary;
    const champ = placings(d.last).find((p) => p.place === 1);
    const row = champ ? ladderOf(d.board)(champ) : null;
    const box = el("div", cls + " duo");
    const pic = row ? cssOf(row.main) : null;
    if (pic) box.append(pic);
    const n = el("span", ncls);
    n.append(el("small", null, "Entrants"), String(ev.entrants || 0));
    box.append(n);
    return box;
  }

  function drawLastA(d) {
    const host = $("a-last-box");
    const out = [];
    if (d.recent) out.push(AB.broadcast(d.recent, d.detail, { mini: true }));
    if (d.last) out.push(posterA(d));
    host.replaceChildren(...(out.length ? out : [el("div", "ld-num ld-n52 t-2", dash)]));
  }

  // The top three as trading cards: #1 raised in the middle, a medal for each place.
  function drawFan(board) {
    const fan = $("a-fan");
    const top = (board ? board.players || [] : []).filter((p) => p.rank <= 3);
    const out = [];
    for (const p of top) {
      const host = el("div");
      AB.tradingCard(host, Object.assign({}, p, { season: board.season, season_no: board.season_no }), {
        href: profile(p.account_id), frame: ["gold", "silver", "bronze"][p.rank - 1],
        medal: { place: p.rank, event: board.season }, medalLabel: "Ladder", cls: "f" + p.rank,
      });
      out.push(host);
    }
    const more = el("div", "fan-more");
    more.append(el("span", null, board ? board.season : dash));
    const next = (board ? board.players || [] : []).filter((p) => p.rank === 4 || p.rank === 5);
    if (next.length) more.append(link(next.map((p) => "#" + p.rank + " " + p.name + " " + Math.round(p.rating)).join("  /  ") + " ▸", "/ladder"));
    fan.replaceChildren(...out, more);
    fan.hidden = !board;
  }

  // The day's movers as the ladder's slanted rows: place now, main, tag, the places moved, the
  // rating and the change.
  function moverRow(p) {
    const li = el("li", "rw rw-mv" + (p.change > 0 ? " up" : ""));
    const strip = el("span", "rw-sl");
    strip.setAttribute("aria-hidden", "true");
    const pic = cssOf(p.main);
    if (pic) strip.append(pic);
    const stock = el("span", "rw-st");
    const icon = stockOf(p.main);
    if (icon) stock.append(icon);
    const who = el("span", "rw-who");
    who.append(link(p.name, profile(p.account_id), "rw-tag"),
      el("span", "rw-ch num", (p.rank_before ? "#" + p.rank_before : dash) + " ▸ #" + p.rank));
    const rt = el("span", "rw-rt");
    rt.append(el("b", null, String(Math.round(p.rating))), AB.ratingDelta(p.change));
    li.append(strip, el("span", "rw-rk", String(p.rank)), stock, who, rt);
    return li;
  }

  function movers(d) {
    return d.home && Array.isArray(d.home.movers) ? d.home.movers : [];
  }

  function drawMoversA(d) {
    const rows = movers(d).map(moverRow);
    if (!rows.length) {
      const li = el("li", "rw rw-mv");
      li.append(el("span", "rw-rk", dash));
      rows.push(li);
    }
    $("a-movers").replaceChildren(...rows);
  }

  function renderA(d) {
    once("liveA", [d.running.map((r) => [r.ev, r.line, r.bestOf, r.streamed]), d.ladderLive, d.board && d.board.queued,
      d.board && d.board.total, d.home && d.home.sets_since, d.board && d.board.players], () => drawLiveA(d));
    const next = nextUp(d.events);
    once("doorsA", [d.board && d.board.queued, d.board && d.board.total, next, d.signedIn], () => drawDoors($("a-doors"), d, next));
    once("nextA", [next, d.home && d.home.formats], () => drawNextA(d, next));
    once("lastA", [d.recent, d.detail, d.last, d.home && d.home.formats, d.board && d.board.players], () => drawLastA(d));
    once("fan", [d.board && d.board.players.slice(0, 5), d.board && d.board.season], () => drawFan(d.board));
    once("moversA", movers(d), () => drawMoversA(d));
  }

  // ---- B: the poster --------------------------------------------------------------------------

  // The final's score, winner first: the grand final (its reset when played), else the last
  // round's set; null before a score is known.
  function finalScore(view) {
    const b = view && view.bracket;
    if (!b || !Array.isArray(b.sets)) return null;
    const gf = b.sets.filter((s) => s.side === "GrandFinal");
    const pool = gf.length ? gf : b.sets.filter((s) => s.side === "Winners");
    const set = pool.filter((s) => s.state && s.state.Done).sort((x, y) => y.round - x.round)[0];
    const sc = set ? (view.scores || []).find(([id]) => id === set.id) : null;
    if (!sc) return null;
    const [a, c] = sc[1];
    return Math.max(a, c) + "–" + Math.min(a, c);
  }

  function drawCover(d) {
    const cover = $("b-cover");
    cover.hidden = !d.last;
    if (!d.last) return;
    const ev = d.last.summary;
    const who = ladderOf(d.board);
    const body = el("div", "cv-body");
    const meta = el("div", "p-meta");
    const l = el("span");
    l.append(el("b", null, "Latest"), " " + (knownTime(ev.starts_at) ? day(ev.starts_at) : dash));
    meta.append(l, el("span", null, formatOf(d, ev.id) || ""));
    const h = el("h2", "cv-ev");
    h.id = "b-ev";
    h.append(link(ev.name, eventHref(ev.id)));
    const top = placings(d.last);
    const champ = top.find((p) => p.place === 1);
    const row = champ ? who(champ) : null;
    const box = el("div", "cv-champ");
    if (row && d.board) {
      const host = el("div");
      AB.tradingCard(host, Object.assign({}, row, { season: d.board.season, season_no: d.board.season_no }),
        { href: profile(row.account_id), frame: "gold", medal: { place: 1, event: ev.name }, medalLabel: "Champion" });
      box.append(host);
    }
    const facts = el("dl");
    const c = el("div");
    const dd = el("dd");
    dd.append(champ ? link(champ.tag, playerHref(champ.tag)) : dash);
    c.append(el("dt", null, "Champion"), dd);
    facts.append(c);
    const score = finalScore(d.lastView);
    if (score) {
      const g = el("div");
      g.append(el("dt", null, "Grand final"), el("dd", "cv-score num", score));
      facts.append(g);
    }
    box.append(facts);
    const pod = el("nav", "cv-pod");
    pod.setAttribute("aria-label", "Top 3");
    for (const p of top) {
      const r = who(p);
      const a = link("", playerHref(p.tag));
      const ch = el("span", "ch");
      if (r && Array.isArray(r.main)) {
        const icon = stockOf(r.main);
        if (icon) ch.append(icon);
        ch.append(charName(r.main[0]));
      }
      a.append(el("span", "pl num", String(p.place)), el("span", "nm", p.tag), ch);
      pod.append(a);
    }
    body.append(meta, h, box, pod);
    cover.replaceChildren(body, duo(d, "cv-art", "big"));
  }

  // The next bracket on paper: its day and time, entrants, name, the countdown, Enter ▸ and Bracket ▸.
  function drawNextB(d, next) {
    const nx = $("b-next");
    if (!next) {
      nx.replaceChildren(el("div", "p-meta", "Next"), el("h2", null, dash));
      return;
    }
    const t = knownTime(next.starts_at) ? next.starts_at : null;
    const meta = el("div", "p-meta");
    const l = el("span");
    l.append(el("b", null, "Next"), " " + (t ? day(t) + " " + clock(t) : dash));
    meta.append(l, el("span", null, (next.entrants || 0) + " entrants"));
    const h = el("h2");
    h.id = "b-nx";
    h.append(link(next.name, eventHref(next.id)));
    const parts = [meta, h];
    let cd = null;
    if (t) {
      cd = el("div", "cd cdp");
      cd.setAttribute("role", "timer");
      for (const [k, label] of [["d", "Days"], ["h", "Hours"], ["m", "Min"], ["s", "Sec"]]) {
        const g = el("div", "cdp-g");
        const b = el("b", "num", "00");
        b.dataset.p = k;
        g.append(b, el("span", null, label));
        cd.append(g);
      }
      parts.push(cd);
    }
    const go = el("div", "nx-go");
    go.append(link("Enter ▸", eventHref(next.id) + "#ev-client", "ink-btn"), link("Bracket ▸", eventHref(next.id), "ink-btn line"));
    parts.push(go);
    nx.replaceChildren(...parts);
    if (cd) stops.nextB = AB.countdown(cd, t);
  }

  // The top five on paper: place, main, tag with the character and record, rating, last change.
  function drawChart(board) {
    $("b-season").textContent = board ? board.season : "";
    const rows = (board ? board.players || [] : []).filter((p) => p.rank <= 5).map((p) => {
      const li = el("li");
      const a = link("", profile(p.account_id));
      const main = Array.isArray(p.main) ? p.main : null;
      const nm = el("span", "nm", p.name);
      nm.append(el("small", null, (main ? charName(main[0]) + " " : "") + p.wins + dash + p.losses));
      a.append(el("span", "rk num", String(p.rank)), stockOf(main) || el("span"), nm, el("span", "rt", String(Math.round(p.rating))));
      a.append(typeof p.delta === "number" ? AB.ratingDelta(p.delta) : el("span"));
      li.append(a);
      return li;
    });
    $("b-chart").replaceChildren(...(rows.length ? rows : [el("li", "rk", dash)]));
  }

  function drawMoversB(d) {
    const rows = movers(d).map((p) => {
      const li = el("li");
      const a = link("", profile(p.account_id));
      const n = Math.round(p.change);
      a.append(el("span", "nm", p.name), el("span", "ft num", (p.rank_before ? "#" + p.rank_before : dash) + " ▸ #" + p.rank),
        el("span", "d num " + (n > 0 ? "up" : "dn"), (n > 0 ? "▲" : n < 0 ? "▼" : "") + Math.abs(n)));
      li.append(a);
      return li;
    });
    $("b-movers").replaceChildren(...(rows.length ? rows : [el("li", "nm", dash)]));
  }

  function renderB(d) {
    once("cover", [d.last, d.lastView, d.home && d.home.formats, d.board && d.board.players, d.board && d.board.season], () => drawCover(d));
    const next = nextUp(d.events);
    once("nextB", next, () => drawNextB(d, next));
    once("doorsB", [d.board && d.board.queued, d.board && d.board.total, next, d.signedIn], () => drawDoors($("b-doors"), d, next));
    once("chart", [d.board && d.board.players.slice(0, 5), d.board && d.board.season], () => drawChart(d.board));
    once("moversB", movers(d), () => drawMoversB(d));
  }

  // ---- the page -------------------------------------------------------------------------------

  let shown = false;
  async function refresh() {
    try {
      const d = await load();
      setNotice("status", "");
      const live = d.running.length + d.ladderLive.length > 0;
      $("hm-a").hidden = !live;
      $("hm-b").hidden = live;
      if (live) renderA(d);
      else renderB(d);
      creditIfArt($("main"));
      $("main").removeAttribute("aria-busy");
      shown = true;
    } catch (err) {
      if (!shown) setNotice("status", errorLabel(err));
    }
  }

  AB.poll(refresh, POLL_MS);
  AB.highlightStrip(document.getElementById("hl-strip"), "");
})();
