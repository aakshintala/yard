-- console-api.md (Alerts a role acts on): each role an [alerts] key lists
-- after the first gets a copy of the alert. The copy's post is kept here by
-- the alert's key, so the alert's end closes every copy it wrote, whatever
-- [alerts] says by then.
CREATE TABLE alert_copies (
    key  TEXT    NOT NULL,
    post INTEGER NOT NULL
) STRICT;
CREATE INDEX alert_copies_key ON alert_copies (key);
