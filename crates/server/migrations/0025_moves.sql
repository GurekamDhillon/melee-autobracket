-- Move stats from ladder replays (src/moves.rs): each counted game's move events per side and
-- move, and which games the worker has settled. All timestamps are unix seconds.

-- One row per counted game, side (0 = the set's a, 1 = b) and move used. `character` is the
-- side's catalog character name. `events_json`: `[[frame, hit 0/1, kill 0/1, value, angle|null], ...]`
-- in game order (`stats_engine::moves::MoveEvent`).
CREATE TABLE game_moves (            -- one row per counted game, side and move used
  game_id INTEGER NOT NULL REFERENCES ladder_games(id) ON DELETE CASCADE,
  side INTEGER NOT NULL CHECK (side IN (0,1)),
  character TEXT NOT NULL,
  move TEXT NOT NULL,
  hits INTEGER NOT NULL, whiffs INTEGER NOT NULL, kills INTEGER NOT NULL,
  events_json TEXT NOT NULL,          -- [[frame, hit 0/1, kill 0/1, value, angle|null], ...] in game order
  PRIMARY KEY (game_id, side, move)
);
-- A game the worker settled: `done` (its rows are in `game_moves`) or `unusable` (the replay
-- could not be read).
CREATE TABLE game_moves_state (game_id INTEGER PRIMARY KEY REFERENCES ladder_games(id) ON DELETE CASCADE,
  state TEXT NOT NULL CHECK (state IN ('done','unusable')), at INTEGER NOT NULL);
