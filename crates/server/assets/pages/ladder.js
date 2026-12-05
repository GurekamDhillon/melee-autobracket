// The ladder leaderboard: /ladder. Rated players by conservative rating (provisional ones after),
// with each one's last ten sets and rating trend; the signed-in player's row is raised.
(function () {
  const { el, getJson, setNotice, spark, art, creditIfArt } = AB;
  const $ = (id) => document.getElementById(id);
  const minus = "−";
  const signed = (n) => (n > 0 ? "+" : n < 0 ? minus : "±") + Math.abs(n);

  function stat(label, value, cls) {
    const box = el("div");
    box.append(el("dt", "t-label", label), el("dd", "ld-num" + (cls ? " " + cls : ""), value));
    return box;
  }

  function delta(d) {
    const n = Math.round(d);
    return el("span", n > 0 ? "delta-up" : "delta-down", signed(n));
  }

  function playerLink(p, text) {
    const a = el("a", null, text === undefined ? p.name : text);
    a.href = "/ladder/players/" + encodeURIComponent(p.account_id);
    return a;
  }

  function row(p, rank, isMe) {
    const tr = el("tr", isMe ? "me" : null);
    tr.append(el("td", "n ld-rank", String(rank)));
    const who = el("td", "ld-who");
    const icon = art(p.main, "stock");
    if (icon) who.append(icon);
    who.append(playerLink(p, isMe ? "You" : p.name));
    if (p.provisional) who.append(" ", el("span", "ld-chip", "Provisional"));
    tr.append(who);
    const rating = el("td", "n ld-rating", String(Math.round(p.rating)));
    if (isMe && typeof p.delta === "number") rating.append(delta(p.delta));
    tr.append(rating);
    tr.append(el("td", "n q wide", String(Math.round(p.rd))));
    tr.append(el("td", "n q wide", p.wins + "–" + p.losses));
    tr.append(el("td", "n q", p.last10[0] + "–" + p.last10[1]));
    const t = el("td");
    t.append(spark(p.trend, { width: 80, height: 18, color: isMe ? "#ff5a36" : "#e9edf5" }));
    tr.append(t);
    return tr;
  }

  function youBox(p, rank) {
    const b = el("div", "ld-box");
    b.append(el("div", "t-label", "You · #" + rank));
    const line = el("div", "ld-row");
    line.append(el("span", "ld-num ld-n52", String(Math.round(p.rating))));
    if (typeof p.delta === "number") {
      const d = Math.round(p.delta);
      line.append(el("span", "ld-num ld-n52" + (d > 0 ? " ld-acc" : " t-2"), signed(d)));
    }
    b.append(line);
    b.append(spark(p.trend, { width: 340, height: 56, color: "#8a93a6", stroke: 2, dot: true, label: "Rating · last 10" }));
    const facts = el("dl", "ld-facts");
    facts.append(stat("Last 10", p.last10[0] + "–" + p.last10[1]), stat("Season", p.wins + "–" + p.losses));
    b.append(facts);
    const go = el("div", "ld-actions");
    const a = el("a", "btn", "Profile ▸");
    a.href = "/ladder/players/" + encodeURIComponent(p.account_id);
    go.append(a);
    b.append(go);
    return b;
  }

  function recentBox(sets) {
    const b = el("div", "ld-box");
    b.append(el("div", "t-label", "Latest sets"));
    const t = el("table", "ld-table");
    const body = el("tbody");
    for (const s of sets) {
      const aWon = s.winner === s.a.account_id;
      const [w, l] = aWon ? [s.a, s.b] : [s.b, s.a];
      const tr = el("tr");
      const who = el("td", "ld-win");
      const wi = art(w.main, "stock");
      if (wi) who.append(wi);
      who.append(playerLink(w));
      const vs = el("td", "ld-lose");
      const li = art(l.main, "stock");
      if (li) vs.append(li);
      vs.append(playerLink(l));
      const score = el("td", "n r");
      const a = el("a", null, Math.max(...s.wins) + "–" + Math.min(...s.wins));
      a.href = "/ladder/sets/" + encodeURIComponent(s.id);
      score.append(a);
      tr.append(who, score, vs);
      if (s.recap) {
        const go = el("td", "r");
        const r = el("a", "ld-go", "Recap ▸");
        r.href = s.recap;
        go.append(r);
        tr.append(go);
      }
      body.append(tr);
    }
    t.append(body);
    b.append(t);
    return b;
  }

  async function me() {
    try { return (await getJson("/ladder/api/me")).account_id; } catch (_) { return null; }
  }

  Promise.all([getJson("/ladder/api/leaderboard"), me()]).then(([data, meId]) => {
    $("ld-where").textContent = "Season · " + data.season;
    $("ld-stats").append(stat("Players", String(data.total)), stat("Sets", String(data.sets)),
      stat("In queue", String(data.queued)));
    const rows = $("board-rows");
    if (!data.players.length) {
      const tr = el("tr");
      tr.append(el("td", "n ld-rank", "–"), el("td", "q", "–"));
      rows.append(tr);
    }
    let mine = null;
    for (const p of data.players) {
      const isMe = p.account_id === meId;
      if (isMe) mine = [p, p.rank];
      rows.append(row(p, p.rank, isMe));
    }
    const side = $("ld-side");
    if (mine) side.append(youBox(mine[0], mine[1]));
    if (data.recent && data.recent.length) side.append(recentBox(data.recent));
    if (!side.firstChild) $("ld-stage").classList.add("ld-full");
    creditIfArt($("main"));
    $("main").removeAttribute("aria-busy");
  }).catch((e) => setNotice("status", "Error " + (e.status || "–")));
})();
