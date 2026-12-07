-- What yardd sends a running job or activation (docs/design/harness.md
-- section 2, H6). One row per item and job: a decision on a ticket sent to
-- one of its running jobs, a note to the lane sent to its author-side job or
-- put in its brief, or a post of an activation's subject sent to it.
--
-- `job` is the job's key: a ticket job's, or an activation's job key.
-- `item` names what is sent: `P-<post>` or `D-<ticket>-<n>`.
-- `kind` is `decision`, `note` or `post`.
-- `state`: `pending` until the supervisor answers; `sent` (given mid-run) or
-- `held` (given in one more turn before the job's end), each a delivery;
-- `ended` when the job took it no more, or ended with it pending; `briefed`
-- for a note put under `## Notes` in the job's brief.
-- `rearm` marks a post that would have started its activation again had it
-- not been sent: when it is not delivered, it does so then.
CREATE TABLE sends (
    id          INTEGER PRIMARY KEY,
    job         TEXT    NOT NULL,
    ticket      INTEGER,
    activation  INTEGER,
    item        TEXT    NOT NULL,
    kind        TEXT    NOT NULL CHECK (kind IN ('decision', 'note', 'post')),
    text        TEXT    NOT NULL,
    state       TEXT    NOT NULL DEFAULT 'pending'
                CHECK (state IN ('pending', 'sent', 'held', 'ended', 'briefed')),
    rearm       INTEGER NOT NULL DEFAULT 0 CHECK (rearm IN (0, 1)),
    at          INTEGER NOT NULL,
    answered_at INTEGER,
    -- 1 while the deliverer has the message with the supervisor, whose
    -- answer is not in yet: an activation ending then leaves it pending.
    sending     INTEGER NOT NULL DEFAULT 0 CHECK (sending IN (0, 1)),
    UNIQUE (job, item)
) STRICT;

CREATE INDEX sends_pending ON sends (state) WHERE state = 'pending';
CREATE INDEX sends_activation ON sends (activation, item) WHERE activation IS NOT NULL;
CREATE INDEX sends_item ON sends (item, state);

-- A post written with a lane's token: never sent to a running session,
-- whatever its sender says.
ALTER TABLE posts ADD COLUMN lane INTEGER NOT NULL DEFAULT 0 CHECK (lane IN (0, 1));

-- When the brief of a ticket's job was built: a decision that comes into
-- force from then on is sent to the running job, since its brief may not
-- carry it. NULL for a job from before the column, read as its start.
ALTER TABLE jobs ADD COLUMN briefed_at INTEGER;
