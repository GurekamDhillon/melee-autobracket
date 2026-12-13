# Connected moments Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** One shared moment library in `stats_engine` (10 types, per-type ranking, variety picker) used by the highlight picker, recaps, stream labels and Moonwalk; plus the opt-out, anonymised, deduplicated Moonwalk replay collection with its caps, and the "Save my replays" setting on the site and in the game.

**Architecture:** `stats_engine::moments` holds the detectors, the `Cdf` table and the picker; `stats_engine::corpus` holds the shared filter and identity key (browser and server compute the same key). The server gains `corpus/` (anonymiser, store, routes) and switches its pickers to the library. The Moonwalk page gets the notice, the checkbox and the upload loop; the wasm gains `mw_moments` and `mw_corpus_key`. The game's LADDER page gets the "Save my replays" row, synced to the account through a bearer-token route.

**Tech Stack:** Rust (axum, sqlx/SQLite, wasm32 `extern "C"` exports), plain JS pages, `slpz` crate (MIT/Apache) for storage, egui-free in-game overlay rows in the game repo.

**Spec:** `docs/superpowers/specs/2026-12-12-connected-moments-design.md` (including "Owner answers (Dec 12, all approved)").

## Global Constraints

- Build with `cargo ... -j 4` and `CARGO_TARGET_DIR=E:\Projects\Melee Workspace\_build\agents\moments\target` (game repo: `...\_build\agents\moments\game-target`). Pause heavy builds while `melee-combo.exe` runs.
- Caps: 3 moments per set, 2 per game; clip cap `clips::CAP`.
- Type labels exactly: Edgeguard, Zero to death, Spike, Signature kill, Read, Comeback, Clutch, Four stock, Survival, Recovery.
- Approved copy, verbatim: notice "Your replays are saved to melee.rs to improve rankings and highlights for everyone. Names and connect codes are removed first."; checkbox "Analyse only, don't upload"; Settings row "Save my replays" with the line "Saved replays improve rankings and highlights. Names and connect codes are removed first."
- Any other new sentence: a marked placeholder (`<!-- DRAFT: needs owner OK -->` / `// DRAFT`) and listed in `DRAFT-STRINGS.md`.
- Corpus: cap 40 GB (stop at 90% of it), intake stops below 20 GB free disk; body cap 8 MB per game; signed-out per IP 2,000 games and 3 GB per day, 20 concurrent; signed-in 10,000 games per day; the key check rate-limited separately.
- Filter: 1v1 not teams, vanilla (`has_gecko` false), Slippi ≥ 3.0.0, no CPU, ≥ 60 s of play (3,600 frames).
- Never store the original `.slp`, a display name, a connect code or a uid; never delete stored games to make room.
- "Save my replays" Off covers every source (Moonwalk uploads and ladder/bracket replays). A signed-in player with it Off starts Moonwalk with "Analyse only" ticked. Signed-out choice in `localStorage` only.
- No win% weights in the public page's ranking: Moonwalk ranks comebacks by stock deficit.
- One setting per use, never a master switch. No push, no deploy, no live services; fixtures synthetic (`replay::testkit`, `stats_engine::testkit`).

## Review Focus

1. A replay whose Game Start is shorter than the name/code blocks (pre-3.9 files): the anonymiser must not panic or write out of bounds; it blanks what exists. (Task 7 test `anonymise_short_game_start_is_safe`.)
2. A file uploaded under a key it does not hash to (or a second upload of a stored key): refused, nothing stored twice. (Task 9 tests.)
3. Disk floor reached mid-day: intake answers `full` and the page skips quietly; nothing is deleted. (Task 8/9 tests `full_when_below_free_floor`.)
4. A game with no kill at all, or ended by LRAS: detectors return no comeback/clutch/four-stock (there is no winner). (Task 3 test `no_winner_no_result_moments`.)
5. Overlapping moments of one game (an edgeguard that is also a spike): the picker keeps one clip per span. (Task 4 test `overlaps_keep_the_better`.)

---

### Task 1: Moment types and stage geometry

**Files:** Create `crates/stats_engine/src/moments/mod.rs`; modify `crates/stats_engine/src/lib.rs`.

