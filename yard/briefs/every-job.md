## Running commands

Run every command in the foreground, in one call with a timeout long enough for it to finish, and read its result in the same turn. This session runs non-interactively: a background task or monitor is stopped 10 minutes after your last turn, so never end a turn waiting on a background task or monitor.

Jobs have no GitHub sign-in: `gh` cannot fetch a run's log.
