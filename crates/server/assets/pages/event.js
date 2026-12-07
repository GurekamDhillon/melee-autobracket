// An event: /events/{id}. A broadcast hero (status, start, name, facts, the action), the podium's
// top three as trading cards with their placement medals once it is done, the entrants as a grid
// of stock icons (a live dot on anyone playing now), and the bracket viewer.
(function () {
  const POLL_MS = 10000;
  const { el, icon, getJson, setNotice, STATE_LABEL, slotEntrant, doneWinner, isHidden, sideRounds, stat, errorLabel } = AB;

  const $ = (id) => document.getElementById(id);
  const eventId = Number(/^\/events\/(\d+)$/.exec(location.pathname)[1]);
  const picker = $("picker");
  let pickerKey = "";
  let drawnKey = "";
  let enteredFor = "";
  let polling = null;
  let scrolledToHash = false;

  // The picker, the layout toggle, the jump to the live set and when the page last heard from
  // the server sit together as one toolbar under the title row (event.html).

  // ---- layout: rounds side by side, or stacked for portrait screens -------------

  const LAYOUT_KEY = "bracket-layout";
  const PORTRAIT = matchMedia("(orientation: portrait)");
  const CALM = matchMedia("(prefers-reduced-motion: reduce)");
  const board = $("board");

  // Storage is touched only here and in storeLayout, each guarded: a browser that refuses it
  // (private mode, blocked site data) gets the automatic choice.
  function readLayout() {
    try { return localStorage.getItem(LAYOUT_KEY); } catch (e) { return null; }
  }

  // The remembered choice, or null where nothing (or nonsense) is stored.
  function storedLayout() {
    const value = readLayout();
    return value === "horizontal" || value === "vertical" ? value : null;
  }

  function storeLayout(value) {
    try { localStorage.setItem(LAYOUT_KEY, value); } catch (e) {}
  }

  // The layout clicked this visit: it wins even where storage refused to remember it, so the
  // toggle always answers; storage only carries the choice to the next visit.
  let chosen = null;
  // Whether a bracket (rather than the sign-up list) is on the board.
  let hasBracket = false;

  // The board is a keyboard-scrollable region only in the horizontal layout, where it scrolls
  // sideways; stacked, it is a plain region.
  function labelBoard() {
    if (!hasBracket) {
      board.removeAttribute("tabindex");
      board.removeAttribute("aria-label");
      return;
    }
    if (board.dataset.layout === "vertical") {
      board.removeAttribute("tabindex");
      board.setAttribute("aria-label", "Bracket");
    } else {
      board.tabIndex = 0;
      board.setAttribute("aria-label", "Bracket");
    }
  }

  function applyLayout() {
    const layout = chosen || storedLayout() || (PORTRAIT.matches ? "vertical" : "horizontal");
    board.dataset.layout = layout;
    $("lay-h").setAttribute("aria-pressed", String(layout === "horizontal"));
    $("lay-v").setAttribute("aria-pressed", String(layout === "vertical"));
    labelBoard();
  }

  function chooseLayout(value) {
    chosen = value;
    storeLayout(value);
    applyLayout();
  }

  function jumpToLive() {
    document.querySelector(".set.live")?.scrollIntoView({ block: "center", behavior: "auto" });
  }

  PORTRAIT.addEventListener("change", applyLayout);
  $("lay-h").addEventListener("click", () => chooseLayout("horizontal"));
  $("lay-v").addEventListener("click", () => chooseLayout("vertical"));
  $("jump-live").addEventListener("click", jumpToLive);
  applyLayout();

  function renderPicker(events) {
    const key = JSON.stringify(events.map((e) => [e.id, e.name, e.state]));
    if (key !== pickerKey) {
      pickerKey = key;
      picker.replaceChildren();
      for (const ev of events) {
        const label = ev.name + " (" + (STATE_LABEL[ev.state] || ev.state) + ")";
        const opt = el("option", null, label);
        opt.value = String(ev.id);
        picker.append(opt);
      }
    }
    $("pick-label").hidden = events.length === 0;
    picker.value = String(eventId);
  }

  // ---- bracket drawing ---------------------------------------------------

  // A tag, linking to the player's profile as every other page does.
  function tagLink(tag) {
    const a = el("a", "tag", tag);
    a.href = AB.playerHref(tag);
    return a;
  }

  // How a set decided without play is stamped.
  const DECIDED_LABEL = { award: "Awarded", dq: "DQ", "double-dq": "DQ" };

  // What a set's row shows as its score: games played before an award or DQ still show; a
  // bare 0-0 gives way to the stamp.
  function scoreText(idx, set, score, decided) {
    const winner = doneWinner(set.state);
    const played = Array.isArray(score) && (score[0] > 0 || score[1] > 0);
    if (played || (score && !decided)) return String(score[idx]);
    if (!decided && winner !== null) return winner === idx ? "W" : "";
    return "";
  }

  function slotRow(slot, idx, set, score, decided, tagOf) {
    const entrant = slotEntrant(slot);
    const winner = doneWinner(set.state);
    let cls = "row";
    if (winner !== null && entrant !== null) cls += winner === idx ? " win" : " lose";
    const row = el("div", cls);
    row.append(el("span", "seed", entrant === null ? "" : entrant + 1));
    if (entrant === null) {
      row.append(el("span", "waiting", "Waiting"));
      return row;
    }
    // The face is aria-hidden (the set's words carry its meaning), so its links stay off the
    // tab order rather than landing focus on something a screen reader cannot see.
    const link = tagLink(tagOf(entrant));
    link.tabIndex = -1;
    row.append(link);
    const cell = el("span", "score");
    if (winner === idx) cell.append(el("span", "tick"));
    cell.append(scoreText(idx, set, score, decided));
    row.append(cell);
    return row;
  }

  // The set as labels, for a screen reader: "Player One 2 · Player Two 0 · Winner Player One".
  function setWords(set, score, decided, tagOf) {
    const names = set.slots.map((s) => (slotEntrant(s) === null ? null : tagOf(slotEntrant(s))));
    if (names[0] === null && names[1] === null) return "Waiting";
    const parts = names.map((n, i) => {
      if (n === null) return "Waiting";
      const sc = scoreText(i, set, score, decided);
      return sc === "" || sc === "W" ? n : n + " " + sc;
    });
    const winner = doneWinner(set.state);
    if (winner !== null && names[winner] !== null) parts.push("Winner " + names[winner]);
    if (decided) parts.push(DECIDED_LABEL[decided] || decided);
    if (set.state === "Ready") parts.push("Live");
    return parts.join(" · ");
  }

  // Sets whose host is streaming the current game to the live relay (GET /v1/live).
  let streamed = new Set();

  function setCard(set, scores, decidedBy, tagOf) {
    if (isHidden(set)) {
      const gap = el("li", "set spacer");
      gap.setAttribute("aria-hidden", "true");
      return gap;
    }
    const score = scores.get(set.id);
    const decided = decidedBy.get(set.id);
    const words = el("span", "sr", setWords(set, score, decided, tagOf));
    if (set.slots.every((s) => slotEntrant(s) === null)) {
      const seat = el("li", "set seat");
      const shown = el("span", null, "Waiting");
      shown.setAttribute("aria-hidden", "true");
      seat.append(words, shown);
      return seat;
    }
    const live = set.state === "Ready";
    // Both players known, nothing played or decided yet: the set is still to come.
    const upcoming = !live && decided === undefined && doneWinner(set.state) === null &&
      set.slots.every((s) => slotEntrant(s) !== null);
    const card = el("li", live ? "set live" : upcoming ? "set upcoming" : "set");
    // Other pages link straight to a set: /events/N#set-M.
    card.id = "set-" + set.id;
    const face = el("div");
    face.setAttribute("aria-hidden", "true");
    if (live) face.append(el("span", "flag", "Live"));
    if (decided) face.append(el("span", "stamp", DECIDED_LABEL[decided] || decided));
    face.append(slotRow(set.slots[0], 0, set, score, decided, tagOf));
    face.append(slotRow(set.slots[1], 1, set, score, decided, tagOf));
    card.append(words, face);
    if (live && streamed.has(set.id)) {
      const watch = el("a", "watch", "Watch ▸");
      watch.href = "/live/" + encodeURIComponent(eventId) + "/" + encodeURIComponent(set.id);
      card.append(watch);
    }
    return card;
  }

  function champion(bracket) {
    const resolved = bracket.sets.every((s) => s.state === "Skipped" || doneWinner(s.state) !== null);
    if (!resolved) return null;
    for (let i = bracket.sets.length - 1; i >= 0; i--) {
      const s = bracket.sets[i];
      const w = doneWinner(s.state);
      if (s.winner_to === null && w !== null) return slotEntrant(s.slots[w]);
    }
    return null;
  }

  // The champion at the end of the grand final: a calm box, the name in display type.
  function championBox(tag) {
    const box = el("div", "ld-box ld-champ");
    box.append(el("div", "t-label", "Champion"));
    const name = tagLink(tag);
    name.className = "tag ld-num ld-champ-name";
    box.append(name);
    return box;
  }

  const SIDES = [
    ["winners", "Winners", "Winners"],
    ["losers", "Losers", "Losers"],
    ["final", "GrandFinal", "Final"],
  ];

  // A round's heading: a chip with its place on the side (the round's number), its name, the
  // matches it holds and its state. The chip's colour carries the state; the words say it too.
  const ROUND_STATE = { done: "Done", now: "Live", todo: "Upcoming" };

  function roundHead(round, n) {
    const head = el("header", "round-head st-" + round.status);
    const chip = el("div", "round-chip");
    const no = el("span", "round-no", String(n + 1));
    no.setAttribute("aria-hidden", "true");
    const shown = round.sets.filter((s) => !isHidden(s)).length;
    const meta = el("p", "round-meta");
    meta.append(el("span", null, shown + (shown === 1 ? " match" : " matches")), " \u00b7 ", el("span", "round-state", ROUND_STATE[round.status] || ""));
    chip.append(no, el("h2", null, round.name), meta);
    head.append(chip);
    return head;
  }

  function renderBracket(view, tagOf) {
    const b = view.bracket;
    const scores = new Map((view.scores || []).map(([id, wins]) => [id, wins]));
    // Sets decided without play (award, DQ): stamped instead of showing a 0-0 score.
    const decidedBy = new Map((view.decided_by || []).map(([id, how]) => [id, String(how)]));
    const grid = el("div", "bracket");
    let finalRow = null;
    let widest = 0;
    for (const [cls, side] of SIDES) {
      const rounds = sideRounds(b, side);
      if (!rounds.length) continue;
      const row = el("div", "side " + cls);
      const first = side === "GrandFinal" ? widest : 0;
      rounds.forEach((round, n) => {
        const col = el("section", "round c" + Math.min(first + n, 12));
        // The run strip's disc for this round jumps here.
        col.dataset.round = cls + "-" + n;
        col.append(roundHead(round, n));
        const list = el("ol", "sets");
        for (const s of round.sets) list.append(setCard(s, scores, decidedBy, tagOf));
        col.append(list);
        row.append(col);
      });
      widest = Math.max(widest, rounds.length);
      if (side === "GrandFinal") finalRow = row;
      grid.append(row);
    }
    const champ = champion(b);
    if (champ !== null) {
      if (!finalRow) {
        finalRow = el("div", "side final");
        grid.append(finalRow);
      }
      finalRow.append(championBox(tagOf(champ)));
    }
    return grid;
  }

  // The run strip: one disc per round, grouped by side; the grand final is a star. Each disc
  // jumps to its round below. A round is done, now (a set is in play), next (the first still to
  // come on its side) or later; the legend under the count says so. On a phone the strip sticks
  // to the top of the screen while the bracket scrolls under it.
  const STATE_HOP = { done: "Done", now: "Live", next: "Next", todo: "Later" };
  // Whether the Key tooltip is open; kept across redraws so a poll does not close it.
  let keyOpen = false;

  function renderStrip(view) {
    const b = view.bracket;
    const strip = el("div", "strip");
    const row = el("div", "strip-row");
    const said = [];
    let total = 0;
    let doneTotal = 0;
    for (const [cls, side, label] of SIDES) {
      const rounds = sideRounds(b, side);
      if (!rounds.length) continue;
      const name = b.format === "SingleElim" ? "Rounds" : label;
      const grp = el("div", "grp");
      // One side needs no name: the count beside the bar already says Rounds.
      if (b.format !== "SingleElim") {
        const grpName = el("span", "grp-name", name);
        grpName.setAttribute("aria-hidden", "true");
        grp.append(grpName);
      }
      const marks = el("span", "marks");
      let nextTaken = false;
      rounds.forEach((r, n) => {
        let state = r.status;
        if (state === "todo" && !nextTaken) {
          state = "next";
          nextTaken = true;
        }
        const hop = el("button", "hop " + state);
        hop.classList.add(r.star ? "star" : "disc");
        hop.type = "button";
        hop.dataset.round = cls + "-" + n;
        hop.setAttribute("aria-label", r.name + " · " + STATE_HOP[state]);
        // Each disc scrolls to its round column; the title says which one on hover.
        hop.title = r.name;
        if (r.star) hop.append(icon("star"));
        else hop.append(String(n + 1));
        marks.append(hop);
      });
      grp.append(marks);
      row.append(grp);
      const done = rounds.filter((r) => r.status === "done").length;
      total += rounds.length;
      doneTotal += done;
      said.push(name + " " + done + "/" + rounds.length);
    }
    // One slim line: the count, a bar, the stamp when complete, and a Key button whose tooltip
    // holds the legend. The count and bar are decoration; the Progress words above speak for them.
    const note = el("div", "strip-note");
    const count = el("span", "strip-count", "Rounds " + doneTotal + "/" + total);
    count.setAttribute("aria-hidden", "true");
    const bar = el("progress", "strip-bar");
    bar.max = Math.max(total, 1);
    bar.value = doneTotal;
    bar.setAttribute("aria-hidden", "true");
    note.append(count, bar);
    const complete = view.summary.state === "complete";
    if (complete) {
      const stamp = el("span", "stamp big", "Complete");
      stamp.setAttribute("aria-hidden", "true");
      note.append(stamp);
    }
    // The legend sits under the discs, always visible at a desktop width. The Key button only
    // shows on a phone, where it opens the same legend under the discs.
    const keyBtn = el("button", "key-toggle", "Key");
    keyBtn.type = "button";
    keyBtn.setAttribute("aria-controls", "strip-key");
    keyBtn.setAttribute("aria-expanded", String(keyOpen));
    const legend = el("span", "key-tip");
    legend.id = "strip-key";
    legend.classList.toggle("open", keyOpen);
    for (const [key, word] of [["done", "Done"], ["now", "Live"], ["upcoming", "Upcoming"]]) legend.append(el("span", "key " + key, word));
    keyBtn.addEventListener("click", () => {
      keyOpen = !keyOpen;
      legend.classList.toggle("open", keyOpen);
      keyBtn.setAttribute("aria-expanded", String(keyOpen));
    });
    note.append(keyBtn);
    row.addEventListener("click", (e) => {
      const hop = e.target.closest(".hop");
      const target = hop && board.querySelector('[data-round="' + hop.dataset.round + '"]');
      if (target) target.scrollIntoView({ block: "start", behavior: CALM.matches ? "auto" : "smooth" });
    });
    strip.append(note, row, legend);
    strip.prepend(el("span", "sr", "Rounds · " + said.join(" · ") + (complete ? " · Complete" : "")));
    return strip;
  }

  // ---- the hero, the entrants and the podium ----------------------------------

  // Ladder rows by account id (`AB.ladderRows`): an entrant's main (its stock icon) and its
  // card, reached through the account the entrant signed up with, never by its name.
  let ladderBy = new Map();
  // The shown event's tag -> ladder row (`AB.entrantLadder`).
  let ladderOfTag = () => null;
  // This event's placings once it is complete (/v1/history).
  let placings = null;

  const STATUS = { running: "Live", signup: "Sign-ups", complete: "Done" };

  function heroState(state) {
    const tag = $("ev-state");
    tag.className = "ev-state st-" + state;
    const i = el("i");
    if (state === "running") i.append(el("b", "lv-dot"));
    i.append(STATUS[state] || state);
    tag.replaceChildren(i);
  }

  // Whether the signed-in player is entered, as the sign-up block last heard: the hero's
  // Enter ▸ reads Signed up while they are, and Enter ▸ again after a withdrawal.
  let meEntered = false;
  function heroGo(state) {
    const go = [];
    if (state === "signup") {
      const a = meEntered ? el("a", "btn", "Signed up") : el("a", "btn btn-accent", "Enter ▸");
      a.href = "#ev-client";
      go.push(a);
    } else {
      const a = el("a", "btn btn-accent", "Bracket ▸");
      a.href = "#ev-bracket";
      go.push(a);
    }
    $("ev-go").replaceChildren(...go);
  }

  // Everyone entered, in seed order: the main's stock icon when the ladder knows the player,
  // the seed, the tag; a live dot on anyone in a set being played now.
  function renderEntrants(tags, playing) {
    const items = tags.map((tag, i) => {
      const li = el("li", "ev-ent" + (playing.has(tag) ? " live" : ""));
      const p = ladderOfTag(tag);
      const icon = p ? AB.art(p.main, "stock") : null;
      const pic = el("span", "ev-ico");
      if (icon) {
        icon.addEventListener("error", () => icon.remove());
        pic.append(icon);
      }
      const link = tagLink(tag);
      link.prepend(pic);
      li.append(el("span", "ev-seed num", String(i + 1)), link);
      if (playing.has(tag)) {
        const dot = el("b", "lv-dot");
        dot.setAttribute("role", "img");
        dot.setAttribute("aria-label", "Live");
        li.append(dot);
      }
      return li;
    });
    if (!items.length) items.push(el("li", "ev-ent ev-none", "–"));
    $("ev-grid").replaceChildren(...items);
    $("ev-count").textContent = String(tags.length);
    AB.creditIfArt($("main"));
  }

  // Before the bracket is drawn: Sign up on the website (signed in) or Sign in (signed out);
  // once signed up, Withdraw ▸. `/v1/events/{id}/signup` answers `{signed_in, entered, player}`.
  let signupBusy = false;
  async function renderSignup(show) {
    const b = $("ev-client");
    b.hidden = !show;
    if (!show || signupBusy) return;
    let me = null;
    try {
      me = await getJson("/v1/events/" + eventId + "/signup");
    } catch (_) {
      return;
    }
    if (meEntered !== !!me.entered) {
      meEntered = !!me.entered;
      heroGo("signup");
    }
    const go = el("div", "ev-signup");
    if (!me.signed_in) {
      const a = el("a", "btn btn-accent", "Sign in ▸");
      a.href = "/oauth2/sign_in?rd=" + encodeURIComponent(location.pathname);
      go.append(a);
    } else if (me.entered) {
      go.append(el("span", "ev-in", "Signed up"));
      const ci = checkinControl(me);
      if (ci) go.append(ci);
      go.append(withdrawButton());
    } else {
      const btn = el("button", "btn btn-accent", "Sign up ▸");
      btn.type = "button";
      const why = el("span", "ev-why");
      if (!me.player) {
        btn.disabled = true;
        why.textContent = "No player";
      }
      btn.addEventListener("click", async () => {
        btn.disabled = true;
        signupBusy = true;
        const res = await fetch("/v1/events/" + eventId + "/signup", {
          method: "POST",
          headers: { "x-ab-csrf": "1", accept: "application/json" },
        }).catch(() => null);
        signupBusy = false;
        let code = "";
        if (res && !res.ok) {
          try { code = (await res.json()).code || ""; } catch (_) { /* not JSON */ }
        }
        if (res && (res.ok || code === "entered")) {
          drawnKey = "";
          refresh();
          return;
        }
        why.textContent = { full: "Full", not_open: "Closed", no_player: "No player" }[code] || "Error " + (res ? res.status : "");
        btn.disabled = false;
      });
      go.append(btn, why);
    }
    b.replaceChildren(go);
  }

  // Check-in (an event with a check-in window, `me.checkin`): before it opens, its opening
  // time; while open, Check in ▸ (or Checked in once done). Entrants who have not checked in
  // when it closes are dropped before the bracket is drawn.
  function checkinControl(me) {
    const w = me.checkin;
    if (!w || typeof w.opens_at !== "number") return null;
    if (me.checked_in) return el("span", "ld-chip ok ev-checked", "Checked in");
    const now = Date.now() / 1000;
    if (now < w.opens_at) return el("span", "ld-chip ev-checkin-at", "Check-in " + AB.shortWhen(w.opens_at));
    if (now >= w.closes_at) return null;
    const box = el("span", "ev-checkin");
    const btn = el("button", "btn btn-accent", "Check in ▸");
    btn.type = "button";
    const why = el("span", "ev-why");
    btn.addEventListener("click", async () => {
      btn.disabled = true;
      signupBusy = true;
      const res = await fetch("/v1/events/" + eventId + "/checkin", {
        method: "POST",
        headers: { "x-ab-csrf": "1", accept: "application/json" },
      }).catch(() => null);
      signupBusy = false;
      let code = "";
      if (res && !res.ok) {
        try { code = (await res.json()).code || ""; } catch (_) { /* not JSON */ }
      }
      if (res && res.ok) {
        drawnKey = "";
        refresh();
        return;
      }
      why.textContent = { not_open: "Closed", not_entered: "Not entered", no_player: "No player" }[code] || "Error " + (res ? res.status : "");
      btn.disabled = false;
    });
    box.append(btn, why);
    return box;
  }

  // Withdraw ▸ takes two clicks: the first arms it as Confirm withdraw ▸ for a few seconds, and
  // a second click only counts once it has been armed a moment (no double-click withdraws).
  const ARM_MS = 4000;
  const ARM_SETTLE_MS = 500;
  function withdrawButton() {
    const btn = el("button", "btn ev-out", "Withdraw ▸");
    btn.type = "button";
    const why = el("span", "ev-why");
    let armedAt = 0;
    let disarm = null;
    const reset = () => {
      clearTimeout(disarm);
      armedAt = 0;
      signupBusy = false;
      btn.textContent = "Withdraw ▸";
      btn.classList.remove("armed");
    };
    btn.addEventListener("click", async () => {
      if (!armedAt) {
        armedAt = Date.now();
        // Armed: the poll leaves the control as it is until it is confirmed or lapses.
        signupBusy = true;
        btn.textContent = "Confirm withdraw ▸";
        btn.classList.add("armed");
        why.textContent = "";
        disarm = setTimeout(reset, ARM_MS);
        return;
      }
      if (Date.now() - armedAt < ARM_SETTLE_MS) return;
      clearTimeout(disarm);
      btn.disabled = true;
      const res = await fetch("/v1/events/" + eventId + "/signup", {
        method: "DELETE",
        headers: { "x-ab-csrf": "1", accept: "application/json" },
      }).catch(() => null);
      let code = "";
      if (res && !res.ok) {
        try { code = (await res.json()).code || ""; } catch (_) { /* not JSON */ }
      }
      reset();
      btn.disabled = false;
      if (res && (res.ok || code === "not_entered")) {
        drawnKey = "";
        refresh();
        return;
      }
      why.textContent = { not_open: "Closed", no_player: "No player" }[code] || "Error " + (res ? res.status : "");
    });
    const box = el("span", "ev-withdraw");
    box.append(btn, why);
    return box;
  }

  // A podium place without a ladder card: the name on a plate.
  function namePlate(tag) {
    const a = el("a", "ev-plate", tag);
    a.href = AB.playerHref(tag);
    return a;
  }

  // Done: the top three as trading cards on the ladder's podium, each with its placement medal.
  function renderPodium(sum) {
    const pod = $("ev-pod");
    const top = (placings || []).filter((p) => p.place >= 1 && p.place <= 3)
      .sort((a, b) => a.place - b.place).slice(0, 3);
    if (sum.state !== "complete" || !top.length) {
      pod.hidden = true;
      return;
    }
    const key = JSON.stringify([top, [...ladderBy.keys()]]);
    if (pod.dataset.key === key) return;
    pod.dataset.key = key;
    const used = new Set();
    const slots = top.map((f) => {
      // Two thirds in a double elimination: the second sits in the second plinth's spot.
      let place = f.place;
      while (used.has(place) && place < 3) place++;
      used.add(place);
      const slot = el("li", "slot s" + place);
      const p = f.account_id == null ? null : ladderBy.get(f.account_id) || null;
      if (p) {
        const host = el("div");
        AB.tradingCard(host, Object.assign({}, p, { season: ladderSeason.name, season_no: ladderSeason.no }), {
          href: AB.playerHref(f.tag), frame: ["gold", "silver", "bronze"][place - 1],
          medal: { place: f.place, event: sum.name }, medalLabel: "Place",
        });
        slot.append(host);
      } else {
        slot.append(namePlate(f.tag));
      }
      const plinth = el("div", "plinth");
      plinth.setAttribute("aria-hidden", "true");
      plinth.append(el("b", null, String(f.place)));
      slot.append(plinth);
      return slot;
    });
    pod.replaceChildren(...slots);
    pod.hidden = false;
    AB.creditIfArt($("main"));
  }
  let ladderSeason = { name: null, no: null };

  // The format and the rules as title-row facts.
  const FORMAT = { SingleElim: "Single", DoubleElim: "Double" };
  function clockText(secs) {
    return Math.floor(secs / 60) + ":" + String(secs % 60).padStart(2, "0");
  }

  function renderHead(view, tagOf) {
    const sum = view.summary;
    const format = view.bracket ? view.bracket.format : null;
    const when = AB.knownTime(sum.starts_at) ? AB.shortWhen(sum.starts_at) : null;
    $("ld-where").textContent = when || "–";
    $("ld-name").textContent = sum.name;
    heroState(sum.state);
    heroGo(sum.state);
    const r = view.ruleset;
    const stats = [stat("Entrants", String(sum.entrants || 0))];
    if (FORMAT[format]) stats.push(stat("Format", FORMAT[format]));
    if (r) {
      stats.push(stat("Best of", format === "DoubleElim" && r.best_of_finals !== r.best_of ? r.best_of + "/" + r.best_of_finals : String(r.best_of)));
      stats.push(stat("Stocks", String(r.stocks)), stat("Timer", clockText(r.timer_secs)));
      // The game plays bracket sets over Slippi Direct, which is fixed at 4 stocks / 8:00: any
      // other ruleset is played without the game's auto-connect (src/ladder/bracket.rs).
      if (r.stocks !== 4 || r.timer_secs !== 480) stats.push(stat("Slippi Direct", "No"));
    }
    const champ = view.bracket ? champion(view.bracket) : null;
    if (champ !== null) {
      const box = stat("Champion", "", "ld-acc");
      box.lastChild.append(tagLink(tagOf(champ)));
      stats.push(box);
    }
    $("ld-stats").replaceChildren(...stats);
  }

  function renderView(view) {
    const sum = view.summary;
    const tags = view.tags || [];
    ladderOfTag = AB.entrantLadder(view, ladderBy);
    const tagOf = (n) => (typeof tags[n] === "string" ? tags[n] : "Entrant " + (n + 1));
    $("title").textContent = sum.name;
    document.title = sum.name + " · melee.rs";
    renderHead(view, tagOf);

    const unverified = view.unverified_games || 0;
    setNotice("unverified", unverified > 0 ? "Unverified games · " + unverified : "");

    // Nothing new since the last drawing: leave the page exactly as it is.
    const key = JSON.stringify([view, [...streamed]]);
    if (key === drawnKey) return;
    drawnKey = key;
    // The entrance plays on the first drawing of the event (and of its bracket), never on a refresh.
    const what = view.bracket ? "bracket" : "signup";
    document.body.classList.toggle("enter", what !== enteredFor);
    enteredFor = what;

    const playing = new Set(view.bracket ? AB.liveSetLines(view).flatMap((l) => [l.a, l.b]) : []);
    renderEntrants(tags, playing);
    renderSignup(sum.state === "signup");
    renderPodium(sum);
    if (view.bracket) {
      $("strip").replaceChildren(renderStrip(view));
      $("board").replaceChildren(renderBracket(view, tagOf));
      hasBracket = true;
      $("jump-live").hidden = !document.querySelector(".set.live");
      $("ev-bracket").hidden = false;
    } else {
      $("strip").replaceChildren();
      $("board").replaceChildren();
      hasBracket = false;
      $("jump-live").hidden = true;
      $("ev-bracket").hidden = true;
    }
    labelBoard();
    // Arrived from a scoreboard elsewhere: bring that set into view, once.
    if (!scrolledToHash) {
      scrolledToHash = true;
      const target = /^#set-\d+$/.test(location.hash) ? document.getElementById(location.hash.slice(1)) : null;
      if (target) target.scrollIntoView({ block: "center", inline: "center" });
    }
  }

  // ---- polling -----------------------------------------------------------

  // The ladder (cards, stock icons) and the results (the podium): asked once, either may be
  // missing (no ladder on this server; a bracket still running).
  let extrasAsked = false;
  async function extras(state) {
    if (extrasAsked && (placings || state !== "complete")) return;
    extrasAsked = true;
    const [board, history] = await Promise.all([
      getJson("/ladder/api/leaderboard").catch(() => null),
      state === "complete" ? getJson("/v1/history").catch(() => null) : null,
    ]);
    if (board && Array.isArray(board.players)) {
      ladderBy = AB.ladderRows(board);
      ladderSeason = { name: board.season, no: board.season_no };
    }
    const mine = (Array.isArray(history) ? history : []).find((h) => h.summary && h.summary.id === eventId);
    if (mine) placings = mine.placings || [];
    drawnKey = "";
  }

  async function refresh() {
    try {
      const [list, view, live] = await Promise.all([
        getJson("/v1/events"),
        getJson("/v1/events/" + eventId),
        getJson("/v1/live?event=" + encodeURIComponent(eventId)).catch(() => []),
      ]);
      streamed = new Set((Array.isArray(live) ? live : []).filter((g) => !g.ended).map((g) => g.set_id));
      await extras(view.summary.state);
      const events = (Array.isArray(list) ? list : []).slice().sort((a, b) => b.id - a.id);
      renderPicker(events);
      renderView(view);
      setNotice("status", "");
      $("updated").textContent = new Date().toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit", second: "2-digit" });
      // The dot blinks once per refresh (only where motion is allowed; see site.css).
      const dot = document.querySelector(".fresh-dot");
      dot.classList.remove("blink");
      void dot.offsetWidth;
      dot.classList.add("blink");
    } catch (err) {
      if (err && err.status === 404) {
        // The event was deleted under us: say so once and stop asking.
        if (polling) polling.stop();
        setNotice("status", "Error 404");
        return;
      }
      setNotice("status", errorLabel(err));
    }
  }

  picker.addEventListener("change", () => {
    location.href = AB.eventHref(picker.value);
  });
  polling = AB.poll(refresh, POLL_MS);
})();
