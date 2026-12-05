# Site redesign and recaps (release 1) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Restyle the whole melee.rs site in the approved Signal-led look, and add game and set recaps (story cards with a table view, win% lines, shareable card images) for ladder sets.

**Architecture:**
- **Win% from the replay.** The coach's win% model (an MLP over Slippi post-frame state, `GMEVAL01` weights) moves into a new pure crate, `crates/winprob`. It reads per-frame state straight from the stored `.slp` through a new frame reader in `crates/replay`. No engine re-simulation is needed, because the model was trained on Slippi frame data.
- **Recaps in the server.** A recap is a versioned list of cards stored per (scope, subject, viewer account). It is built the moment a set is rated, and rebuilt when an in-process worker adds win% series.
- **Pages.** The viewer page renders cards from JSON. A server module renders the same cards to PNG (SVG template, rasterised with resvg) for sharing and link unfurls.

**Tech Stack:** Rust (axum, sqlx/SQLite, tokio), new crates `resvg` + `usvg` + `tiny-skia` (with fontdb), dependency-free JS and inline SVG on the pages.

**Spec:** `docs/superpowers/specs/2026-12-04-site-redesign-and-recaps-design.md` (approved 2026-12-04). Visual source of truth: `docs/superpowers/specs/2026-12-04-mockups/` (`recap-hybrid.html` option 1, `calm-pages.html`).

## Global Constraints

- Repo is PUBLIC (AGPL-3.0-or-later). No player names, connect codes, real replays or model weights in commits; fixtures are synthetic (`replay::testkit::SlpBuilder`).
- The win% weights (`GMEVAL01` file) are never committed. They are loaded from config `recaps.model_path`; with no path or a bad file, recaps simply have no win% cards.
- Palette: background `#0a0c0e`, raised surface `#12161b`, rule `#15191e`/`#1b1f24`, text `#e9edf5`, secondary `#8a93a6`, muted `#6b7480`, chart neutral `#3a4250`, accent `#ff5a36` (sparingly: your rating change, the decisive moment, the QUEUE button). No other hues.
- Type: Barlow Condensed 700 (headlines, big numbers), an OFL monospace (small data labels), an OFL sans (body). All are bundled, and the rasteriser uses TTF copies of the same faces.
- Copy: plain and short, no puns, never the word "Wrapped". The working name in code and URLs is "recap" (`/r/{share_id}`).
- A set recap always opens with the Result card: who won, the score, and the viewer's rating before → after with the delta.
- Never draw a win% line we can't stand behind: a game with no usable series shows a plain card (score, stocks, damage, stage), never an empty or zero chart.
- Text contrast WCAG AA on the dark background; honour `prefers-reduced-motion`.
- Builds: the server is Unix-only; build and test in WSL (`cargo test -p <crate>`), `-j 8` max, one build at a time on the PC.

## Review Focus

1. **A replay older than the frame-field floor, truncated, or a quit-out after a few seconds.** Expect a plain game card, with no panic and no chart. Test in Task 1 (`frames_rejects_pre_floor_version`) and Task 2 (`series_of_short_game_is_none`).
2. **A set rated while its replay file is missing on disk** (`store_replay` is best effort). Expect the recap to still show the Result card, and the game to be marked `unusable` with no retry loop. Test in Task 5 (`missing_replay_marks_unusable_once`).
3. **The model file absent or corrupt at startup.** Expect the server to start, log once, and build recaps without win% cards. Test in Task 5 (`no_model_builds_plain_recaps`).
4. **A player renames or is anonymised after the recap was built.** Expect public pages and new images to show the current name, because cards store account ids and names are resolved at render. Test in Task 4 (`names_resolve_at_render`).
5. **A guessed or stale share URL, a card index out of range, or ports other than 1 and 2** (e.g. ports 2 and 4). Expect a 404, not a 500, and win% that follows the right player. Tests in Task 6 (`unknown_share_and_bad_index_404`) and Task 2 (`series_follows_lower_port_any_ports`).

---

### Task 1: Per-frame state reader in `crates/replay`

**Files:**
- Modify: `crates/replay/src/events.rs` (extend `PostFrame` parsing), `crates/replay/src/lib.rs` (new public fn), `crates/replay/src/testkit.rs` (builder can set the new fields)
- Test: `crates/replay/src/lib.rs` tests module (existing pattern)

