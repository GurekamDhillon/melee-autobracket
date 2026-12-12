-- Presence in a set (src/ladder/queue.rs `tick`): when each side of an active ladder set was last
-- seen (unix seconds; 0 = not since the set started): their game client's poll or live push,
-- their queue page's heartbeat, their broadcast, their upload. A side gone for
-- `[ladder] left_set_secs` while the other stays forfeits the set ("forfeit: left the set", by
-- client sightings `client_a`/`client_b` only, see queue.rs `left`); both
-- gone for `abandoned_set_secs` voids it (no rating change, no strike).
ALTER TABLE ladder_sets ADD COLUMN alive_a INTEGER NOT NULL DEFAULT 0;
ALTER TABLE ladder_sets ADD COLUMN alive_b INTEGER NOT NULL DEFAULT 0;
-- The game client's own sightings only (its polls and signed uploads): the left-set forfeit counts
-- nothing else, so a page heartbeat or a broadcast never makes the opponent of a player who is
-- mid-fight (the client does not poll then) look present.
ALTER TABLE ladder_sets ADD COLUMN client_a INTEGER NOT NULL DEFAULT 0;
ALTER TABLE ladder_sets ADD COLUMN client_b INTEGER NOT NULL DEFAULT 0;
-- Sets in play when this runs get a fresh window: nobody was watched for presence before.
-- (client_a/client_b stay 0: the left-set rule waits for a real client poll on the other side.)
UPDATE ladder_sets SET alive_a = CAST(strftime('%s', 'now') AS INTEGER), alive_b = CAST(strftime('%s', 'now') AS INTEGER)
    WHERE state = 'active';
