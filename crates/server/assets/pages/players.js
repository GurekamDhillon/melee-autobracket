// The players: /players, the season's card binder. Every rated ladder player's trading card
// (AB.tradingCard: the rank's frame, the best finish's medal, the achievement's foil) in a
// sleeve, nine to a page, two pages facing; two columns of sleeves on a phone. The mains row
// narrows the binder to one character, the sort orders it by rank, rating or the last rated
// set, and the filter by name. The cards are dealt in once, on load.
(function () {
  const { el, getJson, setNotice, stat, errorLabel, art, charName, creditIfArt } = AB;
  const $ = (id) => document.getElementById(id);
  const dash = "–";
  const PER_PAGE = 9;
  const binder = $("binder");
  const filter = $("filter");
  let cards = [];
  let main = "all";
  let sort = "rank";

  const SORTS = {
    rank: (a, b) => a.p.rank - b.p.rank,
    rating: (a, b) => b.p.rating - a.p.rating || a.p.rank - b.p.rank,
    recent: (a, b) => (b.p.rated_at || 0) - (a.p.rated_at || 0) || a.p.rank - b.p.rank,
  };

  // The season in three big numerals.
  function counts(data, events) {
    $("ld-stats").replaceChildren(stat("Players", String(data.total || 0)), stat("Sets", String(data.sets || 0)),
      stat("Events", String(events)));
  }

  // One chip per main played, most players first: the stock icon (or the name without art)
  // and how many players main it.
  function chip(key, label, n, icon) {
    const b = el("button", "pl-chip");
    b.type = "button";
    b.dataset.c = key;
    b.setAttribute("aria-pressed", String(key === main));
    if (icon) {
      icon.addEventListener("error", () => icon.replaceWith(el("span", null, label)));
      b.append(icon);
      b.setAttribute("aria-label", label);
      b.title = label;
    } else {
      b.append(el("span", null, label));
    }
    b.append(el("b", "num", String(n)));
    b.addEventListener("click", () => {
      main = key;
      for (const o of $("pl-chips").children) o.setAttribute("aria-pressed", String(o === b));
      layout();
    });
    return b;
  }

  function drawChips(players) {
    const by = new Map();
    for (const p of players) {
      if (!Array.isArray(p.main)) continue;
      const k = String(p.main[0]);
      const m = by.get(k) || { n: 0, main: p.main };
      m.n += 1;
      by.set(k, m);
    }
    const mains = [...by.entries()].sort((a, b) => b[1].n - a[1].n || charName(a[1].main[0]).localeCompare(charName(b[1].main[0])));
    const row = [chip("all", "All", players.length, null)];
    for (const [k, m] of mains) row.push(chip(k, charName(m.main[0]), m.n, art(m.main, "stock")));
    row[0].classList.add("pl-all");
    $("pl-chips").replaceChildren(...row);
  }

  // A page of nine sleeves; empty sleeves fill the rest.
  function page(slots, no) {
    const pg = el("div", "bpage");
    for (let j = 0; j < PER_PAGE; j++) {
      const s = slots[j];
      const pk = el("div", "pocket" + (s ? "" : " pk-empty"));
      pk.append(s ? s.slot : el("div", "pocket-gap"));
      pg.append(pk);
    }
    pg.append(el("span", "bpage-no num", String(no)));
    return pg;
  }

  function layout(dealt) {
    if (!dealt) binder.classList.remove("deal");
    const q = filter.value.trim().toLowerCase();
    const shown = cards
      .filter((c) => (main === "all" || c.main === main) && (!q || c.name.includes(q)))
      .sort(SORTS[sort]);
    const pages = [];
    if (!shown.length) {
      const pg = el("div", "bpage");
      pg.append(el("div", "bpage-none", dash));
      pages.push(pg);
    }
    for (let i = 0; i < shown.length; i += PER_PAGE) pages.push(page(shown.slice(i, i + PER_PAGE), pages.length + 1));
    // A facing page of empty sleeves.
    if (pages.length % 2) {
      const pg = page([], pages.length + 1);
      pg.classList.add("blank");
      pages.push(pg);
    }
    binder.replaceChildren(...pages);
  }

  function render(data, events) {
    const players = (Array.isArray(data.players) ? data.players : []).filter((p) => p.rank);
    $("pl-season").replaceChildren(el("i", null, data.season || "Season " + (data.season_no || 1)));
    $("pl-season").hidden = false;
    counts(data, events);
    drawChips(players);
    cards = players.map((p, i) => {
      const slot = el("div", "pk-slot");
      slot.style.setProperty("--i", String(Math.min(i, 17)));
      const host = el("div");
      AB.tradingCard(host, Object.assign({}, p, { season: data.season, season_no: data.season_no }),
        { href: "/ladder/players/" + encodeURIComponent(p.account_id) });
      slot.append(host);
      return { p, slot, main: Array.isArray(p.main) ? String(p.main[0]) : "", name: String(p.name).toLowerCase() };
    });
    layout(true);
    creditIfArt($("main"));
    $("main").removeAttribute("aria-busy");
  }

  for (const b of $("pl-sort").children) {
    b.addEventListener("click", () => {
      sort = b.dataset.s;
      for (const o of $("pl-sort").children) o.setAttribute("aria-pressed", String(o === b));
      layout();
    });
  }
  filter.addEventListener("input", () => layout());

  Promise.all([getJson("/ladder/api/leaderboard"), getJson("/v1/events").catch(() => [])]).then(
    ([data, list]) => {
      const events = (Array.isArray(list) ? list : []).filter((e) => e.state === "complete" || e.state === "running").length;
      render(data || {}, events);
    },
    (err) => setNotice("status", errorLabel(err)),
  );
})();
