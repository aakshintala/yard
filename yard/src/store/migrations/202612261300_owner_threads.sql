-- The owner's threads that start on a cheaper model
-- (docs/design/roles.md section 10, "Owner threads"; t-1897).
-- `owner_thread` is the root post of the thread a run is in, under those
-- rules, and `owner_normal` the role's `model` when it started. `corrected`
-- marks a hand-up for an earlier answer the owner said was wrong.
ALTER TABLE activations ADD COLUMN owner_thread INTEGER;
ALTER TABLE activations ADD COLUMN owner_normal TEXT;
ALTER TABLE activations ADD COLUMN corrected INTEGER NOT NULL DEFAULT 0 CHECK (corrected IN (0, 1));
CREATE INDEX activations_owner_thread ON activations (owner_thread, role)
    WHERE owner_thread IS NOT NULL;

-- One row for each move up: a thread moves once for a role.
CREATE TABLE thread_moves (
    seq        INTEGER PRIMARY KEY,
    role       TEXT NOT NULL,
    root       INTEGER NOT NULL,
    activation INTEGER NOT NULL REFERENCES activations (id),
    reason     TEXT NOT NULL,
    from_model TEXT NOT NULL,
    to_model   TEXT NOT NULL,
    at         INTEGER NOT NULL,
    UNIQUE (role, root)
) STRICT;
