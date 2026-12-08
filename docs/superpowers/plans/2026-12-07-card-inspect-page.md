# Card Inspect Page Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Every card in the binder opens a public page at its own address, with the card turning in the pack opener's 3D renderer and its details beside it as labels and numbers; a moment card's page also plays a real-footage clip of its moment, which the owner's GPU renders from the game's replay.

**Architecture:** On the server (this repo), `src/card_view.rs` answers the page and its JSON, and `src/clips.rs` keeps a `card_clips` job table for moment cards (queue, sweep, worker claim and upload API behind a new worker key kind, and visibility-checked serving with Range support). On the browser side, a small `card-view.js` module in `assets/pack/b/` reuses `renderer.js`'s card material and the wasm card mesh to show one card, and `assets/pages/card.*` is the page. In the workspace repo, `tools/clips/card_clip_worker.py` claims jobs and drives the pinned `melee.exe clip --from --to` (NVENC) at below-normal priority, pausing whenever owner-play holds the lock.

**Tech Stack:** Rust (axum 0.8, sqlx/SQLite, tower-http 0.6 `fs`), vanilla JS + vendored three.js 0.187, Node for JS checks; Python 3 (stdlib only) for the worker, pytest; `melee.exe clip` (h264_nvenc), ffmpeg/ffprobe.

**Spec:** `docs/superpowers/specs/2026-12-07-card-inspect-page-design.md`. Its last section, "Calls made after the builder check", wins over earlier text. Its final bullet supersedes the rest: **clips are for moment cards only**, and move/whiff grants record no source event.

## Global Constraints

- Copy: labels and numbers only. No sentence of site copy goes in without the owner's OK. Any new 3+-word string must be in `tests/common/copy_rule.rs` `LABELS` with the owner's OK noted. The "what it means" lines stay empty stubs.
- Worker yields: below-normal priority; backs off whenever a live stream on the same machine drops frames (the stream always wins); moment clips before any full-game render.
- Rendering: GPU + NVENC (`h264_nvenc`) only. Never CPU or software rendering. Without an NVIDIA GPU and NVENC, fail loudly. No rented GPU (Hostinger).
- Rollout: staging (bracket.gsd.sh) first; production later, with the rest.
- Clip format: 1280×720, 60 fps, h264 (NVENC).
- Clip window: from 60 frames (~1 s) before the moment's move starts to 90 frames (~1.5 s) after its kill hit (the combo's last hit), capped at 480 frames (8 s) and clamped to the game's frames (`-123 .. last_frame`).
- Clip audio: game sound effects on, music off (`--music off`).
- Clip playback: autoplays muted (`muted autoplay playsinline loop`), with an "Unmute" button.
- Visibility: the page is always public. If either player of the moment's game has `recaps_public = 0`, an outsider gets no clip (API `clip.state = "none"`, clip URL 404) and no source block. Both of the set's players see everything. This is the rule of `ladder/routes.rs` `recap_privacy`/`recap_visible` (~L1406–1434) and `frames` (~L148).
- "Copies owned" (`owned`) appears only for a signed-in viewer who holds the card.
- Workers (multi-machine): every claim advertises `slots` and `caps`; leases last 120 s and are extended by a heartbeat every ~30 s; uploads are idempotent by sha (a second upload for a finished job is dropped); organisers see connected workers (`clips workers`).
- Auth: clip workers use a worker key (new kind, `clip_worker_keys`, issued by the admin CLI). Never the organiser key, and an organiser signature is never accepted on worker routes.
- Engine: the worker uses the pinned engine build named in its config (exe path + sha256), never a lane build. A `not_exact` clip is retried once per new engine build.
- Worker: below-normal priority; pauses (and stops a running render) while `scratch/.light-run.lock/owner` holds `owner-play`; `MELEE_VOLUME=3`, `MELEE_PAD_IGNORE_ADAPTER=1` and `MELEE_WINDOW_TITLE` set on every exe run.
- Disc data: the vanilla ISO comes from the workspace `.env` `GW_ISO_VANILLA`, stays on the render machine, and is never uploaded, logged to the site, or committed. Never commit disc-derived data (no rendered clips, replays or frames from real games in either repo; test fixtures are synthetic `SlpBuilder` replays).
- Storage: clips live beside the replays, in `<replay_dir>/ladder-clips/`, kept as long as the replays (replay retention rule).
- Tests: in WSL Debian, `CARGO_TARGET_DIR=$HOME/tgt-cards RUSTC_WRAPPER= cargo test -j 6 -p autobracket-server <filter>`. The worker uses `python -m pytest tools/clips -q` in the workspace repo.

## Review Focus

These are the five failure modes most likely to bite that the happy-path tests miss. Each has a test in the owning task, marked **[RF n]**.

1. **Card key canonicalisation (Task 6):** `/cards/api/view/moment/{other account}/{season}/17`, a mismatched season, `card_ref` with extra or `..` segments (`fox/shine/fx/x`, `fox/../x`) or non-numeric moment refs must 404. They must never serve moment 17 or a move card under another player's name.
2. **Visibility after a late opt-out, and caching (Task 5):** a player turns `recaps_public` off after their clip is `ready`. The outsider must then get a 404 on the clip and `"none"` from the API. No restricted answer may carry `public` caching, and clip URLs are guessable by moment id.
3. **Playback blocked silently (Tasks 5, 8):** an mp4 served without `Accept-Ranges`/206 fails on Safari/iOS, and a page CSP without `media-src 'self'` blocks the `<video>` with no visible error.
4. **Claim/lease races and engine retry (Task 4):** a crashed or silent worker (no heartbeat for 120 s) can leave a job `rendering` forever, a heartbeat can revive a lease already handed to another worker, and a retried upload for a finished job can replace the file. A late upload after the lease moved to another worker can overwrite. A `not_exact` clip can loop on the same engine or never retry on a new one, and two concurrent claims can take the same job.
5. **Owner starts playing mid-render (Task 10):** the lock appearing while `melee.exe clip` runs must kill the render and hand the job back (`paused`, no attempt counted), not finish it. Owner-play must also never be read as "unlocked" when the lock dir exists but `owner` is unreadable.

## File structure

This repo (`E:\Projects\Melee Workspace\worktrees\site-models`, branch `site-models`):

| path | role |
|---|---|
| `crates/server/migrations/0028_card_clips.sql` | `card_clips`, `clip_worker_keys` (create) |
| `crates/server/src/clips.rs` | window, queue, sweep, worker auth + API, clip serving (create) |
| `crates/server/src/card_view.rs` | `view_path`, card view JSON, page route (create) |
| `crates/server/src/lib.rs` | `pub mod clips; pub mod card_view;` (modify) |
| `crates/server/src/routes/mod.rs` | merge `clips::router()`, `card_view::router()`; `/v1/admin/clips/*` (modify) |
| `crates/server/src/packs.rs` | `grant`: moment slots (Task 1), queue clips for them (Task 2) (modify) |
| `crates/server/tests/moment_grants.rs` | moment grant tests (create) |
| `crates/server/src/moments.rs` | `after_tick`: run `clips::sweep` (modify) |
| `crates/server/src/ladder/routes.rs` | `recap_privacy`, `recap_visible`, `public_recap_link` → `pub(crate)` (modify) |
| `crates/server/src/ladder/config.rs` | `clip_max_bytes` (modify) |
| `crates/server/src/admin_cli.rs` | `clips key add/revoke`, `clips backfill`, `clips workers` (modify) |
| `crates/server/src/routes/packs.rs` | `card_fields` gains `"view"` (modify) |
| `crates/server/src/routes/view.rs` | `card` page source + `card()` with `card_csp` (modify) |
| `crates/server/src/routes/pack_assets.rs` | serve `b/card-view.js`, `b/card-pose.js` (modify) |
| `crates/server/assets/pack/b/card-pose.js` | pure pose maths, no imports (create) |
| `crates/server/assets/pack/b/card-view.js` | one-card 3D viewer (create) |
| `crates/server/assets/pack/b/renderer.js`, `open-pack.js` | export the card material builder and `loadWasm` (modify) |
| `crates/server/assets/pack/README.md` | note the local additions (modify) |
| `crates/server/assets/pages/card.html`, `card.js`, `card.css` | the inspect page (create) |
| `crates/server/assets/pages/players.js`, `players.css` (or `packs.css` where the `pl-*` rules live) | binder links, labels off (modify) |
| `Cargo.toml` (workspace) | tower-http feature `fs` (modify) |
| `crates/server/tests/card_clips.rs`, `card_view.rs`, `card_view_js.rs`, `card_view_js.mjs` | tests (create) |
| `crates/server/tests/cards.rs`, `tests/common/copy_rule.rs` | binder test; labels (modify) |
| `docs/ladder.md`, `docs/api.md` | docs (modify) |

