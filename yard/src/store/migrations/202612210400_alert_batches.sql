-- Prepared state only: activation routing starts using it in the next slice.
CREATE TABLE alert_delivery (
    post INTEGER PRIMARY KEY REFERENCES posts(id),
    role TEXT NOT NULL,
    answered_by INTEGER REFERENCES posts(id)
) STRICT;
CREATE TABLE alert_batches (
    id INTEGER PRIMARY KEY,
    role TEXT NOT NULL,
    sweep_at INTEGER NOT NULL CHECK (sweep_at % 600000 = 0),
    ended_at INTEGER,
    UNIQUE (role, sweep_at)
) STRICT;
CREATE TABLE alert_batch_members (
    batch INTEGER NOT NULL REFERENCES alert_batches(id),
    post INTEGER NOT NULL REFERENCES alert_delivery(post),
    PRIMARY KEY (batch, post)
) STRICT;
CREATE INDEX alert_delivery_pending ON alert_delivery(role) WHERE answered_by IS NULL;
-- A general post, a reply to another post, or another author's reply answers none.
CREATE TRIGGER alert_delivery_reply AFTER INSERT ON posts
WHEN NEW.reply_to IS NOT NULL AND NEW.kind <> 'event'
BEGIN
    UPDATE alert_delivery SET answered_by = NEW.id
    WHERE post = NEW.reply_to AND role = NEW.sender AND answered_by IS NULL;
END;
