-- The between-games wait (src/ladder/ingest.rs `settle`; owner Dec 6): a game lost to a disconnect
-- leaves the set waiting up to `rejoin_secs` for the player who dropped (`rejoin_side`, 0 = a,
-- 1 = b) to come back for the next game. `rejoin_by` is the deadline (NULL: no wait on), cleared
-- when the players are back together (`POST /ladder/api/sets/{id}/back`) or a later game counts;
-- past it the set is forfeited by the side that dropped. `rejoin_game` is the dropped game, so a
-- wait is armed once per drop.
ALTER TABLE ladder_sets ADD COLUMN rejoin_by INTEGER NULL;
ALTER TABLE ladder_sets ADD COLUMN rejoin_side INTEGER NULL;
ALTER TABLE ladder_sets ADD COLUMN rejoin_game INTEGER NULL;
