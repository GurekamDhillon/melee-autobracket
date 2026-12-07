-- Bracket set procedures (src/ladder/procedure.rs; scratch plan "Bracket sets: stage strikes and
-- character order"): the move log of each game's procedure. The state is never stored: it is
-- `bracket::procedure::replay(definition, set facts, moves)`. `at` is the wall clock (unix
-- seconds); `clock` is the procedure clock (wall less the time the set was paused), which the
-- engine's timers count in. `by` is who made the move; `note` a code for the log (P04 timeout).
CREATE TABLE procedure_moves (
    ladder_set INTEGER NOT NULL REFERENCES ladder_sets(id),
    game_no    INTEGER NOT NULL,
    seq        INTEGER NOT NULL,
    slot       INTEGER NOT NULL,
    kind       TEXT NOT NULL,
    value      INTEGER NOT NULL,
    by         TEXT NOT NULL CHECK (by IN ('player', 'auto', 'organiser')),
    at         INTEGER NOT NULL,
    clock      INTEGER NOT NULL,
    note       TEXT NULL,
    PRIMARY KEY (ladder_set, game_no, seq)
);

-- Per set: `proc_rev` counts every change a client must see (a move, a game in, a pause, a Keep),
-- so a long-poll and a move both name it. `proc_game` is the game whose procedure runs (0: not
-- started), `proc_since` the clock time it began. A pause (an organiser's, `proc_org_pause`, or a
-- rejoin wait, `rejoin_by`) runs from `proc_paused_at`; ended pauses add up in
-- `proc_paused_total`. A rejoin wait armed by two missed turns has `rejoin_game` NULL (a dropped
-- game's names the game). `proc_caps` is JSON `[caps_a, caps_b]` from `X-Procedure-Steps`.
ALTER TABLE ladder_sets ADD COLUMN proc_rev INTEGER NOT NULL DEFAULT 0;
ALTER TABLE ladder_sets ADD COLUMN proc_game INTEGER NOT NULL DEFAULT 0;
ALTER TABLE ladder_sets ADD COLUMN proc_since INTEGER NOT NULL DEFAULT 0;
ALTER TABLE ladder_sets ADD COLUMN proc_paused_at INTEGER NULL;
ALTER TABLE ladder_sets ADD COLUMN proc_paused_total INTEGER NOT NULL DEFAULT 0;
ALTER TABLE ladder_sets ADD COLUMN proc_org_pause INTEGER NOT NULL DEFAULT 0;
ALTER TABLE ladder_sets ADD COLUMN proc_caps TEXT NULL;

-- Per game: the procedure game it was played for (NULL: no procedure), a fighter other than the
-- declared one (`proc_flag`, sent to the organiser's review once the game counts, then cleared),
-- and each side's Keep of a game excluded for its stage.
ALTER TABLE ladder_games ADD COLUMN proc_game INTEGER NULL;
ALTER TABLE ladder_games ADD COLUMN proc_flag TEXT NULL;
ALTER TABLE ladder_games ADD COLUMN keep_a INTEGER NOT NULL DEFAULT 0;
ALTER TABLE ladder_games ADD COLUMN keep_b INTEGER NOT NULL DEFAULT 0;
