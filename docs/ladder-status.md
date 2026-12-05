# Ladder status (branch `ladder`, 2026-12-04)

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
   broadcasts with a cross-check, the one-sided rule, ruleset checks, no-shows with a
   cooldown, abandoned sets, and an organiser resolve route.
5. **Ratings.** Glicko-2 per season, idle growth of the deviation, provisional until N sets,
   history, new-season route, `bracket::seed_by_rating`.
6. **Surfaces.** Leaderboard, queue, player and set pages with their JSON, and Discord webhook
   posts.

Tests: 584 pass, 0 fail, 12 ignored, in the whole workspace (the server builds in WSL; it is
Unix-only). New in this branch: 11 ladder server tests including the end-to-end test,
5 viewer integration tests, 4 viewer unit tests, 4 Glicko/seed tests and 2 replay tests.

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
| Broadcast reaches the ladder Launcher | tested (offline game, owner's account) | untested | untested |
| Game read from the Launcher's .slp | tested (offline game) | untested | untested |
| Online match id / game number in Game Start | fake | untested | untested |
| Connect code and uid in Game Start (ownership proof) | fake | untested | untested |
| Both streams matched and cross-checked | fake | untested | untested |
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

## Open questions

- Where the ladder Launcher runs (a desktop session is needed; it is not headless).
- The default one-sided rule: `wait` for 5 minutes, then count. Is that the rule we want
  (Jungle-style)?
- Rating per set (now) or per game.
- Whether no-show cooldowns should escalate on repeat no-shows.
- Whether quit-outs (LRAS) should count as losses (now yes) or as a replay.
