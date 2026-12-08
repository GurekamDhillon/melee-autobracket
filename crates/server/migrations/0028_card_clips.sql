-- Clips of moment cards (docs/superpowers/specs/2026-12-07-card-inspect-page-design.md): one job per
-- moment card, rendered by a clip worker from the game's replay. All timestamps are unix seconds.
-- The card key is (card_kind 'moment', card_account, season_id, card_ref = moment_id).
-- `event_frame`/`game_id`/`side`: the moment's when queued (a change re-queues). `from_frame`..`to_frame`:
-- Slippi frames, NULL until the sweep reads the replay. `reason` (state none): no_replay, not_exact, failed.
-- `engine`: the worker build that rendered it or last failed it.
CREATE TABLE card_clips (
    moment_id    INTEGER PRIMARY KEY REFERENCES card_moments(id) ON DELETE CASCADE,
    card_account INTEGER NOT NULL,
    season_id    INTEGER NOT NULL,
    game_id      INTEGER NOT NULL,
    side         INTEGER NOT NULL,
    event_frame  INTEGER NOT NULL,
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
    created_at   INTEGER NOT NULL,
    updated_at   INTEGER NOT NULL
);
CREATE INDEX card_clips_work ON card_clips (state, season_id, moment_id);
CREATE INDEX card_clips_worker ON card_clips (claimed_by, state, updated_at);

-- Clip render workers' keys (`autobracket admin clips key add`): a bearer secret shown once, kept as
-- its SHA-256. Never an organiser key.
CREATE TABLE clip_worker_keys (
    id           INTEGER PRIMARY KEY,
    label        TEXT NOT NULL,
    key_sha256   TEXT NOT NULL UNIQUE,
    created_at   INTEGER NOT NULL,
    last_used_at INTEGER NULL,
    revoked_at   INTEGER NULL,
    -- what the worker advertised on its last claim or heartbeat
    caps         TEXT NOT NULL DEFAULT '[]',
    slots        INTEGER NOT NULL DEFAULT 0,
    engine       TEXT NULL,
    last_heartbeat_at INTEGER NULL,
    -- finished uploads, for jobs/min: (ready count in the last 10 min) / 10, from card_clips
    done_total   INTEGER NOT NULL DEFAULT 0
);
