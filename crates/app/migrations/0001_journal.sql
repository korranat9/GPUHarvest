-- Each row is a committed virtual-clock transition in the v1 simulator.
CREATE TABLE events (
    revision INTEGER PRIMARY KEY CHECK (revision > 0),
    event_json TEXT NOT NULL
) STRICT;
