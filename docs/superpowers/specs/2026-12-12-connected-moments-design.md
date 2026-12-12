# Connected moments: one moment library, Moonwalk uploads

Dec 12, 2026. Decisions marked **(owner)** were approved on Dec 12. Marks *(call)* are mine and open to change.

## Intent

Each feature finds its own moments today (`highlights/pick.rs` punishes, `year/play.rs` comebacks, `decisive_moment` in recaps, best-% kills in `moments.rs`, raw swings in `live_stats.rs`). One library with named types, ranked fairly, replaces them; Moonwalk uploads grow the reference sample.

## Goals

- **One shared moment library in `crates/stats_engine`** (new module `moments/`), used by ladder highlights, Moonwalk (wasm), the stream labels, cards and packs, and recaps **(owner)**.
- **The first round of types** **(owner)**: edgeguard, zero-to-death, spike, signature finisher, read, comeback, last-stock clutch, four-stock, survival, wild recovery.
- **Per-type ranking** against that type's own distribution in the reference sample. Variety across a set's picks. The caps stay: 3 per set, 2 per game. Clip windows vary by type **(owner)**.
- **Reuse the trained `PunishModel` and `DangerModel`** (`analyse.rs`) and the win% swings instead of new hand weights **(owner)**.
- **Moonwalk finds the same moments** in a player's own folder. The best can become clips and cards **(owner)**.
- **Moonwalk uploads by default (opt-out)**, signed in or not, anonymised and deduplicated **(owner)**.

## Non-goals

- Tech-skill moments (waveshine chains, ledgedash, moonwalk). Later **(owner)**.
- Visual styles of clips, cards or pages.
- Doubles, modded games, pre-3.0 replays.

## Anti-goals

- Any upload or training use before the Settings opt-out and the anonymiser are live.
- A master privacy switch.
- Storing an original `.slp`, a name or a connect code from a Moonwalk upload.
- A public sentence without the owner's exact OK.

## Moment types: detection

Every detector reads `&[FrameState]` plus `stats_engine::conversions` (`Conversion { attacker, victim, start_frame, end_frame, start_percent, end_percent, did_kill, moves, opening }`). Per-player fields used: `action`, `x`, `y`, `percent`, `stocks`, `hitstun`, `airborne`, `jumps`, `attack_vx`/`attack_vy`, `self_vx`/`self_vy`, `char_id`. "Offstage" is `|x| > stage_edge(stage) + 5 || y < -5` (the edge table moves from `pick.rs` into the library). A kill is a `stocks` drop of the victim.

| Type | Rule |
|---|---|
| **Edgeguard** | A conversion whose `did_kill` is true and in which the victim was offstage at its first hit and never regained control onstage (no grounded frame with `x` inside the edge) before the stock drop. No percent floor, so low-% gimps count. |
| **Zero-to-death** | A conversion with `start_percent` ≤ 5, `did_kill`, and no reset (one conversion as the detector defines it). |
| **Spike** | A killing hit where the victim is offstage and `attack_vy < 0` at the hit (meteor/spike), or the attacker is in Fox/Falco down-B states at the hit (shine spike), or the victim's next frames show a wall/stage collision below ledge height followed by the stock drop (stage spike) *(call: the stage spike rule needs fixture tuning)*. |
| **Signature finisher** | A kill whose killing move (the attacker's `action` mapped to a move ID by `stats_engine::moves` / `move_states.json`) is on a per-character list in the library. The list is data, not code. |
| **Read** | A kill whose conversion starts within 30 frames after the victim leaves a missed tech (`DownBound`/`DownWait`), a roll (ground roll or tech roll), or a ledge option (getup, roll, jump, attack from ledge), using the same action-state classes `habits.rs` already uses. |
| **Comeback** | A won game where the winner trailed by 2+ stocks at some frame, or the winner's win% fell below a floor (today's `decisive_moment` floor, 0.35, as the starting point). The clip spans the turning stocks: from the winner's low point to the stock that levels the count, capped. |
| **Last-stock clutch** | Both players on their last stock and the winner at the higher percent when it started; the clip is the final exchange. |
| **Four-stock** | The winner ends with all starting stocks (`PlayerStart.start_stocks`). Card-first: rarely a clip *(call)*. |
| **Survival** | The player lives through a hit at a percent the `DangerModel` rates high (danger above `DANGER_LINE` for 60+ frames, then the stock is not lost within 3 s), or escapes a conversion whose `PunishModel` P(kill) at its start was high. |
| **Wild recovery** | The player is offstage, falls below ledge height with no jumps left (`jumps`) and returns to a grounded onstage frame without losing the stock, under attack (`hitstun > 0` at least once offstage). |

