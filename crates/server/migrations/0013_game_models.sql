-- Site-model results per counted ladder game (docs/ladder.md): danger and openings from the
-- stats engine, computed once by the recap worker. A game with no row is waiting.
CREATE TABLE game_models (
    game_id       INTEGER PRIMARY KEY,
    state         TEXT NOT NULL CHECK (state IN ('done','unusable')),
    reason        TEXT NULL,
    -- `kind -> id` of the models used.
    ids_json      TEXT NULL,
    danger_json   TEXT NULL,
    openings_json TEXT NULL,
    at            INTEGER NOT NULL
);
