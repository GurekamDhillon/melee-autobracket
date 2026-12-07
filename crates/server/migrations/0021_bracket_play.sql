-- Bracket sets played from the game (src/ladder/bracket.rs). A ladder set row may stand for a
-- bracket set: `event_id` and `bracket_set` name it (NULL for a ladder set), its season is 0 (no
-- ladder season: never rated, never on a board), side a is the bracket's slot 0. The game's
-- signed uploads, the players' copies, disputes and disconnects run on it as on a ladder set;
-- the bracket's `sets` row stays the record of the score and the advance.
ALTER TABLE ladder_sets ADD COLUMN event_id INTEGER NULL;
ALTER TABLE ladder_sets ADD COLUMN bracket_set INTEGER NULL;
CREATE UNIQUE INDEX ladder_sets_bracket ON ladder_sets (event_id, bracket_set) WHERE event_id IS NOT NULL;