**Interfaces:**
- Produces:
  - `pub struct FrameState { pub frame: i32, pub stage: u16, pub p: [PlayerFrame; 2] }`, where index 0 is the lower port of the two players.
  - `pub struct PlayerFrame { pub port: u8, pub char_id: u8, pub action: u16, pub x: f32, pub y: f32, pub facing: f32, pub percent: f32, pub shield: f32, pub hitstun: f32, pub hitlag: f32, pub stocks: u8, pub airborne: bool, pub jumps: u8, pub self_vx: f32, pub self_vy: f32, pub attack_vx: f32, pub attack_vy: f32, pub ground_vx: f32, pub state_frame: f32, pub combo: u8 }`.
  - `pub fn frames(file: &[u8]) -> Result<Vec<FrameState>, FramesError>`, with leader frames only, one entry per frame where both players have an update.
  - `pub enum FramesError { Replay(ReplayError), NotOneVsOne, TooOld([u8; 4]) }`.
  - `pub const FRAMES_MIN_VERSION: [u8; 4] = [3, 8, 0, 0];` (hitlag is the newest field the model needs).
- Field offsets follow the Slippi spec's Post-Frame Update (`0x38`): action 0x8, x 0xA, y 0xE, facing 0x12, percent 0x16, shield 0x1A, stocks 0x21, state-frame 0x22, misc-AS/hitstun 0x2B (valid when the hitstun flag bit is set, else 0), airborne 0x2F, jumps remaining 0x32, self-air-vx 0x35, self-vy 0x39, attack-vx 0x3D, attack-vy 0x41, self-ground-vx 0x45, hitlag 0x49, combo count 0x24. Check each against slippi-js `slpReader.ts` before relying on it.

- [ ] **Step 1: Write the failing tests:** `frames_reads_fields_in_port_order` (a builder replay with ports 1 and 3; assert `p[0].port == 1`, `percent`, `stocks`, `action`, `x` round-trip), `frames_rejects_pre_floor_version` (version `[3,7,0,0]` gives `Err(FramesError::TooOld(_))`), `frames_rejects_doubles` (three players give `NotOneVsOne`), `frames_skips_follower_updates` (Nana frames are ignored).
- [ ] **Step 2: Run** `cargo test -p replay frames_` and expect a FAIL (`frames` not defined).
- [ ] **Step 3: Implement** the reader by reusing the event walk `parse` already does. Extend `testkit::SlpBuilder` with `frame_state(frame, port, PlayerFrame)` so tests can set every field.
- [ ] **Step 4: Run** `cargo test -p replay` and expect all PASS (the existing tests included).
- [ ] **Step 5: Commit** `replay: per-frame player state reader`.

### Task 2: `crates/winprob`: the win% model and decisive moment

**Files:**
- Create: `crates/winprob/Cargo.toml`, `crates/winprob/src/lib.rs` (API), `crates/winprob/src/model.rs` (the win% model), `crates/winprob/src/moment.rs`
- Modify: root `Cargo.toml` (workspace member and `winprob = { path = "crates/winprob" }`)
- Source to port (private repo, read-only): the private win% source. Port only the constants, `stage_bucket`, `encode_features`, `mirror_features`, `EvalModel::{load, from_bytes, eval_frame}` and the synthetic-model test helper. Do not port the overlay, ratings store, connect-code hashing, `ring`, or the live capture. Add the licence header the rest of this repo uses.

**Interfaces:**
- Consumes: `replay::{frames, FrameState, PlayerFrame}` (Task 1).
- Produces:
  - `pub struct WinProb` with `pub fn load(path: &Path) -> Result<WinProb, String>`, `pub fn from_bytes(b: &[u8]) -> Result<WinProb, String>` and `pub fn model_id(&self) -> String` (sha256 hex of the weights, first 12 chars).
  - `pub fn series(&self, frames: &[FrameState], every: usize) -> Option<Series>`.
  - `pub struct Series { pub lower_port: u8, pub points: Vec<(i32, f32)> }`, where `f32` is P(lower port wins) from the symmetric output `p_sym`. It is sampled every `every` frames, plus the last frame.
  - `pub struct Moment { pub frame: i32, pub p_winner: f32, pub stocks_behind: i8 }` and `pub fn decisive_moment(series: &Series, frames: &[FrameState], winner_port: u8) -> Option<Moment>`.
