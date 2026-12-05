// Shared by the stream overlays (/overlay/{account}/{kind}): the account from the address,
// ?scale= (default 1), and the overlay JSON every 3 s. No navigation, no buttons.
const OV = (function () {
  const account = location.pathname.split("/").filter(Boolean)[1] || "";
  const api = "/ladder/api/overlay/" + encodeURIComponent(account);
  const POLL_MS = 3000;
  const raw = Number(new URLSearchParams(location.search).get("scale"));
  const scale = Number.isFinite(raw) && raw >= 0.25 && raw <= 4 ? raw : 1;
  document.documentElement.style.setProperty("--ov-scale", String(scale));

  // Calls `fn` with each answer; a failed poll keeps what is shown.
  function poll(fn) {
    AB.poll(async () => fn(await AB.getJson(api)), POLL_MS);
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

  return { account, api, scale, poll, show, rating, pct };
})();
