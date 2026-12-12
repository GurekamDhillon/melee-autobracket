// Shared by the stream overlays: a player's (/overlay/{key}/{kind}: their overlay JSON every 3 s)
// and the channel's (/overlay/channel/{key}/{kind}: the on-air set every 1 s, with its live stats).
// The key from the address, ?scale= (default 1) and, on the channel's, ?delay_ms= (default 0).
// No navigation, no buttons.
const OV = (function () {
  const parts = location.pathname.split("/").filter(Boolean);
  const channel = parts[1] === "channel";
  const key = (channel ? parts[2] : parts[1]) || "";
  const api = channel
    ? "/overlay/channel/" + encodeURIComponent(key)
    : "/ladder/api/overlay/" + encodeURIComponent(key);
  const recapApi = channel ? api + "/recap.json" : api + "/recap";
  const POLL_MS = channel ? 1000 : 3000;
  const q = new URLSearchParams(location.search);
  const raw = Number(q.get("scale"));
  const scale = Number.isFinite(raw) && raw >= 0.25 && raw <= 4 ? raw : 1;
  document.documentElement.style.setProperty("--ov-scale", String(scale));
  // The channel's delay: what the overlay shows is this many ms old, so OBS can line it up with
  // the spectator render, which runs behind the relay. At most a minute.
  const rawDelay = Number(q.get("delay_ms"));
  const delay = channel && Number.isFinite(rawDelay) && rawDelay > 0 ? Math.min(rawDelay, 60000) : 0;

  // A player's overlay: calls `fn` with each answer. The channel's: calls `fn` with each
  // onair.json answer, its `stats` set to the on-air set's live stats (null without), `delay`
  // ms after it arrived. A failed poll keeps what is shown.
  function poll(fn) {
    if (!channel) {
      AB.poll(async () => fn(await AB.getJson(api)), POLL_MS);
      return;
    }
    const buf = [];
    let busy = false;
    async function flush() {
      if (busy) return;
      const due = Date.now() - delay;
      let pick = null;
      while (buf.length && buf[0].t <= due) pick = buf.shift();
      if (!pick) return;
      busy = true;
      try {
        await fn(pick.d);
      } catch (err) {
        console.error(err);
      } finally {
        busy = false;
      }
    }
    AB.poll(async () => {
      const d = await AB.getJson(api + "/onair.json");
      d.stats = null;
      if (d.set) {
        try {
          d.stats = await AB.getJson("/v1/live/" + d.set.event + "/" + d.set.set + "/stats");
        } catch (_) {
          d.stats = null;
        }
      }
      buf.push({ t: Date.now(), d });
      if (!delay) await flush();
    }, POLL_MS);
    if (delay) setInterval(flush, 50);
  }

  // Shows `node` (fades in), or hides it once it has faded out.
  function show(node, on) {
    if (on) {
      node.hidden = false;
      void node.offsetWidth;
      node.classList.remove("ov-off");
      return;
    }
    node.classList.add("ov-off");
    setTimeout(() => {
      if (node.classList.contains("ov-off")) node.hidden = true;
    }, 320);
  }

  const rating = (r) => (typeof r === "number" && Number.isFinite(r) ? String(Math.round(r)) : "");
  const pct = (p) => Math.round(p * 100) + "%";

  return { key, api, recapApi, channel, delay, scale, poll, show, rating, pct };
})();
