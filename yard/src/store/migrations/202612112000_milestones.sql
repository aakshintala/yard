-- Each repo's milestones in the order work runs (console-api.md,
-- Amendment 25, as DECISION-C77-2 gives it; order.md section 3). Ranks run
-- 1 to the count within a repo, with no gap and no tie; `yard milestone
-- rank` moves one. Seeded here from the names tickets hold, each repo's in
-- the order each name was first used.
CREATE TABLE milestones (
    repo TEXT    NOT NULL,
    name TEXT    NOT NULL,
    rank INTEGER NOT NULL CHECK (rank >= 1),
    PRIMARY KEY (repo, name)
) STRICT;

-- D-451-6: the store never recorded when a milestone was first set (no
-- milestone events exist), so true first use cannot be recovered for existing
-- tickets. The lowest ticket id holding a name is the best approximation; it
-- covers only the milestones that exist today. From here on a name's first use
-- is the moment a ticket first holds it (the triggers below).
INSERT INTO milestones (repo, name, rank)
SELECT repo, milestone, ROW_NUMBER() OVER (PARTITION BY repo ORDER BY MIN(id))
FROM tickets
WHERE milestone IS NOT NULL
GROUP BY repo, milestone;

-- A milestone a ticket names for the first time is created ranked last.
CREATE TRIGGER milestone_named_on_insert AFTER INSERT ON tickets
WHEN NEW.milestone IS NOT NULL
BEGIN
    INSERT OR IGNORE INTO milestones (repo, name, rank)
    VALUES (NEW.repo, NEW.milestone,
            (SELECT COUNT(*) + 1 FROM milestones WHERE repo = NEW.repo));
END;

CREATE TRIGGER milestone_named_on_update AFTER UPDATE OF milestone, repo ON tickets
WHEN NEW.milestone IS NOT NULL
BEGIN
    INSERT OR IGNORE INTO milestones (repo, name, rank)
    VALUES (NEW.repo, NEW.milestone,
            (SELECT COUNT(*) + 1 FROM milestones WHERE repo = NEW.repo));
END;

-- `milestone.ranked` {`repo`, `name`, `from`, `to`, `by`, `why`}: a
-- milestone moved by `yard milestone rank`. Append-only.
CREATE TABLE milestone_events (
    id      INTEGER PRIMARY KEY,
    name    TEXT    NOT NULL CHECK (name IN ('milestone.ranked')),
    payload TEXT    NOT NULL CHECK (json_valid(payload)),
    at      INTEGER NOT NULL
) STRICT;
CREATE TRIGGER milestone_events_no_update BEFORE UPDATE ON milestone_events
BEGIN
    SELECT RAISE(ABORT, 'milestone events are append-only');
END;
CREATE TRIGGER milestone_events_no_delete BEFORE DELETE ON milestone_events
BEGIN
    SELECT RAISE(ABORT, 'milestone events are append-only');
END;

-- `[repos."<owner>/<name>"] milestones` is read once, at the first open
-- with the config (`Store::open_configured`): its names are ranked first,
-- in list order, ahead of those seeded above. The row goes once read.
CREATE TABLE milestones_config_pending (
    pending INTEGER PRIMARY KEY CHECK (pending = 1)
) STRICT;
INSERT INTO milestones_config_pending (pending) VALUES (1);

-- `works.kind = design` goes: a row of that kind is a plain channel, `work`.
UPDATE works SET kind = 'work' WHERE kind = 'design';

-- Every title's series word becomes an `area:<word>` label: a data step in
-- Rust under this migration's name (`store::milestones::area_labels`).
