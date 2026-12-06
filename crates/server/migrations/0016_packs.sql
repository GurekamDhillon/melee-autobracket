-- Card packs (src/packs.rs): what each ladder account was granted, and the cards it owns once a
-- pack is opened. All timestamps are unix seconds.

-- One pack for one account. `kind`: an event pack (after an event the account entered), a
-- season pack (at a season's end) or a collection pack (weekly). `source_id` is the event's
-- id, the season's id, or the ISO week's Monday (unix seconds, UTC). One pack per account,
-- kind and source, so every grant is idempotent. `contents_json` is the snapshot taken at the
-- grant: `[{"account", "season", "rarity", "foil"}]`, in the order the cards were chosen.
CREATE TABLE pack_grants (
    id            INTEGER PRIMARY KEY,
    account_id    INTEGER NOT NULL,
    kind          TEXT NOT NULL CHECK (kind IN ('event', 'season', 'collection')),
    source_id     INTEGER NOT NULL,
    granted_at    INTEGER NOT NULL,
    opened_at     INTEGER NULL,
    contents_json TEXT NOT NULL,
    UNIQUE (account_id, kind, source_id)
);
CREATE INDEX pack_grants_unopened ON pack_grants (account_id, opened_at);

-- The cards an account owns: `card_account`'s card of `season_id`, `count` copies (one per
-- opened pack that held it). `rarity` and `foil` are the best copy's.
CREATE TABLE card_collection (
    account_id    INTEGER NOT NULL,
    card_account  INTEGER NOT NULL,
    season_id     INTEGER NOT NULL,
    count         INTEGER NOT NULL,
    rarity        TEXT NOT NULL CHECK (rarity IN ('common', 'rare', 'ultra', 'secret')),
    foil          INTEGER NOT NULL DEFAULT 0,
    first_at      INTEGER NOT NULL,
    last_at       INTEGER NOT NULL,
    PRIMARY KEY (account_id, card_account, season_id)
);