- `series` returns `None` when there are fewer than 600 frames (10 s) or when any sampled probability is non-finite.
- `decisive_moment` uses the eventual winner's lowest probability. It returns `None` unless that low is below 0.35, so a wire-to-wire win has no comeback card.

- [ ] **Step 1: Write the failing tests:**
  - `synthetic_model_parses_and_evaluates`: the ported synthetic `GMEVAL01` builder, `eval_frame` in [0,1].
  - `mirror_symmetry`: swapping players gives `1 - p` within 1e-4.
  - `series_samples_every_n_and_last`.
  - `series_of_short_game_is_none`: 300 frames.
  - `series_follows_lower_port_any_ports`: ports 2 and 4, so `lower_port == 2`.
  - `moment_none_for_wire_to_wire`.
  - `moment_finds_lowest_point_and_stocks_behind`: a hand-built series dipping to 0.04 while 2 stocks down gives `p_winner ≈ 0.04`, `stocks_behind == 2`.
  - `golden_matches_coach`: skipped unless `WINPROB_MODEL` and `WINPROB_GOLDEN` are set; the same tolerances as the coach test (1e-4).
- [ ] **Step 2: Run** `cargo test -p winprob` and expect a FAIL.
- [ ] **Step 3: Implement** by porting the code verbatim where it is pure. `PlayerFrame` maps to the coach's `PlayerRaw` (`airborne` to 0/1, the velocities to `svx/svy/atkx/atky/grx`, `state_frame` to `sframe`).
- [ ] **Step 4: Run** `cargo test -p winprob` and expect a PASS (golden skipped). If the owner's weights are installed locally, run with `WINPROB_MODEL=… WINPROB_GOLDEN=…` and expect the golden test to PASS.
- [ ] **Step 5: Commit** `winprob: win% model and decisive moment (from the coach)`.

### Task 3: Schema for recaps and win%

**Files:**
- Create: `crates/server/migrations/0009_recaps.sql`
- Modify: `crates/server/src/ladder/ingest.rs` (store final damage), `crates/server/tests/migrations.rs`

**Interfaces:**
- Produces these tables and columns:
  - `ladder_games` gains `damage_a REAL NULL, damage_b REAL NULL`, filled from `ReplayFacts.finals` on insert.
  - `recaps (id INTEGER PK, share_id TEXT NOT NULL UNIQUE, scope TEXT NOT NULL CHECK (scope IN ('game','set')), subject_id INTEGER NOT NULL, account_id INTEGER NOT NULL, version INTEGER NOT NULL, cards_json TEXT NOT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, UNIQUE (scope, subject_id, account_id))`.
  - `game_winprob (game_id INTEGER PRIMARY KEY, state TEXT NOT NULL CHECK (state IN ('done','unusable')), reason TEXT NULL, model_id TEXT NULL, series_json TEXT NULL, moment_json TEXT NULL, at INTEGER NOT NULL)`. A game with no row is waiting.

- [ ] **Step 1: Write the failing tests:** `migration_0009_applies_on_0008_db` (the existing migration-test pattern) and `ingest_stores_final_damage` (in `tests/ladder.rs`, a builder replay with final percents 37.0 and 112.0).
- [ ] **Step 2: Run** `cargo test -p server --test migrations --test ladder` and expect a FAIL.
- [ ] **Step 3: Implement** the migration and the two new ingest binds.
- [ ] **Step 4: Run** the same command and expect a PASS. Then run the full `cargo test -p server` and expect it to stay green.
- [ ] **Step 5: Commit** `server: recap and win% tables; final damage per game`.

### Task 4: Recap builder (cards)

**Files:**
- Create: `crates/server/src/recap/mod.rs` (types and build), `crates/server/src/recap/cards.rs`
- Modify: `crates/server/src/lib.rs` (`mod recap`), `crates/server/src/ladder/rating.rs` (call the builder after the rating-history inserts, in the same transaction)
- Test: `crates/server/tests/recaps.rs`

