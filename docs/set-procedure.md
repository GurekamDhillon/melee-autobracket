# Set procedure: protocol

A bracket set's stage strikes, bans, picks and character declarations, run by the site for both
players. A player's client (the game, or the set page in a browser) reads the set's
`ProcedureState` and sends moves; the site checks every move against the event's procedure,
draws the coin and the random moves, and keeps the clock. Stock Slippi players use the set page;
a client that can show a step itself says so with `X-Procedure-Steps` and the site hands it the
steps both players' clients can show.

The engine is `crates/bracket/src/procedure/` (pure, no I/O); the server side is
`crates/server/src/ladder/procedure.rs`. The test vectors are
`crates/bracket/tests/vectors/procedure.json`.

## The procedure

An event's ruleset carries `procedure` (`proto::Ruleset::procedure()`; the preset
`melee-standard` when unset). A definition:

| field | meaning |
|---|---|
| `preset`, `version` | the preset's name and version (see Versioning) |
| `pools` | `starters`, `counterpicks`: stage ids (external, as Slippi records them) |
| `first_mover` | `coin` (the site tosses it) or `slot0` |
| `game1`, `later` | the steps of game 1 and of every later game, in order |
| `agreements` | `stage`: players may agree on a stage; `waive_clause`: on dropping the stage clause |
| `timers` | `move` (a strike, ban or pick), `character`, `rejoin`: seconds |
| `on_timeout` | `random`: a timed-out turn is played at random by the site |

A step is one of:

| `step` | fields | what happens |
|---|---|---|
| `character` | `who`, `blind` | a declaration; `blind` with `who: both` hides each from the other until both are in |
| `strike` | `pool`, `pattern` (e.g. `[1, 2, 1]`), `first` | strikes in turns until one stage is left |
| `ban` | `who`, `pool`, `count` (`{bo3, bo5}`) | bans by one player |
| `pick` | `who`, `pool`, `clause` (`none`, `any_won`, `last_won`) | the stage; the clause bars stages the picker's opponent won on |
| `random_stage` | `pool`, `avoid_repeat` | the site draws the stage |

`who` is `first_mover`, `other`, `prev_winner`, `prev_loser` or `both`.

## Endpoints

All need the set's player: a bearer token (the game) or the web session (the set page; posts
carry `x-ab-csrf: 1` and the site's Origin). Another account gets 403 `not_your_set`; a set
without a procedure 404 `no_procedure`.

| method | path | body | answer |
|---|---|---|---|
| GET | `/ladder/api/sets/{id}/procedure?rev=N&wait=25` | | the `ProcedureState`: at once when its `rev` is not `N`, else after the next change or `wait` seconds (at most 25) |
| POST | `/ladder/api/sets/{id}/procedure/moves` | `{rev, game_no, kind, value}` | 200 the new state, or 409 |
| POST | `/ladder/api/sets/{id}/procedure/offers` | `{stage}` or `{waive: "clause"}`; `rev`, `game_no` optional | 200 the new state, or 409; 400 `bad_offer` |
| POST | `/ladder/api/sets/{id}/procedure/offers/{n}/accept` | optional `{rev, game_no}` | 200 the new state, or 409 |
| POST | `/ladder/api/sets/{id}/procedure/offers/{n}/decline` | optional `{rev, game_no}` | 200 the new state, or 409 |
| POST | `/ladder/api/sets/{id}/games/{n}/keep` | | 204; 404 `no_keep` |

Every request counts as the player's presence (a player the set waits for is back).

### A move

`kind` is `character` (`value`: the external character id, 0 to 25), `strike`, `ban` or `pick`
(`value`: a stage id). `rev` and `game_no` are the state's: a move made on an old state is
refused as `stale`, so two clicks never both land.

### 409

The body is `{error, code, state}`: `state` is the fresh `ProcedureState`, so a client replaces
its own with it and draws again (the set page does so silently).

| code | meaning |
|---|---|
| `stale` | `rev` or `game_no` is not the current one; or no such open offer |
| `not_your_turn` | not this player's step (or their own offer to accept) |
| `not_in_pool` | the stage is not one this step may take, or not in the event's list; an offer of a stage that is not open (struck, banned, out of the pool, won here, chosen) is refused the same way |
| `stage_clause` | the pick is barred by the stage clause |
| `done` | the game's procedure is over (or the set is) |
| `wrong_kind` | the step wants another kind of move; or the procedure allows no such offer |

## ProcedureState

As one player sees it (`me` is the viewer, `opponent` the other):

