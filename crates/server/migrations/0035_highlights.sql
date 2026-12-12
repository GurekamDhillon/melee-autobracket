-- Ladder highlights (spec docs/superpowers/specs/2026-12-11-ladder-highlights-design.md, with its
-- "Builder-check resolutions" and "Privacy (owner, Dec 11)"). One row per clip-worthy moment of a
-- ladder game. Render state is not kept here: it is the `highlight` job's in clip_jobs
-- (`ref_id` = highlights.id). All timestamps are unix seconds; frames are Slippi frames.
-- `kind`: auto_swing, auto_kill (picked after the set is counted) or player ("clip this", `by_account`).
-- `subject_side`: the side the moment is about (0 = the set's `a`). `share_id`: the public id
-- (32 lowercase hex). `score`: the picker's, for automatic clips.
CREATE TABLE highlights (
    id           INTEGER PRIMARY KEY,
    share_id     TEXT NOT NULL UNIQUE,
    set_id       INTEGER NOT NULL REFERENCES ladder_sets(id) ON DELETE CASCADE,
    game_id      INTEGER NOT NULL REFERENCES ladder_games(id) ON DELETE CASCADE,
    kind         TEXT NOT NULL CHECK (kind IN ('auto_swing', 'auto_kill', 'player')),
    by_account   INTEGER NULL,
    subject_side INTEGER NOT NULL CHECK (subject_side IN (0, 1)),
    from_frame   INTEGER NOT NULL,
    to_frame     INTEGER NOT NULL,
    score        REAL NULL,
    hidden_at    INTEGER NULL,
    hidden_by    INTEGER NULL,
    featured_at  INTEGER NULL,
    featured_by  INTEGER NULL,
    feature_rank INTEGER NULL,
    created_at   INTEGER NOT NULL
);
CREATE INDEX highlights_set ON highlights (set_id);
CREATE INDEX highlights_created ON highlights (created_at);
CREATE INDEX highlights_featured ON highlights (feature_rank) WHERE featured_at IS NOT NULL;

-- Sets the automatic picker has looked at (once each); `made`: highlights it made.
CREATE TABLE highlight_picks (
    set_id    INTEGER PRIMARY KEY,
    picked_at INTEGER NOT NULL,
    made      INTEGER NOT NULL
);

-- A highlight's render job goes with it.
CREATE TRIGGER highlights_gone AFTER DELETE ON highlights
BEGIN
    DELETE FROM clip_jobs WHERE job_kind = 'highlight' AND ref_id = OLD.id;
END;

-- One setting per use of a player's games (privacy table), default On. A clip involves both
-- players, so a use is allowed only when both allow it. `live_onair`: their sets may go on air.
ALTER TABLE accounts ADD COLUMN hl_list INTEGER NOT NULL DEFAULT 1;
ALTER TABLE accounts ADD COLUMN hl_share INTEGER NOT NULL DEFAULT 1;
ALTER TABLE accounts ADD COLUMN hl_feature INTEGER NOT NULL DEFAULT 1;
ALTER TABLE accounts ADD COLUMN hl_twitch INTEGER NOT NULL DEFAULT 1;
ALTER TABLE accounts ADD COLUMN hl_opp_clip INTEGER NOT NULL DEFAULT 1;
ALTER TABLE accounts ADD COLUMN live_onair INTEGER NOT NULL DEFAULT 1;