**Interfaces:**
- Consumes: the `game_winprob` and `ladder_*` tables (Task 3); `winprob::{Series, Moment}` JSON shapes (Task 2, serde derive added there).
- Produces:
  - `#[serde(tag = "type", rename_all = "snake_case")] pub enum Card`:
    - `Result { won: bool, score: [u8; 2], opponent: i64, rating_before: f64, rating_after: f64, set_series: Option<Vec<f32>> }`
    - `Turning { game_no: i64, frame: i32, p_winner: f32, stocks_behind: i8, viewer_won_game: bool }`
    - `Game { game_no: i64, state: String, stage: i64, chars: [i64; 2], stocks: [Option<i64>; 2], damage: [Option<f64>; 2], winner_side: Option<i64>, series: Option<Vec<(i32, f32)>> }`, with `series` oriented to the viewer.
    - `Fact { label: String, value: String }`
    - `Summary { won: bool, score: [u8; 2], rating_after: f64, delta: f64 }`
  - `pub struct Recap { pub share_id: String, pub version: i64, pub viewer: i64, pub cards: Vec<Card> }`
  - `pub async fn build_set_recaps(conn: &mut SqliteConnection, set_id: i64, now: i64) -> Result<(), sqlx::Error>`: upserts one recap per player and increments the version; `share_id` is 16 random bytes as hex, kept across rebuilds.
  - `pub async fn load(conn, share_id: &str) -> Result<Option<Recap>, sqlx::Error>`
  - `pub async fn names(conn, ids: &[i64]) -> Result<HashMap<i64, String>, sqlx::Error>` via `ladder::display_name`.
- Card order for a set: Result, then Turning (only if any counted game has a `Moment` where the viewer was the winner, taking the lowest), then one Game per game in `game_no` order (counted, excluded, disputed; pending games are skipped), then at most 2 Facts (pick from: longest game, most damage taken in a won game, stage record), then Summary. Game recaps (scope `game`) are Release 2 and get no builder now.

- [ ] **Step 1: Write the failing tests:**
  - `result_card_always_first`
  - `turning_only_when_viewer_came_back`
  - `excluded_game_is_plain_without_series`
  - `series_oriented_to_viewer`: the viewer is the higher port, so the points are `1 - p`.
  - `rebuild_bumps_version_keeps_share_id`
  - `names_resolve_at_render`: cards hold ids; a rename changes `names()` output, not `cards_json`.
  - `rating_a_set_creates_two_recaps`: through the existing rating path.
- [ ] **Step 2: Run** `cargo test -p server --test recaps` and expect a FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the tests and expect a PASS, then the full `cargo test -p server`.
- [ ] **Step 5: Commit** `server: set recaps built when a set is rated`.

### Task 5: Win% worker

**Files:**
- Create: `crates/server/src/recap/worker.rs`
- Modify: `crates/server/src/config.rs` (`[recaps] model_path: Option<PathBuf>`, `every_frames: usize = 10`), `crates/server/src/main.rs` or wherever `verify_worker` is spawned (spawn alongside), `docs/ladder.md` (a config section)
- Test: `crates/server/tests/recaps.rs`

**Interfaces:**
- Consumes: `winprob::WinProb` (Task 2), `replay::frames` (Task 1), `recap::build_set_recaps` (Task 4).
- Produces:
  - `pub async fn run(state: AppState, model: Option<Arc<WinProb>>)`
  - `pub async fn step(state: &AppState, model: &WinProb, now: i64) -> Result<usize, String>`, which processes up to 20 waiting counted games per call, oldest first.
- Per game: read `<replay_dir>/ladder/<set_id>/<replay_sha256>.slp`.
  - Missing file, `FramesError` or `None` series: write `unusable` with a reason.
  - Otherwise: write `done` with the series and moment, then call `build_set_recaps` for the set.
  - Each game runs inside `spawn_blocking` for the CPU part.
- With `model_path` unset or a model that fails to load, log once at warn and never call `step`.
- Past games with replays on disk get processed by the same loop; that is the backfill.

- [ ] **Step 1: Write the failing tests:** `step_writes_series_and_rebuilds` (a synthetic model plus a builder replay on disk; the recap version goes up and the Game card has a series), `missing_replay_marks_unusable_once` (a second `step` processes 0), `no_model_builds_plain_recaps`.
- [ ] **Step 2: Run** them and expect a FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** them and expect a PASS, plus the full server tests.
- [ ] **Step 5: Commit** `server: win% worker for recorded ladder games`.

### Task 6: Recap routes, viewer page and link unfurls

