-- Site settings an organiser changes on the admin page without a restart, one JSON value per
-- key. `ruleset`: the ruleset new events get (absent: the config file's `ruleset`).
CREATE TABLE settings (
    key        TEXT PRIMARY KEY NOT NULL,
    value      TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);
