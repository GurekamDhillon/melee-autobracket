// The melee link twin (/l/). The server validated the link and sent the typed result in the
// link-data block; this only draws it. Every value goes in with textContent; the one href is the
// canonical game link the server rebuilt from typed fields (never the address bar).
(function () {
  var src = document.getElementById("link-data");
  if (!src) return;
  var d;
  try {
    d = JSON.parse(src.textContent);
  } catch (e) {
    return;
  }
  if (!d || typeof d.href !== "string" || d.href.indexOf("melee:") !== 0) return;
  var dl = document.getElementById("lk-fields");
  (Array.isArray(d.fields) ? d.fields : []).forEach(function (f) {
    var row = document.createElement("div");
    row.className = "lk-row";
    var dt = document.createElement("dt");
    dt.className = "t-label";
    dt.textContent = String(f[0]);
    var dd = document.createElement("dd");
    dd.className = "lk-val t-mono";
    dd.textContent = String(f[1]);
    row.appendChild(dt);
    row.appendChild(dd);
    dl.appendChild(row);
  });
  var acts = document.getElementById("lk-actions");
  var open = document.createElement("a");
  open.className = "btn btn-accent";
  open.href = d.href;
  open.textContent = "Open in game";
  acts.appendChild(open);
  // The site's own page for it: a same-site path only.
  var w = d.web;
  if (w && typeof w.href === "string" && w.href.charAt(0) === "/" && w.href.charAt(1) !== "/") {
    var a = document.createElement("a");
    a.className = "btn";
    a.href = w.href;
    a.textContent = String(w.label);
    acts.appendChild(a);
  }
  document.getElementById("lk").hidden = false;
  // View links (a replay on this machine, a recap) try the game once; Network and Download
  // links wait for the button.
  if (d.auto === true) window.location.href = d.href;
})();
