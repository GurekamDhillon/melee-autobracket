# Ladder highlights Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Every counted ladder set gets up to three automatic highlight clips, either player can clip a moment of their own games, and the clips go to a public Highlights page, share links that unfurl in Discord and X, admin-featured strips around the site, and the Twitch idle loop. Each use is gated by its own privacy setting.

**Architecture:** The card clip pipeline (`crates/server/src/clips.rs`) becomes one job table, `clip_jobs`, with two kinds: `card` and `highlight`. A new `highlights` module owns the clip rows, the automatic picker (which reads the swings the recap worker already stores), visibility, serving and curation. The existing Python worker (`tools/clips/card_clip_worker.py`, workspace branch `tools/clip-worker`) learns job ids, 1080p highlights, a poster frame, a `director.json` gate and an optional mark. The GPU box ("Downstairs") runs it as a service. Box work is a hand-off checklist for the Claude session there.

**Tech Stack:** Rust (axum 0.8, sqlx/SQLite, tokio), plain JS/HTML/CSS assets inlined into pages (`src/routes/view.rs`), Node for the `*.mjs` script tests; Python 3.11 stdlib + pytest for the worker; ffmpeg with NVENC/CUDA on the box.

**Spec:** `docs/superpowers/specs/2026-12-11-ladder-highlights-design.md` (commit 9b425cb, approved by the owner Dec 11, including "Builder-check resolutions" and "Privacy (owner, Dec 11)"). Where the two disagree, the builder-check resolutions and the privacy table win: they are later.

## Execution notes

- **Worktree:** a new worktree `E:\Projects\Melee Workspace\worktrees\site-highlights`, branch `ladder-highlights`, off `site-download` (9b425cb or later). Tasks 1–13 run there. Tasks 14–16 run in `E:\Projects\clip-worker-wt` on branch `tools/clip-worker`. Task 17 is a hand-off document; no agent of ours runs it.
- **Site tests (WSL):**
  `wsl -d Debian -- bash -lc 'cd "/mnt/e/Projects/Melee Workspace/worktrees/site-highlights" && RUSTC_WRAPPER= CARGO_TARGET_DIR=$HOME/agent-targets/site-hl nice cargo test -p autobracket-server -j 4 --no-fail-fast'`
  For one file, add `--test <file>`. For one test, add `--test <file> <name>`. Node must be on PATH for the `*_js` tests. Run one gate at a time (memory rule).
- **Worker tests (Windows):** `python -m pytest tools/clips -q`, run in `E:\Projects\clip-worker-wt`.
- **Line endings:** keep each file's own. These files are CRLF; edit them without converting: `crates/server/src/testkit.rs`, `docs/ladder.md`, `tools/clips/card_clip_worker.py`, `tools/clips/test_card_clip_worker.py`, `tools/clips/README.md`. Check a file with `git ls-files --eol <path>`.
- **No `git stash`** (worktrees share one stash). Use a scratch commit or a diff file.
- **Migrations:** this plan uses `0034_clip_jobs.sql` and `0035_highlights.sql`. Both in-flight branches already take `0032` (`admin-live-sets`: `0032_ladder_set_presence.sql`; `ladder-loser-pick`: `0032_ladder_stage_rule.sql`), so one of them must become `0033`. sqlx applies a lower pending version after a higher applied one, so the merge order does not matter. A version used twice does. Before Task 1, run `ls crates/server/migrations` on the latest `site-download`. If 0034 or 0035 is taken, use the next free numbers.
- **Deploy:** the coordinator deploys. No task deploys, restarts a service, or touches the VPS or the box.
- **Commits:** one per task, message ending with
  ```
  Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
  Claude-Session: https://claude.ai/code/session_01DxRt2Q1QyvKqrUYpX4Sk23
  ```

## Merge prerequisites and conflict points

The two branches below are unmerged and uncommitted (working trees only, on 3cb1ab1). Do not plan or do their work. Merge whichever has landed on `site-download` into `ladder-highlights` before the task named.

| Branch (worktree) | Overlap | Effect on this plan |
|---|---|---|
| `admin-live-sets` (`site-adminlive`) | `assets/pages/admin.js` `TABS` (adds `["live", "Live sets", drawLive]`); `src/routes/admin_web.rs` (routes `/admin/api/ladder/live`, `/admin/api/ladder/sets/{id}/onair`); `src/routes/channel.rs` (new `pin_set`, `between_json`, `game_live`, `resolve` made `pub(crate)`); `src/channel.rs`; `tests/common/copy_rule.rs`; `docs/ladder.md`; migration `0032`. Its diff also rewrites whole files' line endings (e.g. `routes/channel.rs` shows 783 changed lines, 147 without whitespace). | **Prerequisite for Task 13**: the `live_onair` refusal belongs in its `pin_set`, so the admin "Put on stream" is refused too. Task 10 and Task 12 conflict with it textually (the `TABS` list; `routes/channel.rs` router). Merge it first if it has landed. Ask its owner to normalise line endings before merging. |
| `ladder-loser-pick` (`site-ladderstage`) | `assets/pages/ladder-set.js` (7 lines), `src/ladder/routes.rs` (10 lines), `src/routes/admin_web.rs` (5 lines), `docs/ladder.md`, migration `0032`. | Task 8 edits `ladder-set.js` and `ladder/routes.rs` nearby; the conflict is small. Not a prerequisite. |

## Global Constraints

