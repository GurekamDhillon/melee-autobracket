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

  // ---- the player's trading card ------------------------------------------------------------
  // A metallic frame by rank (TIERS: the best rank each frame starts at; copper below them), the
  // main's render from the art pack (else the character's name as type), tag, rank, rating and
  // the card number. Click, tap, Enter or Space flips it to the back: record, win%, peak, best
  // matchup and the last ten sets. Tilt and foil follow a fine pointer; a still card under
  // reduced motion and on touch.
  const TIERS = [[3, "gold"], [10, "silver"]];
  const tierOf = (rank) => (TIERS.find(([top]) => rank && rank <= top) || [0, "copper"])[1];
  const { charName } = AB;
  const still = () => matchMedia("(prefers-reduced-motion: reduce)").matches;

  function tcHead(p) {
    const head = el("div", "tc-head");
    head.append(el("b", null, p.name), el("span", "num", p.rank ? "#" + p.rank : dash));
    return head;
  }

  function tcFoot(p, label, value) {
    const foot = el("div", "tc-foot");
    const left = el("div");
    left.append(el("span", "tc-big num", value), el("span", "t-label", label));
    const cn = el("span", "tc-cn num", (p.rank ? "#" + p.rank : "#" + dash) + " / S" + (p.season_no || 1));
    cn.prepend(el("i"));
    foot.append(left, cn);
    return foot;
  }

  function tcFront(p) {
    const face = el("div", "tc-face tc-front");
    const main = Array.isArray(p.main) ? p.main : null;
    const name = main ? charName(main[0]) : null;
    const win = el("div", "tc-win");
    win.append(el("span", "tc-type", name || p.name));
    const pic = art(main, "css", "tc-pic");
    if (pic) {
      pic.alt = name || "";
      pic.addEventListener("error", () => {
        pic.remove();
        win.classList.remove("tc-art");
      });
      win.classList.add("tc-art");
      win.prepend(pic);
    }
    const line = el("div", "tc-line");
    const who = el("span");
    const icon = art(main, "stock");
    if (icon) {
      icon.addEventListener("error", () => icon.remove());
      who.append(icon);
    }
    who.append(name || dash);
    line.append(who, el("span", null, p.season));
    face.append(tcHead(p), win, line, tcFoot(p, "Rating", String(Math.round(p.rating))));
    return face;
  }

  function tcBack(p) {
    const face = el("div", "tc-face tc-back");
    face.setAttribute("aria-hidden", "true");
    const facts = el("dl", "tc-facts");
    const played = p.wins + p.losses;
    facts.append(
      stat("W–L", p.wins + dash + p.losses),
      stat("Win%", played ? Math.round((100 * p.wins) / played) + "%" : dash),
      stat("Peak", typeof p.peak === "number" ? String(Math.round(p.peak)) : dash));
    const best = p.best_matchup;
    const mu = el("div", "tc-mu");
    const dd = el("dd");
    if (best && Array.isArray(best.main)) {
      const who = el("span", "tc-mu-who");
      const icon = art(best.main, "stock");
      if (icon) {
        icon.addEventListener("error", () => icon.remove());
        who.append(icon);
      }
      who.append(charName(best.main[0]));
      dd.append(who, el("span", "num", best.wins + dash + (best.sets - best.wins)));
    } else {
      dd.append(el("span", "ld-num", dash));
    }
    mu.append(el("dt", "t-label", "Best matchup"), dd);
    facts.append(mu);
    const form = el("div", "tc-form");
    const ten = p.sets.filter((s) => s.result === "won" || s.result === "lost").slice(0, 10).reverse();
    const chips = el("ol", "tc-chips");
    chips.setAttribute("aria-label", "Last 10");
    for (const s of ten) {
      const won = s.result === "won";
      chips.append(el("li", won ? "w" : "l", won ? "W" : "L"));
    }
    form.append(el("div", "t-label", "Last 10"), ten.length ? chips : el("span", "ld-num", dash));
    face.append(tcHead(p), facts, form, tcFoot(p, "Sets", String(p.sets_played)));
    return face;
  }

  function tradingCard(p) {
    const host = $("tc-host");
    const tier = tierOf(p.rank);
    host.className = "tc-host tc-" + tier;
    const tilt = el("div", "tc-tilt");
    const card = el("div", "tc");
    const front = tcFront(p);
    const back = tcBack(p);
    card.append(front, back);
    const flip = el("button", "tc-flip");
    flip.type = "button";
    flip.setAttribute("aria-pressed", "false");
    flip.setAttribute("aria-label", "Flip");
    flip.addEventListener("click", () => {
      const on = card.classList.toggle("flipped");
      flip.setAttribute("aria-pressed", String(on));
      front.setAttribute("aria-hidden", String(on));
      back.setAttribute("aria-hidden", String(!on));
    });
    tilt.append(card, flip);
    // Tilt and foil for a mouse or pen; a touch leaves the card still.
    const rest = () => {
      tilt.style.setProperty("--rx", "0deg");
      tilt.style.setProperty("--ry", "0deg");
      tilt.classList.remove("lit");
    };
    tilt.addEventListener("pointermove", (e) => {
      if (e.pointerType === "touch" || still()) return;
      const r = tilt.getBoundingClientRect();
      const x = Math.min(1, Math.max(0, (e.clientX - r.left) / r.width));
      const y = Math.min(1, Math.max(0, (e.clientY - r.top) / r.height));
      tilt.style.setProperty("--mx", (x * 100).toFixed(1) + "%");
      tilt.style.setProperty("--my", (y * 100).toFixed(1) + "%");
      tilt.style.setProperty("--rx", ((x - 0.5) * 16).toFixed(2) + "deg");
      tilt.style.setProperty("--ry", ((0.5 - y) * 16).toFixed(2) + "deg");
      tilt.classList.add("lit");
    });
    tilt.addEventListener("pointerleave", rest);
    tilt.addEventListener("pointercancel", rest);
    host.replaceChildren(tilt);
    host.hidden = false;
  }

  getJson("/ladder/api/players/" + encodeURIComponent(id)).then((p) => {
    tradingCard(p);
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
})();
