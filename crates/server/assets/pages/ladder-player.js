// A ladder player: /ladder/players/{id}. The rating and its change in the last set, the
// season's rating line, and recent sets with a W/L badge, the win% line, the change and the recap.
(function () {
  const { el, getJson, setNotice, spark, art, creditIfArt } = AB;
  const $ = (id) => document.getElementById(id);
  const id = location.pathname.split("/").pop();
  const minus = "−";
  const dash = "–";
  const signed = (n) => (n > 0 ? "+" : n < 0 ? minus : "±") + Math.abs(n);
  const STATE = { active: "Live", disputed: "Disputed", void: "Void" };

  function stat(label, value, cls, sub) {
    const box = el("div");
    const dd = el("dd", "ld-num" + (cls ? " " + cls : ""), value);
    box.append(el("dt", "t-label", label), dd);
    if (sub) box.append(sub);
    return box;
  }

  function deltaSpan(d, suffix) {
    const n = Math.round(d);
    return el("span", n > 0 ? "delta-up" : "delta-down", signed(n) + (suffix || ""));
  }

  function badge(s) {
    if (s.result === "won") return el("span", "badge-w", "W " + s.wins[0] + dash + s.wins[1]);
    if (s.result === "lost") return el("span", "badge-l", "L " + s.wins[0] + dash + s.wins[1]);
    return el("span", "ld-chip", (STATE[s.result] || s.result) + " " + s.wins[0] + dash + s.wins[1]);
  }

  function setRow(s) {
    const tr = el("tr");
    const res = el("td");
    res.append(badge(s));
    const opp = el("td", "ld-who");
    const a = el("a", null, "vs " + s.opponent);
    a.href = "/ladder/players/" + encodeURIComponent(s.opponent_id);
    const icon = art(s.opponent_main, "stock");
    if (icon) opp.append(icon);
    opp.append(a);
    const wp = el("td", "wide");
    if (s.winprob && s.winprob.length) {
      wp.append(spark(s.winprob, { width: 90, height: 18, stroke: 1.2, color: "#e9edf5", min: 0, max: 1,
        label: "Win% · set" }));
    }
    const ch = el("td", "n");
    if (typeof s.delta === "number") ch.append(deltaSpan(s.delta));
    else ch.textContent = dash;
    const set = el("td", "n q wide");
    const sl = el("a", null, "#" + s.id);
    sl.href = "/ladder/sets/" + encodeURIComponent(s.id);
    set.append(sl);
    const go = el("td", "r");
    if (s.share_id || s.recap) {
      const r = el("a", "ld-go", "Recap ▸");
      r.href = s.recap || "/r/" + encodeURIComponent(s.share_id);
      go.append(r);
    }
    tr.append(res, opp, wp, ch, set, go);
    return tr;
  }

  // The stream overlays' URLs carry the player's own key: shown on their own page only, signed
  // in. Rotate replaces the key at once (the old URLs stop working).
  function overlayBox(key) {
    const b = el("div", "ld-box");
    b.id = "ld-overlays";
    b.append(el("div", "t-label ld-ov-head", "Overlays"));
    for (const [kind, label] of [["scorebug", "Scorebug"], ["swing", "Swing"], ["recap", "Recap"]]) {
      b.append(el("div", "t-label", label), el("div", "ld-url", location.origin + "/overlay/" + key + "/" + kind));
    }
    const go = el("div", "ld-actions");
    const rot = el("button", "btn", "Rotate");
    rot.type = "button";
    rot.addEventListener("click", async () => {
      rot.disabled = true;
      try {
        const res = await fetch("/ladder/api/overlay-key/rotate", {
          method: "POST",
          headers: { "content-type": "application/json", "x-ab-csrf": "1", accept: "application/json" },
          body: "{}",
        });
        if (!res.ok) throw new Error(String(res.status));
        b.replaceWith(overlayBox((await res.json()).key));
      } catch (_) {
        rot.textContent = "Failed";
        rot.disabled = false;
      }
    });
    go.append(rot);
    b.append(go);
    return b;
  }

  async function ownOverlays(account) {
    try {
      const m = await getJson("/ladder/api/me");
      if (m.account_id !== account) return;
      const k = await getJson("/ladder/api/overlay-key");
      $("ld-side").append(overlayBox(k.key));
    } catch (_) {
      // Signed out, or no ladder: nothing to show.
    }
  }

  getJson("/ladder/api/players/" + encodeURIComponent(id)).then((p) => {
    // The player's trading card (AB.tradingCard): click, tap, Enter or Space flips it.
    AB.tradingCard($("tc-host"), p);
    document.getElementById("title").textContent = p.name;
    $("ld-where").textContent = "Ladder · " + p.season + (p.provisional ? " · Provisional" : "");
    $("ld-name").textContent = p.name;
    const icon = art(p.main, "stock", "ab-stock-big");
    if (icon) $("ld-name").prepend(icon);

    const sub = typeof p.last_delta === "number" ? deltaSpan(p.last_delta, " last set") : null;
    if (sub) sub.classList.add("ld-sub");
    $("ld-stats").append(
      stat("Rank", p.rank ? "#" + p.rank : dash),
      stat("W–L", p.wins + dash + p.losses),
      stat("Rating", String(Math.round(p.rating)), null, sub));

    const line = p.rating_history.map((h) => h.rating);
    $("ld-line-label").textContent = "Rating · " + p.season;
    if (line.length) {
      $("ld-line-range").textContent = "Low " + Math.round(Math.min(...line)) + " · High " + Math.round(Math.max(...line));
      const s = spark(line, { width: 900, height: 280, stroke: 2.5, color: "#8a93a6", dot: true,
        label: "Rating · season" });
      s.classList.add("ld-chart");
      $("ld-line").append(s);
    } else {
      $("ld-line").append(el("div", "ld-num ld-big t-2", dash));
    }

    const side = $("ld-side");
    const season = el("div", "ld-box");
    season.append(el("div", "t-label", "Season"));
    const facts = el("dl", "ld-facts");
    facts.append(
      stat("Sets", String(p.sets_played)),
      stat("RD", String(Math.round(p.rd))),
      stat("Peak", line.length ? String(Math.round(Math.max(...line))) : dash),
      stat("Start", line.length ? String(Math.round(line[0])) : dash));
    season.append(facts);
    side.append(season);
    const last = p.sets.find((s) => s.result === "won" || s.result === "lost");
    if (last) {
      const b = el("div", "ld-box");
      b.append(el("div", "t-label", "Last set · #" + last.id));
      const r = el("div", "ld-row");
      r.append(el("span", "ld-num ld-n52", (last.result === "won" ? "W " : "L ") + last.wins[0] + dash + last.wins[1]));
      if (typeof last.delta === "number") {
        const d = Math.round(last.delta);
        r.append(el("span", "ld-num ld-n52" + (d > 0 ? " ld-acc" : " t-2"), signed(d)));
      }
      b.append(r, el("div", "t-2", "vs " + last.opponent));
      if (last.winprob && last.winprob.length) {
        b.append(spark(last.winprob, { width: 340, height: 48, stroke: 1.5, color: "#e9edf5", min: 0, max: 1,
          label: "Win% · set" }));
      }
      if (last.share_id) {
        const go = el("div", "ld-actions");
        const a = el("a", "btn", "Recap ▸");
        a.href = "/r/" + encodeURIComponent(last.share_id);
        go.append(a);
        b.append(go);
      }
      side.append(b);
    }

    if (p.account_id !== undefined) ownOverlays(Number(p.account_id));

    const rows = $("ld-sets");
    for (const s of p.sets) rows.append(setRow(s));
    if (!p.sets.length) {
      const tr = el("tr");
      tr.append(el("td", "n q", dash));
      rows.append(tr);
    }
    creditIfArt($("main"));
    $("main").removeAttribute("aria-busy");
  }).catch((e) => setNotice("status", "Error " + (e.status || "–")));
  // This player's featured clips (their Highlights page setting applies too).
  if (/^\d+$/.test(id)) AB.highlightStrip(document.getElementById("hl-strip"), "?player=" + id);
})();
