// A player's profile: /players/{tag}. The tag in the path is matched in any case; the page
// shows the canonical spelling the server answers with. Title row: events, titles, sets and
// games; the events table beside the best finish and recent form; head to head below.
(function () {
  const { el, getJson, setNotice, ordinal, stat, errorLabel, playerHref, eventHref, eventDate, knownTime } = AB;
  const $ = (id) => document.getElementById(id);
  const dash = "–";

  // The tag as typed in the address bar; a malformed escape is just an unknown player.
  function pathTag() {
    try {
      return decodeURIComponent(location.pathname.slice("/players/".length));
    } catch (err) {
      return "";
    }
  }

  const record = ([won, lost]) => won + "–" + lost;
  const sum = (pairs) => pairs.reduce((acc, [w, l]) => [acc[0] + w, acc[1] + l], [0, 0]);
  const pct = ([won, lost]) => (won + lost ? Math.round((100 * won) / (won + lost)) + "%" : dash);

  function link(text, href, cls) {
    const a = el("a", cls || null, text);
    a.href = href;
    return a;
  }

  // What the entry came to: a place once the event is done, else where the event stands.
  function place(entry) {
    if (typeof entry.place === "number") return ordinal(entry.place);
    return entry.event.state === "signup" ? "Entered" : "Live";
  }

  function eventRow(entry) {
    const ev = entry.event;
    const tr = el("tr");
    const name = el("td", "ld-who");
    name.append(link(ev.name, eventHref(ev.id)));
    tr.append(name, el("td", "n q wide", eventDate(ev) || dash), el("td", "n r q wide", String(entry.seed + 1)),
      el("td", "n" + (entry.place === 1 ? " ld-acc" : ""), place(entry)),
      el("td", "n r", record(entry.sets)), el("td", "n r q", record(entry.games)));
    return tr;
  }

  function h2hRow(h) {
    const [won, lost] = h.sets;
    const tr = el("tr");
    const who = el("td", "ld-who");
    who.append(link(h.tag, playerHref(h.tag)));
    tr.append(who, el("td", "n r ld-rating" + (won > lost ? " ld-acc" : ""), record(h.sets)), el("td", "n r q", record(h.games)),
      el("td", "r t-label", won > lost ? "Ahead" : won < lost ? "Behind" : "Level"));
    return tr;
  }

  // When an event happened: its start, else its creation, else 0.
  function eventTime(e) {
    if (knownTime(e.event.starts_at)) return e.event.starts_at;
    if (knownTime(e.event.created_at)) return e.event.created_at;
    return 0;
  }

  function bestBox(events, sets, games) {
    const b = el("div", "ld-box");
    const places = events.map((e) => e.place).filter((p) => typeof p === "number");
    const best = places.length ? Math.min(...places) : null;
    b.append(el("div", "t-label", "Best finish"), el("div", "ld-num ld-n52" + (best === 1 ? " ld-acc" : ""), best === null ? dash : ordinal(best)));
    const facts = el("dl", "ld-facts");
    facts.append(stat("Sets won", pct(sets)), stat("Games won", pct(games)));
    b.append(facts);
    return b;
  }

  // The last ten events with sets, oldest first: one pip per set, won filled, lost outlined.
  function formBox(events) {
    const b = el("div", "ld-box");
    b.append(el("div", "t-label", "Form"));
    const played = events.filter((e) => e.sets[0] + e.sets[1] > 0).slice(0, 10).reverse();
    const t = el("table", "ld-table");
    const body = el("tbody");
    for (const e of played) {
      const tr = el("tr");
      const pips = el("td");
      const strip = el("span", "ld-pips");
      for (let i = 0; i < e.sets[0]; i++) strip.append(el("span", "ld-pip w"));
      for (let i = 0; i < e.sets[1]; i++) strip.append(el("span", "ld-pip l"));
      strip.setAttribute("aria-hidden", "true");
      pips.append(strip);
      const name = el("td", "q");
      name.append(link(e.event.name, eventHref(e.event.id)));
      tr.append(name, pips, el("td", "n r", record(e.sets)));
      body.append(tr);
    }
    if (!body.firstChild) {
      const tr = el("tr");
      tr.append(el("td", "q", dash));
      body.append(tr);
    }
    t.append(body);
    b.append(t);
    return b;
  }

  function render(profile) {
    const events = Array.isArray(profile.events) ? profile.events : [];
    const h2h = Array.isArray(profile.head_to_head) ? profile.head_to_head : [];
    $("title").textContent = profile.tag;
    document.title = profile.tag + " · melee.rs";
    $("ld-name").textContent = profile.tag;
    const since = new Date(profile.since * 1000).toLocaleDateString(undefined, { month: "short", year: "numeric" });
    $("ld-where").textContent = "Player · since " + since;
    const titles = events.filter((e) => e.place === 1 && e.event.state === "complete").length;
    const sets = sum(events.map((e) => e.sets));
    const games = sum(events.map((e) => e.games));
    $("ld-stats").replaceChildren(stat("Events", String(events.length)),
      stat("Titles", String(titles), titles ? "ld-acc" : null), stat("Sets", record(sets)), stat("Games", record(games)));
    const ordered = events.slice().sort((a, b) => eventTime(b) - eventTime(a));
    const rows = ordered.map(eventRow);
    if (!rows.length) {
      const tr = el("tr");
      tr.append(el("td", "q", dash));
      rows.push(tr);
    }
    $("events").replaceChildren(...rows);
    $("ld-side").replaceChildren(bestBox(events, sets, games), formBox(events));
    const opp = h2h.map(h2hRow);
    if (!opp.length) {
      const tr = el("tr");
      tr.append(el("td", "q", dash));
      opp.push(tr);
    }
    $("h2h").replaceChildren(...opp);
    $("main").removeAttribute("aria-busy");
  }

  getJson("/v1/players/" + encodeURIComponent(pathTag()))
    .then(render)
    .catch((err) => setNotice("status", errorLabel(err)));
})();
