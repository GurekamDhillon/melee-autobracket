-- Cards in others' packs (one setting per use, owner Dec 11): whether this account's cards (its
-- player card, move and whiff cards, and any card that shows it, such as a moment) may go into
-- another account's pack. On by default; a card that shows two players needs both to allow it.
-- Set recaps keep their own setting (`recaps_public`).
ALTER TABLE accounts ADD COLUMN card_in_packs INTEGER NOT NULL DEFAULT 1;
