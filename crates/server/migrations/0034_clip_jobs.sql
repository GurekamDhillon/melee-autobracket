-- One clip job table for every kind of clip (spec docs/superpowers/specs/2026-12-11-ladder-highlights-design.md,
-- "Builder-check resolutions": clip_jobs replaces card_clips). `job_kind` 'card' (a moment card; `ref_id` the
-- card_moments id) or 'highlight' (`ref_id` the highlights id). `prio`: 0 player clip, 1 automatic highlight,
-- 2 card; workers claim the lowest first. `card_account`/`event_frame`: card jobs only. `poster`: the poster
-- frame's file name (highlights). Everything else keeps card_clips' meaning.
--
-- The migrated card jobs keep `id = moment_id`. A SQL migration cannot rename files, and clip files are named
-- `<job id>-<sha12>.mp4`, so with the ids kept the files already on disk keep their names. AUTOINCREMENT: new
-- jobs get ids above every migrated one, and an id is never reused, so a file name prefix names one job only.
CREATE TABLE clip_jobs (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    job_kind     TEXT NOT NULL CHECK (job_kind IN ('card', 'highlight')),
    ref_id       INTEGER NOT NULL,
    prio         INTEGER NOT NULL,
    season_id    INTEGER NOT NULL,
    card_account INTEGER NULL,
    game_id      INTEGER NOT NULL,
    side         INTEGER NOT NULL,
    event_frame  INTEGER NULL,
    from_frame   INTEGER NULL,
    to_frame     INTEGER NULL,
    state        TEXT NOT NULL CHECK (state IN ('queued', 'rendering', 'ready', 'none')),
    reason       TEXT NULL,
    attempts     INTEGER NOT NULL DEFAULT 0,
    engine       TEXT NULL,
    claimed_by   INTEGER NULL,
    claimed_at   INTEGER NULL,
    file         TEXT NULL,
    sha256       TEXT NULL,
    bytes        INTEGER NULL,
    poster       TEXT NULL,
    created_at   INTEGER NOT NULL,
    updated_at   INTEGER NOT NULL,
    UNIQUE (job_kind, ref_id)
);
CREATE INDEX clip_jobs_work ON clip_jobs (state, prio, season_id);
CREATE INDEX clip_jobs_worker ON clip_jobs (claimed_by, state, updated_at);

-- Engine builds that found a job's render not exact (was card_clip_engines).
CREATE TABLE clip_job_engines (
    job_id     INTEGER NOT NULL REFERENCES clip_jobs(id) ON DELETE CASCADE,
    engine     TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (job_id, engine)
);

INSERT INTO clip_jobs (id, job_kind, ref_id, prio, season_id, card_account, game_id, side, event_frame, from_frame,
    to_frame, state, reason, attempts, engine, claimed_by, claimed_at, file, sha256, bytes, poster, created_at,
    updated_at)
SELECT moment_id, 'card', moment_id, 2, season_id, card_account, game_id, side, event_frame, from_frame, to_frame,
    state, reason, attempts, engine, claimed_by, claimed_at, file, sha256, bytes, NULL, created_at, updated_at
FROM card_clips;

INSERT INTO clip_job_engines (job_id, engine, created_at)
SELECT moment_id, engine, created_at FROM card_clip_engines;

DROP TABLE card_clip_engines;
DROP TABLE card_clips;

-- card_clips cascaded from card_moments; a card job is deleted with its moment instead.
CREATE TRIGGER clip_jobs_card_gone AFTER DELETE ON card_moments
BEGIN
    DELETE FROM clip_jobs WHERE job_kind = 'card' AND ref_id = OLD.id;
END;