Each detector returns `Moment { kind, game_frame_from, game_frame_to, focus_frame, by_port, raw: f32 }`. `raw` is the type's own measure (e.g. the PunishModel's surprise, `1 - P(kill)` predicted at the conversion's start, for zero-to-death; the win% low for comebacks; the danger peak survived for survival).

## Calibration

- **Today:** `examples/hl_score_dist.rs` reads up to 200 sampled `.slp` files from a folder, computes the single punish score for each conversion and prints percentiles; `MIN_SCORE = 0.90` came from that (top 7.4% of the sample).
- **New:** the example becomes `moment_dist`, run per type over the reference sample (the current sample now, the anonymised corpus later). It writes a small table, `moments_cdf.json`: for each type, a sorted list of quantile points of `raw`. A moment's rank is its percentile within its own type. The table is built offline, versioned, and loaded by both the server and the wasm (like the other site models).
- **Pick rule:** a candidate qualifies at its type's p90 or above *(call)*. The set picker sorts by percentile, then takes no second moment of a type until every qualifying type has one (variety), within 3 per set and 2 per game.
- **Windows by type** *(call)*: edgeguard and spike 60 frames lead / 40 tail; zero-to-death the whole conversion plus 45/40; comeback the turning stocks, cap 480; survival 90/60. The global cap stays `clips::CAP`.
- Weights: none hand-set beyond the thresholds above. Where a type uses models, it uses their outputs as `raw`.

## Shared API (server and wasm)

```text
stats_engine::moments::find(frames, &Models, Option<&Series>, &GameInfo) -> Vec<Moment>
stats_engine::moments::rank(&Moment, &Cdf) -> f32      // 0..1 within its type
stats_engine::moments::pick(Vec<Ranked>, Caps) -> Vec<Ranked>
```

- The server calls these from the highlight picker (replacing `punishes`/`score`), the recap worker (replacing `decisive_moment` as the comeback finder), `moments.rs` for card candidates, and `live_stats.rs` for stream labels (kind only, as a label).
- Moonwalk: `wasm_mw.rs` gains `mw_moments(code, code_len)` after the frame pass, returning JSON `[{game, kind, from, to, by, pct}]`. The page lists the best per type.
- `kind` names are labels in the shared library; the page text around them is TBD (owner).

## Moonwalk to clips and cards

Only an uploaded game can be clipped: the page sends `(identity key, from, to, kind)` and the server queues a `clip_jobs` row (new `job_kind` `moonwalk`) against the stored slpz. Cards from Moonwalk moments: signed-in only *(call)*.

## Upload pipeline

