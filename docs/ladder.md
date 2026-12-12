# Ladder: members-only rated quick queue

The ladder site is `melee.rs` (placeholder until it is set up). Players can use plain Slippi
(Launcher and Dolphin): they queue on the website, broadcast through Slippi Launcher and connect
by Slippi Direct, and Slippi's behaviour is the spec. Results reach the site three ways: the
Launcher broadcasts; our own Rust build's direct report (it queues in-game and uploads each
finished game itself, signed; see [The game's own client](#the-games-own-client)); and, as a
fallback for a player on stock Slippi without a broadcast, their `.slp` files dropped on the set
page ([Website replay upload](#website-replay-upload)). No ladder rule depends on the client: all
three feed the same counting rules.

## How a player plays

1. Sign in on the site with Discord. The ladder is for members of its Discord server.
2. On `/ladder/queue`, link your Slippi connect code (`ABCD#123`).
3. Open Slippi Dolphin first. Then, in Slippi Launcher, go to the Spectate page, Broadcast,
   "Start Broadcast", and paste the ladder's Spectator ID shown on the queue page. **Paste the
   long Spectator ID, not a connect code.** A broadcast started before Dolphin is open fails.
4. Join the queue. Until your broadcast is seen the page shows a broadcast wait with the
   Spectator ID, and you are not paired (see "No broadcast, no pairing" below). When matched, the
   page shows the opponent's connect code: play them on Slippi Direct, best of 3 (configurable).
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
- **Our build is the ladder's viewer.** Our game's headless `melee slippi-viewer` receives the
  broadcasts on the server's own Linux machine: no Windows PC, no Slippi Launcher. The
  Launcher's Spectate Remote Control stays as a fallback (`source = "launcher"`) for the
  cross-client test kit.

## How games are followed

```
player's Dolphin --51441--> player's Slippi Launcher --broadcast--> Slippi
   --> melee slippi-viewer (our game, headless, same machine as the server, signed in as the
       ladder's Slippi account) --> out_dir/<broadcastId>/Game_*.slp (growing)
   --> loopback POST per event --> ladder::notify (in the server) --> relay + ladder::ingest
```

The server never talks to Slippi's servers and never signs in to Slippi; the viewer does
(`[ladder.viewer] source = "slippi-viewer"`, the default). The viewer is our game's
`melee slippi-viewer` (game repo, docs/rust-port/notes/net.md "Slippi broadcast viewer"). It
watches every broadcast sent to the ladder account's Spectator ID, writes each game to
`out_dir/<broadcastId>/Game_*.slp` while it is played, and POSTs one JSON notice per event to
`--notify http://<notify_listen>/ladder/internal/slp` (`crates/server/src/ladder/notify.rs`):

- `broadcast-start-event` / `broadcast-stop-event`: who is broadcasting now (the no-show and
  one-sided checks read it);
- `new-file-event {filePath}`: a game began; the server tails the growing file into the live
  relay ([Watching a ladder set live](#watching-a-ladder-set-live));
- `game-end-event {filePath}`: the file is complete; the server reads it and ingests it.

Every notice carries `broadcastId`, `name` and `broadcaster{name,uid}`, so a file maps to a
player without a list call. Because each broadcast has its own folder, both players' copies of
a game are written apart and both are ingested (each game is cross-checked, as with two
streams). `one_per_set`, `alternate`, `max_watching` and the clash guard below apply to the
Launcher only.

- **The notify listener is its own TCP listener** on `notify_listen` (a loopback address,
  `127.0.0.1:8791` by default), never the public `bind`, so the reverse proxy cannot reach it.
  It refuses (403) a peer that is not loopback and any request carrying proxy headers
  (`Forwarded`, `X-Forwarded-For`, `X-Real-IP`), wants `Content-Type: application/json` (415
  otherwise), and refuses (403) a `filePath` that is not an absolute `.slp` path inside
  `out_dir` (no `..`, its folder and the file itself resolving inside `out_dir`).
- **Restarts.** The viewer resumes its broadcasts on its own. While the server is down, notices
  are lost (the viewer logs the failed POST); on start the server ingests finished files in
  `out_dir/*/` from the last hour as copies from an unknown stream. A broadcast that started
  while the server was down is known again at its next game's `new-file-event`.

### Launcher mode (fallback: `source = "launcher"`)

```
player's Dolphin --51441--> player's Slippi Launcher --broadcast--> Slippi
   --> the ladder account's Slippi Launcher (on our machine, Spectate Remote Control on)
   --> loopback WebSocket --> ladder_viewer (in the server) --> .slp files --> ladder::ingest
```

A real Slippi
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
- **The new user's shape.** Zitadel v4 puts the new user in the intent twice: the deprecated
  flat `addHumanUser` and `createUser` (a `CreateUserRequest`: profile and email under `human`,
  metadata at the top level). The v4 login app reads `createUser` first, and with no given or
  family name in it shows its "complete your registration" form, which creates the user
  without our metadata. The `idp-intent` hook therefore fills both: username
  `discord-<id>`, given name the Discord display name, family name `(Discord)`, a verified
  placeholder email, and the `discord_id`, `discord_username`, `discord_avatar_url` metadata.
- **Repair from the IdP link.** With `identity.zitadel_pat_file` set, a token for a user with no
  `discord_id` metadata whose account has no Discord id yet starts a background lookup: the
  server lists the user's IdP links (`POST /v2/users/{id}/links/_search`), takes the external
  user id of the link to `discord_idp_id`, binds it, and writes the `discord_id` metadata back
  (`POST /v2/users/{id}/metadata`) so later tokens carry it. The token response never waits for
  it and its errors are only logged. The token file holds a Zitadel personal access token of a
  service user that may read users and write their metadata (the Org User Manager role on the
  players' organisation is enough); it is read at start-up and never logged. A configured file
  that cannot be read stops start-up. `identity.zitadel_api_url` overrides the API origin
  (default `issuer`; https, or http to a loopback address). Zitadel resolves its instance from
  the `Host` header, so when the API is reached by an internal address (the docker bridge,
  `http://172.17.0.1:8083`, because the public path is blocked on purpose), set
  `identity.zitadel_api_host` to the public name (`auth.example.org`): every repair request
  then sends that `Host` header, and `zitadel_api_url` may also be plain http to a private
  (RFC 1918) IPv4 address. Without `zitadel_api_host`, plain http stays loopback only; a
  public address always needs https. Redirects are never followed, so the token cannot leave
  the configured address.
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
  window_per_sec * seconds waited`, capped at `window_max`. When exactly two players can be
  paired (alive, not `away`, not waiting for their broadcast) and both have waited
  `solo_pair_secs` (default 10), they are paired whatever the gap.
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
- **Presence in a set.** Each side of an active ladder set has a last-seen time (`alive_a`,
  `alive_b`): their game client's poll or live push, their queue page's heartbeat, their
  broadcast, their upload; a game of the set on the relay (not ended, fed in the last 10 s)
  counts as both seen, so a long fight never reads as a player gone even though the client does
  not poll mid-fight; a game in counts too. Both sides not seen for `abandoned_set_secs`
  (default 600) voids the set (no rating change, no strike; the "Ladder set N void" post is
  queued). The left-set forfeit (rated, "forfeit: left the set") counts only the game client's
  own sightings (`client_a`, `client_b`: its polls and its signed uploads), on both sides: a
  page heartbeat or a broadcast never makes the opponent of a player who is mid-fight look
  present. A side on our client is gone, once a game is in and none is pending or held, when the
  other side's client was seen within `left_set_secs` (default 300, owner Dec 11) and either a
  game ended (arrived or uploaded) after its last poll and `left_set_secs` passed since, or no
  game ended since its last poll (it may be in one) and the longest game (`timer_secs` + 120 s,
  600 s) or `left_set_secs`, whichever is longer, passed since that poll. A side that joined from
  the website (stock Slippi: no client of ours) is never forfeited by this rule, and has no
  client sightings to hold its opponent to it either; the both-gone void and `idle_secs` end
  such a set. With no game yet the no-show rule decides, blaming by presence first. 0 turns
  either rule off. A killed client sends no "Forfeit set?" and no upload of the game it
  dropped, so before these rules such a set stayed active until `no_show_secs`/`idle_secs`.
- **Disputed sets do not block the queue.** A set under review (`disputed`) stays for an
  organiser, but its players may queue again, and the status a client resumes at sign-in
  (`GET /ladder/api/queue`, `me.queue`) never returns it as `matched`.
- **Ready check.** The game client keeps the queue searching while its player plays other online
  games, and does not poll the site during an online fight, so a pairing does not start at once.
  A new pairing is `pending` (no games, no broadcast, not on any page) with a deadline
  `ready_by = now + ready_secs` (default 180) until **both** players' clients have been seen
  again. Being seen is `POST /ladder/api/presence` (the web queue page posts it on every poll,
  so stock-Slippi players on that page are seen at once; a web session sends the CSRF header and
  Origin, a bearer does not). A web `GET` is never presence: a hostile page could navigate a
  signed-in player there and start their set. For the game client a bearer `GET /ladder/api/queue`
  or `GET /ladder/api/me` still counts as presence (deprecated; a hostile page cannot send a
  bearer) until the client moves to the POST. A player's presence marks their side seen; when both are, the set becomes `active`, `created_at` is reset to
  that moment and `no_show_secs` counts from there. Meanwhile the status is
  `{"state":"waiting","set_id":N,"opponent":"..","opponent_code":"..","until":<ready_by>,"seen":[me,opponent]}`.
  A client that is still in another game sends `?busy=1`: the answer is the same but the
  request is not presence (it neither marks the side seen nor clears `away`). At the deadline the
  pending set is deleted (no post, no cooldown, no strike) and both players go back in the queue
  with their original join times; the one who was not seen is `away` and is not paired until
  their client polls again (or they join again), the other is not. Leaving the queue during a
  pending pairing drops it the same way and re-queues the other player. A player in a pending
  pairing cannot join or change their linked code; uploads and broadcasts are not accepted for
  a pending set.
- **Queue liveness.** A queue entry lives only while its player is seen: the game client's poll
  (bearer `GET /ladder/api/queue`, `GET /ladder/api/me` or `POST /ladder/api/presence`) sets
  `ladder_queue.client_until` to now + `queue_client_alive_secs` (10 s; the client polls every
  3 s while queued), or + `queue_busy_alive_secs` (600 s) after a `busy=1` poll, since the client
  does not poll during an online fight; the web queue page's `POST /ladder/api/presence` (every
  3 s while open; a hidden tab may run it once a minute) sets `page_until` to now +
  `queue_page_alive_secs` (180 s). Joining counts as a sighting from whichever sent it. An entry
  with both in the past is never paired, is not in the leaderboard's `queued` count, and is
  dropped by the tick; the player's status is then `idle` (a stale entry joined again gets a new
  queue time). A busy poll keeps the entry alive but is still no presence for the ready check.
  A re-queue after a dropped pairing keeps the entry until the next sighting (180 s, or 600 s for
  the `away` side, which is neither paired nor counted meanwhile).
- **No broadcast, no pairing** (`require_broadcast_to_pair`, default on). A join from the web
  queue page marks the entry `web` (`ladder_queue.web`; stock Slippi, which plays through a
  Launcher broadcast), unless the player's game client is alive in the queue. A `web` entry is
  paired only while its linked code is broadcasting (`ladder::Runtime::is_broadcasting`: the viewer's
  `broadcast-start-event` / `broadcast-stop-event` notices, or the Launcher's list). A change in
  the broadcast list wakes the queue tick at once, so a start notice makes the player pairable
  within the same moment. Until then the entry waits: it stays in the queue (and in the `queued`
  count), and the queue status' `queued` carries `broadcast_wait {until}`. A broadcast that stops
  while the player is queued and unpaired puts the entry back to waiting, and the wait starts
  again. An entry that waits `broadcast_wait_secs` (600 s) is dropped: no cooldown, no post; the
  player may join again at once. Any sighting of our game client (bearer poll, busy or not)
  clears `web`: that client reports games directly and never waits. A dropped pairing re-queues
  each side as it was (`ladder_sets.web_a` / `web_b`). Mid-set nothing changes: the no-show
  rule above still decides. The web queue page shows the wait (heading, one line, the Spectator
  ID). Off, every entry pairs as before.
- **Client field.** Each game records what the file shows about its client. Broadcast copies
  are written by the watching Launcher, which writes the metadata, so this is usually
  `slippi-stream (gecko <hash>)`. Our engine's own exports carry a marker (`gd-rust`). Hero's
  0xE0 build message goes only to netplay peers and is not in the broadcast feed, so nothing
  known in the .slp identifies Melee Unlocked yet.

## The game's own client

Our Rust client signs in from the game (game repo, docs/rust-port/notes/ladder-client.md): authorization code +
PKCE with a loopback redirect, against Zitadel as a **native app** (no secret, `offline_access` for a refresh
token). It calls `/ladder/api/me`, `/ladder/api/link`, `/ladder/api/queue` and `POST /ladder/api/presence` with
`Authorization: Bearer <JWT>`. Presence (the ready check) is the `POST /ladder/api/presence` (`?busy=1` while
in another game); its answer is the queue status. The older bearer `GET` presence still works but is deprecated.

- `identity.native_client_id` names that app. A bearer token is accepted on those routes only
  (`identity::LadderUser`): signature against the issuer's JWKS, `iss`, `aud` containing the native client id,
  `exp`, `sub`. The same `sub` as the web sign-in, so the same account. No proxy header and no CSRF header are
  needed (no cookie is involved); groups are never taken from it (never an organiser). A bad bearer token is 401
  and never falls back to the session headers. Unset: bearer tokens are refused.
- nginx strips `Authorization` at server level; it must pass it through for `/ladder/api/` (see the game's
  report for the exact change).
- A matched queue status carries `ruleset {best_of, stocks, timer_secs, legal_stages}`: the game sets up Slippi
  Direct with the opponent's code by itself and limits the stage pick to these stages. A ladder set's matched status
  also carries the stage rule (`stage_rule`, `stage_rev`, `stage_game`, `chosen_stage`, `picker`, `pick_deadline`,
  `excluded_stages`, `last_auto`; see
  [The ladder's stage rule](#the-ladders-stage-rule-ladderprocedurers-random_then_loser_picks)).
- `examples/ladder_game_demo.rs`: this API plus a fake identity provider on 127.0.0.1, for the game's local
  end-to-end run.

### Direct report (`ladder/upload.rs`)

The game uploads each finished ladder game itself, signed by a key made for that install.

- Keys: `POST /ladder/api/keys {"public_key": <64 hex>, "label"}` (bearer) registers an install's Ed25519 public
  key (`{"id"}`; the same key again: the same id; `key_taken`, `too_many_keys` over `max_client_keys`, `bad_key`).
  `GET /ladder/api/keys` lists the account's keys, `DELETE /ladder/api/keys/{id}` revokes one (the game's Sign out).
- `POST /ladder/api/games`: the `.slp` as the body; headers `X-Ladder-Key`, `-Set`, `-Game`, `-Time`, `-Nonce`
  (16 to 64 letters and digits), `-Opponent-Uid`, `-Opponent-Code` (as Slippi's matchmaking showed them), `-End`
  (`game`, `left`: the opponent disconnected, `desync`) and `-Signature` (hex) over `upload::message`: `melee-rs
  ladder upload v1`, sha256 of the body, set, game number, time, nonce, opponent uid, opponent code, end, one per
  line. Refusals carry `code`: 401 `unsigned`, `unknown_key`, `revoked_key`, `bad_signature`, `stale_time` (over
  `upload_skew_secs`); 409 `nonce_reused` (a refused request spends its nonce too), `not_in_set`; 413 `too_large`
  (`upload_max_bytes`); 400 `bad_end`, `bad_game_no`; 422 `bad_replay`, `wrong_game`, `opponent_mismatch`; 403
  `uid_mismatch` (a replay uid is not that code's proven uid). Answer: `{set_id, game_id, state, held}`.
- Counting: a game counts at once with a copy from each side (two agreeing uploads, an upload and the opponent's
  broadcast, two broadcasts). Two uploads must agree on the end, winner, stage, stocks and, when both have one, the
  per-frame trace; else the game and set are disputed (the organisers' path). A lone upload counts when the opponent
  confirms it (`POST /ladder/api/sets/{set}/games/{game}/confirm`, set page `Confirm`), or after `lone_upload_secs`
  (24 h) with no `dispute` (set page `Dispute`: disputed for the organisers).
- Uid proof: an upload from a code with no proven uid is held (`held`: kept, never counted, never timed out) until a
  copy from the other side vouches for it: the opponent's signed upload (another account and key) naming that uid
  as its opponent, or the opponent's broadcast of the game. A set that ends counted proves the vouched uids; a
  proven uid releases held games of sets still on.
- Disconnects follow Slippi: `left` is the leaver's loss; `desync` is excluded (replay it); both sides saying the
  other left is excluded; two `left` losses by one player forfeit the set (`forfeit: two disconnects`).
- The between-games wait (owner Dec 6): when the set's latest game (counted or still pending) is a `left` loss and
  the set goes on, the set waits `ingest::REJOIN_SECS` (2:00) for the player who dropped to come back for the next
  game (`ladder_sets.rejoin_by` / `rejoin_side` / `rejoin_game`, armed once per dropped game). Both queue answers
  carry `rejoin: {until, side: "me"|"opponent"}` while it is on. It ends when a client posts
  `/ladder/api/sets/{id}/back` (the two are linked again) or a later game comes in; past the deadline the set is
  forfeited by the side that dropped (`forfeit: did not come back`; a bracket set advances the bracket).
- A player may leave a set in play: `POST /ladder/api/sets/{id}/forfeit` (the game's "Forfeit set?") gives the set
  to the opponent (`forfeit: left the set`).
- Website replay upload: see [below](#website-replay-upload); a web copy is an upload with `key_id` 0 and `web` 1.
- Verifier: disagreements, disputes and `verify_sample_pct` of other uploads are re-simulated by `AppState::resim`
  (the `[verifier]` setting); the answer is kept in `ladder_games.verify`, and a divergence, early end or crash
  disputes the game. With `verifier.mode = "off"` the answer is `skipped`.

### Website replay upload

A set player not on our client (stock Slippi, no Launcher broadcast) drops their `.slp` files on the set page
after playing: `POST /ladder/api/sets/{id}/replays` with one file's bytes as the body (web session: CSRF header
and Origin; the page sends one request per file). The drop zone shows only to the set's two signed-in players
while the set is active (`upload: true` in `GET /ladder/api/sets/{id}`). There is no no-JS form: every site write
needs the `x-ab-csrf` header, which a plain form cannot send.

It runs the signed upload's own checks (`upload::record`): the set must be the caller's active set (409
`not_in_set`), `upload_max_bytes` (413 `too_large`), a readable finished replay with Slippi uids (422
`bad_replay`), this set's two codes (422 `wrong_game`), each uid against that code's proven uid (403
`uid_mismatch`), `too_many_games`, one copy per side and game (the same file again answers the stored game;
another file for that game is 409 `game_key_conflict`). Answer as `POST /ladder/api/games`.

Trust. A client upload's signature proves that the copy came from an install key registered to that account, that
the request is fresh (time, nonce), and what the uploader's client saw in Slippi's matchmaking as the opponent (uid
and code). It does not prove the file is genuine; that comes from the other side agreeing, or the verifier. A web
copy is authenticated by the same account sign-in but has no key and no matchmaking claim: its "opponent uid" is
only what the file says. So a web copy is recorded and counted exactly like an upload (a side's copy: both sides
agreeing counts at once, a lone copy waits for the opponent's confirm or `lone_upload_secs`, a disagreement is
disputed), with one thing taken away: it **never vouches for the opponent's uid** (`upload::vouched` and
`prove_vouched` take only signed copies, `key_id <> 0`). The uploader's own copy is held unless their uid is
proven, or vouched for by the opponent's signed upload or broadcast. Two web copies from players with unproven
uids stay held: neither proves the other. Only finished games are taken (no `left`/`desync`: a stock client does
not say who left).

## How the ruleset is enforced

Two rulesets exist. The **ladder's** is `[ladder]` in the config file (`best_of`, `stocks`,
`timer_secs`, `legal_stages`, `lras_is_loss`). The **site ruleset** on the admin page (Ruleset
tab, stored in the `settings` table) applies to bracket events only; editing it does not change
the ladder.

- **In the game, stock Slippi:** nothing from the ladder. Slippi Direct always plays 4 stocks
  and 8 minutes. The client knows nothing of the ladder, so the players choose the stage
  themselves and the site judges the result.
- **In the game, our client** (game repo, `rust/melee/src/ladder_client.rs` and
  `melee_modes/src/tu/slippi_css.rs`):
  - When matched, it reads the set's `ruleset {best_of, stocks, timer_secs, legal_stages}`
    from the queue status.
  - It sets up Slippi Direct with the opponent's code and calls `set_ladder_stages`. The online
    stage select then offers only the stages in both the ladder's list and Slippi's online six;
    a pick outside them is refused.
  - **Stocks and timer are not applied.** The client cannot change them: Direct's match setup
    is Slippi's fixed 4 stocks / 8:00, and the opponent may be on stock Slippi. If the site
    asks for anything else, the client does not auto-connect and shows `Ruleset`
    (`Ruleset::direct_can_play`).
  - The client counts no wins and limits no characters. `best_of` is kept by the site.
- **On the site, after each game** (`ladder/ingest.rs` `rule_check`, for broadcast copies and
  for the client's signed uploads alike):
  - Checked:
    - 1v1, no teams.
    - A legal stage.
    - The configured stocks and timer.
    - A finished game: no Game End means a disconnect, so replay it.
    - A winner: a tie is replayed.
  - A No Contest is excluded, except a quit-out (LRAS) with `lras_is_loss`, which is the
    quitter's loss.
  - Not checked: Gecko codes, UCF, characters.
- **A failing game** is stored as `excluded` with its reason on the set page. It does not count,
  and the players replay it. It never disputes the set; disagreeing copies do.
- **Bracket events** (`judge.rs` `legality`) check the event's own ruleset, a copy of the site
  ruleset taken when the event was made, with its best-of:
  - two human players on ports 1 and 2 (any two ports when identified by connect code);
  - no teams;
  - a legal stage;
  - stocks and timer;
  - no banned characters;
  - a Gecko code list on the allow-list.

  Our bracket client starts each game with the event's `--stocks` and `--time-secs`, so the
  rules are set at game setup there. An illegal game gets the verdict `Illegal(<rule>)`: it does
  not count, and the set goes to the organiser review queue (Award, Replay or DQ).
- **What it would take** for the ladder to set stocks and timer in the game: our client would
  have to send them in the netplay handshake and apply them to the match's rules on both sides.
  That works only when both players run our client (stock Slippi peers always play 4 / 8:00, and
  setting the rules on one side only desyncs). Until then, keep `stocks = 4` and
  `timer_secs = 480`.

## The ladder's stage rule (`ladder/procedure.rs`, `random_then_loser_picks`)

Owner's rule for ladder sets (no event): game 1 is on a random legal stage; every later game the loser of the
previous game picks the stage from the ladder's `legal_stages`, except the stage of their own most recent win in
the set (Dave's stupid rule in Slippi ranked's last-win form; a picker with no win yet has nothing excluded). No
strikes, no bans, no winner ban, no character declarations. Bracket sets keep their event's procedure.

- It runs on the bracket procedure engine (same move log, revision, long-poll, timers, HMAC draws, pause and
  return-window bookkeeping) with a fixed definition (`procedure::ladder_def`): `game1: [random_stage over all]`,
  `later: [pick by prev_loser over all, clause last_won]`, `first_mover: slot0` (no coin), pick timer
  `[ladder] pick_secs` (default 30). The definition is stored on the set (`ladder_sets.proc_def`) when the set
  becomes active, so a ruleset change mid-set does not move it.
- It needs `[ladder] procedure_secret`. Without it ladder sets carry none of the fields below and play as before
  (the client's own random stage every game). The rule is given to a set as it becomes active (the ready
  check stores `proc_def`); a set already active when the rule came in (the site updated, or the secret first
  configured) keeps `proc_def` NULL and finishes as before, even with game 1 under way.
- **Game 1:** when the set becomes active (the queue tick's `start_new`, about a second after the ready check)
  the site draws game 1's stage uniformly from `legal_stages` (HMAC of the secret, recorded as a `random_stage`
  move) and that is `chosen_stage`. A set whose game is already live on the relay is not started until it is
  not. Until it starts, the set's procedure answers 404 (the set page asks again a few times).
- **Pending:** between the ready check and the start (a tick away, or longer while the set's game is live on the
  relay) the set is under the rule but its procedure has not started. The queue status still carries the rule then,
  so a client never reads a rule-era set as one without it: `stage_rule` set, `stage_game` 1, `chosen_stage`,
  `picker`, `pick_deadline` and `last_auto` null, `excluded_stages` empty. A client about to build a game waits for
  `chosen_stage` (the start bumps `stage_rev`); a game already under way (the reason a set is held back while live)
  is not stopped or blocked for it. A set with a game recorded before its procedure started never starts: it
  finishes as before, and its status then carries none of the fields. Without `procedure_secret` nothing is pending.
- **Later games:** once a game counts and the set is not over, the next game begins and its loser gets the
  `pick` step, timed from that moment. A pick of the excluded stage is refused with 409 `dsr`; a stage outside the
  list with 409 `not_in_pool`; the winner's pick with 409 `not_your_turn`; a pick sent with an older `rev` (another
  move, the site's random pick or a new game came first) with 409 `stale`. Every refusal carries the fresh state;
  the client picks again from it. Past `pick_deadline` the site picks at random among the stages still open (never
  the excluded one), a timeout move: `last_auto` is then `{"kind": "pick", "who": <the picker>}`, in the status and
  in the procedure state alike.
- **Who sets the stage up:** whichever client builds the game uses `chosen_stage`. Our client reads it from the
  queue status (or the procedure state) and limits its stage select to it; it picks in the game when `picker` is
  `me` by `POST /ladder/api/sets/{id}/procedure/moves` `{rev, game_no, kind: "pick", value: <stage>}` (rev and
  game_no from `GET /ladder/api/sets/{id}/procedure`; `stage_rev` and `stage_game` in the status are the same
  numbers). Players on stock Slippi / Melee Unlocked have no pick screen in Slippi Direct: they pick on the set
  page (`/ladder/sets/{id}`), whose stage panel shows the pick to the loser; the queue page's set button reads
  `Pick stage` while the pick is theirs.
- **A game on another stage** than `chosen_stage` (or played before the loser picked) is handled as on a bracket
  set: it is excluded with the reason `wrong_stage: played X, chosen Y`, and the set page offers both players
  `Keep this game` (`POST /ladder/api/sets/{id}/games/{n}/keep`); once both keep it, it counts. Without a keep the
  game is replayed on the chosen stage. A second wrong-stage game is excluded the same way (a ladder set has no
  organiser review to send it to).
- Organiser overrides (`POST /ladder/api/admin/sets/{id}/procedure`, `set_stage`, `undo`, `extend`, `pause`,
  `resume`, `restart_game`) work on ladder sets too.

The queue status' `matched` for a ladder set with the rule carries these fields beside `ruleset` (from the
polling player's side; absent for a bracket set and without the rule):

| field | type | meaning |
|---|---|---|
| `stage_rule` | string | `"random_then_loser_picks"` |
| `stage_rev` | integer | the set's procedure revision (`/procedure?rev=` long-poll) |
| `stage_game` | integer | the game the stage is for (1-based) |
| `chosen_stage` | integer or null | the stage this game is played on (external stage id); null while the loser picks |
| `picker` | `"me"`, `"opponent"` or null | who picks now; null for game 1 and once the stage is chosen |
| `pick_deadline` | integer or null | unix seconds when the site picks at random; null without a pick |
| `excluded_stages` | array of integers | stages the picker may not pick (the picker's last win in the set); empty without a pick. Sent to both players alike: it is the picker's exclusion, also when `picker` is `opponent` |
| `last_auto` | object or null | `{"kind": "pick", "who": "me" \| "opponent"}` when `chosen_stage` is the site's random pick for a pick that timed out (`who`: whose pick it was), as the procedure state's `last_auto`; null when the picker picked it, for game 1's random stage, while picking and while pending. It stays until another move in this game (an organiser's: undo, `set_stage`, `restart_game`, `extend`) or the next game begins |

Pending (the rule given, the procedure not started yet):

```json
{"state": "matched", "set_id": 43, "...": "...", "stage_rule": "random_then_loser_picks", "stage_rev": 0,
 "stage_game": 1, "chosen_stage": null, "picker": null, "pick_deadline": null, "excluded_stages": [],
 "last_auto": null}
```

Game 3 after the picker's timer ran out (the picker's status; the opponent's reads `"who": "opponent"`):

```json
{"state": "matched", "set_id": 43, "...": "...", "stage_rule": "random_then_loser_picks", "stage_rev": 4,
 "stage_game": 3, "chosen_stage": 3, "picker": null, "pick_deadline": null, "excluded_stages": [],
 "last_auto": {"kind": "pick", "who": "me"}}
```

`GET /ladder/api/sets/{id}/procedure` (the `ProcedureState` of [set-procedure.md](set-procedure.md)) answers for
ladder sets too, with `stage_rule` (null for a bracket set), `excluded_stages`, and the excluded stage's card in
`stages` as `won_here`. Its `procedure` is `{preset: "random_then_loser_picks", version: 1}`; `characters` stay
null (players choose fighters in the game). The game's `X-Procedure-Steps` should include `pick`.

## Bracket sets in the game (`ladder/bracket.rs`)

Players play their bracket sets from the game's LADDER tab the way they play ladder sets.
Sign-up and check-in stay on the website.

- A bracket set in play (`sets.state` `ready` or `review`, event `running`) between two entrants whose players belong
  to accounts with linked connect codes gets a `ladder_sets` row standing for it: `event_id` and `bracket_set` name
  it, `season_id` is 0 (never rated, never on a board, not in a player's ladder history), side a is the bracket's
  slot 0. The queue tick (`bracket::sync`, once a second) makes these rows and keeps their state in line with the
  bracket: `disputed` while the set is in review, `active` again after Replay, `void` once the set is decided
  otherwise (Award, DQ) or the event stops running.
- The queue status (`GET /ladder/api/queue`, `me.queue`) shows a bracket set before any ladder set, as `matched`
  with `event {id, name, set, direct}` and the event's `ruleset` (its best of, stocks, timer, legal stages). The game
  connects over Slippi Direct with the opponent's code as for a ladder pairing. `direct` is false when the event's
  ruleset is not 4 stocks / 8:00: the game then shows `Ruleset` and does not connect, and the event page shows
  `Slippi Direct: No`.
- While a player has a bracket set in play, joining the ladder queue is refused (`in_set` with `set_id`, or
  `in_bracket` with `event_id` and `bracket_set` when a code is still missing), and the tick drops them from the
  queue.
- Games: the same signed uploads (`POST /ladder/api/games` with the row's id), broadcasts, both players' copies, the
  lone-upload wait and confirm/dispute, held uploads, the verifier and the disconnect rules as on the ladder.
  The rules are the event's: `judge::legality` (any two ports), Gecko codes not checked (stock Slippi's netplay
  codes are fixed), then the finish checks (a Game End, a winner). An illegal game is excluded and the set goes to
  the bracket's review queue (reason `Illegal`); a game cut short or tied is replayed.
- Each counted game sets the bracket set's score (`sets.wins0/wins1`, which also counts as activity for the
  stalled-set check); the deciding game (or a forfeit by two disconnects) awards the set as played and advances the
  bracket. No rating, ladder post or recap.
- Disputes (copies that disagree, an opponent's dispute, a verifier divergence) and illegal games open a review
  queue item (reasons `Disputed`, `Illegal`; detail names the ladder set row) on the organiser page's Disputes tab,
  Review panel, not the ladder Disputes list; `POST /ladder/api/admin/sets/{id}/resolve` refuses these rows
  (`bracket_set`). No ladder no-show or abandoned-set voiding applies to them.
- With `[ladder] procedure_secret` set (at least 32 characters), each bracket set runs its event's set procedure
  (`ladder/procedure.rs`, [set-procedure.md](set-procedure.md)): game 1's coin is tossed when the row is made, the
  queue status' `matched` carries `procedure {preset, version}`, and both players (the game, or the set page) read
  and move through `/ladder/api/sets/{id}/procedure`. Without the secret, bracket sets play as before.
- A ladder match never uses an event's ruleset, and a bracket set never the ladder's. Do not mix the older bracket
  client's room-code flow and the game's uploads within one set: the game's counted games set the score.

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
| GET | `/ladder/api/leaderboard` | public | season (`season` its name, `season_id`, `season_no`), players, finished sets, players queued, the top 200 rated players plus the signed-in viewer's row (each with rank, last 10, rating trend, last change), latest sets |
| GET | `/ladder/api/players/{account}` | public | rating, rank, last change, the season's rating line, history, recent sets (each with change and win% line; the recap `share_id` only for the player themselves, signed in) |
| GET | `/ladder/api/sets/{id}` | public | set (each player's rating before/after; the signed-in viewer's own recap `share_id`, never the opponent's) and every game with state, reason, client, replay hash |
| GET | `/ladder/api/sets/{id}/frames/{game_no}` | public | a counted game's frames as the engine's binary blob (no names or codes), for a finished set only; when a player of the set turned public recaps off, only the set's players get it (`no-store`), anyone else 404; `ETag` is the replay's sha, `If-None-Match` gets 304; the parse is kept as `<sha>.frames` next to the replay |
| GET | `/ladder/api/models` | public | the id of each servable site model (`danger`, `punish`, `habits`), `null` when not loaded or not approved |
| GET | `/ladder/api/me` | anyone | membership, code, proven, Spectator ID, queue status, `admin` (organiser: the account menu shows Admin); signed out `{"account_id": null}` |
| POST | `/ladder/api/link` `{"code"}` | signed-in member | 204; refusals carry `code`: 400 `bad_code`; 403 `not_member`; 409 `code_in_use` or `in_set` (+`set_id`) |
| GET/POST/DELETE | `/ladder/api/queue` | signed in | status / join (204; refusals carry `code`: 403 `not_member`, 409 `no_code`, `in_set` (+`set_id`), `cooldown` (+`until`)) / leave |
| POST | `/ladder/api/sets/{id}/forfeit` | the set's two players | 200 `{"set": {"id", "state", "wins": [me, opponent]}}`; the caller forfeits the set in play; 404 not theirs, 409 `not_active` |
| POST | `/ladder/api/sets/{id}/back` | the set's two players | 204; the between-games wait ends; 404 not theirs, 409 `not_active` |
| GET | `/ladder/api/sets/{id}/procedure?rev=N&wait=25` | the set's two players (bearer, or the web session) | a bracket set's or a ladder set's (stage rule) `ProcedureState` ([set-procedure.md](set-procedure.md)): at once when its `rev` is not `N`, else after the next change or `wait` seconds (at most 25); counts as the player's presence and records `X-Procedure-Steps`; 403 `not_your_set`, 404 `no_procedure` |
| POST | `/ladder/api/sets/{id}/procedure/moves` `{rev, game_no, kind, value}` | the set's two players (web: CSRF header and Origin) | 200 the new state; 409 `{code, state}` with code `stale`, `not_your_turn`, `not_in_pool`, `stage_clause` (`dsr` on a ladder set), `done` or `wrong_kind` and the fresh state; 400 `bad_kind` |
| POST | `/ladder/api/sets/{id}/procedure/offers` `{stage}` or `{waive: "clause"}` | the set's two players | a gentleman's offer (one open per player); 200 the new state; 409 as a move; 400 `bad_offer` |
| POST | `/ladder/api/sets/{id}/procedure/offers/{n}/accept`, `/decline` | the set's two players | the answer to the opponent's offer `n`; 200 the new state; 409 `stale` (no such offer), `not_your_turn` (one's own) |
| POST | `/ladder/api/sets/{id}/games/{n}/keep` | the set's two players | keeps procedure game `n`'s wrong-stage game; it counts once both have; 204; 404 `no_keep` |
| POST | `/ladder/api/admin/sets/{id}/procedure` `{action, ...}` | organisers (also `/admin/api/ladder/sets/{id}/procedure`) | `undo`, `set_stage {stage}`, `set_first {side}`, `restart_game`, `pause`, `resume`, `extend {secs}`; audited; 204; 400 `bad_action`, 404 `no_procedure`, 409 with the engine's code |
| GET | `/admin/api/ladder/procedures` | organisers | the live bracket sets with a procedure, for the Review panel |
| POST | `/ladder/api/presence` (`?busy=1`) | signed in (web: CSRF header and Origin) | the ready check's presence and the queue entry's heartbeat; answers the queue status |
| POST | `/ladder/api/sets/{id}/replays` | the set's two players (web session) | a `.slp` as the body ([Website replay upload](#website-replay-upload)); as `POST /ladder/api/games` |
| GET | `/r/{share_id}`, `/r/{share_id}/{panel}.png`, `/ladder/api/recaps/{share_id}` | anyone with the link | a recap (see [Recaps](#recaps)) |
| POST | `/ladder/api/recap/{share_id}/report` `{"game_id"}` | the set's two players | 204 |
| GET | `/overlay/{key}/scorebug`, `/overlay/{key}/swing`, `/overlay/{key}/recap`, `/ladder/api/overlay/{key}`, `/ladder/api/overlay/{key}/recap` | anyone with the key | stream overlays (see [Stream overlays](#stream-overlays)) |
| GET | `/ladder/api/overlay-key` | signed in | `{"key"}`: the caller's own overlay key (made on first use) |
| POST | `/ladder/api/overlay-key/rotate` | signed in | `{"key"}`: a new key; the old one is 404 at once |
| GET | `/overlay/channel/{key}/evalbar`, `/overlay/channel/{key}/scorebug`, `/overlay/channel/{key}/swing`, `/overlay/channel/{key}/recap`, `/overlay/channel/{key}/onair.json`, `/overlay/channel/{key}/director.json`, `/overlay/channel/{key}/recap.json`, `/overlay/channel/{key}/highlights`, `/overlay/channel/{key}/highlights.json`, `/overlay/channel/{key}/media/{share_id}.mp4` | anyone with the channel key | channel overlays (see [Channel overlays](#channel-overlays)) |
| POST | `/overlay/channel/{key}/onair` | anyone with the channel key | pin the on-air set, or back to automatic |
| GET | `/ladder/api/admin/reports` | organiser | the open game reports |
| POST | `/ladder/api/admin/sets/{id}/resolve` `{"outcome": "a"\|"b"\|"void"}` | organiser | 204 |
| POST | `/ladder/api/admin/seasons` `{"name"}` | organiser | `{"id"}` |
| GET | `/cards/view/{kind}/{account}/{season}[/{card_ref}]` | public | the card page (see [Card pages and clips](#card-pages-and-clips)) |
| GET | `/cards/api/view/{kind}/{account}/{season}[/{card_ref}]` | public | one card's facts as JSON; `owned` only for a signed-in holder |
| GET | `/cards/clip/{moment}.mp4` | public, recap rule | a moment's clip, with single byte ranges |
| POST/GET/PUT | `/v1/clips/...` | clip worker key | the clip worker API |
| POST/DELETE/GET | `/v1/admin/clips/...` | organiser key | worker keys, backfill, workers |
| POST | `/hooks/zitadel/idp-intent`, `/hooks/zitadel/token` | Zitadel (signed) | spec section 4 |

Every ladder route is 404 when `[ladder]` is not configured.

### Refusal codes

A refused link or queue request answers with the status above and a JSON body
`{"error": "<message>", "code": "<code>"}`. The pages show a label for each code and never the
message:

| `code` | Status | From | Page label |
|---|---|---|---|
| `bad_code` | 400 | link | Code invalid |
| `not_member` | 403 | link, join | Members only |
| `code_in_use` | 409 | link | Code taken |
| `in_set` (+`set_id`) | 409 | link, join | In set #N |
| `no_code` | 409 | join | No code |
| `cooldown` (+`until`, unix seconds) | 409 | join | Locked · until HH:MM |

Any other failure shows as `Error <status>`, and a request that never reached the server as
`Error –`.

## Watching a ladder set live

The relay (docs/design/live-relay.md) carries ladder sets too, display only. When the viewer (or the
Launcher) starts writing a broadcast's game (`new-file-event`), the server tails that growing `.slp` and feeds
its event bytes into the relay under event id `0` and the ladder set's id (`crates/server/src/ladder/relay.rs`):
`start_game`, one `game_event` per frame (whole events), `end_game` at the Game End event. Viewers
connect to `GET /v1/live/0/{set}` exactly as for a bracket set. `GET /v1/live` lists bracket sets only;
`GET /v1/live?event=0` lists the ladder's. A set's stream is forgotten once the set is no longer active.

`GET /ladder/api/spectate/{code}` (`TAG-123` or `TAG#123`) is the lookup the game's `spectate?code=`
link asks: `{event_id: 0, set_id, watch_url}` while the player is in an active set the relay has a game
of, else 404. `watch_url` is `[ladder] site` with `https` -> `wss` (`http` -> `ws`) and
`/v1/live/0/{set}`. Nothing here is read by ingest or ratings.

### Our game client pushes its own game (`ladder/live_push.rs`)

Our game does not broadcast through Slippi, so the viewer never sees its games. Instead, during a
ladder game the client streams the game's `.slp` event bytes itself:

    GET /ladder/api/sets/{set}/games/{n}/live    (WebSocket, Authorization: Bearer <game sign-in token>)

The messages are the live relay's ingest messages (docs/design/live-relay.md section 3:
`connect_request` / `connect_reply`, `start_game`, `game_event` with base64 `payload`, `end_game`,
`keepalive`; cursors per game from 0) and go into the same stream as the viewer's (event `0`, the
set's id), so viewers cannot tell the source. The shared fixture
`crates/server/tests/fixtures/ladder_live_push.jsonl` (also in the game repo,
`rust/melee/tests/fixtures/`) is the contract: an input of raw event bytes and the exact messages a
client sends for it; both sides are tested against it.

- **Auth and checks, before the upgrade:** a Bearer token is required (401 `bearer_required`; a
  browser session cookie is not enough); the account plays the set (404 `no such set` otherwise,
  the same answer for an unknown set); a ladder set (409 `bracket_set` for a bracket set's row),
  in play (409 `not_active`); `1 <= n <= 2 * best_of + 4` (400 `bad_game`); at most 30 connection
  attempts per set per minute (429).
- **First source wins.** One feeder per set at a time: while the viewer follows a broadcast of the
  set or the other player's client pushes, a push is refused (409 `fed_elsewhere`), and the
  viewer does not follow a broadcast's game while a push holds the set. A game number another
  source already fed is refused to everyone else (409 `fed_elsewhere`), and a game another source
  is still feeding (not ended, a message within 10 s) blocks other sources' next game. The same
  account's newer connection replaces its older one.
- **Resume:** on every connection the client sends `connect_request`; the server answers
  `connect_reply` with the next cursor it needs, and the client sends from there (it keeps the
  whole game). Messages below the server's cursor are ignored, so a resend is harmless.
- **Caps:** 64 KiB per message (larger ends the connection), 64 MiB of event bytes and 400 000
  messages per game, 2000 messages a second per connection (more are read later, not refused),
  30 s idle; a set leaving play ends the connection.
- **Who pushes:** the game client pushes only for a ladder set (never a bracket set, Slippi ranked,
  unranked or direct, or a replay), and only the player whose connect code sorts first (byte
  order, normalised `TAG#123`) does, so two of our clients never both push; the server's first-source
  rule is the backstop.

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
abandoned_set_secs = 600                 # both players of an active set unseen this long: void (0 = off)
solo_pair_secs = 10                      # exactly two eligible waiters, both waiting this long: paired whatever the gap (0 = off)
left_set_secs = 300                      # one client player's client unseen this long (after a game end; else max(this, timer + 120 s)) while the other's polls: rated forfeit (0 = off)
ready_secs = 180                         # a new pairing waits this long for both clients (ready check)
pick_secs = 30                           # a ladder set's loser has this long to pick the next stage (needs procedure_secret)
queue_client_alive_secs = 10             # a queue entry lives this long after the client's last poll (it polls every 3 s)
queue_busy_alive_secs = 600              # ... after a busy=1 poll (no polls during an online fight, up to 8 min)
queue_page_alive_secs = 180              # ... after the web queue page's heartbeat (hidden tabs tick about once a minute)
require_broadcast_to_pair = true         # a web (stock Slippi) entry pairs only while broadcasting
broadcast_wait_secs = 600                # ... and is dropped after waiting this long (no penalty)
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
clip_max_bytes = 50331648                # largest clip a worker may upload: 1 MiB to 64 MiB (default 48 MiB; a 1080p highlight is about 35 MB)

[ladder.viewer]
source = "slippi-viewer"                 # default; "launcher" = Spectate Remote Control
out_dir = "/var/lib/ladder/spectate"     # the viewer's --out-dir (required)
notify_listen = "127.0.0.1:8791"         # loopback only; the viewer's --notify host:port
# Launcher mode only (source = "launcher"):
# url = "ws://127.0.0.1:49809"           # loopback only
# spectate_dir = "C:/Users/<ladder>/Documents/Slippi/Spectate"   # default: learned
# max_watching = 16
# one_per_set = true                     # never both players' broadcasts of a game
# alternate = true                       # switch sides between games
# list_interval_ms = 3000

[ladder.discord]
guild_id = "<server id>"
bot_token_file = "/etc/autobracket/discord-bot-token"
# member_role = "<role id>"
sync_secs = 600
```

Win% on recaps is computed from a weights file, which is not in the repository (see
[Recaps](#recaps)):

```toml
[recaps]
model_path = "/etc/autobracket/evalbar-noskill.bin"   # absent: recaps are built without win%
every_frames = 10                                      # frames between win% samples
image_cache_dir = "/var/lib/autobracket/recap-img"     # absent: recap-img beside the database
```

Site models (the danger, punish and habits files) are read once at start-up from `[models] dir`.
Only the ids listed in `approved` are served (`GET /models/{file}?v={id}`) or used by the worker.
`serve_unapproved_locally` lifts that for local development; it is refused unless `bind` is
loopback and `trusted_proxies` is empty:

```toml
[models]
dir = "/var/lib/autobracket/models"   # danger.bin, punish.bin, habits_pop.json
approved = ["<12-hex model id>"]       # absent: no site models
```

A recap's share images (`/r/{share_id}/{panel}.png`, 1080×1350; `?size=unfurl` gives the
1200×630 link preview) are rendered on first request and cached in `image_cache_dir` as
`{share_id}-{version}-{panel}-{size}.png`. A rebuilt recap has a new version, so it gets new
files, and the old version's files are deleted when the first new one is written. The cache
can be emptied at any time.

## Recaps

A recap is one player's look back at one rated set. When a set is rated, the server builds two
recaps, one for each player. Each recap is a list of cards stored in the `recaps` table: Result,
Turning point, one Swing per side, one card per Game, Summary and Facts. The cards are
viewer-first: pairs are `[viewer, opponent]`, and `winner_side` 0 means the viewer won.
`recap::panels` groups the cards into five panels: Result, Turning, Swings, Games and Summary.
The page, the table and the share images all use this grouping. A recap is rebuilt (with a new
`version`) when its set is re-rated.

- **Win%.** Win% comes from the weights file at `[recaps] model_path`. Without the file,
  recaps are built with no win% line, turning point or swings. Wherever win% shows (the recap's
  table, the site footer, small on the share images), the page carries the credit "Data from
  Lunar Melee (lunarmelee.com)". The file is not in the repository and must not be committed.
- **Config keys (`[recaps]`):**
  - `model_path`: the weights file. If it is absent, recaps have no win%.
  - `every_frames`: the frames between win% samples (default 10).
  - `image_cache_dir`: where rendered PNGs go. If it is absent, `recap-img` beside the database.
- **Share ids.** Each recap has an unguessable `share_id`. The link `/r/{share_id}` is the only
  way to a recap that its player has not shared.
  - The player and set APIs give a `share_id` only to its own player, signed in. An anonymous
    request, or one from any other account, gets `null`.
  - The pages show "Recap ▸" only where a `share_id` came back.
  - Anyone holding the link can open the recap: the links are meant to be shared.

Routes:

- `GET /r/{share_id}`: the recap viewer page. Its `<head>` carries link-unfurl tags: the title
  ("A beat B 2–1"), the first panel's 1200×630 image (versioned) and a large card. 404 for an
  unknown share id.
- `GET /r/{share_id}/{panel}.png`: panel `panel` (0 to 4, an index of `recap::panels`) as a
  1080×1350 PNG. `?size=unfurl` gives 1200×630 instead, and `?size=story` is the default.
  Rendered once per recap version, cached (see `image_cache_dir`), and served with
  `Cache-Control: public, max-age=300`. 404 for an unknown recap or panel, 400 for an unknown
  size.
- `GET /ladder/api/recaps/{share_id}`: the recap as JSON.
  - `share_id`, `version`, `viewer` (account id), `names` (account id → name), `season`.
  - `set_id`: the set's id; `null` when the recap has no set info.
  - `players`: the set's two accounts.
  - `game_ids` and `game_frames`: one per Game card, in card order.
  - `panels`: card indexes, grouped.
  - `cards`: as stored.
- `POST /ladder/api/recap/{share_id}/report` `{"game_id"}`: one of the set's two players flags
  one of its games for an organiser.
  - It records the report and changes nothing else. Reporting the same game again while the
    first report is open does nothing.
  - Answers: 204; 401 when signed out; 403 for anyone not in the set; 404 for an unknown recap
    or a game outside its set. Needs `x-ab-csrf: 1` and the site's own `Origin`, like every
    signed-in write.
- `GET /ladder/api/admin/reports` (organiser): the open reports, oldest first, as
  `{"reports": [{id, game_id, account_id, name, created_at, set_id, game_no, game_state}]}`.
  There is no admin page for them yet.

## melee:// twin links (`/l/`)

- `GET /l/{rest}[?{query}]` ↔ `melee://v1/{rest}[?{query}]` (standard: `docs/rust-port/notes/melee-links.md`, game repo)
- `/l/replay?sha256=<64 hex>[&start=<frame>][&end=<frame>|&t=1m23s]`: Replay, View, auto-open
- `/l/replay?session=<match id>&game=<n>[&tb=<n>][&start..]`: Replay, View, auto-open
- `/l/replay?url=https%3A%2F%2F...[&sha256=<64 hex>][&start..]`: Replay, Download, button only
- `/l/ladder/set/mrs:<id>`: Ladder set, Network, button only; `View set` → `/ladder/sets/<id>` (numeric id, ladder on)
- `/l/recap/<share_id>`: Recap, View, auto-open; `View recap` → `/r/<share_id>` (32-hex id, ladder on)
- `/l/spectate?code=ABCD-123`: Spectate, Network, button only
- valid: 200, `Open in game` → the canonical `melee://v1/...` rebuilt from typed fields, `Cache-Control: public, max-age=300`
- anything else: 404 `Unsupported link`, nothing echoed, `Cache-Control: no-store`
- code: `crates/server/src/routes/links.rs`; page: `assets/pages/link.{html,js,css}`; tests: `crates/server/tests/links.rs`

## Stream overlays

- **URLs** (`{key}`: the player's overlay key, 32 hex digits; on their own ladder page only, signed in):
  - `/overlay/{key}/scorebug`
  - `/overlay/{key}/swing`
  - `/overlay/{key}/recap`
  - `/ladder/api/overlay/{key}`
  - `/ladder/api/overlay/{key}/recap`
  - `/ladder/api/overlay-key` (signed in, own)
  - `/ladder/api/overlay-key/rotate` (POST, signed in, own)
- **Parameters:**
  - `scale`: optional, 0.25 to 4, default 1.
- **OBS source size:** 1920×1080 (× `scale`).
- **Pages:**
  - scorebug: names, ratings, set score, game, best of, season.
  - swing: 8 s per new swing ≥ 15% of the active set, queued, once each.
  - recap: 6 s per panel, two cycles, after each finished set.
- **`/ladder/api/overlay/{key}`** (polled every 3 s):
  - `set`: `id`, `state`, `best_of`, `wins` (`[me, opponent]`), `season`, `me`, `opponent` (`account_id`, `name`, `rating`); `null` before a first set.
  - `swings`: `id` (`{game}-{from_frame}-{to_frame}-{port}`), `game_no`, `by_me`, `name`, `kind`, `delta`, `from`, `to`; active set only, oldest first.
  - `recap`: `id`, `set_id`, `version`; `null` without one.
- **`/ladder/api/overlay/{key}/recap`:** `set_id`, `version`, `viewer`, `names`, `season`, `panels`, `cards`.
- **404:** ladder off; unknown or rotated key; account id in place of a key; account not a linked ladder player; anonymised account; no recap (`…/recap` JSON).
- **Never in an overlay:** connect codes, recap `share_id`.
- **Anonymised opponent:** `player {id}`.
- **Release 2:** live win% during a game.

## Channel overlays

OBS browser sources for the channel stream (Twitch `meleerust`, produced by OBS on the GPU box),
as opposed to a player's own overlays above. They show the **on-air set**, not one player's.
Code: `crates/server/src/channel.rs` (key, on-air state), `crates/server/src/routes/channel.rs`
(routes), `assets/pages/overlay-channel-*.{html,js}`, `overlay.js`/`overlay.css` (shared).
Tests: `crates/server/tests/channel_overlays.rs`.

- **Config:** `[stream] channel_overlay_key_file = "/etc/autobracket/channel-overlay-key"`: a
  root-only file holding one random token (at least 32 of `A-Z a-z 0-9 - _`; e.g.
  `openssl rand -hex 32`), read at start-up; an unreadable or short file stops start-up. Unset:
  every channel route is 404. Any other key: 404. Changing the key: edit the file, restart.
- **Pages** (`{key}`: the channel key; 1920×1080, transparent, `?scale=` as above):
  - `/overlay/channel/{key}/evalbar`: live win% bar, bottom centre. Lower port left, in the
    accent; the other side neutral. Glides between the 1 s samples. Dimmed at 50% while the
    server has no win% for the game.
  - `/overlay/channel/{key}/scorebug`: the player scorebug's look, neutral: names, ratings, set
    score, `Game N · BoN · season`. Lower port left.
  - `/overlay/channel/{key}/swing`: each live swing of 15% or more (from the relay's stats, not
    the after-game analysis) for 6 s, queued one at a time; swings already there when a game is
    first seen do not show.
  - `/overlay/channel/{key}/recap`: the recap overlay, for the last on-air set that finished.
  - The evalbar and scorebug are hidden while nothing is on air; the swing and recap only show
    when they have something.
- **`?delay_ms=N`** (default 0, at most 60000): every channel page shows its data N ms late
  (the samples are buffered), to line the overlay up with the spectator render, which runs
  behind the relay.
- **On air** (`/overlay/channel/{key}/onair.json`, every page polls it every 1 s, then
  `/v1/live/{event}/{set}/stats` for the on-air set):
  - automatic: the ladder set on the relay (event 0) created most recently; none without one.
    Bracket sets and the staging demo's replays (event -1) are never automatic.
  - `POST /overlay/channel/{key}/onair` with `{"event": 0, "set": 12}` pins a set on the relay
    (404 when it is not on it, 400 for any other body); `{"auto": true}` goes back to automatic.
    A pin ends when its set leaves the relay (decided). In memory: a restart is automatic again.
  - Answer (`no-store`): `mode` (`auto`, `pinned`); `set`: `event`, `set`, `game_no`, `ended`,
    `replay`, `state`, `best_of`, `season`, `players` (two: `name`, `rating`, `wins`, `port`,
    `main` `[character, costume]`; lower port first once the live game is read, else side a
    first; names and ratings for ladder sets only), or `null`; `recap`: `id`, `set_id`,
    `version` of the last on-air set that left the relay, when it has a recap the public may
    see, else `null`.
  - Example: `curl -X POST -H 'content-type: application/json' -d '{"event":0,"set":12}'
    https://melee.rs/overlay/channel/$(sudo cat /etc/autobracket/channel-overlay-key)/onair`
- **`/overlay/channel/{key}/recap.json`:** as `/ladder/api/overlay/{key}/recap` (the winner's
  recap of that set); 404 without one, or when a player turned public recaps off.
- **Director feed** (`GET /overlay/channel/{key}/director.json`, `no-store`; the GPU box polls
  it every ~5 s, outbound only, and starts/stops the Twitch stream itself via obs-websocket):
  `{"live", "game_live", "set": {"event","set"}|null, "title"|null, "idle_since"|null, "idle_secs"}`.
  `game_live` is true only while the on-air set's current game is on the relay, started and not
  ended, and for 3 s after it ended (so the box does not cut away on the last hit); false
  between games of a set and with no set (a reader treats a missing field as true).
  `set` is what `onair.json` puts on air (automatic or pinned); demo replays and bracket sets
  only when pinned. `live` is true while a set is on air and for `[stream] channel_idle_secs`
  (default 1200; also returned as `idle_secs`) after the last on-air set left the relay;
  `idle_since` is when it left (`null` while one is on air or none yet). In memory: after a
  restart it is not live until a set shows. `title` is `melee.rs ladder: {A} vs {B}` for an
  on-air ladder set (event 0; side a first, always: it does not flip when the live game's ports
  become known, while `onair.json` keeps port order), at most 140 characters (the
  names are cut, not the prefix), else `null` (bracket and demo sets included). Only event and
  set ids, names; no connect codes, account ids or share ids. The state is updated whenever any
  channel route resolves the on-air set, so the overlays' polling also keeps it current.
- **Twitch title:** `deploy/twitch-title/` (script, systemd unit, README, unit tests): a root
  script on the VPS that polls the director feed every 15 s and PATCHes the channel title (a null `title` becomes the fixed `melee.rs ladder`) with
  the Twitch refresh token it alone holds (`/etc/autobracket/twitch/`). The site server holds no
  Twitch secrets. `--dry-run` prints the title it would set.
- **Highlights idle loop** (`/overlay/channel/<key>/highlights`, a Browser source on the Idle
  scene, 1920x1080, "Control audio via OBS" on, above the idle graphic). It plays
  `highlights.json` in order with sound and a small caption (names, characters), reading the
  list again before each clip: the featured clips both players allow On Twitch (and Featured on
  site), in rank order, then the newest automatic clips both players allow On Twitch, 20 in
  all. Media comes from `/overlay/channel/<key>/media/<share_id>.mp4` (`private, no-cache`,
  On Twitch checked on every request; the JSON names it relatively, never with the key). With
  no clips the page is transparent, so the idle graphic shows. Its audio is the only audio on
  the Idle scene; the idle graphic stays silent. The only channel overlay with `media-src`.
- **Never in a channel overlay:** connect codes, account ids in `onair.json`, recap `share_id`.
- **Open:** bracket sets pinned on air show ports (`P1`, `P2`) for names and no score.

## Card pages and clips

Spec: `docs/superpowers/specs/2026-12-07-card-inspect-page-design.md` (its last section, "Calls
made after the builder check", wins over the rest). Code: `crates/server/src/card_view.rs` (the
page and its JSON), `crates/server/src/clips.rs` (clip jobs, the worker API, serving),
`crates/server/assets/pages/card.{html,js,css}`, `crates/server/assets/pack/b/card-view.js` and
`crates/server/assets/pack/b/card-pose.js` (the pack opener's renderer showing one card). Tables: `clip_jobs` and `clip_job_engines` (migration 0042, which
replaced 0028's `card_clips` and 0029's `card_clip_engines`), `clip_worker_keys` (0028). Every route here is 404 without `[ladder]`.

Worker: pending (desktop, Tasks 10-11 of `docs/superpowers/plans/2026-12-07-card-inspect-page.md`).
The server side below is built and tested; nothing renders clips until a worker runs, so every
moment card's page shows "Clip coming" until then.

### The card page

- **Address.** One page per card key: kind, the player the card is about (`card_account`),
  season, `card_ref`. `card_view::view_path` spells it, `card_view::parse_key` accepts only that
  spelling:
  - `/cards/view/player/{account}/{season}`
  - `/cards/view/move/{account}/{season}/{character}/{move}[/{variant}]` and the same for
    `whiff`: `character` a fighter or `any`, `move` a catalog move, `variant` `bare` or `fx` (the
    full card names none: `fox/shine`, never `fox/shine/full`)
  - `/cards/view/moment/{account}/{season}/{moment id}`
  - Ids are plain decimal (no sign, no leading zero, at most 18 digits). Anything else (`..`,
    extra segments, `017`) is 404, for the page and for the API.
- **Who sees it.** The page is public and the same for everyone, with two exceptions. `owned`
  (copies owned) is shown only to a signed-in viewer who holds the card. A moment's source and
  clip follow the recap rule (below).
- **When it exists** (the API is 404 otherwise, and for an anonymised player):
  - player: the player has a card that season (`cards::card`);
  - move, whiff: someone holds that exact key; rarity is the best held copy's, foil any held foil;
  - moment: the `card_moments` row's account and season are the path's, and a pack has given it
    out (`granted = 1`) or someone holds it. Rarity is always `secret`.
- **The page** (`/cards/view/...`) checks only the address; its fetch of
  `/cards/api/view/...` (the same path tail) decides the rest. The card turns in the pack
  opener's viewer (drag to turn); under reduced motion, without WebGL, or when the face does not
  load, a plain picture of the face. Beside it, labels and numbers only: kind, fighter (none for
  `any/<move>`), move, rarity, foil, owned, season, then the moment's source (set, game, stage,
  time, opponent, recap) or the player card's rank, rating and player link. The "what it means"
  line per kind is an empty stub (`MEANS` in `card.js`) until the owner approves wording.
- **Clip on the page.** `ready`: a `<video muted autoplay playsinline loop>` with an Unmute
  button; under reduced motion no `autoplay`, the browser's `controls` instead (owner, Dec 8). `queued`: the label "Clip coming". `none`: nothing.
- **Policy.** The page's CSP is the pack page's plus `media-src 'self'`, with
  `frame-ancestors 'none'` (the pack page allows `'self'` for its overlay; the card page is never
  framed) (`routes/view.rs` `card_csp`); no other page allows media.
- **Cards in others' packs** (`accounts.card_in_packs`, migration 0040, on by default; the
  account page's switch, label pending the owner's OK). One setting for this use alone, apart from
  `recaps_public` (which no longer decides what goes into packs). A player's card, move and whiff
  cards go into another account's pack only while that player allows it (`packs::may_pack`); a
  card that shows two players (a moment: its owner and the opponent it was landed on) needs both.
  A player's own cards in their own pack need nobody's leave. A pack whose player cards are all
  left out is not made; a moment whose opponent says no waits, ungranted.
- **Binder.** `/players` links each owned card to its `view` address (the collection and pack
  answers carry `view`) and each season card to `/cards/view/player/{account}/{season_id}`
  (the leaderboard's `season_id`) when its leaderboard row has `"card": true`. An anonymised
  player's row has `"card": false` (their card page is 404), and their card links to
  `/ladder/players/{account}` instead. The labels (count, kind, rarity) are off the pictures.

### Visibility

The recap rule (`ladder/routes.rs` `recap_privacy`/`recap_visible`, as for a set's frames): if
either player of the moment's game turned public recaps off, nobody but the set's two players
gets the clip or the source block. For anyone else the API answers `"source": null` and
`"clip": {"state": "none", "url": null}`, and `/cards/clip/{moment}.mp4` is 404. This is read on
every request, so a late opt-out hides a clip that is already `ready`.

Caching: a clip is `Cache-Control: public, max-age=300` only while neither player opted out, else
`private, no-store`; a 404 or 416 is `no-store`. The card API is `no-store` for a signed-in
viewer and for any error, `no-cache` for a signed-out moment answer (revalidated every time, so a
late opt-out is never answered from a cache). Both carry `Vary: Cookie`.

### Clip jobs

Clips are for moment cards only: a moment card is one exact moment (game, side, frame, move).
Move and whiff cards get no clip. One `clip_jobs` row per moment, `job_kind = 'card'` and `ref_id`
the moment id (the other kind, `highlight`, is a ladder highlight's render). The card jobs that
migration 0042 moved from `card_clips` kept `id = moment id`, so their files kept their names;
new jobs get ids above every migrated one, and an id is never reused (`AUTOINCREMENT`).

- **Queued** when a pack grants the moment (`packs::grant`, in the grant's transaction) and by
  the sweep that runs after every move-stats tick (`moments::after_tick` → `clips::sweep`): every
  moment with `granted = 1` or a `card_collection` row gets a job. Idempotent: an existing job is
  left alone, unless the moment's `(game_id, side, frame)` changed, when it is reset to `queued`
  with no window, no attempts, no claim, no file and no `clip_job_engines` rows.
- **Window.** The sweep reads the replay (`<replay_dir>/ladder/<set>/<sha>.slp`) for the hit of
  the moment's move and stores Slippi frames `from_frame ..= to_frame`:
  `from = max(start - 60, -123)`, `to = min(hit + 90, from + 480, last_frame)`. That is about 1 s
  before the move starts to 1.5 s after its hit, at most 8 s, within the game
  (`clips::{LEAD, TAIL, CAP, FIRST_FRAME}`).
- **No replay.** A missing or unreadable replay, a game without ports, or a replay without the
  moment's frame → `none`/`no_replay`. Each sweep tries again; once the replay reads, the job is
  `queued` with its window.
- **States.** `queued` (waiting, or waiting for its window), `rendering` (a worker holds the
  lease), `ready` (the file is stored), `none` with `reason` `no_replay`, `not_exact` or
  `failed`. The API reports `rendering` as `queued`.
- **Stale clips.** A `ready` clip is served only while the job's `(game_id, side, event_frame)`
  still match the moment's current `(game_id, side, frame)`. When the moment has changed and the
  sweep has not yet re-queued the job, `/cards/clip/{moment}.mp4` is 404 (`no-store`) and the API
  reports the clip as `queued`, so an old render is never shown as a different moment.
- **Claim order.** Newest season first, then by moment id. Every job today is kind `moment`; a
  later full-game kind sorts after every moment job.
- **Not exact.** A worker that finds the game does not play back exactly fails the job
  `not_exact`: it becomes `none`/`not_exact`, and its engine build is recorded in
  `clip_job_engines`. A `none`/`not_exact` job is claimed again only by an engine build not yet
  listed for that moment: one retry per new build, never a loop on the same one.
- **Attempts.** `encoder` and `error` failures count an attempt; so does a lease that ran out and
  is taken over by another claim. At `MAX_ATTEMPTS` (3) the job becomes `none`/`failed` (a
  claim whose takeover of an expired lease would reach 3 marks the job `failed` instead and moves
  on to the next one). `paused` (the worker handed the job back without a fault) returns it to
  `queued` with no attempt counted.
- **Backfill.** `autobracket admin clips backfill` runs the sweep at once and prints
  `{queued, windowed, no_replay}`. The claim order puts the newest season's moments first.

### Workers

A clip worker is a machine with a worker key: `Authorization: Bearer cw_<64 hex>`. It is a key
kind of its own (`clip_worker_keys`, kept as its SHA-256); an organiser key or signature is never
accepted on worker routes, and a worker key is never accepted on organiser routes.

- **Claim** (`POST /v1/clips/claim`, body `{engine, slots, caps}`): `engine` is the worker's
  pinned build id (12–64 hex), `slots` 0–8, `caps` its abilities. The advert is stored on the
  key first, so a claim is also a heartbeat (`slots: 0`, a machine backing off, gets no jobs but
  still counts as alive). The server hands out at most `slots` minus the live leases the key
  already holds, and nothing to a worker whose `caps` lack `gpu` or `nvenc`. Each job comes with
  `moment`, `game_id`, `port`, `from`, `to`, `kind`, `replay` (its download path),
  `lease_secs` 120 and `heartbeat_secs` 30. Concurrent claims never take the same job (each is
  taken by a conditional update inside one write transaction).
- **Lease.** 120 s (`LEASE_SECS`) from the claim or the last heartbeat. A worker sends
  `POST /v1/clips/heartbeat` every 30 s (`HEARTBEAT_SECS`) with the jobs it is rendering; it gets
  back `held` (renewed) and `lost` (a lease that ran out or that another worker took: never
  revived), and stops the lost renders. A silent or crashed worker loses its jobs after 120 s.
- **Jobs by id.** Workers with the `highlight` cap use the routes under `/v1/clips/jobs/{job}`
  (replay, upload, poster, fail), and get highlight jobs as well as card jobs, by priority:
  player clips, then automatic highlights, then cards. A worker without that cap gets card jobs
  only, in the old shape, and uses the routes by moment below; those stay as aliases until every
  machine's worker is updated. Heartbeats take `jobs` (moments) and `job_ids`. A poster frame
  (`PUT /v1/clips/jobs/{job}/poster`, JPEG, at most 512 KiB) is stored beside the clip as
  `<job>-<sha12>.jpg`. `docs/api.md` section 9 has the details.
- **Replay.** `GET /v1/clips/{moment}/replay`: the `.slp`, only to the lease holder (else 404).
- **Upload** (`PUT /v1/clips/{moment}`, the mp4, header `X-Clip-Sha256`). Idempotent: when the
  job is already `ready`, any upload (from anyone with a live worker key, even one whose lease
  moved) is dropped with 200 `{"duplicate": true}` and nothing changes. Otherwise refusals, in
  order: 409 `lease` (this key does not hold the live lease), 413 `too_large` (over
  `clip_max_bytes`), 400 `not_mp4` (no `ftyp` box at offset 4), 400 `sha` (the header is not the
  body's SHA-256). A good upload is written to a temporary file and renamed to
  `<replay_dir>/ladder-clips/<job>-<sha[..12]>.mp4` (the job id) inside the write transaction that checks
  the lease again; the row stores the bare file name, the sha and the size, the key's
  `done_total` goes up, and every older `<job>-*.mp4` of that job (a render from before a
  re-queue) is deleted.
- **Fail** (`POST /v1/clips/{moment}/fail`, `{reason}`, lease required): `not_exact`, `encoder`,
  `paused` or `error`, as under Clip jobs.
- **Who is connected.** `autobracket admin clips workers` (`GET /v1/admin/clips/workers`):
  every key with its name (the label), advertised caps, slots and engine, last heartbeat,
  `online` (a heartbeat within 60 s), the moments it holds, `jobs_per_min` (its `ready` jobs in
  the last 10 minutes, over 10), `done_total` and `revoked`.

The worker itself (claim, fetch the replay, render with the pinned engine on the GPU with NVENC
at 1280×720 60 fps h264, sound effects on and music off, below-normal priority, pause while the
owner plays, upload or fail) is pending: Tasks 10-11, on the desktop.

### Storage

Clips live in `<replay_dir>/ladder-clips/` (created on the first upload), beside the replays,
and are kept as long as the replays are. A card job is deleted with its moment (trigger
`clip_jobs_card_gone`), but its file is not: there is no clip cleanup yet, so files whose row is
gone (and the file of a re-queued job until its next upload replaces it) are swept by hand.

`docs/backup.md`: the nightly backup covers the SQLite database and, when configured, Zitadel; it
does not cover `replay_dir`. Uploaded replays are not backed up, and neither are the clips in `ladder-clips/` (they can be rendered again from the replays).
The `clip_jobs` rows are in the database, so a restored database may name clip files that a
lost disk no longer has; those clips answer 404 until their rows are reset to `queued` by hand.

### Worker keys

```sh
autobracket admin --server URL --key-file to.key clips key add desktop    # prints {"id", "key"} once
autobracket admin --server URL --key-file to.key clips key revoke <id>
autobracket admin --server URL --key-file to.key clips workers
autobracket admin --server URL --key-file to.key clips backfill
```

The key (`cw_<64 hex>`) is shown this once and stored only as its SHA-256. Keep it on the
desktop in `scratch/clips/worker.key`, never in git, and never print it into logs or chat. A
label is 1 to 40 printable characters (400 `bad_label`). Revoking is at once (the next worker
request is 401) and audited (`clips.key.add`, `clips.key.revoke`, `clips.backfill`). To replace a
key, add the new one, put it on the worker, then revoke the old one.

### Staging rollout (for the operator)

Staging first (bracket.gsd.sh); production only together with the rest of the card work.

1. Deploy the build to bracket.gsd.sh (migrations 0028 and 0029 run on start).
2. Confirm `<replay_dir>/ladder-clips/` is created on the first upload, owned like the replay
   directory. It is not in the nightly backup (`docs/backup.md`: the backup does not cover
   `replay_dir`); decide whether staging needs more than that.
3. Issue the worker key: `autobracket admin ... clips key add desktop`; store it on the desktop in
   `scratch/clips/worker.key`.
4. Run `autobracket admin ... clips backfill` and note `{queued, windowed, no_replay}`.
5. Start the worker on the desktop (pending: Tasks 10-11). Check `clips workers` shows it online
   with caps `gpu`, `nvenc`.
6. Check one moment card page end to end: the card turns, the clip autoplays muted, Unmute
   works, and for a set where a player turned public recaps off, a signed-out viewer gets no clip
   and no source block.

## Highlights

Spec: `docs/superpowers/specs/2026-12-11-ladder-highlights-design.md` (its "Builder-check
resolutions" and "Privacy (owner, Dec 11)" win over the rest). Plan:
`docs/superpowers/plans/2026-12-11-ladder-highlights.md`. Code: `crates/server/src/highlights/`
(`mod.rs` the rows and the visibility rule, `pick.rs` the automatic picker), renders through the
clip jobs of [Card pages and clips](#card-pages-and-clips) (`job_kind = 'highlight'`). Tables:
`highlights`, `highlight_picks` (migration 0043), and six account settings on `accounts`.

The automatic picker reads the punishes (conversions, `stats_engine::conversions`) of each counted
game's stored replay, not the win% swings: a punish scores its hits and damage, a kill adds only
what led to it (3+ hit combo, early kill, off-stage finish, the set-deciding kill; a lone hit adds
nothing), and a stored swing adds a little. Only a punish of 2+ hits scoring `MIN_SCORE` (0.90, the
top 7% of the punishes of 200 Lunar games) is kept, at most 3 per set and 2 per game; a set with none
gets none. The clip runs from 45 frames before the first hit to 40 after the last (killing) hit,
8 s at most (the start is cut). `accounts.hl_auto_off` (migration 0044, admin-only, no UI) skips a
set when either account has it on.

A highlight is a moment of a counted ladder game worth a short clip: `auto_swing` and
`auto_kill` (picked automatically) or `player` ("clip this", by one of the set's two players).
`subject_side` is whose moment it is; `share_id` (32 hex) is its public id. Render state is not
on the row: it is its `highlight` job's (`clip_jobs.ref_id` = the highlight id). Deleting a
highlight deletes its job (trigger `highlights_gone`); deleting its set or game deletes it.

### Privacy

One account setting per use (`/account`, `docs/api.md` 8.2), all On by default: Public recaps
(`recaps_public`), Highlights page (`hl_list`), Share links (`hl_share`), Featured on site
(`hl_feature`), On Twitch (`hl_twitch`), Clips by opponents (`hl_opp_clip`), Live on stream
(`live_onair`). A highlight shows both players, so a use is allowed only while both players
allow it. Turning one Off applies at the next request. `recaps_public` does not gate highlights.
`live_onair` is stored but not enforced yet, and its switch is not on the page until it is.

### The automatic picker

`highlights::pick::pick_sets` runs on the highlights loop (`highlights::start`, every 30 s, on
every server with `[ladder]`, win% model or not), on up to 20 sets per call, newest `ended_at` first. It takes a set once
(`highlight_picks`), when the set is `done`, a ladder set (no `event_id`), not test data, has no
game `pending` or `disputed`, and every counted game has a `game_winprob` row. It never parses a
replay: it reads the swings the recap worker stored (`game_winprob.swings_json`). A game gives
candidates only when its row is `done`, its ports are known and its replay is still on disk.

- **Candidates.** One per swing by one of the set's two ports. Window: 90 frames (`PAD`) before
  the swing starts to 90 after it ends; longer than 480 frames (`CAP`), 480 around the swing's
  centre; clamped to the game.
- **Score.** The size of the win% change, plus 0.05 (`STOCK_BONUS`) for a `Stock` swing (a kill)
  and 0.10 (`DECIDER_BONUS`) for a `Stock` swing of the set's last game ending within 120 frames
  of the game's end (`DECIDER_TAIL`). Stored swings carry no percent, so there is no
  high-percent bonus.
- **Merging.** Overlapping candidates of one game merge: the scores add up, it is a kill if any
  member is, the side is the best member's, the window is the union cut to 480 frames around the
  best member.
- **Keeping.** The 3 best of the set (`KEEP_PER_SET`), at most 2 from one game
  (`KEEP_PER_GAME`). `auto_kill` when the kept candidate holds a kill, else `auto_swing`.
- The highlights, their `queued` jobs (`prio` 1) and the `highlight_picks` row are written in one
  write transaction, so a set is picked exactly once.

Without a win% model no swings are stored, so there is nothing to pick; the loop still runs for
the purge.

### The render gate

Highlight jobs go only to workers with the `highlight` cap (see Workers above), player clips
first, then automatic ones. A highlight job is not handed out while either player has every use
Off (Highlights page, Share links, Featured on site, On Twitch): nothing could show it. Turning
one back On makes it claimable again.

### Clip this

On a done ladder set's page, each of its two players gets a **Clip** button on every counted
game for 7 days after the set ended. It opens a panel with the game's win% line (from the
stored series; the panel waits while the game is not analysed yet), a start, a length of 4 to
8 s, and the player's own clips of the set with their render state. Up to 5 clips per player
per set; the opponent's Clips by opponents setting (`hl_opp_clip`) must be On. A player clip's
render is claimed before automatic clips and cards. Code: `crates/server/src/highlights/player.rs`,
`assets/pages/ladder-clips.js`.

### Serving and curation

The routes are in `docs/api.md` section 10. A clip is shown only while its render is `ready`, it
is not hidden, its set is a `done` ladder set and not test data, and both players allow that use
(Highlights page, Share links, Featured on site, On Twitch; the set's two players always see
their own clips by share link). A set voided or disputed later takes its clips down at once; it
needs no job.

- **Share card.** `/highlights/{share_id}` unfurls as a video in Discord and X: `og:video`
  points at the share link's mp4, `twitter:player` at `/highlights/{share_id}/embed` (the only
  page X may frame), and the poster is the image when there is one.
- **Hide.** `highlights::hide` sets `hidden_at`: the clip is 404 everywhere at the next request
  (the files are `private, no-cache`, checked before any `304`). `highlights::unhide` brings it
  back.
- **Purge.** `highlights::purge_hidden` runs on the same highlights loop, on every server: a clip hidden for 30 days
  (`PURGE_AFTER_SECS`) has its mp4 and poster deleted, and its job becomes `none` with reason
  `purged`. Unhiding a purged clip queues its render again from scratch.

### Test data

Removing test data (`autobracket admin test-data remove`, or the admin page) deletes the test sets' highlights, their jobs and their
`highlight_picks` rows; test sets are never picked.

## Running the viewer and the server on one Linux box

The viewer and the server run side by side as two systemd services on the server's machine. The
viewer writes, the server reads: a system user `ladder` owns the spectate folder, and the
server (DynamicUser) reads it through that user's group.

```
useradd --system --no-create-home --shell /usr/sbin/nologin ladder
install -d -o ladder -g ladder -m 0750 /etc/ladder /var/lib/ladder /var/lib/ladder/spectate
install -o ladder -g ladder -m 0600 /dev/null /etc/ladder/slippi-token
install -o root -g ladder -m 0640 /dev/null /etc/ladder/slippi-ws-server.env
```

`/etc/ladder/slippi-ws-server.env` holds `SLIPPI_WS_SERVER=wss://...`: Slippi's broadcast
WebSocket, which is a build-time value of the Launcher and not in its public source (the owner
supplies it). The viewer binary must be a `real-net` build of our game (`wss://` needs it).

```ini
# /etc/systemd/system/slippi-viewer.service
[Unit]
Description=Slippi broadcast viewer for the ladder (melee slippi-viewer)
After=network-online.target autobracket.service
Wants=network-online.target

[Service]
User=ladder
Group=ladder
UMask=0027
EnvironmentFile=/etc/ladder/slippi-ws-server.env
ExecStart=/opt/melee/melee slippi-viewer --token-file /etc/ladder/slippi-token --out-dir /var/lib/ladder/spectate --notify http://127.0.0.1:8791/ladder/internal/slp
Restart=always
RestartSec=5
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
ReadWritePaths=/var/lib/ladder/spectate
PrivateTmp=yes

[Install]
WantedBy=multi-user.target
```

```ini
# /etc/systemd/system/autobracket.service.d/ladder-viewer.conf
[Service]
# read the viewer's files (group ladder, 0750 folders, 0640 files from UMask=0027)
SupplementaryGroups=ladder
ReadOnlyPaths=/var/lib/ladder/spectate
```

with `[ladder.viewer] out_dir = "/var/lib/ladder/spectate"` and `notify_listen =
"127.0.0.1:8791"` in the server's config. Then `systemctl daemon-reload` and `systemctl enable
--now autobracket slippi-viewer`; logs in `journalctl -u slippi-viewer` (one line per broadcast
start / stop and per game file, never the token) and `journalctl -u autobracket`. The viewer's
`--out-dir` must be an absolute path: the server only takes absolute `filePath`s. Either service
may restart on its own (see Restarts above). Old files in the spectate folder are not deleted by
either service; prune them with a timer (the server also keeps a copy of every ingested game in
its replay folder).

- **The token file** is `/etc/ladder/slippi-token`: one line, the ladder Slippi account's
  Firebase ID token, readable by `ladder` only (0600). The viewer re-reads it on every
  (re)connect and never logs it.
- **Open item: token refresh.** A Firebase ID token expires after an hour. The viewer does not
  refresh it, so something must rewrite `/etc/ladder/slippi-token` at least hourly (for
  example a timer that trades the account's refresh token for a new ID token at Google's
  secure-token endpoint, as the Launcher's Firebase SDK does). Nothing in this repository or in
  the viewer does this yet; until it exists the viewer stops getting in at its first reconnect
  after the token expired.

## Operating the Launcher (fallback: `source = "launcher"`)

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
