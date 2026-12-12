# Skins everywhere (site) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The site keeps a registry of Nucleus skins (approved, pending, rejected), learns from our clients which skin each player used in each game, and lets an admin review them and set a default per character and colour. It gives the GPU box a render map and every page and overlay a skin picture. Only approved skins of players with "Show my skin publicly" on are ever shown.

**Architecture:** There is a new `skins` module (`crates/server/src/skins/`). It holds the tables (migrations 0045–0047), the client report endpoint, one pure resolution rule (`rules::shown`), the public render-map and approved-list APIs, the admin review API and page, and the portrait job queue for the box. Pages and overlays get an optional `skin` object per side. `AB.art` prefers a skin portrait, then Nucleus's own CSP, then the retail art.

**Tech Stack:** Rust (axum 0.8, sqlx/SQLite, tokio), plain JS/HTML/CSS assets (`src/routes/view.rs`), Node for `*.mjs` script tests.

**Spec:** `E:\Projects\Melee Workspace\scratch\skins-everywhere\design.md` (approved Dec 11). Research: `scratch\skins-everywhere\research.md` §3–§5. Cross-codebase interfaces: `scratch\skins-everywhere\plan-overview.md`. The interfaces there are normative: if this plan and the overview disagree, the overview wins. Fix this plan to match it.

## Execution notes

- **Worktree:** `E:\Projects\Melee Workspace\worktrees\site-skins`, branch `skins-plan` off `site-download` @ `9390307`. Implementation may continue on this branch or a new `skins` branch off it. Don't push. No task deploys or touches the VPS or the box. The coordinator deploys.
- **Tests:** `cargo test -p server --test <name>` from the worktree root. Node script tests use `node --test crates/server/tests/<x>.mjs`.
- **Line endings:** keep each file's own (`git ls-files --eol <path>`).
- **Migration numbers:** `0045_skins.sql`, `0046_skin_portrait_jobs.sql` and `0047_clip_skins.sql` are this plan's. The last migration persists clip skin maps and their revocation provenance. 0032–0033 are pending branches, Highlights uses 0034+, and packs privacy uses 0040. `tests/migrations.rs` lists migrations, so add ours there.
- **Merge prerequisites:**
  - Task 8 (the clip claim carries `skins`) needs `ladder-highlights` (`worktrees/site-highlights`, `clip_jobs`) merged first.
  - Task 6 (the settings key) conflicts with Highlights Task 7, which turns `/account/api/settings` into "any subset of keys". If Highlights has landed, add `skin_public` to that struct. If not, extend today's shape the same way.
  - Task 10 touches the admin-live-sets branch's `TABS` list. Merge after it if it has landed.

## Global Constraints

