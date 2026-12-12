// The set page's "Clip this" panel's pure parts (`SetClips` in assets/pages/ladder-clips.js),
// under Node: the window a start and a length give, the win% line, the state and refusal
// labels. Run by tests/ladder_clips_js.rs (`node tests/ladder_clips_js.mjs <server crate dir>`).
import { readFileSync } from "node:fs";
import { join } from "node:path";

const dir = process.argv[2];
const src = readFileSync(join(dir, "assets/pages/ladder-clips.js"), "utf8");
const C = new Function(src + "\nreturn SetClips;")();
const check = (name, got, want) => {
  const g = JSON.stringify(got), w = JSON.stringify(want);
  if (g !== w) throw new Error(name + ": " + g + " != " + w);
};

check("inside the game", C.clipWindow(1000, 6, -123, 9000), [1000, 1360]);
check("before the first frame", C.clipWindow(-500, 4, -123, 9000), [-123, 117]);
check("past the end: the last seconds", C.clipWindow(8990, 8, -123, 9000), [8520, 9000]);
check("a short game: all of it", C.clipWindow(0, 8, -123, 200), [-123, 200]);
check("fractional start", C.clipWindow(1000.6, 4, -123, 9000), [1001, 1241]);

check("line, lower port is mine", C.linePath([[0, 0.5], [100, 1]], true, 0, 100, 100, 10), "M0.0 5.0 L100.0 0.0");
check("line, the other port", C.linePath([[0, 0.5], [100, 1]], false, 0, 100, 100, 10), "M0.0 5.0 L100.0 10.0");
check("no series", C.linePath(null, true, 0, 100, 100, 10), "");

check("queued", C.stateLabel("queued"), "Queued");
check("rendering reads queued", C.stateLabel("rendering"), "Queued");
check("ready", C.stateLabel("ready"), "Ready");
check("failed", C.stateLabel("none"), "Failed");
check("refusal by code", C.refusal("limit", 409), "Limit");
check("unknown refusal", C.refusal("nope", 500), "Error 500");
console.log("ladder clips js ok");
