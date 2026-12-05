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
    img.src = "/art/" + id + "/" + costume + "/" + file + ".png";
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
  // separated by spaces: Brackets is current on /history and on /events/N too).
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

  return {
    el, icon, getJson, setNotice,
    STATE_LABEL, ROUND_NAMES, roundName, ordinal,
    slotEntrant, doneWinner, isHidden, sideRounds, liveSetLines,
    statusTag, nextUp,
    fmtWhen, fmtDate, knownTime, eventDate, eventHref, playerHref,
    poll, markNav, spark, showQueue, charName, stageName, CHARS, STAGES,
    ART, art, artCredit, creditIfArt,
    signed, stat, errorLabel, shortWhen,
  };
})();
AB.markNav();
AB.showQueue();
