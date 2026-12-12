// The organiser page: /admin/ (organisers with a recent second factor; nginx lets only the
// organiser group reach it). One tab per job, each drawn from /admin/api/...; every change is a
// POST with the CSRF header, and a destructive one takes two clicks (the first arms it).
(function () {
  const { el, getJson, setNotice, shortWhen, errorLabel } = AB;
  const $ = (id) => document.getElementById(id);
  const dash = "–";
  const main = $("main");
  const body = $("adm-body");

  // ---- talking to the server --------------------------------------------------------------

  async function api(method, path, data) {
    const init = { method, headers: { "x-ab-csrf": "1", accept: "application/json" } };
    if (data !== undefined) {
      init.headers["content-type"] = "application/json";
      init.body = JSON.stringify(data);
    }
    const res = await fetch(path, init);
    let json = null;
    try { json = await res.json(); } catch (_) { /* no body */ }
    if (!res.ok) {
      const err = new Error(path + " " + res.status);
      err.status = res.status;
      err.body = json || {};
      throw err;
    }
    return json;
  }

  async function load(path) {
    try {
      return await getJson(path);
    } catch (e) {
      // getJson drops the body; ask again for it so a refusal can say where to sign in.
      if (e.status === 403 || e.status === 401) {
        try { await api("GET", path); } catch (full) { gate(full); throw full; }
      }
      throw e;
    }
  }

  // Not an organiser, or the second factor is missing or stale: the page offers the way back.
  function gate(e) {
    const b = e.body || {};
    $("adm-gate").hidden = false;
    if (typeof b.sign_in_url === "string" && b.sign_in_url.startsWith("/")) $("adm-signin").href = b.sign_in_url;
    if (typeof b.mfa_setup_url === "string" && /^https:\/\//.test(b.mfa_setup_url)) {
      $("adm-mfa").href = b.mfa_setup_url;
      $("adm-mfa").hidden = false;
    }
  }

  function done() {
    main.removeAttribute("aria-busy");
  }

  // A refusal or a failure, as a label on the control's row.
  function errChip(e) {
    const b = (e && e.body) || {};
    const field = typeof b.error === "string" ? b.error.split(" ")[0] : "";
    const known = /^[a-z_]+$/.test(field) && field.length < 20 ? " · " + field : "";
    return el("span", "ld-chip ld-err adm-err", errorLabel(e) + known);
  }

  // ---- small parts ------------------------------------------------------------------------

  function btn(label, cls, onClick) {
    const b = el("button", "btn btn-sm" + (cls ? " " + cls : ""), label);
    b.type = "button";
    if (onClick) b.addEventListener("click", onClick);
    return b;
  }

  // A destructive action: the first click arms it as Confirm for a few seconds.
  const ARM_MS = 4000;
  function armed(label, run) {
    const b = btn(label, "adm-danger");
    let at = 0;
    let timer = null;
    const reset = () => { at = 0; clearTimeout(timer); b.textContent = label; b.classList.remove("armed"); };
    b.addEventListener("click", async () => {
      if (!at) {
        at = Date.now();
        b.textContent = "Confirm";
        b.classList.add("armed");
        timer = setTimeout(reset, ARM_MS);
        return;
      }
      if (Date.now() - at < 400) return;
      reset();
      b.disabled = true;
      await run(b);
      b.disabled = false;
    });
    return b;
  }

  // An irreversible action with wide effect: its button stays off until `word()` is typed in
  // the Confirm field beside it.
  function typed(label, word, run) {
    const box = el("div", "adm-inline adm-typed");
    const c = input("text", "", { spellcheck: false, autocomplete: "off" });
    const b = btn(label, "adm-danger");
    const sync = () => {
      const w = word().trim();
      b.disabled = !w || c.value.trim().toLowerCase() !== w.toLowerCase();
      c.placeholder = w;
    };
    c.addEventListener("input", sync);
    b.addEventListener("click", async () => {
      if (b.disabled) return;
      b.disabled = true;
      if (await run(b, c.value.trim())) c.value = "";
      sync();
    });
    box.append(field("Confirm", c), b);
    box.sync = sync;
    sync();
    return box;
  }

  // Runs `fn` for a button; on failure the error chip goes after the button.
  async function act(b, fn) {
    const old = b.parentNode && b.parentNode.querySelector(".adm-err");
    if (old) old.remove();
    try {
      await fn();
      return true;
    } catch (e) {
      if (e.status === 401 || e.status === 403) gate(e);
      b.after(errChip(e));
      return false;
    }
  }

  function input(type, value, extra) {
    const i = el("input", "field");
    i.type = type;
    if (value !== undefined && value !== null) i.value = String(value);
    Object.assign(i, extra || {});
    return i;
  }

  function select(options, value) {
    const s = el("select");
    for (const [v, label] of options) {
      const o = el("option", null, label);
      o.value = String(v);
      s.append(o);
    }
    if (value !== undefined && value !== null) s.value = String(value);
    return s;
  }

  const FORM_TAGS = new Set(["INPUT", "SELECT", "TEXTAREA"]);
  function field(label, control, wide) {
    // A label only around one control: round a group of buttons, a click on it would press one.
    const f = el(FORM_TAGS.has(control.tagName) ? "label" : "div", "adm-f" + (wide ? " wide" : ""));
    f.append(el("span", "t-label", label));
    if (control.tagName === "SELECT") {
      const box = el("span", "pick-box");
      box.append(control);
      f.append(box);
    } else {
      f.append(control);
    }
    return f;
  }

  function table(heads, rows) {
    if (!rows.length) {
      const e = el("div", "empty adm-empty");
      e.append(el("span", "ld-num", "0"));
      return e;
    }
    const wrap = el("div", "ld-scroll");
    const t = el("table", "ld-table adm-table");
    const tr = el("tr");
    for (const h of heads) tr.append(el("th", null, h));
    const thead = el("thead");
    thead.append(tr);
    const tb = el("tbody");
    for (const cells of rows) {
      const r = el("tr");
      for (const c of cells) {
        const td = el("td");
        if (c instanceof Node) td.append(c);
        else td.textContent = c === null || c === undefined ? dash : String(c);
        r.append(td);
      }
      tb.append(r);
    }
    t.append(thead, tb);
    wrap.append(t);
    return wrap;
  }

  function panel(label, count, ...tools) {
    const p = el("section", "ld-panel adm-panel");
    const head = el("div", "ld-panel-head adm-panel-head");
    const l = el("span", "t-label", label);
    head.append(l);
    if (count !== null && count !== undefined) head.append(el("span", "count quiet", String(count)));
    const t = el("span", "adm-tools");
    t.append(...tools);
    head.append(t);
    p.append(head);
    return p;
  }

  function cell(...parts) {
    const s = el("span", "adm-cell");
    s.append(...parts);
    return s;
  }

  function when(unix) {
    return AB.knownTime(unix) ? shortWhen(unix) : dash;
  }

  // A unix time as a datetime-local value, and back.
  function toLocal(unix) {
    if (!AB.knownTime(unix)) return "";
    const d = new Date(unix * 1000);
    const p = (n) => String(n).padStart(2, "0");
    return d.getFullYear() + "-" + p(d.getMonth() + 1) + "-" + p(d.getDate()) + "T" + p(d.getHours()) + ":" + p(d.getMinutes());
  }
  function fromLocal(v) {
    const t = new Date(v).getTime();
    return Number.isFinite(t) ? Math.floor(t / 1000) : null;
  }

  const STATE = { signup: "Signups", running: "Live", complete: "Done", cancelled: "Cancelled" };
  function stateTag(s) {
    return el("span", "status " + (s === "running" ? "running" : s === "signup" ? "signup" : ""), STATE[s] || s);
  }

  const FORMATS = [["single_elim", "Single elim"], ["double_elim", "Double elim"]];
  const BEST_OF = [["", dash], [1, "Bo1"], [3, "Bo3"], [5, "Bo5"], [7, "Bo7"]];
  const DAYS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
  const UNIT = { daily: "d", weekly: "wk", monthly: "mo" };

  function hhmm(mins) {
    return String(Math.floor(mins / 60)).padStart(2, "0") + ":" + String(mins % 60).padStart(2, "0");
  }

  function seriesWhen(s) {
    const day = s.cadence === "weekly" ? DAYS[s.weekday] || dash : s.cadence === "monthly" ? "Day " + s.monthday : "Daily";
    const parts = [day, hhmm(s.time_mins)];
    if (s.every > 1) parts.push(s.every + " " + UNIT[s.cadence]);
    parts.push(s.tz);
    return parts.join(" · ");
  }

  // The zones the browser knows, for the zone field's suggestions.
  function zoneList() {
    const id = "adm-zones";
    if ($(id)) return id;
    const dl = el("datalist");
    dl.id = id;
    const zones = typeof Intl.supportedValuesOf === "function" ? Intl.supportedValuesOf("timeZone") : ["UTC"];
    for (const z of zones) {
      const o = el("option");
      o.value = z;
      dl.append(o);
    }
    document.body.append(dl);
    return id;
  }

  // A form in a panel: fields, then Save and Close. `submit` gets the form's values.
  function form(fields, submit, close) {
    const f = el("form", "adm-form");
    f.noValidate = true;
    const grid = el("div", "adm-grid");
    grid.append(...fields);
    const save = el("button", "btn btn-accent btn-sm", "Save");
    save.type = "submit";
    const bar = el("div", "adm-acts");
    bar.append(save, btn("Close", "btn-quiet", close));
    f.append(grid, bar);
    f.addEventListener("submit", async (ev) => {
      ev.preventDefault();
      save.disabled = true;
      const ok = await act(save, submit);
      save.disabled = false;
      if (ok) close();
    });
    return f;
  }

  // ---- Events: series and events ----------------------------------------------------------

  async function drawEvents() {
    const [series, events] = await Promise.all([load("/admin/api/series"), load("/admin/api/events")]);
    const wrap = el("div", "adm-stack");

    // Series
    const sp = panel("Series", series.series.length, btn("New series", null, () => seriesForm(sp, null)));
    sp.append(table(
      ["Name", "When", "Check-in", "Next", ""],
      series.series.map((s) => {
        const next = s.next ? cell(el("span", null, s.next.name), el("span", "ld-sub", when(s.next.starts_at))) : dash;
        const tools = el("span", "adm-row-acts");
        tools.append(
          btn("Edit", null, () => seriesForm(sp, s)),
          btn(s.paused ? "Resume" : "Pause", null, async (e) => {
            if (await act(e.currentTarget, () => api("POST", "/admin/api/series/" + s.id + "/pause", { paused: !s.paused }))) refresh();
          }),
          armed("Delete", async (b) => { if (await act(b, () => api("DELETE", "/admin/api/series/" + s.id))) refresh(); }));
        const name = cell(el("span", "ld-who", s.name_pattern));
        if (s.paused) name.append(el("span", "ld-chip", "Paused"));
        return [name, seriesWhen(s), s.checkin_mins + " min", next, tools];
      })));
    wrap.append(sp);

    // Events
    const ep = panel("Events", events.upcoming.length, btn("New event", null, () => eventForm(ep, null)));
    ep.append(table(
      ["Name", "Start", "State", "Entrants", "Check-in", ""],
      events.upcoming.map((e) => {
        const tools = el("span", "adm-row-acts");
        tools.append(el("a", "btn btn-sm", "Open"));
        tools.lastChild.href = AB.eventHref(e.id);
        if (e.state === "signup") {
          tools.append(
            btn("Edit", null, () => eventForm(ep, e)),
            armed("Start", async (b) => { if (await act(b, () => api("POST", "/admin/api/events/" + e.id + "/start", {}))) refresh(); }),
            armed("Cancel", async (b) => { if (await act(b, () => api("POST", "/admin/api/events/" + e.id + "/cancel", {}))) refresh(); }));
        }
        if (deletable(e)) tools.append(armed("Delete", async (b) => { if (await act(b, () => api("DELETE", "/admin/api/events/" + e.id))) refresh(); }));
        const checkin = e.checkin_mins === null ? dash : e.checked_in + " / " + e.entrants;
        return [el("span", "ld-who", e.name), when(e.starts_at), stateTag(e.state), String(e.entrants), checkin, tools];
      })));
    const rp = el("div", "adm-sub");
    rp.append(el("span", "t-label", "Recent"));
    rp.append(table(
      ["Name", "Start", "State", "Entrants", ""],
      events.recent.map((e) => {
        const a = el("a", "tag", e.name);
        a.href = AB.eventHref(e.id);
        const tools = el("span", "adm-row-acts");
        if (deletable(e)) tools.append(armed("Delete", async (b) => { if (await act(b, () => api("DELETE", "/admin/api/events/" + e.id))) refresh(); }));
        return [a, when(e.starts_at), stateTag(e.state), String(e.entrants), tools];
      })));
    ep.append(rp);
    wrap.append(ep);
    return wrap;
  }

  function placeForm(p, f) {
    const old = p.querySelector(".adm-form.adm-pop");
    if (old) old.remove();
    f.classList.add("adm-pop");
    p.querySelector(".adm-panel-head").after(f);
    const first = f.querySelector("input, select");
    if (first) first.focus();
  }

  function seriesForm(p, s) {
    const v = s || { name_pattern: "", format: "double_elim", best_of: null, cadence: "weekly", every: 1, weekday: 4, monthday: 1, time_mins: 19 * 60, tz: Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC", checkin_mins: 30, description: "" };
    const name = input("text", v.name_pattern, { placeholder: "Weekly #{n}", maxLength: 60, required: true });
    const format = select(FORMATS, v.format);
    const bestOf = select(BEST_OF, v.best_of === null ? "" : v.best_of);
    const cadence = select([["daily", "Daily"], ["weekly", "Weekly"], ["monthly", "Monthly"]], v.cadence);
    const every = input("number", v.every, { min: 1, max: 12, step: 1 });
    const weekday = select(DAYS.map((d, i) => [i, d]), v.weekday === null ? 4 : v.weekday);
    const monthday = input("number", v.monthday || 1, { min: 1, max: 28, step: 1 });
    const time = input("time", hhmm(v.time_mins));
    const tz = input("text", v.tz, { spellcheck: false });
    tz.setAttribute("list", zoneList());
    const checkin = input("number", v.checkin_mins, { min: 1, max: 1440, step: 1 });
    const desc = input("text", v.description || "", { maxLength: 280 });
    const dayF = field("Day", weekday);
    const dateF = field("Day", monthday);
    const sync = () => {
      dayF.hidden = cadence.value !== "weekly";
      dateF.hidden = cadence.value !== "monthly";
    };
    cadence.addEventListener("change", sync);
    sync();
    const f = form([
      field("Name", name, true), field("Format", format), field("Best of", bestOf),
      field("Repeat", cadence), field("Every", every), dayF, dateF, field("Time", time), field("Zone", tz),
      field("Check-in · min", checkin), field("Description", desc, true),
    ], () => {
      const [h, m] = (time.value || "00:00").split(":").map(Number);
      const data = {
        name_pattern: name.value, format: format.value, best_of: bestOf.value === "" ? null : Number(bestOf.value),
        cadence: cadence.value, every: Number(every.value), weekday: Number(weekday.value), monthday: Number(monthday.value),
        time_mins: h * 60 + m, tz: tz.value.trim(), checkin_mins: Number(checkin.value), description: desc.value,
      };
      return api("POST", s ? "/admin/api/series/" + s.id : "/admin/api/series", data).then(refresh);
    }, () => f.remove());
    placeForm(p, f);
  }

  function eventForm(p, e) {
    const soon = Math.floor(Date.now() / 1000 / 3600 + 24) * 3600;
    const name = input("text", e ? e.name : "", { maxLength: 80, required: true });
    const start = input("datetime-local", toLocal(e ? e.starts_at : soon));
    const checkin = input("number", e && e.checkin_mins !== null ? e.checkin_mins : 30, { min: 1, max: 1440, step: 1 });
    const desc = input("text", e ? e.description || "" : "", { maxLength: 280 });
    const fields = [field("Name", name, true)];
    let format = null;
    let bestOf = null;
    if (!e) {
      format = select(FORMATS, "double_elim");
      bestOf = select(BEST_OF, "");
      fields.push(field("Format", format), field("Best of", bestOf));
    }
    fields.push(field("Start", start), field("Check-in · min", checkin), field("Description", desc, true));
    const f = form(fields, () => {
      const data = { name: name.value, starts_at: fromLocal(start.value), checkin_mins: Number(checkin.value), description: desc.value };
      if (!e) {
        data.format = format.value;
        data.best_of = bestOf.value === "" ? null : Number(bestOf.value);
      }
      return api("POST", e ? "/admin/api/events/" + e.id : "/admin/api/events", data).then(refresh);
    }, () => f.remove());
    placeForm(p, f);
  }

  // A one-off event nobody entered, not started (or cancelled): it can go.
  const deletable = (e) => e.series_id === null && e.entrants === 0 && (e.state === "signup" || e.state === "cancelled");

  // ---- Disputes: ladder sets held for an organiser, and the bracket review queue ------------

  const GAME_STATE = { pending: "Pending", counted: "Counted", excluded: "Excluded", disputed: "Disputed" };

  function replayLink(href, label) {
    if (!href) return el("span", "ld-chip", label + " " + dash);
    const a = el("a", "btn btn-sm", label + " ▾");
    a.href = href;
    a.setAttribute("download", "");
    return a;
  }

  function disputeCard(s) {
    const box = el("div", "ld-box adm-case");
    const head = el("div", "adm-case-head");
    const title = el("div", "adm-cell");
    title.append(el("span", "t-label", "Set #" + s.id));
    const vs = el("span", "ld-box-name");
    vs.textContent = s.a.name + " " + s.a.wins + dash + s.b.wins + " " + s.b.name;
    title.append(vs, el("span", "ld-sub adm-mono", s.a.code + " · " + s.b.code + " · Bo" + s.best_of));
    const page = el("a", "btn btn-sm", "Set ▸");
    page.href = s.page;
    const chips = el("span", "adm-links");
    chips.append(el("span", "ld-chip" + (s.state === "disputed" ? " ld-err adm-err" : ""), s.state === "disputed" ? "Disputed" : "Held"), page);
    head.append(title, chips);
    box.append(head);
    box.append(table(
      ["Game", "Stage", "Players", "Winner", "Copies", "State"],
      s.games.map((g) => {
        const copies = el("span", "adm-links");
        for (const c of g.copies) {
          const who = c.side === "a" ? s.a.name : s.b.name;
          copies.append(replayLink(c.replay, (c.kind === "upload" ? "Upload" : "Stream") + " · " + who));
        }
        if (!g.copies.length) copies.append(replayLink(g.replay, "Replay"));
        const st = el("span", "adm-links");
        st.append(el("span", "ld-chip" + (g.state === "disputed" ? " ld-err adm-err" : ""), GAME_STATE[g.state] || g.state));
        if (g.held) st.append(el("span", "ld-chip", "Held"));
        if (g.verify) st.append(el("span", "ld-chip", "Verify · " + g.verify.split(" ")[0]));
        if (g.end && g.end !== "game") st.append(el("span", "ld-chip", g.end === "left" ? "Left" : "Desync"));
        const winner = g.winner === "a" ? s.a.name : g.winner === "b" ? s.b.name : dash;
        return [g.game_no === null ? dash : String(g.game_no), AB.stageName(g.stage),
          AB.charName(g.char_a) + " · " + AB.charName(g.char_b), winner, copies, st];
      })));
    const acts = el("div", "adm-acts");
    const go = (outcome) => async (b) => {
      if (await act(b, () => api("POST", "/admin/api/ladder/sets/" + s.id + "/resolve", { outcome }))) refresh();
    };
    acts.append(armed("Win · " + s.a.name, go("a")), armed("Win · " + s.b.name, go("b")), armed("Void", go("void")));
    box.append(acts);
    return box;
  }

  function reviewRow(q) {
    const tags = q.tags || [dash, dash];
    const tools = el("span", "adm-row-acts");
    const go = (r) => async (b) => {
      if (await act(b, () => api("POST", "/admin/api/queue/" + q.id + "/resolve", r))) refresh();
    };
    tools.append(
      armed("Award · " + tags[0], go({ Award: { slot: 0 } })),
      armed("Award · " + tags[1], go({ Award: { slot: 1 } })),
      armed("Replay", go("Replay")),
      armed("DQ · " + tags[0], go({ Dq: { slot: 0 } })),
      armed("DQ · " + tags[1], go({ Dq: { slot: 1 } })));
    const ev = el("a", "tag", "#" + q.event_id);
    ev.href = AB.eventHref(q.event_id);
    const verdict = q.verdict ? (typeof q.verdict === "string" ? q.verdict : Object.keys(q.verdict)[0]) : dash;
    return [ev, String(q.set_id), q.game_id === null ? dash : "#" + q.game_id, el("span", "ld-chip", q.reason), verdict, tags[0] + " · " + tags[1], tools];
  }

  // A live bracket set's procedure: the organiser's overrides (undo the last move, set the stage
  // or the first striker, restart the game's procedure, pause or resume it, add 30 seconds).
  function procedureRow(p) {
    const tools = el("span", "adm-row-acts");
    const go = (body) => async (b) => {
      if (await act(b, () => api("POST", "/admin/api/ladder/sets/" + p.id + "/procedure", body))) refresh();
    };
    const stage = select(p.stages.map((id) => [id, AB.stageName(id)]), p.chosen_stage);
    const plain = (label, body) => btn(label, null, (e) => go(body)(e.currentTarget));
    tools.append(
      armed("Undo", go({ action: "undo" })),
      plain("+30s", { action: "extend", secs: 30 }),
      p.paused ? plain("Resume", { action: "resume" }) : plain("Pause", { action: "pause" }),
      armed("First · " + p.a, go({ action: "set_first", side: "a" })),
      armed("First · " + p.b, go({ action: "set_first", side: "b" })),
      stage,
      armed("Set stage", (b) => go({ action: "set_stage", stage: Number(stage.value) })(b)),
      armed("Restart game", go({ action: "restart_game" })));
    const ev = el("a", "tag", "#" + p.event_id);
    ev.href = AB.eventHref(p.event_id);
    const step = p.paused ? "Paused" : p.step || (p.chosen_stage !== null ? AB.stageName(p.chosen_stage) : dash);
    return [ev, String(p.set), String(p.id), p.a + " · " + p.b, String(p.game_no), el("span", "ld-chip", step), tools];
  }

  async function drawDisputes() {
    const [d, queue, procs] = await Promise.all([load("/admin/api/ladder/disputes"), load("/admin/api/queue"),
      load("/admin/api/ladder/procedures")]);
    const wrap = el("div", "adm-stack");
    const dp = panel("Disputes", d.sets.length);
    if (d.sets.length) {
      const list = el("div", "adm-cases");
      list.append(...d.sets.map(disputeCard));
      dp.append(list);
    } else {
      dp.append(table([], []));
    }
    const rp = panel("Review", queue.length);
    rp.append(table(["Event", "Set", "Game", "Reason", "Verdict", "Players", ""], queue.map(reviewRow)));
    rp.append(table(["Event", "Set", "Ladder set", "Players", "Game", "Step", ""], procs.sets.map(procedureRow)));
    wrap.append(dp, rp);
    return wrap;
  }

  // ---- Live sets: every ladder set not over, with its idle time, its stream and the outcomes --

  const SET_STATE = { pending: "Pending", active: "Active", disputed: "Disputed" };
  const END = { game: "Game", left: "Left", desync: "Desync" };
  const SOURCE = { viewer: "Broadcast", push: "Client", host: "Host" };

  // Seconds as the largest whole unit: 45s, 4m, 2h.
  function ago(secs) {
    if (secs === null || secs === undefined) return dash;
    if (secs < 60) return secs + "s";
    if (secs < 3600) return Math.floor(secs / 60) + "m";
    return Math.floor(secs / 3600) + "h";
  }

  function liveCard(s, channel) {
    const box = el("div", "ld-box adm-case");
    const head = el("div", "adm-case-head");
    const title = el("div", "adm-cell");
    title.append(el("span", "t-label", "Set #" + s.id));
    title.append(el("span", "ld-box-name", s.a.name + " " + s.a.wins + dash + s.b.wins + " " + s.b.name));
    title.append(el("span", "ld-sub adm-mono", s.a.code + " · " + s.b.code + " · Bo" + s.best_of + " · Game " + s.game_no));
    const chips = el("span", "adm-links");
    chips.append(el("span", "ld-chip" + (s.state === "disputed" ? " ld-err adm-err" : s.state === "active" ? " ok" : ""), SET_STATE[s.state] || s.state));
    if (s.held && s.state !== "disputed") chips.append(el("span", "ld-chip", "Held"));
    chips.append(el("span", "ld-chip", "Idle " + ago(s.idle_secs)));
    if (s.live) chips.append(el("span", "ld-chip ok", (s.live.ended ? "Ended" : "Live") + " · " + (SOURCE[s.live.source] || dash)));
    if (s.pinned) chips.append(el("span", "ld-chip ok", "Pinned"));
    else if (s.on_air) chips.append(el("span", "ld-chip ok", "On stream"));
    head.append(title, chips);
    box.append(head);
    box.append(el("span", "ld-sub adm-mono", "Seen · " + s.a.name + " " + ago(s.seen_secs[0]) + " · " + s.b.name + " " + ago(s.seen_secs[1])));
    if (s.games.length) {
      box.append(table(
        ["Game", "State", "End", "Winner", "Uploads"],
        s.games.map((g) => {
          const st = el("span", "adm-links");
          st.append(el("span", "ld-chip" + (g.state === "disputed" ? " ld-err adm-err" : ""), GAME_STATE[g.state] || g.state));
          if (g.held) st.append(el("span", "ld-chip", "Held"));
          const winner = g.winner === "a" ? s.a.name : g.winner === "b" ? s.b.name : dash;
          const up = [g.uploaded_a ? s.a.name : null, g.uploaded_b ? s.b.name : null].filter(Boolean).join(" · ") || dash;
          return [g.game_no === null ? dash : String(g.game_no), st, END[g.end] || dash, winner, up];
        })));
    }
    const acts = el("div", "adm-acts");
    const go = (outcome) => async (b) => {
      if (await act(b, () => api("POST", "/admin/api/ladder/sets/" + s.id + "/resolve", { outcome }))) refresh();
    };
    if (s.state !== "pending") {
      acts.append(armed("Award · " + s.a.name, go("a")), armed("Award · " + s.b.name, go("b")), armed("Void", go("void")));
    }
    if (channel.configured && s.live) {
      if (s.pinned) {
        acts.append(armed("Release", async (b) => { if (await act(b, () => api("POST", "/admin/api/channel/onair/auto", {}))) refresh(); }));
      } else {
        acts.append(armed("Put on stream", async (b) => { if (await act(b, () => api("POST", "/admin/api/ladder/sets/" + s.id + "/onair", {}))) refresh(); }));
      }
    }
    if (s.live) {
      const watch = el("a", "btn btn-sm", "Watch ▸");
      watch.href = s.live.href;
      acts.append(watch);
    }
    const page = el("a", "btn btn-sm", "Set ▸");
    page.href = s.page;
    acts.append(page);
    box.append(acts);
    return box;
  }

  async function drawLive() {
    const d = await load("/admin/api/ladder/live");
    const wrap = el("div", "adm-stack");
    const tools = [];
    if (d.channel.configured) {
      const on = d.channel.on_air;
      tools.push(el("span", "ld-chip" + (on ? " ok" : ""), (d.channel.pinned ? "Pinned" : "Auto") + (on ? " · #" + on.set : "")));
      if (d.channel.pinned) {
        tools.push(armed("Release", async (b) => { if (await act(b, () => api("POST", "/admin/api/channel/onair/auto", {}))) refresh(); }));
      }
    }
    const p = panel("Live sets", d.sets.length, ...tools);
    if (d.sets.length) {
      const list = el("div", "adm-cases");
      list.append(...d.sets.map((s) => liveCard(s, d.channel)));
      p.append(list);
    } else {
      p.append(table([], []));
    }
    wrap.append(p);
    return wrap;
  }

  // ---- Seasons ----------------------------------------------------------------------------

  async function drawSeasons() {
    const d = await load("/admin/api/ladder/seasons");
    const wrap = el("div", "adm-stack");
    const p = panel("Seasons", d.seasons.length);
    if (d.ladder) {
      const name = input("text", "Season " + (d.seasons.length + 1), { maxLength: 40 });
      const row = el("div", "adm-inline adm-form");
      const start = typed("Start", () => name.value, async (b, confirm) => {
        const ok = await act(b, () => api("POST", "/admin/api/ladder/seasons", { name: name.value, confirm }));
        if (ok) refresh();
        return ok;
      });
      name.addEventListener("input", () => start.sync());
      row.append(field("Name", name), start);
      p.append(row);
    }
    p.append(table(["Season", "Start", "End"], d.seasons.map((x) => {
      const n = cell(el("span", "ld-who", x.name));
      if (x.ended_at === null) n.append(el("span", "ld-chip ok", "Live"));
      return [n, when(x.started_at), when(x.ended_at)];
    })));
    wrap.append(p);
    return wrap;
  }

  // ---- Reports ----------------------------------------------------------------------------

  async function drawReports() {
    const d = await load("/admin/api/ladder/reports");
    const wrap = el("div", "adm-stack");
    const p = panel("Reports", d.reports.length);
    p.append(table(["Report", "Set", "Game", "Reporter", "Time", ""], d.reports.map((r) => {
      const set = el("a", "btn btn-sm", "Set #" + r.set_id + " ▸");
      set.href = r.page;
      const close = btn("Close", null, async (e) => {
        if (await act(e.currentTarget, () => api("POST", "/admin/api/ladder/reports/" + r.id + "/close", {}))) refresh();
      });
      const g = cell(el("span", null, r.game_no === null ? "#" + r.game_id : "Game " + r.game_no),
        el("span", "ld-sub", GAME_STATE[r.game_state] || r.game_state));
      return ["#" + r.id, set, g, r.name, when(r.created_at), close];
    })));
    wrap.append(p);
    return wrap;
  }

  // ---- Players ----------------------------------------------------------------------------

  let playerQuery = "";

  function rekeyForm(p, oldKey, label) {
    const fresh = input("text", "", { maxLength: 64, spellcheck: false, placeholder: "0123…" });
    fresh.classList.add("adm-mono");
    const old = input("text", oldKey, { readOnly: true });
    old.classList.add("adm-mono");
    const confirm = input("text", "", { spellcheck: false, autocomplete: "off", placeholder: label });
    const f = form([field("Player", input("text", label, { readOnly: true })), field("Key", old, true), field("New key", fresh, true), field("Confirm", confirm)],
      () => api("POST", "/admin/api/players/" + encodeURIComponent(oldKey) + "/rekey", { new_key: fresh.value.trim(), confirm: confirm.value.trim() }).then(refresh),
      () => f.remove());
    const save = f.querySelector("button[type=submit]");
    const sync = () => { save.disabled = confirm.value.trim().toLowerCase() !== label.toLowerCase(); };
    confirm.addEventListener("input", sync);
    sync();
    placeForm(p, f);
  }

  async function showKeys(p, a) {
    const old = p.querySelector(".adm-keys");
    if (old) old.remove();
    const box = el("div", "adm-sub adm-keys");
    box.append(el("span", "t-label", "Keys · " + a.name));
    try {
      const d = await load("/admin/api/accounts/" + a.account_id + "/keys");
      box.append(table(["Label", "Key", "Added", "Used", "State", ""], d.keys.map((k) => {
        const tools = el("span", "adm-row-acts");
        if (k.revoked_at === null) {
          tools.append(armed("Remove", async (b) => {
            if (await act(b, () => api("DELETE", "/admin/api/accounts/" + a.account_id + "/keys/" + k.id))) showKeys(p, a);
          }));
        }
        const st = k.revoked_at === null ? el("span", "ld-chip ok", "Live") : el("span", "ld-chip", "Revoked");
        return [k.label || dash, el("span", "adm-mono", k.public_key.slice(0, 12) + "…"), when(k.created_at), when(k.last_used_at), st, tools];
      })));
    } catch (e) {
      box.append(errChip(e));
    }
    p.append(box);
  }

  async function drawPlayers() {
    const d = await load("/admin/api/players?q=" + encodeURIComponent(playerQuery));
    const wrap = el("div", "adm-stack");
    const p = panel("Players", d.accounts.length);
    const search = el("form", "adm-inline adm-form");
    const q = input("search", playerQuery, { maxLength: 64 });
    const go = el("button", "btn btn-sm", "Search");
    go.type = "submit";
    search.append(field("Search", q), go);
    search.addEventListener("submit", (ev) => { ev.preventDefault(); playerQuery = q.value.trim(); refresh(); });
    p.append(search);
    p.append(table(["Name", "Tag", "Code", "Keys", "Seen", ""], d.accounts.map((a) => {
      const n = cell(el("span", "ld-who", a.name), el("span", "ld-sub", "#" + a.account_id));
      if (a.disabled) n.append(el("span", "ld-chip ld-err adm-err", "Disabled"));
      const tools = el("span", "adm-row-acts");
      tools.append(btn("Keys", null, () => showKeys(p, a)));
      if (a.key) tools.append(btn("Rekey", null, () => rekeyForm(p, a.key, a.tag || a.name)));
      const toggle = async (b) => {
        if (await act(b, () => api("POST", "/admin/api/accounts/" + a.account_id + "/disable", { disabled: !a.disabled }))) refresh();
      };
      tools.append(a.disabled ? btn("Enable", null, (e) => toggle(e.currentTarget)) : armed("Disable", toggle));
      return [n, a.tag || dash, a.code || dash, String(a.keys), when(a.last_seen_at), tools];
    })));
    wrap.append(p);
    if (d.players.length) {
      const cp = panel("Client", d.players.length);
      cp.append(table(["Tag", "Key", ""], d.players.map((x) => {
        const tools = el("span", "adm-row-acts");
        tools.append(btn("Rekey", null, () => rekeyForm(cp, x.key, x.tag)));
        return [el("span", "ld-who", x.tag), el("span", "adm-mono", x.key.slice(0, 12) + "…"), tools];
      })));
      wrap.append(cp);
    }
    return wrap;
  }

  // ---- Ruleset: what new events are played under --------------------------------------------

  // Toggle buttons over a list of ids: the pressed ones are the value.
  function picks(options, chosen) {
    const box = el("div", "adm-pick");
    const on = new Set(chosen);
    for (const [id, label] of options) {
      const b = btn(label, null, () => b.setAttribute("aria-pressed", String(b.getAttribute("aria-pressed") !== "true")));
      b.dataset.id = String(id);
      b.setAttribute("aria-pressed", String(on.has(id)));
      box.append(b);
    }
    box.value = () => [...box.querySelectorAll("button[aria-pressed=true]")].map((b) => Number(b.dataset.id));
    return box;
  }

  const LEGAL_FIRST = [31, 32, 3, 8, 2, 28];

  async function drawRuleset() {
    const d = await load("/admin/api/ruleset");
    const r = d.ruleset;
    const wrap = el("div", "adm-stack");
    const p = panel("Ruleset", null, el("span", "ld-chip" + (d.custom ? " ok" : ""), d.custom ? "Custom" : "Default"));
    if (d.updated_at) p.querySelector(".adm-tools").append(el("span", "ld-sub", when(d.updated_at)));

    const stocks = input("number", r.stocks, { min: 1, max: 99, step: 1 });
    const timer = input("number", r.timer_secs, { min: 0, max: 5999, step: 1 });
    const bestOf = select(BEST_OF.filter(([v]) => v !== ""), r.best_of);
    const finals = select(BEST_OF.filter(([v]) => v !== ""), r.best_of_finals);
    const bans = input("number", r.stage_bans === undefined || r.stage_bans === null ? "" : r.stage_bans, { min: 0, max: 9, step: 1, placeholder: dash });
    const anyClient = input("checkbox", null, { checked: !!r.any_client });
    anyClient.className = "switch";
    anyClient.setAttribute("role", "switch");
    const stageIds = [...LEGAL_FIRST, ...Object.keys(AB.STAGES).map(Number).filter((i) => !LEGAL_FIRST.includes(i)).sort((a, b) => a - b)];
    const stages = picks(stageIds.map((i) => [i, AB.stageName(i)]), r.legal_stages);
    const starters = picks(stageIds.map((i) => [i, AB.stageName(i)]), r.starter_stages || []);
    const chars = picks(AB.CHARS.map((n, i) => [i, n]), r.banned_characters);
    const gecko = el("textarea", "field adm-mono");
    gecko.rows = 3;
    gecko.spellcheck = false;
    gecko.value = (r.allowed_gecko || []).join(String.fromCharCode(10)); // one per line

    const f = form([
      field("Stocks", stocks), field("Timer · s", timer), field("Best of", bestOf), field("Finals", finals),
      field("Bans", bans), field("Any client", anyClient),
      field("Stages", stages, true), field("Starters", starters, true), field("Banned", chars, true), field("Gecko", gecko, true),
    ], () => {
      const body = {
        stocks: Number(stocks.value), timer_secs: Number(timer.value),
        best_of: Number(bestOf.value), best_of_finals: Number(finals.value),
        legal_stages: stages.value(), banned_characters: chars.value(),
        allowed_gecko: gecko.value.split(/\s+/).filter(Boolean), any_client: anyClient.checked,
        starter_stages: starters.value(),
      };
      if (bans.value !== "") body.stage_bans = Number(bans.value);
      return api("POST", "/admin/api/ruleset", body).then(refresh);
    }, () => {});
    // The form stays: Close is Reset to the config's ruleset.
    const bar = f.querySelector(".adm-acts");
    bar.lastChild.remove();
    if (d.custom) {
      bar.append(armed("Reset", async (b) => {
        if (await act(b, () => api("DELETE", "/admin/api/ruleset"))) refresh();
      }));
    }
    p.append(f);
    wrap.append(p);
    return wrap;
  }

  // ---- Test data: clearly marked fake rows for a staging site ------------------------------

  async function drawTestData() {
    const d = await load("/admin/api/test-data");
    const wrap = el("div", "adm-stack");
    const p = panel("Test data", null, el("span", "ld-chip" + (d.present ? " ok" : ""), d.present ? "Seeded" : "None"));
    const acts = el("div", "adm-acts");
    if (!d.present) {
      if (d.allowed) {
        acts.append(typed("Seed", () => "seed", async (b, confirm) => {
          const ok = await act(b, () => api("POST", "/admin/api/test-data/seed", { confirm }));
          if (ok) refresh();
          return ok;
        }));
      }
    } else {
      acts.append(typed("Remove", () => "remove", async (b, confirm) => {
        const ok = await act(b, () => api("POST", "/admin/api/test-data/remove", { confirm }));
        if (ok) refresh();
        return ok;
      }));
    }
    p.append(acts);
    wrap.append(p);
    return wrap;
  }

  // ---- Highlights: every clip, featured ones ranked; feature, rank, hide ----------------

  let highlightsBefore = null;

  async function drawHighlights() {
    const d = await load("/admin/api/highlights" + (highlightsBefore ? "?before=" + highlightsBefore : ""));
    const wrap = el("div", "adm-stack");
    const post = (c, what, data) => api("POST", "/admin/api/highlights/" + c.id + "/" + what, data === undefined ? {} : data);
    const p = panel("Highlights", d.clips.length);
    p.append(table(["Clip", "Players", "State", "Blocked", "Featured", ""], d.clips.map((c) => {
      const v = el("video", "adm-clip");
      v.muted = true;
      v.preload = "metadata";
      if (c.poster) v.poster = c.poster;
      if (c.state === "ready" && !c.hidden_at) v.src = c.media;
      v.addEventListener("pointerenter", () => { if (v.src) v.play().catch(() => {}); });
      v.addEventListener("pointerleave", () => v.pause());
      const link = el("a", "btn btn-sm", "#" + c.id + " ▸");
      link.href = "/highlights/" + encodeURIComponent(c.share_id);
      const state = cell(el("span", "ld-chip" + (c.state === "ready" ? " ok" : ""), c.state || dash));
      if (c.hidden_at) state.append(el("span", "ld-chip ld-err", "Hidden"));
      const blocked = cell(...(c.blocked.length ? c.blocked.map((u) => el("span", "ld-chip", u)) : [dash]));
      const featured = c.feature_rank ? "#" + c.feature_rank : dash;
      const acts = el("span", "adm-inline");
      const go = (what, data) => async (e) => { if (await act(e.currentTarget, () => post(c, what, data))) refresh(); };
      if (c.featured_at) {
        acts.append(btn("Up", null, go("rank", { rank: c.feature_rank - 1 })), btn("Down", null, go("rank", { rank: c.feature_rank + 1 })),
          btn("Unfeature", null, go("unfeature")));
      } else {
        acts.append(btn("Feature", null, go("feature")));
      }
      if (c.hidden_at) acts.append(btn("Unhide", null, go("unhide")));
      else acts.append(armed("Hide", async (b) => { if (await act(b, () => post(c, "hide"))) refresh(); }));
      return [cell(v, link), c.players.map((x) => x.name).join(" · "), state, blocked, featured, acts];
    })));
    const pager = el("div", "adm-acts");
    if (highlightsBefore) pager.append(btn("Newest", null, () => { highlightsBefore = null; refresh(); }));
    if (d.next) pager.append(btn("Older", null, () => { highlightsBefore = d.next; refresh(); }));
    if (pager.children.length) p.append(pager);
    wrap.append(p);
    return wrap;
  }

  // ---- tabs -------------------------------------------------------------------------------

  const TABS = [
    ["events", "Events", drawEvents],
    ["disputes", "Disputes", drawDisputes],
    ["live", "Live sets", drawLive],
    ["seasons", "Seasons", drawSeasons],
    ["reports", "Reports", drawReports],
    ["players", "Players", drawPlayers],
    ["highlights", "Highlights", drawHighlights],
    ["ruleset", "Ruleset", drawRuleset],
    ["test", "Test data", drawTestData],
  ];
  let current = null;

  async function show(name, focus) {
    const tab = TABS.find((t) => t[0] === name) || TABS[0];
    current = tab[0];
    for (const b of $("adm-tabs").children) b.setAttribute("aria-pressed", String(b.dataset.tab === current));
    $("adm-name").textContent = tab[1];
    if (location.hash.slice(1) !== current) history.replaceState(null, "", "#" + current);
    main.setAttribute("aria-busy", "true");
    try {
      const drawn = await tab[2]();
      if (current !== tab[0]) return;
      body.replaceChildren(drawn);
      setNotice("status", "");
    } catch (e) {
      if (current !== tab[0]) return;
      body.replaceChildren();
      setNotice("status", errorLabel(e));
    }
    done();
    if (focus) $("adm-tabs").querySelector("[aria-pressed=true]").focus();
  }

  function refresh() {
    return show(current);
  }

  for (const [name, label] of TABS) {
    const b = el("button", null, label);
    b.type = "button";
    b.dataset.tab = name;
    b.addEventListener("click", () => show(name));
    $("adm-tabs").append(b);
  }
  // Live sets redraws every 5 s while it is shown and the tab is visible; never under an armed
  // button (a click's Confirm would be lost) or a form.
  let polling = false;
  setInterval(async () => {
    if (polling || current !== "live" || document.hidden || body.querySelector(".armed, .adm-pop")) return;
    polling = true;
    try {
      const drawn = await drawLive();
      if (current === "live" && !body.querySelector(".armed, .adm-pop")) body.replaceChildren(drawn);
    } catch (_) { /* the next tick tries again */ }
    polling = false;
  }, 5000);
  window.addEventListener("hashchange", () => { if (location.hash.slice(1) !== current) show(location.hash.slice(1)); });
  show(location.hash.slice(1));
})();
