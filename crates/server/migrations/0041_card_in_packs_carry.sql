-- Cards in others' packs: an account that kept its set recaps private (`recaps_public` = 0)
-- also kept its move and whiff cards out of others' packs until 0040 moved that use to its own
-- setting (`card_in_packs`, on by default). Such an account keeps its cards out until it says
-- otherwise, rather than being switched on by the migration.
UPDATE accounts SET card_in_packs = 0 WHERE recaps_public = 0;