- **GPU render only.** Every clip and poster frame is rendered on the box's NVIDIA GPU (headless wgpu + `h264_nvenc`; the mark and poster passes decode with `-hwaccel cuda`). The post pass's audio limiter and AAC encode run on the box's CPU, which is audio processing, not rendering. There is no CPU or software path for video, and the worker fails loudly without a GPU. The VPS never renders or transcodes.
- **No secrets printed or logged:** `cw_` worker keys and the channel overlay key (and any URL holding it, such as the box's `director.json` URL). Tests assert this where a key passes through.
- **Site copy rule:** player-facing strings are labels only. A new string of three or more words goes on `LABELS` in `crates/server/tests/common/copy_rule.rs` only if the spec's privacy table names it verbatim. Every other sentence or long label goes on `PENDING` for the owner, and the page ships with it as a placeholder.
- **Privacy settings, default On:** `hl_list`, `hl_share`, `hl_feature`, `hl_twitch`, `hl_opp_clip`, `live_onair` are `INTEGER NOT NULL DEFAULT 1` on `accounts`. A clip involves both players, so a use is allowed only if both players allow it. Turning a setting Off applies at the next request; no cache may hold a clip past it.
- **Visible** = job `ready`, not hidden, set `done` (not `void` or `disputed`), a ladder set (`event_id IS NULL`), not test data. Then the use's setting, for both players. `recaps_public` no longer gates highlights. It still gates card clips, which are not highlights.
- **Licence:** site code AGPL-3.0+ (new files carry no other licence).
- **Disc data never committed:** no ISO, no game-derived assets, no rendered footage in either repo. Test fixtures are synthetic.
- **No player CLI:** players act through the site only. The admin CLI is for the operator (coordinator).
- **Stream first:** the box worker claims nothing while `director.json` `set` is non-null, or while `director.json` cannot be read. A running job is handed back as `paused`. (Box load test, Dec 11: rendering while streaming skipped 0 frames at 1080p and at 720p. The gate stays because a spectate and a render at once is untested.)
- **Audio headroom:** every uploaded clip's true peak is ≤ −1 dBTP, measured with ffmpeg `ebur128=peak=true` (Task 16). Box load test: raw fixed-window clips peak at 0.0 dBFS.
- **Render cost (box load test):** an 8 s clip takes about 30 s wall time, because `clip` replays the game from frame −123; it is bound by capture and the pipe (about 43.5 fps), not by the GPU. Size per 8 s clip: 1080p 34.7 MB, 720p 15.8 MB. The 120 s lease with a 30 s heartbeat covers it.
- **`MELEE_FFMPEG`:** the worker always passes the resolved absolute ffmpeg path to the exe. ffmpeg is not on the box's PATH.
- **Limits fixed by the spec:** keep at most 3 automatic clips per set and at most 2 from one game. Automatic window: swing `from_frame - 90` to `to_frame + 90`, capped at 480 frames around the centre. Player clips: 240–480 frames (4–8 s), up to 5 per player per set, within 7 days of the set ending, only on counted games of done sets. Player clips claim first, then automatic clips, then cards. Hidden files are deleted 30 days after hiding. The playlist holds up to 20 clips.

## Review Focus

1. **A clip hidden, or a setting turned Off, while a copy is cached.** A person expects it gone at once, so serving must not rely on `max-age`. Highlight media is `Cache-Control: private, no-cache` with an `ETag`. After a hide, a conditional GET with the old `If-None-Match` gets 404, not 304. Test in Task 6.
2. **`director.json` unreachable, slow or malformed on the box.** A person expects the stream protected, so the worker treats it as on air: no claim, and the running job handed back. Test in Task 15.
3. **An old worker during the rollout** (no `highlight` cap; heartbeats with moment ids). It must never get a highlight job. Its heartbeat must renew the card job whose `ref_id` is that moment, even when the job id differs from the moment id. Test in Task 2.
4. **A set voided or disputed after its clips were picked** (an admin resolve). Its clips leave the page, the strips, the playlist and the share link, and its `.mp4` answers 404. Test in Task 6.
5. **A "clip this" request at the edges:** a window past the game's end or before frame −123, `to <= from`, over 8 s, a 6th clip, 7 days plus 1 s after the set ended, an opponent with `hl_opp_clip` Off, a viewer who is not one of the two players, no CSRF header. Each gets a clear refusal code and no row. Test in Task 8.

---

## Task 1: `clip_jobs` replaces `card_clips` (cards keep working)

**Files:**
- Create: `crates/server/migrations/0034_clip_jobs.sql`
- Modify: `crates/server/src/clips.rs` (every `card_clips` / `card_clip_engines` query; `queue`, `sweep`, `serve_clip`, `clip_name`, module docs)
- Modify: `crates/server/src/card_view.rs:110-133` (`clip_json`)
- Modify: `crates/server/tests/card_clips.rs`, `crates/server/tests/card_view.rs` (table SQL only)
- Test: `crates/server/tests/migrations.rs`

**Interfaces:**
- Produces: table `clip_jobs(id INTEGER PRIMARY KEY, job_kind TEXT NOT NULL CHECK (job_kind IN ('card','highlight')), ref_id INTEGER NOT NULL, prio INTEGER NOT NULL, season_id INTEGER NOT NULL, card_account INTEGER NULL, game_id INTEGER NOT NULL, side INTEGER NOT NULL, event_frame INTEGER NULL, from_frame, to_frame, state, reason, attempts, engine, claimed_by, claimed_at, file, sha256, bytes, poster TEXT NULL, created_at, updated_at, UNIQUE (job_kind, ref_id))`. The columns that keep `card_clips`' names keep its types and CHECKs. Indexes `clip_jobs_work (state, prio, season_id)` and `clip_jobs_worker (claimed_by, state, updated_at)`.
- Produces: table `clip_job_engines(job_id INTEGER NOT NULL REFERENCES clip_jobs(id) ON DELETE CASCADE, engine TEXT NOT NULL, created_at INTEGER NOT NULL, PRIMARY KEY (job_id, engine))`.
- Produces: trigger `clip_jobs_card_gone AFTER DELETE ON card_moments`, which deletes the `card` job whose `ref_id = OLD.id`. It replaces the old `ON DELETE CASCADE`.
- Produces in `clips.rs`: `pub enum JobKind { Card, Highlight }` with `as_str()` / `parse()`; `pub const PRIO_PLAYER: i64 = 0; pub const PRIO_AUTO: i64 = 1; pub const PRIO_CARD: i64 = 2;`; `pub fn clip_name(job: i64, sha: &str) -> String` (`<job>-<sha[..12]>.mp4`); `pub(crate) async fn card_job(conn: &mut SqliteConnection, moment: i64) -> Result<Option<i64>, sqlx::Error>` (job id of a moment's card job); `pub(crate) async fn serve_file(state: &AppState, name: &str, prefix: &str, cache: &'static str, get: bool, headers: &HeaderMap) -> Result<Response, ApiError>`, the byte-range, `ETag` and header logic of today's `serve_clip`, moved out unchanged, with `name` checked to start with `prefix`.

**Decision recorded here (spec vs code):** the spec says the migration renames the two existing files to `<job_id>-<sha12>.mp4`. A SQL migration cannot rename files. Instead, migrated rows keep `id = moment_id`, so their file names already are `<job_id>-<sha12>.mp4`. New jobs get ids above the largest migrated id, so nothing on disk changes.

- [ ] **Step 1: Write the failing migration test** `migration_0034_moves_card_clips_into_clip_jobs` in `tests/migrations.rs`. Follow the 0002 test's pattern: run the migrator truncated to versions ≤ 0031. Insert an account, a season, a done set, a game, a `card_moments` row (id 17), a `card_clips` row for moment 17 (`state 'ready'`, `file '17-abababababab.mp4'`, `attempts 1`, `engine 'e1'`) and a `card_clip_engines` row (17, 'e0'). Then `db::open`.
  ```rust
  let (id, kind, r, prio, file): (i64, String, i64, i64, String) = sqlx::query_as(
      "SELECT id, job_kind, ref_id, prio, file FROM clip_jobs").fetch_one(&pool).await.unwrap();
  assert_eq!((id, kind.as_str(), r, prio, file.as_str()), (17, "card", 17, 2, "17-abababababab.mp4"));
  let e: Vec<(i64, String)> = sqlx::query_as("SELECT job_id, engine FROM clip_job_engines").fetch_all(&pool).await.unwrap();
  assert_eq!(e, vec![(17, "e0".to_owned())]);
  let gone: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sqlite_master WHERE name IN ('card_clips','card_clip_engines')")
      .fetch_one(&pool).await.unwrap();
  assert_eq!(gone, 0);
  sqlx::query("DELETE FROM card_moments WHERE id = 17").execute(&pool).await.unwrap();
  assert_eq!(sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM clip_jobs").fetch_one(&pool).await.unwrap(), 0);
  ```
- [ ] **Step 2: Run it.** `... cargo test ... --test migrations migration_0034` → FAIL (`no such table: clip_jobs`).
- [ ] **Step 3: Write `0034_clip_jobs.sql`.** Create both tables and the trigger. Copy the rows with `id = moment_id, job_kind = 'card', ref_id = moment_id, prio = 2` (all other columns as they are; `poster` NULL). Copy the engines, then drop `card_clip_engines` and then `card_clips`. Put a header comment that names the spec and says why ids equal moment ids.
- [ ] **Step 4: Port `clips.rs` and `card_view.rs` to `clip_jobs`.** `queue` inserts `job_kind 'card', ref_id = moment, prio = PRIO_CARD` and conflicts on `(job_kind, ref_id)`. Every card query adds `job_kind = 'card'` and uses `ref_id` where it used `moment_id`, and the engine table becomes `clip_job_engines` keyed by job id. The legacy routes still take a moment in the path; resolve it with `card_job`. `serve_clip` keeps today's card rule (recap visibility) and calls `serve_file(state, &name, &format!("{job}-"), cache, get, headers)`. `remove_older` takes the job id.
- [ ] **Step 5: Port the test SQL.** In `tests/card_clips.rs` and `tests/card_view.rs`, rewrite only the raw SQL: `card_clips ... WHERE moment_id = ?` becomes `clip_jobs ... WHERE job_kind = 'card' AND ref_id = ?`, `card_clip_engines`/`moment_id` becomes `clip_job_engines`/`job_id` via the card job's id, and the `INSERT INTO card_clips` in `card_view.rs` gains `job_kind, ref_id, prio`. No assertion changes. These tests still use the legacy `/v1/clips/{moment}` routes on purpose: they are the alias regression suite.
- [ ] **Step 6: Run** `--test migrations --test card_clips --test card_view` → PASS. Then run the whole crate → PASS.
- [ ] **Step 7: Docs.** In `docs/ladder.md` "Card pages and clips" → "Clip jobs" and "Storage" (CRLF), rename the table, explain `job_kind`/`ref_id`, and note that migrated ids equal moment ids. Same rename in `docs/api.md` §9.
- [ ] **Step 8: Commit** `clips: one clip_jobs table (card jobs migrated, ids kept)`.

## Task 2: Worker API by job id, `job_kind`, priority, poster upload

**Files:**
- Modify: `crates/server/src/clips.rs` (claim, heartbeat, replay, upload, fail, workers; router; the `clip_max_bytes_defaults_and_bounds` unit test)
- Modify: `crates/server/src/ladder/config.rs:253` (`default_clip_max_bytes`)
- Create: `crates/server/tests/clip_jobs.rs`
- Modify: `docs/api.md` §9, `docs/ladder.md:582` (the config line, CRLF)

**Upload size (box load test, Dec 11):** an 8 s highlight at 1080p is 34.7 MB (720p: 15.8 MB; h264 High, AAC 48 kHz stereo at 192k). Today's default `clip_max_bytes` is 24 MiB, so every highlight upload would get 413. Raise the default to **48 MiB** (`48 << 20`). The 64 MiB bound stays. The coordinator checks that the staging and production `autobracket.toml` files set no lower value. VPS disk: plan for about 35 MB per highlight and about 105 MB per set.

**Interfaces:**
- Consumes: Task 1's `clip_jobs`, `JobKind`, `PRIO_*`, `card_job`.
- Produces routes (clip worker key): `GET /v1/clips/jobs/{job}/replay`, `PUT /v1/clips/jobs/{job}` (mp4; `X-Clip-Sha256`), `PUT /v1/clips/jobs/{job}/poster` (JPEG; `X-Clip-Sha256`), `POST /v1/clips/jobs/{job}/fail`. The legacy `/v1/clips/{moment}/...` routes stay; they resolve the card job by `ref_id` and answer as today.
- Produces: `pub const HIGHLIGHT_NEEDS: [&str; 3] = ["gpu", "nvenc", "highlight"];`, `pub const POSTER_MAX_BYTES: usize = 512 << 10;`, `pub fn poster_name(job: i64, sha: &str) -> String` (`<job>-<sha[..12]>.jpg`).
- Produces claim job JSON: `{"job", "job_kind", "moment" (card: the moment; highlight: null), "game_id", "port", "from", "to", "kind": "moment", "replay": "/v1/clips/jobs/{job}/replay", "lease_secs", "heartbeat_secs"}`.
- Produces heartbeat body: `{"jobs": [moment…] (legacy, card only), "job_ids": [job…], "engine", "slots", "caps"}`. Answer: `{"held", "lost"}` for `jobs` and `{"held_jobs", "lost_jobs"}` for `job_ids`. Both lists are optional, and the 32 cap applies to their sum.

- [ ] **Step 1: Write failing tests** in `tests/clip_jobs.rs`. Copy the helpers `app`, `account`, `season`, `done_set`, `worker_key`, `mp4`, `sha_hex` from `tests/card_clips.rs`. Insert a highlight job directly (`INSERT INTO clip_jobs (job_kind,'highlight', ref_id 900, prio 0, ...)` with a window) next to a card job.
  - `an_old_worker_never_gets_a_highlight_job`: claim with caps `["gpu","nvenc"]`, slots 4 → the jobs hold only `job_kind == "card"`.
  - `claims_take_player_then_auto_then_cards_newest_first`: a card job, auto jobs 1 and 2 (`prio 1`, created 10 and 20) and a player job (`prio 0`). Claim with `HIGHLIGHT_NEEDS`, slots 4 → order `[player, auto(20), auto(10), card]`.
  - `a_legacy_heartbeat_renews_the_card_job_by_moment`: a card job whose id ≠ its moment (insert one row first to shift ids). Claim it, then heartbeat `{"jobs":[moment]}` → `held == [moment]`, and `claimed_at` moved on that job's row.
  - `job_routes_upload_and_fail_by_job_id`: claim a highlight. `GET /v1/clips/jobs/{job}/replay` → 200. `PUT /v1/clips/jobs/{job}/poster` with `[0xFF,0xD8,0xFF,…]` → 200, and `poster` = `poster_name(job, sha)` with the file on disk. `PUT /v1/clips/jobs/{job}` → `state == "ready"` and `file == clip_name(job, sha)`. A second worker's `fail` → 409 `lease`.
  - `a_poster_is_a_small_jpeg`: no SOI → 400 `not_jpeg`; over `POSTER_MAX_BYTES` → 413 `too_large`; no lease → 409 `lease`.
  - `a_full_size_1080p_highlight_uploads`: a 36,000,000-byte body (an `ftyp` box, then zeros) on a default-config app → 200 `ready`. In `clips.rs`'s unit test, the default becomes `48 << 20`.
- [ ] **Step 2: Run** `--test clip_jobs` → FAIL (404 on the job routes; the highlight job handed to an old worker).
- [ ] **Step 3: Implement.** Raise `default_clip_max_bytes` to `48 << 20`. The claim query adds `prio` and the highlight gate: highlight rows only when the advert holds every `HIGHLIGHT_NEEDS`. Order by `prio, season_id DESC, CASE job_kind WHEN 'card' THEN ref_id ELSE -id END` (cards keep today's moment order; highlights go newest first). The job routes take `Path<i64>` job ids through a `job_of` like `moment_of`. Upload removes older files by job id. Poster upload is `upload_route`'s write-then-rename at `poster_name`, allowed while the lease is held or the job is `ready`. The heartbeat handles both lists. `workers_route` `jobs` lists job ids.
- [ ] **Step 4: Run** `--test clip_jobs --test card_clips` → PASS.
- [ ] **Step 5: Docs.** In `docs/api.md` §9, document the job routes, `job_kind`, `job_ids`, the poster route, the claim order and that the legacy routes are aliases kept until every worker is updated.
- [ ] **Step 6: Commit** `clips: worker API by job id, highlight jobs behind the highlight cap, poster upload`.

## Task 3: Highlights schema, privacy columns and the visibility rule

**Files:**
- Create: `crates/server/migrations/0035_highlights.sql`
- Create: `crates/server/src/highlights/mod.rs`
- Modify: `crates/server/src/lib.rs` (`pub mod highlights;`)
- Modify: `crates/server/src/testdata.rs` (export `pub(crate) const TEST_SET_SQL: &str`, the `s.id IN (...) OR s.a IN (...) OR s.b IN (...)` test that `is_test_ladder_set` uses, written for alias `s`)
- Test: unit tests in `highlights/mod.rs`

**Interfaces:**
- Produces: table `highlights(id INTEGER PRIMARY KEY, share_id TEXT NOT NULL UNIQUE, set_id INTEGER NOT NULL, game_id INTEGER NOT NULL, kind TEXT NOT NULL CHECK (kind IN ('auto_swing','auto_kill','player')), by_account INTEGER NULL, subject_side INTEGER NOT NULL CHECK (subject_side IN (0,1)), from_frame INTEGER NOT NULL, to_frame INTEGER NOT NULL, score REAL NULL, hidden_at INTEGER NULL, hidden_by INTEGER NULL, featured_at INTEGER NULL, featured_by INTEGER NULL, feature_rank INTEGER NULL, created_at INTEGER NOT NULL)`, with indexes on `set_id`, `created_at` and `feature_rank WHERE featured_at IS NOT NULL`. There is no `state` column: render state is read from `clip_jobs` (spec resolution).
- Produces: table `highlight_picks(set_id INTEGER PRIMARY KEY, picked_at INTEGER NOT NULL, made INTEGER NOT NULL)`; trigger `highlights_gone AFTER DELETE ON highlights`, which deletes the `highlight` job with `ref_id = OLD.id`; six `accounts` columns `hl_list, hl_share, hl_feature, hl_twitch, hl_opp_clip, live_onair INTEGER NOT NULL DEFAULT 1`.
- Produces in `highlights/mod.rs`:
  - `pub enum Use { List, Share, Feature, Twitch }`
  - `#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub struct Prefs { pub list: bool, pub share: bool, pub feature: bool, pub twitch: bool, pub opp_clip: bool, pub live_onair: bool }` with `pub const ALL_ON: Prefs`, `pub fn allows(&self, u: Use) -> bool`, and `pub fn renders(&self) -> bool` (any of list/share/feature/twitch is On)
  - `pub struct Facts { pub ready: bool, pub hidden: bool, pub set_state: String, pub bracket: bool, pub test: bool, pub featured: bool }`
  - `pub fn visible(f: &Facts, u: Use, a: &Prefs, b: &Prefs) -> bool`: base visibility, then both players allow `u`; `Use::Feature` also needs `f.featured`
  - `pub async fn prefs(conn: &mut SqliteConnection, account: i64) -> Result<Prefs, sqlx::Error>`
  - `pub struct Clip { pub id: i64, pub share_id: String, pub set_id: i64, pub game_id: i64, pub a: i64, pub b: i64, pub kind: String, pub subject_side: i64, pub job_id: Option<i64>, pub file: Option<String>, pub poster: Option<String>, pub facts: Facts, pub prefs: (Prefs, Prefs) }`
  - `pub async fn load(conn: &mut SqliteConnection, share_id: &str) -> Result<Option<Clip>, sqlx::Error>`
  - `pub fn may(c: &Clip, u: Use, viewer: Option<i64>) -> bool`: `visible(...)`. For `Use::Share` only, a viewer who is `a` or `b` passes the use check but not the base check (a hidden clip is 404 to everyone).
  - `pub(crate) const BASE_SQL: &str` (a WHERE fragment over aliases `h` highlights, `j` clip_jobs, `s` ladder_sets, `xa`/`xb` accounts, embedding `TEST_SET_SQL`) and `pub(crate) fn use_sql(u: Use) -> &'static str` (`"xa.hl_list = 1 AND xb.hl_list = 1"`, …; Feature adds `h.featured_at IS NOT NULL`)
  - `pub fn new_share_id() -> String` (32 lowercase hex, like `recap::new_share_id`) and `pub fn is_share_id(s: &str) -> bool`.

- [ ] **Step 1: Write the failing unit tests** in `highlights/mod.rs`:
  ```rust
  #[test] fn a_use_needs_both_players() {
      let off = Prefs { list: false, ..Prefs::ALL_ON };
      let f = facts_ok();
      assert!(visible(&f, Use::List, &Prefs::ALL_ON, &Prefs::ALL_ON));
      assert!(!visible(&f, Use::List, &Prefs::ALL_ON, &off));
      assert!(!visible(&f, Use::List, &off, &Prefs::ALL_ON));
      assert!(visible(&f, Use::Share, &off, &off), "another use is unaffected");
  }
  #[test] fn base_visibility_blocks_everything() {
      for f in [Facts { hidden: true, ..facts_ok() }, Facts { ready: false, ..facts_ok() },
                Facts { set_state: "void".into(), ..facts_ok() }, Facts { set_state: "disputed".into(), ..facts_ok() },
                Facts { bracket: true, ..facts_ok() }, Facts { test: true, ..facts_ok() }] {
          for u in [Use::List, Use::Share, Use::Feature, Use::Twitch] { assert!(!visible(&f, u, &Prefs::ALL_ON, &Prefs::ALL_ON)); }
      }
  }
  #[test] fn feature_needs_a_feature() { assert!(!visible(&Facts { featured: false, ..facts_ok() }, Use::Feature, &Prefs::ALL_ON, &Prefs::ALL_ON)); }
  #[test] fn renders_unless_every_use_is_off() {
      let none = Prefs { list: false, share: false, feature: false, twitch: false, ..Prefs::ALL_ON };
      assert!(!none.renders()); assert!(Prefs { twitch: true, ..none }.renders());
      assert!(Prefs { opp_clip: false, live_onair: false, ..Prefs::ALL_ON }.renders(), "not uses");
  }
  ```
  Here `facts_ok()` is a test helper (ready, not hidden, `done`, ladder, not test, featured).
- [ ] **Step 2: Run** `cargo test -p autobracket-server --lib highlights` → FAIL (no module).
- [ ] **Step 3: Write `0035_highlights.sql` and implement the types and functions** listed above.
- [ ] **Step 4: Run** `--lib highlights` and `--test migrations` → PASS.
- [ ] **Step 5: Commit** `highlights: schema, per-use privacy columns, the visibility rule`.

## Task 4: Picking automatic moments (pure)

**Files:**
- Create: `crates/server/src/highlights/pick.rs`
- Test: unit tests in the same file

**Interfaces:**
- Consumes: `winprob::{Swing, SwingKind}` (`from_frame`, `to_frame`, `by_port`, `kind`, `delta`), the shape `recap/worker.rs` stores in `game_winprob.swings_json`.
- Produces:
  - `pub const PAD: i32 = 90; pub const CAP: i32 = crate::clips::CAP; pub const KEEP_PER_SET: usize = 3; pub const KEEP_PER_GAME: usize = 2; pub const STOCK_BONUS: f32 = 0.05; pub const DECIDER_BONUS: f32 = 0.10; pub const DECIDER_TAIL: i32 = 120;`
  - `pub struct GameSwings { pub game_id: i64, pub game_no: i64, pub port_a: u8, pub port_b: u8, pub last_frame: i32, pub last_game: bool, pub swings: Vec<Swing> }`
  - `#[derive(Clone, Debug, PartialEq)] pub struct Candidate { pub game_id: i64, pub game_no: i64, pub side: u8, pub from: i32, pub to: i32, pub score: f32, pub kill: bool }`
  - `pub fn swing_window(s: &Swing, last_frame: i32) -> (i32, i32)`: `from_frame - 90 .. to_frame + 90`. If longer than `CAP`, it is `CAP` frames centred on the swing's centre. Clamped to `clips::FIRST_FRAME ..= last_frame`.
  - `pub fn score(s: &Swing, decider: bool) -> f32`: `delta.abs()`, `+ STOCK_BONUS` for `SwingKind::Stock`, `+ DECIDER_BONUS` when `decider`.
  - `pub fn candidates(g: &GameSwings) -> Vec<Candidate>`: one per swing whose `by_port` is `port_a` or `port_b` (others skipped). `side` 0 for `port_a`. `decider` = `g.last_game && kind == Stock && to_frame >= last_frame - DECIDER_TAIL`.
  - `pub fn merge(c: Vec<Candidate>) -> Vec<Candidate>`: within one game, overlapping windows merge. The merged score is the sum and `kill` is any. The `side` comes from the highest-scoring member. The window is the union, re-capped to `CAP` around the highest-scoring member's centre.
  - `pub fn top(c: Vec<Candidate>) -> Vec<Candidate>`: by score descending, then `game_no`, then `from`. At most `KEEP_PER_GAME` per game and `KEEP_PER_SET` in all.

**Decision recorded here (spec vs code):** the spec's "bonus for kills at high percent" cannot be computed. Stored swings carry no percent, and the builder-check resolution forbids re-parsing replays. A `Stock` swing gets a flat `STOCK_BONUS` instead.

**Decision recorded here (`melee.exe clip --auto --max N --min-score S`):** the engine's own moment picker exists, but this plan does not use it. The spec makes the site's picker, which works from stored swings, authoritative. Running `--auto` would replay the whole game on the box (about 30 s each) just to pick candidates, and it would put the choice of clips on the box rather than the site. It could later help as a second opinion that adjusts scores, if the owner wants that.

- [ ] **Step 1: Write failing unit tests:**
  - `windows_pad_ninety_and_cap_around_the_centre`: swing 1000..1100 → (910, 1190). Swing 1000..1500 → centre 1250 → (1010, 1490). Swing −120..−100 → from −123. Swing ending at `last_frame − 10` → to = `last_frame`.
  - `scores_add_the_stock_and_decider_bonuses`: Hit 0.2 → 0.2; Stock 0.2 → 0.25; Stock decider −0.2 → 0.35.
  - `overlaps_merge_and_keep_the_best_side`: a Hit 0.1 by `port_b` at 1000..1050 and a Stock 0.3 by `port_a` at 1100..1150 → one candidate, score 0.45, `kill`, side 0. A third, disjoint swing stays separate.
  - `top_three_per_set_at_most_two_per_game`: game 1 with scores 0.9, 0.8, 0.7 and game 2 with 0.1 → [0.9, 0.8, 0.1].
  - `swings_by_an_unknown_port_are_skipped`.
- [ ] **Step 2: Run** `--lib highlights::pick` → FAIL.
- [ ] **Step 3: Implement** the functions above.
- [ ] **Step 4: Run** → PASS.
- [ ] **Step 5: Commit** `highlights: pick top moments from stored swings`.

## Task 5: The picker runs after a set is counted and queues renders

**Files:**
- Modify: `crates/server/src/highlights/pick.rs` (`pick_sets`)
- Modify: `crates/server/src/highlights/mod.rs` (`create`)
- Modify: `crates/server/src/clips.rs` (`queue_highlight`; the claim's render gate)
- Modify: `crates/server/src/recap/worker.rs` (`run` loop)
- Modify: `crates/server/src/testdata.rs` (`remove` deletes the test sets' highlights)
- Create: `crates/server/tests/highlights.rs`

**Interfaces:**
- Consumes: Task 4's `candidates/merge/top`, Task 3's tables, Task 2's claim.
- Produces:
  - `pub async fn create(conn: &mut SqliteConnection, set: i64, game: i64, kind: &str, by: Option<i64>, side: u8, from: i32, to: i32, score: Option<f32>, now: i64) -> Result<(i64, String), sqlx::Error>`: inserts the highlight and its job, and returns `(highlight id, share id)`.
  - `pub async fn queue_highlight(conn: &mut SqliteConnection, highlight: i64, now: i64) -> Result<i64, sqlx::Error>`: a `clip_jobs` row with `job_kind 'highlight'`, `ref_id = highlight`, `prio` 0 for `player` and 1 otherwise, `season_id` from the set, `game_id`, `side`, the window and `state 'queued'`. Returns the job id. Idempotent on `(job_kind, ref_id)`.
  - `pub async fn pick_sets(state: &AppState, now: i64) -> Result<usize, sqlx::Error>`: up to 20 sets per call, newest `ended_at` first. It takes a set when its state is `done`, `event_id IS NULL`, it is not test data, it is not in `highlight_picks`, it has no game `pending` or `disputed`, and every counted game has a `game_winprob` row. Candidates come only from counted games whose `game_winprob.state = 'done'`, whose ports are known and whose replay file exists at `<replay_dir>/ladder/<set>/<sha>.slp`. Writes the highlights (`kind` = `auto_kill` if `kill`, else `auto_swing`; `subject_side` = `side`) and the `highlight_picks` row in one write transaction. Returns how many sets it picked.
  - Claim render gate (in the Task 2 claim query): a highlight job is claimable only if both players `renders()` (SQL over the six columns).
- `recap::worker::run` calls `highlights::pick::pick_sets` once per loop, after `step`/`models_step`, and logs the count when it is above zero. A failure is logged with `warn!`, as `step`'s are.

- [ ] **Step 1: Write failing integration tests** in `tests/highlights.rs`. Helpers: `done_set`, `counted_game(db, set, no, port_a, port_b, last_frame, sha)` (also writes a dummy `.slp` under `replay_dir`), `winprob(db, game, &[Swing])` (inserts `game_winprob` with `state 'done'` and `swings_json` as `serde_json::to_string`).
  - `a_done_set_gets_its_top_three_once`: 2 games, 5 swings → `pick_sets` = 1 → 3 highlights and 3 queued `highlight` jobs. A second `pick_sets` → 0, with no new rows.
  - `disputed_void_bracket_and_test_sets_get_none`: each case → `pick_sets` = 0, no rows.
  - `a_set_waits_for_every_game_to_be_counted_and_analysed`: a game without a `game_winprob` row → 0. Add the row → 1.
  - `a_missing_replay_gives_no_candidate_from_that_game`.
  - `nothing_renders_when_every_use_is_off_for_either_player`: player b turns all four uses Off → a highlight-capable claim gets no highlight job. One On again → claimable.
  - `a_fake_worker_renders_a_highlight_end_to_end`: claim with `HIGHLIGHT_NEEDS`, fetch the replay, upload a poster and an mp4 → the job is `ready` and the file `<job>-<sha12>.mp4` exists.
  - `removing_test_data_removes_its_highlights_and_jobs`.
- [ ] **Step 2: Run** `--test highlights` → FAIL.
- [ ] **Step 3: Implement** `create`, `queue_highlight`, `pick_sets`, the claim gate, the loop call and the test-data removal.
- [ ] **Step 4: Run** `--test highlights --test clip_jobs --test recaps` → PASS.
- [ ] **Step 5: Docs.** Add a new "Highlights" section to `docs/ladder.md` (CRLF): the picker, its constants, when it runs, the render gate.
- [ ] **Step 6: Commit** `highlights: pick after a set is counted, queue renders`.

## Task 6: Serving, listing, hide/unhide and the 30-day purge

**Files:**
- Create: `crates/server/src/highlights/routes.rs`
- Modify: `crates/server/src/highlights/mod.rs` (`hide`, `unhide`, `purge_hidden`, `list`)
- Modify: `crates/server/src/routes/mod.rs` (merge `crate::highlights::routes::router()` beside `crate::clips::router()`)
- Modify: `crates/server/src/recap/worker.rs` (call `purge_hidden` in the loop)
- Test: `crates/server/tests/highlights.rs`

**Interfaces:**
- Consumes: Task 3's `load`, `may`, `BASE_SQL`, `use_sql`; Task 1's `serve_file`.
- Produces routes (404 without `[ladder]`, as the clip routes):
  - `GET /clips/{share_id}.mp4`: `Use::Share`. With `?download=1`, `Content-Disposition: attachment; filename="melee-rs-<share_id>.mp4"`.
  - `GET /clips/{share_id}.jpg`: the poster, under the same rule.
  - `GET /highlights/media/{share_id}.mp4`: `Use::List`, or `Use::Feature`. This is what the Highlights page and the featured strips play.
  - `GET /v1/highlights?player=<account>&char=<ext id>&before=<highlight id>`: `{"clips": [ClipJson], "next": <id>|null}`, 30 per page, newest first, `Use::List` via SQL. A player filter uses that player's own `hl_list` too (both players' always apply).
  - `GET /v1/highlights/{share_id}`: one `ClipJson` under `Use::Share` (players of the set pass the use check).
- Produces: `ClipJson = {"share_id", "kind", "created_at", "set_id", "game_no", "stage", "players": [{"id", "name", "char", "costume"}, …] (side a first), "subject": 0|1, "media", "poster" (null without one), "duration_frames"}`. Never a connect code.
- Produces: `pub async fn hide(conn, id: i64, by: i64, now: i64) -> Result<bool, sqlx::Error>`, `pub async fn unhide(conn, id: i64, now: i64) -> Result<bool, sqlx::Error>` (re-queues the job when its `reason` is `purged`), `pub async fn purge_hidden(state: &AppState, now: i64) -> Result<usize, ApiError>` (deletes the files of highlights hidden for 30 days or more; job → `state 'none', reason 'purged', file NULL, poster NULL`). `pub const PURGE_AFTER_SECS: i64 = 30 * 86_400;`
- All highlight media: `Cache-Control: private, no-cache`, `ETag` = sha, `Vary: Cookie`; a 404 is `no-store`.

- [ ] **Step 1: Write failing tests** in `tests/highlights.rs` (a ready clip comes from Task 5's fake-worker helper):
  - `a_ready_clip_is_served_by_share_link_and_listed`: `/clips/{s}.mp4` 200 `video/mp4`, a `Range` → 206; `/clips/{s}.jpg` 200; `/v1/highlights` lists it; `/v1/highlights/{s}` 200.
  - `a_hidden_clip_is_404_everywhere_even_with_a_cached_etag` (Review Focus 1): read the `ETag`, then `hide`. `/clips/{s}.mp4` with `If-None-Match: <etag>` → 404 (not 304); `.jpg`, `/highlights/media/{s}.mp4`, `/v1/highlights/{s}` → 404; the list omits it; a set player also gets 404. `unhide` → 200 again.
  - `a_set_resolved_void_or_disputed_later_hides_its_clips` (Review Focus 4): `UPDATE ladder_sets SET state = 'void'` → all 404 and the list is empty. The same for `disputed`.
  - `share_off_is_404_except_to_the_two_players`: b sets `hl_share = 0` → anonymous 404 on `.mp4`, `.jpg` and `/v1/highlights/{s}`; player a (web session) 200; `/highlights/media/{s}.mp4` still 200 (list is On).
  - `list_off_drops_the_clip_from_the_list_and_media`: a sets `hl_list = 0` → the list omits it, `/highlights/media/{s}.mp4` 404, the share link 200.
  - `the_list_and_the_single_check_agree`: for each of the 16 combinations of (a.list, b.list, hidden, set state ∈ {done, void}), the clip is in `/v1/highlights` iff `highlights::visible(.., Use::List, ..)`.
  - `hidden_files_are_purged_after_thirty_days_and_unhide_re_queues`: hide at t, `purge_hidden(t + PURGE_AFTER_SECS - 1)` → 0 and the file is kept. `purge_hidden(t + PURGE_AFTER_SECS)` → 1, the file is gone and the job is `none/purged`. `unhide` → the job is `queued` with `attempts 0`.
  - `media_is_never_publicly_cached`: `Cache-Control` = `private, no-cache` on 200 and `no-store` on 404.
- [ ] **Step 2: Run** `--test highlights` → FAIL.
- [ ] **Step 3: Implement** the routes and functions. The share and media routes call `load` + `may`, then `serve_file(state, file, &format!("{job}-"), "private, no-cache", get, headers)`. A conditional request is answered only after the visibility check.
- [ ] **Step 4: Run** `--test highlights --test card_clips` → PASS.
- [ ] **Step 5: Docs.** `docs/api.md`: a new §10 "Highlights" with the routes, `ClipJson` and the cache rule. `docs/ladder.md` "Highlights": visibility, hide, purge.
- [ ] **Step 6: Commit** `highlights: serving, listing, hide/unhide, purge after 30 days`.

## Task 7: Account privacy settings

**Files:**
- Modify: `crates/server/src/routes/account.rs`
- Modify: `crates/server/assets/pages/account.html`, `account.js`, `account.css`
- Modify: `crates/server/tests/common/copy_rule.rs` (`LABELS`)
- Test: `crates/server/tests/recaps.rs` (the existing settings test), new `crates/server/tests/account_settings.rs`

**Interfaces:**
- Produces: `GET /account/api/settings` → `{"recaps_public", "hl_list", "hl_share", "hl_feature", "hl_twitch", "hl_opp_clip", "live_onair"}`, all booleans. `POST` takes any subset of those keys (each `Option<bool>`, `deny_unknown_fields`), writes the given ones in one statement, and answers 204. An empty body → 400.
- Labels, verbatim from the spec's table: "Public recaps", "Highlights page", "Share links", "Featured on site", "On Twitch", "Clips by opponents", "Live on stream". Add the three-word ones ("Featured on site", "Clips by opponents", "Live on stream") to `LABELS` under a comment `// account privacy settings (owner, Dec 11 spec table)`. The page shows no explanatory sentences. If the implementer wants one, it goes on `PENDING` and is not shown.

**Decision recorded here (spec vs code):** the account page now labels `recaps_public` "Show my set recaps publicly" (owner OK Dec 5). The Dec 11 table names it "Public recaps". The plan uses the table's label and leaves the old string on `LABELS`, harmlessly. The coordinator should confirm with the owner.

- [ ] **Step 1: Write failing tests** in `tests/account_settings.rs`:
  - `every_setting_defaults_on`: a new account's GET → all seven `true`.
  - `each_setting_saves_alone`: POST `{"hl_twitch": false}` → GET shows only `hl_twitch` false. POST `{"recaps_public": false}` still works (the existing test in `recaps.rs` stays green).
  - `unknown_or_empty_bodies_are_refused`: `{}` → 400; `{"hl_nope": true}` → 400; no CSRF header → 403 (as `WebUser` does today).
- [ ] **Step 2: Run** `--test account_settings` → FAIL.
- [ ] **Step 3: Implement** the API. On the page, add one switch row per setting, reusing the existing switch markup and `toggle()`, generalised to a key.
- [ ] **Step 4: Run** `--test account_settings --test recaps --test ladder` (the `ladder` copy checks scan every page) → PASS.
- [ ] **Step 5: Docs.** `docs/api.md` §8.2 Account: the seven keys. `docs/ladder.md` "Highlights" → "Privacy": the table and the both-players rule.
- [ ] **Step 6: Commit** `account: one setting per use of a player's games`.

## Task 8: "Clip this" for the set's two players

**Files:**
- Create: `crates/server/src/highlights/player.rs`
- Modify: `crates/server/src/highlights/routes.rs` (router)
- Modify: `crates/server/assets/pages/ladder-set.js`, `ladder-set.html`, `ladder-procedure.css` (the set page's style block)
- Test: `crates/server/tests/highlights.rs`, `crates/server/tests/ladder_procedure_js.mjs`-style script test only if the scrubber's frame math is factored into a pure function (`clipWindow(startFrame, seconds, firstFrame, lastFrame)`)

**Interfaces:**
- Consumes: Task 5's `create` (kind `player`, `by = Some(caller)`, `side` = the caller's side, `score = None`).
- Produces:
  - `GET /ladder/api/sets/{id}/games/{n}/clips` (`WebUser`, one of the set's two players) → 200 `{"series": [[frame, p], …] | null, "lower_port", "side_a_port", "first_frame": -123, "last_frame", "mine": [ClipJson-lite {share_id, from, to, state}], "used", "limit": 5, "open_until"}`. → 202 `{"waiting": true}` while the game has no `game_winprob` row (the recap worker takes every counted game without one, so the set is already queued; the page retries in 10 s). `series` is null when the row is `unusable`.
  - `POST /ladder/api/sets/{id}/games/{n}/clips {"from", "to"}` (`WebUser` + CSRF) → 201 `{"share_id"}`.
  - `pub const PLAYER_LIMIT: i64 = 5; pub const OPEN_SECS: i64 = 7 * 86_400; pub const MIN_FRAMES: i32 = 240;`
  - `pub fn snap(from: i32, to: i32, last_frame: i32) -> Result<(i32, i32), &'static str>`: `to <= from` → `bad_window`. Clamp to `FIRST_FRAME ..= last_frame`. Longer than `CAP` → `to = from + CAP`. Shorter than `MIN_FRAMES` → extend `to`, then `from`, within the game. A game too short for 240 frames → `bad_window`.
- Refusal codes: 401 signed out; 404 `no_game` (not a counted game of a done ladder set, or the caller is not one of the two players: one answer, so a stranger learns nothing); 400 `bad_window`; 409 `limit` (5 used in this set); 409 `closed` (`now > ended_at + OPEN_SECS`); 403 `opp_clip_off` (the opponent's `hl_opp_clip` is Off). Test data sets → 404 `no_game`.

**Decision recorded here (spec gap):** the spec says a game without a win% series "queues the recap worker for that set first and answers 202". The worker has no queue to add to: a counted game without a `game_winprob` row is the queue. So the GET answers 202 while waiting. The POST needs only `last_frame` and never waits.

- [ ] **Step 1: Write failing tests** (Review Focus 5):
  - `snap_clamps_caps_and_extends` (unit, in `player.rs`): `snap(100, 50, 9000)` → `Err("bad_window")`; `snap(-200, 100, 9000)` → `(-123, 117)`; `snap(0, 900, 9000)` → `(0, 480)`; `snap(8900, 8950, 9000)` → `(8760, 9000)`; `snap(0, 100, 200)` → `Err("bad_window")`.
  - `a_player_clips_their_own_game`: POST → 201. The highlight has `kind 'player'`, `by_account` = caller, `subject_side` = caller's side, and the job has `prio 0`. It appears in GET `mine`.
  - `clip_refusals`: one request per case (non-player 404 `no_game`; signed out 401; no CSRF 403; 6th clip 409 `limit`; `ended_at + OPEN_SECS + 1` 409 `closed`; opponent `hl_opp_clip = 0` 403 `opp_clip_off`; void set 404 `no_game`; pending game 404 `no_game`). Each case leaves the highlight count unchanged.
  - `the_timeline_waits_for_win_percent`: no `game_winprob` → 202 `{"waiting": true}`; `unusable` → 200 with `series: null`.
- [ ] **Step 2: Run** `--test highlights --lib highlights::player` → FAIL.
- [ ] **Step 3: Implement** the routes. On the set page, the games table gets a **Clip** button per counted game, only for the two players of a done set inside the window. It opens a panel: an SVG win% line over the game (from `series`), a start slider, a length select of 4 to 8 s, and a **Clip** submit. Labels only: "Clip", "Length", "Start", "Queued", "Ready", "Failed", "Limit". Refusal codes map to short labels; any sentence goes to `PENDING`.
- [ ] **Step 4: Run** `--test highlights --test ladder --test ladder_procedure_js` → PASS.
- [ ] **Step 5: Docs.** `docs/api.md` §10: both routes and the refusal codes. `docs/ladder.md` "Highlights" → "Clip this".
- [ ] **Step 6: Commit** `highlights: players clip a moment of their own games`.

## Task 9: The Highlights page, the share page and its unfurl

**Files:**
- Create: `crates/server/assets/pages/highlights.html`, `highlights.js`, `highlights.css`, `highlight.html`, `highlight.js`, `highlight-embed.html`
- Modify: `crates/server/src/routes/view.rs` (`SOURCES`, `PAGE_CSS`; a `media_csp` for these pages; an `embed_csp`)
- Modify: `crates/server/src/highlights/routes.rs` (page routes and head tags)
- Modify: `crates/server/assets/shell.html` (top nav and footer nav: "Highlights" after "Watch")
- Modify: `crates/server/tests/site_structure.rs` (both nav label lists gain "Highlights" after "Watch"; the footer link list gains `("Highlights", "/highlights")`)
- Test: `crates/server/tests/highlights.rs`, `crates/server/tests/ladder.rs` (copy checks run over every assembled page)

**Interfaces:**
- Consumes: Task 6's JSON and media routes.
- Produces routes:
  - `GET /highlights`: the grid page. It reads `/v1/highlights`, has a player and a character filter, and shows muted previews (`<video muted preload="metadata" poster=…>`, playing on hover or focus).
  - `GET /highlights/{share_id}`: the share page (404 unless `Use::Share` allows; players pass). It shows the clip, both players, their characters, the stage, a set link, and a download link (`/clips/{s}.mp4?download=1`).
  - `GET /highlights/{share_id}/embed`: a video-only page for `twitter:player`, under the same rule.
- Head tags on the share page via `view::meta_tags`: `og:type video.other`, `og:site_name`, `og:title` (the names, as in `recap::share_title`'s style), `og:url`, `og:video` = `og:video:secure_url` = `{site}/clips/{s}.mp4`, `og:video:type video/mp4`, `og:video:width 1920`, `og:video:height 1080`, `og:image` = `{site}/clips/{s}.jpg` (only when a poster exists), `twitter:card player`, `twitter:player {site}/highlights/{s}/embed`, `twitter:player:width 1920`, `twitter:player:height 1080`, `twitter:player:stream {site}/clips/{s}.mp4`, `twitter:player:stream:content_type video/mp4`, `twitter:image` (with a poster). The response is per viewer and `unlisted`, as `recap_head` does.
- CSP: the two pages add `media-src 'self'`. The embed page also has `frame-ancestors https://twitter.com https://*.twitter.com https://x.com https://*.x.com`, and it is the only page with that.
- Labels: "Highlights", "Player", "Character", "All", "Download", "Set", "Game".

- [ ] **Step 1: Write failing tests:**
  - `the_share_page_unfurls_as_a_video`: GET `/highlights/{s}` → 200. The HTML holds `og:video` = `{site}/clips/{s}.mp4`, `og:video:width` 1920, `twitter:card` `player`, `twitter:player` `{site}/highlights/{s}/embed`, and `og:image` when a poster exists (absent without one).
  - `share_pages_follow_the_share_rule`: hidden → 404 for the page and the embed; `hl_share` Off → anonymous 404, players 200.
  - `only_the_embed_may_be_framed_by_x`: the embed's CSP holds `frame-ancestors https://twitter.com`; the share page's holds `frame-ancestors 'none'`; both hold `media-src 'self'`.
  - In `tests/site_structure.rs`: the updated nav lists.
- [ ] **Step 2: Run** `--test highlights --test site_structure` → FAIL.
- [ ] **Step 3: Implement** the pages (site components and tokens only; brand kit look) and the routes.
- [ ] **Step 4: Run** `--test highlights --test site_structure --test ladder --test view` → PASS. Every new string passes `copy_rule::sentence_like`, or sits on `PENDING`.
- [ ] **Step 5: Docs.** `docs/api.md` §10: the pages. `docs/ladder.md` "Highlights": the share card.
- [ ] **Step 6: Commit** `highlights: Highlights page, share page with video unfurl`.

## Task 10: Admin Highlights section

**Files:**
- Create: `crates/server/src/highlights/admin.rs`
- Modify: `crates/server/src/routes/admin_web.rs` (merge `highlights::admin::router()`, or add its routes)
- Modify: `crates/server/assets/pages/admin.js` (`TABS` gains `["highlights", "Highlights", drawHighlights]`; conflict point with `admin-live-sets`)
- Test: `crates/server/tests/highlights.rs`

**Interfaces:**
- Consumes: Task 6's `hide`/`unhide`; Task 3's `prefs`.
- Produces (`AdminUser`; every write audited as `highlight.feature|unfeature|hide|unhide|rank` with the highlight id as the target):
  - `GET /admin/api/highlights?before=<id>` → `{"clips": [{…ClipJson, "id", "state" (job state), "reason", "hidden_at", "featured_at", "feature_rank", "blocked": ["list"|"share"|"feature"|"twitch", …]}], "next"}`. Every clip, hidden ones too, newest first, 50 per page.
  - `POST /admin/api/highlights/{id}/feature` → 204. The clip gets `feature_rank = max + 1`. 409 `feature_off` when either player's `hl_feature` is Off. 409 `not_ready` unless the job is `ready`.
  - `POST /admin/api/highlights/{id}/unfeature`, `/hide`, `/unhide` → 204.
  - `POST /admin/api/highlights/{id}/rank {"rank": n}` → 204. The featured list is renumbered 1..N with this clip at `n` (clamped).
- The page section lists rows with a preview, the names, the state, chips for `blocked` uses, and the buttons **Feature**, **Unfeature**, **Hide**, **Unhide**, **Up**, **Down**. The rank buttons call `rank`. The page uses the existing `armed()` two-click pattern for Hide.

- [ ] **Step 1: Write failing tests:**
  - `admins_feature_rank_and_hide`: feature three clips → ranks 1, 2, 3; `rank` the third to 1 → order [3, 1, 2]. Hide → the public list omits it and the admin list keeps it with `hidden_at`. The audit holds the actions.
  - `feature_is_refused_when_a_player_said_no`: b has `hl_feature = 0` → 409 `feature_off`. A clip featured earlier drops out of `Use::Feature` (Task 11's endpoint) without the row changing.
  - `admin_routes_need_an_admin`: a plain player → 403/404 as the other admin routes answer.
- [ ] **Step 2: Run** `--test highlights` → FAIL.
- [ ] **Step 3: Implement** the API and the admin section.
- [ ] **Step 4: Run** `--test highlights --test admin_web` → PASS.
- [ ] **Step 5: Docs.** `docs/api.md` §8.3 Admin web: the routes.
- [ ] **Step 6: Commit** `admin: Highlights section (feature, rank, hide)`.

## Task 11: Featured strips on home, the ladder, player pages and the stream page

**Files:**
- Modify: `crates/server/src/highlights/routes.rs` (`featured`)
- Modify: `crates/server/assets/pages/home.js`, `ladder.js`, `ladder-player.js`, `stream.js` and their `.html`; `crates/server/assets/site.js` (one shared `AB.highlightStrip(el, query)` helper)
- Modify: `crates/server/src/routes/view.rs` (`media-src 'self'` on those four pages)
- Test: `crates/server/tests/highlights.rs`

**Interfaces:**
- Produces: `GET /v1/highlights/featured?player=<account>` → `{"clips": [ClipJson]}`, up to 12, in rank order, `Use::Feature`. With `player`, only clips of that player, and `Use::List` must also allow the clip (spec: `hl_list` Off keeps clips off the player pages). Media URLs point to `/highlights/media/{s}.mp4`.
- The strip renders nothing (no heading either) when the list is empty. Label: "Highlights", linking to `/highlights`.

**Decision recorded here:** "player pages" means the ladder player page `/ladder/players/{id}`, which is keyed by account. The tag-keyed `/players/{tag}` page has no account id to filter by. Add it there once that page resolves an account.

- [ ] **Step 1: Write failing tests:** `featured_strip_order_and_rules`: three featured clips (ranks 1–3) and one unfeatured → 3 in rank order. b `hl_feature` Off → b's clip drops. `?player=a` with a's `hl_list` Off → empty. A hidden featured clip drops.
- [ ] **Step 2: Run** → FAIL.
- [ ] **Step 3: Implement** the endpoint, the helper and the four strips.
- [ ] **Step 4: Run** `--test highlights --test ladder --test site_structure --test view` → PASS.
- [ ] **Step 5: Commit** `highlights: featured strips around the site`.

## Task 12: The Twitch idle loop

**Files:**
- Modify: `crates/server/src/routes/channel.rs` (routes `highlights.json`, `highlights`, `media/{file}`)
- Modify: `crates/server/src/highlights/mod.rs` (`playlist`)
- Create: `crates/server/assets/pages/overlay-channel-highlights.html`, `overlay-channel-highlights.js`
- Modify: `crates/server/src/routes/view.rs` (`OVERLAY_SOURCES` entry; `media-src 'self'` for this overlay only)
- Test: `crates/server/tests/channel_overlays.rs`

**Interfaces:**
- Produces: `pub async fn playlist(conn: &mut SqliteConnection, key_path: &str) -> Result<Vec<Value>, sqlx::Error>`. It returns the featured clips allowed by `Use::Twitch` and `Use::Feature` in rank order, then the newest `auto_*` clips allowed by `Use::Twitch` that are not already listed, 20 in all. Each item is `{"share_id", "media": "/overlay/channel/{key}/media/{share_id}.mp4", "players": [{"name", "char", "costume"}, …], "featured": bool}`.
- Produces routes (channel key; 404 otherwise, like every channel route): `GET /overlay/channel/{key}/highlights.json` → `{"clips": [...]}` (`private_json`, `no-store`); `GET /overlay/channel/{key}/highlights` (the overlay page); `GET /overlay/channel/{key}/media/{share_id}.mp4` (`Use::Twitch`, `private, no-cache`).
- The overlay page is a full 1920×1080 frame. It plays the list in order with sound, shows a small caption (names, characters) in the overlay look, and fetches `highlights.json` again before each clip. With no clips it draws nothing (transparent), so the box's existing idle graphic, which sits beneath it in the Idle scene, shows. A media error skips to the next clip.

**Decision recorded here (spec vs code):** the idle graphic is an OBS source on the box, not a site page, so the fallback is a transparent overlay rather than a copy of that graphic.

- [ ] **Step 1: Write failing tests** in `tests/channel_overlays.rs`:
  - `the_playlist_puts_featured_first_then_newest_auto`: featured ranks 2, 1, plus 3 autos (created 10, 30, 20) and a player clip → [rank 1, rank 2, auto 30, auto 20, auto 10]. With 25 autos → 20 items.
  - `twitch_off_or_hidden_clips_leave_the_loop`: a's `hl_twitch` Off → a's clips are gone from the JSON and their media 404s. A hidden clip is gone.
  - `the_loop_needs_the_channel_key`: a wrong key → 404 on all three routes, and the body never echoes the key.
- [ ] **Step 2: Run** `--test channel_overlays` → FAIL.
- [ ] **Step 3: Implement** the routes and the overlay page.
- [ ] **Step 4: Run** `--test channel_overlays --test overlays --test view` → PASS.
- [ ] **Step 5: Docs.** `docs/ladder.md` "Channel overlays": the idle loop source (URL shape with `<key>`, never a real key) and that its audio is the only audio on the Idle scene.
- [ ] **Step 6: Commit** `channel: highlights idle loop for the Idle scene`.

## Task 13: `live_onair`: a player's sets never go on air

**Prerequisite:** `admin-live-sets` merged into `site-download` and then into `ladder-highlights`. Without it, do Steps 1–4 against today's `pin` and add the `pin_set` check when it lands.

**Files:**
- Modify: `crates/server/src/routes/channel.rs` (`auto`; `pin_set` from `admin-live-sets`)
- Test: `crates/server/tests/channel_overlays.rs`

**Interfaces:**
- Consumes: Task 3's `accounts.live_onair`.
- Produces: `auto()` skips ladder sets where either player has `live_onair = 0`. `pin_set(Some(set))` answers 409 `onair_off` for such a set. Both the channel key's `POST onair` and the admin "Put on stream" go through `pin_set`. A pinned set whose player turns the setting Off is dropped at the next `resolve`: `step` gets `live` without it.

- [ ] **Step 1: Write failing tests:**
  - `a_player_who_said_no_is_never_on_air`: two live ladder sets, the newest with b `live_onair = 0` → `director.json` `set` is the older one. Only that set live → `set` null.
  - `pinning_such_a_set_is_refused`: `POST /overlay/channel/{key}/onair {"event":0,"set":s}` → 409 `onair_off`. `POST /admin/api/ladder/sets/{s}/onair` → 409 `onair_off`.
  - `turning_it_off_mid_set_takes_it_off_air`: pinned and on air, then b turns it Off → the next `director.json` has `set` null.
- [ ] **Step 2: Run** → FAIL.
- [ ] **Step 3: Implement.** Filter `live` by the setting before `auto` and before `Channel::resolve`, so a pin of a now-refused set ends the way a set leaving the relay does.
- [ ] **Step 4: Run** `--test channel_overlays --test admin_live` → PASS.
- [ ] **Step 5: Docs.** `docs/ladder.md` "Channel overlays": the rule.
- [ ] **Step 6: Commit** `channel: never put a set on air when a player turned Live on stream off`.

**Spec ambiguity recorded:** "never put on air on Twitch or melee.rs/stream". The stream page embeds the channel, so this task covers it. The stream page's list of live relay sets ("who is playing") is not "on air" and is left as is. If the owner meant that list too, it is a follow-up.

## Task 14: Worker: job ids, highlight jobs at 1080p, poster, disk limits

Repo `E:\Projects\clip-worker-wt`, branch `tools/clip-worker`.

**Files:**
- Modify: `tools/clips/card_clip_worker.py` (CRLF)
- Modify: `tools/clips/test_card_clip_worker.py` (CRLF), `tools/clips/worker.example.toml`, `tools/clips/README.md` (CRLF)

**Interfaces:**
- Consumes: Task 2's routes and claim JSON.
- Produces:
  - `SIZES = {"card": (1280, 720), "highlight": (1920, 1080)}`; `NEEDS` stays `("gpu", "nvenc")`; the default `caps = ("gpu", "nvenc", "highlight")`.
  - `valid_job(job)`: needs `job` (int > 0), `job_kind` in `SIZES`, and `from`/`to` as today.
  - `clip_command(cfg, iso, replay, job, out)` with `--size {w}x{h}` from `SIZES[job["job_kind"]]`.
  - `parse_probe(text, size: tuple[int, int])` and `check_clip(ffprobe, ffmpeg, path, size, run=...)` check that size.
  - `Http.replay(job_id, dest)`, `Http.upload(job_id, mp4, sha)`, `Http.poster(job_id, jpg, sha)`, `Http.fail(job_id, reason)` on `/v1/clips/jobs/{id}…`. `Http.heartbeat(job_ids, …)` sends `{"job_ids": […]}` and reads `held_jobs`/`lost_jobs`.
  - `poster_command(cfg, mp4, out, at_secs) -> list[str]`: `ffmpeg -hwaccel cuda -ss {at} -i mp4 -frames:v 1 -vf scale=1280:-2 -q:v 3 out.jpg`, with `at` = the clip's middle. A failed poster is logged and the mp4 is still uploaded (no poster).
  - Config: `min_free_gb` (default 20; replaces the `MIN_FREE_BYTES` constant) and `max_work_gb` (default 2): no claim while `work_dir` holds more than that.
  - **`MELEE_FFMPEG` always set (box load test: ffmpeg is not on the box's PATH).** `def resolve_tool(name: str) -> Path | None` accepts an absolute path to an existing file, or a name found on PATH. `load_config` raises `ConfigError` when `ffmpeg` or `ffprobe` cannot be resolved. `Config` keeps the resolved absolute paths. `clip_env` sets `MELEE_FFMPEG` to that path unconditionally (today it is set only if `shutil.which` finds it). `gpu_ready`, `check_clip` and every later pass use the same paths.
  - Every log line and window title names the job as `job <id> (<kind>)`.

- [ ] **Step 1: Write failing tests** (pytest with the existing fakes):
  - `test_highlight_jobs_render_at_1080p`: a `job_kind: "highlight"` job → the command holds `--size 1920x1080`. A card → `1280x720`.
  - `test_check_clip_wants_the_jobs_size`: a 1280x720 probe for a highlight → not ok, "not 1920x1080".
  - `test_jobs_use_job_routes`: `FakeHttp` records `/v1/clips/jobs/{id}/replay`, `PUT /v1/clips/jobs/{id}/poster`, then `PUT /v1/clips/jobs/{id}`, and fail goes to `/v1/clips/jobs/{id}/fail`.
  - `test_heartbeat_sends_job_ids`.
  - `test_a_poster_failure_still_uploads_the_clip`.
  - `test_disk_limits_are_config`: `min_free_gb = 3` with 4 GB free → ready. A `work_dir` over `max_work_gb` → "work dir over 2 GB".
  - `test_bad_jobs_are_refused` gains: a missing `job_kind`, and an unknown `job_kind`.
  - `test_ffmpeg_off_path_is_resolved_and_passed_to_the_exe`: config `ffmpeg = "<tmp>/bin/ffmpeg.exe"` (an existing file, not on PATH, which the test empties) → `clip_env(...)["MELEE_FFMPEG"]` is that absolute path. `ffmpeg = "nope"` and not on PATH → `ConfigError`.
  - Update `test_clip_command_is_the_spec_format` and the probe helper for the size argument.
- [ ] **Step 2: Run** `python -m pytest tools/clips -q` → FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** → PASS (the NVENC end-to-end test is skipped without an NVIDIA GPU, as today).
- [ ] **Step 5: Docs.** README: the job routes, the sizes, the poster, the two disk keys, and the `highlight` cap. `worker.example.toml`: the new keys.
- [ ] **Step 6: Commit** `tools/clips: job ids, 1080p highlights, poster frame, disk limits, MELEE_FFMPEG always set`.

## Task 15: Worker: the `director.json` gate

**Files:** as Task 14.

**Interfaces:**
- Produces:
  - Config `director_url_file`: a file holding one line, the full `https://…/overlay/channel/<key>/director.json` URL. It is never logged or shown, and `Config.__repr__` hides it. Unset means no gate (the desktop).
  - `def on_air(fetch, url: str, timeout: float = 5.0) -> bool`: `True` when `set` is non-null, and also when the fetch fails, times out, is not JSON, or lacks `set` (Review Focus 2). `False` only for a readable answer with `"set": null`.
  - `Worker.ready()` returns `"on air"` while `on_air(...)`; `advert()` then sends `slots 0`. `Worker.stop_reason()` returns `"paused"` while on air, so a running render is killed and handed back with `fail(job, "paused")`. The director is read at most once every `DIRECTOR_SECS = 5` (cached), never on every render poll.
- The gate is `set`, not `live`, and not `game_live` (spec resolution).

**Decision recorded here (spec internal):** §4 says the current job "finishes at below-normal priority". The builder-check resolution says it is handed back as `paused`. The resolution is later, so it wins.

- [ ] **Step 1: Write failing tests:**
  - `test_on_air_reads_set_not_live`: `{"live": true, "set": null}` → False; `{"live": false, "set": {"event": 0, "set": 9}}` → True.
  - `test_an_unreadable_director_counts_as_on_air`: a raising fetch, `b"<html>"`, `{}` → True.
  - `test_on_air_means_no_claim_and_zero_slots`.
  - `test_going_on_air_mid_render_hands_the_job_back`: the fake director flips during `FakePopen` → the render is killed and `fail(job, "paused")` is sent.
  - `test_the_director_url_is_never_logged`: run a round with `caplog`; the URL and its key never appear in the logs or in `repr(cfg)`.
  - `test_the_director_is_read_at_most_every_five_seconds` (fake clock).
- [ ] **Step 2: Run** → FAIL.
- [ ] **Step 3: Implement.** `fetch` is injectable, like `opener`. It is a plain GET with no worker key, and redirects are refused.
- [ ] **Step 4: Run** → PASS.
- [ ] **Step 5: Docs.** README "Rules it keeps": stream first.
- [ ] **Step 6: Commit** `tools/clips: pause while a set is on air (director.json set)`.

## Task 16: Worker: one post pass with a −1 dBTP audio limiter and the optional mark (2 s budget for the mark)

**Files:** as Task 14.

**Why (box load test, Dec 11):** clips with a fixed window peak at 0.0 dBFS, so they likely clip. Every clip, card or highlight, goes through one post pass. The audio always gets a true-peak limiter. The video gets the melee.rs mark only when `mark_png` is set. The fix lives in the worker, not in the engine's clip mix: that mix is in the game repo, outside this plan. If the engine later gains headroom, the limiter stays harmless.

**Interfaces:**
- Produces:
  - `TRUE_PEAK_MAX_DB = -1.0`; `LIMIT_DB = -1.5` (the limiter's ceiling; the AAC re-encode can overshoot it a little, so it sits below the target).
  - `audio_filter(limit_db: float) -> str`: `aresample=192000,alimiter=limit={10**(limit_db/20):.4f}:attack=1:release=50:level=disabled,aresample=48000`. The 4× oversampling makes the limiter act on true peaks.
  - Config `mark_png` (optional path; unset means no mark). The brand-kit asset is a PNG of the mark from the site repo's `brand/dist/logo/` (e.g. `monogram-transparent-1024.png`, scaled by the filter). The file is copied to the box; it is not disc data.
  - `post_command(cfg, src: Path, out: Path, size: tuple[int, int], limit_db: float = LIMIT_DB) -> list[str]`. Audio always gets `-af <audio_filter> -c:a aac -b:a 192k -ar 48000 -ac 2`. Without a mark: `-c:v copy`. With a mark: `-hwaccel cuda -hwaccel_output_format cuda -i src -i mark.png -filter_complex "[1:v]scale=-1:{h//12},format=yuva420p,hwupload_cuda[m];[0:v][m]overlay_cuda=x=W-w-{h//27}:y=H-h-{h//27}" -c:v h264_nvenc -preset p5`. Always `-movflags +faststart`.
  - `parse_true_peak(text: str) -> float | None` reads the `True peak:` → `Peak: X dBFS` value from ffmpeg's `ebur128=peak=true` summary. `check_clip` gains a `max_true_peak` argument: the post pass's output must measure ≤ `TRUE_PEAK_MAX_DB`, and the audible check (> −40 dB) still applies.
  - Order after the render: `check_clip` on the raw render (size, codec, audible), then the post pass (30 s timeout), then `check_clip` with `max_true_peak = -1.0`. If the peak is still over, run the pass once more with `limit_db = -3.0`. If it is still over after that, `fail(job, "error")`. A failed mark (an `overlay_cuda` error) falls back to the limiter-only pass, never to an unlimited clip.
  - Log `post: <secs> s, mark <on|off>, true peak <x> dBTP`. The 2 s budget is about the mark's extra cost, and it is a measurement, not a runtime switch. Task 17 compares the median `post:` time with and without the mark. If the mark adds over 2.0 s, the box config leaves `mark_png` unset. The limiter always stays.

- [ ] **Step 1: Write failing tests:**
  - `test_post_pass_without_a_mark_copies_video_and_limits_audio`: the command holds `-c:v copy`, `alimiter`, `aresample=192000` and `+faststart`, and no `-hwaccel`.
  - `test_post_pass_with_a_mark_is_gpu_only`: the command holds `-hwaccel cuda`, `overlay_cuda`, `h264_nvenc` and `alimiter`, and holds no `libx264` and no plain `overlay=`.
  - `test_parse_true_peak`: a captured `ebur128` summary with `Peak: -1.2 dBFS` → −1.2; text with no summary → None.
  - `test_a_hot_clip_is_limited_again_then_failed`: fake peaks −0.4, then −0.6 → second pass at `limit_db -3.0`, then `fail(job, "error")`, no upload. Fake peaks −0.4, then −1.8 → uploaded.
  - `test_a_failed_mark_falls_back_to_the_limiter_only_pass`.
  - `test_the_post_time_and_peak_are_logged`.
  - Extend `test_fake_renderer_nvenc_end_to_end` (skipped without NVIDIA): `fake_clip_exe.py` writes a full-scale sine (0 dBFS peak). After the post pass, `ebur128` measures the true peak ≤ −1.0 dBTP and the clip still passes the audible check. Run it once with a generated 64×64 RGBA PNG as `mark_png` (1920x1080) and once without.
- [ ] **Step 2: Run** `python -m pytest tools/clips -q` → FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** → PASS. On the desktop (has NVIDIA), the end-to-end test runs, not skipped, and asserts peak ≤ −1 dBTP.
- [ ] **Step 5: Docs.** README "Clip check": the −1 dBTP rule, the post pass, and how to measure the mark's cost.
- [ ] **Step 6: Commit** `tools/clips: post pass with a -1 dBTP limiter and the optional mark`.

## Task 17: Hand-off checklist for the GPU box session

**Files:**
- Create: `tools/clips/BOX-HANDOFF.md` in `E:\Projects\clip-worker-wt` (branch `tools/clip-worker`).

This is the one document file the plan creates. The box session needs it, and it ships with the worker it describes. No agent of ours runs any step in it. The coordinator relays it to the box's Claude session, and that session acts only with the owner's approval there.

**Content (each step written as a checkbox with its check):**
- [ ] **Step 1: Write `BOX-HANDOFF.md`** with these sections:
  1. **Before (coordinator, on the VPS, not the box):** after Tasks 1–12 are deployed, run `autobracket admin clips key add gpubox` with the admin CLI on the VPS. Send the printed `cw_` key to the box session over the agreed private route (tailcat), never in chat logs, Discord or commits. Record only the key id.
  2. **Install (box session, owner OK required):** the worker at a pinned engine build (`engine_exe` + `engine_sha256`; not a lane build). Config: `name = "gpubox"`, `key_file`, `director_url_file` (the Idle box's own `director.json` URL with the channel key, from the box's OBS setup; never printed), `min_free_gb` fitting the box's disk, `max_work_gb = 2`, `slots = 1`, `caps = ["gpu","nvenc","highlight"]`, `ffmpeg` and `ffprobe` as **absolute paths** (ffmpeg is not on the box's PATH; the worker refuses to start unless both resolve, and it passes `MELEE_FFMPEG` to the exe), `mark_png` (only if step 5 passes). The ISO comes from the box's own `.env`; it never leaves the box. Run it as a standing service (a startup scheduled task or NSSM) at below-normal priority, then confirm one render works under that account. If the service account cannot reach the GPU, run it as a logon task in the streaming user's session.
  3. **Preflight:** `python tools/clips/card_clip_worker.py --config <cfg> --check` passes (GPU, NVENC, engine sha, ISO, director readable, ffmpeg resolved).
  4. **Pause/resume with a fixture:** point `director_url_file` at a local file server holding `{"set": {"event":0,"set":1}}`. The worker logs `on air` and claims nothing. Change it to `{"set": null}` → it claims. Restore the real URL.
  5. **Mark cost and audio:** render 5 highlights without `mark_png` and 5 with it, then read the `post:` log lines. If the mark adds over 2.0 s to the median post time, unset `mark_png`. Every line must show a true peak ≤ −1 dBTP. Report both medians and the worst peak. Expect about 30 s of render per clip before the post pass (load test).
  6. **Idle loop source:** on the Idle scene, add a Browser source at `https://<site>/overlay/channel/<key>/highlights`, 1920×1080, "Control audio via OBS" on, placed above the idle graphic. That source is the only one on Idle with audio; the idle graphic stays silent.
  7. **Skipped frames (zero-lag rule):** with the stream running on the Idle scene, read OBS Stats (skipped frames due to encoding lag, rendering lag) for 10 minutes with the worker stopped, then 10 minutes during renders. Then do one run with a ladder set spectated on air while a render is running: start a render, then make the set go on air. The worker must hand the job back within about 5 s, and the stream must skip no frames. The Dec 11 load test already showed 0 skipped frames for renders alone at 1080p and at 720p. Report all three. Any increase in skipped frames during renders means: stop the worker and report; do not tune it on the box without the owner.
  8. **Report back to the coordinator:** the key id (never the key), the service name, one job id rendered, the mark median, the skipped-frame numbers.
- [ ] **Step 2: Commit** `tools/clips: GPU box hand-off checklist`.

---

## Self-review (done while writing)

- **Spec coverage.** Data → T1, T3. Automatic picking → T4, T5. Clip this → T8. Rendering → T14–T16 (box: T17). Visibility and curation → T6, T9–T11. Twitch loop → T12 (box: T17). Privacy table → T3 (columns, rule), T6 (`hl_list`, `hl_share`), T10–T11 (`hl_feature`), T12 (`hl_twitch`), T8 (`hl_opp_clip`), T13 (`live_onair`), T7 (settings page). Testing section → each task; "card clips still served after the migration" → T1 Step 6; "og tags present" → T9. Disk ≤ 2 GB → T14. Coordinator load-test facts (Dec 11): 1080p size vs `clip_max_bytes` → T2; audio clipping → T16; `MELEE_FFMPEG` off PATH → T14, T17; render time and stream safety → Global Constraints, T17; `clip --auto` → T4 (not used). Fallback desktop worker → unchanged key and config (README in T14).
- **Spec vs code contradictions found** (each recorded at its task): file rename in a SQL migration (T1); kill percent not in stored swings (T4); the recap worker has no per-set queue (T8); §4 "let the job finish" vs the resolution's "hand back as paused" (T15); the idle graphic lives in OBS, not on the site (T12); "Public recaps" vs the approved label "Show my set recaps publicly" (T7); one `.mp4` address cannot follow both `hl_share` and `hl_list`, so the share link and the list play from two addresses (T6); "player pages" means the account-keyed ladder page (T11); "melee.rs/stream" for `live_onair` (T13); the worker's fixed 20 GB free-space floor vs the box's 25 GB cap (T14, now config); a 1080p highlight (34.7 MB) is over the default `clip_max_bytes` of 24 MiB, so every upload would get 413 (T2 raises the default to 48 MiB). No profile-hide setting exists yet, so that part of "visible" is empty today.
- **Type consistency.** `JobKind`, `PRIO_*`, `clip_name(job, sha)`, `poster_name(job, sha)`, `serve_file(...)` (T1/T2) are used by T5/T6. `Use`, `Prefs`, `Facts`, `visible`, `load`, `may`, `BASE_SQL`, `use_sql` (T3) are used by T6, T8, T10–T13. `create`, `queue_highlight` (T5) are used by T8. Claim JSON `job`/`job_kind` (T2) is read by T14. `ClipJson` (T6) is used by T8–T11.
- **Review Focus.** Its five items have their tests in T6 (1, 4), T15 (2), T2 (3) and T8 (5).
