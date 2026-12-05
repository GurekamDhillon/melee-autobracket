# Ladder status (branch `ladder`, 2026-12-04, updated after the first real online set)

Design and operations: [ladder.md](ladder.md).

## Done

1. **Merge.** `phase1` merged into `main` as branch `ladder`. Main's files that had picked up
   CRLF line endings were normalised to LF first. All workspace tests pass.
2. **Viewer** (`crates/ladder_viewer`). Client of Slippi Launcher's Spectate Remote Control,
   with a watch policy, reconnects, a missed-file scan, the spectate-folder check and a
   `max_watching` cap. Also a fake Launcher and the `ladder-watch` tool (probe, watch, fake).
   - Checked against the owner's real Launcher (owner's account, until the ladder account
     exists): broadcast listed, watch started, one offline CPU game read end to end.
   - No direct Slippi connection and no Firebase: both were dropped after the Slippi terms of
     service review.
3. **Identity.** Zitadel `token` and `idp-intent` hooks bind the account's Discord id. The
   members-only gate checks the bot's guild member list. A connect code is linked on the web
   and proven by the first broadcast (the broadcaster uid matches the Game Start uid).
4. **Quick queue and sets.** Pairing by rating with a widening window, sets tracked from both
   broadcasts (one watched per set, see below) with a cross-check, the one-sided rule, ruleset
   checks, no-shows with growing cooldowns, abandoned sets, and an organiser resolve route.
5. **Ratings.** Glicko-2 per season, idle growth of the deviation, provisional until N sets,
   history, new-season route, `bracket::seed_by_rating`.
6. **Surfaces.** Leaderboard, queue, player and set pages with their JSON, and Discord webhook
   posts.
