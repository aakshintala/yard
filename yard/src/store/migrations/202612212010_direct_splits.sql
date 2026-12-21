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
