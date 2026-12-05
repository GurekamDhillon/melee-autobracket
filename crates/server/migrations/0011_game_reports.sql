-- A player in a set flags one of its games for an organiser to check (docs/ladder.md). A
-- report changes nothing by itself. One open report per player per game; once resolved, the
-- same player may report the game again. Timestamps are unix seconds.
CREATE TABLE game_reports (
    id          INTEGER PRIMARY KEY,
    game_id     INTEGER NOT NULL,
    account_id  INTEGER NOT NULL,
    created_at  INTEGER NOT NULL,
    resolved_at INTEGER NULL
);
CREATE UNIQUE INDEX game_reports_open ON game_reports (game_id, account_id)
    WHERE resolved_at IS NULL;
