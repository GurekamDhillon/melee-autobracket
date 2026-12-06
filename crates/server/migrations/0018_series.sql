-- Event series and check-in (the organiser page, /admin/). All timestamps are unix seconds.

-- A series is a template: each of its events is made from it, the next one as soon as the
-- previous one ends (complete or cancelled). `name_pattern` names each event, `{n}` replaced by
-- `next_n` (then counted up). The start: `cadence` 'daily', 'weekly' (on `weekday`, 0 = Monday)
-- or 'monthly' (on `monthday`, 1 to 28), every `every` of them, at `time_mins` minutes after
-- midnight in the IANA zone `tz`. `best_of` NULL: the site ruleset's. `paused_at` set: no new
-- event is made.
CREATE TABLE event_series (
    id           INTEGER PRIMARY KEY,
    name_pattern TEXT NOT NULL,
    format       TEXT NOT NULL,
    best_of      INTEGER NULL,
    cadence      TEXT NOT NULL CHECK (cadence IN ('daily', 'weekly', 'monthly')),
    every        INTEGER NOT NULL DEFAULT 1,
    weekday      INTEGER NULL,
    monthday     INTEGER NULL,
    time_mins    INTEGER NOT NULL,
    tz           TEXT NOT NULL,
    checkin_mins INTEGER NOT NULL DEFAULT 30,
    description  TEXT NULL,
    next_n       INTEGER NOT NULL DEFAULT 1,
    paused_at    INTEGER NULL,
    created_at   INTEGER NOT NULL
);

-- Events gain the state 'cancelled' (SQLite cannot change a CHECK in place, so the table is
-- rebuilt with every row kept), the series an event came from, and check-in:
-- `checkin_mins` NULL for an event without check-in (every event made before this, and the
-- signed API's); otherwise check-in opens that many minutes before `starts_at` and closes at
-- `starts_at`, when entrants who did not check in are dropped and the bracket is drawn.
-- `signup_posted_at` / `checkin_posted_at`: when "signups open" / "check-in open" was announced.
CREATE TABLE events_new (
    id                INTEGER PRIMARY KEY,
    name              TEXT NOT NULL,
    format            TEXT NOT NULL,
    ruleset_json      TEXT NOT NULL,
    state             TEXT NOT NULL CHECK (state IN ('signup', 'running', 'complete', 'cancelled')),
    bracket_json      TEXT NULL,
    created_at        INTEGER NOT NULL,
    starts_at         INTEGER NULL,
    description       TEXT NULL,
    series_id         INTEGER NULL,
    checkin_mins      INTEGER NULL,
    signup_posted_at  INTEGER NULL,
    checkin_posted_at INTEGER NULL
);
INSERT INTO events_new (id, name, format, ruleset_json, state, bracket_json, created_at, starts_at, description)
    SELECT id, name, format, ruleset_json, state, bracket_json, created_at, starts_at, description FROM events;
DROP TABLE events;
ALTER TABLE events_new RENAME TO events;
CREATE INDEX events_series ON events (series_id) WHERE series_id IS NOT NULL;

-- When an entrant checked in; NULL until they do.
ALTER TABLE entrants ADD COLUMN checked_in_at INTEGER NULL;
