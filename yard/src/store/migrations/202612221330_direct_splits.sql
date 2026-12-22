-- A split retains the role of the conversation it came from, independent of
-- subsequent subscribers. A channel takes precedence over this identity.
CREATE TABLE direct_splits (
    root INTEGER PRIMARY KEY REFERENCES posts(id),
    role TEXT NOT NULL
) STRICT;

CREATE TRIGGER direct_split_made AFTER INSERT ON direct_splits BEGIN
    UPDATE topic_last SET direct_role = CASE WHEN work IS NULL THEN NEW.role END
    WHERE root = NEW.root;
END;

-- Subscriber, triage and work triggers may recalculate direct_role using the
-- ordinary membership rule. Restore the recorded identity after each change.
CREATE TRIGGER direct_split_last AFTER UPDATE ON topic_last
WHEN EXISTS (SELECT 1 FROM direct_splits s WHERE s.root = NEW.root)
 AND NEW.direct_role IS NOT (SELECT CASE WHEN NEW.work IS NULL THEN role END
                             FROM direct_splits WHERE root = NEW.root)
BEGIN
    UPDATE topic_last SET direct_role = (SELECT CASE WHEN NEW.work IS NULL THEN role END
                                        FROM direct_splits WHERE root = NEW.root)
    WHERE root = NEW.root;
END;

-- Backfill earlier splits from their event and the original standing root.
-- Older top-level messages can have no reply_to; their DM addressing records
-- the conversation role (the sender when that role writes to the owner).
INSERT INTO direct_splits (root, role)
SELECT p.id, s.role FROM posts p
JOIN standing_topics s ON s.topic = p.reply_to OR (
    NOT EXISTS (SELECT 1 FROM standing_topics t WHERE t.topic = p.reply_to)
    AND s.role = CASE WHEN p.addressee = 'owner' THEN p.sender ELSE p.addressee END
)
WHERE p.topic IS NULL AND EXISTS (
    SELECT 1 FROM posts e WHERE e.topic = p.id AND e.kind = 'event'
    AND e.body LIKE 'Split out of the Direct conversation by %'
);
