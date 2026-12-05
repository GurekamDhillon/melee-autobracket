# Ladder: members-only rated quick queue

The ladder site is `melee.rs` (placeholder until it is set up). Players use plain Slippi
(Launcher and Dolphin) and nothing else. There is no uploader, companion app or client plugin.
Every client goes through the same flow, and Slippi's behaviour is the spec. That includes
Hero's Melee Unlocked and our own Rust build ("a faster Slippi client"): they broadcast their
51441 feed through Slippi Launcher and connect by Slippi Direct like anyone else. No ladder
feature depends on the client.

## How a player plays

1. Sign in on the site with Discord. The ladder is for members of its Discord server.
2. On `/ladder/queue`, link your Slippi connect code (`ABCD#123`).
3. Open Slippi Dolphin first. Then, in Slippi Launcher, go to the Spectate page, Broadcast,
   "Start Broadcast", and paste the ladder's Spectator ID shown on the queue page. **Paste the
   long Spectator ID, not a connect code.** A broadcast started before Dolphin is open fails.
4. Join the queue. When matched, the page shows the opponent's connect code: play them on Slippi
   Direct, best of 3 (configurable).
5. Results are read from the broadcasts; there is nothing to report. Your first broadcast to the
   ladder also proves your connect code is yours (see below).

## Decided ruleset (owner, Dec 4)

These are the defaults:

- **One rating result per set**, not per game (Glicko-2, one win or loss per set).
- **A quit-out (LRAS) is a loss** for the player who quit (`lras_is_loss = true`).
- **One-sided broadcast: wait 5 minutes, then count** (`one_sided = "wait"`,
  `one_sided_wait_secs = 300`). With the one-broadcast-per-set watch below, "one-sided" means
  only one of the two players was broadcasting; a game from the watched stream while the other
  player's broadcast is live counts at once.
- **No-show cooldowns grow on repeats**: 15 minutes, doubled for each further no-show within 30
  days, capped at 7 days.
- **The ladder Launcher runs on the owner's desktop** for now (a desktop session; the server's
  viewer reaches it on loopback or through an SSH tunnel).

## How games are followed

```
player's Dolphin --51441--> player's Slippi Launcher --broadcast--> Slippi
   --> the ladder account's Slippi Launcher (on our machine, Spectate Remote Control on)
   --> loopback WebSocket --> ladder_viewer (in the server) --> .slp files --> ladder::ingest
```

The server never talks to Slippi's servers and never signs in to Slippi. A real Slippi
Launcher, signed in as the ladder's Slippi account, receives the broadcasts players point at the
account's Spectator ID. Its **Spectate Remote Control** feature (Launcher setting, default port
49809, WebSocket subprotocol `spectate-protocol`, loopback only, one client) lets
`crates/ladder_viewer` list broadcasts, ask the Launcher to watch them, and learn the path of each
.slp file the Launcher writes (`new-file-event`, `game-end-event`). The message shapes are in
`crates/ladder_viewer/src/protocol.rs`.

- **One broadcast per set.** The Launcher writes every watched broadcast into one folder and
  names each file by the game's start time to the second (`Game_YYYYMMDDTHHMMSS.slp`, slippi-js
  `SlpFileWriter`; the folder is the global `spectateSlpPath` setting, and the remote-control
  `spectate-broadcast-request` takes no path). Both players' broadcasts of one game start in the
  same second, so watching both writes two streams into one file and ruins it (seen in the
  first real two-account test, Dec 4). So the viewer watches **one broadcast per active set**
  (`[ladder.viewer] one_per_set`, default on): the other player's broadcast is only checked for
  presence in the Launcher's broadcast list. With both broadcasting, the watched side alternates
  after each game (`alternate`), so both players' streams carry the set; the switch happens
  between games only (a watch is never stopped mid-game). If the watched player stops
  broadcasting, the other one is watched from the next list refresh. A broadcast of a player in
  no active set is not watched.