**Files:**
- Create: `crates/server/assets/pages/recap.html`, `crates/server/assets/pages/recap.js`
- Modify: `crates/server/src/routes/view.rs` (a `SOURCES` entry; `page_with_head(name, extra_head: &str)` inserts escaped `<meta>` tags before `</head>`, applied after CSP hashing, so the hashes are unaffected), `crates/server/src/ladder/routes.rs` (routes)
- Test: `crates/server/tests/recaps.rs`, `crates/server/tests/view.rs`

**Interfaces:**
- Consumes: `recap::{load, names}` (Task 4); `render_card_png` (Task 7) only through the URL.
- Produces:
  - `GET /r/{share_id}` returns the page, with `og:title` "{name} beat {name} {a}–{b}" (or "lost to"), `og:image` = `/r/{share_id}/0.png?v={version}`, `twitter:card=summary_large_image`.
  - `GET /ladder/api/recaps/{share_id}` returns `{ version, viewer, names: {id: name}, cards: [...] }`.
  - The viewer page:
    - progress bars along the top;
    - tap, click or swipe, or ←/→ to move;
    - a Story/Table switch, kept in `?view=table`;
    - each card drawn as inline SVG to match `recap-hybrid.html` option 1;
    - a "Share" button that copies the URL and offers the current card's PNG;
    - transitions under 200 ms that turn off under reduced motion.
  - The Table view is a plain `<table>`: one row per game (no., stage, characters, stocks, damage, winner, the low win% if any) and a rating row.
- [ ] **Step 1: Write the failing tests:** `recap_page_has_og_tags`, `recap_api_returns_cards_and_names`, `unknown_share_and_bad_index_404` (an unknown id at both routes; a card index past the end on the PNG route gives 404), `recap_page_csp_still_hash_pinned`.
- [ ] **Step 2: Run** them and expect a FAIL.
- [ ] **Step 3: Implement** the routes and the page. Ladder-off servers return 404 as the other ladder routes do (`cfg(&state)?`).
- [ ] **Step 4: Run** them and expect a PASS. Then do a manual check with a local dev server and fixture data, viewing the story and table at 390×844, 1280×720 and 1920×1080.
- [ ] **Step 5: Commit** `server: recap viewer and share links`.

### Task 7: Share images

**Files:**
- Create: `crates/server/src/recap/image.rs`, `crates/server/assets/fonts/raster/*.ttf` (with their OFL texts)
- Modify: `crates/server/Cargo.toml` and the root `Cargo.toml` (`resvg`, `usvg`, `tiny-skia` workspace deps), `crates/server/src/config.rs` (`recaps.image_cache_dir`, default `<data dir>/recap-img`), `crates/server/src/ladder/routes.rs`
- Test: `crates/server/tests/recaps.rs`

**Interfaces:**
- Consumes: `Card`, `names` (Task 4).
- Produces:
  - `pub fn card_svg(card: &Card, names: &HashMap<i64, String>, size: ImageSize) -> String`
  - `pub fn render_png(svg: &str) -> Result<Vec<u8>, String>`
  - `pub enum ImageSize { Story /* 1080×1350 */, Unfurl /* 1200×630 */ }`
  - Route `GET /r/{share_id}/{idx}.png` (`?size=unfurl` for 1200×630) serves PNGs cached on disk as `{share_id}-{version}-{idx}-{size}.png`. A new version means a new file; old files are deleted on the next write for that share id. Headers: `image/png`, `Cache-Control: public, max-age=300`.
- The fontdb is loaded only from the embedded TTFs, with no system fonts, so output is identical on every host.

- [ ] **Step 1: Write the failing tests:** `story_png_is_1080x1350` (decode the header bytes), `unfurl_png_is_1200x630`, `svg_contains_score_and_delta` (the Result card SVG has "2–1" and "+18"), `same_card_same_bytes` (deterministic), `cached_file_reused_until_version_changes`.
- [ ] **Step 2: Run** them and expect a FAIL.
- [ ] **Step 3: Implement.** The layouts mirror the viewer: the same palette, the orange rating bar on the Result card, and the win% line drawn as an SVG `polyline`.
- [ ] **Step 4: Run** them and expect a PASS. Open three rendered PNGs (Result, Turning, plain Game) and compare them side by side with the mockup.
- [ ] **Step 5: Commit** `server: recap card images for sharing`.

### Task 8: Design tokens, fonts and the shell

