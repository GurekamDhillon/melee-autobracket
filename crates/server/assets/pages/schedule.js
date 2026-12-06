// The brackets: /schedule. The next open bracket on a split-flap board counting down to its
// start, the sets being played now as broadcast cards, the week's events in a calendar (an agenda
// by day, or the month), the client's two commands, and the past events as posters with the
// champion's card. Every time is the viewer's own. Loads once; the countdown ticks each second.
(function () {
  const { el, getJson, setNotice, knownTime, nextUp, stat, errorLabel, eventHref, playerHref,
    liveSetLines, art, charName, creditIfArt } = AB;
  const $ = (id) => document.getElementById(id);
  const dash = "–";
  const quiet = () => matchMedia("(prefers-reduced-motion: reduce)").matches;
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

  // ---- the split-flap board ---------------------------------------------------------------------

  const POOL = "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
  function tile(ch) {
    const t = el("span", "fl" + (ch === " " ? " sp" : ""));
    t.setAttribute("aria-hidden", "true");
    const b = el("b");
    t.append(b);
    return [t, b];
  }
  function flip(t, b, ch) {
    if (b.textContent === ch) return;
    b.textContent = ch;
    if (!quiet()) {
      t.classList.remove("flip");
      void t.offsetWidth;
      t.classList.add("flip");
    }
  }
  // A fixed board: `text` riffles once into place (the page's one entrance).
  function board(host, text) {
    host.setAttribute("role", "img");
    host.setAttribute("aria-label", text);
    host.replaceChildren();
    [...text.toUpperCase()].forEach((ch, i) => {
      const [t, b] = tile(ch);
      host.append(t);
      if (ch === " ") return;
      if (quiet()) {
        b.textContent = ch;
        return;
      }
      const n = 4 + i + Math.floor(Math.random() * 5);
      let k = 0;
      const step = () => {
        k++;
        flip(t, b, k >= n ? ch : POOL[Math.floor(Math.random() * POOL.length)]);
        if (k < n) setTimeout(step, 60);
      };
      setTimeout(step, 150);
    });
  }

  function countdown(target) {
    const cd = $("cd");
    const units = {};
    for (const host of cd.querySelectorAll(".flaps[data-k]")) {
      units[host.dataset.k] = [0, 1].map(() => {
        const [t, b] = tile("0");
        b.textContent = "0";
        host.append(t);
        return [t, b];
      });
    }
    function tick() {
      const s = Math.max(0, Math.floor(target - Date.now() / 1000));
      const v = { d: Math.floor(s / 86400), h: Math.floor((s % 86400) / 3600), m: Math.floor((s % 3600) / 60), s: s % 60 };
      for (const k in v) {
        const txt = String(Math.min(99, v[k])).padStart(2, "0");
        units[k].forEach(([t, b], i) => flip(t, b, txt[i]));
      }
      cd.classList.toggle("soon", s < 3600);
      const two = (n) => String(n).padStart(2, "0");
      cd.setAttribute("aria-label", "Starts in " + v.d + ":" + two(v.h) + ":" + two(v.m));
    }
    tick();
    setInterval(tick, 1000);
  }

  function drawNext(next) {
    if (!next) return;
    const t = startOf(next);
    $("sf-name").textContent = next.name;
    board($("sf-title"), next.name.slice(0, 24));
    if (t) {
      const d = new Date(t * 1000);
      board($("sf-day"), d.toLocaleDateString(undefined, { weekday: "short", day: "numeric", month: "short" }).replace(/[,.]/g, ""));
      const time = el("time", null, d.toLocaleString(undefined, { weekday: "short", hour: "2-digit", minute: "2-digit" }));
      time.dateTime = d.toISOString();
      $("sf-when").replaceChildren(time, el("small", null, d.toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" })));
      countdown(t);
    } else {
      $("sf-when").textContent = dash;
      $("cd").hidden = true;
    }
    board($("sf-ent"), String(next.entrants || 0));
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

  function lvSide(tag, cls) {
    const p = ladderOf(tag);
    const main = p && Array.isArray(p.main) ? p.main : null;
    const side = el("div", "bc-side " + cls);
    side.append(el("span", "bc-type", main ? charName(main[0]) : tag));
    const pic = art(main, "css", "bc-pic");
    if (pic) {
      pic.addEventListener("error", () => {
        pic.remove();
        side.classList.remove("bc-art");
      });
      side.classList.add("bc-art");
      side.prepend(pic);
    }
    return side;
  }

  function lvPlate(tag, cls, lead) {
    const p = ladderOf(tag);
    const plate = el("div", "bc-plate " + cls + (lead ? " lv-lead" : ""));
    const a = link("", playerHref(tag), "tag");
    a.append(el("i", null, tag));
    plate.append(a);
    if (p && Array.isArray(p.main)) {
      const sub = el("div", "sub");
      const w = el("span", "bc-un");
      const icon = art(p.main, "stock", "bc-stock");
      if (icon) {
        icon.addEventListener("error", () => icon.remove());
        w.append(icon);
      }
      w.append(charName(p.main[0]));
      sub.append(w, el("span", "num", String(Math.round(p.rating))));
      plate.append(sub);
    }
    return plate;
  }

  function liveCard(ev, line, bestOf, streamed) {
    const [wa, wb] = line.score;
    const now = wa + wb + 1;
    const bc = el("article", "bc lv");
    bc.setAttribute("aria-label", ev.name + " · " + line.words);
    bc.append(lvSide(line.a, "bc-w"), lvSide(line.b, "bc-l"), el("div", "bc-cut"));
    const stage = el("div", "bc-stage");
    const top = el("div", "bc-top");
    const tag = el("span", "lv-tag");
    const tin = el("i");
    tin.append(el("b", "lv-dot"), "Live ", el("em", null, ev.name));
    tag.append(tin);
    const rd = el("span", "lv-rd");
    rd.append(el("i", null, line.round));
    top.append(tag, rd);
    const score = el("div", "bc-score");
    score.setAttribute("aria-hidden", "true");
    score.append(el("b", wa > wb ? "w" : "l", String(wa)), el("span", "lv-now num", "G" + now),
      el("b", wb > wa ? "w" : "l", String(wb)));
    stage.append(top, score, lvPlate(line.a, "bc-pw", wa > wb), lvPlate(line.b, "bc-pl", wb > wa));
    bc.append(stage);
    const strip = el("div", "bc-games");
    const pips = el("ol", "lv-pips");
    for (let g = 1; g <= bestOf; g++) pips.append(el("li", g < now ? "done" : g === now ? "now" : null, "G" + g));
    const go = el("div", "bc-go");
    go.append(streamed ? link("Watch ▸", "/live/" + ev.id + "/" + line.id, "btn btn-accent") : link("Bracket ▸", eventHref(ev.id), "btn btn-accent"));
    strip.append(pips, go);
    bc.append(strip);
    return bc;
  }

  async function drawLive(events, live) {
    const streamed = new Set((Array.isArray(live) ? live : []).filter((g) => !g.ended).map((g) => g.event_id + "/" + g.set_id));
    const cards = [];
    for (const ev of events.filter((e) => e.state === "running")) {
      const view = await maybe("/v1/events/" + ev.id);
      if (!view) continue;
      const bestOf = (view.ruleset && view.ruleset.best_of) || 3;
      for (const line of liveSetLines(view)) cards.push(liveCard(ev, line, bestOf, streamed.has(ev.id + "/" + line.id)));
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
