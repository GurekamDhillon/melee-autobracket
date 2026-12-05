# Moonwalk: a player's year on Slippi, from their own replays

Owner, 2026-12-04. The name "Moonwalk" is owner-approved. Every other piece of prose needs owner approval: pages show data and labels only.

## Why
- The end-of-year hype window is closing, and people are asking for exactly this.
- Slippi has no server-side history of everyone's games. Each player does have their own `.slp` folder.
- Moonwalk reads that folder and shows that player's year in the same card style as the recaps.

## Goals (version 1)
- **A page on melee.rs at `/moonwalk`.** The player drops in or picks their replay folder (or files).
- **Files never leave the browser.** No upload and no server work. Parsing runs in wasm built from our `replay` crate.
- **Find the player.** Their connect code is the one that appears in the most online games. The player can switch to another code from a list. Games with no code are counted only if the player picks a port for them, and are left out by default.
- **Fast pass.** Read only the start (Game Start) and end (Game End and metadata) of each file with `File.slice`, so a year of replays loads in seconds. Show a progress bar.
- **Year filter.** Use the metadata start time; the default is the current year, with "All time" as an option.
- **Stats:**
  - games and hours played;
  - wins and losses (by stocks/LRAS, the same rules as the ladder);
  - top characters (games and win rate);
  - top stages (games and win rate);
  - most-played opponents (code and display name as stored in the player's own files);
  - busiest month;
  - longest game;
  - longest win streak.
- **Presentation:**
  - recap-style panels, desktop-first: a big card with arrows, plus a table beside it;
  - a share image (PNG) rendered in the browser with canvas, in the recap image style;
  - the site footer, its palette and its fonts.

## Non-goals (v1)
- Frame-level stats (damage, kills, combos). They are version 2.
- Win% or the model: shipping its weights would publish them, which is the owner's call.
- A "twin" (the most similar player), which needs a pool of other players' data and is a separate project.
- Any upload, account or server storage.

## Anti-goals
- The word "Wrapped" anywhere.
- Sentences or taglines that aren't owner-approved.
- Sending any replay data, code or name off the machine.
- Committing real replays.

## Approach
- **New crate `crates/moonwalk`** (since folded into the stats engine, 2026-12-05: the code is `crates/stats_engine/src/year/` and `src/wasm_mw.rs`, built into the one `stats_engine.wasm`): pure Rust, built as a `cdylib` for `wasm32-unknown-unknown` with plain `extern "C"` exports (alloc, parse-head-tail, result JSON). It does not use wasm-bindgen; the JS glue is written by hand. It reuses `replay` for the parsing.
- **The stats themselves are a host-testable Rust module.** It takes a list of per-game facts and returns the year summary, so the unit tests run natively.
- **The page** (`moonwalk.html` and `moonwalk.js`) is served by the existing server's page pipeline, with the CSP hash-pinned. The wasm file is served as a static asset, and the CSP allows `wasm-unsafe-eval` on this page only.
- **Built on top of the `ladder` branch** (it shares the replay crate and the recap styling) in its own `moonwalk` branch and worktree.

## Character art slots (owner, 2026-12-04)

The panels show a character's CSS portrait and stock icon (for the costume played) when an **art pack** is present. Without one, they fall back to text labels and the palette.

- **The owner produces the pack** from their own copy of the game with their own tools. Agents don't extract or render character art. The pack is never committed to the public repo; the server serves it from a configured path.
- **Format:** `art/<internal char id>/<costume index>/{css.png,stock.png}` plus `art/manifest.json` (`{"version":1,"chars":{"<id>":{"name":"…","costumes":[…]}}}`). Sizes are free; the page scales them. If a costume is missing, the page uses costume 0.
- This goes into v1.1, after v1 lands.

**Approved copy (owner, 2026-12-04):** "Character renders and stock icons: Melee CSProject", linked to https://github.com/AeonSSB/Melee-CSProject, shown wherever art appears.

## v2 win% (owner, 2026-12-04)
The owner decided v2 ships the state-only win% model (`evalbar-noskill`) in the browser, for moments such as the biggest comeback of the year. That publishes its weights. The Lunar credit "Data from Lunar Melee (lunarmelee.com)" goes wherever win% shows. The weights are loaded from the built page or file, never committed to the repo unless the owner says so.