Workspace repo (`E:\Projects\Melee Workspace`):

| path | role |
|---|---|
| `tools/clips/card_clip_worker.py` | the worker (create) |
| `tools/clips/test_card_clip_worker.py` | pytest (create) |
| `tools/clips/README.md` | setup and run (create) |
| game repo `melee` (separate lane) | `clip --checkpoint-dir/--checkpoint-every/--resume-from` (Task 11 contract only) |
| `tools/clips/worker.example.toml` | config template, no secrets (create) |

---

### Task 1: Wire moment grants into packs

The prerequisite: today `card_moments.granted` is never set, so no moment card ever reaches a pack. Move-cards spec part 5 ("Granted (once) as a secret slot in the account's next pack after `svg_ready`") and part 4 (the moment is never in the move pool; odds 70/22/6.5/1.5 %, floor, pity) say how it should work.

**Files:**
- Modify: `crates/server/src/packs.rs` (`grant`, new `moment_slot`, `roll` call)
- Create: `crates/server/tests/moment_grants.rs` (fixtures copied from `tests/moments.rs` and `tests/cards.rs`)
- Test: also `packs.rs` `mod tests`

**Interfaces:**
- Consumes: `card_moments` (`svg_ready`, `granted`), `packs::{grant, roll, added_slots, MAX_CARDS, Slot, CardKind, Rarity}`.
- Produces:
  - `async fn moment_slot(conn: &mut SqliteConnection, account: i64) -> Result<Option<(i64, Slot)>, sqlx::Error>`: the receiver's own oldest moment with `svg_ready = 1 AND granted = 0` (`ORDER BY id`), as `Slot { account: moment.account_id, season: moment.season_id, rarity: Secret, foil: false, kind: Moment, card_ref: id.to_string() }`. At most one per pack.
  - `grant` (same signature) inside its transaction: it takes the moment slot first, and the move slots become `added_slots(kind).min(MAX_CARDS - players - moment)`. `roll` sees `players + [moment]` as the pack's other cards, so a pack with a moment already has an ultra-or-better (pity and floor do not force another) and pity resets at grant. The stored order is players, moment, moves. `UPDATE card_moments SET granted = 1 WHERE id = ? AND granted = 0` must affect 1 row, or the slot is dropped (a concurrent grant took it). An account that already has the pack changes nothing (the existing idempotency check comes first).
  - Opening a pack adds the moment to `card_collection` as kind `moment` (already handled by `open`).

- [ ] **Step 1: Failing tests.**

```rust
#[tokio::test] async fn a_ready_moment_goes_once_into_its_players_next_pack() {
    // fixture: moment m for account a (pcts 100, 120 → one moment), svg_ready = 1.
    // grant_week → a's pack contents hold exactly one {kind:"moment", card_ref: m, rarity:"secret", foil:false};
    // card_moments.granted == 1; next week's pack → no moment; b's pack → no moment
}
#[tokio::test] async fn a_moment_without_its_figure_waits() {
    // svg_ready = 0 → no moment slot, granted 0; import the svg (svg_ready = 1) → the next pack has it
}
#[tokio::test] async fn a_moment_counts_toward_pity_and_the_cap() {
    // pack_pity since_ultra = 9 before; pack with the moment → since_ultra 0 after;
    // a season pack (players + 5 moves) at MAX_CARDS → len == MAX_CARDS (14) with the moment kept, one move slot fewer
}
#[tokio::test] async fn opening_puts_the_moment_in_the_collection() {
    // open → card_collection row (a, 'moment', a, s, m, count 1, 'secret'); /ladder/api/collection face "/cards/moment/{m}.png"
}
#[test] fn roll_treats_a_moment_as_the_packs_ultra() {
    // roll(rng, pool_of_commons, &[moment_slot], 3, true) → no forced ultra (pity satisfied), all three from pool
}
```

- [ ] **Step 2: Run** `... cargo test -j 6 -p autobracket-server --test moment_grants` and `packs::tests::roll_treats`. Expected: FAIL.
- [ ] **Step 3: Implement** `moment_slot` and the `grant` change as above. Odds, floor and pity code is unchanged: only `roll`'s `players` argument gains the moment.
- [ ] **Step 4: Run** those, plus `--test cards --test moments`. Expected: PASS (existing pack tests unchanged: no moment is ready in their fixtures).
- [ ] **Step 5: Commit** `packs: grant each ready moment once, as a secret slot in its player's next pack` + trailer.

### Task 2: Clip jobs: table, window, queue and sweep

**Files:**
- Create: `crates/server/migrations/0028_card_clips.sql`, `crates/server/src/clips.rs`, `crates/server/tests/card_clips.rs`
- Modify: `crates/server/src/lib.rs`, `crates/server/src/packs.rs` (`grant`), `crates/server/src/moments.rs` (`after_tick`)

**Interfaces:**
- Consumes: `card_moments` (0027), `moments::hit_at(&[replay::FrameState], i32, usize) -> Option<(i32, i8)>`, `replay::frames`, `packs::{Slot, CardKind}`, `db::begin_write`.
- Produces:
  - `pub const LEAD: i32 = 60; pub const TAIL: i32 = 90; pub const CAP: i32 = 480; pub const FIRST_FRAME: i32 = -123;`
  - `pub fn window(start: i32, hit: i32, last_frame: i32) -> (i32, i32)`
  - `pub enum ClipState { Queued, Rendering, Ready, None }` (`as_str`/`parse`, serde lowercase)
  - `pub async fn queue(conn: &mut SqliteConnection, moment: i64, now: i64) -> Result<bool, sqlx::Error>`: idempotent. It inserts `queued` and returns true when new. When the row exists but the moment's `(game_id, side, frame)` changed, it resets to `queued` with a null window and `attempts = 0`.
  - `pub async fn sweep(state: &AppState, now: i64) -> Result<SweepReport, ApiError>` with `pub struct SweepReport { pub queued: usize, pub windowed: usize, pub no_replay: usize }`. It (a) queues every moment with `granted = 1` or held in `card_collection` (`card_kind = 'moment'`, `card_ref = id`); (b) fills `from_frame/to_frame` for `queued` rows with no window by reading the replay (`<replay_dir>/ladder/<set>/<sha>.slp`, `hit_at`, `window`); (c) a missing or unreadable replay → `none`/`no_replay`; a `none`/`no_replay` row whose replay is back → `queued`.

Migration 0028 (exact):

