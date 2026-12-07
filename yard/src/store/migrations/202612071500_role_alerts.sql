-- The alerts a role acts on (docs/design/console-api.md, Amendment 15):
-- one row per alert `yardd` raised for one of the five causes. `post` is
-- the role's alert, the root of a topic of `yardd` and the role; NULL when
-- the owner got the card at once. `owner` is the owner's card, made at
-- most once per row: at once, handed on by `handed_by`, or after the role
-- went quiet. `card` is the owner's card as JSON, written when the alert
-- was raised. `ended_at` is set when the cause ends, or when the role
-- closes an alert whose end `yardd` cannot see. `closed_by` is the role
-- that closed it then; a failed-activation alert it closed still blocks
-- that role's start until the activation is restarted.
CREATE TABLE role_alerts (
    id        INTEGER PRIMARY KEY,
    kind      TEXT    NOT NULL,
    key       TEXT    NOT NULL,
    role      TEXT    NOT NULL,
    ticket    INTEGER,
    post      INTEGER,
    owner     INTEGER,
    handed_by TEXT,
    card      TEXT    NOT NULL,
    at        INTEGER NOT NULL,
    ended_at  INTEGER,
    closed_by TEXT
) STRICT;
CREATE INDEX role_alerts_key ON role_alerts (key);

-- Each `yard wait --for <name>` call (docs/design/parks.md, section 4): who
-- it waited for, the address it came from (NULL for the service's own
-- socket), and when it opened and returned. A name is connected while a
-- call is open and for 60 seconds after one returns. `yardd` closes every
-- open row when it starts.
CREATE TABLE waiters (
    id        INTEGER PRIMARY KEY,
    name      TEXT    NOT NULL,
    addr      TEXT,
    opened_at INTEGER NOT NULL,
    closed_at INTEGER
) STRICT;
