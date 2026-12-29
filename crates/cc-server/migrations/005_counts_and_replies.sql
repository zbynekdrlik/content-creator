-- The numbers of a video that is out, once for each day of ours (Europe/Bratislava): the last ones
-- that were read on it. They are of the whole time since it went out, so two days can be compared
-- also where a service says only the present number. Empty is "the service has not said it", not 0.
CREATE TABLE counts (
    clip     TEXT NOT NULL,
    service  TEXT NOT NULL,
    day      TEXT NOT NULL CHECK (day GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]'),
    -- Its id at the service: after another press it is another one.
    video    TEXT NOT NULL,
    -- In UTC.
    read     TEXT NOT NULL,
    views    INTEGER,
    likes    INTEGER,
    comments INTEGER,
    shares   INTEGER,
    -- How long people have watched.
    minutes  INTEGER,
    -- The last day of the service that is in the shares and minutes; those come late.
    until    TEXT,
    PRIMARY KEY (clip, service, day)
) STRICT;

-- An answer to a comment, one row for each press. The page makes the key, so a press that arrives
-- twice is known and sends nothing. Neither text is kept: the words are at the service.
CREATE TABLE replies (
    key     TEXT PRIMARY KEY CHECK (length(key) BETWEEN 8 AND 64),
    clip    TEXT NOT NULL,
    service TEXT NOT NULL,
    comment TEXT NOT NULL,
    who     TEXT NOT NULL,
    at      TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    state   TEXT NOT NULL DEFAULT 'sending'
            CHECK (state IN ('sending', 'sent', 'refused', 'unknown')),
    -- Why it was refused, for the person.
    why     TEXT,
    -- What a person has found at the service when the end was unknown.
    decided TEXT CHECK (decided IN ('there', 'not there'))
) STRICT;

-- While one answer may be out, no other one goes to the same comment.
CREATE UNIQUE INDEX one_open_reply ON replies (service, comment)
WHERE state = 'sending' OR (state = 'unknown' AND decided IS NULL);

CREATE INDEX replies_of_a_clip ON replies (clip, service);

-- Since when the service has said each time that the login for the numbers is not valid any more, in
-- Unix time. One valid answer takes the row away. After 28 days the counts are deleted.
CREATE TABLE revoked (
    service TEXT PRIMARY KEY,
    since   INTEGER NOT NULL
) STRICT;