```sql
-- Clips of moment cards (docs/superpowers/specs/2026-12-07-card-inspect-page-design.md): one job per
-- moment card, rendered by a clip worker from the game's replay. All timestamps are unix seconds.
-- The card key is (card_kind 'moment', card_account, season_id, card_ref = moment_id).
-- `event_frame`/`game_id`/`side`: the moment's when queued (a change re-queues). `from_frame`..`to_frame`:
-- Slippi frames, NULL until the sweep reads the replay. `reason` (state none): no_replay, not_exact, failed.
-- `engine`: the worker build that rendered it or last failed it.
CREATE TABLE card_clips (
    moment_id    INTEGER PRIMARY KEY REFERENCES card_moments(id) ON DELETE CASCADE,
    card_account INTEGER NOT NULL,
    season_id    INTEGER NOT NULL,
    game_id      INTEGER NOT NULL,
    side         INTEGER NOT NULL,
    event_frame  INTEGER NOT NULL,
    from_frame   INTEGER NULL,
    to_frame     INTEGER NULL,
    state        TEXT NOT NULL CHECK (state IN ('queued', 'rendering', 'ready', 'none')),
    reason       TEXT NULL,
    attempts     INTEGER NOT NULL DEFAULT 0,
    engine       TEXT NULL,
    claimed_by   INTEGER NULL,
    claimed_at   INTEGER NULL,
    file         TEXT NULL,
    sha256       TEXT NULL,
    bytes        INTEGER NULL,
    created_at   INTEGER NOT NULL,
    updated_at   INTEGER NOT NULL
);
CREATE INDEX card_clips_work ON card_clips (state, season_id, moment_id);
CREATE INDEX card_clips_worker ON card_clips (claimed_by, state, updated_at);

-- Clip render workers' keys (`autobracket admin clips key add`): a bearer secret shown once, kept as
-- its SHA-256. Never an organiser key.
CREATE TABLE clip_worker_keys (
    id           INTEGER PRIMARY KEY,
    label        TEXT NOT NULL,
    key_sha256   TEXT NOT NULL UNIQUE,
    created_at   INTEGER NOT NULL,
    last_used_at INTEGER NULL,
    revoked_at   INTEGER NULL,
    -- what the worker advertised on its last claim or heartbeat
    caps         TEXT NOT NULL DEFAULT '[]',
    slots        INTEGER NOT NULL DEFAULT 0,
    engine       TEXT NULL,
    last_heartbeat_at INTEGER NULL,
    -- finished uploads, for jobs/min: (ready count in the last 10 min) / 10, from card_clips
    done_total   INTEGER NOT NULL DEFAULT 0
);
```

- [ ] **Step 1: Failing tests.** Unit tests go in `clips.rs` `mod tests`; integration tests in `tests/card_clips.rs`. The fixtures (`account`, `season`, `done_set`, `game`, `kill_replay`) are copied from `tests/moments.rs`. `kill_replay` puts the knee start on frame 5 and the hit on frame 8, and `game` stores `last_frame` 3600.

```rust
#[test] fn the_window_leads_one_second_and_trails_one_and_a_half() {
    assert_eq!(window(1000, 1004, 5000), (940, 1094));
    assert_eq!(window(-100, -96, 5000), (-123, -6));          // clamped to the first frame
    assert_eq!(window(1000, 1600, 5000), (940, 1420));        // capped at 480 frames
    assert_eq!(window(1000, 1004, 1050), (940, 1050));        // clamped to the game's end
}
#[tokio::test] async fn a_held_moment_is_queued_once_with_its_window() {
    // fixture: two games (pcts 100, 120) → moment on game 2; insert a card_collection row
    // (kind 'moment', card_ref = id). sweep twice.
    assert_eq!(r1.queued, 1); assert_eq!(r2.queued, 0);
    // row: state 'queued', card_account = a, season_id = s, from_frame = 5 - 60 → -55, to_frame = 8 + 90 = 98
}
#[tokio::test] async fn a_granted_moment_is_queued_and_an_unheld_one_is_not() {} // granted=1 → queued; neither → no row
#[tokio::test] async fn a_missing_replay_is_none_until_it_is_back() {
    // delete the .slp → sweep → state 'none', reason 'no_replay'; restore → sweep → 'queued', window set
}
#[tokio::test] async fn a_changed_moment_is_queued_again() {
    // ready row; UPDATE card_moments SET frame = frame + 1 → queue() returns true; state 'queued', from_frame NULL, attempts 0
}
#[tokio::test] async fn a_pack_with_a_moment_slot_queues_its_clip() {
    // packs::grant with a Slot { kind: Moment, card_ref: id.to_string(), .. } → card_clips row exists
}
```

