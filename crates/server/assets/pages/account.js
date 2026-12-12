// Account settings: /account/ (signed in only; the top bar's Settings). The header is the
// signed-in identity from /ladder/api/me (the Discord picture or the name's first letter, the
// name, the linked code) and the season line from the ladder player; the panel holds the
// settings of /account/api/settings, each saved the moment it changes.
(function () {
  const { el, getJson, art } = AB;
  const $ = (id) => document.getElementById(id);
  const dash = "–";
  const main = $("main");
  // One switch per setting, each with its key in /account/api/settings (`data-key`) and its own
  // saved/error mark (`aria-describedby`).
  const switches = Array.from(document.querySelectorAll(".ac-switch[data-key]"));
  const stateOf = (sw) => $(sw.getAttribute("aria-describedby"));
  const SVG = "http://www.w3.org/2000/svg";

  // A check mark drawn in place of a word: the change is stored.
  function tick() {
    const s = document.createElementNS(SVG, "svg");
    s.setAttribute("viewBox", "0 0 16 16");
    s.setAttribute("aria-hidden", "true");
    s.setAttribute("class", "ac-tick");
    const p = document.createElementNS(SVG, "path");
    p.setAttribute("d", "M3 8.5 6.5 12 13 4.5");
    s.append(p);
    return s;
  }

  function done() {
    main.removeAttribute("aria-busy");
    if (!main.dataset.state) main.dataset.state = "ready";
  }

  function stat(label, value) {
    const box = el("div");
    box.append(el("dt", "t-label", label), el("dd", "ld-num", value));
    return box;
  }

  function avatar(me, name) {
    const av = $("ac-av");
    const letter = name ? Array.from(name)[0].toUpperCase() : "";
    av.textContent = letter;
    if (typeof me.avatar === "string" && me.avatar.startsWith("https://cdn.discordapp.com/")) {
      const img = new Image(96, 96);
      img.alt = "";
      img.referrerPolicy = "no-referrer";
      img.decoding = "async";
      img.addEventListener("load", () => { av.textContent = ""; av.append(img); }, { once: true });
      img.src = me.avatar.replace(/([?&])size=\d+/, "$1size=256");
    }
  }

  function signedOut() {
    main.dataset.state = "out";
    $("ac-stage").hidden = true;
    $("ac-out").hidden = false;
    $("ac-name").textContent = "Account";
    done();
  }

  function failed(e) {
    main.dataset.state = "error";
    $("ac-name").textContent = dash;
    if (switches.length) stateOf(switches[0]).replaceChildren(el("span", "ld-chip ld-err", "Error " + (e && e.status ? e.status : dash)));
    done();
  }

  function identity(me) {
    const name = typeof me.name === "string" ? me.name.trim() : "";
    $("ac-name").textContent = name || dash;
    if (name) document.getElementById("title").textContent = name;
    avatar(me, name);
    $("ac-profile").href = "/ladder/players/" + encodeURIComponent(me.account_id);
    const chips = $("ac-chips");
    chips.replaceChildren();
    if (me.code) {
      chips.append(el("span", "ld-chip ac-code", me.code));
      chips.append(el("span", me.verified ? "ld-chip ac-ok" : "ld-chip", me.verified ? "Verified" : "Unverified"));
    }
    if (me.member === false) chips.append(el("span", "ld-chip", "Members only"));
    // The season line: only an account with a ladder player has one.
    getJson("/ladder/api/players/" + encodeURIComponent(me.account_id)).then((p) => {
      const icon = art(p.main, "stock", "ab-stock-big");
      if (icon) $("ac-name").prepend(icon);
      const stats = $("ac-stats");
      stats.replaceChildren(
        stat("Rank", p.rank ? "#" + p.rank : dash),
        stat("W–L", p.wins + dash + p.losses),
        stat("Rating", String(Math.round(p.rating))));
      stats.hidden = false;
    }).catch(() => {});
  }

  function setSwitch(sw, on) {
    sw.setAttribute("aria-checked", on ? "true" : "false");
  }

  async function toggle(sw) {
    if (sw.dataset.saving || sw.disabled) return;
    const state = stateOf(sw);
    const want = sw.getAttribute("aria-checked") !== "true";
    sw.dataset.saving = "1";
    setSwitch(sw, want);
    sw.setAttribute("aria-busy", "true");
    state.replaceChildren();
    const mine = (sw.shown = (sw.shown || 0) + 1);
    try {
      const res = await fetch("/account/api/settings", {
        method: "POST",
        headers: { "content-type": "application/json", "x-ab-csrf": "1", accept: "application/json" },
        body: JSON.stringify({ [sw.dataset.key]: want }),
      });
      if (res.status === 401) return signedOut();
      if (!res.ok) {
        const err = new Error(String(res.status));
        err.status = res.status;
        throw err;
      }
      state.replaceChildren(tick());
      state.dataset.kind = "ok";
      setTimeout(() => { if (mine === sw.shown) { state.replaceChildren(); delete state.dataset.kind; } }, 2400);
    } catch (e) {
      setSwitch(sw, !want);
      state.dataset.kind = "err";
      state.replaceChildren(el("span", "ld-chip ld-err", "Error " + (e.status || dash)));
    } finally {
      delete sw.dataset.saving;
      sw.removeAttribute("aria-busy");
    }
  }
  for (const sw of switches) sw.addEventListener("click", () => toggle(sw));

  const settings = getJson("/account/api/settings");
  const me = getJson("/ladder/api/me").catch(() => null);
  Promise.all([settings, me]).then(([s, m]) => {
    if (m && typeof m.account_id === "number") identity(m);
    else $("ac-name").textContent = dash;
    for (const sw of switches) {
      setSwitch(sw, !!s[sw.dataset.key]);
      sw.disabled = false;
    }
    done();
  }).catch((e) => (e && e.status === 401 ? signedOut() : failed(e)));
})();
