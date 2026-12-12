// A ladder set: /ladder/sets/{id}. The result first, as the recap's Result card has it (from the
// signed-in player's side when they played it), then every game with whether it counted, and
// each player's rating change and recap.
(function () {
  const { el, getJson, setNotice, charName, stageName, art, creditIfArt } = AB;
  const $ = (id) => document.getElementById(id);
  const id = location.pathname.split("/").pop();
  const minus = "−";
  const dash = "–";
  const signed = (n) => (n > 0 ? "+" : n < 0 ? minus : "±") + Math.abs(n);
  const STATE = { active: "Live", disputed: "Disputed", void: "Void", done: "Done" };
  const GAME_STATE = { counted: "Counted", excluded: "Excluded", disputed: "Disputed", pending: "Pending" };

  function stat(label, value, cls, sub) {
    const box = el("div");
    box.append(el("dt", "t-label", label), el("dd", "ld-num" + (cls ? " " + cls : ""), value));
    if (sub) box.append(sub);
    return box;
  }

  function change(p) {
    return typeof p.rating_after === "number" ? Math.round(p.rating_after - p.rating_before) : null;
  }

  function playerLink(p) {
    const a = el("a", null, p.name);
    a.href = "/ladder/players/" + encodeURIComponent(p.account_id);
    return a;
  }

  function playerBox(p, won) {
    const b = el("div", "ld-box");
    const head = el("div", "ld-row");
    const who = el("span", "ld-who");
    const icon = art(p.main, "stock");
    if (icon) who.append(icon);
    who.append(playerLink(p));
    head.append(who);
    if (won) head.append(el("span", "badge-w", "W"));
    b.append(head);
    const d = change(p);
    if (d !== null) {
      const r = el("div", "ld-row");
      r.append(el("span", "ld-num ld-n52", String(Math.round(p.rating_after))),
        el("span", "ld-num ld-n52" + (d > 0 ? " ld-acc" : " t-2"), signed(d)));
      b.append(r, el("div", "t-label", Math.round(p.rating_before) + " → " + Math.round(p.rating_after)));
    }
    if (p.share_id) {
      const go = el("div", "ld-actions");
      const a = el("a", "btn", "Recap ▸");
      a.href = "/r/" + encodeURIComponent(p.share_id);
      go.append(a);
      b.append(go);
    }
    return b;
  }

  // `clip`: when set, the game gets a Clip button that opens the clip panel for it.
  function gameRow(s, g, clip) {
    const tr = el("tr");
    const who = g.winner === 0 ? s.a.name : g.winner === 1 ? s.b.name : dash;
    const seen = [g.seen_a ? s.a.name : null, g.seen_b ? s.b.name : null].filter(Boolean).join(" · ") || dash;
    const stocks = g.stocks_a === null || g.stocks_b === null ? dash : g.stocks_a + dash + g.stocks_b;
    const state = el("td", "q", g.held ? "Held" : GAME_STATE[g.state] || g.state);
    if (g.reason) state.append(" ", el("span", "ld-chip", g.reason));
    // A lone upload from the opponent's game: confirm it, or dispute it.
    if (g.answer) {
      for (const [label, path] of [["Confirm", "confirm"], ["Dispute", "dispute"]]) {
        const btn = el("button", "btn", label);
        btn.type = "button";
        btn.addEventListener("click", async () => {
          btn.disabled = true;
          const r = await fetch("/ladder/api/sets/" + encodeURIComponent(s.id) + "/games/" + g.id + "/" + path, {
            method: "POST",
            headers: { "x-ab-csrf": "1", accept: "application/json" },
          });
          if (r.ok) location.reload();
          else { btn.disabled = false; setNotice("status", "Error " + r.status); }
        });
        state.append(" ", btn);
      }
    }
    if (clip && g.state === "counted" && g.game_no) {
      const btn = el("button", "btn btn-sm", "Clip");
      btn.type = "button";
      btn.addEventListener("click", () => clip(g.game_no));
      state.append(" ", btn);
    }
    const chars = el("td", "q wide", charName(g.char_a) + " · " + charName(g.char_b));
    const ia = art([g.char_a, g.costume_a], "stock"), ib = art([g.char_b, g.costume_b], "stock");
    if (ia && ib) chars.replaceChildren(ia, charName(g.char_a) + " · ", ib, charName(g.char_b));
    tr.append(el("td", "n", g.game_no ? String(g.game_no) : dash), el("td", null, stageName(g.stage)),
      chars, el("td", "ld-who", who),
      el("td", "n", stocks), state, el("td", "q wide", seen));
    return tr;
  }

  // The upload's refusals by code (the pages never show a server message).
  const UPLOAD_REFUSAL = {
    not_in_set: "Wrong set", too_large: "Too large", bad_replay: "Unreadable replay",
    wrong_game: "Wrong game", uid_mismatch: "Uid mismatch",
    too_many_games: "Game limit", game_key_conflict: "Already uploaded",
  };

  // A set player not on our client drops their .slp files here (one request per file, as the
  // file's bytes); the games table then shows each game as recorded.
  function uploads(setId) {
    const drop = $("ld-drop"), input = $("ld-files"), state = $("ld-drop-state");
    drop.hidden = false;
    async function send(files) {
      const lines = [];
      let any = false;
      for (const f of files) {
        state.textContent = "Uploading " + f.name + "…";
        const r = await fetch("/ladder/api/sets/" + encodeURIComponent(setId) + "/replays", {
          method: "POST",
          headers: { "x-ab-csrf": "1", accept: "application/json", "content-type": "application/octet-stream" },
          body: f,
        }).catch(() => null);
        if (r && r.ok) { any = true; continue; }
        const j = r ? await r.json().catch(() => null) : null;
        lines.push(f.name + ": " + ((j && UPLOAD_REFUSAL[j.code]) || "Error " + (r ? r.status : dash)));
      }
      if (any && !lines.length) { location.reload(); return; }
      state.textContent = lines.join(" · ");
      if (any) setTimeout(() => location.reload(), 4000);
    }
    input.addEventListener("change", () => { if (input.files.length) send([...input.files]); input.value = ""; });
    drop.addEventListener("dragover", (e) => { e.preventDefault(); drop.classList.add("over"); });
    drop.addEventListener("dragleave", () => drop.classList.remove("over"));
    drop.addEventListener("drop", (e) => {
      e.preventDefault();
      drop.classList.remove("over");
      const files = [...e.dataTransfer.files].filter((f) => /\.slp$/i.test(f.name));
      if (files.length) send(files);
    });
  }

  async function me() {
    try { return (await getJson("/ladder/api/me")).account_id; } catch (_) { return null; }
  }

  Promise.all([getJson("/ladder/api/sets/" + encodeURIComponent(id)), me()]).then(([s, meId]) => {
    const done = s.state === "done";
    $("ld-where").textContent = "Ladder · Set #" + s.id + (done ? "" : " · " + (STATE[s.state] || s.state));
    document.getElementById("title").textContent = s.a.name + " vs " + s.b.name;
    // From the signed-in player's side when they are in the set; otherwise a, then b.
    const flip = meId !== null && meId === s.b.account_id;
    const mine = meId !== null && (meId === s.a.account_id || flip);
    const [you, them] = flip ? [s.b, s.a] : [s.a, s.b];
    const [w0, w1] = flip ? [s.wins[1], s.wins[0]] : s.wins;
    if (mine && done) {
      $("ld-score").textContent = (s.winner === you.account_id ? "Won " : "Lost ") + w0 + dash + w1;
      $("ld-vs").textContent = "vs " + them.name;
    } else {
      $("ld-score").textContent = w0 + dash + w1;
      $("ld-vs").textContent = you.name + " vs " + them.name;
    }
    const stats = $("ld-stats");
    if (mine && change(you) !== null) {
      const d = change(you);
      stats.append(stat("Rating", String(Math.round(you.rating_after))),
        stat("Change", signed(d), d > 0 ? "ld-acc" : "t-2"));
    } else {
      stats.append(stat("Best of", String(s.best_of)), stat("Games", String(s.games.filter((g) => g.state === "counted").length)));
    }
    $("ld-best-of").textContent = "Best of " + s.best_of + (s.reason ? " · " + s.reason : "");

    const rows = $("ld-games");
    // "Clip this": the set's two players, a done ladder set, within seven days of its end.
    const clipOpen = mine && done && !s.event && typeof s.ended_at === "number" && Date.now() / 1000 < s.ended_at + 7 * 86400;
    const clip = clipOpen ? (n) => SetClips.mount($("lc-panel"), s.id, n) : null;
    for (const g of s.games) rows.append(gameRow(s, g, clip));
    if (!s.games.length) {
      const tr = el("tr");
      tr.append(el("td", "n q", dash));
      rows.append(tr);
    }
    if (s.recap) {
      const a = el("a", "btn", "Recap ▸");
      a.href = s.recap;
      const go = el("div", "ld-actions");
      go.append(a);
      $("ld-side").append(go);
    }
    $("ld-side").append(playerBox(you, s.winner === you.account_id), playerBox(them, s.winner === them.account_id));
    // The hero: both players' portraits beside the result.
    const pa = art(you.main, "css"), pb = art(them.main, "css");
    if (pa || pb) {
      const hero = el("div", "ab-hero");
      for (const [pic, p] of [[pa, you], [pb, them]]) {
        const fig = el("div", "ab-hero-side" + (s.winner === p.account_id ? " ab-won" : ""));
        if (pic) fig.append(pic);
        fig.append(el("span", "t-label", p.name));
        hero.append(fig);
      }
      document.querySelector(".ld-head").before(hero);
    }
    if (s.upload) uploads(s.id);
    creditIfArt($("main"));
    $("main").removeAttribute("aria-busy");
    // A set the viewer plays: its procedure panel (ladder-procedure.js; a bracket set's
    // procedure, or a ladder set's stage pick), with the opponent's code from the queue status.
    // A set without one answers 404 and the panel stays hidden.
    if (mine && !done) {
      getJson("/ladder/api/queue")
        .catch(() => null)
        .then((q) => SetProcedure.mount(s.id, them.name, q && q.set_id === s.id ? q.opponent_code : null));
    }
  }).catch((e) => setNotice("status", "Error " + (e.status || "–")));
})();
