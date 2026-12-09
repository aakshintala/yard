-- A recorded owner answer has a life and reaches the role that acts
-- (`docs/design/identities.md`, section 4a, "A record has a life"; ticket
-- 19). Each `owner_session` decision gains what was asked, what it covers,
-- its life, the keep-list item it approves and the roles that must act.
-- A record from before this migration has none of them: it is read as
-- `once`, with empty `asked` and `covers`.
ALTER TABLE decisions ADD COLUMN asked TEXT;
ALTER TABLE decisions ADD COLUMN covers TEXT;
-- `once`, `until` (with `until_at`) or `standing`; NULL reads as `once`.
ALTER TABLE decisions ADD COLUMN life TEXT
    CHECK (life IS NULL OR life IN ('once', 'until', 'standing'));
ALTER TABLE decisions ADD COLUMN until_at INTEGER;
ALTER TABLE decisions ADD COLUMN ends_when TEXT;
-- The keep-list item the record approves once the owner confirms it.
ALTER TABLE decisions ADD COLUMN keep_list TEXT;
-- The roles that must act, as a JSON array.
ALTER TABLE decisions ADD COLUMN for_roles TEXT NOT NULL DEFAULT '[]'
    CHECK (json_valid(for_roles));
-- Whether the record waits for the owner's confirmation: it names a
-- keep-list item, or answers a question whose `keep_list` is set.
ALTER TABLE decisions ADD COLUMN needs_confirm INTEGER NOT NULL DEFAULT 0;

-- What happened to a record after it was written: `decision.used` (`role`,
-- `did`), `decision.ended` (`why`) and `decision.confirmed`. A record's
-- words are never changed; its state is read from these.
CREATE TABLE decision_events (
    id       INTEGER PRIMARY KEY,
    decision INTEGER NOT NULL REFERENCES decisions (id),
    name     TEXT    NOT NULL
             CHECK (name IN ('decision.used', 'decision.ended', 'decision.confirmed')),
    actor    TEXT    NOT NULL,
    payload  TEXT    NOT NULL DEFAULT '{}' CHECK (json_valid(payload)),
    at       INTEGER NOT NULL
) STRICT;
CREATE INDEX decision_events_decision ON decision_events (decision);
-- One use per role per record.
CREATE UNIQUE INDEX decision_events_one_use
    ON decision_events (decision, actor) WHERE name = 'decision.used';
