// The Idle scene's highlights loop (/overlay/channel/{key}/highlights): plays the channel's
// highlights.json in order with sound, full frame, with a small caption (names, characters).
// The list is read again before each clip, so a clip hidden or a setting turned Off leaves the
// loop at once. With no clips it draws nothing (transparent), and the idle graphic beneath it
// shows; a clip that fails to play is skipped.
(function () {
  const $ = (id) => document.getElementById(id);
  const box = $("hl"), video = $("hl-video");
  // highlights.json and the clips' media are relative to this page's directory.
  const base = location.pathname.replace(/[^/]*$/, "");
  const RETRY_MS = 10000;
  let last = null;
  let timer = 0;

  function caption(c) {
    $("hl-names").textContent = c.players.map((p) => p.name).join(" · ");
    $("hl-chars").textContent = c.players.map((p) => AB.charName(p.char)).join(" · ");
  }

  function idle() {
    box.hidden = true;
    video.removeAttribute("src");
    video.load();
    clearTimeout(timer);
    timer = setTimeout(next, RETRY_MS);
  }

  async function next() {
    clearTimeout(timer);
    let clips = [];
    try {
      const r = await fetch(base + "highlights.json", { cache: "no-store", headers: { accept: "application/json" } });
      if (r.ok) clips = (await r.json()).clips || [];
    } catch (_) { /* network trouble: idle and try again */ }
    if (!clips.length) { last = null; idle(); return; }
    const at = clips.findIndex((c) => c.share_id === last);
    const c = clips[(at + 1) % clips.length];
    last = c.share_id;
    caption(c);
    video.src = base + c.media;
    box.hidden = false;
    video.play().catch(() => next());
  }

  video.addEventListener("ended", next);
  video.addEventListener("error", () => { if (video.getAttribute("src")) next(); });
  next();
})();
