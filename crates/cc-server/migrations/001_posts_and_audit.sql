-- A clip on one service. There is no row until somebody saves or publishes: until then the text is
-- the proposal of clip.json.
CREATE TABLE posts (
    clip    TEXT NOT NULL,
    service TEXT NOT NULL,
    state   TEXT NOT NULL,
    title   TEXT NOT NULL,
    text    TEXT NOT NULL,
    link    TEXT,
    note    TEXT,
    answer  TEXT,
    PRIMARY KEY (clip, service)
) STRICT;

-- Who did what and when, with the text of that moment and the answer of the service.
CREATE TABLE audit (
    id      INTEGER PRIMARY KEY,
    at      TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    who     TEXT NOT NULL,
    clip    TEXT NOT NULL,
    service TEXT NOT NULL,
    what    TEXT NOT NULL,
    title   TEXT NOT NULL,
    text    TEXT NOT NULL,
    answer  TEXT
) STRICT;

CREATE TRIGGER audit_is_not_changed BEFORE UPDATE ON audit
BEGIN SELECT RAISE(ABORT, 'the audit is only added to'); END;
CREATE TRIGGER audit_is_not_deleted BEFORE DELETE ON audit
BEGIN SELECT RAISE(ABORT, 'the audit is only added to'); END;
