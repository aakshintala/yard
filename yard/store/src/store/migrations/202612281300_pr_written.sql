-- t-2777: the "What changed" and "How to check" text yardd last wrote on a
-- ticket's pull request from its handoffs (docs/design/descriptions.md,
-- section 4). '' is a section it wrote none of.
CREATE TABLE pr_written (
    ticket_id INTEGER PRIMARY KEY REFERENCES tickets (id),
    changed   TEXT NOT NULL,
    checked   TEXT NOT NULL
) STRICT;
