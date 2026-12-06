// The pack overlay's message check (`packMessage` in site.js), under Node: only a message from
// this site's origin, from the overlay's own frame, of the right shape closes the overlay.
import { readFileSync } from "node:fs";
import { join } from "node:path";

const dir = process.argv[2];
const site = readFileSync(join(dir, "assets/site.js"), "utf8");
const start = site.indexOf("  function packMessage(e, frame) {");
const end = site.indexOf("\n  }\n", start);
if (start < 0 || end < 0) throw new Error("packMessage not found in site.js");
const src = site.slice(start, end + 4);
const packMessage = new Function("location", src + "\nreturn packMessage;")({ origin: "https://melee.example" });
const packDone = (e, f) => packMessage(e, f) === "done";

const win = {};
const frame = { contentWindow: win };
const ok = { origin: "https://melee.example", source: win, data: { type: "ab-pack-done", id: 1 } };
const check = (name, got, want) => {
  if (got !== want) throw new Error(name + ": " + got + " != " + want);
};
check("the frame's own message", packDone(ok, frame), true);
check("another origin", packDone({ ...ok, origin: "https://evil.example" }, frame), false);
check("another window", packDone({ ...ok, source: {} }, frame), false);
check("another message", packDone({ ...ok, data: { type: "other" } }, frame), false);
check("a string", packDone({ ...ok, data: "ab-pack-done" }, frame), false);
check("no frame", packDone(ok, null), false);
check("Esc in the frame", packMessage({ ...ok, data: { type: "ab-pack-close" } }, frame), "close");
check("Esc from another origin", packMessage({ ...ok, origin: "https://evil.example", data: { type: "ab-pack-close" } }, frame), null);
console.log("packs js ok");
