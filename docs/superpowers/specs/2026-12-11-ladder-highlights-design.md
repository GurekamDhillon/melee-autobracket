# Ladder highlights — design

Dec 11, 2026. The owner's decisions are marked **(owner)**. My own calls are marked *(call)*, and the owner may change them.

## Why

Two jobs **(owner)**:
1. **Give players something to share.** A short clip of a ladder moment, with a link that previews in Discord and X, and a download.
2. **Feed Twitch between sets.** When no set is on air, the meleerust channel plays highlights instead of the static idle screen.

## Goals

- Every counted ladder set yields a few automatic highlights, with no one lifting a finger **(owner: automatic + "clip this")**.
- Either player can clip any moment of their own games ("clip this") **(owner)**.
- A public **Highlights** page lists all visible clips. Every other place on the site shows only admin-featured clips **(owner)**.
- The Twitch idle loop plays admin-featured clips first, then tops up with the newest automatic ones **(owner)**.
- Rendering is exact, from the replay, on the GPU, never on the CPU (standing rule).

## Non-goals

- No editing tools: no trimming UI, no captions, no music.
- No uploads to YouTube, TikTok or X from the site. Players share the link or the file.
- No highlights for bracket events in v1. Same machinery, later.
- No card-artwork automation. The moment-card SVG step stays manual unless asked.

## Anti-goals

Each of these would count as a failure even if the feature works:
- The stream drops frames because the box is rendering clips.
- A hidden clip still shows anywhere: the Highlights page, a share link, the Twitch loop or an embed.
- Clips from disputed or void sets, or from test data, reach public pages.
- Any player-facing sentence ships without the owner's OK (site copy rule). Labels only, until approved.

## What exists today

- **Clip pipeline (`clips.rs`).** It holds `card_clips` jobs. A worker API (claim, lease or heartbeat, replay fetch, upload, fail, retries per engine build) serves `/cards/clip/{moment}.mp4` with byte ranges. Worker keys are `cw_...`.
  - The one worker key is labelled "desktop" (caps gpu and nvenc). It rendered 2 clips by hand on Dec 8 and hasn't checked in since Dec 9.
  - The renderer itself lives in the workspace repo.
- **Moment windows.** `clips::window(start, hit, last)`: LEAD 60 frames before the move, TAIL 90 after the hit, CAP 480.
- **Swings.** `winprob::swings(series, frames, SWING_MIN_DELTA)` finds the win% swings. It's used live (`live_stats.rs`), in the overlays, and per finished set by the recap worker (`recap/worker.rs`).
- **Kills and moves.** The move-stats tick (`moves.rs`) records `game_moves` per counted game, including kill hits.
- **Replays** are kept on the VPS until the set is on YouTube (retention rule).
- **Channel overlays** (`/overlay/channel/{key}/...`) feed the box's OBS browser sources. `director.json` drives the box's scenes.

## Approaches

1. **Extend the card clip pipeline into one clip system with two kinds: card moments and highlights.** *(chosen — the owner handed over the how)* Reuses the worker API, leases, retries, serving and the renderer. Card clips start flowing again for free.
2. **A separate highlights pipeline.** Its own tables, worker and storage. Cleaner on its own, but it duplicates working code and adds a second service on the box.
3. **Record from OBS on the box.** Play each replay in the spectate window and capture it. No renderer work, but real-time or slower, it occupies the stream's window and the framing is inexact. Rejected.

## Design

### 1. Data

- New table `highlights`, one row per clip-worthy moment:
  - `id`, a public share id (random, URL-safe);
  - `game_id`, `set_id`;
  - `kind`: `auto_swing`, `auto_kill` or `player`;
  - `by_account`, for player clips;
  - `subject_side`, the player the moment is about;
  - `from_frame`, `to_frame`;
  - `score`, for auto ranking;
  - `state`: `queued`, `ready`, `failed` or `none`;
  - `hidden_at`, `hidden_by`, `featured_at`, `featured_by`, `feature_rank`;
  - `created_at`.
- Rendering jobs: generalise `card_clips` into `clip_jobs` with `kind` (`card` or `highlight`) and `ref_id`. A migration moves the existing rows. Worker routes stay as they are; claim returns `kind` and the window *(call)*.
- Files live under `<replay_dir>/ladder-clips/` (`CLIP_DIR`), as now. They're served at `/clips/{share_id}.mp4`, and also `/cards/clip/...` for cards. Both go through one visibility check.

### 2. Picking automatic moments (after a set is counted)

