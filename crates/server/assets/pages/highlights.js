// The Highlights page (/highlights): the clips of the ladder, newest first, from /v1/highlights,
// with a player and a character filter (both kept in the address: ?player=&char=). Each clip is
// a muted preview that plays while the pointer or the focus is on it, and links to its page when
// it has one (both players allow Share links: `shareable`).
(function () {
  const { el, getJson, setNotice, charName, stageName } = AB;
  const $ = (id) => document.getElementById(id);
  const grid = $("hl-grid"), more = $("hl-more"), player = $("hl-player"), char = $("hl-char");
  const params = new URLSearchParams(location.search);
  const known = new Map();
  let next = null;

  function names(c) {
    return c.players.map((p) => p.name).join(" · ");
  }

  function card(c) {
    const a = el(c.shareable ? "a" : "div", "hl-card");
    if (c.shareable) a.href = "/highlights/" + encodeURIComponent(c.share_id);
    else a.tabIndex = 0;
    const v = el("video", "hl-video");
    v.muted = true;
    v.loop = true;
    v.playsInline = true;
    v.preload = "metadata";
    if (c.poster) v.poster = c.poster;
    v.src = c.media;
    v.setAttribute("aria-hidden", "true");
    const play = () => { v.play().catch(() => {}); };
    const stop = () => { v.pause(); };
    a.addEventListener("pointerenter", play);
    a.addEventListener("pointerleave", stop);
    a.addEventListener("focus", play);
    a.addEventListener("blur", stop);
    const meta = el("div", "hl-meta");
    meta.append(el("span", "hl-names", names(c)),
      el("span", "t-label", c.players.map((p) => charName(p.char)).join(" · ") + " · " + stageName(c.stage)));
    a.append(v, meta);
    return a;
  }

  function addOption(select, value, label) {
    if ([...select.options].some((o) => o.value === String(value))) return;
    const o = el("option", null, label);
    o.value = String(value);
    select.append(o);
  }

  function query(before) {
    const q = new URLSearchParams();
    if (player.value) q.set("player", player.value);
    if (char.value) q.set("char", char.value);
    if (before) q.set("before", String(before));
    const s = q.toString();
    return "/v1/highlights" + (s ? "?" + s : "");
  }

  async function load(before) {
    more.disabled = true;
    try {
      const page = await getJson(query(before));
      for (const c of page.clips) {
        grid.append(card(c));
        for (const p of c.players) {
          if (!known.has(p.id)) { known.set(p.id, p.name); addOption(player, p.id, p.name); }
        }
      }
      next = page.next;
      more.hidden = next === null;
      if (!grid.children.length) grid.append(el("p", "t-2 hl-none", "–"));
    } catch (e) {
      setNotice("status", "Error " + (e.status || "–"));
    } finally {
      more.disabled = false;
      $("main").removeAttribute("aria-busy");
    }
  }

  function restart() {
    const q = new URLSearchParams();
    if (player.value) q.set("player", player.value);
    if (char.value) q.set("char", char.value);
    history.replaceState(null, "", location.pathname + (q.toString() ? "?" + q : ""));
    grid.replaceChildren();
    load(null);
  }

  for (let id = 0; id <= 25; id++) addOption(char, id, charName(id));
  const p0 = params.get("player"), c0 = params.get("char");
  if (p0 && /^\d+$/.test(p0)) { addOption(player, p0, "#" + p0); player.value = p0; }
  if (c0 && /^\d+$/.test(c0)) char.value = c0;
  player.addEventListener("change", restart);
  char.addEventListener("change", restart);
  more.addEventListener("click", () => { if (next !== null) load(next); });
  load(null);
})();
