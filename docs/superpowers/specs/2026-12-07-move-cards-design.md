# Move badges, move cards, moments and pack odds — design (2026-12-07)

Owner decisions (Dec 7): real character silhouettes on the site are fine; do all of: badge/move cards into the
packs and binder, real stats from ladder replays, replay moment cards, rarity odds. The visual design is the badge
pipeline's (`assets-private/badge-pipeline`, `render.py` badges and `cards.py` hit/whiff cards, from
`mockups/badges-cards-3.html` direction B). The silhouettes come from the corpus (`assets-private/silhouettes`).

Branch `move-cards` (from `site-models`). Each part below is a separate change with its own tests.

## Vocabulary

- **move**: a catalog move name. Generic, any fighter: `jab ftilt utilt dtilt dash_attack fsmash usmash dsmash nair
  fair bair uair dair grab neutral_b side_b up_b down_b`; plus the named ones: `knee` (Falcon's fair, replaces
  `fair` for Falcon), `shine` (Fox's and Falco's down_b, replaces `down_b` for them), `ledgedash`, `tech` (any
  fighter). Non-attacks of the corpus (idle, crouch, shield, rolls, jumps, taunt, airdodge) earn nothing.
- **character**: the corpus/catalog name (`falcon dk fox gw kirby bowser link luigi mario marth mewtwo ness peach
  pikachu ics jigglypuff samus yoshi zelda sheik falco younglink drmario roy pichu ganon`), ordered as the external
  character ids 0..25. Replays carry internal ids: `crate::art::INTERNAL[ext] == internal`.
- **event** (of a move): one use of it in a game: a **hit** if it connected, else a **whiff**.

## 1. Move events from a replay (`crates/stats_engine/src/moves.rs`)

`pub fn move_events(frames: &[replay::FrameState]) -> [Vec<MoveEvent>; 2]` (index = `FrameState.p` side).

```rust
pub struct MoveEvent {
    pub mv: &'static str,      // catalog move name (see Vocabulary)
    pub frame: i32,            // the game frame the move started (its first action-state frame)
    pub hit: bool,
    pub kill: bool,            // hit and it was the opponent's last hit before losing that stock
    pub value: f32,            // hits/whiffs of attacks: the opponent's % at that moment (before the damage);
                               // ledgedash: frames from leaving the ledge to standing on stage; tech: 1
    pub angle: Option<f32>,    // hit: launch angle of the opponent in degrees, 0 = forward, 90 = up (mirrored by
                               // the attacker's facing), from the opponent's velocity on the first frame after hitlag
}
```

- Which action states are which move: `src/move_states.json` (generated from the corpus; `common` states for every
  fighter, `chars[<internal id>].specials` and `.extra` per fighter). Embed with `include_str!`, parse once.