```json
{
  "set_id": 812, "rev": 9, "game_no": 2, "best_of": 3, "score": [1, 0],
  "phase": "procedure",
  "front": "web",
  "step": {"kind": "pick", "who": "me", "left": 1, "deadline": 1765120000, "timer_s": 20},
  "first_mover": null,
  "missed": {"me": 0, "opponent": 0},
  "stages": [
    {"id": 2, "state": "banned", "by": "opponent"},
    {"id": 3, "state": "open"},
    {"id": 8, "state": "won_here", "by": "opponent"},
    {"id": 28, "state": "open"},
    {"id": 31, "state": "open"},
    {"id": 32, "state": "open"}
  ],
  "characters": {"me": null, "opponent": null},
  "chosen_stage": null,
  "last_auto": null,
  "by_organiser": false,
  "clause_dropped": false,
  "offers": [],
  "keep": null,
  "paused": null,
  "rejoin": null,
  "procedure": {"preset": "melee-standard", "version": 1},
  "agreements": {"stage": true, "waive_clause": true},
  "web_url": "https://example.org/ladder/sets/812"
}
```

| field | meaning |
|---|---|
| `rev` | the set's revision: it changes with every move, pause, presence change or game |
| `phase` | `procedure` (steps to play), `ready` (play the game), `playing` (a game is being followed), `rejoin_wait` (the set waits for a player), `review` (an organiser looks at the set), `done` |
| `front` | `game` when both players' clients said they can show the current step (`X-Procedure-Steps`), else `web` |
| `step` | the current step: `kind` (`coin`, `character`, `strike`, `ban`, `pick`, `random_stage`), `who` (`me`, `opponent`, `both`, or `site` for the site's own draws), `left` (moves left in this turn), `deadline` (unix seconds), `timer_s`; null when none |
| `first_mover` | game 1's coin: `me` or `opponent` |
| `missed` | turns each player let time out in a row this game; two in a row and the set waits for them |
| `stages` | each stage of the event's list: `state` `open`, `out_of_pool`, `struck`, `banned`, `won_here` or `chosen`; `by`: `me`, `opponent` or `organiser` |
| `characters` | each declaration: an id, `null` (not yet), `"hidden"` (the opponent's blind pick, until both are in), `"timed_out"` |
| `last_auto` | the last move the site played for a timed-out turn: `{kind, who}` |
| `by_organiser` | the last change was an organiser's |
| `clause_dropped` | the clause would have left no stage, so it was dropped for this pick |
| `offers` | open offers: `{n, by, stage, waive}`; `n` is the number to accept or decline |
| `keep` | a game played on another stage: `{game, me, opponent}` (who has kept it) |
| `paused` | `{by: "organiser" | "rejoin", since}`; the clock is stopped |
| `rejoin` | the wait for a player: `{until, side}` |

The clock counts only time the set is not paused; `deadline` is given in wall time as of the
answer.

## Hand-off: `X-Procedure-Steps` and `front`

A client that can show steps itself sends `X-Procedure-Steps: character, strike, ban, pick` (the
step kinds it can show, comma separated) on its requests. When both players' clients cover the
current step, `front` is `game`; otherwise `web`, and both play the step on the set page. A
client must not show a step while `front` is `web`. The site's own draws (`coin`,
`random_stage`) count as covered by any client that sent the header.

## After each game

A game played on another stage than `chosen_stage` (or before the procedure is done) is excluded
as `wrong_stage`; both players see `keep`, and the game counts when both keep it before the next
game. A second wrong stage in the set goes to the organisers. A game played with another
character than the one declared counts and goes to the organisers for review. A counted game
starts the next game's procedure; an excluded game (a desync, a tie, a wrong stage) is played
again with the same procedure state.

## Timeouts and draws

When a turn's time is up the site plays it at random (`on_timeout: random`): a random strike, ban
or pick among the stages the step may take. A character declaration that times out is recorded as
`timed_out` and counts as a missed turn. Two missed turns in a row and the set waits `timers.rejoin`
seconds for the player; any request from them counts as coming back, and otherwise the set is
theirs to lose. Draws are HMAC-SHA256 of the server's secret over `set|game|seq|purpose`, so a
replayed log draws the same.

## Organisers

`POST /ladder/api/admin/sets/{id}/procedure {action, ...}` (organiser session): `undo` (voids the
last player or site move; the log is never edited), `set_stage {stage}`, `set_first {side: "a" |
"b"}`, `restart_game`, `pause`, `resume`, `extend {secs}`. Each is audited; the cells an organiser
set carry `by: "organiser"`.

## Versioning

`procedure.version` bumps only when a field's meaning changes. New step kinds, new fields and new
409 codes are additive: a client ignores a field it does not know, and shows the set page's link
(`web_url`) for a step kind it does not know.

## Test vectors

`crates/bracket/tests/vectors/procedure.json`: a list of cases, each `{name, def, facts, moves,
end}`. `moves` are applied in order; each line is `{move}` (accepted) or `{move, refused}` with
the 409 code it must be refused with (a refused move is left out of the log); `end` is the engine's state after the
accepted moves. The test `vectors_file_is_current` regenerates the file
(`PROCEDURE_VECTORS=write cargo test -p bracket --test procedure`) and fails when it drifts.
