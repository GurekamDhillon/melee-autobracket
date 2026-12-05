// Past brackets, newest first: /history. One row per event (date, name, entrants, the top three);
// beside it, the players with the most titles. Loads once.
(function () {
  const { el, getJson, setNotice, stat, errorLabel, playerHref, eventHref, eventDate } = AB;
  const $ = (id) => document.getElementById(id);
  const dash = "–";
  const TITLES_SHOWN = 8;

  function link(text, href, cls) {
    const a = el("a", cls || null, text);
    a.href = href;
    return a;
  }

  // The players at `place` (a tie lists them all), linked; a dash when none.
  function placed(placings, place, cls) {
    const td = el("td", cls || null);
    const at = placings.filter((p) => p.place === place && typeof p.tag === "string");
    if (!at.length) td.append(dash);
    at.forEach((p, i) => {
      if (i) td.append(" · ");
      td.append(link(p.tag, playerHref(p.tag)));
    });
    return td;
  }

  function row(result) {
    const ev = result.summary;
    const placings = result.placings || [];
    const tr = el("tr");
    const name = el("td", "ld-who");
    name.append(link(ev.name, eventHref(ev.id)));
    const go = el("td", "r");
    go.append(link("Bracket ▸", eventHref(ev.id), "ld-go"));
    tr.append(el("td", "n q", eventDate(ev) || dash), name, el("td", "n r", String(ev.entrants || 0)),
      placed(placings, 1, "ld-win"), placed(placings, 2, "q wide"), placed(placings, 3, "q wide"), go);
    return tr;
  }

  // Titles per player across every listed event, most first (ties by name).
  function titles(list) {
    const count = new Map();
    for (const r of list) {
      for (const p of r.placings || []) {
        if (p.place === 1 && typeof p.tag === "string") count.set(p.tag, (count.get(p.tag) || 0) + 1);
      }
    }
    return [...count].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]));
  }

  function titlesBox(ranked) {
    const b = el("div", "ld-box");
    b.append(el("div", "t-label", "Titles"));
    const t = el("table", "ld-table");
    const body = el("tbody");
    ranked.slice(0, TITLES_SHOWN).forEach(([tag, n], i) => {
      const tr = el("tr");
      const who = el("td", "ld-who");
      who.append(link(tag, playerHref(tag)));
      tr.append(el("td", "n ld-rank", String(i + 1)), who, el("td", "n r ld-rating", String(n)));
      body.append(tr);
    });
    if (!body.firstChild) {
      const tr = el("tr");
      tr.append(el("td", "n ld-rank", dash), el("td", "q", dash));
      body.append(tr);
    }
    t.append(body);
    b.append(t);
    return b;
  }

  function render(list) {
    const players = new Set();
    for (const r of list) for (const p of r.placings || []) players.add(p.tag);
    const ranked = titles(list);
    $("ld-stats").replaceChildren(stat("Events", String(list.length)), stat("Players", String(players.size)),
      stat("Most titles", ranked.length ? String(ranked[0][1]) : dash));
    const rows = list.map(row);
    if (!rows.length) {
      const tr = el("tr");
      tr.append(el("td", "n q", dash), el("td", "q", dash));
      rows.push(tr);
    }
    $("results").replaceChildren(...rows);
    $("ld-side").replaceChildren(titlesBox(ranked));
    $("main").removeAttribute("aria-busy");
  }

  getJson("/v1/history").then(
    (list) => render(Array.isArray(list) ? list : []),
    (err) => setNotice("status", errorLabel(err)),
  );
})();