- Runs on the existing worker tick once a set is `done` and every game is counted. Never for `disputed`, `void` or test data.
- Candidates per game:
  - each swing of at least `SWING_MIN_DELTA` (window: 90 frames before the swing's start, 90 after its end, capped at 480);
  - each kill (`clips::window` around the kill hit).
- Overlapping candidates merge.
- Score = swing size, plus a bonus for kills at high percent and for the set-deciding stock *(call; tunable constants, unit-tested)*.
- Keep the top **3 per set** *(call)*, at most 2 from one game.
- Re-running is idempotent: a set is picked once.

### 3. "Clip this" (player clips)

- On the set page's game list (`/ladder/sets/{id}`), each game gets a **Clip** control for the set's two players: a scrubber over the game's timeline (the win% line is already available) and a 4 to 8 second window.
- Limits *(call)*: up to 5 player clips per player per set, within 7 days of the set ending. Only on counted games of done sets.
- The server snaps and caps the window (at most 480 frames) and queues it like an automatic clip.

### 4. Rendering (the 2060 SUPER box)

- **Renderer:** the existing worker `tools/clips/card_clip_worker.py` (workspace branch `tools/clip-worker`) driving `melee.exe clip` (headless wgpu + `h264_nvenc`, audio from the engine mix, ≤ 8 s, owner-play pause, job object, below-normal priority), run as a standing Windows service on the GPU box ("Downstairs"). It uses its own `cw_` worker key, labelled `gpubox`. GPU render plus NVENC, 1080p60, game audio, H.264 MP4 with faststart.
- **The stream comes first:**
  - the service polls `director.json`; while a set is on air (`set` non-null) it claims nothing new and lets the current job finish at below-normal priority;
  - between sets it renders at full speed.
- **Disk:** at most 2 GB working space inside the box's 25 GB cap. Each file is deleted after a successful upload.
- **Fallback:** the desktop worker (existing key), run on demand.
- **Install:** the service is installed only with the owner's approval in the box's session (box rule).
- **Look:** the game as the renderer draws it, with no overlays, plus a small melee.rs mark *(call; the mark is the brand-kit asset)*.

### 5. Visibility and curation

- **Visible** means: `state = ready`, not hidden, the set counted and not void or disputed, and neither player has hidden their profile, where that setting exists.
- **Highlights page** (`/highlights`, nav label "Highlights"):
  - every visible clip, newest first;
  - filters for player and character;
  - a grid of muted autoplay-on-hover previews, with poster frames.
- **Share page** (`/highlights/{share_id}`):
  - the clip, both players, characters, stage, a set link, a download, and an `og:video` / `twitter:player` card so links preview in Discord and X;
  - labels only.
- **Admin** (new admin section "Highlights"):
  - every clip, with **Feature**, **Unfeature**, **Hide** and **Unhide**, and a drag or rank for featured order;
  - Hide removes the clip everywhere at once, including the share page (404) and the Twitch loop.
- **Rest of the site** (home, player pages, stream page, ladder): featured clips only.

### 6. Twitch idle loop

- **Playlist** endpoint `GET /overlay/channel/{key}/highlights.json`: featured clips in rank order, then the newest automatic visible clips, up to 20.
- **Page** `/overlay/channel/{key}/highlights`: full-frame, plays the list in order with a small caption (player names, characters) using the overlay look. It reloads the list between clips.
- **Fallback:** with no clips it shows the existing idle graphic.
- **Box:** the Idle scene's browser source loads this page, with audio on that source only (the idle graphic stays silent). Changing the box needs the owner's OK in its session.
- **Hidden clips** drop out at the next refresh.

## Constraints and rules

- **Licence:** site code is AGPL-3.0+.
- **Clip files:** rendered from players' replays, kept on the VPS disk (R2 later).
- **Never** print or log worker keys or the channel overlay key.
- **Copy:** player-facing strings are labels only. Sentences go to PENDING in `copy_rule.rs` for the owner.
- **Zero lag:** the stream must not drop frames. Measure the box's skipped frames during a render to check.

## Testing

- Unit tests:
  - candidate scoring and merging;
  - the top-3 rule;
  - player clip limits;
  - visibility, covering hide, void, disputed and test data;
  - the playlist order (featured first, then newest).
- Integration tests:
  - claim, render (a fake worker) and upload for both kinds;
  - card clips still served after the migration;
  - a hidden clip returns 404 everywhere;
  - `og` tags present.
- On the box:
  - one real render during an idle period;
  - stream frame drops checked before and after;
  - pause and resume around a live set, shown with a fixture `director.json`.

## Left to the builder

- Exact score constants.
- Thumbnail and poster extraction (the renderer or the server).
- Page layout, within the site's existing components and the brand kit.
- How the worker reports `kind` capabilities.

## Builder-check resolutions (Dec 11)

My calls, settled after the builder check. The owner may override any of them.

**Renderer.** The renderer exists. `tools/clips/card_clip_worker.py` runs `melee.exe clip --from F --to T --size WxH --fps 60 --codec h264`, which:
- takes any frame window, at most 481 frames;
- produces audio and checks that it's audible;
- pauses while the owner plays.

What changes in the worker:
- **Size:** highlights render at `--size 1920x1080`, and `check_clip` accepts that size. Card clips stay at 720p.
- **Pause while a set is on air:** add a director gate. While `director.json` `set` is non-null, it claims nothing and hands the running job back as `paused`. The gate is `set`, not `live`.
- **The melee.rs mark:** burned in by the worker with an ffmpeg `overlay` pass on the GPU (`h264_nvenc` re-encode). If that costs over 2 s per clip, ship without the mark.

**Kills.** There are no separate kill candidates. The recap worker already stores swings per game (`swings_json`: `from_frame`, `to_frame`, `by_port`, `kind`, `delta`), and a swing of kind `Stock` covers each kill. The picker reads only stored swings and never re-parses replays.
- Window: `from_frame - 90` to `to_frame + 90`, capped at 480 frames around the swing's centre.
- Merging: overlapping windows merge before the top-3 count.

**Data.**
- `highlights` is authoritative for visibility and curation. Render state lives only on the job, so `highlights.state` is dropped and read through `clip_jobs`.
- `clip_jobs(id, job_kind 'card'|'highlight', ref_id, ...)`: `ref_id` is the moment id for cards and `highlights.id` for highlights.
- Migration: create `clip_jobs`, copy the `card_clips` rows, then drop `card_clips`. File names become `<job_id>-<sha12>.mp4`; the existing 2 files are renamed in the migration.
- Worker routes move to `/v1/clips/jobs/{job_id}/...`. The old `/v1/clips/{moment}/...` routes stay as aliases for card jobs, until the worker on every machine is updated.

**Claims.**
- The existing claim field `kind` keeps its meaning. A new field `job_kind` is added. Old workers ignore it and advertise no `highlight` cap, so they only get card jobs.
- Priority: player clips first, then automatic highlights, then cards, newest first within each.

**Serving.** `/clips/{share_id}.mp4` and the share page apply the same visibility rule as the Highlights page.
- Hidden clips are blocked at the route (404), and their files are deleted 30 days after hiding.
- Unhiding within those 30 days restores the clip; after that, it re-queues a render.

**Player clips.**
- Created with `POST /ladder/api/sets/{id}/games/{n}/clips {from, to}`, under a web session plus CSRF. The server checks that the caller is one of the set's two players.
- The clip is about the clipper (`subject_side` = their side) and is public like an automatic clip.
- The scrubber uses the stored win% series. For a game without one, the request queues the recap worker for that set first and answers `202`.

**Twitch loop gate.** The box shows the loop on the Idle scene, so while `set` is null. A new browser source on Idle is a box change, which needs the owner's OK in that session.

**Privacy (owner, Dec 11): separate settings, not one switch.**

The owner's instruction: players may accept one use and refuse another, so each use of a player's games gets its own setting on the account page. Each is a label plus On or Off, default On. That matches today's `recaps_public` default.

| Setting (label) | Column | When Off |
|---|---|---|
| Public recaps | `recaps_public` (existing) | The recap page is visible only to the set's two players. It no longer gates highlights. |
| Highlights page | `hl_list` | Clips involving the player are left off `/highlights` and the player pages. |
| Share links | `hl_share` | A clip's share page and `.mp4` return 404, except to the set's two players. |
| Featured on site | `hl_feature` | Admins can't feature their clips; existing features drop out. |
| On Twitch | `hl_twitch` | Their clips never play in the channel's idle loop. |
| Clips by opponents | `hl_opp_clip` | The opponent's "clip this" can't pick a moment from their games. Automatic clips and their own clips are unaffected. |
| Live on stream | `live_onair` | Their ladder sets are never put on air on Twitch or melee.rs/stream: the director skips them, and the admin "Put on stream" is refused. |

Rules:
- A clip involves both players. A use is allowed only if **both** players allow it.
- Turning a setting Off applies at once, everywhere that setting covers. Shared links stop working if `hl_share` goes Off. Turning it back On restores, provided the files still exist.
- The renderer still renders clips with uses switched off, so turning a setting On later has something to show. Exception: nothing renders if every use is Off for either player.
- The labels in the table are labels (site copy rule). Any explanatory sentence under them needs the owner's OK.
