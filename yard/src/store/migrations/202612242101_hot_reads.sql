-- What yardd's loops ask on every pass, each a small part of a table that
-- only grows (t-1748).

-- Whether a ticket has an event of some name, and its latest: asked of every
-- open ticket, many times a tick (`close_requested`, `started`). Without it
-- each ask walked the ticket's whole record, payloads included.
CREATE INDEX events_ticket_name ON events (ticket_id, name);

-- The rest are partial: a query uses one only when it repeats the index's
-- WHERE.

-- The failures and group alerts of the window (failure_groups.rs).
CREATE INDEX events_failures ON events (name, at)
    WHERE name IN ('flake.seen', 'wait_ci.failed', 'ci.tests_failed', 'ci.failure_grouped');

-- Which tickets still have a worktree (events.rs, tickets_with_worktrees).
CREATE INDEX events_worktrees ON events (ticket_id, name)
    WHERE name IN ('placed', 'claim.done', 'worktree.rerooted', 'after_merge.worktree_removed');

-- The hosts host checks made checkouts on (receipts.rs, all_check_hosts).
CREATE INDEX events_check_worktrees ON events (ticket_id)
    WHERE name = 'host_check.worktree_made';

-- The notes a ticket's running job has still to be sent (sends.rs).
CREATE INDEX posts_lane_notes ON posts (ticket, id)
    WHERE addressee = 'lane';
