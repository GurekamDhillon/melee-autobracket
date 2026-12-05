-- The rated quick-queue ladder (docs/ladder.md). Players are web accounts; games are followed
-- through Slippi Launcher broadcasts. All timestamps are unix seconds.

-- Discord user ids of the members of the ladder's Discord server, as last synced by the bot.
CREATE TABLE ladder_members (
    discord_id TEXT PRIMARY KEY NOT NULL,
    synced_at  INTEGER NOT NULL
);

-- An account's Slippi connect code. `slippi_uid` is set when the code's ownership is proven: the
-- first broadcast from the code whose broadcaster uid matches the uid in the game's own Game
-- Start (or, for replays without uids, whose broadcast name is the code).
CREATE TABLE ladder_links (
    account_id  INTEGER PRIMARY KEY NOT NULL,
    code        TEXT NOT NULL UNIQUE,
    slippi_uid  TEXT NULL UNIQUE,
    linked_at   INTEGER NOT NULL,
    verified_at INTEGER NULL
);

CREATE TABLE ladder_seasons (
    id         INTEGER PRIMARY KEY,
    name       TEXT NOT NULL,
    started_at INTEGER NOT NULL,
    ended_at   INTEGER NULL
);

-- Glicko-2 per account and season. `rated_at` is when rd was last brought up to date.
CREATE TABLE ladder_ratings (
    account_id INTEGER NOT NULL,
    season_id  INTEGER NOT NULL,
    rating     REAL NOT NULL,
    rd         REAL NOT NULL,
    vol        REAL NOT NULL,
    sets       INTEGER NOT NULL DEFAULT 0,
    wins       INTEGER NOT NULL DEFAULT 0,
    losses     INTEGER NOT NULL DEFAULT 0,
    rated_at   INTEGER NOT NULL,
    PRIMARY KEY (account_id, season_id)
);

CREATE TABLE ladder_queue (
    account_id INTEGER PRIMARY KEY NOT NULL,
    joined_at  INTEGER NOT NULL
);

-- Queue bans after a no-show. `strikes` counts no-shows (reset after a quiet month); each
-- one doubles the ban.
CREATE TABLE ladder_cooldowns (
    account_id INTEGER PRIMARY KEY NOT NULL,
    until      INTEGER NOT NULL,
    reason     TEXT NOT NULL,
    strikes    INTEGER NOT NULL DEFAULT 1,
    last_at    INTEGER NOT NULL DEFAULT 0
);

-- A set between two accounts, side a and side b. `reason` says why a set ended the way it did.
CREATE TABLE ladder_sets (
    id               INTEGER PRIMARY KEY,
    season_id        INTEGER NOT NULL,
    a                INTEGER NOT NULL,
    b                INTEGER NOT NULL,
    code_a           TEXT NOT NULL,
    code_b           TEXT NOT NULL,
    best_of          INTEGER NOT NULL,
    state            TEXT NOT NULL CHECK (state IN ('active', 'done', 'void', 'disputed')),
    wins_a           INTEGER NOT NULL DEFAULT 0,
    wins_b           INTEGER NOT NULL DEFAULT 0,
    winner           INTEGER NULL,
    reason           TEXT NULL,
    created_at       INTEGER NOT NULL,
    last_activity_at INTEGER NOT NULL,
    ended_at         INTEGER NULL
);
CREATE INDEX ladder_sets_a ON ladder_sets (a, created_at);
CREATE INDEX ladder_sets_b ON ladder_sets (b, created_at);
CREATE INDEX ladder_sets_state ON ladder_sets (state);

-- One game of a set. The ladder Launcher watches ONE of the two players' broadcasts at a time
-- (two watched broadcasts of one game clash in one file), so a game usually has one copy:
-- `seen_a`/`seen_b` say whose stream delivered it, `seen_other` a copy from an unknown stream.
-- `other_present`: the other player was broadcasting when it arrived. `game_key` matches
-- copies: the online match id and game number, else the Game Start seed and setup.
CREATE TABLE ladder_games (
    id            INTEGER PRIMARY KEY,
    set_id        INTEGER NOT NULL,
    game_key      TEXT NOT NULL,
    game_no       INTEGER NULL,
    state         TEXT NOT NULL CHECK (state IN ('pending', 'counted', 'excluded', 'disputed')),
    reason        TEXT NULL,
    seen_a        INTEGER NOT NULL DEFAULT 0,
    seen_b        INTEGER NOT NULL DEFAULT 0,
    seen_other    INTEGER NOT NULL DEFAULT 0,
    other_present INTEGER NOT NULL DEFAULT 0,
    first_seen_at INTEGER NOT NULL,
    stage         INTEGER NOT NULL,
    char_a        INTEGER NOT NULL,
    char_b        INTEGER NOT NULL,
    winner_side   INTEGER NULL,
    stocks_a      INTEGER NULL,
    stocks_b      INTEGER NULL,
    end_method    INTEGER NULL,
    last_frame    INTEGER NOT NULL,
    client        TEXT NOT NULL,
    replay_sha256 TEXT NOT NULL,
    UNIQUE (set_id, game_key)
);

CREATE TABLE ladder_rating_history (
    id            INTEGER PRIMARY KEY,
    account_id    INTEGER NOT NULL,
    season_id     INTEGER NOT NULL,
    set_id        INTEGER NOT NULL,
    rating_before REAL NOT NULL,
    rd_before     REAL NOT NULL,
    rating_after  REAL NOT NULL,
    rd_after      REAL NOT NULL,
    at            INTEGER NOT NULL
);
CREATE INDEX ladder_rating_history_account ON ladder_rating_history (account_id, at);

-- Discord result posts, sent by the poster task.
CREATE TABLE ladder_posts (
    id         INTEGER PRIMARY KEY,
    body       TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    sent_at    INTEGER NULL,
    attempts   INTEGER NOT NULL DEFAULT 0
);
