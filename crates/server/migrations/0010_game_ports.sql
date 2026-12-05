-- The replay port each side played, so a game's win% series (P(lower port wins)) can be
-- oriented to either player. NULL for games stored before this column existed.
ALTER TABLE ladder_games ADD COLUMN port_a INTEGER NULL;
ALTER TABLE ladder_games ADD COLUMN port_b INTEGER NULL;
