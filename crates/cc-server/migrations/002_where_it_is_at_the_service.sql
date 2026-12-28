-- The number or address of the video at the service, written down before it can be seen by others.
-- It may hold a session, so it is never shown, logged or put into the audit.
ALTER TABLE posts ADD COLUMN place TEXT;
-- Unix time when the result became unknown.
ALTER TABLE posts ADD COLUMN since INTEGER;
-- 1 when a person said that it is published, not the service.
ALTER TABLE posts ADD COLUMN by_hand INTEGER NOT NULL DEFAULT 0;
