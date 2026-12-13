-- Connected moments (spec docs/superpowers/specs/2026-12-12-connected-moments-design.md).
-- `moment_kind`: the shared moment library's kind key of an automatic highlight
-- (stats_engine::moments::Kind::key, e.g. `edgeguard`); NULL for player clips and older rows.
ALTER TABLE highlights ADD COLUMN moment_kind TEXT NULL;

-- The replay collection (Moonwalk uploads). One row per game, by its stored key: HMAC-SHA256
-- under the server's [corpus] key_secret of the identity key (SHA-256 hex of the match id + game
-- number, or of the seed + both connect codes): the same game sent by both players is stored
-- once, and the stored names cannot be matched against guessed codes. `bytes`: the stored slpz's size (the cap counts these).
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

-- Stored games whose files are still to be deleted (their rows are gone): a removed account's
-- games left without an owner (the triggers below). The store deletes the files and the rows
-- here (corpus::store::Store::purge).
CREATE TABLE corpus_purge (
    key TEXT PRIMARY KEY
);

-- A removed account (`sub` becomes "removed:<id>", or the row goes): its ownership rows go, and
-- the games it alone owned are deleted (review M3).
CREATE TRIGGER corpus_owner_removed AFTER UPDATE OF sub ON accounts
WHEN NEW.sub LIKE 'removed:%' AND OLD.sub NOT LIKE 'removed:%'
BEGIN
    INSERT OR IGNORE INTO corpus_purge (key)
        SELECT o.key FROM corpus_owners o
         WHERE o.account_id = NEW.id
           AND NOT EXISTS (SELECT 1 FROM corpus_owners p WHERE p.key = o.key AND p.account_id <> NEW.id);
    DELETE FROM corpus_games WHERE key IN (
        SELECT o.key FROM corpus_owners o
         WHERE o.account_id = NEW.id
           AND NOT EXISTS (SELECT 1 FROM corpus_owners p WHERE p.key = o.key AND p.account_id <> NEW.id));
    DELETE FROM corpus_owners WHERE account_id = NEW.id;
END;

CREATE TRIGGER corpus_owner_deleted AFTER DELETE ON accounts
BEGIN
    INSERT OR IGNORE INTO corpus_purge (key)
        SELECT o.key FROM corpus_owners o
         WHERE o.account_id = OLD.id
           AND NOT EXISTS (SELECT 1 FROM corpus_owners p WHERE p.key = o.key AND p.account_id <> OLD.id);
    DELETE FROM corpus_games WHERE key IN (
        SELECT o.key FROM corpus_owners o
         WHERE o.account_id = OLD.id
           AND NOT EXISTS (SELECT 1 FROM corpus_owners p WHERE p.key = o.key AND p.account_id <> OLD.id));
    DELETE FROM corpus_owners WHERE account_id = OLD.id;
END;
