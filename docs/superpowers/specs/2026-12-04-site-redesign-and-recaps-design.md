# melee.rs site redesign and recaps: design

Date: 2026-12-04. Supersedes the visual design in `2026-11-16-public-pages.md` (its page list and data still hold).

## Intent and why

The ladder and bracket site (melee.rs) delivers data as stats tables, as Melee stats sites usually do. The owner wants:

- an entirely new look: professional and serious, not cheesy;
- more flavour in how data is delivered.

The current site uses the Envoy palette (coral, sunny yellow, violet, lilac). That playful look is what reads as cheesy, and it goes.

The site is built around what our engine can measure: win% over a game, the moment that decided a set, and clips rendered from replays without Dolphin. The redesign puts that at the centre through **recaps**: short sequences of full-screen cards, built to be screenshotted and shared. Every recap also has a **Table** view for anyone who just wants the numbers.

Success: a player finishes a set and the first thing they see is who won and how their rating moved, in a card worth sharing. Every page still feels like the same calm, credible site.

## Goals

- **A new visual identity ("Signal-led").** Chosen by the owner from mockups, kept under `.superpowers/brainstorm/` in the workspace.
  - Dark, data-first. Near-black background (#0a0c0e range), light text (#e9edf5), muted greys for secondary text.
  - **One orange accent** (#ff5a36), used sparingly for what matters: your rating change, the decisive moment, the primary action (QUEUE).
  - Type: a narrow bold display face for headlines and big numbers (Barlow Condensed, OFL; to be added under `assets/fonts`, it is not there yet). Monospace for small data labels. A plain sans for body text.
  - **The win% line is the signature element.** It appears on recap cards, on every set row (a small sparkline) and on rating-over-time charts.
  - No character art, emoji badges or busy dashboards.
- **Recaps at every scope:** game, set, bracket, ladder event and season.
  - **Length grows with the occasion:** about 3 cards for a game, 4–6 for a set, more for a bracket or season. These are the builder's call; tune them by feel.
  - **A set recap always opens with who won and the rating change** (owner's explicit choice). Later cards cover the decisive moment ("the comeback: 4%, down 2 stocks"), per-game win% lines, and notable facts. Each card holds one fact.
  - **Story / Table switch** on every recap. Table shows the same data as plain numbers.
  - **Shareable:** each card can be shared as an image, rendered by the server, so links posted to Discord and social sites unfurl to the real card.
- **The everyday pages in the calm form of the same look:** ladder leaderboard, queue, player profile, set, brackets, events, history, schedule, live/stream, account, admin, terms, privacy.
  - **Player profile:** opens with rating and the last change, then the rating line over the season. Recent set rows lead with W/L and score, a per-set win% sparkline and the rating change, plus a "Recap ▸" link.
  - **Leaderboard:** a plain ranked table with rating, last 10 and a trend sparkline. The viewer's own row is highlighted, and an orange QUEUE button sits in the top bar.

## Non-goals

- Changing the data model, ladder rules or API semantics. The redesign consumes existing data, plus new recap data (below).
- Video clips in the first version. Clips depend on the engine-playback work (our build as Slippi Launcher's playback Dolphin) and come later. Until then, a moment card shows the moment (chart, stocks, percentages) without video, and leaves room for the clip.
- A new front-end framework app or a rewrite of all pages in a SPA (approach 2, rejected).

## Anti-goals (a failure even if it works)

- Anything that looks like Spotify Wrapped's branding, or uses the word "Wrapped". The feature needs its own name, picked later with the owner; use a neutral working name in code.
- Showing a wrong win% chart. If our engine's re-simulation doesn't match a game, show a plainer card (score, stocks, damage) rather than a chart we can't stand behind.
- Loud everyday pages. Recaps are loud; tables, profiles and brackets stay quiet and fast.
- Player names, connect codes or real replays in committed fixtures; the repo is public.

## Constraints

- **Repo:** GurekamDhillon/melee-autobracket (PUBLIC, AGPL-3.0-or-later), branch `ladder`. Server pages are `crates/server/assets/pages/*.html` + `*.js`, sharing `assets/shell.html`, `site.css` and `site.js`. The server is Unix-only; build in WSL or on the Linux laptop.
- **Client support:** Slippi is the first-class client. Pages and recaps must not depend on which client played.
- **Win% and moments** come from our engine re-simulating each recorded game (the melee repo's engine and win% model). Re-simulation is best-effort for Slippi Dolphin games: most match, some don't (modded discs, extra codes). Every recap must degrade cleanly per game.
- **Performance:** pages should feel instant. The recap viewer works on phones (vertical cards, tap or swipe to advance) and desktop (keyboard arrows, click).
- **Accessibility:** text contrast meets WCAG AA on the dark background; charts have text equivalents (the Table view covers this for recaps).

## Approaches considered

1. **Restyle in place.** Swap the stylesheet, restyle pages, and add recap pages in plain HTML/SVG. Fastest, but recaps feel static and there are no share images.
2. **A new front-end app** on the existing API. Most polish, but a second codebase with its own build and deploy, and a rewrite of ~15 pages. Too heavy for the quiet pages.
3. **A mix (owner's choice).**
   - Restyle the everyday pages in place.
   - Build the recap viewer as one self-contained module with proper tap-through animation.
   - Render each recap card as an image on the server for sharing.
   - The quiet pages stay simple, the loud part gets real polish, and sharing works properly.

## Decided (by the owner)

- Approach 3.
- Signal-led look: dark and data-first, with Broadcast's narrow bold display type and a single orange accent. Mockups (the visual source of truth): `docs/superpowers/specs/2026-12-04-mockups/` — `recap-directions.html`, `recap-hybrid.html` (option 1, "Signal-led"), `calm-pages.html`.
- Recaps after games, sets, brackets, ladder events and seasons, each with a Table view.
- A set recap opens with who won and how your rating moved.
- The everyday pages use the calm form of the same look; the owner confirmed they "feel like the same site".

## Recap data (proposed; the builder may refine)

- **A recap is generated by the server per scope and stored:** an ordered list of cards, each with a type, its data and an optional chart series. This lets the viewer, the Table view and the share images all render from one source.
- **Per game:** winner, stocks and damage, duration, stage, characters. If re-simulation matched: a win% series (sampled, e.g. every 10 frames) and the decisive moment (the lowest win% the eventual winner recovered from, or the biggest swing).
- **Per set:** the game recaps, plus the rating before and after, the opponent, and the set's turning point.
- **Bracket, event and season recaps** aggregate set recaps: placement, best win, biggest upset, rating line, most-played opponent.
- **Card types to start with:** result + rating, comeback/turning point, per-game win% line, a stat fact, a summary card. Each type is defined once and rendered three ways: viewer, table rows and image.

## Left to the builder

- The exact card set per scope, and the copy on each card (plain, short, no puns).
- How share images are rendered on the server: an SVG template rasterised with a Rust library is the obvious fit, since the server is Rust. Also image size(s) and caching.
- The recap viewer's internals: framework-free JS module or a small dependency, animation details, swipe and keyboard handling, preloading.
- The page-by-page restyle: spacing scale, table styles, empty states, mobile layouts.
- How re-simulation results reach the server: a worker that runs our engine headless per recorded game and posts win% series and moments back. Coordinate with the melee repo's engine owners.
- A neutral working name for recaps in code and URLs until the owner names the feature.

## Calls made after the builder check (the designer's, not the owner's; correct freely)

- **Release order:** game and set recaps first; bracket, ladder-event and season recaps follow in a second release. Bracket recaps cover the existing autobracket tournaments too. Recaps are per player; an event or season also gets one public overview.
- **Timing:** a set recap is created the moment the set is rated, with the result and rating cards, so the player sees it straight away. Win% and moment cards are added when the re-simulation arrives. Recaps are stored with a version, and share images are re-rendered when the version changes.
- **Disputed, excluded or pending games** appear as such in the recap (a plain line, no chart, no moment card).
- **Replays and data:** the server keeps replays in `replay_dir`; new tables or columns (a new migration) are fine, including final damage per game. Backfill recaps for past sets whose replays are still on disk; otherwise forward only.
- **Privacy:** public recap pages and share images follow the player's existing privacy settings (anonymised players render anonymised). Share URLs use unguessable ids, not set ids.
- **Restyle scope:** the whole site, both page families. Replace the `--envoy-*` tokens globally; nothing keeps the old look.
- **Fonts:** bundle Barlow Condensed (display) plus one OFL monospace and one OFL sans, so the share-image rasteriser renders the same type as the site.
- **Dependencies:** new Rust crates for rasterising (resvg/tiny-skia or similar) are fine. Share images are cached on disk. The recap viewer and charts stay dependency-free JS.
- **Tests:** synthetic recap fixtures only (no real names or replays); route tests and card-JSON snapshots on the server; a visual review of the viewer and pages at 720p and 1080p with before/after crops.

## Win% source (owner, 2026-12-04)

- The owner decided that coach code may go into the autobracket repo. The win% model and moment detection come from the coach (private source) and move into this repo under AGPL-3.0-or-later, with our engine running each recorded game headless.
- Only the parts the recaps need move: the model, moment detection and their engine glue. The live in-game coach features stay where they are unless the owner says otherwise.
- The repo is public, so review the moved code before the first push (no player data, keys or private paths).

## Added 2026-12-04 (owner)

- **Win% added per player** is in release 1. Every swing in a game's win% line is credited to the player whose action caused it (a hit, a stock taken), so moment cards can say "your edgeguard: +31%". It uses the same model; no new training.
- **Model choice:** ship whichever of the two weight files scores better (log loss and calibration) on held-out games. The models were trained on Lunar Melee data, which the owner confirmed the terms allow; every page and image that shows win% carries the credit "Data from Lunar Melee (lunarmelee.com)".
- **Later projects, not release 1:** a danger meter (chance of losing the current stock soon), decision quality (compare a player's choice with what strong players do in that state), and the what-if engine.

## Home page and copy (owner, 2026-12-04)

- **Landing (`/`, signed out):** the "pitch first" layout: a headline area, one real recap as the proof, the three steps, then links to live sets, the ladder and the next bracket. Mockup: `2026-12-04-mockups/home-v2.html` (option B).
- **The first click in (and `/` when signed in):** the "live first" hub: a "your last set" strip, live sets with win% lines, tonight's biggest plays, the ladder's top 5. Mockup: same file, option A.
- **Copy:** the site shows data and labels only (names, numbers, nav and button labels, section labels). No tagline, explainer sentence, step description or other prose ships unless the owner approved that exact text. **Approved copy so far: none.** The mockups' sentences are placeholders. Build tasks leave copy slots empty or label-only.

## Recap layout and stream overlays (owner, 2026-12-04)

Mockups: `2026-12-04-mockups/recap-full.html` (cards, phone size) and `recap-desktop-obs.html` (desktop recap, five cards, overlays). The owner approved both ("looks great").

- **Desktop is the primary target.** On wide screens the recap shows one large card with arrows (and ← →), and the Table beside it, both at once. The Story/Table switch only appears on narrow screens.
- **Five panels per set recap:** Result; Turning point; Swings (your biggest and theirs on one panel); Games; Summary with the stats folded in. The stored card model may keep separate Swing and Fact cards. Grouping them into panels is a presentation step, shared by the viewer, the table and the images.
- **Stream overlays get first-class support.** Each is a separate URL a streamer adds in OBS as a browser source: transparent background, updated live from the server, nothing to install.
  - A, scorebug: names, ratings, set score.
  - B, live win% bar during a game.
  - C, swing pop-up for a few seconds after a big swing.
  - D, recap card between sets, auto-advancing.
- **Release 1 ships A, C (shown when a game's analysis lands, right after the game) and D.** B needs win% computed while the game is still being played, from the live spectate stream. That is release 2.

## Report a game (owner, 2026-12-04)

Each game on a recap has a small "Report" link, shown to signed-in players in that set only. It records a report for an admin to check (game, reporter, time) and changes nothing by itself: the rating stays, and the recap stays. One open report per player per game. Admins see the open reports in the existing admin view.

## Logo (owner, 2026-12-04)

Mockup: `2026-12-04-mockups/logo-options.html`. The owner liked A and B, and they combine:
- **Lockup:** B's bracket mark (a bracket line into an orange winner dot, single colour plus the accent) next to A's wordmark "MELEE.RS" with an orange full stop.
- **Wordmark alone (A):** where space is tight or a mark would be noise: the footer, share images, the stream overlays.
- **Favicon and app icon:** B's mark on a #12161b tile.
- **Retired:** the yellow star and burst mark and the "Autobracket" wordmark.
- **Site name:** "melee.rs", as shown in the approved mockups.

## Desktop recap, v2 (owner, 2026-12-04, supersedes the card-plus-table layout)

The owner rejected the card-plus-table layout as phone-shaped ("way better, rebuild it like that"). The replacement is the mockup `2026-12-04-mockups/recap-desktop-v2.html`.

At ≥ 1024 px:
- **Title row.** The result is the page title ("WON 2–1", then "vs <name>"). The rating, change and the viewer's low sit on the right.
- **Tabs** in place of story bars and arrows: Set, Turning point, Swings, Game 1…N, Table. The ← → keys step through the tabs.
- **Main area.** A wide landscape panel (the Set tab shows every game's win% line side by side, with the low point marked and the swing stretch highlighted). Beside it, a 380 px side column holds the turning point with its clip, the biggest swings, and the stats.
- **Below.** The full game table with Report links and the credit.

Below 1024 px, the existing story cards stay. The share PNGs keep the portrait card format.

All pages are desktop-first: the home page, ladder, brackets and players are designed for 1440–1920 first, with phone as the adaptation.