**Files:**
- Modify: `crates/server/assets/site.css` (replace every `--envoy-*` token with the new `--c-*` tokens and update all uses), `crates/server/assets/shell.html` (the top bar from `calm-pages.html`: wordmark "MELEE.RS", Ladder · Brackets · Players, an orange QUEUE button when the ladder is on), `crates/server/src/routes/view.rs` (`FONTS` list), `crates/server/assets/fonts/` (add the woff2 files for Barlow Condensed 700, the mono and the sans, with OFL texts; drop `bricolage-grotesque-800` and `autobracket-text-700` once nothing references them)
- Create: `crates/server/assets/site.js`: `AB.spark(points, opts) -> SVGElement` (a shared sparkline helper used by Tasks 6, 9 and 10)
- Test: `crates/server/tests/view.rs`

**Interfaces:**
- Produces:
  - CSS tokens: `--c-bg --c-raised --c-rule --c-text --c-text-2 --c-muted --c-chart --c-accent`.
  - Classes: `.t-display` (Barlow), `.t-mono`, `.badge-w` (accent fill) / `.badge-l` (outline), `.delta-up` (accent) / `.delta-down` (secondary).
  - `AB.spark`.
- [ ] **Step 1: Write the failing tests:** `no_envoy_tokens_left` (the assembled CSS has no `envoy`), `every_font_url_is_served` (each `url(/assets/fonts/…)` in the CSS resolves with 200).
- [ ] **Step 2: Run** them and expect a FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the full `cargo test -p server` and expect a PASS. Take before/after screenshots of home and ladder at 1280×720 and 1920×1080.
- [ ] **Step 5: Commit** `site: Signal look, tokens, fonts and top bar`.

### Task 9: The ladder pages

**Files:**
- Modify: `crates/server/assets/pages/{ladder,ladder-player,ladder-set,ladder-queue}.{html,js}`, `crates/server/src/ladder/routes.rs` (add `share_id` to the set and player API rows for the viewer's recaps, plus the `rating_history` points on the player API)
- Test: `crates/server/tests/ladder.rs`

**Interfaces:**
- Consumes: `AB.spark` and the tokens (Task 8); `recaps.share_id` (Task 4).
- Produces:
  - The leaderboard matches `calm-pages.html` left: rank, player, rating, last 10, a trend sparkline, and the viewer's row raised with the delta in accent.
  - The player page matches `calm-pages.html` right: the rating and "±N last set", the season rating line, and recent sets with a W/L badge, a per-set win% sparkline when it exists, the delta, and "Recap ▸".
  - The set page leads with the same Result layout as the first recap card, then the game rows and a "Recap ▸" link.
- [ ] **Step 1: Write the failing tests:** `player_api_includes_rating_history_and_share_ids`, `set_api_includes_share_id_for_each_player`.
- [ ] **Step 2: Run** them and expect a FAIL.
- [ ] **Step 3: Implement** the API fields and restyle the four pages.
- [ ] **Step 4: Run** the tests and expect a PASS. Take before/after crops of each page at 720p and 1080p.
- [ ] **Step 5: Commit** `site: ladder pages in the calm Signal form with recap links`.

### Task 10: The remaining pages, docs and the pre-push audit

**Files:**
- Modify: `crates/server/assets/pages/{home,event,history,players,player,schedule,live,stream,account,admin,privacy,terms}.{html,js}` (restyle only, no data changes), `docs/ladder.md` (the Recaps section: what they are, the config keys, the weights-file note), `docs/ladder-status.md`
- Test: `crates/server/tests/view.rs`

- [ ] **Step 1: Write the failing test:** `every_page_assembles_and_uses_new_tokens` (each `SOURCES` page assembles and its body uses no class removed in Task 8).
- [ ] **Step 2: Run** it and expect a FAIL.
- [ ] **Step 3: Restyle** the pages. The bracket view keeps its tree but takes the tokens; tables follow the leaderboard's table style.
- [ ] **Step 4: Run** the full `cargo test --workspace` in WSL and expect a PASS. Take before/after crops of every page at 720p and 1080p for the owner.
- [ ] **Step 5: Audit before any push.** Run `git diff origin/ladder...HEAD` and grep for connect-code patterns (`[A-Z]{2,8}#[0-9]{1,4}`), `.slp`/`.bin` files, absolute user paths, keys and the word "Wrapped". Expect nothing. Do not push: the owner decides.
- [ ] **Step 6: Commit** `site: restyle the remaining pages; recap docs`.
