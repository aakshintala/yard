-- Sender progress and device obligations are committed together before delivery.
CREATE TABLE push_delivery (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    state TEXT NOT NULL
);
