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

  function drawLatest(m) {
    const mine = detect();
    $("ld-stats").replaceChildren(stat("Version", m.version), stat("Date", m.date), stat("Netplay", String(m.netplay_protocol)));
    const plats = Object.keys(m.platforms || {}).sort((a, b) => (a === mine ? -1 : b === mine ? 1 : a.localeCompare(b)));
    $("dl-os").textContent = mine ? NAMES[mine] : "";
    const go = plats.map((p, i) => {
      const a = link((NAMES[p] || p) + " ▸", m.platforms[p].url, "btn" + (i === 0 && p === mine ? " btn-accent dl-primary" : ""));
      a.setAttribute("download", "");
      return a;
    });
    $("dl-go").replaceChildren(...go);
    const facts = [];
    for (const p of plats) {
      const a = m.platforms[p];
      const sha = el("span", "dl-sha");
      sha.append(el("code", "t-mono", a.sha256), copyBtn(a.sha256));
      facts.push(fact(NAMES[p] || p, a.file, "t-mono"), fact("Size", size(a.size), "t-mono"), fact("SHA-256", sha));
    }
    facts.push(fact("Slippi", m.slippi || "–", "t-mono"));
    if (m.required) facts.push(fact("Update", "Required"));
    $("dl-facts").replaceChildren(...facts);
    $("dl-src").replaceChildren(link("v" + m.version + " ▸", SOURCE + "/tree/v" + m.version));
  }

  function drawPrevious(list, latest) {
    const rows = [];
    for (const env of Array.isArray(list) ? list : []) {
      const m = payload(env);
      if (!m || (latest && m.version === latest.version && m.channel === latest.channel)) continue;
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
  }

  async function load() {
    // the repository until a release names its tag (drawLatest replaces it with the version's tree)
    $("dl-src").replaceChildren(link("GurekamDhillon/melee ▸", SOURCE + "/tree/rust-port"));
    let latest = null;
    try {
      latest = payload(await getJson("/download/stable/latest.json"));
    } catch (e) {
      setNotice("status", e && e.status === 404 ? "No build" : errorLabel(e));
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
