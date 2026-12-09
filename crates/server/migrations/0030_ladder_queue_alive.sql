-- Queue liveness (src/ladder/queue.rs): a queue entry lives only while its player is seen. The
-- game client's poll sets `client_until` (now + queue_client_alive_secs, or queue_busy_alive_secs
-- after a `busy=1` poll); the web queue page's heartbeat (`POST /ladder/api/presence`) sets
-- `page_until` (now + queue_page_alive_secs). An entry with both in the past is never paired, is
-- not in the "players queued" count, and is dropped by the tick. Rows queued before this
-- migration get one minute to be seen again.
ALTER TABLE ladder_queue ADD COLUMN client_until INTEGER NOT NULL DEFAULT 0;
ALTER TABLE ladder_queue ADD COLUMN page_until INTEGER NOT NULL DEFAULT 0;
UPDATE ladder_queue SET client_until = CAST(strftime('%s', 'now') AS INTEGER) + 60;

-- The website's replay upload (src/ladder/upload.rs `web_upload`): a copy a set's player dropped
-- on the set page. It carries no install signature, so `key_id` is 0 and `web` is 1; such a copy
-- never vouches for the opponent's uid (only a signed copy does).
ALTER TABLE ladder_uploads ADD COLUMN web INTEGER NOT NULL DEFAULT 0;
