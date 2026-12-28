-- What a person wants changed at a clip. Nothing is ever deleted here, and each step is made once, so
-- the row says itself who did what and when.
CREATE TABLE notes (
    id          INTEGER PRIMARY KEY,
    -- Made by the page. A note that is sent once more comes with the same one.
    key         TEXT NOT NULL UNIQUE CHECK (length(key) BETWEEN 8 AND 64),
    clip        TEXT NOT NULL,
    -- Of the video that the person has watched.
    fingerprint TEXT,
    -- The place in the video.
    seconds     INTEGER,
    text        TEXT NOT NULL,
    who         TEXT NOT NULL,
    state       TEXT NOT NULL DEFAULT 'sent' CHECK (state IN ('sent', 'taken', 'done')),
    sent        TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    taken       TEXT,
    done        TEXT,
    answer      TEXT
) STRICT;

CREATE INDEX notes_of_a_clip ON notes (clip);
