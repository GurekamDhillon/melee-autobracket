-- Connected moments (spec docs/superpowers/specs/2026-12-12-connected-moments-design.md).
-- `moment_kind`: the shared moment library's kind key of an automatic highlight
-- (stats_engine::moments::Kind::key, e.g. `edgeguard`); NULL for player clips and older rows.
ALTER TABLE highlights ADD COLUMN moment_kind TEXT NULL;