1. **In the browser**, after the fast pass, each game is checked against the filter: 1v1 (two players, not teams), vanilla (`has_gecko` false or the known netplay code-list hashes), Slippi 3.0.0 or later, no CPU (`PlayerKind`), at least 60 s of play *(call)*.
2. **Identity key** computed in the browser and sent first: `match_id` + `game_number` when present (3.14+), else `random_seed` + start time + the two codes, hashed (SHA-256). The server answers which keys it already has; only new games are sent. The same game uploaded by both players is stored once.
3. **Upload:** the raw `.slp` over TLS to `POST /v1/corpus/games` *(call)*.
4. **Server anonymiser:** strips display names, connect codes and UIDs from Game Start and metadata, replaces them with a coarse skill bucket (from the uploader's rating, if signed in, else "unknown"), re-checks the filter, converts to slpz, stores it, and discards the original in memory. The identity key stays (it is a hash).
5. **Ownership:** signed-in uploads get a row `(account_id, key)` so they can be deleted on request. Signed-out uploads have no link and cannot be deleted; the owner accepted that **(owner)**.

**Size estimates** *(to measure on 100 real files before launch)*: a `.slp` is roughly 2–6 MB for a 3–8 minute game; slpz is roughly a tenth, so ~0.3–0.6 MB per game. A heavy player's year (5,000 games) is ~2 GB to send and ~2–3 GB stored. 100,000 games is ~40–60 GB.

## Disk caps

- VPS disk first **(owner)**; R2 later.
- A corpus cap in config (start at 40 GB *(call)*). At 90% of the cap the server stops taking new games (answers "full", the browser skips the upload quietly). It never deletes stored games to make room.
- A floor on free VPS disk (start at 20 GB): below it, intake stops, whatever the cap.

## Abuse limits

- Body cap per game: 8 MB (a real game is well under; the ladder's 64 MB cap is not reused).
- Signed-out: per IP, 2,000 games and 3 GB per day, 20 concurrent requests *(call)*. Signed-in: 10,000 games per day.
- Rejected server-side: parse or filter failures, known keys, a file that doesn't match its claimed key. The key check is rate-limited separately.

## Privacy and settings

| Use | Control | Default | Wording |
|---|---|---|---|
| Moonwalk upload | Checkbox on the page | Upload on | Notice: "Your replays are saved to melee.rs to improve rankings and highlights for everyone. Names and connect codes are removed first." Checkbox: "Analyse only, don't upload" **(owner, approved)** |
| Replay training/corpus | Settings row, On/Off | On | Label and any sentence: TBD (owner) |
| Moonwalk clips public | Uses the existing highlight rows (`hl_list`, `hl_share`, …) | As today | As today |

- "Analyse only" still runs all of Moonwalk locally.
- One setting per use, never a master switch **(owner, standing)**.
- The Moonwalk spec's "Files never leave the browser" goal and anti-goal, and any page line saying nothing leaves the browser, are removed **(owner)**. The Moonwalk lines in `assets/legal/privacy.md` stay in step; any change to them is TBD (owner).
- The signed-out checkbox choice is kept in local storage only.

## Rollout order

1. **Gate (ship together):** the anonymiser, the corpus store with caps and limits, and the Settings opt-out row. No upload and no training use before all three are live **(owner, existing rule)**.
2. The Moonwalk notice and checkbox, and the removal of the old browser-only line.
3. The library with the first detectors (edgeguard, zero-to-death, spike, comeback) and `moment_dist`; the highlight picker switches over.
4. The remaining types; recaps, cards and stream labels switch over.
5. `mw_moments` in the wasm, then Moonwalk clips and cards.

## Open questions for the owner

1. The Settings row's label and sentence for the corpus/training opt-out (TBD).
2. Does Settings opt-out also stop ladder and bracket replays (already stored) from the corpus, or only Moonwalk uploads?
3. Does a signed-in player's Settings opt-out override a fresh Moonwalk visit (checkbox pre-ticked to "Analyse only")?
4. Should Moonwalk moments become public clips at all for signed-out visitors, or signed-in only?
5. Corpus cap on the VPS: is 40 GB acceptable before R2?
6. Display names of the moment types on pages (labels only, but which words).
7. Should the win% weights already shipped in Moonwalk v2 also be used for comeback ranking in the browser, or only the server table?


## Owner answers (Dec 12, all approved)

1. Settings row: "Save my replays" (on/off), with the line "Saved replays improve rankings and highlights. Names and connect codes are removed first."
2. Off covers every source: Moonwalk uploads and ladder/bracket replays used to improve rankings (one use, one switch).
3. A signed-in player who has switched it off starts Moonwalk with "Analyse only, don't upload" ticked.
4. Public clips only from signed-in players, under their existing highlight settings; signed-out visitors' moments stay private to them.
5. 40 GB collection cap on the VPS before R2; intake stops below 20 GB free.
6. Type labels: Edgeguard, Zero to death, Spike, Signature kill, Read, Comeback, Clutch, Four stock, Survival, Recovery.
7. No win% weights in the public page: Moonwalk ranks comebacks by stock deficit; the server's ranking is the exact one.

Status: design approved by the owner, Dec 12. Build after 0.1.0.
