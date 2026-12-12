// The pack wrapper's measured text fitting (`fitText`, `fitTitle` in pack/shared/art.js), under
// Node with a stand-in canvas whose text is 0.62 em a character: every name fits its width, a
// line shrinks no lower than its minimum before it wraps, the wrap is at a word and balanced, a
// word too long for the minimum keeps shrinking (never clipped), and a one-word title is one line
// (never the word "undefined").
import { readFileSync } from "node:fs";
import { join } from "node:path";

const dir = process.argv[2];
const art = readFileSync(join(dir, "assets/pack/shared/art.js"), "utf8");
const start = art.indexOf("// ---- measured text fitting");
const end = art.indexOf("function crimpBands");
if (start < 0 || end < 0) throw new Error("the fitting section was not found in art.js");
const { fitText, fitTitle, baselines } = new Function(art.slice(start, end) + "\nreturn { fitText, fitTitle, baselines };")();

const ctx = {
  font: "10px x",
  measureText(t) {
    const px = Number(/(\d+)px/.exec(this.font)[1]);
    return { width: String(t).length * px * 0.62 };
  },
};
const width = (font, px, t) => String(t).length * px * 0.62;
const check = (name, ok) => { if (!ok) throw new Error(name); };
const F = "900 {px} x";

// fits at the design size: unchanged
let f = fitText(ctx, F, "BOOSTER PACK", { size: 56, max: 580 });
check("fits as it is", f.size === 56 && f.lines.length === 1);
// one line, shrunk, not below min
f = fitText(ctx, F, "Season 12 · Winter", { size: 56, min: 34, max: 580, lines: 2 });
check("one line shrinks first: " + JSON.stringify(f), f.lines.length === 1 && f.size >= 34 && width(F, f.size, f.lines[0]) <= 580);
// past min: two balanced lines, each within max
f = fitText(ctx, F, "Season 12 · Winter Championship Circuit Grand Finals", { size: 56, min: 34, max: 580, lines: 2, size2: 40 });
check("wraps to two: " + JSON.stringify(f), f.lines.length === 2 && f.size <= 40 && f.lines.every((l) => width(F, f.size, l) <= 580));
check("at a word", f.lines.join(" ") === "Season 12 · Winter Championship Circuit Grand Finals");
const [a, b] = f.lines.map((l) => l.length);
check("balanced: " + JSON.stringify(f.lines), Math.abs(a - b) <= 14);
// one word too long for min: shrinks further, never clipped
f = fitText(ctx, F, "SUPERCALIFRAGILISTICEXPIALIDOCIOUSLY", { size: 56, min: 34, max: 300, lines: 2 });
check("a long word shrinks below min: " + JSON.stringify(f), f.lines.length === 1 && width(F, f.size, f.lines[0]) <= 300);
// no wrap asked: shrinks to fit whatever the min
f = fitText(ctx, F, "#123456", { size: 54, max: 180 });
check("a tag fits its box", width(F, f.size, "#123456") <= 180);

// titles: every event name the packs page can give, at the broadcast layout's width
const names = ["Harbour Weekly 12", "Lantern Cup 3", "Driftwood Doubles 2", "Harbour Weekly #12", "Lantern Monthly #3",
  "Championships", "Harbour Weekly Invitational Grand Finals 128", "X", "A Very Long Single Wordthatgoesonandon"];
for (const n of names) {
  const w = n.toUpperCase().split(/\s+/);
  const half = Math.ceil(w.length / 2);
  const title = w.length <= 2 ? w : [w.slice(0, half).join(" "), w.slice(half).join(" ")];
  const t = fitTitle(ctx, F, title, 132, 620);
  check(n + ": fits " + JSON.stringify(t), t.lines.every((l) => width(F, t.size, l) <= 620));
  check(n + ": no undefined", t.lines.every((l) => l && !l.includes("undefined")));
  check(n + ": at most two lines", t.lines.length >= 1 && t.lines.length <= 2);
  check(n + ": every word kept", t.lines.join(" ") === w.join(" "));
}
const t = fitTitle(ctx, F, ["SPRING", "CLASH"], 132, 620);
check("the default title is as designed", t.size === 132 && t.lines.join("|") === "SPRING|CLASH");
check("one title word: one line", fitTitle(ctx, F, ["CHAMPIONSHIPS"], 132, 620).lines.length === 1);
// baselines: one line on the given baseline, two spread evenly around it
check("one baseline", baselines({ size: 50, lines: ["a"] }, 100)[0] === 100);
const two = baselines({ size: 50, lines: ["a", "b"] }, 100, 1);
check("two baselines", two[0] === 75 && two[1] === 125);
console.log("pack fit js ok");