- **Only approved skins are shown in public.** That covers site pages, cards, scorebug, overlays, recaps, the render map (stream, clips, Highlights) and portraits. Pending and rejected skins never appear outside the admin page.
- **Fallback order for a port:**
  1. The player's skin, when it is approved, the player's `skin_public` is On, and the port is verified as theirs.
  2. Else the admin's default for that `(character, colour)`, when set and approved.
  3. Else retail.

  *(My call:* a default is not the player's data, so it also applies when `skin_public` is Off.)
- **Privacy:** `accounts.skin_public INTEGER NOT NULL DEFAULT 1`. It is its own setting, never folded into a master switch. Only that player's setting gates that player's skin. It does not affect what an opponent sees in game. Labels in plain words: "Show my skin publicly". Any new help sentence needs the owner's OK; until then, ship the label only.
- **No hosting.** The site stores no skin DAT files. It stores Nucleus ids, the hash, provenance and URLs. The only images it serves are portraits rendered by the box (`/art/skin/…`). Before a portrait exists, the Nucleus CSP is loaded straight from `https://media.ssbmnucleus.net/` (the `img-src` policy gains that origin), with a link to the post's `page_url`.
- **Credit:** wherever a skin is named, show its title, author and a link to `page_url`. Data and labels only. Any sentence of copy needs the owner's OK (memory: site copy).
- **Reports only identify a player's own port.** A report is linked to a game only after ingest proves that the report's port carries the reporting account's linked connect code.
- **No user data in the public APIs.** The render map and the approved list carry skin facts and port numbers only: no names, codes or accounts. They are read-only and cacheable for 30 s.
- **Ports are 1-based** in every JSON this plan defines (the `replay` crate's convention).
- **CSProject portraits stay unpublished** until the owner confirms CSProject's terms (research open question 4). `skins.portrait_public` is config-gated (`[skins] portraits_public = false` by default). While false, pages use the Nucleus CSP or retail, and the admin page still shows the renders.

## Review Focus

1. **A player reports a port that is not theirs**, or reports for a set they're not in. The report must be refused (403) or never linked, and the other player's port must never take that skin. Tests in Task 2 (`report_for_foreign_set_is_403`) and Task 3 (`report_port_not_matching_code_is_dropped`).
2. **A report arrives after the game is ingested, or never arrives** (stock Slippi, an MU player, client offline). A late report links at once. A missing one leaves retail or the default. Test in Task 3 (`late_report_links_to_ingested_game`).
3. **An admin rejects a skin that was approved, or the player turns `skin_public` Off after games were played.** Every surface follows the current state. Nothing is cached per game, and art URLs are keyed by hash and state-checked when served. Test in Task 4 (`rejecting_after_approval_hides_everywhere`).
4. **The same Nucleus file at a new SHA-256** (the author re-uploaded it). It is a new pending row, and approval doesn't carry over. Test in Task 2 (`same_nucleus_file_new_hash_is_new_pending`).
5. **A flood of reports from one client** (bug or abuse). Keep one row per `(set_id, game_no, port)`, rate-limit per account, and create at most 20 new pending skins per account per day. Test in Task 2 (`report_rate_limits`).

---

### Task 1: Tables, seed and the `skins` module skeleton

**Files:**
- Create: `crates/server/migrations/0045_skins.sql`, `crates/server/src/skins/mod.rs`, `crates/server/src/skins/seed.rs`
- Modify: `crates/server/src/lib.rs` (module), `crates/server/src/admin_cli.rs` (`skins seed FILE`), `tests/migrations.rs`
- Test: `crates/server/tests/skins_registry.rs`

**Interfaces:**
- Produces, in `0045_skins.sql`:
  - `skins`:
    - columns: `id INTEGER PRIMARY KEY, sha256 TEXT NOT NULL UNIQUE CHECK(length(sha256)=64), partner_sha256 TEXT NULL, nucleus_mod INTEGER NOT NULL, nucleus_file INTEGER NOT NULL, character INTEGER NOT NULL, colour INTEGER NOT NULL, title TEXT NOT NULL, author TEXT NOT NULL, page_url TEXT NOT NULL, csp_url TEXT NULL, state TEXT NOT NULL CHECK(state IN ('approved','pending','rejected')), seed INTEGER NOT NULL DEFAULT 0, reports INTEGER NOT NULL DEFAULT 0, first_seen_by INTEGER NULL, reviewed_by INTEGER NULL, reviewed_at INTEGER NULL, note TEXT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL`;
    - indexes: `skins_state (state, updated_at)` and `skins_nucleus (nucleus_mod, nucleus_file)`.
  - `skin_defaults (character INTEGER NOT NULL, colour INTEGER NOT NULL, skin_id INTEGER NOT NULL REFERENCES skins(id) ON DELETE CASCADE, set_by INTEGER NOT NULL, set_at INTEGER NOT NULL, PRIMARY KEY (character, colour))`.
  - `skin_reports`:
    - columns: `id INTEGER PRIMARY KEY, account_id INTEGER NOT NULL, set_id INTEGER NOT NULL, game_no INTEGER NOT NULL, game_key TEXT NOT NULL, port INTEGER NOT NULL CHECK(port BETWEEN 1 AND 4), skin_id INTEGER NOT NULL REFERENCES skins(id), game_id INTEGER NULL, verified INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL`;
    - constraint `UNIQUE (set_id, game_no, port)`, index `skin_reports_key (set_id, game_key)`.
  - `ALTER TABLE accounts ADD COLUMN skin_public INTEGER NOT NULL DEFAULT 1;`
  - `skin_meta (k TEXT PRIMARY KEY, v TEXT NOT NULL)` with `('list_version','0')`. `list_version` goes up on every approved-set change.
- `seed::run(pool, file: &Path, by: i64) -> Result<SeedOutcome, String>`. The seed file is a JSON array of `{nucleus_mod, nucleus_file, sha256, partner_sha256?, character, colour, title, author, page_url, csp_url?}`. The box's `melee skins info M F` prints these fields. Rows are inserted or updated as `approved, seed=1`, then `list_version += 1`. Re-running is idempotent.

- [ ] **Step 1: Write failing tests:**
  - `migration_adds_tables_and_default_on`: an existing account reads `skin_public = 1`.
  - `seed_is_idempotent_and_bumps_version_once_per_change`.
  - `seed_rejects_bad_hash_length`.
- [ ] **Step 2: Run** `cargo test -p server --test skins_registry`. Expected: FAIL.
- [ ] **Step 3: Implement.** The header comment of the migration names the design doc.
- [ ] **Step 4: Run** the same command. Expected: PASS.
- [ ] **Step 5: Commit** `skins: registry tables, defaults, reports, skin_public; seed CLI`.

### Task 2: `POST /ladder/api/skins/report`

**Files:**
- Create: `crates/server/src/skins/report.rs`
- Modify: `crates/server/src/ladder/routes.rs` (router at :22-64)
- Test: `crates/server/tests/skins_report.rs`

**Interfaces:**
- Consumes: the overview §1 body, `LadderUser` (`identity.rs:257`).
- Produces: `async fn report(State, LadderUser, Json<ReportReq>) -> Result<StatusCode, ApiError>`. It answers `204`. Errors: `400 bad_report`, `403 not_your_set` (the account is not side a or b of `set_id`, or the set is not active), and `429 rate`.
- Behaviour:
  - A hash that isn't known creates a `pending` row, using the client's `nucleus_mod`, `nucleus_file`, `character` and `colour`. The title, author and URLs are filled by Task 5's enrichment (box or admin). Until then, `title = "Nucleus <mod>/<file>"` and `author = ""`.
  - Every report bumps `skins.reports`.
  - It upserts `skin_reports` on `(set_id, game_no, port)`. When an existing row belongs to another account, the report is refused.

- [ ] **Step 1: Write failing tests:**
  - `report_creates_pending_and_row`.
  - `report_known_approved_no_new_skin`.
  - `report_for_foreign_set_is_403`.
  - `same_nucleus_file_new_hash_is_new_pending`.
  - `report_rate_limits`: 10 per minute per account, then 429. At most 20 new pending skins per account per UTC day; the 21st links to nothing and answers 204.
  - `port_out_of_range_400`.
- [ ] **Step 2: Run** `cargo test -p server --test skins_report`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the same command. Expected: PASS.
- [ ] **Step 5: Commit** `skins: client report endpoint`.

### Task 3: Link reports to ingested games (port proof)

**Files:**
- Modify: `crates/server/src/ladder/ingest.rs` (after the `INSERT INTO ladder_games` at :237-270), `crates/server/src/skins/report.rs` (late link)
- Test: `crates/server/tests/skins_report.rs`

**Interfaces:**
- Consumes: `ingest::game_key(f, port_a, port_b)` (:441) and `facts.codes` / `facts.online` (1-based port to connect code).
- Produces: `pub async fn link_game(conn, set_id: i64, game_id: i64, game_key: &str, ports: (u8, u8), codes: &[(u8, String)]) -> Result<u32, sqlx::Error>`. `ports` names side a's and side b's 1-based ports. It sets `game_id` and `verified = 1` only when the key, canonical game number and port ownership match. Both broadcast ingest and replay upload call it; settle and late reports recheck stored games with `link_stored`.
- **Game-key contract:** the site stores `s:{seed:08x}:{stage}:{char_a}:{char_b}` in side order. The client sends the s-form `s:{seed:08x}:{stage}:{char_lower_port}:{char_higher_port}` in ascending port order. Derive this alternate key from each stored game's own `port_a` and `port_b`, and accept either exact form. Do not swap seed or stage, sort character ids, or guess ports. The m-form `m:{match_id}#{game_number}:{seed:08x}` is unchanged. A key alias never overrides the set, canonical game number or ownership check; if aliases collide, choose the matching canonical game number. Unknown keys remain unlinked; contradictory ownership or numbering is dropped without logging connect codes.
- Shared client/site key vectors: [`docs/test-vectors/skin-game-keys.json`](../../test-vectors/skin-game-keys.json), consumed by pure unit tests and `tests/skins_report.rs`. Ports are `[port_a, port_b]`; a `null` expected key means no alternate identity can be derived.

- [ ] **Step 1: Write failing tests:**
  - `report_then_ingest_links_verified`.
  - `report_port_not_matching_code_is_dropped`.
  - `late_report_links_to_ingested_game`.
  - `game_key_mismatch_never_links`.
- [ ] **Step 2: Run** `cargo test -p server --test skins_report`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the same command. Expected: PASS.
- [ ] **Step 5: Commit** `skins: reports link to the ingested game only for the reporter's own port`.

### Task 4: The rule, the render map and the approved list

**Files:**
- Create: `crates/server/src/skins/rules.rs`, `crates/server/src/skins/routes.rs`
- Test: `crates/server/tests/skins_map.rs`, plus unit tests in `rules.rs`

**Interfaces:**
- Produces:
  - `pub enum Shown { Player(SkinRow), Default(SkinRow), Retail }`.
  - `pub fn shown(player: Option<&SkinRow>, player_public: bool, verified_or_live: bool, default: Option<&SkinRow>) -> Shown`. It is pure and follows the Global Constraints order. A row counts only when `state == "approved"`.
  - `pub async fn for_game(conn, set_id: i64, game_no: i64) -> Result<[(u8 /*port*/, u8 /*char*/, u8 /*colour*/, Shown); 2], sqlx::Error>`. Before ingest (live), it uses unverified reports from the set's two accounts and the live relay's `(port, char, costume)`. After ingest, it uses verified reports only.
  - `GET /ladder/api/skins/map?set=S&game=N` (or `?game_id=G`) returns the overview §2 document. A retail port is absent from `ports`. It is public, with `Cache-Control: public, max-age=30`.
  - `GET /ladder/api/skins/approved` returns the overview §4 document, with `list_version`. It is public, with `max-age=300`.
  - `pub fn skin_json(s: &Shown) -> Value`: the `skin` object pages use, `{sha256, title, author, page_url, art: {css, stock}}` or `null`. `art` URLs are `/art/skin/<sha>/css.png` once a public portrait exists, else `csp_url`, else null.

- [ ] **Step 1: Write failing tests:**
  - `rules.rs`: an 8-case table over (approved/pending, public on/off, verified, default yes/no) with expected `Shown`.
  - `map_shape_matches_overview`: the JSON equals the overview §2 example.
  - `map_live_uses_unverified_report`.
  - `rejecting_after_approval_hides_everywhere`: the map, a `skin_json` and the approved list all drop it.
  - `approved_list_has_no_account_data`: the keys are exactly those of overview §4.
- [ ] **Step 2: Run** `cargo test -p server --test skins_map`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the same command. Expected: PASS.
- [ ] **Step 5: Commit** `skins: the shown rule, public render map and approved list`.

### Task 5: Admin Skins review API

**Files:**
- Modify: `crates/server/src/routes/admin_web.rs` (router :30-49), `crates/server/src/skins/routes.rs`
- Test: `crates/server/tests/skins_admin.rs`

**Interfaces:**
- Produces (`AdminUser`, CSRF as the other admin POSTs):
  - `GET /admin/api/skins?state=pending|approved|rejected&before=<id>` returns `{skins:[{id, sha256, short, nucleus_mod, nucleus_file, character, colour, title, author, page_url, csp_url, state, seed, reports, players: n, last_used_at, portrait: {state, css, stock}|null, is_default: bool}], next}`. It holds 50 per page, ordered by the most-reported pending first.
  - `POST /admin/api/skins/{id}/state {"state": "approved"|"rejected"|"pending", "note"?}` answers 204. A change into or out of `approved` bumps `list_version`. Approving queues a portrait job (Task 7). Rejecting a skin that is some default also clears that `skin_defaults` row.
  - `POST /admin/api/skins/{id}/meta {"title","author","page_url","csp_url"}` answers 204. It is the manual enrichment of a pending row. The box can fill it instead (`melee skins info`; overview §5).
  - `PUT /admin/api/skin-defaults/{character}/{colour} {"skin_id"}` answers 204, or 409 `not_approved`. `DELETE` removes the default.

- [ ] **Step 1: Write failing tests:**
  - `non_admin_403`.
  - `approve_bumps_version_and_queues_portrait`.
  - `reject_clears_default`.
  - `default_requires_approved`.
  - `list_orders_pending_by_reports`.
- [ ] **Step 2: Run** `cargo test -p server --test skins_admin`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the same command. Expected: PASS.
- [ ] **Step 5: Commit** `skins: admin review and per character/colour defaults API`.

### Task 6: "Show my skin publicly"

**Files:**
- Modify: `crates/server/src/routes/account.rs` (`settings`/`set_settings` at :31-56), `crates/server/assets/pages/account.js` and `account.html`
- Test: `crates/server/tests/skins_map.rs` (add), `crates/server/tests/account_settings*.rs` (whichever exists)

**Interfaces:**
- Produces:
  - `GET /account/api/settings` gains `"skin_public": bool`.
  - `POST` accepts `skin_public` alone or with the other keys. Use Highlights' `Option<bool>` subset shape if merged; otherwise convert `SettingsReq` to that shape now, with `deny_unknown_fields`.
  - The page shows a toggle labelled exactly `Show my skin publicly`, with no help sentence until the owner approves one.

- [ ] **Step 1: Write failing tests:** `skin_public_roundtrip` and `skin_public_off_map_shows_default_or_retail`.
- [ ] **Step 2: Run** them. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** them. Expected: PASS.
- [ ] **Step 5: Commit** `account: Show my skin publicly (own setting, default on)`.

### Task 7: Portrait jobs for the box, and serving skin art

**Files:**
- Create: `crates/server/migrations/0046_skin_portrait_jobs.sql`, `crates/server/src/skins/portraits.rs`
- Modify: `crates/server/src/art.rs` (`allowed` :195 and `serve` :246 accept `skin/<64 hex>/(css|stock).png`), `crates/server/src/config.rs` (`[skins] portraits_public`, `portrait_dir`)
- Test: `crates/server/tests/skin_portraits.rs`

**Interfaces:**
- Produces:
  - Table `skin_portrait_jobs (id INTEGER PRIMARY KEY, skin_id INTEGER NOT NULL UNIQUE REFERENCES skins(id) ON DELETE CASCADE, state TEXT NOT NULL CHECK(state IN ('queued','rendering','ready','none')), reason TEXT NULL, attempts INTEGER NOT NULL DEFAULT 0, tool TEXT NULL, claimed_by INTEGER NULL, claimed_at INTEGER NULL, css_sha256 TEXT NULL, stock_sha256 TEXT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL)`.
  - It is a separate table, not a `clip_jobs` kind: SQLite can't widen `clip_jobs`' `job_kind` CHECK without rebuilding a table that Highlights owns. To the worker it is still a render-queue job kind (`job_kind: "portrait"`), with the same `cw_` worker key, lease and heartbeat as clips.
  - Routes (clip worker key):
    - `POST /v1/skins/portraits/claim {"caps": ["blender-3.5.1","csproject"], "slots": 1}` returns `{"jobs":[{"job","job_kind":"portrait","skin":{sha256, partner_sha256, nucleus_mod, nucleus_file, character, colour},"lease_secs":600,"heartbeat_secs":60}]}`;
    - `POST /v1/skins/portraits/heartbeat {"jobs":[id]}`;
    - `PUT /v1/skins/portraits/{job}/{css|stock}` takes a PNG with `X-Clip-Sha256`. css is 136×188 and stock 24×24; anything else gets 400;
    - `POST /v1/skins/portraits/{job}/fail {"reason"}`. The reason `mesh_tier` sets the job to `none`: no retry, and pages fall back to the Nucleus CSP.
  - Files go to `<portrait_dir>/<sha>/{css,stock}.png`. They are served at `/art/skin/<sha>/…` only when the skin is approved **and** `portraits_public`; otherwise 404. Cache with `immutable` plus an ETag.

- [ ] **Step 1: Write failing tests:**
  - `claim_needs_caps`.
  - `upload_wrong_size_400`.
  - `ready_after_both_uploads`.
  - `art_404_until_public_and_approved`.
  - `art_404_after_reject`.
  - `mesh_tier_fail_is_terminal`.
- [ ] **Step 2: Run** `cargo test -p server --test skin_portraits`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the same command. Expected: PASS.
- [ ] **Step 5: Commit** `skins: portrait job queue for the box; /art/skin serving behind approval and config`.

### Task 8: Clip jobs carry the skin map (after Highlights is merged)

**Files:**
- Create: `crates/server/migrations/0047_clip_skins.sql` (stored clip maps and skin provenance)
- Modify: `crates/server/src/clips.rs` (the claim job JSON)
- Test: `crates/server/tests/clip_jobs.rs` (add)

**Interfaces:**
- Produces: each claimed job gains `"skins": <the overview §2 document for the job's game>`, built with `skins::rules::for_game` and verified reports only. When every port is retail, `ports` is empty. Old workers ignore the key.

- [ ] **Step 1: Write the failing test** `claim_includes_skin_map_for_approved_public_only`.
- [ ] **Step 2: Run** `cargo test -p server --test clip_jobs`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the same command. Expected: PASS.
- [ ] **Step 5: Commit** `clips: claimed jobs carry the game's skin map`.

### Task 9: Site surfaces (cards, scorebug, recaps, overlays, player pages)

**Files:**
- Modify:
  - `crates/server/assets/site.js` (`AB.art` at :289-305 gains a 4th argument `skin`);
  - `crates/server/src/live_stats.rs` (:230-240, `"skin"` per player);
  - `crates/server/src/routes/channel.rs` (`live_players` :96-99 passes it);
  - `assets/pages/overlay-scorebug.js` (:19-34), `overlay-channel-scorebug.js`, `overlay-recap.js`;
  - `crates/server/src/ladder/routes.rs` (set, player, recap JSON);
  - `crates/server/src/cards.rs` (`Card.main` gains `skin: Option<SkinArt>`; server-side PNG through `art::picture` reads the skin portrait when public, else retail);
  - the `img-src` policy in `art.rs:173` gains `https://media.ssbmnucleus.net`.
- Test: `crates/server/tests/skins_surfaces.rs`, `crates/server/tests/engine_js.mjs`-style `skins_art.mjs`

**Interfaces:**
- Consumes: Task 4's `skin_json` and `for_game`.
- Produces:
  - `AB.art(main, kind, cls, skin)`: when `skin && skin.art && skin.art[kind]`, use that URL, with `title` = "<title> by <author>". Otherwise today's behaviour. On an image error it falls back to retail.
  - JSON: every per-side object that has `costume` gains `"skin": {…}|null`. That covers the set games, recap, player's most-played main, live stats and channel overlays.

- [ ] **Step 1: Write failing tests:**
  - `live_stats_include_skin_when_reported`.
  - `recap_json_skin_null_when_private`.
  - `card_main_uses_default_skin`.
  - In `skins_art.mjs`: `art_prefers_skin_then_retail` and `art_error_falls_back`.
  - `csp_allows_nucleus_media`.
- [ ] **Step 2: Run** `cargo test -p server --test skins_surfaces` and `node --test crates/server/tests/skins_art.mjs`. Expected: FAIL.
- [ ] **Step 3: Implement.** Credit shows as a small link `title · author` beside the portrait wherever the page already has a player label; overlays show no credit (on-screen space). *(My call; the owner reviews at 720p and 1080p.)*
- [ ] **Step 4: Run** the tests. Expected: PASS. Take before/after crops of the scorebug, recap and card at 720p and 1080p for the owner (memory: comparison crops).
- [ ] **Step 5: Commit** `site: skins on cards, scorebug, recaps, overlays and player pages`.

### Task 10: Admin Skins page

**Files:**
- Modify: `crates/server/assets/pages/admin.js` (`TABS` :767; add `["skins", "Skins", drawSkins]`), `admin.css`
- Test: `crates/server/tests/admin_web.rs` (the page has the tab) plus `skins_admin_js.mjs`

**Interfaces:**
- Consumes: Task 5's API.
- Produces: one tab with filters (Pending, Approved, Rejected). Each row shows:
  - a preview: the portrait when ready, else the Nucleus CSP (`csp_url`), else "no preview";
  - the title (linked to `page_url`), author, character and colour, `sk1-` short id, reports, players and last used;
  - buttons Approve, Reject and Make default (Make default only when approved).

  Plain lists, no new copy beyond button labels.

- [ ] **Step 1: Write failing tests:** `admin_page_has_skins_tab`, and in `skins_admin_js.mjs`: `approve_posts_state` and `default_button_only_when_approved`.
- [ ] **Step 2: Run** them. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** them. Expected: PASS. Screenshot the tab at 1080p.
- [ ] **Step 5: Commit** `admin: Skins review tab`.

### Task 11: Docs and whole-branch check

- [ ] **Step 1:** Document the routes and tables in `docs/api.md` (a new section, "Skins") and `docs/ladder.md` ("Skins"), keeping line endings. Copy the overview's JSON shapes verbatim.
- [ ] **Step 2:** Run `cargo test -p server` and every `node --test crates/server/tests/*.mjs`. Expected: all pass.
- [ ] **Step 3:** Commit `docs: skins`.
