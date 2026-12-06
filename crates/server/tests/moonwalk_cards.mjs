// Moonwalk's cards' numbers (`MoonwalkCards.model`, `dateOf`), under Node: the cards' edge cases
// (one character, few stages, empty months, 4-digit counts, no streak or longest game).
import { readFileSync } from "node:fs";
import { join } from "node:path";

const dir = process.argv[2];
const src = readFileSync(join(dir, "assets/pages/moonwalk-cards.js"), "utf8");
const Cards = new Function(src + "\nreturn MoonwalkCards;")();
const check = (name, got, want) => {
  const g = JSON.stringify(got), w = JSON.stringify(want);
  if (g !== w) throw new Error(name + ": " + g + " != " + w);
};
const charName = (id) => ["Captain Falcon", "Donkey Kong", "Fox"][id] || "Character " + id;
const stageName = (id) => ({ 32: "Final Destination", 3: "Pokémon Stadium" })[id] || "Stage " + id;
const rec = (games, wins, losses) => ({ games, wins, losses });

check("a date", Cards.dateOf("2026-05-13T20:01:02"), "May 13");
check("no date", Cards.dateOf(null), "–");
check("a bad month", Cards.dateOf("2026-13-01"), "–");

// One character, one stage, a 4-digit count, months with nothing in them.
const months = Array.from({ length: 12 }, (_, i) => ({ month: "2026-" + String(i + 1).padStart(2, "0"), ...rec(i === 4 ? 1234 : 0, 0, 0) }));
const one = Cards.model({
  code: "MOON#001", ...rec(1234, 600, 610), seconds: 400000,
  characters: [{ id: 0, costume: 2, ...rec(1234, 600, 610) }],
  stages: [{ id: 32, ...rec(1234, 600, 610) }],
  months, busiestMonth: { month: "2026-05", games: 1234 },
  longest: null, bestStreak: null,
}, 2026, charName, stageName);
check("games", one.games, "1,234");
check("record", one.record, "600–610");
check("rate", one.rate, "50%");
check("hours", one.hours, "111");
check("year", one.year, "2026");
check("one character", one.chars.length, 1);
check("its costume", one.chars[0].costume, 2);
check("one stage", one.stages.map((s) => s.name), ["Final Destination"]);
check("twelve months", one.months.length, 12);
check("the busy month", one.months.filter((m) => m.hot).map((m) => m.label), ["May"]);
check("empty months", one.months.filter((m) => m.zero).length, 11);
check("no streak", one.streak, null);
check("no longest", one.longest, null);

// Nothing decided, all time, a streak and a longest game; lists cut to what a card holds.
const many = Cards.model({
  code: "", ...rec(9, 0, 0), seconds: 3600,
  characters: Array.from({ length: 8 }, (_, i) => ({ id: i, costume: 0, ...rec(9 - i, 0, 0) })),
  stages: Array.from({ length: 9 }, (_, i) => ({ id: i, ...rec(9 - i, 0, 0) })),
  months: Array.from({ length: 20 }, (_, i) => ({ month: "2025-01", ...rec(1, 0, 0) })),
  busiestMonth: null,
  longest: { seconds: 310, stage: 3, character: 2, costume: 1, startAt: "2025-03-02T01:00:00" },
  bestStreak: { wins: 9, from: "2025-05-13T00:00:00", to: null },
}, 0, charName, stageName);
check("all time", many.year, "All time");
check("no code", many.code, "–");
check("no rate", many.rate, "–");
check("top five", many.chars.length, 5);
check("top six", many.stages.length, 6);
check("last twelve months", many.months.length, 12);
check("no busy month", many.busiest, null);
check("streak", many.streak, { wins: "9", date: "May 13" });
check("longest", many.longest, { clock: "5:10", stage: "Pokémon Stadium", date: "Mar 2", id: 2, costume: 1 });

// An empty summary still makes a card.
const none = Cards.model({}, 2026, charName, stageName);
check("empty", [none.games, none.chars.length, none.stages.length, none.months.length], ["0", 0, 0, 0]);
console.log("moonwalk cards js ok");
