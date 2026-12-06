// The brackets: /schedule. The next open bracket on a split-flap board counting down to its
// start, the sets being played now as broadcast cards, the week's events in a calendar (an agenda
// by day, or the month), the client's two commands, and the past events as posters with the
// champion's card. Every time is the viewer's own. Loads once; the countdown ticks each second.
(function () {
  const { el, getJson, setNotice, knownTime, nextUp, stat, errorLabel, eventHref, playerHref,
    liveSetLines, creditIfArt, flapBoard, countdown, bracketLive } = AB;
  const $ = (id) => document.getElementById(id);
  const dash = "–";
  const maybe = (path) => getJson(path).catch(() => null);
  const startOf = (e) => (knownTime(e.starts_at) ? e.starts_at : null);
  // How long an event is drawn in the calendar (the server keeps no end time).
  const LENGTH_S = 2 * 3600;
  // The most past events shown as posters.
  const POSTERS = 6;

  function link(text, href, cls) {
    const a = el("a", cls || null, text);
    a.href = href;
    return a;
  }

  function drawNext(next) {
    if (!next) return;
    const t = startOf(next);
    $("sf-name").textContent = next.name;
    flapBoard($("sf-title"), next.name.slice(0, 24));
    if (t) {
      const d = new Date(t * 1000);
      flapBoard($("sf-day"), d.toLocaleDateString(undefined, { weekday: "short", day: "numeric", month: "short" }).replace(/[,.]/g, ""));
      const time = el("time", null, d.toLocaleString(undefined, { weekday: "short", hour: "2-digit", minute: "2-digit" }));
      time.dateTime = d.toISOString();
      $("sf-when").replaceChildren(time, el("small", null, d.toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" })));
      countdown($("cd"), t);
    } else {
      $("sf-when").textContent = dash;
      $("cd").hidden = true;
    }
    flapBoard($("sf-ent"), String(next.entrants || 0));
    $("sf-go").replaceChildren(link("Enter ▸", eventHref(next.id) + "#ev-client", "btn btn-accent"), link("Bracket ▸", eventHref(next.id), "btn"));
    $("sf").hidden = false;
    drawEntered(next);
  }

  // Signed in and already entered: Enter ▸ reads Signed up (the event page withdraws); after a
  // withdrawal it is Enter ▸ again.
  async function drawEntered(next) {
    const me = await maybe("/v1/events/" + next.id + "/signup");
    if (!me || !me.entered) return;
    const go = $("sf-go").firstChild;
    if (!go) return;
    go.textContent = "Signed up";
    go.classList.remove("btn-accent");
  }

  // ---- live now: every bracket set being played, as a broadcast card ---------------------------

  // A tag's ladder player (for the portrait and the card), when the names match.
  let ladderBy = new Map();
  const ladderOf = (tag) => ladderBy.get(String(tag).toLowerCase()) || null;

  async function drawLive(events, live) {
    const streamed = new Set((Array.isArray(live) ? live : []).filter((g) => !g.ended).map((g) => g.event_id + "/" + g.set_id));
    const cards = [];
    for (const ev of events.filter((e) => e.state === "running")) {
      const view = await maybe("/v1/events/" + ev.id);
      if (!view) continue;
      const bestOf = (view.ruleset && view.ruleset.best_of) || 3;
      for (const line of liveSetLines(view)) cards.push(bracketLive(ev, line, bestOf, streamed.has(ev.id + "/" + line.id), ladderOf));
    }
    $("sc-lives").replaceChildren(...cards);
    $("sc-live").hidden = !cards.length;
  }

  // ---- this week: the calendar -----------------------------------------------------------------

  const STATUS = { running: "Live", signup: "Sign-ups", complete: "Done" };

  // An event's content in the calendar: its start time, name, status (Live with the dot) and
  // entrants, as our own chips.
  function chipsFor(ev, list) {
    const box = el("span", "sc-ev sc-ev-" + ev.state + (list ? " sc-ev-list" : ""));
    // A month's day cell truncates the name: the whole name on hover.
    box.title = ev.name;
    const t = startOf(ev);
    box.append(el("span", "sc-ev-t num", t ? new Date(t * 1000).toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" }) : dash));
    box.append(el("span", "sc-ev-n", ev.name));
    const st = el("span", "sc-ev-s");
    if (ev.state === "running") st.append(el("b", "lv-dot"));
    st.append(STATUS[ev.state] || ev.state);
    box.append(st);
    const n = el("span", "sc-ev-e num", String(ev.entrants || 0));
    n.setAttribute("aria-label", "Entrants " + (ev.entrants || 0));
    box.append(n);
    return box;
  }

  let cal = null;
  function drawCalendar(events) {
    const byId = new Map(events.map((e) => [String(e.id), e]));
    const items = events.filter(startOf).map((e) => ({
      id: String(e.id),
      title: e.name,
      start: new Date(e.starts_at * 1000),
      end: new Date((e.starts_at + LENGTH_S) * 1000),
      classNames: ["sc-cal-" + e.state],
    }));
    cal = EventCalendar.create($("sc-cal"), {
      view: "listWeek",
      events: items,
      firstDay: 1,
      height: "auto",
      headerToolbar: { start: "title", center: "", end: "today prev,next" },
      buttonText: { today: "Today", prev: "‹", next: "›" },
      noEventsContent: dash,
      displayEventEnd: false,
      // Every event shows in its day: no "+N more" to click first.
      dayMaxEvents: false,
      listDayFormat: { weekday: "short" },
      listDaySideFormat: { day: "numeric", month: "short" },
      eventContent: (info) => {
        const ev = byId.get(String(info.event.id));
        return ev ? { domNodes: [chipsFor(ev, info.view.type === "listWeek")] } : "";
      },
      // The library's class map, with ours added beside its own names (site.css re-skins both).
      theme: (t) => Object.assign({}, t, {
        calendar: t.calendar + " sc-ec",
        toolbar: t.toolbar + " sc-tb",
        title: t.title + " sc-title",
        button: t.button + " sc-btn",
        today: t.today + " sc-today",
        event: t.event + " sc-cal-ev",
      }),
      eventClick: (info) => {
        location.href = eventHref(info.event.id);
      },
    });
    for (const b of $("sc-view").children) {
      b.addEventListener("click", () => {
        for (const o of $("sc-view").children) o.setAttribute("aria-pressed", String(o === b));
        cal.setOption("view", b.dataset.v);
      });
    }
  }

  // ---- past events: posters ---------------------------------------------------------------------

  function poster(item, season, seasonNo) {
    const ev = item.summary;
    const pt = el("article", "pt paper");
    const meta = el("div", "pt-meta");
    const t = startOf(ev);
    meta.append(el("span", null, t ? new Date(t * 1000).toLocaleDateString(undefined, { weekday: "short", day: "numeric", month: "short" }) : dash),
      el("span", null, "Done"));
    pt.append(meta, el("h3", "pt-name", ev.name));
    const body = el("div", "pt-body");
    const champ = (item.placings || []).find((p) => p.place === 1);
    const p = champ ? ladderOf(champ.tag) : null;
    if (p) {
      const holder = el("div", "pt-card");
      const host = el("div");
      AB.tradingCard(host, Object.assign({}, p, { season, season_no: seasonNo }),
        { href: "/ladder/players/" + encodeURIComponent(p.account_id), medal: { place: 1, event: ev.name }, medalLabel: "Champion" });
      holder.append(host);
      body.append(holder);
    } else {
      body.classList.add("pt-bare");
    }
    const facts = el("dl", "pt-facts");
    const who = el("div");
    const dd = el("dd", "pt-who");
    if (champ) dd.append(link(champ.tag, playerHref(champ.tag)));
    else dd.textContent = dash;
    who.append(el("dt", null, "Champion"), dd);
    const n = el("div");
    n.append(el("dt", null, "Entrants"), el("dd", "pt-n", String(ev.entrants || 0)));
    facts.append(who, n);
    body.append(facts);
    pt.append(body, link("Bracket ▸", eventHref(ev.id), "pt-go"));
    return pt;
  }

  function drawPast(history, season, seasonNo) {
    const done = (Array.isArray(history) ? history : [])
      .filter((h) => h && h.summary)
      .sort((a, b) => (startOf(b.summary) || 0) - (startOf(a.summary) || 0) || b.summary.id - a.summary.id)
      .slice(0, POSTERS);
    $("pasts").replaceChildren(...done.map((h) => poster(h, season, seasonNo)));
    $("sc-past").hidden = !done.length;
  }

  // ---- load -------------------------------------------------------------------------------------

  Promise.all([getJson("/v1/events"), maybe("/ladder/api/leaderboard"), maybe("/v1/history"), maybe("/v1/live")]).then(
    async ([list, board, history, live]) => {
      const events = Array.isArray(list) ? list : [];
      const players = board && Array.isArray(board.players) ? board.players : [];
      ladderBy = new Map(players.map((p) => [String(p.name).toLowerCase(), p]));
      if (board && board.season) {
        $("sc-season").replaceChildren(el("i", null, board.season));
        $("sc-season").hidden = false;
      }
      const count = (s) => events.filter((e) => e.state === s).length;
      $("ld-stats").append(stat("Live", String(count("running")), count("running") ? "ld-acc" : null),
        stat("Open", String(count("signup"))), stat("Done", String(count("complete"))));
      const next = nextUp(events);
      drawNext(next);
      drawCalendar(events);
      drawPast(history, board && board.season, board && board.season_no);
      $("main").removeAttribute("aria-busy");
      await drawLive(events, live);
      creditIfArt($("main"));
    },
    (err) => setNotice("status", errorLabel(err)),
  );
})();