- **Clash guard.** If two watched broadcasts still write one file (a policy turned off, or two
  sets' games starting in the same second), the viewer reports the game as lost, never as a
  result. The set notes an excluded game ("not recorded; replay it") and a Discord post asks
  the players to replay it.
- Each watched broadcast is one playback Dolphin window on the Launcher's machine, so
  `max_watching` caps them (default 16; one per active set). A broadcast that leaves the list
  is stopped (its window closes). If the operator closes a playback window, that broadcast is
  not re-watched for a minute.
- **Reconnects.** When the Launcher connection drops, the viewer reconnects with backoff. On
  reconnect it reports finished .slp files in the spectate folder that it missed. Their
  broadcast is unknown, so they count as a copy from an unknown stream. On server start it
  also scans the last hour.
- **Files.** Only `.slp` files inside the spectate folder are read: the configured folder, or
  the one the Launcher names in its first watch answer.

## Identity

- **Discord sign-in** goes through the identity layer (Zitadel and oauth2-proxy; README
  "Phase 2"). The `token` hook binds the account's Discord id from the Zitadel user's metadata,
  which the `idp-intent` hook wrote at the first Discord login.
- **Members only.** Every `sync_secs`, the server lists the Discord server's members with our
  bot's token (`GET /guilds/{id}/members`, paged), optionally only those holding
  `member_role`, and stores their ids. Players need no extra OAuth scope (no `guilds`). The bot
  needs the **Server Members** privileged intent turned on in the Discord developer portal.
- **Connect code ownership** is proven by the first broadcast that comes from the code. The
  broadcast's name (or its broadcaster's name) must be the code, and the game's own Game Start
  must record that code with the broadcaster's Slippi uid (Slippi 3.11+; older games are
  matched on the code alone). The uid is then stored. Later broadcasts under that code from
  another uid are refused, and one Slippi uid can prove only one code.

## Sets

