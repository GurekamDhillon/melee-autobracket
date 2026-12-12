-- No broadcast, no pairing (src/ladder/queue.rs, `[ladder] require_broadcast_to_pair`): a player who
-- joined from the website's queue page (stock Slippi: Launcher broadcast) is paired only while
-- their broadcast is live. `web` marks such an entry (cleared by any sighting of our game client,
-- which reports directly and never waits); `wait_since` is when the entry started waiting for a
-- broadcast (NULL while broadcasting), for `broadcast_wait_secs`. The set keeps each side's `web`
-- so a dropped pairing re-queues it as it was.
ALTER TABLE ladder_queue ADD COLUMN web INTEGER NOT NULL DEFAULT 0;
ALTER TABLE ladder_queue ADD COLUMN wait_since INTEGER;
ALTER TABLE ladder_sets ADD COLUMN web_a INTEGER NOT NULL DEFAULT 0;
ALTER TABLE ladder_sets ADD COLUMN web_b INTEGER NOT NULL DEFAULT 0;
