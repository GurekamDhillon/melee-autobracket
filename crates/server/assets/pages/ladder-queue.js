// The ladder queue: /ladder/queue. Link a connect code, join or leave, see the match.
(function () {
  const { el, getJson, setNotice, fmtWhen } = AB;
  const $ = (id) => document.getElementById(id);
  const dash = "–";
  const STATE = { idle: "Idle", queued: "Searching", matched: "Matched", cooldown: "Cooldown" };

  async function send(method, path, body) {
    const res = await fetch(path, {
      method,
      headers: { "content-type": "application/json", "x-ab-csrf": "1", accept: "application/json" },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
    if (!res.ok) {
      let msg = res.status + "";
      try { msg = (await res.json()).error || msg; } catch (_) { /* not JSON */ }
      throw new Error(msg);
    }
    return res.status === 204 ? null : res.json();
  }

  function stat(label, value, cls) {
    const box = el("div");
    box.append(el("dt", "t-label", label), el("dd", "ld-num" + (cls ? " " + cls : ""), value));
    return box;
  }

  function facts(pairs) {
    const dl = $("queue-facts");
    dl.textContent = "";
    for (const [k, v, cls] of pairs) dl.append(stat(k, v, cls));
    dl.hidden = !pairs.length;
  }

  function render(me) {
    $("spectator-id").textContent = me.spectator_id || dash;
    $("code-state").textContent = me.code || dash;
    const proof = $("code-proof");
    proof.hidden = !me.code;
    proof.textContent = me.verified ? "Verified" : "Unverified";
    const s = me.queue;
    $("join").hidden = !me.member || s.state !== "idle";
    $("leave").hidden = s.state !== "queued";
    const setLink = $("set-link");
    setLink.hidden = s.state !== "matched";
    if (s.state === "matched") setLink.href = "/ladder/sets/" + encodeURIComponent(s.set_id);
    const label = me.member ? STATE[s.state] || s.state : "Members only";
    $("queue-state").textContent = label;
    $("queue-state").classList.toggle("ld-acc", s.state === "matched");
    const stats = $("ld-stats");
    stats.textContent = "";
    if (s.state === "queued") {
      stats.append(stat("Window", "±" + Math.round(s.window)));
      facts([]);
    } else if (s.state === "matched") {
      stats.append(stat("Set", "#" + s.set_id), stat("Score", s.wins[0] + dash + s.wins[1], "ld-acc"));
      facts([["Opponent", s.opponent], ["Code", s.opponent_code], ["Best of", String(s.best_of)]]);
    } else if (s.state === "cooldown") facts([["Until", fmtWhen(s.until).rel]]);
    else facts([]);
  }

  async function refresh() {
    try { render(await getJson("/ladder/api/me")); setNotice("status", ""); }
    catch (e) {
      if (e.status === 401) {
        $("queue-state").textContent = "Signed out";
        $("join").hidden = true;
        $("leave").hidden = true;
      } else setNotice("status", "Error " + (e.status || e.message));
    }
  }

  $("save-code").addEventListener("click", () =>
    send("POST", "/ladder/api/link", { code: $("code").value }).then(refresh).catch((e) => setNotice("status", e.message)));
  $("join").addEventListener("click", () =>
    send("POST", "/ladder/api/queue").then(refresh).catch((e) => setNotice("status", e.message)));
  $("leave").addEventListener("click", () =>
    send("DELETE", "/ladder/api/queue").then(refresh).catch((e) => setNotice("status", e.message)));
  refresh();
  setInterval(refresh, 3000);
})();
