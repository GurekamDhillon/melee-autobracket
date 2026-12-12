-- Admin-only: the automatic highlight picker skips any set where either account has this on
-- (bot and test-like accounts). No setting in any UI; set by hand.
ALTER TABLE accounts ADD COLUMN hl_auto_off INTEGER NOT NULL DEFAULT 0;
