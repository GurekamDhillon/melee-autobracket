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

- **Watch policy.** By default only broadcasts named by a linked connect code are watched
  (`[ladder.viewer] linked_only`). Each watched broadcast is one playback Dolphin window on the
  Launcher's machine, so `max_watching` caps them (default 16). A broadcast that leaves the list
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
  codes, else metadata codes. Both players' copies are matched by the online match id and game
  number (Slippi 3.14+), else by the seed and setup. The two copies must agree on the winner,
  the final stocks and the stage. If they disagree, the set is held as `disputed` and an
  organiser decides (`POST /ladder/api/admin/sets/{id}/resolve`).
- **One-sided games** (only one player's broadcast showed the game), set by `one_sided`:
  `wait` (default) waits `one_sided_wait_secs` for the other stream, then counts the game.
  `accept` counts it at once. `reject` excludes it after the wait, and the players replay it.
- **Ruleset.** Accepts what normal Slippi netplay produces. Gecko codes, UCF and the stock
  netplay settings are **not** checked. Checked: a legal stage, the configured stocks and timer,
  1v1 with no teams, and a finished game (no Game End means a disconnect: replay it) with a
  winner. A No Contest is excluded unless it was a quit-out (LRAS), which counts as the
  quitter's loss (`lras_is_loss`). Every excluded game keeps its reason on the set page.
- **No-shows and abandoned sets.** If no game is seen `no_show_secs` after pairing, the set is
  void. A player who was not broadcasting while the opponent was is barred from the queue for
  `no_show_cooldown_secs`. A set with no new game for `idle_secs` is void (abandoned). Void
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
| GET | `/ladder/api/leaderboard` | public | season, rated players |
| GET | `/ladder/api/players/{account}` | public | rating, history, recent sets |
| GET | `/ladder/api/sets/{id}` | public | set and every game with state, reason, client, replay hash |
| GET | `/ladder/api/me` | signed in | membership, code, proven, Spectator ID, queue status |
| POST | `/ladder/api/link` `{"code"}` | signed-in member | 204; 400 bad code; 403 not a member; 409 code taken or in a set |
| GET/POST/DELETE | `/ladder/api/queue` | signed in | status / join (204, 403, 409) / leave |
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
no_show_cooldown_secs = 900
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
linked_only = true

[ladder.discord]
guild_id = "<server id>"
bot_token_file = "/etc/autobracket/discord-bot-token"
# member_role = "<role id>"
sync_secs = 600
```

## Operating the Launcher

- The Launcher runs on a machine with a **desktop session**. It is an Electron app, and every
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
  prints one line per finished game. Codes and names are printed only with `--show-names`.
- `ladder-watch fake --port 49809 --dir DIR --broadcast b1=TEST#001,uid-1 --game b1=FILE.slp`
  runs a fake Launcher that plays .slp files as broadcasts. Point `ladder-watch watch` or the
  server's `[ladder.viewer]` at it.
- The whole flow runs in the end-to-end test (`cargo test -p autobracket-server --test ladder`;
  the server builds on Linux/WSL only). A fake Launcher plays both players' broadcasts of a
  best of 3, the server's viewer follows them, the set is recorded, ratings move, and the post
  reaches a fake Discord webhook. A manual web run also needs the identity layer (Zitadel and
  oauth2-proxy), because the queue routes require Discord sign-in.
