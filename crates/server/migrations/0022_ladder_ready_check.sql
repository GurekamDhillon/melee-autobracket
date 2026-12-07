-- The ready check (src/ladder/queue.rs): a new pairing is `pending` until both players' clients
-- have been seen again (a client does not poll during an online fight), at most until `ready_by`.
-- `seen_a`/`seen_b` say which side has been seen; `joined_a`/`joined_b` keep the players'
-- original queue times for a re-queue. `ladder_queue.away` marks a player whose client was not
-- seen in time: not paired until they poll again. The defaults keep every existing row and every
-- bracket set (never pending) as they were.
--
-- `state` has a CHECK constraint, so `ladder_sets` is rebuilt to allow 'pending' (nothing
-- references it by foreign key).
CREATE TABLE ladder_sets_new (
    id               INTEGER PRIMARY KEY,
    season_id        INTEGER NOT NULL,
    a                INTEGER NOT NULL,
    b                INTEGER NOT NULL,
    code_a           TEXT NOT NULL,
    code_b           TEXT NOT NULL,
    best_of          INTEGER NOT NULL,
    state            TEXT NOT NULL CHECK (state IN ('pending', 'active', 'done', 'void', 'disputed')),
    wins_a           INTEGER NOT NULL DEFAULT 0,
    wins_b           INTEGER NOT NULL DEFAULT 0,
    winner           INTEGER NULL,
    reason           TEXT NULL,
    created_at       INTEGER NOT NULL,
    last_activity_at INTEGER NOT NULL,
    ended_at         INTEGER NULL,
    event_id         INTEGER NULL,
    bracket_set      INTEGER NULL,
    ready_by         INTEGER NULL,
    seen_a           INTEGER NOT NULL DEFAULT 1,
    seen_b           INTEGER NOT NULL DEFAULT 1,
    joined_a         INTEGER NULL,
    joined_b         INTEGER NULL
);
INSERT INTO ladder_sets_new (id, season_id, a, b, code_a, code_b, best_of, state, wins_a, wins_b,
        winner, reason, created_at, last_activity_at, ended_at, event_id, bracket_set)
    SELECT id, season_id, a, b, code_a, code_b, best_of, state, wins_a, wins_b,
        winner, reason, created_at, last_activity_at, ended_at, event_id, bracket_set
    FROM ladder_sets;
DROP TABLE ladder_sets;
ALTER TABLE ladder_sets_new RENAME TO ladder_sets;
CREATE INDEX ladder_sets_a ON ladder_sets (a, created_at);
CREATE INDEX ladder_sets_b ON ladder_sets (b, created_at);
CREATE INDEX ladder_sets_state ON ladder_sets (state);
CREATE UNIQUE INDEX ladder_sets_bracket ON ladder_sets (event_id, bracket_set) WHERE event_id IS NOT NULL;

ALTER TABLE ladder_queue ADD COLUMN away INTEGER NOT NULL DEFAULT 0;
