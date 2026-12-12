-- Skins everywhere, the site's side (design: scratch/skins-everywhere/design.md, interfaces:
-- plan-overview.md incl. the Dec 12 amendment A1). The site keeps a registry of Nucleus skins
-- (approved, pending, rejected), the skin each player used in each ladder game as their client
-- reported it, and one admin default per (character, colour). It stores no skin files: only
-- Nucleus ids, hashes and provenance. All timestamps are unix seconds.

-- One row per skin identity. `skin_key` is the identity: `sha256` (lowercase hex of the main
-- file's bytes) alone, or, for a skin with a partner file (Ice Climbers' Nana, Zelda's Sheik),
-- the hex SHA-256 over the 64 raw bytes `main_sha256 || partner_sha256` (amendment A5), so the same
-- main file with another partner is its own skin. `partner_file`/`partner_sha256` are both null
-- or both set. A Nucleus file re-uploaded under a new hash is a new pending row: approval never
-- carries over.
CREATE TABLE skins (
    id             INTEGER PRIMARY KEY,
    skin_key       TEXT NOT NULL UNIQUE CHECK (length(skin_key) = 64),
    sha256         TEXT NOT NULL CHECK (length(sha256) = 64),
    partner_sha256 TEXT NULL CHECK (partner_sha256 IS NULL OR length(partner_sha256) = 64),
    partner_file   INTEGER NULL,
    nucleus_mod    INTEGER NOT NULL,
    nucleus_file   INTEGER NOT NULL,
    character      INTEGER NOT NULL,
    colour         INTEGER NOT NULL,
    title          TEXT NOT NULL,
    author         TEXT NOT NULL,
    page_url       TEXT NOT NULL,
    csp_url        TEXT NULL,
    state          TEXT NOT NULL CHECK (state IN ('approved', 'pending', 'rejected')),
    seed           INTEGER NOT NULL DEFAULT 0,
    reports        INTEGER NOT NULL DEFAULT 0,
    first_seen_by  INTEGER NULL,
    reviewed_by    INTEGER NULL,
    reviewed_at    INTEGER NULL,
    note           TEXT NULL,
    created_at     INTEGER NOT NULL,
    updated_at     INTEGER NOT NULL,
    CHECK ((partner_sha256 IS NULL) = (partner_file IS NULL))
);
CREATE INDEX skins_state ON skins (state, updated_at);
CREATE INDEX skins_nucleus ON skins (nucleus_mod, nucleus_file);

-- The admin's default skin for a (character, colour): shown when the player's own skin is not
-- shown (retail otherwise). Removed with the skin.
CREATE TABLE skin_defaults (
    character INTEGER NOT NULL,
    colour    INTEGER NOT NULL,
    skin_id   INTEGER NOT NULL REFERENCES skins(id) ON DELETE CASCADE,
    set_by    INTEGER NOT NULL,
    set_at    INTEGER NOT NULL,
    PRIMARY KEY (character, colour)
);

-- What a client said a port wore in a game of a ladder set. `port` is 1-based. `game_id`/`verified`
-- are set only once ingest proves the port carries the reporter's linked connect code. One row per
-- (set, game, port, account): both players may report the same port (one of them is wrong); ingest keeps
-- only the report of the account whose connect code the port carries.
CREATE TABLE skin_reports (
    id         INTEGER PRIMARY KEY,
    account_id INTEGER NOT NULL,
    set_id     INTEGER NOT NULL,
    game_no    INTEGER NOT NULL,
    game_key   TEXT NOT NULL,
    port       INTEGER NOT NULL CHECK (port BETWEEN 1 AND 4),
    skin_id    INTEGER NOT NULL REFERENCES skins(id),
    game_id    INTEGER NULL,
    verified   INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    UNIQUE (set_id, game_no, port, account_id)
);
CREATE INDEX skin_reports_key ON skin_reports (set_id, game_key);
CREATE INDEX skin_reports_game ON skin_reports (game_id);

-- One row per report call, for the per-account rate limit (pruned as it is written).
CREATE TABLE skin_report_calls (
    account_id INTEGER NOT NULL,
    at         INTEGER NOT NULL
);
CREATE INDEX skin_report_calls_by ON skin_report_calls (account_id, at);

-- "Show my skin publicly": its own setting (never part of a master switch), default Off. Only
-- this player's setting gates this player's skin on public surfaces; the opponent in game is
-- not affected.
ALTER TABLE accounts ADD COLUMN skin_public INTEGER NOT NULL DEFAULT 0;

CREATE TABLE skin_meta (
    k TEXT PRIMARY KEY NOT NULL,
    v TEXT NOT NULL
);
-- `list_version` goes up on every change of the approved set.
INSERT INTO skin_meta (k, v) VALUES ('list_version', '0');
