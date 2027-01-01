-- The phones and computers that get notifications. An address is one browser: when it is turned on
-- by somebody else, it is theirs.
CREATE TABLE devices (
    address TEXT PRIMARY KEY,
    -- The browser's key and its secret, by which only this browser can read what we send.
    key     TEXT NOT NULL,
    secret  TEXT NOT NULL,
    who     TEXT NOT NULL,
    since   TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
) STRICT;

-- What the devices have been told about each clip last (JSON, `cc_core::news::Told`).
CREATE TABLE told (
    clip TEXT PRIMARY KEY,
    what TEXT NOT NULL
) STRICT;

-- One line after the first look: the clips that were whole then are in `told`, and none of them is
-- new.
CREATE TABLE told_begun (one INTEGER PRIMARY KEY CHECK (one = 1)) STRICT;

-- Notifications (JSON, `cc_core::news::News`) that are not sent yet. They are written together with
-- `told`, so a server that ends in between loses none.
CREATE TABLE news (
    id   INTEGER PRIMARY KEY AUTOINCREMENT,
    what TEXT NOT NULL,
    -- Unix time.
    at   INTEGER NOT NULL
) STRICT;
