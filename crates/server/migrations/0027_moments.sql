-- Moment (dusk) cards (src/moments.rs, design 2026-12-07-move-cards part 5): 1-of-1 cards of
-- single hits from ladder replays. All timestamps are unix seconds.

-- One moment: side `side` of counted game `game_id` killed with `move` at `value` % (the
-- opponent's percent before the hit), the highest that account had killed with that character's
-- move that season. `frame` is the Slippi frame the move started (`game_moves.events_json`).
-- `svg_ready`: the art pack holds `moments/<id>.svg` (`autobracket admin moments import`).
-- `granted`: given out in a pack (once).
CREATE TABLE card_moments (
  id INTEGER PRIMARY KEY,
  game_id INTEGER NOT NULL REFERENCES ladder_games(id) ON DELETE CASCADE,
  side INTEGER NOT NULL CHECK (side IN (0,1)),
  account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  season_id INTEGER NOT NULL,
  frame INTEGER NOT NULL,
  move TEXT NOT NULL,
  value REAL NOT NULL,
  kill INTEGER NOT NULL CHECK (kill IN (0,1)),
  created_at INTEGER NOT NULL,
  svg_ready INTEGER NOT NULL DEFAULT 0 CHECK (svg_ready IN (0,1)),
  granted INTEGER NOT NULL DEFAULT 0 CHECK (granted IN (0,1)),
  UNIQUE (game_id, side)
);
CREATE INDEX card_moments_pending ON card_moments (svg_ready, granted);

-- Which settled games the moment selection has looked at (1), so each is looked at once.
ALTER TABLE game_moves_state ADD COLUMN moments INTEGER NOT NULL DEFAULT 0;
