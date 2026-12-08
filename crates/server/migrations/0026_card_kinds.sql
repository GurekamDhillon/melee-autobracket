-- Card kinds (docs/superpowers/specs/2026-12-07-move-cards-design.md, part 4): the collection
-- holds move, whiff and moment cards beside the player cards, and pity is counted per account.

-- `card_kind`: a player card (`card_ref` ''), a move or whiff card (`card_ref`
-- '<character>/<move>', or '<character>/<move>/<variant>' for the bare or effect-only
-- silhouette), or a moment card (`card_ref` the moment's id). Every old row is a player card.
CREATE TABLE card_collection_new (
    account_id    INTEGER NOT NULL,
    card_kind     TEXT NOT NULL DEFAULT 'player' CHECK (card_kind IN ('player', 'move', 'whiff', 'moment')),
    card_account  INTEGER NOT NULL,
    season_id     INTEGER NOT NULL,
    card_ref      TEXT NOT NULL DEFAULT '',
    count         INTEGER NOT NULL,
    rarity        TEXT NOT NULL CHECK (rarity IN ('common', 'rare', 'ultra', 'secret')),
    foil          INTEGER NOT NULL DEFAULT 0,
    first_at      INTEGER NOT NULL,
    last_at       INTEGER NOT NULL,
    PRIMARY KEY (account_id, card_kind, card_account, season_id, card_ref)
);
INSERT INTO card_collection_new (account_id, card_account, season_id, count, rarity, foil, first_at, last_at)
    SELECT account_id, card_account, season_id, count, rarity, foil, first_at, last_at FROM card_collection;
DROP TABLE card_collection;
ALTER TABLE card_collection_new RENAME TO card_collection;

-- How many of the account's packs in a row had no ultra-or-better card (counted at grant; 0
-- after a pack with one). At 10 the next pack's last move slot is an ultra or better.
CREATE TABLE pack_pity (
    account_id   INTEGER PRIMARY KEY,
    since_ultra  INTEGER NOT NULL
);
