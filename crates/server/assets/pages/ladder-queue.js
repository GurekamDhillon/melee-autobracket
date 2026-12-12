// The ladder queue: /ladder/queue. Link a connect code, join or leave, see the match.
(function () {
  const { el, getJson, setNotice, fmtWhen, art, artCredit, stageName } = AB;
  const $ = (id) => document.getElementById(id);
  const dash = "–";
  const STATE = { idle: "Idle", queued: "Searching", waiting: "Waiting", matched: "Matched", cooldown: "Cooldown" };

  async function send(method, path, body) {
    const res = await fetch(path, {
      method,
      headers: { "content-type": "application/json", "x-ab-csrf": "1", accept: "application/json" },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
    if (!res.ok) {
      const err = new Error(String(res.status));
      err.status = res.status;
      try { Object.assign(err, { body: await res.json() }); } catch (_) { /* not JSON */ }
      throw err;
    }
    return res.status === 204 ? null : res.json();
  }

  // A refused request as a label (from the server's stable `code`, never its message).
  function refusal(e) {
    const b = e.body || {};
    if (b.code === "bad_code") return "Code invalid";
    if (b.code === "code_in_use") return "Code taken";
    if (b.code === "no_code") return "No code";
    if (b.code === "not_member") return "Members only";
    if (b.code === "in_set") return "In set #" + b.set_id;
    if (b.code === "cooldown") {
      const t = new Date(b.until * 1000).toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });
      return "Locked · until " + t;
    }
    return "Error " + (e.status || "–");
  }

  // The code box: usable only signed in; signed out it is disabled and offers Sign in.
  function codeBox(signedIn) {
    $("code").disabled = !signedIn;
    $("save-code").disabled = !signedIn;
    $("save-code").hidden = !signedIn;
    $("sign-in").hidden = signedIn;
  }

  // A refused save, inline under the box: a label, never a sentence.
  function codeError(label) {
    const box = $("code-error");
    box.textContent = label || "";
    box.hidden = !label;
    $("code").setAttribute("aria-invalid", label ? "true" : "false");
  }

  function saveRefusal(e) {
    if (e.status === 401) {
      codeBox(false);
      return "Not saved";
    }
    return "Not saved · " + refusal(e);
  }

  function stat(label, value, cls) {
    const box = el("div");
    box.append(el("dt", "t-label", label), el("dd", "ld-num" + (cls ? " " + cls : ""), value));
    return box;
  }

  function facts(pairs, opponentMain) {
    const dl = $("queue-facts");
    dl.textContent = "";
    for (const [k, v, cls] of pairs) dl.append(stat(k, v, cls));
    dl.hidden = !pairs.length;
    // The opponent's stock icon beside their name, and the art's credit, with a pack only.
    const old = $("queue-credit");
    if (old) old.remove();
    const icon = pairs.length && art(opponentMain, "stock");
    if (icon) {
      dl.querySelector("dd").prepend(icon);
      const credit = artCredit();
      credit.id = "queue-credit";
      dl.after(credit);
    }
  }

  function render(me) {
    codeBox(true);
    $("spectator-id").textContent = me.spectator_id || dash;
    $("code-state").textContent = me.code || dash;
    const proof = $("code-proof");
    proof.hidden = !me.code;
    proof.textContent = me.verified ? "Verified" : "Unverified";
    proof.classList.toggle("ok", !!me.verified);
    const s = me.queue;
    $("join").hidden = !me.member || s.state !== "idle";
    $("leave").hidden = s.state !== "queued" && s.state !== "waiting";
    const setLink = $("set-link");
    setLink.hidden = s.state !== "matched";
    // The ladder's stage pick is made on the set page: the button says so when it is mine.
    const myPick = s.state === "matched" && s.picker === "me";
    setLink.textContent = myPick ? "Pick stage ▸" : "Set ▸";
    setLink.classList.toggle("btn-accent", myPick);
    if (s.state === "matched") setLink.href = "/ladder/sets/" + encodeURIComponent(s.set_id);
    // Queued from this page but not broadcasting yet: not paired until the broadcast is seen.
    const bcast = s.state === "queued" && !!s.broadcast_wait;
    $("bcast-wait").hidden = !bcast;
    $("bcast-spec").textContent = me.spectator_id || dash;
    const label = me.member ? (bcast ? STATE.waiting : STATE[s.state] || s.state) : "Members only";
    $("queue-state").textContent = label;
    $("queue-state").classList.toggle("ld-acc", s.state === "matched");
    const stats = $("ld-stats");
    stats.textContent = "";
    if (s.state === "queued") {
      stats.append(stat("Window", "±" + Math.round(s.window)));
      facts([]);
    } else if (s.state === "matched") {
      stats.append(stat("Set", "#" + s.set_id), stat("Score", s.wins[0] + dash + s.wins[1], "ld-acc"));
      const pairs = [["Opponent", s.opponent], ["Code", s.opponent_code], ["Best of", String(s.best_of)]];
      // A ladder set's stage: the chosen one, or who is picking it.
      if (s.stage_rule) {
        const stage = s.chosen_stage !== null && s.chosen_stage !== undefined ? stageName(s.chosen_stage)
          : s.picker === "me" ? "Your pick" : s.picker === "opponent" ? s.opponent : dash;
        pairs.push(["Stage", stage]);
      }
      facts(pairs, s.opponent_main);
    } else if (s.state === "cooldown") facts([["Until", fmtWhen(s.until).rel]]);
    else facts([]);
  }

  function signedOut() {
    codeBox(false);
    setNotice("status", "");
    $("queue-state").textContent = "Signed out";
    $("join").hidden = true;
    $("leave").hidden = true;
    $("bcast-wait").hidden = true;
  }

  // Signed out, /me answers `{"account_id": null}` (older servers: 401).
  async function refresh() {
    try {
      let m = await getJson("/ladder/api/me");
      if (m.account_id !== null) {
        // This page open is presence for a pending pairing (a POST, so another site cannot fake it).
        const q = await send("POST", "/ladder/api/presence").catch(() => null);
        if (q) m = Object.assign({}, m, { queue: q });
      }
      if (m.account_id === null) signedOut();
      else { render(m); setNotice("status", ""); }
      $("main").removeAttribute("aria-busy");
    } catch (e) {
      if (e.status === 401) { signedOut(); $("main").removeAttribute("aria-busy"); }
      else setNotice("status", "Error " + (e.status || "–"));
    }
  }

  $("save-code").addEventListener("click", () => {
    codeError("");
    send("POST", "/ladder/api/link", { code: $("code").value })
      .then(refresh)
      .catch((e) => codeError(saveRefusal(e)));
  });
  $("join").addEventListener("click", () =>
    send("POST", "/ladder/api/queue").then(refresh).catch((e) => setNotice("status", refusal(e))));
  $("leave").addEventListener("click", () =>
    send("DELETE", "/ladder/api/queue").then(refresh).catch((e) => setNotice("status", refusal(e))));
  refresh();
  setInterval(refresh, 3000);
})();
