-- Staging test data (src/testdata.rs): the rows "seed test data" made, by kind and id, so
-- "remove test data" deletes exactly those and what hangs off them. Kinds: `account`,
-- `player` (a client-only player, by `players` rowid), `event`, `series`, `season`,
-- `ladder_set`. Events a test series makes later and ladder sets between test accounts count
-- as test data too (by their series and their players).
CREATE TABLE test_data (
    kind TEXT NOT NULL,
    id   INTEGER NOT NULL,
    PRIMARY KEY (kind, id)
);
