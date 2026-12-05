-- Set recaps are public by default (docs/ladder.md): an account can opt out, which hides the
-- public recap of every set it played from everyone but the set's two players.
ALTER TABLE accounts ADD COLUMN recaps_public INTEGER NOT NULL DEFAULT 1;
