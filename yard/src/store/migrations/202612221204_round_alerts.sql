-- The open round alert of each ticket that has one, kept by every write that
-- changes the answer (`store/round_alerts.rs`), so needs-you and the inbox
-- fold no ticket's history. `Dispatcher::new` fills it for the tickets open
-- when yardd starts.
CREATE TABLE round_alerts (
    ticket INTEGER PRIMARY KEY REFERENCES tickets (id),
    round  INTEGER NOT NULL,
    stop   INTEGER NOT NULL
) STRICT;
