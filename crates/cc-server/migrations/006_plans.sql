-- The last plan of a clip on one service. Making or moving one puts a new row in the place of the
-- old one, with a number that was never used before, so whoever still means the old one is refused.
-- What happened with the ones before is in the audit.
CREATE TABLE plans (
    number      INTEGER PRIMARY KEY AUTOINCREMENT,
    clip        TEXT NOT NULL,
    service     TEXT NOT NULL,
    -- Unix time.
    at          INTEGER NOT NULL,
    who         TEXT NOT NULL,
    -- The video and the text that the person has seen: nothing else goes out.
    fingerprint TEXT NOT NULL,
    title       TEXT NOT NULL,
    text        TEXT NOT NULL,
    -- Who will see the video, as the person was told.
    visibility  TEXT NOT NULL CHECK (visibility IN ('public', 'unlisted', 'private')),
    -- The last note of the clip when the plan was made. An open one that is newer stops the plan.
    after_note  INTEGER NOT NULL,
    state       TEXT NOT NULL DEFAULT 'waiting'
                CHECK (state IN ('waiting', 'begun', 'missed', 'cancelled')),
    -- Why nothing went out, for the person.
    why         TEXT,
    -- Unix time when it did not wait any more.
    ended       INTEGER,
    -- The attempt that it has begun, or the last one before it was missed.
    attempt     INTEGER,
    CHECK ((state = 'waiting') = (ended IS NULL)),
    UNIQUE (clip, service)
) STRICT;

CREATE INDEX plans_that_wait ON plans (at) WHERE state = 'waiting';