- **Pairing.** Players are taken oldest first and paired with the closest-rated queued player,
  as long as both players' windows cover the rating gap. A window is `window_base +
  window_per_sec * seconds waited`, capped at `window_max`.
- **Games.** A game belongs to the active set whose two connect codes it carries: Game Start
  codes, else metadata codes. Copies are matched by the online match id and game number
  (Slippi 3.14+), else by the seed and setup.
- **Two-sided games** (both players broadcasting; one stream watched, see above). A game from
  one player's stream counts at once when the other player's broadcast was live in the
  Launcher's list as it arrived: both players are present, and the watched stream is the
  record. The streams' cross-check therefore happens only when two copies of one game do
  arrive (a missed-file scan, or a copy from an unknown stream): they must agree on the
  winner, the final stocks and the stage. If they disagree, the set is held as `disputed` and
  an organiser decides (`POST /ladder/api/admin/sets/{id}/resolve`).
- **One-sided games** (only one player was broadcasting), set by `one_sided`: `wait` (default)
  waits `one_sided_wait_secs` (5 minutes) for the other player's broadcast, then counts the
  game. `accept` counts it at once. `reject` excludes it after the wait, and the players replay
  it.
- **Ruleset.** Accepts what normal Slippi netplay produces. Gecko codes, UCF and the stock
  netplay settings are **not** checked. Checked: a legal stage, the configured stocks and timer,
  1v1 with no teams, and a finished game (no Game End means a disconnect: replay it) with a
  winner. A No Contest is excluded unless it was a quit-out (LRAS), which counts as the
  quitter's loss (`lras_is_loss`). Every excluded game keeps its reason on the set page.
- **No-shows and abandoned sets.** If no game is seen `no_show_secs` after pairing, the set is
  void. A player who was not broadcasting while the opponent was is barred from the queue for
  `no_show_cooldown_secs` (15 minutes), doubled for each further no-show within
  `no_show_memory_secs` (30 days), at most `no_show_cooldown_max_secs` (7 days). A set with no new game for `idle_secs` is void (abandoned). Void
  sets are not rated.
- **Client field.** Each game records what the file shows about its client. Broadcast copies
  are written by the watching Launcher, which writes the metadata, so this is usually
  `slippi-stream (gecko <hash>)`. Our engine's own exports carry a marker (`gd-rust`). Hero's
  0xE0 build message goes only to netplay peers and is not in the broadcast feed, so nothing
  known in the .slp identifies Melee Unlocked yet.

## Ratings

- Glicko-2 (`crates/bracket/src/glicko.rs`), one outcome per set, per season. Deviation grows
  for every `period_days` without a set. A rating stays provisional until `provisional_sets`.
- The leaderboard sorts established players by `rating - 2*rd`, then provisional ones.
- Every rated set writes a history row for both players.
- `bracket::seed_by_rating` seeds brackets from ladder ratings (unrated entrants last).
- `POST /ladder/api/admin/seasons {"name"}` ends the season and starts the next.

## Routes

| Method | Path | Who | Answer |
|---|---|---|---|
| GET | `/ladder`, `/ladder/queue`, `/ladder/players/{id}`, `/ladder/sets/{id}` | public | pages |
| GET | `/ladder/api/on` | public | 204 while the ladder is on (the top bar's QUEUE button) |
| GET | `/ladder/api/leaderboard` | public | season, players, finished sets, players queued, the top 200 rated players plus the signed-in viewer's row (each with rank, last 10, rating trend, last change), latest sets |
| GET | `/ladder/api/players/{account}` | public | rating, rank, last change, the season's rating line, history, recent sets (each with change and win% line; the recap `share_id` only for the player themselves, signed in) |
| GET | `/ladder/api/sets/{id}` | public | set (each player's rating before/after; the signed-in viewer's own recap `share_id`, never the opponent's) and every game with state, reason, client, replay hash |
| GET | `/ladder/api/me` | signed in | membership, code, proven, Spectator ID, queue status |
| POST | `/ladder/api/link` `{"code"}` | signed-in member | 204; refusals carry `code`: 400 `bad_code`; 403 `not_member`; 409 `code_in_use` or `in_set` (+`set_id`) |
| GET/POST/DELETE | `/ladder/api/queue` | signed in | status / join (204; refusals carry `code`: 403 `not_member`, 409 `no_code`, `in_set` (+`set_id`), `cooldown` (+`until`)) / leave |
| POST | `/ladder/api/admin/sets/{id}/resolve` `{"outcome": "a"\|"b"\|"void"}` | organiser | 204 |
| POST | `/ladder/api/admin/seasons` `{"name"}` | organiser | `{"id"}` |
| POST | `/hooks/zitadel/idp-intent`, `/hooks/zitadel/token` | Zitadel (signed) | spec section 4 |

Every ladder route is 404 when `[ladder]` is not configured.

## Discord posts

A finished set queues a one-line post in `ladder_posts`, for example
`A beat B 2-1 (+18 / -18). https://melee.rs/ladder/sets/12`. A void no-show or a dispute also
queues a line. The poster sends queued posts to the webhook URL read from `webhook_url_file`
(the URL must start with `webhook_url_prefix`). It sends `allowed_mentions: {parse: []}` and
breaks up any `@` in names, so posts never ping anyone.

## Configuration

