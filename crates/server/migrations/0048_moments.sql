-- Connected moments (spec docs/superpowers/specs/2026-12-12-connected-moments-design.md).
-- `moment_kind`: the shared moment library's kind key of an automatic highlight
-- (stats_engine::moments::Kind::key, e.g. `edgeguard`); NULL for player clips and older rows.
ALTER TABLE highlights ADD COLUMN moment_kind TEXT NULL;

-- The replay collection (Moonwalk uploads). One row per game, by its identity key (SHA-256 hex
-- of the match id + game number, or of the seed + both connect codes): the same game sent by
-- both players is stored once. `bytes`: the stored slpz's size (the cap counts these).
-- `bucket`: the coarse skill bucket written into the anonymised file. No name, code or uid.
CREATE TABLE corpus_games (
    key       TEXT PRIMARY KEY,
    bytes     INTEGER NOT NULL,
    bucket    TEXT NOT NULL,
    stored_at INTEGER NOT NULL
);

-- Signed-in uploads, so a player's games can be deleted on request. Signed-out uploads have no
-- row and cannot be linked to anyone (owner, Dec 12).
CREATE TABLE corpus_owners (
    account_id INTEGER NOT NULL,
    key        TEXT NOT NULL,
    PRIMARY KEY (account_id, key)
);

-- "Save my replays" (owner, Dec 12): one switch for every source (Moonwalk uploads, ladder and
-- bracket replays used to improve rankings). Default on.
ALTER TABLE accounts ADD COLUMN save_replays INTEGER NOT NULL DEFAULT 1;
