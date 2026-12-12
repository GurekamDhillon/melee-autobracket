-- Portrait jobs for the GPU box (skins everywhere, the site's side). One row per approved skin: the
-- box renders the skin's CSS portrait and stock icon (CSProject in headless Blender) and uploads them.
-- A separate table, not a `clip_jobs` kind: SQLite cannot widen `clip_jobs.job_kind`'s CHECK without
-- rebuilding a table Highlights owns. To the worker it is still a render-queue job kind
-- (`job_kind: "portrait"`), with the same `cw_` worker key, lease and heartbeat as clips.
-- `state`: queued, rendering (leased: `claimed_by`/`claimed_at`), ready (both pictures stored) or
-- none (will not be rendered: `reason` 'mesh_tier' or 'failed'; pages use the Nucleus preview).
CREATE TABLE skin_portrait_jobs (
    id          INTEGER PRIMARY KEY,
    skin_id     INTEGER NOT NULL UNIQUE REFERENCES skins(id) ON DELETE CASCADE,
    state       TEXT NOT NULL CHECK (state IN ('queued', 'rendering', 'ready', 'none')),
    reason      TEXT NULL,
    attempts    INTEGER NOT NULL DEFAULT 0,
    tool        TEXT NULL,
    claimed_by  INTEGER NULL,
    claimed_at  INTEGER NULL,
    css_sha256  TEXT NULL,
    stock_sha256 TEXT NULL,
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL
);
CREATE INDEX skin_portrait_jobs_work ON skin_portrait_jobs (state, claimed_at);
