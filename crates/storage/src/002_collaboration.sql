-- Only the trusted host can add routing metadata to a committed note.
-- A plain note, even one containing a serialized tool call, is not a peer event.
CREATE TABLE memberships (
    channel TEXT NOT NULL,
    reader TEXT NOT NULL,
    joined_after BLOB NOT NULL CHECK (length(joined_after) = 8),
    PRIMARY KEY (channel, reader),
    FOREIGN KEY (channel, reader) REFERENCES subscriptions(channel, reader)
) STRICT, WITHOUT ROWID;

CREATE TABLE agent_posts (
    channel TEXT NOT NULL,
    seq BLOB NOT NULL,
    route TEXT NOT NULL CHECK (json_valid(route)),
    parent BLOB CHECK (parent IS NULL OR (length(parent) = 8 AND parent < seq)),
    replies_left INTEGER NOT NULL CHECK (replies_left BETWEEN 0 AND 255),
    PRIMARY KEY (channel, seq),
    FOREIGN KEY (channel, seq) REFERENCES publications(channel, seq),
    FOREIGN KEY (channel, parent) REFERENCES agent_posts(channel, seq)
) STRICT, WITHOUT ROWID;

-- Each successful open invalidates outstanding tokens from previous runs.
CREATE TABLE board_epoch (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    epoch INTEGER NOT NULL CHECK (epoch >= 0)
) STRICT;

INSERT INTO board_epoch VALUES (1, 0);
PRAGMA user_version = 2;