- A **use** is a maximal run of frames whose action state maps to the same move (a new use starts when the state
  enters the move's set from outside it).
- **hit**: the opponent's percent rises during the use or within 8 frames after it ends (projectiles: the window runs
  until the projectile-thrower's next use or 60 frames). **kill**: after the hit, the opponent's stocks drop before
  their percent next rises.
- **ledgedash**: from a cliff-wait state, a drop/jump then an air dodge, then landing on stage (grounded, not in a
  cliff state) within 60 frames: hit; value = frames from leaving the ledge to landing. Air dodge from the ledge
  sequence without landing on stage within 60 frames (or dying): whiff.
- **tech**: the existing `habits.rs` tech states: made techs (0xC7..0xC9) are hits, missed techs (0xB7, 0xBF) whiffs.
- Unit tests with `replay::testkit` frame builders: one hit, one whiff, a kill, Falcon fair named `knee`, Fox down_b
  named `shine`, Ness's usmash state (342), a ledgedash and a missed one, tech/missed tech.

## 2. Per-game rows and season stats (server)

Migration `0025_moves.sql`:

```sql
CREATE TABLE game_moves (            -- one row per counted game, side and move used
  game_id INTEGER NOT NULL REFERENCES ladder_games(id) ON DELETE CASCADE,
  side INTEGER NOT NULL CHECK (side IN (0,1)),
  character TEXT NOT NULL,
  move TEXT NOT NULL,
  hits INTEGER NOT NULL, whiffs INTEGER NOT NULL, kills INTEGER NOT NULL,
  events_json TEXT NOT NULL,          -- [[frame, hit 0/1, kill 0/1, value, angle|null], ...] in game order
  PRIMARY KEY (game_id, side, move)
);
CREATE TABLE game_moves_state (game_id INTEGER PRIMARY KEY REFERENCES ladder_games(id) ON DELETE CASCADE,
  state TEXT NOT NULL CHECK (state IN ('done','unusable')), at INTEGER NOT NULL);
```

- `crates/server/src/moves.rs`: a worker started like `packs::start` (its own task, not inside the recap worker,
  which returns early without models): every minute, take counted games with no `game_moves_state` row, read the
  stored `.slp`, `spawn_blocking(move_events)`, write the rows and `done` (parse failure: `unusable`). A few games
  per tick; idempotent.
- `pub async fn season(conn, season_id) -> Vec<PlayerMove>`: per account (the game side's account), character and
  move over the season's counted games, in game order:

```rust
pub struct PlayerMove {
    pub account: i64, pub season: i64, pub character: String, pub mv: String,
    pub hits: u32, pub whiffs: u32, pub kills: u32,
    pub vals: Vec<f32>, pub kill_idx: Vec<u32>,      // the hit values in order (last 40), indexes into vals
    pub whiff_vals: Vec<f32>, pub whiff_streak: u32,  // whiff values (last 40), longest run of whiffs in a row
    pub angle: f32,                                   // the median launch angle of the hits (0 when none)
    pub best: f32,                                    // the highest hit value (ledgedash: the lowest)
    pub holds: bool,                                  // a badge: hits >= MIN_HITS (10)
    pub share: f32,                                   // % of this season's players of the character who hold it
    pub tier: u8,                                     // 1..=5 from share: >=25 I, 10-25 II, 3-10 III, 1-3 IV, <1 V
    pub shine: bool,                                  // the season's #1 holder of this character+move by hits
}
```

  "Players of the character" = accounts with a counted game as that character this season. Cache per season for a
  minute.
- API: `GET /ladder/api/players/{account}/moves?season=N` → `{moves:[PlayerMove…]}` (holders first, by tier desc).

## 3. Card faces (server, `crates/server/src/movecards.rs`)

A port of the badge pipeline's look to the server's card renderer (SVG strings → `recap::image::render_png` →
tiny-skia composite, LRU + ETag like `cards.rs`). 400×560 like player cards.

- `GET /cards/move/{account}/{season}/{character}/{move}.png` — the hit card (cards.py `hit` card).
- `GET /cards/whiff/{account}/{season}/{character}/{move}.png` — the whiff card (cards.py `whiff` card).
- `GET /cards/moment/{id}.png` — the dusk 1/1 card (cards.py dusk frame) for a `card_moments` row.
- `GET /badges/{account}/{season}/{character}/{move}.png` — the hex badge (render.py), 256 px.
- Silhouettes from the art pack: `badges/<character>/<move>.svg`, `badges/<character>/<move>-whiff.svg` (falls back
  to the hit file), `badges/any/<move>.svg` for any-fighter moves; moment shapes `moments/<id>.svg`. `art.rs`
  allows those paths (and serves them under `/art/`). The silhouette is the SVG's one path (+ `#impact` circle),
  tinted with the player's costume colour slot (catalog `slot_colours`, embedded as a const table), with the rim and
  halo; stage art from the pack's stage pictures; numbers from `PlayerMove`.
- Missing silhouette: the grey placeholder, never a 404 for a held move.

## 4. Card kinds, pack odds, binder (server + pages)

Migration `0026_card_kinds.sql`: rebuild `card_collection` with `card_kind TEXT NOT NULL DEFAULT 'player'
CHECK (card_kind IN ('player','move','whiff','moment'))` and `card_ref TEXT NOT NULL DEFAULT ''`
(`'<character>/<move>'`, or the moment id), primary key `(account_id, card_kind, card_account, season_id, card_ref)`;
copy the old rows. `pack_pity (account_id PRIMARY KEY, since_ultra INTEGER NOT NULL)`.

- A `Slot` gains `kind` and `card_ref` (serde default `player` / `""`, so stored contents stay readable).
- **Player cards** keep today's selection and derived rarity. **Move cards are added slots**, chosen with odds:
  event +2, collection +3, season +5 (never past `MAX_CARDS`).
- The **pool** for a pack: the move and whiff cards (`holds` for move cards; `whiff_streak >= 3` for whiff cards)
  of the pack's subjects (the accounts whose player cards are in it) and of the receiver, for the pack's season.
  Rarity of a move card from its tier: I–II common, III rare, IV ultra, V secret; `shine` → at least ultra; whiff
  cards one step lower (min common). Moment cards are never in the pool (see 5).
- **Odds per added slot**: common 70 / rare 22 / ultra 6.5 / secret 1.5 %. Roll a rarity, take an unused pool card of
  that rarity; if none, the nearest lower rarity, then higher. **Floor**: if the pack has no rare-or-better card and
  the pool has one, the last added slot takes the best one. **Pity**: `since_ultra` counts the account's packs
  without an ultra-or-better card; at 10 the next pack's last added slot takes an ultra+ from the pool if any; reset
  when a pack has one. Pity is counted at grant.
- **Seeded**: the RNG is a SplitMix64/xorshift seeded with `sha256(account, kind, source_id)` (no new dependency), so
  a grant is reproducible and stays idempotent. Rolling happens at grant time and is stored in `contents_json`.
- Routes: `open` and `collection` return `kind`, `ref`, `character`, `move` and the right `face` URL for each card;
  the opener (`packs.js`) passes `face`/`rarity`/`foil` unchanged; the binder (`players.js` `ownedSlot`) shows move
  cards in a "Moves" section under each player, with count and rarity, and a badges strip on the player profile.
- Copy rules: new UI labels go into `tests/common/copy_rule.rs`'s approved list.

## 5. Moment (dusk) cards

- Server: `card_moments (id INTEGER PRIMARY KEY, game_id, side, account_id, season_id, frame, move, value, kill,
  created_at, svg_ready INTEGER NOT NULL DEFAULT 0, granted INTEGER NOT NULL DEFAULT 0)`. Selection, per counted game:
  each side's kill hit with a tracked move at the highest opponent % of that season for that account+move, if it is
  their new best (so each is genuinely 1 of 1): at 100% or more, and beating an earlier kill with that move (a
  move's first kill is never a moment). Granted (once) as a secret slot in the account's next pack after
  `svg_ready`.
- `admin_cli`: `moments export <out.json>` (pending moments with their replay path and port) and
  `moments import <dir>` (copies `<id>.svg` into the art pack's `moments/` and sets `svg_ready`).
- Engine (game repo): `MELEE_FRAME_DUMP_RANGE=a-b` limits a replay's frame dump to those game frames.
- Local tool (assets-private): `silhouettes/moment_render.py export.json replays/` runs the engine in silhouette
  mode with per-port colours on each replay around the moment's frame and traces that port's figure into
  `<id>.svg` (corpus_stills' still format).

## Not in this change

Throws (they need a second fighter in the corpus), tournament (non-ladder) games, trading.
