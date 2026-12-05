-- A player's stream overlay key (docs/ladder.md, "Stream overlays"): the overlays' URLs carry it
-- in place of the account id, so only the player (who sees it on their own ladder page) can hand
-- them out. 128 random bits as 32 lowercase hex digits, made on first use; rotating replaces it,
-- and the old key stops working at once.
CREATE TABLE overlay_keys (
    account_id INTEGER PRIMARY KEY NOT NULL,
    key        TEXT NOT NULL UNIQUE,
    created_at INTEGER NOT NULL
);
