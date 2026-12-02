-- At most one claim per ticket. A claim whose `expires_at` has passed is dead:
-- readers ignore it and the next claim overwrites it.
CREATE TABLE claims (
    ticket_id  INTEGER PRIMARY KEY REFERENCES tickets (id),
    holder     TEXT    NOT NULL,
    claimed_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL
) STRICT;
