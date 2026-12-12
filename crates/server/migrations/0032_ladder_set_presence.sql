-- Presence in a set (src/ladder/queue.rs `tick`): when each side of an active ladder set was last
-- seen (unix seconds; 0 = not since the set started): their game client's poll or live push,
-- their queue page's heartbeat, their broadcast, their upload. A side gone for
-- `[ladder] left_set_secs` while the other stays forfeits the set ("forfeit: left the set"); both
-- gone for `abandoned_set_secs` voids it (no rating change, no strike).
ALTER TABLE ladder_sets ADD COLUMN alive_a INTEGER NOT NULL DEFAULT 0;
ALTER TABLE ladder_sets ADD COLUMN alive_b INTEGER NOT NULL DEFAULT 0;
-- Sets in play when this runs get a fresh window: nobody was watched for presence before.
UPDATE ladder_sets SET alive_a = CAST(strftime('%s', 'now') AS INTEGER), alive_b = CAST(strftime('%s', 'now') AS INTEGER)
    WHERE state = 'active';