- [ ] **Step 2: Run** `... cargo test -j 6 -p autobracket-server clips` and `--test card_clips`. Expected: FAIL (no module `clips`, no table).
- [ ] **Step 3: Implement** the migration and `clips.rs` (signatures above). `window`: `from = max(start - LEAD, FIRST_FRAME)`, `to = min(hit + TAIL, from + CAP, last_frame)`. Reading the replay in `sweep` follows `moments::export` (`spawn_blocking`, the side's port picks `p`). In `packs::grant`, inside its transaction after the insert, call `clips::queue(&mut tx, id, now)` for each slot whose kind is `Moment` and whose `card_ref` parses as i64. In `moments::after_tick`, call `clips::sweep(state, now_unix())` after `select` and log counts the same way. Add `pub mod clips;` to `lib.rs`.
- [ ] **Step 4: Run** the same filters. Expected: PASS. Also run `--test moments --test cards` (no regressions).
- [ ] **Step 5: Commit** `clips: card_clips jobs for moment cards (window, queue, sweep)` with the trailer:

```
Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
Claude-Session: https://claude.ai/code/session_01DxRt2Q1QyvKqrUYpX4Sk23
```

### Task 3: Worker keys, the admin CLI and backfill

**Files:**
- Modify: `crates/server/src/clips.rs`, `crates/server/src/routes/mod.rs`, `crates/server/src/admin_cli.rs`
- Test: `crates/server/tests/card_clips.rs`, `admin_cli.rs` `mod tests`

**Interfaces:**
- Consumes: `auth::To` (organiser-signed), `audit::record`, `clip_worker_keys`.
- Produces:
  - `pub struct ClipWorker { pub key_id: i64 }`, `impl FromRequestParts<AppState> for ClipWorker`. It reads `Authorization: Bearer cw_<64 hex>`, looks up `sha256(secret)` with `revoked_at IS NULL`, and sets `last_used_at`. 401 `{"error"}` otherwise, and the `X-Signature`/organiser headers are ignored.
  - `POST /v1/admin/clips/keys` (To) `{"label"}` → `{"id", "key": "cw_<64 hex>"}`. The secret is returned once and stored hashed. Label is 1–40 chars, no controls.
  - `DELETE /v1/admin/clips/keys/{id}` (To) → `{"id", "revoked": true}`.
  - `POST /v1/admin/clips/backfill` (To) → `{"queued", "windowed", "no_replay"}` (`sweep`). The sweep's queue order makes moment cards of the newest season come first (claim order, Task 4).
  - CLI: `autobracket admin --server S --key-file K clips key add <label>`, `clips key revoke <id>`, `clips backfill`. The audit actions are `clips.key.add`, `clips.key.revoke`, `clips.backfill`.

- [ ] **Step 1: Failing tests.**

```rust
#[tokio::test] async fn a_worker_key_is_shown_once_and_kept_hashed() {
    // as_to POST /v1/admin/clips/keys {"label":"desktop"} → 200, key starts "cw_", len 3+64
    // SELECT key_sha256 → == hex(sha256(key)); no column holds the key itself
}
#[tokio::test] async fn worker_routes_take_only_a_live_worker_key() {
    // POST /v1/clips/claim: no header → 401; organiser-signed (as_to) → 401; bad key → 401;
    // live key → 200; after DELETE /v1/admin/clips/keys/{id} → 401
}
#[tokio::test] async fn a_worker_key_is_not_an_organiser_key() {
    // POST /v1/admin/clips/backfill with Authorization: Bearer <worker key> only → 401
}
#[test] fn clips_cli_requests() {
    // request(Clips(Key(Add{label:"desktop"}))) → POST /v1/admin/clips/keys, body {"label":"desktop"}
    // Revoke{id:3} → DELETE /v1/admin/clips/keys/3; Backfill → POST /v1/admin/clips/backfill
}
```

- [ ] **Step 2: Run** `--test card_clips worker_key` and `admin_cli::tests::clips`. Expected: FAIL.
- [ ] **Step 3: Implement** the extractor, the three admin routes in `clips.rs` (routed in `routes/mod.rs` beside `/v1/admin/moments/*`), and `ClipsCmd { Key(KeyCmd { Add{label}, Revoke{id} }), Backfill }` in `admin_cli.rs` using `simple(...)`. Make the secret with `rand::RngCore::fill_bytes` (32 bytes).
- [ ] **Step 4: Run.** Expected: PASS.
- [ ] **Step 5: Commit** `clips: worker keys (admin CLI), backfill route` + trailer.

### Task 4: Worker API for many machines: claim, heartbeat, replay, upload, fail, workers view

**Files:**
- Modify: `crates/server/src/clips.rs`, `crates/server/src/ladder/config.rs`, `crates/server/src/routes/mod.rs` (`/v1/admin/clips/workers`), `crates/server/src/admin_cli.rs` (`clips workers`)
- Test: `crates/server/tests/card_clips.rs`, `admin_cli.rs` `mod tests`

**Interfaces:**
- Consumes: `ClipWorker`, `card_clips`, `clip_worker_keys` (worker columns from 0028), `ladder_games`, `LadderConfig`.
- Produces:
  - `LadderConfig.clip_max_bytes: usize` (serde default `24 << 20`; `validate` requires ≥ 1 MiB).
  - `pub const LEASE_SECS: i64 = 120; pub const HEARTBEAT_SECS: i64 = 30; pub const MAX_ATTEMPTS: i64 = 3; pub const MOMENT_NEEDS: [&str; 2] = ["gpu", "nvenc"];`
  - `POST /v1/clips/claim` `{"engine": "<12–64 hex>", "slots": 0..=8, "caps": ["gpu","nvenc",…]}` → `{"jobs": [{"moment", "game_id", "port", "from", "to", "kind": "moment", "replay": "/v1/clips/{moment}/replay", "lease_secs": 120, "heartbeat_secs": 30}]}`. Storing `caps`, `slots`, `engine` and `last_heartbeat_at = now` on the key row comes first. It hands out at most `slots - held` jobs, where `held` = this key's live leases. `slots: 0` (a streaming machine backing off) gets `[]` but still counts as a heartbeat. No job goes to a worker whose `caps` lack any of `MOMENT_NEEDS`. Each job is taken in the same write transaction with a conditional `UPDATE … WHERE state = <seen> AND claimed_at IS <seen>`, picking the first of: `queued` with a window; `rendering` with `claimed_at < now - LEASE_SECS`; `none` with `reason = 'not_exact'` and `engine != :engine`. The order is `kind` (`moment` first; any later full-game job kind sorts after every moment job), then `season_id DESC, moment_id`. Each job gets `state = 'rendering', claimed_by, claimed_at = now, engine`.
  - `POST /v1/clips/heartbeat` `{"jobs": [moment…], "slots", "caps", "engine"}` → `{"held": [...], "lost": [...]}`. It sets `claimed_at = now` only for jobs still `rendering` and `claimed_by` this key. Every other id comes back in `lost`, and the worker kills those renders. It updates the key's advertised `slots/caps/engine/last_heartbeat_at`.
  - `GET /v1/clips/{moment}/replay` → the `.slp` bytes (`application/octet-stream`), 404 unless this key holds the live lease.
  - `PUT /v1/clips/{moment}` body = the mp4, header `X-Clip-Sha256`. **Idempotent by sha:** when the job is already `ready`, any upload is dropped: 200 `{"moment", "state": "ready", "duplicate": true}`, with no file written and nothing changed. Otherwise it refuses: no live lease for this key → 409 `lease`; more than `clip_max_bytes` → 413; a body that is not an ISO BMFF with an `ftyp` box at offset 4 → 400 `not_mp4`; a sha mismatch → 400 `sha`. Otherwise it writes `<replay_dir>/ladder-clips/<moment>-<sha[..12]>.mp4` (tmp + rename), sets `ready, file, sha256, bytes, reason NULL`, bumps the key's `done_total`, and returns `{"moment", "state": "ready", "duplicate": false}`.
  - `POST /v1/clips/{moment}/fail` `{"reason": "not_exact" | "encoder" | "paused" | "error"}` (live lease required). `not_exact` → `none`/`not_exact` (engine kept). `paused` → `queued`, attempts unchanged. Others → `attempts + 1`, back to `queued`, or `none`/`failed` once at `MAX_ATTEMPTS`.
  - `GET /v1/admin/clips/workers` (To) → `{"workers": [{"id", "name" (the key label), "caps", "slots", "engine", "last_heartbeat_at", "online" (heartbeat within 2 × HEARTBEAT_SECS), "jobs": [moment…], "jobs_per_min" (ready uploads by this key with `updated_at` in the last 600 s / 10), "done_total", "revoked"}]}`. CLI: `autobracket admin … clips workers` prints it.

- [ ] **Step 1: Failing tests** (they set `claimed_at`/`last_heartbeat_at` by SQL to simulate time).

```rust
#[tokio::test] async fn claims_respect_slots_caps_and_order() {
    // queued moments in seasons 1 and 2. caps ["gpu"] → jobs [] (no nvenc). caps gpu,nvenc slots 1 → season 2's;
    // same key again (slots 1, holds 1) → []; slots 2 → season 1's; slots 0 → [] and last_heartbeat_at updated.
    // 10 concurrent claims (10 keys, slots 1) over 3 jobs → 3 distinct moments, 7 empty   [RF 4]
}
#[tokio::test] async fn a_silent_worker_loses_its_lease_to_another() {
    // A claims; claimed_at -= 121 (no heartbeat); B claims → the same moment; A's heartbeat → "lost": [m];
    // A's PUT → 409 "lease"; B's PUT → 200   [RF 4]
}
#[tokio::test] async fn heartbeats_keep_a_lease_alive() {
    // A claims; claimed_at -= 100; heartbeat {"jobs":[m]} → held [m]; claimed_at -= 100 again (200 s since claim,
    // 100 since beat) → B's claim → []   [RF 4]
}
#[tokio::test] async fn a_second_upload_for_a_finished_job_is_dropped() {
    // A uploads body X → ready, duplicate false; A uploads X again → 200 duplicate true; an expired-lease worker B
    // uploads body Y → 200 duplicate true; file bytes and sha256 still X's; done_total 1   [RF 4]
}
#[tokio::test] async fn not_exact_is_retried_once_per_new_engine() {
    // claim engine "aaaaaaaaaaaa" → fail not_exact → none; claim same engine → []; claim "bbbbbbbbbbbb" → the job;
    // fail not_exact again → claim "bbbbbbbbbbbb" → []   [RF 4]
}
#[tokio::test] async fn failures_count_and_pauses_do_not() {
    // fail "paused" ×5 → queued, attempts 0; fail "encoder" ×3 → none, reason "failed"
}
#[tokio::test] async fn uploads_are_checked() {
    // 413 over clip_max_bytes (1 MiB cfg, 1 MiB + 1 sent); 400 "not_mp4" for b"hello"; 400 "sha" for a wrong header;
    // a minimal ftyp body → 200, file under replay_dir/ladder-clips, row ready with bytes and sha256
}
#[tokio::test] async fn the_replay_goes_only_to_the_lease_holder() {} // holder 200 with the .slp bytes; other key 404
#[tokio::test] async fn organisers_see_connected_workers() {
    // two keys; A heartbeats now holding m, B's last heartbeat 300 s ago; GET /v1/admin/clips/workers (as_to) →
    // A online true, jobs [m], caps ["gpu","nvenc"], slots 1; B online false; worker key on this route → 401
}
#[test] fn clips_workers_cli_request() {} // request(Clips(Workers)) → GET /v1/admin/clips/workers
```

- [ ] **Step 2: Run** `--test card_clips` (claim, lease, heartbeat, upload, workers). Expected: FAIL (404 routes).
- [ ] **Step 3: Implement** `pub fn router() -> Router<AppState>` in `clips.rs` with the five worker routes (`DefaultBodyLimit::max(64 << 20)` on PUT; `clip_max_bytes` checked inside, as `ladder/upload.rs` does) and the admin route. Merge them in `routes/mod.rs`. Every route answers 404 without `[ladder]`.
- [ ] **Step 4: Run.** Expected: PASS.
- [ ] **Step 5: Commit** `clips: worker API for many machines (slots, caps, heartbeat leases, idempotent upload, workers view)` + trailer.

### Task 5: Serving clips with the recap visibility rule

**Files:**
- Modify: `Cargo.toml` (workspace: `tower-http` features add `"fs"`), `crates/server/src/clips.rs`, `crates/server/src/ladder/routes.rs`
- Test: `crates/server/tests/card_clips.rs`

**Interfaces:**
- Consumes: `ladder::routes::{recap_privacy, recap_visible}`, which become `pub(crate)` with unchanged signatures: `recap_privacy(&mut SqliteConnection, set: i64) -> Result<Option<(i64, i64, bool)>, sqlx::Error>`, `recap_visible(&mut SqliteConnection, set: i64, viewer: Option<i64>) -> Result<bool, sqlx::Error>`.
- Produces:
  - `pub async fn visible(conn: &mut SqliteConnection, moment: i64, viewer: Option<i64>) -> Result<Option<bool>, sqlx::Error>`: `None` for no such moment, else `recap_visible` of the moment game's set. Task 6 reuses it.
  - `GET /cards/clip/{file}` (`{moment}.mp4`). 404 unless `ready` and `visible`. Served with `tower_http::services::ServeFile` (Range → 206, `Accept-Ranges: bytes`). Headers: `X-Content-Type-Options: nosniff`, `Cross-Origin-Resource-Policy: same-origin`, `Vary: Cookie`. `Cache-Control: public, max-age=300` only when neither player opted out; otherwise `private, no-store`.

- [ ] **Step 1: Failing tests.**

```rust
#[tokio::test] async fn a_ready_clip_streams_with_ranges() {
    // Range: bytes=0-9 → 206, Content-Range "bytes 0-9/<len>", body == file[0..10]; full GET 200,
    // Accept-Ranges "bytes", Content-Type "video/mp4", CORP same-origin   [RF 3]
}
#[tokio::test] async fn an_opt_out_hides_the_clip_from_outsiders_even_after_it_is_ready() {
    // ready clip; outsider 200 + "public, max-age=300"; UPDATE accounts SET recaps_public = 0 (player b);
    // outsider (signed out and signed in as a third account) → 404; a and b → 200 with "private, no-store"   [RF 2]
}
#[tokio::test] async fn queued_or_unknown_clips_are_404() {} // queued, none, no row, "17.mp4x", "x.mp4" → 404
```

- [ ] **Step 2: Run** `--test card_clips clip`. Expected: FAIL.
- [ ] **Step 3: Implement** the route in `clips::router()`. The viewer comes from `Result<WebUser, ApiError>`, as in `ladder/routes.rs` `viewer`. Run the access check before `ServeFile::new(path).oneshot(req)`, then set the headers on its response.
- [ ] **Step 4: Run** the filter plus `--test ladder recap` (the visibility rule is unchanged). Expected: PASS.
- [ ] **Step 5: Commit** `clips: serve clips same-origin with ranges and the recap opt-out` + trailer.

### Task 6: The card view API and canonical addresses

**Files:**
- Create: `crates/server/src/card_view.rs`, `crates/server/tests/card_view.rs`
- Modify: `crates/server/src/lib.rs`, `crates/server/src/routes/mod.rs`, `crates/server/src/routes/packs.rs` (`card_fields` adds `"view"`)

**Interfaces:**
- Consumes: `cards::card(db, conn, cfg, account, season) -> Option<Card>` (rank, rating, rarity, foil, `face_url`); `moments::card(conn, id)`; `movecards::{is_character, is_move, card_title}`; `packs::{CardKind, split_ref}`; `clips::visible`; `ladder::routes::public_recap_link` (→ `pub(crate)`); `ladder::display_name`; `anonymise::is_anonymised`.
- Produces:
  - `pub fn view_path(kind: CardKind, account: i64, season: i64, card_ref: &str) -> String` gives `/cards/view/player/3/2`, `/cards/view/move/3/2/fox/shine/fx`, `/cards/view/whiff/3/2/fox/laser`, `/cards/view/moment/3/2/17`. The segments are percent-encoded.
  - `pub fn parse_key(kind: &str, card_ref: &str) -> Option<(CardKind, String)>`. Player: ref empty. Move/whiff: `split_ref` ok, character `is_character` or `any`, `is_move`, variant `full|bare|fx`, nothing else. Moment: `^[1-9][0-9]{0,17}$`.
  - `GET /cards/api/view/{kind}/{account}/{season}` and `/cards/api/view/{kind}/{account}/{season}/{*card_ref}` → JSON:

```json
{"kind":"moment","account":3,"season":2,"ref":"17","view":"/cards/view/moment/3/2/17",
 "name":"P3","face":"/cards/moment/17.png","fighter":"falcon","move":"knee","title":null,
 "rarity":"secret","foil":false,"season_no":1,"season_name":"Season 1",
 "owned":null,"player":null,
 "source":{"set":12,"game_no":2,"stage":31,"frame":5,"opponent":{"account":4,"name":"P4"},"recap":"/ladder/sets/12/recap"},
 "clip":{"state":"ready","url":"/cards/clip/17.mp4"}}
```

  The rules per kind:
  - Player: `player = {"rank", "rating"}` from `cards::card` (404 when `None`); rarity and foil are the card's; source null; clip `{"state":"none","url":null}`.
  - Move/whiff: 404 unless some `card_collection` row holds the exact key. Rarity is the best held copy's (`instr('commonrareultrasecret', …)` max), foil is any held foil. `fighter` is null for `any/<move>`. `title` comes from `card_title`. Source null; clip `none`.
  - Moment: 404 unless the `card_moments` row's `account_id`/`season_id` equal the path's. Rarity is `"secret"`. The source and the clip come from `card_clips` (`rendering` reports `queued`). When `clips::visible` is false, source is null and clip is `{"state":"none","url":null}`.
  - Every kind: 404 when the subject is anonymised. `owned` is the viewer's `count` when the viewer is signed in and holds the card, else null. `Vary: Cookie`, plus `Cache-Control: no-store` when signed in (as `ladder/routes.rs` `per_viewer`).
  - `card_fields` in `routes/packs.rs` gains `"view": card_view::view_path(kind, account, season, card_ref)`.

- [ ] **Step 1: Failing tests** (`tests/card_view.rs`; seed as `tests/cards.rs` `seed` + the `tests/moments.rs` fixture).

```rust
#[test] fn view_paths_and_keys_round_trip() {
    assert_eq!(view_path(CardKind::Move, 3, 2, "fox/shine/fx"), "/cards/view/move/3/2/fox/shine/fx");
    assert_eq!(view_path(CardKind::Player, 3, 2, ""), "/cards/view/player/3/2");
    assert_eq!(parse_key("move", "fox/../x"), None);
    assert_eq!(parse_key("move", "fox/shine/fx/x"), None);
    assert_eq!(parse_key("moment", "017"), None);
    assert_eq!(parse_key("whiff", "any/laser").map(|k| k.0), Some(CardKind::Whiff));  // [RF 1]
}
#[tokio::test] async fn a_moment_page_answers_only_under_its_own_key() {
    // /cards/api/view/moment/{a}/{s}/{id} → 200; /moment/{b}/{s}/{id} → 404; /moment/{a}/{s+1}/{id} → 404;
    // /moment/{a}/{s}/{id}/x → 404; /bogus/{a}/{s} → 404   [RF 1]
}
#[tokio::test] async fn each_kind_reports_its_fields() {
    // player: kind "player", player.rank 1, rating number, source null, clip.state "none";
    // move "fox/shine" held as rare by one account and ultra by another → rarity "ultra", fighter "fox", title non-null;
    // "any/<move>" → fighter null; moment queued → clip {"state":"queued","url":null}, source.set == set id, source.frame 5
}
#[tokio::test] async fn owned_shows_only_to_a_holder() {
    // holder (count 2) → owned 2 + "no-store"; signed-in non-holder → owned null; signed out → owned null, Vary Cookie
}
#[tokio::test] async fn an_opt_out_hides_source_and_clip_from_outsiders() {
    // ready clip, b opts out → outsider: source null, clip {"state":"none","url":null}; a and b: source + clip ready
}
#[tokio::test] async fn an_unheld_move_card_and_an_anonymised_player_are_404() {}
#[tokio::test] async fn collection_and_open_carry_the_view_address() {
    // /ladder/api/collection cards[i]["view"] == view_path(...) for a player and a move card
}
```

- [ ] **Step 2: Run** `--test card_view`. Expected: FAIL.
- [ ] **Step 3: Implement** `card_view.rs` (`pub fn router()` with the two API routes; the page route comes in Task 8). Merge it in `routes/mod.rs`. The routes 404 without `[ladder]`.
- [ ] **Step 4: Run** `--test card_view` and `--test cards` (`card_fields` changed). Expected: PASS.
- [ ] **Step 5: Commit** `card view: one card's facts as JSON at its canonical address` + trailer.

### Task 7: The one-card 3D viewer from the pack opener's renderer

**Files:**
- Create: `crates/server/assets/pack/b/card-pose.js`, `crates/server/assets/pack/b/card-view.js`, `crates/server/tests/card_view_js.rs`, `crates/server/tests/card_view_js.mjs`
- Modify: `crates/server/assets/pack/b/renderer.js`, `crates/server/assets/pack/b/open-pack.js`, `crates/server/src/routes/pack_assets.rs` (`FILES` += the two modules), `crates/server/assets/pack/README.md`

**Interfaces:**
- Consumes: `renderer.js`'s card shaders/material, the wasm `Bridge` mesh `MESH.card` (2) via `mesh_ptr/mesh_len`, `shared/art.js` `cardAtlas`, `open-pack.js` `loadDrawable`.
- Produces:
  - `renderer.js`: `export function cardMaterial(atlas, foil /* bool[] */) -> THREE.ShaderMaterial` and `export function cardGeometry(bridge, memory) -> THREE.InstancedBufferGeometry`, both factored out of `build` (which calls them, behaviour unchanged).
  - `open-pack.js`: `export { loadWasm, loadDrawable }`.
  - `card-pose.js` (no imports): `export const PITCH_MAX = 35; export function dragPose(pose, dxPx, dyPx, widthPx) -> {yaw, pitch}` (a full canvas-width drag = 180° yaw; pitch clamped ±`PITCH_MAX`); `export function settle(pose, dt, still) -> {yaw, pitch}` (eases pitch to 0 with idle sway ±8° yaw; with `still`, returns the pose unchanged); `export function shouldRender({dragging, settling, hidden}) -> boolean`.
  - `card-view.js`: `export async function viewCard(container, card /* {face, foil, rarity} */, opts = {}) -> {dispose(), setPose(yaw, pitch)}`. One card instance (back slot shows past ±90°), with the light fixed in the world so the foil moves under drag. It renders only while `shouldRender` is true and stops on `document.hidden`, with the pixel ratio ≤ 2.

- [ ] **Step 1: Failing test** `tests/card_view_js.mjs` imports `assets/pack/b/card-pose.js`. `card_view_js.rs` runs it like `tests/packs_js.rs` (skipped without node off CI).

```js
check("a full-width drag turns half a turn", dragPose({yaw: 0, pitch: 0}, 800, 0, 800).yaw, 180);
check("pitch is clamped", dragPose({yaw: 0, pitch: 30}, 0, -800, 800).pitch, PITCH_MAX);
check("still holds the pose", JSON.stringify(settle({yaw: 40, pitch: 20}, 0.016, true)), JSON.stringify({yaw: 40, pitch: 20}));
check("idle eases pitch toward 0", Math.abs(settle({yaw: 0, pitch: 20}, 0.5, false).pitch) < 20, true);
check("hidden never renders", shouldRender({dragging: true, settling: true, hidden: true}), false);
check("idle and settled does not render", shouldRender({dragging: false, settling: false, hidden: false}), false);
console.log("card view js ok");
```

  Add a Rust test in `pack_assets.rs` `mod tests`: `GET /pack/b/card-view.js` and `/pack/b/card-pose.js` → 200, `text/javascript`.
- [ ] **Step 2: Run** `--test card_view_js` and `pack_assets`. Expected: FAIL.
- [ ] **Step 3: Implement** the modules and the refactor. Read the instance layout (`iM0..iM3`, `iInfo`) from `shaders/card.glsl.js`; slot 0 is the face and `BACK` 14 the back. Note both local additions in `assets/pack/README.md` ("Local addition (not yet upstream)").
- [ ] **Step 4: Run** the same, plus `--test cards --test view --test packs_js` (the pack opener is unchanged). Expected: PASS. Then by hand: `/packs` still opens a pack. Record the browser check in the commit body.
- [ ] **Step 5: Commit** `pack renderer: one-card viewer (card-view.js) shared with the opener` + trailer.

### Task 8: The card page

**Files:**
- Create: `crates/server/assets/pages/card.html`, `card.js`, `card.css`
- Modify: `crates/server/src/routes/view.rs` (`SOURCES` += `"card"`, `PAGE_CSS` += `("card", CARD_CSS)`, `pub(crate) fn card() -> Response`, `fn card_csp(base: &str) -> String`), `crates/server/src/card_view.rs` (page routes), `crates/server/tests/common/copy_rule.rs` (only if a 3+-word label is unavoidable; none planned)
- Test: `crates/server/tests/card_view.rs`

**Interfaces:**
- Consumes: Task 6's JSON, Task 7's `viewCard`, `AB.charName`, `AB.stageName` (`site.js`).
- Produces:
  - `GET /cards/view/{kind}/{account}/{season}` and `…/{*card_ref}` → the page. It answers 404 JSON for a bad key (`parse_key`), and does not check existence; the page's API fetch decides. The page is wrapped with `art::with_art`.
  - `card_csp(base)` = `packs_csp(base)` + `media-src 'self'` (appended as its own directive).
  - Page layout: left, `#cv-stage` (3D viewer; under reduced motion or a WebGL failure, a plain `<img>` of `face`). Right, a `<dl>` of labels: Kind, Fighter (omitted when null), Move, Rarity, Foil, Owned (only when non-null), Season, then the source block (Set → `/ladder/sets/{set}`, Game, Stage, Time `m:ss` from `(frame + 123) / 60`, Opponent → `/ladder/players/{id}`, Recap → `source.recap` when non-null) or, for a player card, Rank, Rating, Player → `/ladder/players/{account}`. Then `#cv-means` (empty: the "what it means" stub). Clip: when `ready`, `<video muted autoplay playsinline loop preload="metadata">` with a "Unmute" button that sets `muted = false`; when `queued`, the label "Clip coming"; when `none`, nothing.

- [ ] **Step 1: Failing tests.**

```rust
#[tokio::test] async fn the_card_page_is_served_with_its_policy() {
    // GET /cards/view/moment/3/2/17 → 200 html; CSP contains "media-src 'self'", "script-src 'self' 'wasm-unsafe-eval'",
    // "img-src data: https://cdn.discordapp.com 'self' blob:"; GET /cards/view/move/3/2/fox/../x → 404   [RF 3]
    // other pages' CSP (e.g. /players) has no "media-src"
}
#[tokio::test] async fn the_card_page_carries_no_prose() {
    // prose_in(html) == [] (copy_rule); html contains "Unmute", "Clip coming", id="cv-means"; js has `muted` and `playsinline`
}
#[test] fn the_means_lines_are_empty_stubs() {
    // card.js `const MEANS = {player: "", move: "", whiff: "", moment: ""};` present verbatim
}
```

- [ ] **Step 2: Run** `--test card_view page`. Expected: FAIL.
- [ ] **Step 3: Implement** the page, `view::card()` and the routes. The script imports `/pack/b/card-view.js` dynamically (as `packs.js` imports `open-pack.js`), fetches `/cards/api/view` + the same path tail, and builds every element with `AB`'s `el`.
- [ ] **Step 4: Run** `--test card_view --test view --test ladder ladder_pages_carry_no_prose`. Expected: PASS. Then by hand on a local server with a synthetic ready clip: the card turns on drag, the clip autoplays muted, Unmute works, and the page looks right at 720p and 1080p. Record the browser and sizes in the commit body.
- [ ] **Step 5: Commit** `card page: the card in 3D, its facts and its clip` + trailer.

### Task 9: Binder: cards open their page, labels off the pictures

**Files:**
- Modify: `crates/server/assets/pages/players.js`, the CSS holding `.pl-rarity`/`.pl-moves`/`.pl-count` (remove the rules), `crates/server/assets/site.js` only if `tradingCard` needs no change (it takes `opts.href`)
- Test: `crates/server/tests/cards.rs` (`the_players_binder_reads_the_collection_and_other_pages_do_not` and a new test)

**Interfaces:**
- Consumes: `"view"` in `/ladder/api/collection` (Task 6).
- Produces: owned slots link `a.href = c.view`. Season-binder cards link `/cards/view/player/{account_id}/{data.season}` (via `AB.tradingCard`'s `opts.href`). No `pl-rarity`, `pl-moves` or `pl-count` spans; the `alt` text stays.

- [ ] **Step 1: Failing test.**

```rust
#[test] fn binder_cards_open_their_page_and_carry_no_labels() {
    let js = include_str!("../assets/pages/players.js");
    assert!(js.contains("a.href = c.view;"));
    assert!(js.contains("\"/cards/view/player/\" + encodeURIComponent(p.account_id) + \"/\" + encodeURIComponent(data.season)"));
    for gone in ["pl-rarity", "pl-moves", "pl-count", "\"Moves\"", "\"×\" +", "/ladder/players/\" + encodeURIComponent(c.account)"] {
        assert!(!js.contains(gone), "{gone}");
    }
}
```

- [ ] **Step 2: Run** `--test cards binder`. Expected: FAIL.
- [ ] **Step 3: Implement** the edits, and drop the unused `RARITY` map if nothing else reads it.
- [ ] **Step 4: Run** `--test cards --test view --test ladder ladder_pages_carry_no_prose`. Expected: PASS.
- [ ] **Step 5: Commit** `binder: cards open their inspect page; labels off the pictures` + trailer.

### Task 10: The render worker (workspace repo)

**Files (workspace repo `E:\Projects\Melee Workspace`, its current branch; commit there):**
- Create: `tools/clips/card_clip_worker.py`, `tools/clips/test_card_clip_worker.py`, `tools/clips/worker.example.toml`, `tools/clips/README.md`

**Interfaces:**
- Consumes: the Task 4 API (`POST /v1/clips/claim` with `slots`/`caps`, `POST /v1/clips/heartbeat` every 30 s, `GET …/replay`, `PUT /v1/clips/{m}`, `POST …/fail`) with `Authorization: Bearer cw_…`. It drives `melee.exe clip --iso ISO --replay R --from F --to T --size 1280x720 --fps 60 --codec h264 --music off --out O`; the flags are the ones `assets-private/clips/render-clip.bat` uses. Exit codes: 0 ok, 4 not exact, 5 encoder stall, 6 CPU game.
- Produces (Python, stdlib only; `tomllib` for config):
  - `load_config(path) -> Config` with fields `site`, `key_file`, `engine_exe`, `engine_sha256`, `workspace`, `work_dir`, `ffmpeg`, `ffprobe`, `poll_secs=60`. It refuses a missing `engine_sha256` and an `engine_exe` under `worktrees/` or `_build/agents/` other than the pinned dir named in the config. The engine id sent to the server is `engine_sha256[:12]`.
  - `iso_path(workspace) -> Path`: from `<workspace>/.env` `GW_ISO_VANILLA` (the `export X=…` and quoted forms).
  - `owner_playing(workspace) -> bool`: true when `scratch/.light-run.lock` exists and `owner` reads `owner-play`, **or** the dir exists but `owner` is unreadable.
  - `gpu_ready(run=subprocess.run) -> tuple[bool, str]`: `nvidia-smi -L` lists a GPU **and** `ffmpeg -hide_banner -encoders` lists `h264_nvenc`.
  - `clip_command(cfg, iso, replay, job, out) -> list[str]`.
  - `clip_env(base, job) -> dict` sets `MELEE_VOLUME=3`, `MELEE_PAD_IGNORE_ADAPTER=1`, `MELEE_WINDOW_TITLE="clip-worker <build> moment <id>"`, and `MELEE_OWNER_PLAY_LOCK=<workspace>/scratch/.light-run.lock/owner`.
  - `render(cmd, env, workspace, poll=1.0) -> str` returns `"ok" | "not_exact" | "encoder" | "paused" | "error"`. It starts with `BELOW_NORMAL_PRIORITY_CLASS` (0x4000) on Windows and kills the process tree when `owner_playing` turns true mid-run.
  - `check_clip(ffprobe, ffmpeg, path) -> tuple[bool, str]`: video stream h264 1280×720 at 60/1, an audio stream present, duration ≤ 8.05 s, and `volumedetect` `max_volume` > -40 dB (guards against `MELEE_VOLUME` scaling the recorded effects).
  - Config also has `name` (the machine, matching the key label), `slots = 1`, `caps = ["gpu", "nvenc"]` (only advertised after `gpu_ready` passes; otherwise `[]`).
  - `Heartbeat(http, cfg, held: set[int])`: a thread that posts `/v1/clips/heartbeat` every 30 s. Ids in `lost` are killed like an owner-play pause, but no `fail` is posted (the job is someone else's now).
  - `run_once(cfg, http, now) -> str` does one claim → render → check → upload/fail and deletes its local replay and mp4 in every case. `main()` loops: it sleeps `poll_secs` while the owner is playing or `gpu_ready` is false, logging the reason once (fail loudly; never falls back).

- [ ] **Step 1: Failing tests** (`tests` use fakes for `run`, `http` and processes; no GPU, no game, no network).

```python
def test_clip_command_is_the_spec_format(): # exact list incl "--size","1280x720","--fps","60","--codec","h264","--music","off","--from","-55","--to","98"
def test_env_sets_volume_adapter_title_and_lock():
def test_iso_comes_from_env_and_is_never_sent(): # fake http records bodies/urls/headers: ISO path string appears in none
def test_owner_lock_pauses_and_an_unreadable_lock_counts_as_playing():   # [RF 5]
def test_owner_starting_mid_render_kills_it_and_hands_the_job_back():   # fake proc; lock appears at t=2 → kill called, POST fail {"reason":"paused"}   [RF 5]
def test_exit_codes_map_to_fail_reasons(): # 4→not_exact, 5→encoder, 6→error, 1→error
def test_no_gpu_or_no_nvenc_means_no_claim(): # gpu_ready False → http.claim never called
def test_engine_must_match_its_pin(): # exe bytes sha != engine_sha256 → refuse; path under worktrees/ → refuse
def test_a_quiet_or_wrong_clip_is_not_uploaded(): # parse fixtures of ffprobe JSON / volumedetect text: 1920x1080 → False; max_volume -60 dB → False
def test_local_files_are_deleted_after_every_outcome():
def test_claims_advertise_slots_and_caps(): # no GPU → caps [] ; gpu_ready → caps ["gpu","nvenc"], slots from config
def test_a_lost_lease_kills_the_render_without_a_fail(): # heartbeat answers lost [m] → kill, no POST fail, no PUT
```

- [ ] **Step 2: Run** `cd "E:\Projects\Melee Workspace" && python -m pytest tools/clips -q`. Expected: FAIL (module missing).
- [ ] **Step 3: Implement** the script with the signatures above. Before writing `clip_command`, run the pinned exe's `clip --help` once and confirm that `--from/--to/--size/--fps/--codec/--music` exist, and that it encodes with `h264_nvenc` only (no software fallback). If any flag is missing or a CPU fallback exists, stop and report: that needs a game-repo change outside this plan. `README.md` covers the config, `pythonw tools/clips/card_clip_worker.py --config scratch/clips/worker.toml` as a logon scheduled task, and `python3 coordinator.py machine set-caps desktop --caps <existing>,gpu,nvenc`.
- [ ] **Step 4: Run** the same. Expected: PASS. Then by hand on the desktop against a local server with a synthetic job on a real ladder replay you own (nothing committed): one clip renders at below-normal priority, `check_clip` passes, and the upload is `ready`.
- [ ] **Step 5: Commit** (workspace repo) `tools/clips: card clip worker (claim, NVENC render, owner-play pause)` + trailer.

### Task 11: Worker checkpoints, stream back-off and job order (after Task 10 works)

Added after the owner discussion on Dec 7. Measured today: a whole game's scan takes ~48 s (~190 fps, mostly CPU), and a render runs ~130 fps per job at 1080p. Target: a moment clip in a few seconds. The engine side lives in the **game repo** (`melee`, the rust-port branch), not in either repo of this plan. This task specifies that side's interface and the worker side here. Start it only once Task 10's worker has rendered a real clip end to end.

**Files:**
- Game repo (separate lane, its own plan step; listed so the worker has a contract): `melee.exe clip` gains `--checkpoint-dir DIR --checkpoint-every SECS` (scan/verify pass: write a state checkpoint every SECS of game time, named `<replay sha256>/<frame>.ckpt`) and `--resume-from FILE` (render: load that checkpoint, then play to FROM and render FROM..TO). A checkpoint carries the engine build id; a build mismatch is refused (exit 7), never loaded.
- Workspace repo: modify `tools/clips/card_clip_worker.py`, `tools/clips/test_card_clip_worker.py`, `tools/clips/README.md`, `tools/clips/worker.example.toml`

**Interfaces (worker):**
- Config: `checkpoint_dir` (default `<work_dir>/checkpoints`), `checkpoint_every_secs = 10`, `checkpoint_max_gb = 5`, `stream_probe` (a command printing JSON `{"live": bool, "dropped": int}`, e.g. the stream tool's status; empty = no stream on this machine), `stream_backoff_secs = 120`.
- `nearest_checkpoint(dir, replay_sha, from_frame, build) -> Path | None`: the highest `<frame>.ckpt` with `frame <= from_frame - 1`, made by `build` (stored beside it as `build.txt`); `None` otherwise.
- `clip_command(..., resume: Path | None)` adds `--resume-from` when given; with no checkpoint, the first render of a replay passes `--checkpoint-dir/--checkpoint-every` so later clips of the same game resume.
- `prune_checkpoints(dir, max_bytes)`: oldest replay folders go first; folders of another build are always removed.
- `stream_dropping(probe, last) -> tuple[bool, int]`: true when the probe reports `live` and `dropped` rose since the last poll. While true, the worker kills a running render (hands the job back as `paused`, as for owner-play) and claims nothing for `stream_backoff_secs`, advertising `slots: 0` on its claims and heartbeats meanwhile (a streaming machine otherwise advertises at most 1). **The stream always wins.** Renders still run at below-normal priority (Task 10).
- Job order: the worker runs moment-clip jobs before any full-game render job it may also hold (a local queue sorted by `kind`, `moment` first), matching the server's claim order (Task 4).

- [ ] **Step 1: Failing tests.**

```python
def test_nearest_checkpoint_is_the_last_one_before_from(): # ckpts 0,600,1200 (build b) → from 1300 → 1200.ckpt; from 1200 → 600.ckpt; build c → None
def test_resume_flag_only_with_a_checkpoint(): # clip_command(..., resume=p) has ["--resume-from", str(p)]; None → has "--checkpoint-dir", "--checkpoint-every", "10"
def test_checkpoints_of_another_build_are_pruned_first_then_the_oldest():
def test_a_dropping_stream_stops_the_render_and_backs_off(): # probe {"live":true,"dropped":3} then 5 → kill + fail "paused", no claim for 120 s (fake clock)
def test_a_live_stream_that_does_not_drop_does_not_back_off():
def test_no_probe_means_no_stream():
def test_moment_jobs_run_before_full_game_jobs():
def test_a_refused_checkpoint_falls_back_to_a_full_render(): # exit 7 with --resume-from → rerun without it, checkpoint folder removed
```

- [ ] **Step 2: Run** `python -m pytest tools/clips -q`. Expected: FAIL.
- [ ] **Step 3: Implement** the worker side. The engine flags come from the game-repo lane: until its build is pinned in the worker config, `resume` stays off (config `checkpoints = false`) and the worker behaves as in Task 10.
- [ ] **Step 4: Run.** Expected: PASS. Then by hand with the pinned build that has checkpoints: time one moment clip from a cold game (scan + render) and a second clip of the same game (resume). Record both times in the commit body against the "a few seconds" target, and check that both clips are frame-identical over FROM..TO to a full-replay render (compare decoded frame hashes with `ffmpeg -f framemd5` on the GPU-decoded output). A checkpoint must never change the picture.
- [ ] **Step 5: Commit** (workspace repo) `tools/clips: resume renders from replay checkpoints; the stream wins` + trailer.

### Task 12: Staging deploy notes and docs

**Files:**
- Modify: `docs/ladder.md` (new section "Card pages and clips"; "Configuration" gains `clip_max_bytes`), `docs/api.md` (the routes of Tasks 3–6, 8), `crates/server/src/clips.rs` and `card_view.rs` module docs (final pass)
- Test: none new. Run the full suite.

- [ ] **Step 1: Write the docs.** Routes and refusal codes (`lease`, `not_mp4`, `sha`, 413), the lease/heartbeat numbers (120 s / 30 s), slots and caps, idempotent upload, and `clips workers`. The clip window numbers. The visibility rule. Storage: `<replay_dir>/ladder-clips/`, deleted with its moment (`ON DELETE CASCADE` removes the row; note that the files are swept by hand until a cleanup exists) and kept as long as the replays. The worker key lifecycle (`autobracket admin clips key add desktop` prints the key once; store it on the desktop in `scratch/clips/worker.key`, never in git; revoke with `clips key revoke <id>`). Staging steps, in order: deploy the build to bracket.gsd.sh; confirm the `ladder-clips` directory is created on first upload and is covered by the replay backup (`docs/backup.md`); issue the worker key; run `clips backfill`; start the worker on the desktop; check one moment card page end to end. Production only with the rest.
- [ ] **Step 2: Run** `CARGO_TARGET_DIR=$HOME/tgt-cards RUSTC_WRAPPER= cargo test -j 6 -p autobracket-server`. Expected: PASS (all).
- [ ] **Step 3: Commit** `docs: card pages and moment clips (routes, worker key, staging)` + trailer. Then delete `$HOME/tgt-cards` build output at hand-back (disk hygiene).

---

## Self-review notes

- **Coverage:** Moment grants (move-cards spec part 5, prerequisite) → T1. The spec's pieces map to tasks as follows. 1 Route/page → T6, T8. 2 API → T6. 3 Binder → T9. 4 Clip jobs → T2–T4. 5 Worker → T10, T11 (checkpoints, stream back-off, job order; coordinator addition Dec 7). 6 Storage/serving → T5. The calls are covered too: the page identity → T6; visibility → T5, T6; replays and engine retry → T2, T4, T10; content → T8, T10; queueing/backfill → T2, T3; worker keys → T3; `any/<move>` → T6; moment-only clips → T2 (only moments are queued). Move/whiff grants record nothing (superseded).
- **Types:** `ClipState`, `window`, `queue`, `sweep`, `visible`, `view_path` and `parse_key` keep the same names and signatures in every task that uses them.
- **Proportion:** bodies are omitted except where an algorithm is decided here (window, claim order, visibility).
