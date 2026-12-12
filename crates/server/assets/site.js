"use strict";
// Shared by every page. The server joins this file and the page's own script into the page's one
// inline script block, so everything here is reached as `AB.*`.
const AB = (function () {
  const $ = (id) => document.getElementById(id);

  // ---- DOM: every value reaches the page as text -----------------------------------------

  function el(tag, cls, text) {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text !== undefined && text !== null) e.textContent = String(text);
    return e;
  }

  // One of the shell's own drawings, copied from its <template> (a fixed name, never data).
  function icon(name) {
    const from = $({ burst: "t-burst", chev: "t-chev", crown: "t-crown", bolt: "t-bolt", door: "t-door", trophy: "t-trophy" }[name] || "t-star");
    return from.content.firstElementChild.cloneNode(true);
  }

  // The JSON at `path`, or an Error carrying the response's `status`.
  async function getJson(path) {
    const res = await fetch(path, { cache: "no-store", headers: { accept: "application/json" } });
    if (!res.ok) {
      const err = new Error(path + " returned " + res.status);
      err.status = res.status;
      throw err;
    }
    return res.json();
  }

  // A notice shows `text`, or is hidden when there is none.
  // Shows (or, with no text, hides) a notice. A notice ends the page's loading, so the main
  // region stops being busy even when its data never came.
  function setNotice(id, text) {
    const s = $(id);
    s.textContent = text;
    s.hidden = !text;
    const main = document.getElementById("main");
    if (text && main) main.removeAttribute("aria-busy");
  }

  // ---- words ------------------------------------------------------------------------------

  const STATE_LABEL = { signup: "Sign-ups open", running: "In progress", complete: "Complete" };

  // Round names (docs/api.md, "Round names"): each list counts back from the side's last round.
  const ROUND_NAMES = {
    Winners: ["Winners final", "Winners semis", "Winners quarters"],
    Losers: ["Losers final", "Losers semis"],
    Single: ["Final", "Semis", "Quarters"],
  };

  function roundName(side, round, last, format) {
    if (side === "GrandFinal") return round === 1 ? "Grand final" : "Grand final reset";
    if (format === "SingleElim") return ROUND_NAMES.Single[last - round] || "Round " + round;
    const fromEnd = ROUND_NAMES[side][last - round];
    return fromEnd || (side === "Winners" ? "Winners round " : "Losers round ") + round;
  }

  // "1st", "2nd", "3rd", "4th", "11th", "21st".
  function ordinal(n) {
    const tens = n % 100;
    if (tens >= 11 && tens <= 13) return n + "th";
    switch (n % 10) {
      case 1: return n + "st";
      case 2: return n + "nd";
      case 3: return n + "rd";
      default: return n + "th";
    }
  }

  // ---- bracket reading, shared with the pages that list live sets -------------------------

  function slotEntrant(slot) {
    return slot && typeof slot === "object" && "Entrant" in slot ? slot.Entrant : null;
  }

  function doneWinner(state) {
    return state && typeof state === "object" && "Done" in state ? state.Done.winner : null;
  }

  function isHidden(set) {
    return set.state === "Skipped" || set.slots.some((s) => s === "Bye");
  }

  // The rounds of one side that have something to draw, in order, each with its name and
  // where it stands: "done" (every set decided), "now" (a set is ready to play) or "todo".
  function sideRounds(bracket, side) {
    const byRound = new Map();
    for (const s of bracket.sets) {
      if (s.side !== side) continue;
      if (!byRound.has(s.round)) byRound.set(s.round, []);
      byRound.get(s.round).push(s);
    }
    const nums = [...byRound.keys()].sort((a, b) => a - b);
    const last = nums.length ? nums[nums.length - 1] : 0;
    const out = [];
    for (const r of nums) {
      const sets = byRound.get(r).sort((a, b) => a.id - b.id);
      const shown = sets.filter((s) => !isHidden(s));
      if (!shown.length) continue;
      let status = "todo";
      if (shown.every((s) => doneWinner(s.state) !== null)) status = "done";
      else if (shown.some((s) => s.state === "Ready")) status = "now";
      const isFinal = side === "GrandFinal" || (bracket.format === "SingleElim" && r === last);
      out.push({ name: roundName(side, r, last, bracket.format), sets, status, star: isFinal });
    }
    return out;
  }

  const SIDES = ["Winners", "Losers", "GrandFinal"];

  // Every ready set of an event's view, in bracket order: its id, the two tags, the round, the
  // games won so far, and the whole set in words ("Player One vs Player Two, Winners semis, 1–0") for a
  // screen reader; none when the event has no bracket yet.
  function liveSetLines(view) {
    if (!view.bracket) return [];
    const tags = view.tags || [];
    const tagOf = (n) => (typeof tags[n] === "string" ? tags[n] : "Entrant " + (n + 1));
    const scores = new Map((view.scores || []).map(([id, wins]) => [id, wins]));
    const lines = [];
    for (const side of SIDES) {
      for (const round of sideRounds(view.bracket, side)) {
        for (const set of round.sets) {
          if (set.state !== "Ready") continue;
          const [a, b] = set.slots.map(slotEntrant);
          if (a === null || b === null) continue;
          const score = scores.get(set.id) || [0, 0];
          const tagA = tagOf(a), tagB = tagOf(b);
          lines.push({
            id: set.id, a: tagA, b: tagB, round: round.name, score,
            words: tagA + " vs " + tagB + ", " + round.name + ", " + score[0] + "–" + score[1],
          });
        }
      }
    }
    return lines;
  }

  // ---- small parts shared by the pages ------------------------------------------------------

  // Where an event stands, in the site's three words: live, sign-ups open, done.
  const STATUS_WORD = { running: "Live", signup: "Sign-ups open", complete: "Done" };
  function statusTag(state) {
    const t = el("span", "status " + (state || "unknown"), STATUS_WORD[state] || state);
    return t;
  }

  // The sign-up event that comes first: by start time (unannounced last), then by id.
  function nextUp(events) {
    const open = events.filter((e) => e.state === "signup");
    open.sort((a, b) => {
      const ta = knownTime(a.starts_at) ? a.starts_at : Infinity;
      const tb = knownTime(b.starts_at) ? b.starts_at : Infinity;
      return ta - tb || a.id - b.id;
    });
    return open[0] || null;
  }

  // ---- time, in the viewer's zone ---------------------------------------------------------

  const MINUTE = 60, HOUR = 3600, DAY = 86400;

  function plural(n, unit) {
    return n + " " + unit + (n === 1 ? "" : "s");
  }

  // A unix time as the full local date and time, a relative phrase, and the ISO form for
  // <time datetime>.
  function fmtWhen(unix) {
    const date = new Date(unix * 1000);
    const now = new Date();
    const diff = Math.round((date - now) / 1000);
    const sameDay = date.toDateString() === now.toDateString();
    let rel;
    if (Math.abs(diff) < MINUTE) {
      rel = "now";
    } else if (diff > 0) {
      if (diff >= DAY) rel = "in " + plural(Math.round(diff / DAY), "day");
      else if (sameDay) rel = "today at " + date.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });
      else if (diff >= HOUR) rel = "in " + plural(Math.round(diff / HOUR), "hour");
      else rel = "in " + plural(Math.round(diff / MINUTE), "minute");
    } else {
      const ago = -diff;
      if (ago >= DAY) rel = plural(Math.round(ago / DAY), "day") + " ago";
      else if (ago >= HOUR) rel = plural(Math.round(ago / HOUR), "hour") + " ago";
      else rel = plural(Math.round(ago / MINUTE), "minute") + " ago";
    }
    return {
      abs: date.toLocaleString(undefined, { dateStyle: "full", timeStyle: "short" }),
      rel,
      iso: date.toISOString(),
    };
  }

  function fmtDate(unix) {
    return new Date(unix * 1000).toLocaleDateString(undefined, { dateStyle: "medium" });
  }

  // A unix time the server knows: `starts_at` and `created_at` arrive as null or 0 when nobody
  // set them, and 0 is 1970, never a real time.
  function knownTime(t) {
    return typeof t === "number" && t > 0;
  }

  // The event's date: when it starts, else when it was created; null when neither is known.
  function eventDate(sum) {
    if (knownTime(sum.starts_at)) return fmtDate(sum.starts_at);
    if (knownTime(sum.created_at)) return fmtDate(sum.created_at);
    return null;
  }

  // ---- links ------------------------------------------------------------------------------

  function eventHref(id) {
    return "/events/" + encodeURIComponent(id);
  }

  function playerHref(tag) {
    return "/players/" + encodeURIComponent(tag);
  }

  // ---- polling: now, every `ms`, and when the tab comes back; one run in flight at a time --

  function poll(fn, ms) {
    let timer = null;
    let busy = false;
    let stopped = false;
    async function tick() {
      if (busy || stopped) return;
      busy = true;
      clearTimeout(timer);
      try {
        await fn();
      } catch (err) {
        console.error(err);
      } finally {
        busy = false;
        if (!stopped) timer = setTimeout(tick, ms);
      }
    }
    document.addEventListener("visibilitychange", () => {
      if (!document.hidden) tick();
    });
    tick();
    return {
      stop() {
        stopped = true;
        clearTimeout(timer);
      },
    };
  }

  // ---- Melee's ids ---------------------------------------------------------------------------

  // External character ids as Game Start records them, and the stages' names (the legal six and
  // the rest, which Moonwalk's unranked games can be on).
  const CHARS = ["Captain Falcon", "Donkey Kong", "Fox", "Mr. Game & Watch", "Kirby", "Bowser", "Link",
    "Luigi", "Mario", "Marth", "Mewtwo", "Ness", "Peach", "Pikachu", "Ice Climbers", "Jigglypuff", "Samus",
    "Yoshi", "Zelda", "Sheik", "Falco", "Young Link", "Dr. Mario", "Roy", "Pichu", "Ganondorf"];
  const STAGES = { 2: "Fountain of Dreams", 3: "Pokémon Stadium", 8: "Yoshi's Story", 28: "Dream Land",
    31: "Battlefield", 32: "Final Destination",
    4: "Princess Peach's Castle", 5: "Kongo Jungle", 6: "Brinstar", 7: "Corneria", 9: "Onett",
    10: "Mute City", 11: "Rainbow Cruise", 12: "Jungle Japes", 13: "Great Bay", 14: "Hyrule Temple",
    15: "Brinstar Depths", 16: "Yoshi's Island", 17: "Green Greens", 18: "Fourside",
    19: "Mushroom Kingdom I", 20: "Mushroom Kingdom II", 22: "Venom", 23: "Poké Floats", 24: "Big Blue",
    25: "Icicle Mountain", 27: "Flat Zone", 29: "Yoshi's Island N64", 30: "Kongo Jungle N64" };
  const charName = (id) => CHARS[id] || "Character " + id;
  const stageName = (id) => STAGES[id] || "Stage " + id;

  // ---- character art (only with a server-configured art pack) --------------------------------

  // The pack's manifest, when the server put one in the page (`#ab-art`); else null, and every
  // page shows names alone, exactly as without art.
  const ART = (() => {
    const holder = $("ab-art");
    if (!holder) return null;
    try {
      const m = JSON.parse(holder.textContent);
      return m && typeof m.chars === "object" ? m : null;
    } catch (_) {
      return null;
    }
  })();
  // External character id (Game Start) to the internal id the pack is keyed by.
  const INTERNAL = [2, 3, 1, 24, 4, 5, 6, 17, 0, 18, 16, 8, 9, 12, 10, 15, 13, 14, 19, 7, 22, 20, 21, 26, 23, 25];
  // A `[character, costume]` pair's picture: `kind` "stock" (icon) or "css" (portrait), in the
  // costume played if the pack has it, else costume 0; null without art or for an unknown
  // character.
  function art(main, kind, cls) {
    if (!ART || !Array.isArray(main)) return null;
    const id = INTERNAL[main[0]];
    const c = id === undefined ? null : ART.chars[String(id)];
    if (!c || !Array.isArray(c.costumes) || !c.costumes.length) return null;
    const want = Number(main[1]) || 0;
    const costume = c.costumes.includes(want) ? want : c.costumes.includes(0) ? 0 : c.costumes[0];
    const img = el("img", "ab-" + kind + (cls ? " " + cls : ""));
    img.alt = "";
    img.decoding = "async";
    const file = kind === "css" ? kind : "stock";
    // The pack's version pins the address, so the picture is cached for good (art::ART_CACHE_PINNED).
    const v = typeof ART.v === "string" ? "?v=" + encodeURIComponent(ART.v) : "";
    img.src = "/art/" + id + "/" + costume + "/" + file + ".png" + v;
    return img;
  }
  // A stage's picture from the pack (`kind` "card", the crop, "full", the wide render, or "icon",
  // the stage select screen's icon), by its external id; null without art or when the pack has
  // none for that stage.
  function stageArt(id, kind, cls) {
    const list = kind === "icon" ? ART && ART.stage_icons : ART && ART.stages;
    if (!Array.isArray(list) || !list.includes(Number(id))) return null;
    const img = el("img", "ab-stage" + (cls ? " " + cls : ""));
    img.alt = "";
    img.decoding = "async";
    const v = typeof ART.v === "string" ? "?v=" + encodeURIComponent(ART.v) : "";
    const file = kind === "icon" ? "icon.png" : (kind === "full" ? kind : "card") + ".webp";
    img.src = "/art/stages/" + Number(id) + "/" + file + v;
    return img;
  }
  // The art's source, shown wherever its pictures are.
  function artCredit(cls) {
    const p = el("p", "ab-credit" + (cls ? " " + cls : ""));
    const a = el("a", null, "Character renders and stock icons: Melee CSProject");
    // The server writes the link (art::CREDIT_URL) into the block, never the pack.
    if (ART && typeof ART.credit_url === "string") a.href = ART.credit_url;
    a.rel = "noreferrer";
    a.target = "_blank";
    p.append(a);
    return p;
  }
  // Adds the credit at the end of `host` once, when the page shows any art.
  function creditIfArt(host, cls) {
    if (!ART || !host || host.querySelector(":scope > .ab-credit")) return;
    if (document.querySelector("img.ab-stock, img.ab-css")) host.append(artCredit(cls));
  }

  // ---- the Signal pieces every page draws with ---------------------------------------------

  // A signed whole number: +12, −7, ±0.
  function signed(n) {
    return (n > 0 ? "+" : n < 0 ? "−" : "±") + Math.abs(n);
  }

  // One labelled number for a title row or a box: the label above, the number in display type.
  function stat(label, value, cls) {
    const box = el("div");
    box.append(el("dt", "t-label", label), el("dd", "ld-num" + (cls ? " " + cls : ""), value));
    return box;
  }

  // A failed request as a label: "Error 404", or "Error –" when the server was not reached.
  function errorLabel(err) {
    return "Error " + (err && err.status ? err.status : "–");
  }

  // A start time, short and local: "Fri, Dec 4, 8:00 PM".
  function shortWhen(unix) {
    return new Date(unix * 1000).toLocaleString(undefined, { weekday: "short", month: "short", day: "numeric", hour: "numeric", minute: "2-digit" });
  }

  // ---- the shell's pieces -----------------------------------------------------------------

  // Marks the nav link for this page ("page"), or for the section a page belongs to ("true":
  // a profile under Players); an event page has none.
  function markNav() {
    const here = location.pathname;
    for (const a of document.querySelectorAll(".nav a, .foot-nav a")) {
      const href = a.getAttribute("href");
      if (href === here) a.setAttribute("aria-current", "page");
      else if (href !== "/" && here.startsWith(href + "/")) a.setAttribute("aria-current", "true");
      else if (alsoHere(a, here)) a.setAttribute("aria-current", "true");
      else a.removeAttribute("aria-current");
    }
  }

  // Whether `here` is one of the other sections a nav link stands for (its `data-also`, paths
  // separated by spaces: Events is current on /history and on /events/N too).
  function alsoHere(a, here) {
    return (a.dataset.also || "").split(" ").some((p) => p !== "" && (here === p || here.startsWith(p + "/")));
  }

  // The top bar's QUEUE button shows once the ladder answers (a server without one says 404).
  function showQueue() {
    const q = $("nav-queue");
    if (!q) return;
    fetch("/ladder/api/on", { cache: "no-store" })
      .then((res) => { if (res.ok) q.hidden = false; })
      .catch(() => {});
    showSignIn();
    showLive();
  }

  // The bar knows whether the visitor is signed in (`data-signed`: phones hide QUEUE until it is).
  function setSigned(v) {
    const bar = document.querySelector(".bar");
    if (bar) bar.dataset.signed = v;
  }

  // The top bar's Discord sign-in: on every page for a signed-out visitor (it comes back to the
  // page it was pressed on). A signed-in visitor gets the account menu in its place; a server
  // without the ladder shows neither.
  function showSignIn() {
    const b = $("nav-signin");
    if (!b) return;
    fetch("/ladder/api/me", { cache: "no-store" })
      .then((res) => (res.ok ? res.json() : null))
      .then((me) => {
        if (!me) return;
        if (typeof me.account_id === "number") return showAccount(me);
        setSigned("out");
        b.href = "/oauth2/sign_in?rd=" + encodeURIComponent(location.pathname + location.search);
        b.hidden = false;
      })
      .catch(() => {});
  }

  // ---- the account menu: the avatar opens My profile, Packs, Settings, Sign out -------------
  // A menu button (WAI-ARIA APG): Enter, Space or ↓ open it on the first item, ↑ on the last;
  // ↑ ↓ Home End move; Esc closes back to the button; Tab or a click outside close it.

  let unopenedPacks = 0;

  // The avatar: the account's Discord picture on a disc (the server hands over the CDN URL, an
  // `img-src` of the shell pages), the first letter of its name when there is none or it will
  // not load, with the unopened-pack count over it.
  function showAccount(me) {
    const box = $("nav-acct");
    if (!box) return;
    const name = typeof me.name === "string" ? me.name.trim() : "";
    const av = $("acct-av");
    const letter = name ? Array.from(name)[0].toUpperCase() : "";
    av.textContent = letter;
    let cdn = false;
    try { cdn = typeof me.avatar === "string" && new URL(me.avatar).hostname === "cdn.discordapp.com"; } catch (e) { /* not a URL */ }
    if (cdn) {
      const img = new Image(36, 36);
      img.alt = "";
      img.referrerPolicy = "no-referrer";
      img.decoding = "async";
      img.addEventListener("error", () => { img.remove(); av.textContent = letter; });
      img.addEventListener("load", () => { av.textContent = ""; av.appendChild(img); }, { once: true });
      img.src = me.avatar;
    }
    setSigned("in");
    $("acct-admin").hidden = me.admin !== true;
    $("acct-signout").href = "/oauth2/sign_out?rd=" + encodeURIComponent(location.pathname + location.search);
    box.dataset.name = name;
    showBadge();
    box.hidden = false;
    accountMenu();
  }

  // The badge shows the count of unopened packs (none at 0); the button's name says it too.
  function showBadge() {
    const badge = $("acct-badge");
    const box = $("nav-acct");
    if (!badge || !box) return;
    const n = unopenedPacks;
    badge.textContent = n > 99 ? "99+" : String(n);
    badge.hidden = n < 1;
    const who = box.dataset.name ? "Account: " + box.dataset.name : "Account";
    $("acct-btn").setAttribute("aria-label", n > 0 ? who + ", " + n + " unopened " + (n === 1 ? "pack" : "packs") : who);
  }

  function accountMenu() {
    const btn = $("acct-btn");
    const menu = $("acct-menu");
    if (!btn || !menu || btn.dataset.ready) return;
    btn.dataset.ready = "1";
    // Hidden items (Admin for a player) are not in the roving order.
    const items = () => Array.from(menu.querySelectorAll('[role="menuitem"]')).filter((a) => !a.closest("li").hidden);
    const isOpen = () => btn.getAttribute("aria-expanded") === "true";
    const open = (at) => {
      menu.hidden = false;
      btn.setAttribute("aria-expanded", "true");
      const all = items();
      (at === "last" ? all[all.length - 1] : all[0]).focus();
    };
    const close = (refocus) => {
      if (!isOpen()) return;
      menu.hidden = true;
      btn.setAttribute("aria-expanded", "false");
      if (refocus) btn.focus();
    };
    btn.addEventListener("click", () => (isOpen() ? close(true) : open("first")));
    btn.addEventListener("keydown", (e) => {
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        open(e.key === "ArrowUp" ? "last" : "first");
      } else if (e.key === "Escape") {
        close(true);
      }
    });
    menu.addEventListener("keydown", (e) => {
      const all = items();
      const i = all.indexOf(document.activeElement);
      let to = null;
      if (e.key === "ArrowDown") to = all[(i + 1) % all.length];
      else if (e.key === "ArrowUp") to = all[(i - 1 + all.length) % all.length];
      else if (e.key === "Home") to = all[0];
      else if (e.key === "End") to = all[all.length - 1];
      else if (e.key === "Escape") { e.preventDefault(); close(true); return; }
      else if (e.key === "Tab") { close(false); return; }
      else if (e.key === " ") { e.preventDefault(); if (i >= 0) all[i].click(); return; }
      if (to) { e.preventDefault(); to.focus(); }
    });
    document.addEventListener("pointerdown", (e) => {
      if (isOpen() && !$("nav-acct").contains(e.target)) close(false);
    });
    menu.addEventListener("focusout", (e) => {
      if (isOpen() && e.relatedTarget && !$("nav-acct").contains(e.relatedTarget)) close(false);
    });
  }

  // ---- the LIVE pill: shown while the stream page is on air ---------------------------------
  // One small cached answer (`/v1/stream/live`, max-age 30 s) once a minute while the tab is
  // visible; the pill changes only when the answer does.
  const LIVE_POLL_MS = 60000;
  function showLive() {
    const pill = $("nav-live");
    if (!pill) return;
    let timer = null;
    const check = () => {
      clearTimeout(timer);
      if (document.hidden) return;
      fetch("/v1/stream/live", { headers: { accept: "application/json" } })
        .then((res) => (res.ok ? res.json() : null))
        .then((s) => {
          const live = !!(s && s.live === true);
          if (pill.hidden === live) pill.hidden = !live;
        })
        .catch(() => {})
        .finally(() => { timer = setTimeout(check, LIVE_POLL_MS); });
    };
    document.addEventListener("visibilitychange", () => { if (!document.hidden) check(); });
    check();
  }

  // A sparkline: `points` (numbers; anything else is skipped) as one polyline, evenly spaced
  // left to right. `opts`: width and height (80 × 18), color (currentColor), stroke (1.5), min
  // and max (the points' own range), dot (a dot in the accent on the last point), label (its
  // text equivalent; without one the line is decoration and hidden from assistive tech).
  function spark(points, opts) {
    const o = opts || {};
    const w = o.width || 80, h = o.height || 18, sw = o.stroke || 1.5;
    const ys = (points || []).filter((v) => typeof v === "number" && Number.isFinite(v));
    // From the shell's template, so the page names no namespace URL; children share its namespace.
    const svg = $("t-spark").content.firstElementChild.cloneNode(true);
    const NS = svg.namespaceURI;
    svg.setAttribute("viewBox", "0 0 " + w + " " + h);
    svg.setAttribute("width", String(w));
    svg.setAttribute("height", String(h));
    if (o.label) {
      svg.setAttribute("role", "img");
      svg.setAttribute("aria-label", String(o.label));
      svg.removeAttribute("aria-hidden");
    }
    if (!ys.length) return svg;
    const lo = typeof o.min === "number" ? o.min : Math.min(...ys);
    const hi = typeof o.max === "number" ? o.max : Math.max(...ys);
    const pad = sw / 2 + (o.dot ? 2 : 0);
    const x = (i) => (ys.length === 1 ? w / 2 : pad + (i * (w - 2 * pad)) / (ys.length - 1));
    const y = (v) => (hi === lo ? h / 2 : pad + ((hi - v) * (h - 2 * pad)) / (hi - lo));
    const line = document.createElementNS(NS, "polyline");
    line.setAttribute("points", ys.map((v, i) => x(i).toFixed(1) + "," + y(v).toFixed(1)).join(" "));
    line.setAttribute("fill", "none");
    line.setAttribute("stroke", o.color || "currentColor");
    line.setAttribute("stroke-width", String(sw));
    line.setAttribute("stroke-linejoin", "round");
    line.setAttribute("stroke-linecap", "round");
    svg.append(line);
    if (o.dot) {
      const c = document.createElementNS(NS, "circle");
      c.setAttribute("cx", x(ys.length - 1).toFixed(1));
      c.setAttribute("cy", y(ys[ys.length - 1]).toFixed(1));
      c.setAttribute("r", "2.5");
      c.setAttribute("fill", "#ff5a36");
      svg.append(c);
    }
    return svg;
  }

  // ---- the ladder's trading card: the player page's own, and the leaderboard's podium -------
  // A metallic frame by rank (TIERS: the best rank each frame starts at; copper below them), the
  // main's render from the art pack (else the character's name as type), tag, rank, rating and
  // the card number. With `opts.href` the card is a link there (the front only); else a button
  // over it flips it to the back (record, win%, peak, best matchup, the last ten sets). Tilt and
  // foil follow a fine pointer; a still card under reduced motion and on touch.
  const TIERS = [[3, "gold"], [10, "silver"]];
  const tierOf = (rank) => (TIERS.find(([top]) => rank && rank <= top) || [0, "copper"])[1];
  const still = () => matchMedia("(prefers-reduced-motion: reduce)").matches;

  function tcHead(p) {
    const head = el("div", "tc-head");
    head.append(el("b", null, p.name), el("span", "num", p.rank ? "#" + p.rank : "–"));
    return head;
  }

  function tcFoot(p, label, value) {
    const foot = el("div", "tc-foot");
    const left = el("div");
    left.append(el("span", "tc-big num", value), el("span", "t-label", label));
    const cn = el("span", "tc-cn num", (p.rank ? "#" + p.rank : "#–") + " / S" + (p.season_no || 1));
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
    who.append(name || "–");
    line.append(who, el("span", null, p.season));
    face.append(tcHead(p), win, line, tcFoot(p, "Rating", String(Math.round(p.rating))));
    return face;
  }

  function tcBack(p) {
    const dash = "–";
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
    const ten = (p.sets || []).filter((s) => s.result === "won" || s.result === "lost").slice(0, 10).reverse();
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

  // The medal: a placement in an event (gold, silver or bronze enamel), pinned on the card's
  // top-right corner. `f`: {place, event}; top 3 only. `label` names what the place is (the
  // player's best finish, or the event's result).
  const MEDALS = ["gold", "silver", "bronze"];
  function tcMedal(f, label) {
    const place = f && Number(f.place);
    if (!(place >= 1 && place <= MEDALS.length)) return null;
    const m = el("span", "tc-medal tc-m-" + MEDALS[place - 1]);
    const text = [label, ordinal(place), f.event].filter(Boolean).join(" · ");
    m.setAttribute("role", "img");
    m.setAttribute("aria-label", text);
    m.title = text;
    const face = el("span", "tc-medal-face");
    face.setAttribute("aria-hidden", "true");
    face.append(el("b", null, String(place)), el("small", null, ordinal(place).slice(String(place).length)));
    m.append(face);
    return m;
  }

  // Draws `p`'s card into `host`. Each meaning has its own channel: the frame's metal is the
  // season rank (`opts.frame` overrides it: the podium's gold, silver and bronze), the medal an
  // event placement (`opts.medal`, else the player's `best_finish`), and the full foil the
  // server's `achievement` flag (the rule is `ladder::finish::achievement`); every other card
  // keeps a plain sheen. `opts.cls` adds classes to the host.
  function tradingCard(host, p, opts) {
    const o = opts || {};
    host.className = "tc-host tc-" + (o.frame || tierOf(p.rank)) + (o.cls ? " " + o.cls : "");
    host.classList.toggle("tc-foil", Boolean(p.achievement));
    const tilt = el("div", "tc-tilt");
    const card = el("div", "tc");
    const front = tcFront(p);
    card.append(front);
    let cover;
    if (o.href) {
      cover = el("a", "tc-flip");
      cover.href = o.href;
      cover.setAttribute("aria-label", p.name);
    } else {
      const back = tcBack(p);
      card.append(back);
      cover = el("button", "tc-flip");
      cover.type = "button";
      cover.setAttribute("aria-pressed", "false");
      cover.setAttribute("aria-label", "Flip");
      cover.addEventListener("click", () => {
        const on = card.classList.toggle("flipped");
        cover.setAttribute("aria-pressed", String(on));
        front.setAttribute("aria-hidden", String(on));
        back.setAttribute("aria-hidden", String(!on));
      });
    }
    tilt.append(card, cover);
    const medal = o.medal ? tcMedal(o.medal, o.medalLabel) : tcMedal(p.best_finish, "Best finish");
    if (medal) {
      tilt.append(medal);
      host.classList.add("tc-medaled");
    }
    // Tilt and sheen for a mouse or pen; a touch leaves the card still.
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
    return host;
  }

  // ---- the broadcast card: a finished ladder set (home's latest set, the ladder's latest sets) --
  // The winner's portrait bleeding off the left in the accent's glow, the loser greyed on the
  // right past a glowing cut, the score between them, slanted name plates and the games, then
  // Set ▸ and (only when the board gives a public link) Recap ▸. Portraits and stock icons come
  // from the art pack; without one (or for a picture that fails), the characters' names stand in
  // as type and the stocks as slanted pips.
  function anchor(text, href, cls) {
    const a = el("a", cls || null, text);
    a.href = href;
    return a;
  }

  function charOf(main) {
    return Array.isArray(main) ? charName(main[0]) : null;
  }

  // A side's backdrop: the portrait when the pack has it, else the character's name as type.
  function bcSide(p, cls) {
    const side = el("div", "bc-side " + cls);
    const name = charOf(p.main);
    side.append(el("span", "bc-type", name || p.name));
    const pic = art(p.main, "css", "bc-pic");
    if (pic) {
      pic.alt = name ? p.name + " · " + name : p.name;
      pic.addEventListener("error", () => {
        pic.remove();
        side.classList.remove("bc-art");
      });
      side.classList.add("bc-art");
      side.prepend(pic);
    }
    return side;
  }

  // A name plate: the tag (to the player's page) over the character, rating and change; `short`
  // keeps the change alone (the small card).
  function bcPlate(p, cls, won, short) {
    const plate = el("div", "bc-plate " + cls);
    const tag = anchor("", "/ladder/players/" + encodeURIComponent(p.account_id), "tag");
    tag.append(el("i", null, p.name));
    const sub = el("div", "sub");
    const bits = [];
    const name = charOf(p.main);
    if (name && !short) bits.push(el("span", null, name));
    if (typeof p.rating_after === "number") {
      if (!short) bits.push(el("span", "num", String(Math.round(p.rating_after))));
      if (typeof p.rating_before === "number") {
        const d = Math.round(p.rating_after) - Math.round(p.rating_before);
        bits.push(el("span", "num" + (won && d > 0 ? " bc-up" : ""), signed(d)));
      }
    }
    // The loser's plate reads from the right edge in.
    sub.append(...(won ? bits : bits.reverse()).map((b) => {
      const w = el("span", "bc-un");
      w.append(b);
      return w;
    }));
    plate.append(tag);
    if (bits.length) plate.append(sub);
    return plate;
  }

  // Stocks as icons from the pack (else slanted pips): `n` of `main`'s.
  function bcStocks(main, n, cls) {
    const st = el("span", cls);
    for (let i = 0; i < n; i++) {
      const icon = art(main, "stock", "bc-stock");
      if (icon) {
        icon.addEventListener("error", () => icon.replaceWith(el("i", "bc-pip")));
        st.append(icon);
      } else {
        st.append(el("i", "bc-pip"));
      }
    }
    return st;
  }

  // One game in the strip: its number, W or L for the set's winner, the stage, and the game
  // winner's stocks left.
  function bcGame(g, wIdx) {
    const won = g.winner === wIdx;
    const li = el("li", won ? null : "lost");
    const left = g.winner === 0 ? g.stocks_a : g.stocks_b;
    const main = g.winner === 0 ? [g.char_a, g.costume_a] : [g.char_b, g.costume_b];
    li.append(el("span", "g num", "G" + (g.game_no || "")), el("span", "wl", won ? "W" : "L"),
      el("span", "stage", stageName(g.stage)));
    const n = typeof left === "number" ? Math.max(0, Math.min(left, 4)) : 0;
    const st = bcStocks(main, n, "st");
    if (n) {
      st.setAttribute("role", "img");
      st.setAttribute("aria-label", charName(main[0]) + " · " + n);
    }
    li.append(st);
    return li;
  }

  // `recent`: a board's latest-set entry (names, possibly anonymised); `detail`: the set's own
  // JSON (ratings, mains, games) or null. `opts.label`: the words before the set number on top;
  // `opts.mini`: the small card (the change alone on the plates).
  function broadcast(recent, detail, opts) {
    const o = opts || {};
    // The detail's sides carry ratings and mains; the board's carry the (possibly anonymised) names.
    const sideA = Object.assign({}, detail && detail.a, recent.a);
    const sideB = Object.assign({}, detail && detail.b, recent.b);
    if (!sideA.main && detail && detail.a) sideA.main = detail.a.main;
    if (!sideB.main && detail && detail.b) sideB.main = detail.b.main;
    const aWon = recent.winner === recent.a.account_id;
    const [w, l] = aWon ? [sideA, sideB] : [sideB, sideA];
    const wIdx = aWon ? 0 : 1;

    const bc = el("article", "bc" + (o.mini ? " bc-mini" : ""));
    bc.append(bcSide(w, "bc-w"), bcSide(l, "bc-l"), el("div", "bc-cut"));
    const stage = el("div", "bc-stage");
    const top = el("div", "bc-top");
    const topTag = el("span");
    const topIn = el("i", null, o.label || null);
    topIn.append(el("em", "num", "#" + recent.id));
    topTag.append(topIn);
    top.append(topTag);
    const hi = Math.max(...recent.wins), lo = Math.min(...recent.wins);
    const score = el("div", "bc-score");
    score.setAttribute("role", "img");
    score.setAttribute("aria-label", hi + "–" + lo);
    score.append(el("b", "w", String(hi)), el("b", "l", String(lo)));
    stage.append(top, score, bcPlate(w, "bc-pw", true, o.mini), bcPlate(l, "bc-pl", false, o.mini));
    bc.append(stage);

    const strip = el("div", "bc-games");
    const games = detail && Array.isArray(detail.games)
      ? detail.games.filter((g) => g.state === "counted" && (g.winner === 0 || g.winner === 1))
      : [];
    if (games.length) {
      const ol = el("ol");
      ol.append(...games.map((g) => bcGame(g, wIdx)));
      strip.append(ol);
    }
    const go = el("div", "bc-go");
    go.append(anchor("Set ▸", "/ladder/sets/" + encodeURIComponent(recent.id), "btn btn-accent"));
    if (recent.recap) go.append(anchor("Recap ▸", recent.recap, "btn"));
    strip.append(go);
    bc.append(strip);
    return bc;
  }

  // ---- the live card: a set being played now (the ladder's, and a bracket's) ----------------
  // Both portraits past the cut, "Live" with the set's name and round on top, the games won with
  // the game being played between them, the name plates, the set's games as pips and its link.
  // `opts.mini`: the small card (a rail beside a big one).
  function lvSide(main, fallback, cls) {
    const side = el("div", "bc-side " + cls);
    side.append(el("span", "bc-type", main ? charName(main[0]) : fallback));
    const pic = art(main, "css", "bc-pic");
    if (pic) {
      pic.alt = "";
      pic.addEventListener("error", () => {
        pic.remove();
        side.classList.remove("bc-art");
      });
      side.classList.add("bc-art");
      side.prepend(pic);
    }
    return side;
  }

  function lvPlate(name, href, main, rating, cls, lead) {
    const plate = el("div", "bc-plate " + cls + (lead ? " lv-lead" : ""));
    const tag = anchor("", href, "tag");
    tag.append(el("i", null, name));
    plate.append(tag);
    if (main) {
      const sub = el("div", "sub");
      const w = el("span", "bc-un");
      const icon = art(main, "stock", "bc-stock");
      if (icon) {
        icon.addEventListener("error", () => icon.remove());
        w.append(icon);
      }
      w.append(charName(main[0]));
      sub.append(w);
      if (typeof rating === "number") sub.append(el("span", "num", String(Math.round(rating))));
      plate.append(sub);
    }
    return plate;
  }

  // `c`: { a, b: {name, href, main, rating}, wins: [a, b], bestOf, live: the top tag's words
  // after "Live", round (or null), go: [label, href], words: the card's aria-label }.
  function liveCard(c, opts) {
    const o = opts || {};
    const [wa, wb] = c.wins;
    const now = wa + wb + 1;
    const bc = el("article", "bc lv" + (o.mini ? " bc-mini" : ""));
    if (c.words) bc.setAttribute("aria-label", c.words);
    const mainOf = (p) => (Array.isArray(p.main) ? p.main : null);
    bc.append(lvSide(mainOf(c.a), c.a.name, "bc-w"), lvSide(mainOf(c.b), c.b.name, "bc-l"), el("div", "bc-cut"));
    const stage = el("div", "bc-stage");
    const top = el("div", "bc-top");
    const tag = el("span", "lv-tag");
    const tin = el("i");
    tin.append(el("b", "lv-dot"), "Live ", el("em", c.liveNum ? "num" : null, c.live));
    tag.append(tin);
    top.append(tag);
    if (c.round && !o.mini) {
      const rd = el("span", "lv-rd");
      rd.append(el("i", null, c.round));
      top.append(rd);
    }
    const score = el("div", "bc-score");
    score.setAttribute("role", "img");
    score.setAttribute("aria-label", c.a.name + " " + wa + "–" + wb + " " + c.b.name);
    score.append(el("b", wa > wb ? "w" : "l", String(wa)), el("span", "lv-now num", "G" + now),
      el("b", wb > wa ? "w" : "l", String(wb)));
    stage.append(top, score,
      lvPlate(c.a.name, c.a.href, mainOf(c.a), o.mini ? null : c.a.rating, "bc-pw", wa > wb),
      lvPlate(c.b.name, c.b.href, mainOf(c.b), o.mini ? null : c.b.rating, "bc-pl", wb > wa));
    bc.append(stage);
    const strip = el("div", "bc-games");
    const pips = el("ol", "lv-pips");
    // Every game the set can last: played, being played, to come.
    for (let g = 1; g <= c.bestOf; g++) pips.append(el("li", g < now ? "done" : g === now ? "now" : null, "G" + g));
    const go = el("div", "bc-go");
    go.append(anchor(c.go[0], c.go[1], "btn btn-accent"));
    strip.append(pips, go);
    bc.append(strip);
    return bc;
  }

  // A ladder set being played (`/ladder/api/leaderboard`'s `live`).
  function ladderLive(s, opts) {
    const side = (p) => ({ name: p.name, href: "/ladder/players/" + encodeURIComponent(p.account_id), main: p.main });
    return liveCard({
      a: side(s.a), b: side(s.b), wins: s.wins, bestOf: s.best_of, live: "#" + s.id, liveNum: true,
      go: ["Set ▸", "/ladder/sets/" + encodeURIComponent(s.id)],
    }, opts);
  }

  // A bracket set being played (`liveSetLines`), its players' portraits from their ladder rows
  // (`ladderOf`, by the entrants' accounts: `entrantLadder`), linked to the live view when its game is streamed, else to
  // the set on the bracket.
  function bracketLive(ev, line, bestOf, streamed, ladderOf, opts) {
    const side = (tag) => {
      const p = ladderOf(tag);
      return { name: tag, href: playerHref(tag), main: p && p.main, rating: p ? p.rating : null };
    };
    const key = ev.id + "/" + line.id;
    return liveCard({
      a: side(line.a), b: side(line.b), wins: line.score, bestOf, live: ev.name, round: line.round,
      words: ev.name + " · " + line.words,
      go: streamed ? ["Watch ▸", "/live/" + key] : ["Bracket ▸", eventHref(ev.id) + "#set-" + line.id],
    }, opts);
  }

  // A rating change with its arrow: ▲ up (the accent), ▼ down.
  function ratingDelta(d) {
    const n = Math.round(d);
    const span = el("span", "lad-dl " + (n > 0 ? "up" : n < 0 ? "dn" : "eq"));
    span.append(el("b"), signed(n));
    return span;
  }

  // ---- the split-flap board (the schedule's next bracket, the landing's next) -----------------
  const FLAP_POOL = "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
  function flapTile(ch) {
    const t = el("span", "fl" + (ch === " " ? " sp" : ""));
    t.setAttribute("aria-hidden", "true");
    const b = el("b");
    t.append(b);
    return [t, b];
  }
  function flapTo(t, b, ch) {
    if (b.textContent === ch) return;
    b.textContent = ch;
    if (!still()) {
      t.classList.remove("flip");
      void t.offsetWidth;
      t.classList.add("flip");
    }
  }
  // A fixed board: `text` riffles once into place.
  function flapBoard(host, text) {
    host.setAttribute("role", "img");
    host.setAttribute("aria-label", text);
    host.replaceChildren();
    [...text.toUpperCase()].forEach((ch, i) => {
      const [t, b] = flapTile(ch);
      host.append(t);
      if (ch === " ") return;
      if (still()) {
        b.textContent = ch;
        return;
      }
      const n = 4 + i + Math.floor(Math.random() * 5);
      let k = 0;
      const step = () => {
        k++;
        flapTo(t, b, k >= n ? ch : FLAP_POOL[Math.floor(Math.random() * FLAP_POOL.length)]);
        if (k < n) setTimeout(step, 60);
      };
      setTimeout(step, 150);
    });
  }
  // Counts `cd` down to `target` (unix seconds) each second: two flaps in each `.flaps[data-k]`
  // (d, h, m, s), or the number as text in each `[data-p]`. Returns the stop.
  function countdown(cd, target) {
    const units = {};
    for (const host of cd.querySelectorAll(".flaps[data-k]")) {
      host.replaceChildren();
      units[host.dataset.k] = [0, 1].map(() => {
        const [t, b] = flapTile("0");
        b.textContent = "0";
        host.append(t);
        return [t, b];
      });
    }
    const plain = [...cd.querySelectorAll("[data-p]")];
    const two = (n) => String(Math.min(99, n)).padStart(2, "0");
    function tick() {
      const s = Math.max(0, Math.floor(target - Date.now() / 1000));
      const v = { d: Math.floor(s / 86400), h: Math.floor((s % 86400) / 3600), m: Math.floor((s % 3600) / 60), s: s % 60 };
      for (const k in units) units[k].forEach(([t, b], i) => flapTo(t, b, two(v[k])[i]));
      for (const p of plain) p.textContent = two(v[p.dataset.p]);
      cd.classList.toggle("soon", s < 3600);
      cd.setAttribute("aria-label", "Starts in " + v.d + ":" + two(v.h) + ":" + two(v.m));
    }
    tick();
    const timer = setInterval(tick, 1000);
    return () => clearInterval(timer);
  }

  // Bracket names to ladder rows by account, never by name: `ladderRows(board)` maps account
  // ids to the leaderboard's rows; `entrantLadder(view, rows)` gives a function from one of the
  // event's tags to its entrant's row (the view's `accounts` run beside its `tags`), or null.
  function ladderRows(board) {
    const rows = board && Array.isArray(board.players) ? board.players : [];
    return new Map(rows.map((p) => [p.account_id, p]));
  }
  function entrantLadder(view, rows) {
    const tags = (view && view.tags) || [];
    const accounts = (view && view.accounts) || [];
    const by = new Map(tags.map((t, i) => [t, accounts[i]]));
    return (tag) => {
      const id = by.get(tag);
      return id == null ? null : rows.get(id) || null;
    };
  }

  // ---- the pack prompt: a pack that belongs to this page, opened over it --------------------
  // A signed-in player with an unopened pack that belongs to the page (the server decides:
  // `/ladder/api/packs/prompt`) gets a small Open pack ▸ button, never a popup. Clicking it opens
  // the pack page (`/packs/open/{id}?embed=1`, the only page whose policy runs the opener) in a
  // same-origin frame over this page; nothing of the opener loads before the click. Esc or
  // Close leave at any time; when the pack is done the frame says so (`packDone`) and the
  // overlay closes, telling the page (`ab:packs-opened`) to refresh any binder.

  // What the pack frame `frame` says in `e` (a message event): "done" (its pack is done) or
  // "close" (Esc inside it), only from this site's origin, from that frame's window, and of the
  // right shape; null for anything else, which is ignored.
  function packMessage(e, frame) {
    if (!(e && frame && e.origin === location.origin && e.source === frame.contentWindow)) return null;
    const type = e.data && typeof e.data === "object" ? e.data.type : null;
    return type === "ab-pack-done" ? "done" : type === "ab-pack-close" ? "close" : null;
  }

  function packOverlay(id, opener) {
    const ov = el("div", "pk-ov");
    ov.setAttribute("role", "dialog");
    ov.setAttribute("aria-modal", "true");
    ov.setAttribute("aria-label", "Packs");
    const close = el("button", "btn pk-ov-close", "Close");
    close.type = "button";
    const frame = el("iframe", "pk-ov-frame");
    frame.title = "Packs";
    frame.src = "/packs/open/" + encodeURIComponent(id) + "?embed=1";
    ov.append(close, frame);
    const before = document.activeElement;
    const shut = (done) => {
      window.removeEventListener("message", onMessage);
      document.removeEventListener("keydown", onKey, true);
      ov.remove();
      document.body.classList.remove("pk-ov-on");
      if (done) {
        if (opener) opener.remove();
        document.dispatchEvent(new CustomEvent("ab:packs-opened", { detail: { id } }));
      }
      const back = opener && opener.isConnected ? opener : before;
      if (back && back.focus) back.focus();
    };
    const onMessage = (e) => {
      const what = packMessage(e, frame);
      if (what) shut(what === "done");
    };
    const onKey = (e) => {
      if (e.key === "Escape") { e.preventDefault(); shut(false); }
      // Focus stays in the dialog: Tab moves between Close and the frame.
      if (e.key === "Tab" && !ov.contains(document.activeElement)) { e.preventDefault(); close.focus(); }
    };
    close.addEventListener("click", () => shut(false));
    window.addEventListener("message", onMessage);
    document.addEventListener("keydown", onKey, true);
    document.body.append(ov);
    document.body.classList.add("pk-ov-on");
    // Keys go to the pack (Space, →: the next card; Esc: leave); Tab reaches Close.
    frame.addEventListener("load", () => frame.focus(), { once: true });
    close.focus();
    return ov;
  }

  function packPrompt() {
    if (!document.querySelector("header.site")) return;
    document.addEventListener("ab:packs-opened", () => {
      unopenedPacks = Math.max(0, unopenedPacks - 1);
      showBadge();
    });
    fetch("/ladder/api/packs/prompt?path=" + encodeURIComponent(location.pathname), { cache: "no-store", headers: { accept: "application/json" } })
      .then((res) => (res.ok ? res.json() : null))
      .then((p) => {
        if (!p) return;
        // The account menu's badge: every unopened pack, wherever it belongs.
        unopenedPacks = typeof p.unopened === "number" ? p.unopened : 0;
        showBadge();
        if (typeof p.id !== "number" || document.body.dataset.page === "packs") return;
        const b = el("button", "btn btn-accent pk-prompt", "Open pack ▸");
        b.type = "button";
        b.addEventListener("click", () => packOverlay(p.id, b));
        document.body.append(b);
        document.body.classList.add("has-pk-prompt");
      })
      .catch(() => {});
  }

  // A featured highlights strip into `host` (an empty element, hidden until there is a clip):
  // /v1/highlights/featured with `query` (e.g. "?player=12"). Nothing at all, heading included,
  // when there are no clips or the request fails. A clip is a muted preview that plays while
  // the pointer or the focus is on it; a click plays it with its sound and controls.
  function highlightStrip(host, query) {
    if (!host) return;
    getJson("/v1/highlights/featured" + (query || "")).then((d) => {
      if (!d || !Array.isArray(d.clips) || !d.clips.length) return;
      const head = el("div", "ld-panel-head hls-head");
      const all = el("a", "t-label", "Highlights");
      all.href = "/highlights";
      head.append(all);
      const row = el("div", "hls-row");
      for (const c of d.clips) {
        const v = el("video", "hls-clip");
        v.muted = true;
        v.loop = true;
        v.playsInline = true;
        v.preload = "metadata";
        v.tabIndex = 0;
        if (c.poster) v.poster = c.poster;
        v.src = c.media;
        v.setAttribute("aria-label", c.players.map((p) => p.name).join(" · "));
        const play = () => { v.play().catch(() => {}); };
        const stop = () => { if (!v.controls) v.pause(); };
        v.addEventListener("pointerenter", play);
        v.addEventListener("pointerleave", stop);
        v.addEventListener("focus", play);
        v.addEventListener("blur", stop);
        v.addEventListener("click", () => {
          if (v.controls) return;
          v.controls = true;
          v.muted = false;
          v.loop = false;
          v.currentTime = 0;
          play();
        });
        row.append(v);
      }
      host.replaceChildren(head, row);
      host.hidden = false;
    }).catch(() => {});
  }

  return {
    highlightStrip,
    ladderRows, entrantLadder, packMessage, packOverlay, packPrompt,
    el, icon, getJson, setNotice,
    STATE_LABEL, ROUND_NAMES, roundName, ordinal,
    slotEntrant, doneWinner, isHidden, sideRounds, liveSetLines,
    statusTag, nextUp,
    fmtWhen, fmtDate, knownTime, eventDate, eventHref, playerHref,
    poll, markNav, spark, showQueue, charName, stageName, CHARS, STAGES, stageArt,
    ART, art, artCredit, creditIfArt,
    signed, stat, errorLabel, shortWhen,
    TIERS, tierOf, tradingCard, broadcast, bcStocks,
    liveCard, ladderLive, bracketLive, ratingDelta, flapBoard, countdown, still,
  };
})();
AB.markNav();
AB.showQueue();
AB.packPrompt();
