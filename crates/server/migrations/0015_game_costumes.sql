-- The costume each side played (Game Start's costume index, 0 the default colour), so pages
-- with character art show the costume played. NULL for games stored before this column existed.
ALTER TABLE ladder_games ADD COLUMN costume_a INTEGER NULL;
ALTER TABLE ladder_games ADD COLUMN costume_b INTEGER NULL;
