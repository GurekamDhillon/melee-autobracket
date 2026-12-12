// The game's download page: /download. The newest stable build from the signed manifest the game
// itself reads (/download/stable/latest.json), the visitor's system first, and every build before
// it from /download/releases.json. The page shows the manifest's data; the game checks its
// signature. Labels and numbers only.
(function () {
  const { el, getJson, setNotice, stat, errorLabel } = AB;
  const $ = (id) => document.getElementById(id);
  const SOURCE = "https://github.com/GurekamDhillon/melee";
  const NAMES = { "windows-x64": "Windows", "linux-x64": "Linux" };

  // The visitor's system as a manifest platform key (null: neither, e.g. a phone or a Mac).
  function detect() {
    const ua = navigator.userAgentData;
    const p = ((ua && ua.platform) || navigator.platform || navigator.userAgent || "").toLowerCase();
    if (/android|iphone|ipad/.test(navigator.userAgent.toLowerCase())) return null;
    if (p.includes("win")) return "windows-x64";
    if (p.includes("linux")) return "linux-x64";
    return null;
  }

  function size(n) {
    return (n / 1048576).toFixed(1) + " MB";
  }

  function payload(env) {
    try { return JSON.parse(env.payload); } catch (e) { return null; }
  }

  function link(text, href, cls) {
    const a = el("a", cls || null, text);
    a.href = href;
    return a;
  }

  function fact(label, value, cls) {
    const d = el("div");
    const dd = el("dd", cls || null);
    if (value instanceof Node) dd.append(value); else dd.textContent = value;
    d.append(el("dt", null, label), dd);
    return d;
  }

  function copyBtn(text) {
    const b = el("button", "btn btn-quiet dl-copy", "Copy");
    b.type = "button";
    b.addEventListener("click", () => {
      navigator.clipboard && navigator.clipboard.writeText(text).then(() => { b.textContent = "Copied"; setTimeout(() => (b.textContent = "Copy"), 1500); });
    });
    return b;
  }

  // The doors: one per system, the visitor's own first and hot; `m` null before a build exists.
  function drawDoors(m) {
    const mine = detect();
    const plats = Object.keys(NAMES).sort((a, b) => (a === mine ? -1 : b === mine ? 1 : 0));
    const doors = plats.map((p) => {
      const art = m && m.platforms && m.platforms[p];
      const d = el(art ? "a" : "div", "door" + (art ? (p === mine ? " hot" : "") : " off"));
      d.append(el("b", null, NAMES[p]), el("small", null, art ? "v" + m.version + "  " + size(art.size) : "No build yet"));
      if (art) {
        d.href = art.url;
        d.setAttribute("download", "");
        d.append(el("span", "go", "\u25b8"));
      }
      return d;
    });
    $("dl-go").replaceChildren(...doors);
  }

  function drawLatest(m) {
    $("dl-ver").textContent = m.version;
    $("dl-line").replaceChildren(fact("Released", m.date || "\u2013"), fact("Systems", Object.keys(m.platforms || {}).map((p) => NAMES[p] || p).join(" + ")));
    drawDoors(m);
    const facts = [];
    for (const p of Object.keys(m.platforms || {})) {
      const a = m.platforms[p];
      const sha = el("span", "dl-sha");
      sha.append(el("code", "t-mono", a.sha256), copyBtn(a.sha256));
      facts.push(fact(NAMES[p] || p, a.file, "t-mono"), fact("SHA-256", sha));
    }
    facts.push(fact("Netplay", String(m.netplay_protocol), "t-mono"));
    $("dl-facts").replaceChildren(...facts);
    $("dl-src").replaceChildren(link("v" + m.version + " on GitHub", SOURCE + "/tree/v" + m.version, "ink-btn"));
  }

  function drawPrevious(list, latest) {
    const rows = [];
    for (const env of Array.isArray(list) ? list : []) {
      const m = payload(env);
      // players see stable builds only; test-channel entries (the updater's rehearsals) stay off this page
      if (!m || m.channel === "test" || (latest && m.version === latest.version && m.channel === latest.channel)) continue;
      const cell = (p) => {
        const td = el("td");
        const a = m.platforms && m.platforms[p];
        if (a) td.append(link(size(a.size), a.url));
        else td.textContent = "–";
        return td;
      };
      const tr = el("tr");
      const first = Object.values(m.platforms || {})[0];
      tr.append(el("td", "t-mono", m.version), el("td", null, m.date || "–"), el("td", null, m.channel === "test" ? "Test" : "Stable"), cell("windows-x64"), cell("linux-x64"), el("td", "wide t-mono dl-short", first ? first.sha256.slice(0, 16) + "…" : "–"));
      rows.push(tr);
    }
    $("prev").replaceChildren(...rows);
    document.querySelector(".dl-prev").hidden = !rows.length;
    document.querySelector(".dl-more").style.display = !rows.length && !latest ? "none" : "";
  }

  async function load() {
    // the repository until a release names its tag (drawLatest replaces it with the version's tree)
    $("dl-src").replaceChildren(link("Code on GitHub", SOURCE + "/tree/rust-port", "ink-btn"));
    drawDoors(null);
    $("dl-ver").textContent = "Soon";
    $("dl-ver").classList.add("dl-word");
    $("dl-line").replaceChildren(fact("Systems", "Windows + Linux"), fact("Melee", "NTSC 1.02"));
    let latest = null;
    try {
      latest = payload(await getJson("/download/stable/latest.json"));
    } catch (e) {
      if (!(e && e.status === 404)) setNotice("status", errorLabel(e));
    }
    if (latest) drawLatest(latest);
    try {
      drawPrevious(await getJson("/download/releases.json"), latest);
    } catch (e) {
      drawPrevious([], latest);
    }
    $("main").setAttribute("aria-busy", "false");
  }

  load();
})();
