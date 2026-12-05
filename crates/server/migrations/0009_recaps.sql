-- Recaps and win probability (docs/ladder.md). All timestamps are unix seconds.

-- Final damage per side, from the replay's last frame. NULL for a game with no replay (lost).
ALTER TABLE ladder_games ADD COLUMN damage_a REAL NULL;
ALTER TABLE ladder_games ADD COLUMN damage_b REAL NULL;

-- One recap per (game or set, viewing account); `share_id` is its public link.
CREATE TABLE recaps (
    id         INTEGER PRIMARY KEY,
    share_id   TEXT NOT NULL UNIQUE,
    scope      TEXT NOT NULL CHECK (scope IN ('game','set')),
    subject_id INTEGER NOT NULL,
    account_id INTEGER NOT NULL,
    version    INTEGER NOT NULL,
    cards_json TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    UNIQUE (scope, subject_id, account_id)
);

-- Win-probability result per game. A game with no row is waiting.
CREATE TABLE game_winprob (
    game_id     INTEGER PRIMARY KEY,
    state       TEXT NOT NULL CHECK (state IN ('done','unusable')),
    reason      TEXT NULL,
    model_id    TEXT NULL,
    series_json TEXT NULL,
    moment_json TEXT NULL,
    -- Win% added per player: a serialised Vec<winprob::Swing>.
    swings_json TEXT NULL,
    at          INTEGER NOT NULL
);