**Interfaces — Produces:**
- `pub enum Kind { Edgeguard, ZeroToDeath, Spike, Signature, Read, Comeback, Clutch, FourStock, Survival, Recovery }` with `Kind::ALL: [Kind; 10]`, `fn label(self) -> &'static str` (the owner's labels), `fn key(self) -> &'static str` (snake_case, for JSON/DB), `fn from_key(&str) -> Option<Kind>`, `fn window(self) -> (i32, i32)` (lead, tail).
- `pub struct Moment { kind, from: i32, to: i32, focus: i32, by_port: u8, raw: f32 }` (Serialize).
- `pub struct GameInfo { start_stocks: u8, winner_port: Option<u8> }`.
- `pub fn stage_edge(stage: u16) -> f32` (table moved from `highlights/pick.rs`), `pub fn offstage(p: &PlayerFrame, stage: u16) -> bool`.

- [ ] Tests: `labels_are_the_owners` (all 10 labels exact), `keys_round_trip`, `offstage_uses_edge_plus_five`.
- [ ] Implement; windows: edgeguard/spike (60, 40), zero-to-death (45, 40), comeback (0, 0, span capped at 480), survival (90, 60), others (60, 40).
- [ ] `cargo test -p stats_engine moments` passes; commit.

### Task 2: Kill detectors (edgeguard, zero to death, spike, signature kill)

**Files:** Create `crates/stats_engine/src/moments/kills.rs`, `crates/stats_engine/src/moments/signature.json`.

**Interfaces — Consumes:** Task 1, `conversions()`, `moves::` action→move mapping. **Produces:** `pub(crate) fn edgeguards/zero_to_deaths/spikes/signatures(frames, convs, models) -> Vec<Moment>`.

- [ ] Tests on hand-built `FrameState` vectors (helper `game()` in `moments/test_util.rs`): `edgeguard_offstage_kill_with_no_regain` (and the negative: victim lands onstage before the stock drop), `zero_to_death_from_zero_percent` (start ≤ 5, kill), `zero_to_death_not_from_twenty`, `spike_on_downward_hit`, `shine_spike_counts`, `signature_needs_a_listed_move`.
- [ ] Implement per spec table. `raw`: edgeguard = 1 − victim percent/200 clamped (low-% gimps rank higher) or `1 − P(kill)` with the punish model; zero-to-death = `1 − P(kill)` at the start with the punish model, else hits/10 capped at 1; spike = victim's |attack_vy|; signature = 1 − kill percent/200. Stage spike rule is not built (spec: needs fixture tuning).
- [ ] Commit.

### Task 3: Game-shape detectors and `find`

**Files:** Create `crates/stats_engine/src/moments/game.rs`; modify `moments/mod.rs`.

**Interfaces — Produces:** `pub fn find(frames: &[FrameState], models: &Models, series: Option<&Series>, info: &GameInfo) -> Vec<Moment>` (sorted by `from`).

- [ ] Tests: `read_after_missed_tech`, `comeback_from_two_stocks_down`, `comeback_by_winprob_floor` (series low < 0.35), `clutch_last_stock_higher_percent`, `four_stock_whole_game`, `survival_with_constant_danger` (testkit `constant_danger(5.0)`), `recovery_without_jumps_under_attack`, `no_winner_no_result_moments`.
- [ ] Implement. `raw`: read = 1 − kill%/200; comeback = stock deficit (+ (0.35 − low) when a series is given); clutch = winner's percent deficit / 100; four stock = 1; survival = danger peak; recovery = depth below ledge / 100.
- [ ] Commit.

### Task 4: Ranking table, picker and `moment_dist`

**Files:** Create `crates/stats_engine/src/moments/rank.rs`, `crates/stats_engine/examples/moment_dist.rs`.

**Interfaces — Produces:** `pub struct Cdf { version: String, kinds: BTreeMap<String, Vec<f32>> }` with `from_json(&[u8]) -> Result<Cdf, String>`, `to_json()`, `fn build(samples: &BTreeMap<Kind, Vec<f32>>, points: usize) -> Cdf`; `pub fn rank(m: &Moment, cdf: &Cdf) -> f32` (fraction of the sample ≤ raw; a kind without data ranks 1.0); `pub struct Ranked { game: i64, moment: Moment, pct: f32 }`; `pub struct Caps { per_set: usize, per_game: usize, floor: f32 }` (`Caps::SET` = 3/2/0.90); `pub fn pick(Vec<Ranked>, Caps) -> Vec<Ranked>`.

- [ ] Tests: `rank_is_percentile_within_kind`, `pick_takes_every_kind_before_a_second` (variety), `pick_caps_three_per_set_two_per_game`, `overlaps_keep_the_better`, `below_floor_dropped`.
- [ ] `moment_dist <folder> [max=200] > moments_cdf.json`: runs `find` over sampled `.slp` files, prints the table (no data shipped).
- [ ] Commit.

### Task 5: Highlight picker on the library

**Files:** Modify `crates/server/src/highlights/pick.rs`; migration `crates/server/migrations/0048_moments.sql` (`ALTER TABLE highlights ADD COLUMN moment_kind TEXT`); config `[models] moments_cdf` path (optional) loaded into state.

- [ ] Update tests: the punish fixture's offstage combo kill is picked as an `edgeguard` with window lead 60 / tail 40; a set picks ≤ 3, ≤ 2 per game; `MIN_SCORE` replaced by `Caps::SET.floor` on percentile.
- [ ] Replace `punishes/score/top` with `moments::find` + `rank` + `pick`; store `kind = auto_kill` for kill moments, `auto_swing` otherwise, and `moment_kind`.
- [ ] `cargo test -p autobracket-server highlights` passes; commit.

### Task 6: Recap comeback and stream labels

**Files:** Modify `crates/server/src/recap/worker.rs`, `crates/server/src/live_stats.rs`.

- [ ] Test: recap worker's comeback still gives `decisive_moment` JSON shape, now from the library's comeback (frame of the low point, `p_winner`, `stocks_behind`).
- [ ] Live stats: each finished game's lines carry `"moments": ["edgeguard", …]` (kind keys only, as labels).
- [ ] Commit.

### Task 7: Shared corpus filter, identity key and anonymiser

**Files:** Create `crates/stats_engine/src/corpus.rs`; create `crates/server/src/corpus/anon.rs`, `crates/server/src/corpus/mod.rs`.

**Interfaces — Produces:** `stats_engine::corpus::{eligible(&ReplayFacts) -> Result<(), &'static str>, identity_key(&ReplayFacts, start_at: Option<&str>) -> String /* sha256 hex */}`; `server::corpus::anon::anonymise(file: &[u8], bucket: &str) -> Result<Vec<u8>, String>`.

- [ ] Tests: `eligible_refuses_teams_cpu_gecko_old_short`, `key_uses_match_id_when_present`, `key_same_for_both_players_copies` (same seed/time, codes either order), `anonymise_blanks_names_codes_uids_and_metadata` (parse back: `online` empty strings, `codes` empty, metadata only `{lastFrame, playedOn: "melee.rs", skill}`), `anonymise_short_game_start_is_safe`, `anonymised_frames_unchanged`.
- [ ] Commit.

### Task 8: Corpus store with caps

**Files:** `crates/server/src/corpus/store.rs`; migration `0048_moments.sql` adds `corpus_games(key TEXT PRIMARY KEY, bytes INTEGER, bucket TEXT, stored_at INTEGER)` and `corpus_owners(account_id, key, PRIMARY KEY(account_id, key))`; config `[corpus] dir, cap_bytes = 40_000_000_000, min_free_bytes = 20_000_000_000`, disabled when `dir` absent.

**Interfaces — Produces:** `Store::{has(keys) -> Vec<String>, full(&self) -> bool, put(key, slpz bytes, bucket, owner: Option<i64>)}`; free-disk probe `fn free_bytes(dir) -> Option<u64>` (unix `statvfs`, Windows `GetDiskFreeSpaceExW` via a tiny extern; a test override in config `free_override`).

- [ ] Tests: `full_at_ninety_percent_of_cap`, `full_when_below_free_floor`, `put_is_idempotent`, `stored_file_is_slpz_and_decompresses`.
- [ ] Commit.

### Task 9: Corpus routes and limits

**Files:** `crates/server/src/corpus/routes.rs`; router merge.

**Interfaces — Produces:** `POST /v1/corpus/keys {keys: [hex]}` (≤ 500) → `{have: [...], full: bool, upload: bool}`; `POST /v1/corpus/games` raw body ≤ 8 MB, header `x-corpus-key` → 201 stored / 200 `known` / 503 `full` / 400 `filter` / 400 `key_mismatch` / 403 `opted_out` / 429 `rate`.

- [ ] Tests (local server, temp dir): `stores_once_and_dedups`, `wrong_key_refused`, `filtered_game_refused`, `opted_out_account_refused`, `signed_in_upload_gets_owner_row`, `signed_out_daily_games_cap`, `oversize_body_refused`, `full_when_below_free_floor`.
- [ ] Commit.

### Task 10: "Save my replays" on the site

**Files:** migration adds `accounts.save_replays INTEGER NOT NULL DEFAULT 1`; `routes/account.rs` SETTINGS; `assets/pages/account.html` row (label + approved line); `/ladder/api/me/save-replays` GET/POST for the game (LadderUser); corpus helper `corpus::allowed_accounts` used by any ladder/bracket corpus export.

- [ ] Tests: account settings tests include `save_replays` default on; the bearer route reads and writes the same column; the approved line is in `copy_rule::LABELS`.
- [ ] Commit.

### Task 11: Moonwalk: notice, checkbox, uploads, moments

**Files:** `stats_engine/src/wasm_mw.rs` (`mw_moments(code, code_len)`, `mw_corpus_key(index)` → JSON `{key, eligible}`), `assets/pages/moonwalk.html`, `assets/pages/moonwalk.js`, new `assets/pages/moonwalk-upload.js` (pure queue logic), test `tests/moonwalk_upload.mjs` + runner.

- [ ] Tests: wasm `mw_moments_lists_best_per_kind`; mjs: `checkbox_skips_upload`, `known_keys_not_sent`, `full_stops_quietly`, `opted_out_account_prefills_analyse_only`, `signed_out_choice_in_local_storage`.
- [ ] Commit.

### Task 12 (game repo): "Save my replays" row

**Files (worktree `worktrees/save-replays`, branch `port/save-my-replays`):** `rust/melee/src/settings_overlay.rs` LADDER page row `save_my_replays` (toggle, default On, help = approved line); `rust/melee_ladder/src/api.rs` `save_replays_path()` + request builder; the ladder thread pushes the value on change when signed in.

- [ ] Tests: row present with exact label/help, default on; api path/body pure test.
- [ ] Commit.
