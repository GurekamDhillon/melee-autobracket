-- Engine builds that rendered a moment clip and found it not exact (spec
-- docs/superpowers/specs/2026-12-07-card-inspect-page-design.md: a not_exact clip is retried once
-- whenever the worker's engine build changes). A `none`/`not_exact` job is claimed only by an
-- engine not listed here; a re-queued (changed) moment starts with none. `created_at`: unix seconds.
CREATE TABLE card_clip_engines (
    moment_id  INTEGER NOT NULL REFERENCES card_clips(moment_id) ON DELETE CASCADE,
    engine     TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (moment_id, engine)
);
