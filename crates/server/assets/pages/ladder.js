// The ladder leaderboard: /ladder. Sets being played now (only while one is), the top three as
// trading cards on a podium, everyone from #4 down as slanted rows (rating and its change in the
// last set, the last five sets, dashed breaks at multiples of 50 rating points), and the latest sets
// as small broadcast cards. The signed-in player's row is raised. Polls every ten seconds; each
// part is drawn again only when its data changes, so the podium's entrance plays once.
(function () {
  const POLL_MS = 10000;
  // A tier break wherever the rating drops past a multiple of this.
  const TIER_STEP = 50;
  const { el, getJson, setNotice, art, charName, signed, stat, errorLabel, creditIfArt } = AB;
  const $ = (id) => document.getElementById(id);
  const dash = "–";
  const drawn = {};
  const setCache = new Map();

  // Draws a part only when its data changed since the last drawing.
  function once(part, data, draw) {
    const key = JSON.stringify([data, !!AB.ART]);
    if (drawn[part] === key) return;
    drawn[part] = key;
    draw();
  }

  const profile = (id) => "/ladder/players/" + encodeURIComponent(id);

  function playerLink(p, text, cls) {
    const a = el("a", cls || null, text === undefined ? p.name : text);
    a.href = profile(p.account_id);
    return a;
  }

  // The last five sets as slanted W/L chips, oldest first; empty slots when fewer.
  function chips(form) {
    const last = (form || "").slice(-5).split("").filter((c) => c === "W" || c === "L");
    const ol = el("ol", "lad-chips");
    ol.setAttribute("aria-label", "Last 5" + (last.length ? " · " + last.join(" ") : ""));
    for (const c of last) ol.append(el("li", c === "W" ? "w" : "l", c));
    for (let i = last.length; i < 5; i++) ol.append(el("li", "e"));
    return ol;
  }

  // ---- live: every set being played now ------------------------------------------------------

  function drawLive(live) {
    const list = $("lv-list");
    list.replaceChildren(...live.map((s) => AB.ladderLive(s)));
    list.hidden = !live.length;
  }

  // ---- the podium: #1 raised in the middle, #2 left, #3 right --------------------------------

  function drawPodium(top, data) {
    const pod = $("pod");
    const slots = [];
    for (const p of top) {
      const slot = el("li", "slot s" + p.rank);
      const host = el("div");
      AB.tradingCard(host, Object.assign({}, p, { season: data.season, season_no: data.season_no }),
        // The podium's frames follow the plinths: gold, silver, bronze.
        { href: profile(p.account_id), frame: ["gold", "silver", "bronze"][p.rank - 1] });
      const plinth = el("div", "plinth");
      plinth.setAttribute("aria-hidden", "true");
      plinth.append(el("b", null, String(p.rank)));
      slot.append(host, plinth);
      slots.push(slot);
    }
    pod.replaceChildren(...slots);
    pod.hidden = !slots.length;
  }

  // ---- rankings from #4 down ------------------------------------------------------------------

  function row(p, isMe) {
    const li = el("li", "rw" + (isMe ? " me" : ""));
    const main = Array.isArray(p.main) ? p.main : null;
    const strip = el("span", "rw-sl");
    strip.setAttribute("aria-hidden", "true");
    const pic = art(main, "css");
    if (pic) {
      pic.addEventListener("error", () => pic.remove());
      strip.append(pic);
    }
    const stock = el("span", "rw-st");
    const icon = art(main, "stock");
    if (icon) {
      icon.addEventListener("error", () => icon.remove());
      stock.append(icon);
    }
    const who = el("span", "rw-who");
    who.append(playerLink(p, isMe ? "You" : p.name, "rw-tag"));
    const ch = el("span", "rw-ch");
    if (main) ch.append(charName(main[0]));
    if (p.provisional) ch.append(el("span", "ld-chip", "Provisional"));
    who.append(ch);
    const wl = el("span", "rw-wl num", p.wins + dash + p.losses);
    wl.append(el("small", null, "RD " + Math.round(p.rd)));
    const rt = el("span", "rw-rt");
    rt.append(el("b", null, String(Math.round(p.rating))));
    if (typeof p.delta === "number") rt.append(AB.ratingDelta(p.delta));
    li.append(strip, el("span", "rw-rk", String(p.rank)), stock, who, wl, chips(p.form), rt);
    return li;
  }

  function tier(at) {
    const li = el("li", "tier");
    li.setAttribute("aria-hidden", "true");
    const s = el("span");
    s.append(el("i", "num", String(at)));
    li.append(s);
    return li;
  }

  // Where the tier breaks go: after row i, the highest multiple of TIER_STEP that every
  // established row above reaches and none below does (the board orders by conservative rating,
  // so the shown ratings need not fall row by row). Provisional rows get none.
  function breaks(rest) {
    const est = rest.filter((p) => !p.provisional).map((p) => p.rating);
    const out = new Map();
    let minAbove = Infinity;
    for (let i = 0; i < est.length - 1; i++) {
      minAbove = Math.min(minAbove, est[i]);
      const maxBelow = Math.max(...est.slice(i + 1));
      const t = Math.floor(minAbove / TIER_STEP) * TIER_STEP;
      if (t > maxBelow) out.set(i, t);
    }
    return out;
  }

  function drawRows(rest, meId) {
    const rows = [];
    const at = breaks(rest);
    rest.forEach((p, i) => {
      rows.push(row(p, p.account_id === meId));
      if (at.has(i)) rows.push(tier(at.get(i)));
    });
    if (!rows.length) {
      const li = el("li", "rw rw-empty");
      li.append(el("span", "rw-rk", dash));
      rows.push(li);
    }
    $("board-rows").replaceChildren(...rows);
  }

  // ---- the side: you (signed in), then the latest sets -----------------------------------------

  function youBox(p) {
    const b = el("div", "ld-box lad-you");
    b.append(el("div", "t-label", "You · #" + p.rank));
    const line = el("div", "ld-row");
    line.append(el("span", "ld-num ld-n52", String(Math.round(p.rating))));
    if (typeof p.delta === "number") {
      const d = Math.round(p.delta);
      line.append(el("span", "ld-num ld-n52" + (d > 0 ? " ld-acc" : " t-2"), signed(d)));
    }
    b.append(line);
    b.append(AB.spark(p.trend, { width: 340, height: 56, color: "#8a93a6", stroke: 2, dot: true, label: "Rating · last 10" }));
    const facts = el("dl", "ld-facts");
    facts.append(stat("Last 10", p.last10[0] + dash + p.last10[1]), stat("Season", p.wins + dash + p.losses));
    b.append(facts);
    const go = el("div", "ld-actions");
    const a = el("a", "btn", "Profile ▸");
    a.href = profile(p.account_id);
    go.append(a);
    b.append(go);
    return b;
  }

  function drawYou(mine) {
    const old = $("ld-side").querySelector(".lad-you");
    if (old) old.remove();
    if (mine) $("ld-side").prepend(youBox(mine));
  }

  // A finished set does not change: its detail is fetched once.
  async function details(recent) {
    const out = [];
    for (const s of recent) {
      if (!setCache.has(s.id)) {
        setCache.set(s.id, await getJson("/ladder/api/sets/" + encodeURIComponent(s.id)).catch(() => null));
      }
      out.push(setCache.get(s.id));
    }
    return out;
  }

  function drawSets(recent, detail) {
    $("lad-feed").replaceChildren(...recent.map((s, i) => AB.broadcast(s, detail[i], { mini: true })));
    $("lad-sets").hidden = !recent.length;
  }

  async function me() {
    try { return (await getJson("/ladder/api/me")).account_id; } catch (_) { return null; }
  }

  let meId;
  let failed = false;
  async function refresh() {
    try {
      if (meId === undefined) meId = await me();
      const data = await getJson("/ladder/api/leaderboard");
      const recent = Array.isArray(data.recent) ? data.recent : [];
      const detail = await details(recent);
      if (failed) setNotice("status", "");
      failed = false;
      once("head", [data.season, data.total, data.sets, data.queued], () => {
        $("ld-where").replaceChildren(el("i", null, data.season));
        $("ld-where").hidden = false;
        $("ld-stats").replaceChildren(stat("Players", String(data.total)), stat("Sets", String(data.sets)),
          stat("In queue", String(data.queued)));
      });
      const live = Array.isArray(data.live) ? data.live : [];
      once("live", live, () => drawLive(live));
      const players = data.players || [];
      const top = players.filter((p) => p.rank <= 3);
      const rest = players.filter((p) => p.rank > 3);
      once("podium", [top, data.season, data.season_no], () => drawPodium(top, data));
      once("rows", [rest, meId], () => drawRows(rest, meId));
      const mine = players.find((p) => p.account_id === meId) || null;
      once("you", mine, () => drawYou(mine));
      once("sets", [recent, detail], () => drawSets(recent, detail));
      creditIfArt($("main"));
      $("main").removeAttribute("aria-busy");
    } catch (e) {
      failed = true;
      if (!drawn.head) setNotice("status", errorLabel(e));
    }
  }

  AB.poll(refresh, POLL_MS);
  AB.highlightStrip(document.getElementById("hl-strip"), "");
})();
