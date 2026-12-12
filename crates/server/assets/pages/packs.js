// The packs: /packs, the signed-in player's unopened card packs as closed wrappers (each in its
// kind's colours), and /packs/open/{id}, one pack opened by the 3D pack opener (vendored under
// /pack/, loaded only here: this page's policy alone allows it). Each kind opens in its own
// style (`packStyle` event, season or collection) with the event's colours and name, the
// season's number or the week's on the wrapper. When the last card is shown the cards are laid
// out flat and they are in the binder. Under reduced motion a Skip ▸ lays them out at once. Move
// and whiff cards are faces like the player cards (the server draws them), dealt with their
// rarity.
//
// `?embed=1` (the overlay other pages open this in, `AB.packPrompt`): no site chrome, and when
// the pack is done the page tells its parent (same origin only) so the overlay closes.
(function () {
  const { el, getJson, setNotice, stat, errorLabel } = AB;
  const $ = (id) => document.getElementById(id);
  const embed = new URLSearchParams(location.search).get("embed") === "1";
  if (embed) document.body.classList.add("pk-embed");
  const KIND = { event: "Event pack", season: "Season pack", collection: "Collection pack" };
  // Broadcast colours for event packs, by the event's id: background (three stops), accent,
  // badge, crimp and card back. All original.
  const EVENT_COLOURS = [
    { bg: ["#0d1030", "#13c8b4", "#ff3d7f"], accent: "#ffd34d", badge: "#ff3d7f" },
    { bg: ["#100c24", "#ff5a36", "#ffb02e"], accent: "#fff1c2", badge: "#ff5a36" },
    { bg: ["#06141f", "#2e86ff", "#7a5cff"], accent: "#9fe7ff", badge: "#2e86ff" },
    { bg: ["#120a10", "#e0245e", "#6c2bd9"], accent: "#ffd76a", badge: "#e0245e" },
    { bg: ["#0b1a12", "#1fc46b", "#d7f25a"], accent: "#f5ffd0", badge: "#1fc46b" },
  ];
  const still = () => matchMedia("(prefers-reduced-motion: reduce)").matches;

  function upperWords(name) {
    const w = String(name || "").toUpperCase().split(/\s+/).filter(Boolean);
    if (w.length <= 2) return w.length ? w : ["EVENT"];
    const half = Math.ceil(w.length / 2);
    return [w.slice(0, half).join(" "), w.slice(half).join(" ")];
  }

  // What a pack came from, as a label: the event's name, the season's, or the week.
  function fromOf(p) {
    if (p.kind === "event") return (p.event && p.event.name) || "–";
    if (p.kind === "season") return (p.season && p.season.name) || "–";
    return p.week ? "Week " + p.week.no : "–";
  }

  // The kind's style from the opener's own (`/pack/shared/styles.js`), its wrapper words and
  // colours set from this pack: labels and numbers only.
  function styleFor(STYLES, p) {
    const base = STYLES[p.kind];
    const n = String(p.count);
    const art = Object.assign({}, base.art, { count: n });
    if (p.kind === "event") {
      const c = EVENT_COLOURS[((p.event && p.event.id) || 0) % EVENT_COLOURS.length];
      Object.assign(art, {
        title: upperWords(p.event && p.event.name), tag: "#" + ((p.event && p.event.id) || ""),
        tagline: "EVENT PACK", label: (p.season && p.season.name) || "", backLines: ["Event pack · " + n],
        background: c.bg, accent: c.accent, badge: c.badge, cardBack: [c.badge, c.bg[0], c.bg[1]], cardBackStar: c.accent,
      });
    } else if (p.kind === "season") {
      const no = String((p.season && p.season.no) || "");
      Object.assign(art, {
        title: ["SEASON", no], number: no, tagline: "SEASON PACK", label: (p.season && p.season.name) || "",
        backLines: ["Season pack · " + n],
      });
    } else {
      const no = String((p.week && p.week.no) || "");
      Object.assign(art, {
        title: ["WEEK", no], tagline: "COLLECTION PACK", label: "W" + no, backLines: ["Collection pack · " + n],
      });
    }
    return Object.assign({}, base, { art });
  }

  // ---- the list -------------------------------------------------------------------------------

  function wrapper(p) {
    const li = el("li");
    const a = el("a", "pk-wrap pk-" + p.kind + (p.kind === "event" ? " pk-c" + (((p.event && p.event.id) || 0) % EVENT_COLOURS.length) : ""));
    a.href = "/packs/open/" + encodeURIComponent(p.id);
    const top = el("span", "pk-w-kind t-label", KIND[p.kind] || p.kind);
    const name = el("b", "pk-w-name", p.kind === "season" ? "S" + ((p.season && p.season.no) || "") : fromOf(p));
    const foot = el("span", "pk-w-foot");
    foot.append(el("span", "num", String(p.count)), el("span", "pk-w-go", "Open ▸"));
    a.append(top, name, foot);
    a.setAttribute("aria-label", (KIND[p.kind] || p.kind) + " · " + fromOf(p) + " · " + p.count);
    li.append(a);
    return li;
  }

  // A wrapper's name at its kind's size when it fits; else smaller, so its longest word fits the
  // wrapper's width (never broken inside a word) and its lines fit between the kind and the foot
  // (never cut off by the wrapper's edge). Measured in the loaded fonts, again on a resize.
  let measure = null;
  function fitNames() {
    measure = measure || document.createElement("canvas").getContext("2d");
    for (const n of document.querySelectorAll(".pk-w-name")) {
      n.style.fontSize = "";
      const a = n.parentElement;
      const cs = getComputedStyle(n);
      const base = parseFloat(cs.fontSize);
      const width = n.clientWidth;
      if (!width || !base) continue;
      measure.font = cs.fontStyle + " " + cs.fontWeight + " " + base + "px " + cs.fontFamily;
      const words = n.textContent.toUpperCase().split(/\s+/).filter(Boolean);
      const widest = Math.max(0, ...words.map((w) => measure.measureText(w).width));
      let size = widest > width ? Math.max(12, Math.floor((base * width) / widest)) : base;
      const ac = getComputedStyle(a);
      const gap = parseFloat(ac.rowGap) || 0;
      const room = a.clientHeight - parseFloat(ac.paddingTop) - parseFloat(ac.paddingBottom) -
        a.firstElementChild.offsetHeight - a.lastElementChild.offsetHeight - 2 * gap;
      if (size !== base) n.style.fontSize = size + "px";
      while (size > 12 && room > 0 && n.offsetHeight > room) {
        size -= 2;
        n.style.fontSize = size + "px";
      }
    }
  }
  let fitting = null;
  function fitNamesSoon() {
    if (fitting) return;
    fitting = requestAnimationFrame(() => { fitting = null; fitNames(); });
  }

  // Fits the names now, once the fonts are in, and on every resize of the list.
  let watching = false;
  function watchNames() {
    fitNames();
    (document.fonts ? document.fonts.ready : Promise.resolve()).then(fitNamesSoon);
    if (!watching) new ResizeObserver(fitNamesSoon).observe($("pk-list"));
    watching = true;
  }

  async function showList() {
    let data;
    try {
      data = await getJson("/ladder/api/packs");
    } catch (e) {
      signedOut(e);
      return;
    }
    const packs = Array.isArray(data.packs) ? data.packs : [];
    $("pk-stats").replaceChildren(stat("Packs", String(packs.length)));
    if (packs.length) {
      $("pk-list").replaceChildren(...packs.map(wrapper));
      watchNames();
    } else {
      // None to open: a way to the cards they have (the binder opens on its own collection).
      const a = el("a", "btn btn-accent", "No packs to open ▸ Your cards");
      a.href = "/players";
      const li = el("li", "pk-empty");
      li.append(a);
      $("pk-list").replaceChildren(li);
    }
    setNotice("status", "");
  }

  function signedOut(e) {
    if (e && e.status === 401) {
      const a = el("a", "btn btn-accent", "Sign in ▸");
      a.href = "/oauth2/sign_in?rd=" + encodeURIComponent(location.pathname + location.search);
      const li = el("li");
      li.append(a);
      $("pk-list").replaceChildren(li);
      setNotice("status", "");
    } else {
      setNotice("status", errorLabel(e));
    }
  }

  // ---- one pack -------------------------------------------------------------------------------

  let opened = null;
  let handle = null;

  // The cards laid flat (the binder has them now), and the overlay told it may close.
  function finish(pack) {
    if (handle) {
      // `onDone` fires inside the opener's frame: free it once that frame has returned.
      const h = handle;
      handle = null;
      setTimeout(() => h.destroy(), 0);
    }
    $("pk-open").hidden = true;
    const items = pack.cards.map((c) => {
      const move = !!c.kind && c.kind !== "player";
      const li = el("li", "pk-card pk-r-" + c.rarity + (c.foil ? " pk-foil" : ""));
      const label = move && c.title ? c.name + " · " + c.title : c.name;
      const img = el("img");
      img.src = c.face;
      img.alt = label;
      img.decoding = "async";
      img.addEventListener("error", () => img.replaceWith(el("b", "pk-card-name", label)));
      li.append(img);
      return li;
    });
    $("pk-cards").replaceChildren(...items);
    $("pk-done").hidden = false;
    $("pk-binder").focus({ preventScroll: true });
    if (embed && window.parent !== window) {
      window.parent.postMessage({ type: "ab-pack-done", id: pack.id }, location.origin);
    }
  }

  // A card whose face does not load (no art pack on the server, a face it cannot draw): a plain
  // stand-in drawn here with the card's own label and its rarity's colour, so the reveal never
  // shows the opener's unrelated procedural cards. Labels only.
  const RARITY_EDGE = { common: "#9aa3ad", rare: "#4ea3ff", ultra: "#e0b65a", secret: "#ff5a36" };
  function standIn(c, label) {
    const cv = document.createElement("canvas");
    cv.width = 400;
    cv.height = 560;
    const g = cv.getContext("2d");
    g.fillStyle = "#12161b";
    g.fillRect(0, 0, 400, 560);
    g.lineWidth = 14;
    g.strokeStyle = RARITY_EDGE[c.rarity] || RARITY_EDGE.common;
    g.strokeRect(7, 7, 386, 546);
    g.fillStyle = "#e9edf5";
    g.textAlign = "center";
    g.textBaseline = "middle";
    const family = getComputedStyle(document.body).getPropertyValue("--f-display") || "sans-serif";
    // the label's words, at most 40 px, on as few lines as fit 340 px
    let size = 40;
    let lines = [];
    const words = label.toUpperCase().split(/\s+/).filter(Boolean);
    for (; size >= 14; size -= 2) {
      g.font = "700 " + size + "px " + family;
      lines = [];
      let line = "";
      for (const w of words) {
        const next = line ? line + " " + w : w;
        if (line && g.measureText(next).width > 340) { lines.push(line); line = w; } else line = next;
      }
      if (line) lines.push(line);
      if (lines.every((l) => g.measureText(l).width <= 340) && lines.length * size * 1.1 <= 420) break;
    }
    lines.forEach((l, i) => g.fillText(l, 200, 280 + (i - (lines.length - 1) / 2) * size * 1.1));
    return cv;
  }
  async function faceOf(c) {
    const label = c.kind && c.kind !== "player" && c.title ? c.name + " · " + c.title : c.name;
    if (c.face) {
      try {
        const img = new Image();
        img.src = c.face;
        await img.decode();
        return img;
      } catch (e) { /* the stand-in below */ }
    }
    return standIn(c, String(label || ""));
  }

  async function openOne(id) {
    let pack;
    try {
      const res = await fetch("/ladder/api/packs/" + encodeURIComponent(id) + "/open", {
        method: "POST",
        headers: { "x-ab-csrf": "1", accept: "application/json" },
      });
      if (!res.ok) throw Object.assign(new Error(String(res.status)), { status: res.status });
      pack = await res.json();
    } catch (e) {
      signedOut(e);
      return;
    }
    opened = pack;
    $("pk-kind").textContent = KIND[pack.kind] || pack.kind;
    $("pk-from").textContent = fromOf(pack) + " · " + pack.count;
    $("pk-list").hidden = true;
    $("pk-open").hidden = false;
    $("pk-skip").hidden = !still();
    setNotice("status", "");
    try {
      const [mod, styles] = await Promise.all([import("/pack/b/open-pack.js"), import("/pack/shared/styles.js")]);
      const faces = await Promise.all(pack.cards.map(faceOf));
      const cards = pack.cards.map((c, i) => ({ face: faces[i], rarity: c.rarity, foil: c.foil }));
      handle = await mod.openPack($("pk-stage"), cards, {
        seed: pack.id >>> 0, packStyle: styleFor(styles.STYLES, pack), keys: false,
        onDone: () => finish(pack),
      });
      document.body.classList.add("pk-ready");
    } catch (e) {
      // No WebGL (or the opener failed): the cards laid flat.
      finish(pack);
    }
  }

  // Space, → and Enter show the next card (the opener's own keys are off on this page); in the
  // overlay, Esc asks the page around it to close.
  document.addEventListener("keydown", (e) => {
    if (embed && e.key === "Escape" && window.parent !== window) {
      window.parent.postMessage({ type: "ab-pack-close" }, location.origin);
      return;
    }
    if (!handle || e.target.closest("a,button,input")) return;
    if (e.key === " " || e.key === "ArrowRight" || e.key === "Enter") {
      e.preventDefault();
      handle.next();
    }
  });
  $("pk-skip").addEventListener("click", () => opened && finish(opened));
  matchMedia("(prefers-reduced-motion: reduce)").addEventListener("change", () => {
    $("pk-skip").hidden = !still() || $("pk-open").hidden;
  });

  const m = location.pathname.match(/^\/packs\/open\/(\d+)\/?$/);
  (m ? openOne(Number(m[1])) : showList()).finally(() => $("main").removeAttribute("aria-busy"));
})();
