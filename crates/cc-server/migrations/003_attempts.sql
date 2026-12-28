-- Every press is an attempt with its own number, counted for each clip and service. Whoever writes a
-- result names the attempt, so that an answer about an old one never lands on a newer one.
ALTER TABLE posts ADD COLUMN attempt INTEGER NOT NULL DEFAULT 0;
-- Unix time when a person said that it is published.
ALTER TABLE posts ADD COLUMN decided INTEGER;
-- Nothing in the lines from before: they had no number.
ALTER TABLE audit ADD COLUMN attempt INTEGER;
