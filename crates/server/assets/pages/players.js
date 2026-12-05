// The players: /players. Ranked by titles, then the share of sets won, then name. The filter
// narrows the table in place (ranks kept); each row's form (the last five events with sets, one
// pip each) comes from the player's own profile. Loads once.
(function () {
  const { el, getJson, setNotice, stat, errorLabel, playerHref } = AB;
  const $ = (id) => document.getElementById(id);
  const dash = "–";
  const filter = $("filter");
  let rows = [];

  const record = ([won, lost]) => won + "–" + lost;

  // Sets won as a whole percentage, or null before any set is played.
  function winRate(sets) {
    if (!Array.isArray(sets)) return null;
    const total = sets[0] + sets[1];
    return total ? Math.round((100 * sets[0]) / total) : null;
  }

  function link(text, href) {
    const a = el("a", null, text);
    a.href = href;
    return a;
  }

  // The last five events with sets, oldest first: a filled pip for more sets won than lost, an
  // outlined one for more lost, a dim one for a tie.
  function pips(events) {
    const strip = el("span", "ld-pips");
    const played = (Array.isArray(events) ? events : [])
      .filter((e) => Array.isArray(e.sets) && e.sets[0] + e.sets[1] > 0)
      .slice(0, 5)
      .reverse();
    for (const e of played) {
      const [won, lost] = e.sets;
      const pip = el("span", "ld-pip " + (won > lost ? "w" : lost > won ? "l" : "e"));
      pip.title = (e.event && e.event.name ? e.event.name + " · " : "") + record(e.sets);
      strip.append(pip);
    }
    const n = strip.childElementCount;
    strip.setAttribute("role", "img");
    strip.setAttribute("aria-label", "Form · " + n);
    return strip;
  }

  function row(p, rank) {
    const tr = el("tr");
    const who = el("td", "ld-who");
    who.append(link(p.tag, playerHref(p.tag)));
    const rate = winRate(p.sets);
    const form = el("td", "wide");
    tr.append(el("td", "n ld-rank", String(rank)), who, el("td", "n r", String(p.events || 0)),
      el("td", "n r" + (p.titles ? " ld-acc" : " q"), p.titles ? String(p.titles) : dash),
      el("td", "n r", Array.isArray(p.sets) ? record(p.sets) : dash),
      el("td", "n r q wide", rate === null ? dash : rate + "%"), form);
    return { tr, form };
  }

  function topBox(ranked) {
    const b = el("div", "ld-box");
    b.append(el("div", "t-label", "Top 3"));
    ranked.slice(0, 3).forEach((p, i) => {
      const line = el("div", "ld-row ld-top");
      const name = el("span", "ld-num ld-top-name");
      name.append(el("span", "t-label ld-top-rank", String(i + 1)), link(p.tag, playerHref(p.tag)));
      line.append(name, el("span", "n q", (p.titles || 0) + " · " + (Array.isArray(p.sets) ? record(p.sets) : dash)));
      b.append(line);
    });
    if (!ranked.length) b.append(el("div", "ld-num ld-n52", dash));
    return b;
  }

  function applyFilter() {
    const q = filter.value.trim().toLowerCase();
    for (const r of rows) r.tr.hidden = q !== "" && !r.tag.includes(q);
  }

  function render(players) {
    const ranked = players.slice().sort((x, y) =>
      (y.titles || 0) - (x.titles || 0) || (winRate(y.sets) ?? -1) - (winRate(x.sets) ?? -1) ||
      String(x.tag).localeCompare(String(y.tag), undefined, { sensitivity: "base" }));
    const events = players.reduce((n, p) => Math.max(n, p.events || 0), 0);
    $("ld-stats").replaceChildren(stat("Players", String(players.length)), stat("Most events", String(events)));
    rows = ranked.map((p, i) => ({ tag: String(p.tag).toLowerCase(), player: p, ...row(p, i + 1) }));
    const trs = rows.map((r) => r.tr);
    if (!trs.length) {
      const tr = el("tr");
      tr.append(el("td", "n ld-rank", dash), el("td", "q", dash));
      trs.push(tr);
    }
    $("rows").replaceChildren(...trs);
    $("ld-side").replaceChildren(topBox(ranked));
    $("main").removeAttribute("aria-busy");
    applyFilter();
    for (const r of rows) {
      getJson("/v1/players/" + encodeURIComponent(r.player.tag))
        .then((profile) => r.form.replaceChildren(pips(profile && profile.events)))
        .catch(() => {});
    }
  }

  filter.addEventListener("input", applyFilter);

  getJson("/v1/players").then(
    (list) => render(Array.isArray(list) ? list : []),
    (err) => setNotice("status", errorLabel(err)),
  );
})();
