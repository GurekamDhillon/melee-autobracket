// Account settings: /account. One row per setting: its label, then a switch.
(function () {
  const { el, getJson, setNotice } = AB;
  const box = el("input", "switch");
  box.type = "checkbox";
  box.id = "recaps-public";
  box.setAttribute("role", "switch");
  box.disabled = true;
  const label = el("label", null, "Show my set recaps publicly");
  label.htmlFor = box.id;
  const row = el("li", "ld-setting");
  row.append(label, box);
  document.getElementById("settings").replaceChildren(row);
  getJson("/account/api/settings").then((s) => {
    box.checked = s.recaps_public;
    box.disabled = false;
    document.getElementById("main").removeAttribute("aria-busy");
  }).catch((e) => setNotice("status", "Error " + (e.status || "–")));
  box.addEventListener("change", async () => {
    const want = box.checked;
    box.disabled = true;
    try {
      const res = await fetch("/account/api/settings", {
        method: "POST",
        headers: { "content-type": "application/json", "x-ab-csrf": "1", accept: "application/json" },
        body: JSON.stringify({ recaps_public: want }),
      });
      if (!res.ok) throw new Error(String(res.status));
    } catch (_) {
      box.checked = !want;
    }
    box.disabled = false;
  });
})();
