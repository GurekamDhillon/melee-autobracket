-- The game's direct report (ladder/upload.rs): per-install signing keys, upload nonces, each
-- uploaded copy, and what a game's uploads say. All timestamps are unix seconds.

-- One Ed25519 public key per game install, registered by the signed-in account (bearer token).
-- `revoked_at` set: the key signs nothing any more (sign-out, or removed from the key list).
CREATE TABLE ladder_client_keys (
    id           INTEGER PRIMARY KEY,
    account_id   INTEGER NOT NULL,
    -- 32 bytes, lowercase hex
    public_key   TEXT NOT NULL UNIQUE,
    label        TEXT NOT NULL DEFAULT '',
    created_at   INTEGER NOT NULL,
    last_used_at INTEGER NULL,
    revoked_at   INTEGER NULL
);
CREATE INDEX ladder_client_keys_account ON ladder_client_keys (account_id);

-- Every upload's nonce, per key, kept past the allowed clock skew (a replayed request is refused).
CREATE TABLE ladder_upload_nonces (
    key_id  INTEGER NOT NULL,
    nonce   TEXT NOT NULL,
    seen_at INTEGER NOT NULL,
    PRIMARY KEY (key_id, nonce)
);

-- One signed copy of a game from a player's client. `own_uid`: the uploader's port uid in the
-- replay's Game Start; `opp_uid` / `opp_code`: the opponent as the uploader's client saw them in
-- Slippi's matchmaking (signed). `end_kind`: 'game' (finished), 'left' (the opponent
-- disconnected), 'desync' (a hard desync ended it).
CREATE TABLE ladder_uploads (
    id             INTEGER PRIMARY KEY,
    game_id        INTEGER NOT NULL,
    set_id         INTEGER NOT NULL,
    side           INTEGER NOT NULL CHECK (side IN (0, 1)),
    account_id     INTEGER NOT NULL,
    key_id         INTEGER NOT NULL,
    client_game_no INTEGER NOT NULL,
    replay_sha256  TEXT NOT NULL,
    own_uid        TEXT NOT NULL,
    opp_uid        TEXT NOT NULL,
    opp_code       TEXT NOT NULL,
    end_kind       TEXT NOT NULL CHECK (end_kind IN ('game', 'left', 'desync')),
    trace_sha256   TEXT NULL,
    created_at     INTEGER NOT NULL,
    UNIQUE (game_id, side)
);
CREATE INDEX ladder_uploads_set ON ladder_uploads (set_id);

-- A game's uploaded copies (next to seen_a / seen_b, the broadcasts).
ALTER TABLE ladder_games ADD COLUMN uploaded_a INTEGER NOT NULL DEFAULT 0;
ALTER TABLE ladder_games ADD COLUMN uploaded_b INTEGER NOT NULL DEFAULT 0;
-- 'game', 'left' (a disconnect: `left_side` left and loses the game) or 'desync'.
ALTER TABLE ladder_games ADD COLUMN end_kind TEXT NOT NULL DEFAULT 'game';
ALTER TABLE ladder_games ADD COLUMN left_side INTEGER NULL;
-- 1 while every copy of a pending game comes from an uploader whose uid is not proven yet.
ALTER TABLE ladder_games ADD COLUMN held INTEGER NOT NULL DEFAULT 0;
-- When the opponent confirmed a lone upload on the site.
ALTER TABLE ladder_games ADD COLUMN confirmed_at INTEGER NULL;
-- The re-simulation: 1 when it is wanted (a disagreement, a dispute, or the random sample);
-- `verify` the verifier's answer (`match`, `diverged ...`, `early-end ...`, `crashed ...`,
-- `unavailable ...`, `skipped`).
ALTER TABLE ladder_games ADD COLUMN verify_wanted INTEGER NOT NULL DEFAULT 0;
ALTER TABLE ladder_games ADD COLUMN verify TEXT NULL;
