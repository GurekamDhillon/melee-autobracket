// The brackets: /schedule. Every event in one table (live first, then open by start, then done,
// newest first), filtered by status; the next bracket and the client's two commands beside it.
// Loads once.
(function () {
  const { el, getJson, setNotice, knownTime, statusTag, nextUp, stat, errorLabel, shortWhen, fmtWhen, eventHref } = AB;
  const $ = (id) => document.getElementById(id);
  const dash = "–";

  // The filters: a label, and the event states each one shows.
  const FILTERS = [
    { key: "all", label: "All", states: ["running", "signup", "complete"] },
    { key: "live", label: "Live", states: ["running"] },
    { key: "open", label: "Open", states: ["signup"] },
    { key: "done", label: "Done", states: ["complete"] },
  ];
  const ORDER = { running: 0, signup: 1, complete: 2 };

  let events = [];
  let filter = "all";

  const startOf = (e) => (knownTime(e.starts_at) ? e.starts_at : null);

  // Live and open by start (unannounced last), then done, newest first.
  function byRun(a, b) {
    const o = (ORDER[a.state] ?? 3) - (ORDER[b.state] ?? 3);
    if (o) return o;
    const ta = startOf(a), tb = startOf(b);
    if (a.state === "complete") return (tb || 0) - (ta || 0) || b.id - a.id;
    return (ta ?? Infinity) - (tb ?? Infinity) || a.id - b.id;
  }

  function link(text, href, cls) {
    const a = el("a", cls || null, text);
    a.href = href;
    return a;
  }

  function row(ev) {
    const tr = el("tr", ev.state === "running" ? "ld-live-row" : null);
    const t = startOf(ev);
    tr.append(el("td", "n q", t ? new Date(t * 1000).toLocaleDateString(undefined, { month: "short", day: "numeric" }) : dash));
    const name = el("td", "ld-who");
    name.append(link(ev.name, eventHref(ev.id)));
    const st = el("td");
    st.append(statusTag(ev.state));
    const start = el("td", "n q wide");
    if (t) {
      const time = el("time", null, new Date(t * 1000).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" }));
      time.dateTime = fmtWhen(t).iso;
      time.title = fmtWhen(t).abs;
      start.append(time, el("span", "ld-sub", fmtWhen(t).rel));
    } else {
      start.textContent = dash;
    }
    const go = el("td", "r");
    go.append(link(ev.state === "complete" ? "Results ▸" : "Bracket ▸", eventHref(ev.id), "ld-go"));
    tr.append(name, st, el("td", "n r", String(ev.entrants || 0)), start, go);
    return tr;
  }

  function render() {
    const shown = FILTERS.find((f) => f.key === filter).states;
    const list = events.filter((e) => shown.includes(e.state)).sort(byRun);
    const rows = list.map(row);
    if (!rows.length) {
      const tr = el("tr");
      tr.append(el("td", "n q", dash), el("td", "q", dash));
      rows.push(tr);
    }
    $("rows").replaceChildren(...rows);
  }

  function buildFilter() {
    const group = $("filter");
    for (const f of FILTERS) {
      const b = el("button", null, f.label);
      b.type = "button";
      b.setAttribute("aria-pressed", String(f.key === filter));
      b.addEventListener("click", () => {
        filter = f.key;
        for (const other of group.children) other.setAttribute("aria-pressed", String(other === b));
        render();
      });
      group.append(b);
    }
  }

  function nextBox(next) {
    const b = el("div", "ld-box");
    b.append(el("div", "t-label", "Next"));
    if (!next) {
      b.append(el("div", "ld-num ld-n52", dash));
      return b;
    }
    const name = el("div", "ld-box-name");
    name.append(link(next.name, eventHref(next.id)));
    b.append(name, el("div", "ld-num ld-n52", startOf(next) ? shortWhen(next.starts_at) : dash));
    const facts = el("dl", "ld-facts");
    facts.append(stat("Entrants", String(next.entrants || 0)), stat("In", startOf(next) ? fmtWhen(next.starts_at).rel : dash));
    b.append(facts);
    const go = el("div", "ld-actions");
    go.append(link("Bracket ▸", eventHref(next.id), "btn btn-accent"));
    b.append(go);
    return b;
  }

  // The client's two commands for the next open bracket: labels and code, nothing else.
  function clientBox(next) {
    const b = el("div", "ld-box");
    b.append(el("div", "t-label", "Client"));
    const register = el("code", "ld-cmd", "autobracket-client register --server " + location.origin + " --tag YOURTAG");
    const signup = el("code", "ld-cmd", "autobracket-client signup " + next.id);
    b.append(el("div", "t-label ld-cmd-label", "Register"), register, el("div", "t-label ld-cmd-label", "Sign up"), signup);
    return b;
  }

  function historyBox(done) {
    const b = el("div", "ld-box");
    const head = el("div", "ld-panel-head");
    head.append(el("span", "t-label", "History"), link("All ▸", "/history", "ld-go"));
    b.append(head, el("div", "ld-num ld-n52", String(done)));
    return b;
  }

  getJson("/v1/events").then(
    (list) => {
      events = Array.isArray(list) ? list : [];
      const count = (s) => events.filter((e) => e.state === s).length;
      $("ld-stats").append(stat("Live", String(count("running")), count("running") ? "ld-acc" : null),
        stat("Open", String(count("signup"))), stat("Done", String(count("complete"))));
      buildFilter();
      render();
      const next = nextUp(events);
      const side = [nextBox(next)];
      if (next) side.push(clientBox(next));
      side.push(historyBox(count("complete")));
      $("ld-side").replaceChildren(...side);
      $("main").removeAttribute("aria-busy");
    },
    (err) => setNotice("status", errorLabel(err)),
  );
})();