```toml
[ladder]
site = "https://melee.rs"
spectator_id = "<the ladder Slippi account's Spectator ID>"
best_of = 3
legal_stages = [2, 3, 8, 28, 31, 32]   # FoD, PS, YS, DL, BF, FD
stocks = 4
timer_secs = 480
one_sided = "wait"                       # accept | wait | reject
one_sided_wait_secs = 300
no_show_secs = 600
idle_secs = 1200
no_show_cooldown_secs = 900              # doubled per repeat within no_show_memory_secs
no_show_cooldown_max_secs = 604800
no_show_memory_secs = 2592000
window_base = 100.0
window_per_sec = 5.0
window_max = 700.0
provisional_sets = 10
period_days = 7.0
members_only = true                      # needs [identity] and [ladder.discord]
webhook_url_file = "/etc/autobracket/ladder-webhook-url"

[ladder.viewer]
url = "ws://127.0.0.1:49809"             # loopback only
# spectate_dir = "C:/Users/<ladder>/Documents/Slippi/Spectate"   # default: learned
max_watching = 16
one_per_set = true                       # never both players' broadcasts of a game
alternate = true                         # switch sides between games
list_interval_ms = 3000

[ladder.discord]
guild_id = "<server id>"
bot_token_file = "/etc/autobracket/discord-bot-token"
# member_role = "<role id>"
sync_secs = 600
```

Win% on recaps is computed from a weights file, which is not in the repository:

```toml
[recaps]
model_path = "/etc/autobracket/evalbar-noskill.bin"   # absent: recaps are built without win%
every_frames = 10                                      # frames between win% samples
image_cache_dir = "/var/lib/autobracket/recap-img"     # absent: recap-img beside the database
```

A recap's share images (`/r/{share_id}/{panel}.png`, 1080×1350; `?size=unfurl` gives the
1200×630 link preview) are rendered on first request and cached in `image_cache_dir` as
`{share_id}-{version}-{panel}-{size}.png`. A rebuilt recap has a new version, so it gets new
files, and the old version's files are deleted when the first new one is written. The cache
can be emptied at any time.

## Operating the Launcher

- The Launcher runs on a machine with a **desktop session** (for now: the owner's desktop). It is an Electron app, and every
  watched broadcast opens a playback Dolphin window, so it cannot run headless. That machine
  must reach the server's viewer on loopback: run the server on the same machine, or carry the
  port over an SSH tunnel (`ssh -L 49809:127.0.0.1:49809`). The viewer refuses non-loopback
  URLs.
- Setup, once: install Slippi Launcher, sign in as the ladder's Slippi account, set Dolphin up
  (no ISO is needed to spectate, but playback needs a Melee ISO set in the Launcher). Then on
  the Spectate page, open "Spectate Remote Control" and start it on port 49809. Put the
  account's Spectator ID in `ladder.spectator_id`.
- **After a Launcher restart, someone must start Remote Control again** (the Launcher does not
  start it by itself). Until then the server logs "Slippi Launcher remote control
  disconnected" and keeps retrying (backoff up to 30 s). Games that finished while it was down
  are picked up from the spectate folder on reconnect.
- Only one client may connect to Remote Control at a time. Do not run `ladder-watch` while the
  server's viewer is connected.
- Leave the playback Dolphin windows alone. Closing one stops that broadcast's watch for a
  minute.

## Tools and local runs

- `cargo run -p ladder_viewer --bin ladder-watch -- probe` connects to a Launcher, prints the
  number of broadcasts, and watches nothing.
- `ladder-watch watch [--games N] [--copy-to DIR] [--show-names]` watches every broadcast and
  prints one line per finished game. Codes and names are printed only with `--show-names`. `--one`
  watches one broadcast at a time and moves to the next after each game (use it when both
  players of a test set broadcast).
- `ladder-watch fake --port 49809 --dir DIR --broadcast b1=TEST#001,uid-1 --game b1=FILE.slp`
  runs a fake Launcher that plays .slp files as broadcasts. Point `ladder-watch watch` or the
  server's `[ladder.viewer]` at it.
- The whole flow runs in the end-to-end test (`cargo test -p autobracket-server --test ladder`;
  the server builds on Linux/WSL only). A fake Launcher with the real Launcher's start-second
  file names plays every game of a best of 3 on both players' broadcasts at once; the server's
  viewer watches one of them, alternating between games, the set is recorded, ratings move, and the post
  reaches a fake Discord webhook. A manual web run also needs the identity layer (Zitadel and
  oauth2-proxy), because the queue routes require Discord sign-in.
