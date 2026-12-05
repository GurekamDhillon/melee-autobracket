// The ladder queue: /ladder/queue. Link a connect code, join or leave, see the match.
(function () {
  const { getJson, setNotice } = AB;
  const $ = (id) => document.getElementById(id);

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

  function render(me) {
    $("spectator-id").textContent = me.spectator_id || "(not set yet)";
    if (!me.code) $("code-state").textContent = "No code linked.";
    else if (me.verified) $("code-state").textContent = me.code + " (proven by your broadcast)";
    else $("code-state").textContent = me.code + " (proven by your first broadcast to the ladder)";
    const s = me.queue;
    $("join").hidden = s.state !== "idle";
    $("leave").hidden = s.state !== "queued";
    if (!me.member) $("queue-state").textContent = "The ladder is for members of its Discord server.";
    else if (s.state === "idle") $("queue-state").textContent = "Not queued.";
    else if (s.state === "queued") $("queue-state").textContent = "Searching (rating window ±" + Math.round(s.window) + ")…";
    else if (s.state === "matched") $("queue-state").textContent =
      "Matched with " + s.opponent + ": Slippi Direct to " + s.opponent_code + ", best of " + s.best_of +
      ". Score " + s.wins[0] + "–" + s.wins[1] + ".";
    else if (s.state === "cooldown") $("queue-state").textContent = "You missed a set; you can queue again later.";
  }

  async function refresh() {
    try { render(await getJson("/ladder/api/me")); setNotice("status", ""); }
    catch (e) { setNotice("status", e.status === 401 ? "Sign in with Discord to play." : "Could not load (" + e.message + ")."); }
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
