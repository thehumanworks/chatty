-- Fixed-width big-endian bytes preserve the protocol's unsigned ordering.
CREATE TABLE channels (
    channel TEXT PRIMARY KEY CHECK (channel <> ''),
    floor BLOB NOT NULL DEFAULT (zeroblob(8)) CHECK (length(floor) = 8),
    tail BLOB NOT NULL DEFAULT (zeroblob(8)) CHECK (length(tail) = 8),
    CHECK (floor <= tail)
) STRICT, WITHOUT ROWID;

CREATE TABLE publications (
    channel TEXT NOT NULL REFERENCES channels(channel),
    seq BLOB NOT NULL CHECK (length(seq) = 8 AND seq > zeroblob(8)),
    author TEXT NOT NULL CHECK (author <> ''),
    key TEXT NOT NULL CHECK (key <> ''),
    kind TEXT NOT NULL CHECK (kind IN ('note', 'work')),
    body TEXT NOT NULL,
    PRIMARY KEY (channel, seq),
    UNIQUE (channel, author, key)
) STRICT, WITHOUT ROWID;

CREATE TABLE subscriptions (
    channel TEXT NOT NULL REFERENCES channels(channel),
    reader TEXT NOT NULL CHECK (reader <> ''),
    cursor BLOB NOT NULL CHECK (length(cursor) = 8),
    PRIMARY KEY (channel, reader)
) STRICT, WITHOUT ROWID;

PRAGMA user_version = 1;