7. **Recaps** (Dec 4). Every rated set gets a recap for each player: cards grouped into five
   panels, a desktop viewer at `/r/{share_id}`, share images, and game reports for organisers.
   See [ladder.md](ladder.md#recaps).
8. **Site redesign** (Dec 4). Every page now uses the Signal layout: a title row with the big
   numbers, a wide panel beside a side column, and tables below. Desktop comes first.
   - The home page is the pitch when signed out and the hub when signed in.
   - Pages carry labels and numbers only, and `every_page_carries_no_prose` guards that.

Tests: 589 pass, 0 fail, 12 ignored, in the whole workspace (the server builds in WSL; it is
Unix-only). New in this branch: 14 ladder server tests including the end-to-end test,
7 viewer integration tests, 4 viewer unit tests, 4 Glicko/seed tests and 2 replay tests.

## Real test, Dec 4: Slippi x broadcast, a real online set

Two of the owner's own accounts (desktop and laptop) played an online set on Slippi Direct and
both broadcast to the owner's account; the owner's Launcher was watched through Remote
Control by `ladder-watch`. Files stay under `_build/agents/ladder/real-games/set1` (never
committed).

- **Game 1: correct.** Only the laptop was broadcasting yet. Yoshi's Story, Fox vs Falco, 4266
  frames, end method 2 (game), P1 wins, online, both connect codes in Game Start.
- **Game 2: broken by a file clash.** Both accounts were broadcasting and both were watched.
  Both streams started the game in the same second and the Launcher wrote both into
  `Game_20261204T183334.slp`. The result read as Pokemon Stadium, 1083 frames, no Game End.
- **Cause, from source.** slippi-js `SlpFileWriter` names a new file
  `Game_<yyyyMMdd>T<HHmmss>.slp` from `new Date()` at Game Start, in the writer's folder; the
  Launcher's `spectate_manager.watchBroadcast` gives every watched broadcast a writer on the
  same folder (the `spectateSlpPath` setting). `spectate-broadcast-request` takes only
  `broadcastId` and `dolphinId`: there is no per-broadcast path.
- **Fix chosen: watch one broadcast per set** (option a). The other player's broadcast counts
  as presence (listed live). Two Launchers (b) would need a second Slippi account and machine
  session; a delayed start (c) cannot be controlled from our side, and a one-second race would
  stay; a per-broadcast path (d) does not exist in the Launcher. The watched side alternates
  between games, a game from the watched stream counts at once while the other player is
  broadcasting, and the one-sided rule now means "only one player was broadcasting". A clash
  that still happens is reported as a lost game (replay it), never as a result.
- Tests: `two_broadcasts_of_one_game_collide_in_one_file_and_are_reported_lost` (the fake
  Launcher now names files by start second, as the real one does, and reproduces the clash),
  `one_broadcast_per_pair_and_switching_between_games`, the end-to-end test (every game played
  on both broadcasts, one watched, alternating), `present_opponent_counts_a_single_stream_game_at_once`,
  `lost_games_are_noted_for_a_replay`, `no_show_cooldowns_double_up_to_the_cap`.
- Not yet re-run for real: a full set with the fix. Next owner test: both accounts broadcasting,
  `ladder-watch watch --one --copy-to <dir>` (the rebuilt exe; `--one` watches one broadcast at a
  time and moves on after each game, like the server).

## Not done / next

- Zitadel `user-event` hook (account removal and disable), and the rest of phase1's stub
  routes (account page, admin web, set flow, site): untouched beyond what the ladder needs.
- Per-character ratings (games store characters; ratings are per player only).
- Hiding a player's name (goalposts stage 2), and a public replay download for set games.
  The replays are stored under `<replay_dir>/ladder/<set>/<sha>.slp`.
- Queue notifications (Discord DM or ping when matched). Today the queue page polls.
- Polish of every page (owner, Dec 4: the polish audit comes after the current work).

## Support matrix

"Tested" means run against that client's real output. "Fake" means covered with fabricated
replays only.

| Feature | Slippi (Launcher + Dolphin) | Melee Unlocked (Hero) | Our Rust build |
|---|---|---|---|
| Broadcast reaches the ladder Launcher | tested (offline game; real online set, two accounts) | untested | untested |
| Game read from the Launcher's .slp | tested (real online game 1) | untested | untested |
| Online match id / game number in Game Start | tested (real online set) | untested | untested |
| Connect code and uid in Game Start (ownership proof) | tested (both codes, real online set) | untested | untested |
| Both players broadcasting one game | tested: clashes in one file when both are watched; fixed by one watched broadcast per set (fake-tested, real re-test pending) | untested | untested |
| Both streams matched and cross-checked | fake (now only when two copies arrive) | untested | untested |
| Ruleset checks (no Gecko/UCF checks) | fake | untested | untested |
| LRAS, disconnect (no Game End) handling | fake | untested | untested |
| Client field in the game record | `slippi-stream` (the Launcher writes the metadata) | not identifiable yet (0xE0 is peer-only) | `gd-rust` marker only in our own exports, not in broadcast copies |
| Slippi Direct by connect code | (Slippi's own) | untested | untested |

## Switching to the real ladder account

1. Create the ladder's Slippi account (owner). On the ladder machine, sign the Launcher in as it,
   set a Melee ISO in its Dolphin settings, and start Spectate Remote Control (port 49809).
2. Put the account's Spectator ID in `[ladder] spectator_id`. Players paste it into their
   broadcast.
3. Configure `[ladder.viewer]`. The server and the Launcher must share loopback: same machine, or
   an SSH tunnel.
4. The bot: turn on the Server Members intent, put the token in `bot_token_file`, and set
   `guild_id` (and `member_role` if only one role plays).
5. The webhook: put the URL in `webhook_url_file`.
6. Identity: the Zitadel actions for `idp-intent` and `token` point at `/hooks/zitadel/*`.
No Slippi credentials, tokens or server URLs are needed by the server.

## Decided (owner, Dec 4)

Rating per set; LRAS is a loss; one-sided: wait 5 minutes, then count; no-show cooldowns
double on repeats (15 min base, 30-day memory, 7-day cap); the ladder Launcher runs on the
owner's desktop for now. See [ladder.md](ladder.md#decided-ruleset-owner-dec-4).

## Open questions

- With one stream watched per game, a player could only be caught misreporting by a second
  copy. Is a watched stream enough as the record, or should a dispute button be added?
