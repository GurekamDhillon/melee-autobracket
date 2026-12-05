// Account settings: /account.
(function () {
  const { el, getJson, setNotice } = AB;
  const main = document.getElementById("main");
  const box = el("input");
  box.type = "checkbox";
  box.id = "recaps-public";
  box.disabled = true;
  const label = el("label", null, "Show my set recaps publicly");
  label.htmlFor = box.id;
  const row = el("div", "ld-row");
  row.append(box, label);
  main.replaceChildren(row);
  getJson("/account/api/settings").then((s) => {
    box.checked = s.recaps_public;
    box.disabled = false;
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
