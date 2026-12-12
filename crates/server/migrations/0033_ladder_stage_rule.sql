-- A ladder set's stage rule (src/ladder/procedure.rs, `random_then_loser_picks`): game 1 on a
-- random legal stage, every later game on the stage the previous game's loser picks (not the
-- stage of their own last win in the set). It runs on the bracket procedure engine; `proc_def` is
-- the procedure (JSON) fixed when the set's procedure starts, so a ruleset change mid-set does
-- not move it. NULL for bracket sets (their procedure is the event's) and for older sets.
ALTER TABLE ladder_sets ADD COLUMN proc_def TEXT NULL;
