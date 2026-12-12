// The set page's procedure panel (/ladder/sets/{id}): a bracket set's coin, stage strikes, bans,
// picks and character declarations, for players on stock Slippi (and for the game's hand-off).
// The site holds the procedure (ladder/procedure.rs); this page shows `ProcedureState` and sends
// moves. The pure parts (cellClass, cellBy, turnLine, notes, clock) are checked under Node
// (tests/ladder_procedure_js.mjs); mount() draws the panel and long-polls.
const SetProcedure = (function () {
  const CELL = {
    open: "sp-open", out_of_pool: "sp-out", struck: "sp-struck", banned: "sp-banned",
    won_here: "sp-won", chosen: "sp-chosen",
  };
  const STAGE_MOVES = ["strike", "ban", "pick"];
  // Waits (ms) before asking again when the set has no procedure yet (poll()).
  const NOT_YET = [1000, 2000, 4000, 8000, 16000];
  const VERB = { strike: "Strike", ban: "Ban", pick: "Pick" };
  // "<name> is striking" (drafted wording, Dec 7).
  const DOING = { strike: " is striking", ban: " is banning", pick: " is picking", character: " is picking" };
  // "Time's up: random strike" (drafted wording, Dec 7).
  const TIMED_OUT = { strike: "Time's up: random strike", ban: "Time's up: random ban", pick: "Time's up: random pick" };

  // Whether the viewer can click this stage now: their strike, ban or pick, on an open stage.
  function canAct(stage, state) {
    const s = state && state.step;
    return !!s && state.phase === "procedure" && !state.paused && s.who === "me" &&
      STAGE_MOVES.includes(s.kind) && stage.state === "open";
  }

  // A ladder set's stage rule (`stage_rule`): game 1 random, then the loser picks; no strikes,
  // bans, characters or offers.
  function ladderRule(state) {
    return !!(state && state.stage_rule);
  }

  // Whether a card is crossed out: struck, banned, and on a ladder set the picker's last win
  // (Dave's stupid rule).
  function crossed(stage, state) {
    return stage.state === "struck" || stage.state === "banned" ||
      (ladderRule(state) && stage.state === "won_here");
  }

  // A stage card's classes: its state, and whether it is clickable.
  function cellClass(stage, state) {
    const look = ladderRule(state) && stage.state === "won_here" ? "struck" : stage.state;
    let c = "sp-cell " + (CELL[look] || "sp-out");
    if (canAct(stage, state)) c += " sp-act";
    if (stage.by === "organiser") c += " sp-org";
    return c;
  }

  // Who a struck, banned or won-here card names: `You`, the opponent's name, or `Organiser`.
  function cellBy(stage, opp) {
    if (stage.by === "organiser") return "Organiser";
    if (stage.state === "won_here") return "Won here";
    if (stage.state !== "struck" && stage.state !== "banned") return "";
    return stage.by === "me" ? "You" : opp;
  }

  // The turn line: whose move it is, or why the set waits. Empty when there is nothing to say.
  function turnLine(state, opp) {
    if (!state) return "";
    if (state.paused && state.paused.by === "organiser") return "Paused by organiser";
    if (state.phase === "rejoin_wait") return "Paused";
    if (state.phase === "review") return "Review";
    if (state.phase !== "procedure" || !state.step) return "";
    const s = state.step;
    if (s.who === "me" || s.who === "both") {
      return VERB[s.kind] ? "Your turn · " + VERB[s.kind] : "Your turn";
    }
    if (s.who === "opponent") return opp + (DOING[s.kind] || "");
    return "";
  }

  // The lines under the turn line: the coin (game 1), a time's-up move, an organiser's change.
  function notes(state, opp) {
    const out = [];
    if (!state) return out;
    if (!ladderRule(state) && state.game_no === 1 && state.phase === "procedure" && state.first_mover) {
      out.push(state.first_mover === "me" ? "Coin toss: you strike first" : opp + " strikes first");
    }
    if (state.last_auto && TIMED_OUT[state.last_auto.kind]) out.push(TIMED_OUT[state.last_auto.kind]);
    if (state.by_organiser) out.push("Changed by organiser");
    return out;
  }

  // Whether offers can be made now (the stage is still open), and which: `{stage, waive}`.
  function canOffer(state) {
    const a = state && state.agreements;
    if (!a || state.phase !== "procedure" || state.paused || state.chosen_stage !== null || !state.step) {
      return { stage: false, waive: false };
    }
    return { stage: !!a.stage, waive: !!a.waive_clause && state.game_no > 1 };
  }

  // The open offers split by who made them: `{mine, theirs}`.
  function offerSides(state) {
    const all = (state && state.offers) || [];
    return { mine: all.filter((o) => o.by === "me"), theirs: all.filter((o) => o.by === "opponent") };
  }

  // The stages the offer list names: the open ones only (not struck, banned, won here, chosen
  // or out of the pool).
  function offerable(state) {
    return ((state && state.stages) || []).filter((st) => st.state === "open").map((st) => st.id);
  }

  // Seconds as `0:17`.
  function clock(secs) {
    const s = Math.max(0, Math.floor(secs));
    return Math.floor(s / 60) + ":" + String(s % 60).padStart(2, "0");
  }

  // The panel: drawn into `#sp-panel` for set `id` when the viewer plays it and it has a
  // procedure; nothing otherwise.
  function mount(id, opp, code) {
    const { el, setNotice, charName, stageName, stageArt, art, CHARS } = AB;
    const panel = document.getElementById("sp-panel");
    if (!panel) return;
    const base = "/ladder/api/sets/" + encodeURIComponent(id);
    let state = null;
    let busy = false;

    async function send(path, body) {
      if (busy) return;
      busy = true;
      try {
        const r = await fetch(base + path, {
          method: "POST",
          headers: { "x-ab-csrf": "1", "content-type": "application/json", accept: "application/json" },
          body: body ? JSON.stringify(body) : undefined,
        });
        if (r.ok && r.status !== 204) {
          state = await r.json();
        } else if (r.status === 409) {
          // Someone moved first: the fresh state replaces ours, silently.
          const j = await r.json().catch(() => null);
          if (j && j.state) state = j.state;
        } else if (!r.ok) {
          setNotice("status", "Error " + r.status);
        }
      } finally {
        busy = false;
        draw();
      }
    }

    function move(kind, value) {
      if (!state) return;
      send("/procedure/moves", { rev: state.rev, game_no: state.game_no, kind, value });
    }

    // A stage tile: the stage's picture edge to edge (the card crop, else the wide render, else
    // the stage select icon on a dark ground, else the name alone), its name over a fade, and
    // for a struck or banned stage the slash and who did it.
    function stageCard(stage) {
      const b = el("button", cellClass(stage, state));
      b.type = "button";
      b.disabled = !canAct(stage, state);
      const pic = stageArt(stage.id, "card", "sp-pic") || stageArt(stage.id, "full", "sp-pic") ||
        stageArt(stage.id, "icon", "sp-pic sp-icon");
      if (pic) b.append(pic);
      else b.classList.add("sp-noart");
      if (crossed(stage, state)) b.append(el("span", "sp-slash"));
      const by = cellBy(stage, opp);
      if (by) {
        const tag = el("span", "sp-by" + (stage.by === "me" ? " sp-by-me" : ""));
        tag.append(el("i", null, by));
        b.append(tag);
      }
      b.append(el("span", "sp-name", stageName(stage.id)));
      b.addEventListener("click", () => move(state.step.kind, stage.id));
      return b;
    }

    // Offers: the opponent's to answer, mine waiting, and a stage (or the clause) to offer.
    function offerRow() {
      const can = canOffer(state);
      const { mine, theirs } = offerSides(state);
      if (!can.stage && !can.waive && !theirs.length) return;
      const row = el("div", "sp-offers");
      const what = (o) => (o.waive ? "Stage clause" : stageName(o.stage));
      for (const o of theirs) {
        const box = el("span", "sp-offer");
        box.append(el("span", "ld-chip", opp + " · " + what(o)));
        for (const [label, path] of [["Accept", "accept"], ["Decline", "decline"]]) {
          const b = el("button", "btn btn-sm", label);
          b.type = "button";
          b.addEventListener("click", () => send("/procedure/offers/" + o.n + "/" + path, {}));
          box.append(b);
        }
        row.append(box);
      }
      for (const o of mine) row.append(el("span", "ld-chip", "Offered · " + what(o)));
      const ids = offerable(state);
      if (can.stage && ids.length) {
        const group = el("span", "sp-offer-pick");
        const box = el("span", "pick-box");
        const pick = el("select", "sp-pick");
        for (const id of ids) {
          const opt = el("option", null, stageName(id));
          opt.value = String(id);
          pick.append(opt);
        }
        const b = el("button", "btn btn-sm", "Offer this stage");
        b.type = "button";
        b.addEventListener("click", () => send("/procedure/offers", { stage: Number(pick.value) }));
        box.append(pick);
        group.append(box, b);
        row.append(group);
      }
      if (can.waive) {
        const b = el("button", "btn btn-sm", "Waive clause");
        b.type = "button";
        b.addEventListener("click", () => send("/procedure/offers", { waive: "clause" }));
        row.append(b);
      }
      panel.append(row);
    }

    function charGrid() {
      const grid = el("div", "sp-chars");
      CHARS.forEach((name, i) => {
        const b = el("button", "sp-char");
        b.type = "button";
        const icon = art([i, 0], "stock", "sp-char-icon");
        if (icon) b.append(icon);
        b.append(el("span", "sp-char-name", charName(i)));
        b.addEventListener("click", () => move("character", i));
        grid.append(b);
      });
      return grid;
    }

    // A player's declared fighter: the stock icon and the name, or why there is none yet.
    function fighter(v) {
      const dd = el("dd", "sp-fighter");
      if (v === "hidden") {
        dd.classList.add("sp-hidden");
        dd.textContent = "Hidden until both pick";
      } else if (v === "timed_out" || v === null || v === undefined) {
        dd.classList.add("sp-none");
        dd.textContent = "–";
      } else {
        const icon = art([v, 0], "stock", "sp-fighter-icon");
        if (icon) dd.append(icon);
        dd.append(el("span", null, charName(v)));
      }
      return dd;
    }

    function draw() {
      panel.replaceChildren();
      if (!state) return;
      panel.hidden = false;
      // The page compacts its portraits while the panel is up (ladder-procedure.css).
      const main = panel.closest("main");
      if (main) main.classList.add("sp-on");
      const head = el("div", "ld-panel-head");
      const ladder = ladderRule(state);
      head.append(el("span", "t-label", ladder ? "Stage" : "Set procedure"),
        el("span", "t-label", "Game " + state.game_no + " · " + state.score[0] + "–" + state.score[1]));
      const turn = el("div", "sp-turn");
      const mine = state.step && state.phase === "procedure" && !state.paused &&
        (state.step.who === "me" || state.step.who === "both");
      turn.append(el("span", "ld-num sp-line" + (mine ? " sp-mine" : ""), turnLine(state, opp)));
      const t = el("span", "ld-num sp-clock");
      t.id = "sp-clock";
      turn.append(t);
      panel.append(head, turn);
      for (const n of notes(state, opp)) panel.append(el("div", "t-label sp-note", n));
      const cards = el("div", "sp-stages");
      for (const s of state.stages) cards.append(stageCard(s));
      panel.append(cards);
      offerRow();
      // Characters: mine and the opponent's, and the grid on my declaration (none on a ladder
      // set: its players pick fighters in the game).
      if (!ladder) {
        const chars = el("dl", "sp-who");
        for (const [label, v, side] of [["You", state.characters.me, "sp-me"], [opp, state.characters.opponent, "sp-them"]]) {
          const box = el("div", "sp-side " + side);
          box.append(el("dt", "t-label", label), fighter(v));
          chars.append(box);
        }
        panel.append(chars);
      }
      const s = state.step;
      if (s && s.kind === "character" && state.phase === "procedure" && !state.paused &&
          (s.who === "me" || s.who === "both") && state.characters.me === null) {
        panel.append(charGrid());
      }
      // Ready: the Direct line and the stage, for whichever player Slippi asks.
      if ((state.phase === "ready" || state.phase === "playing") && state.chosen_stage !== null) {
        const go = el("div", "sp-go");
        if (code) go.append(el("div", null, "Play on Slippi: Direct, code " + code));
        go.append(el("div", null, "When Slippi asks for the stage, pick " + stageName(state.chosen_stage)));
        panel.append(go);
      }
      if (state.keep && !state.keep.me) {
        const k = el("button", "btn", "Keep this game");
        k.type = "button";
        k.addEventListener("click", () => send("/games/" + state.keep.game + "/keep"));
        panel.append(k);
      }
      tickClock();
    }

    function tickClock() {
      const c = document.getElementById("sp-clock");
      if (!c || !state) return;
      const s = state.step;
      const live = s && state.phase === "procedure" && s.who !== "site";
      c.textContent = live ? clock(s.deadline - Date.now() / 1000) : "";
    }

    async function poll() {
      // A set without a procedure answers 404, but so does one whose procedure starts within the
      // queue's next tick (a ladder set just made active): ask again a few times, further apart.
      let misses = 0;
      for (;;) {
        const q = state ? "?rev=" + state.rev + "&wait=25" : "?wait=0";
        try {
          const r = await fetch(base + "/procedure" + q, { headers: { accept: "application/json" } });
          if (r.status === 403) return;
          if (r.status === 404) {
            if (++misses > NOT_YET.length) return;
            await new Promise((ok) => setTimeout(ok, NOT_YET[misses - 1]));
            continue;
          }
          misses = 0;
          if (!r.ok) throw new Error(String(r.status));
          if (!busy) {
            state = await r.json();
            draw();
          }
          if (state.phase === "done") return;
        } catch (_) {
          await new Promise((ok) => setTimeout(ok, 2000));
        }
      }
    }

    setInterval(tickClock, 1000);
    poll();
  }

  return { cellClass, cellBy, turnLine, notes, clock, canAct, canOffer, offerSides, offerable, ladderRule, crossed, mount };
})();
